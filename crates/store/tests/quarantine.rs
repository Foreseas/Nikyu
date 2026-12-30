use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{QuarantinedRecord, Store, handle};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn record(store: &Store) -> String {
    let id = handle();
    let source = "same repeated log line\n".repeat(50);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Estimate,
        &id,
        &Policy::default(),
    );
    store.record(&id, &source, &result).unwrap();
    id
}

fn session(root: &Path) -> PathBuf {
    root.join("sessions/s")
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn corrupt_metadata_is_quarantined_with_its_original_and_the_session_keeps_working() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_prune_interval(Duration::ZERO);
    let good = record(&store);
    let bad = handle();
    let dir = session(root.path());
    fs::write(dir.join(format!("{bad}.json")), "{not json").unwrap();
    fs::write(dir.join(format!("{bad}.txt")), "exact original bytes").unwrap();

    // Writing again triggers prune, which quarantines instead of failing.
    let next = record(&store);
    assert_eq!(store.stats().unwrap().records, 2);
    assert!(store.read(&good).is_ok());
    assert!(store.read(&next).is_ok());

    let all = names(&dir);
    assert!(!dir.join(format!("{bad}.json")).exists());
    assert!(!dir.join(format!("{bad}.txt")).exists());
    let json = all
        .iter()
        .find(|n| n.starts_with(&format!("{bad}.json.corrupt-")))
        .expect("quarantined metadata");
    let suffix = json.strip_prefix(&format!("{bad}.json.")).unwrap();
    // The original moves with the same suffix and keeps its bytes.
    assert_eq!(
        fs::read_to_string(dir.join(format!("{bad}.txt.{suffix}"))).unwrap(),
        "exact original bytes"
    );
    assert_eq!(fs::read_to_string(dir.join(json)).unwrap(), "{not json");

    let error = store.read(&bad).unwrap_err();
    assert!(error.is::<QuarantinedRecord>(), "{error:#}");
    assert!(format!("{error:#}").contains("quarantined as corrupt"));
}

#[test]
fn quarantine_never_overwrites_an_existing_quarantined_file() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let dir = session(root.path());
    let bad = handle();
    // Occupy every name the current clock could produce for a few seconds.
    let start = now();
    for stamp in start..start + 5 {
        fs::write(
            dir.join(format!("{bad}.json.corrupt-{stamp}")),
            "older json",
        )
        .unwrap();
        fs::write(dir.join(format!("{bad}.txt.corrupt-{stamp}")), "older txt").unwrap();
    }
    fs::write(dir.join(format!("{bad}.json")), "[1,").unwrap();
    fs::write(dir.join(format!("{bad}.txt")), "newer original").unwrap();
    store.prune().unwrap();
    for stamp in start..start + 5 {
        assert_eq!(
            fs::read_to_string(dir.join(format!("{bad}.json.corrupt-{stamp}"))).unwrap(),
            "older json"
        );
        assert_eq!(
            fs::read_to_string(dir.join(format!("{bad}.txt.corrupt-{stamp}"))).unwrap(),
            "older txt"
        );
    }
    let all = names(&dir);
    let fresh: Vec<_> = all
        .iter()
        .filter(|n| n.starts_with(&format!("{bad}.txt.corrupt-")))
        .filter(|n| fs::read_to_string(dir.join(n)).unwrap() == "newer original")
        .collect();
    assert_eq!(fresh.len(), 1, "{all:?}");
    assert!(
        fresh[0].matches('-').count() >= 2,
        "counter suffix: {}",
        fresh[0]
    );
    assert!(!dir.join(format!("{bad}.json")).exists());
}

#[test]
fn readable_but_unusable_records_and_foreign_entries_are_left_alone() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let good = record(&store);
    let dir = session(root.path());
    let newer = handle();
    let schema3 = format!(r#"{{"schema":3,"handle":"{newer}","future":true}}"#);
    fs::write(dir.join(format!("{newer}.json")), &schema3).unwrap();
    fs::write(dir.join(format!("{newer}.txt")), "kept").unwrap();
    let other = handle();
    let mismatch = fs::read_to_string(dir.join(format!("{good}.json"))).unwrap();
    fs::write(dir.join(format!("{other}.json")), &mismatch).unwrap();
    fs::write(dir.join("notes.json"), "not a store record").unwrap();
    fs::create_dir(dir.join("subdir")).unwrap();

    record(&store);
    assert_eq!(store.stats().unwrap().records, 2);
    store.prune().unwrap();
    assert_eq!(
        fs::read_to_string(dir.join(format!("{newer}.json"))).unwrap(),
        schema3
    );
    assert_eq!(
        fs::read_to_string(dir.join(format!("{newer}.txt"))).unwrap(),
        "kept"
    );
    assert_eq!(
        fs::read_to_string(dir.join(format!("{other}.json"))).unwrap(),
        mismatch
    );
    assert!(dir.join("notes.json").is_file());
    assert!(dir.join("subdir").is_dir());
    assert!(!names(&dir).iter().any(|n| n.contains(".corrupt-")));
    assert!(store.read(&newer).is_err());
}

#[test]
fn records_are_written_with_a_schema_older_readers_skip_and_schema_1_stays_readable() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let good = record(&store);
    let dir = session(root.path());
    let json = fs::read_to_string(dir.join(format!("{good}.json"))).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["schema"], 2, "{json}");
    // A record written by an earlier version is still recovered.
    let older = handle();
    let schema1 = json
        .replace(&good, &older)
        .replace(r#""schema":2"#, r#""schema":1"#);
    assert!(schema1.contains(r#""schema":1"#));
    fs::write(dir.join(format!("{older}.json")), &schema1).unwrap();
    fs::copy(
        dir.join(format!("{good}.txt")),
        dir.join(format!("{older}.txt")),
    )
    .unwrap();
    assert_eq!(store.read(&older).unwrap(), store.read(&good).unwrap());
    assert_eq!(store.stats().unwrap().records, 2);
}

#[test]
fn a_record_naming_an_unknown_format_is_skipped_not_quarantined() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let good = record(&store);
    let dir = session(root.path());
    let json = fs::read_to_string(dir.join(format!("{good}.json"))).unwrap();
    // A newer version may record a format or tokenizer this one does not know.
    let newer = handle();
    let future = json
        .replace(&good, &newer)
        .replace(r#""format":"logs""#, r#""format":"future-format""#);
    assert!(future.contains("future-format"), "{json}");
    fs::write(dir.join(format!("{newer}.json")), &future).unwrap();
    fs::write(dir.join(format!("{newer}.txt")), "kept").unwrap();

    store.prune().unwrap();
    assert_eq!(store.stats().unwrap().records, 1);
    let error = store.read(&newer).unwrap_err();
    assert!(!error.is::<QuarantinedRecord>(), "{error:#}");
    assert!(!names(&dir).iter().any(|n| n.contains(".corrupt-")));
    assert_eq!(
        fs::read_to_string(dir.join(format!("{newer}.json"))).unwrap(),
        future
    );
    assert_eq!(
        fs::read_to_string(dir.join(format!("{newer}.txt"))).unwrap(),
        "kept"
    );
    assert!(store.read(&good).is_ok());
}

#[test]
fn quarantined_files_count_toward_quota_and_expire_by_age() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let dir = session(root.path());
    let store = Store::open(root.path(), "s").unwrap();
    let bad = handle();
    fs::write(dir.join(format!("{bad}.json")), "{").unwrap();
    fs::write(dir.join(format!("{bad}.txt")), "x".repeat(4000)).unwrap();
    store.prune().unwrap();
    assert_eq!(
        names(&dir)
            .iter()
            .filter(|n| n.contains(".corrupt-"))
            .count(),
        2
    );
    // 4 KB of quarantined original no longer fit next to a new record.
    let tight = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(3600, 4500);
    let id = handle();
    let source = "same repeated log line\n".repeat(50);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Estimate,
        &id,
        &Policy::default(),
    );
    assert!(format!("{:#}", tight.record(&id, &source, &result).unwrap_err()).contains("quota"));
    // With zero retention every quarantined file is old enough to delete.
    let expired = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20);
    assert_eq!(expired.prune().unwrap(), 2);
    assert!(!names(&dir).iter().any(|n| n.contains(".corrupt-")));
}

#[cfg(unix)]
#[test]
fn symlinked_records_are_never_followed_or_renamed() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "{corrupt outside").unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let dir = session(root.path());
    let link = handle();
    std::os::unix::fs::symlink(outside.path(), dir.join(format!("{link}.json"))).unwrap();
    record(&store);
    store.prune().unwrap();
    assert!(
        fs::symlink_metadata(dir.join(format!("{link}.json")))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(outside.path()).unwrap(),
        "{corrupt outside"
    );
    assert!(!names(&dir).iter().any(|n| n.contains(".corrupt-")));
}

#[test]
fn failed_quarantine_rename_only_warns_and_keeps_the_pair_in_place() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    record(&store);
    let dir = session(root.path());
    let bad = handle();
    let json = dir.join(format!("{bad}.json"));
    let txt = dir.join(format!("{bad}.txt"));
    fs::write(&json, "{broken").unwrap();
    fs::write(&txt, "original").unwrap();

    // Simulate an antivirus/indexer handle (Windows) or a read-only directory (Unix).
    #[cfg(windows)]
    let guard = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ only: readable, but cannot be renamed while open.
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&json)
            .unwrap()
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        // Root ignores directory permissions; then this scenario cannot be simulated.
        if fs::rename(&txt, dir.join("probe")).is_ok() {
            fs::rename(dir.join("probe"), &txt).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            return;
        }
    }

    assert_eq!(store.stats().unwrap().records, 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    #[cfg(windows)]
    drop(guard);
    assert_eq!(fs::read_to_string(&json).unwrap(), "{broken");
    assert_eq!(fs::read_to_string(&txt).unwrap(), "original");
    assert!(!names(&dir).iter().any(|n| n.contains(".corrupt-")));
}

/// If the corrupt record cannot be renamed, `read` must not claim it was
/// quarantined, and the files stay where they are.
#[cfg(unix)]
#[test]
fn read_does_not_claim_quarantine_when_the_rename_fails() {
    nikyu_store::capture_warnings_in_tests();
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    record(&store); // creates the lock file while the directory is writable
    let bad = handle();
    let dir = session(root.path());
    fs::write(dir.join(format!("{bad}.json")), "{not json").unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(dir.join("probe"), "").is_ok() {
        // Running with privileges that ignore directory permissions.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let error = store.read(&bad).unwrap_err();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(error.downcast_ref::<QuarantinedRecord>().is_none());
    let message = format!("{error:#}");
    assert!(message.contains("could not be quarantined"), "{message}");
    assert!(dir.join(format!("{bad}.json")).exists());
    assert!(!names(&dir).iter().any(|n| n.contains(".corrupt-")));
}

#[test]
fn a_long_untouched_corrupt_record_is_not_deleted_by_the_prune_that_quarantines_it() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let dir = session(root.path());
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(3600, 1 << 20);
    let bad = handle();
    let two_days_ago = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
    for (name, content) in [("json", "{"), ("txt", "old original")] {
        let path = dir.join(format!("{bad}.{name}"));
        fs::write(&path, content).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(two_days_ago)
            .unwrap();
    }
    store.prune().unwrap();
    // The rename keeps the old mtime; the age counts from the quarantine time.
    let kept = names(&dir)
        .into_iter()
        .filter(|n| n.contains(".corrupt-"))
        .count();
    assert_eq!(kept, 2);
    store.prune().unwrap();
    assert_eq!(
        names(&dir)
            .iter()
            .filter(|n| n.contains(".corrupt-"))
            .count(),
        2
    );
}

#[test]
fn a_quarantine_time_in_the_future_falls_back_to_the_modification_time() {
    nikyu_store::capture_warnings_in_tests();
    let root = tempfile::tempdir().unwrap();
    let dir = session(root.path());
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(3600, 1 << 20);
    let future = now() + 10 * 365 * 24 * 3600;
    let path = dir.join(format!("{}.json.corrupt-{future}", handle()));
    fs::write(&path, "{").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(2 * 24 * 3600))
        .unwrap();
    store.prune().unwrap();
    assert!(!path.exists());
}
