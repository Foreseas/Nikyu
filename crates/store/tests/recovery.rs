use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle};

#[test]
fn persisted_original_round_trips_exactly_with_newlines_and_unicode() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "session_a").unwrap();
    let id = handle();
    let source = "WARNING customer=123 café 東京🙂\r\n".repeat(100);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Cl100kBase,
        &id,
        &Policy::default(),
    );
    assert!(result.report.changed);
    store.record(&id, &source, &result).unwrap();
    assert_eq!(store.read(&id).unwrap(), source);
    assert_eq!(
        store
            .stats()
            .unwrap()
            .by_encoding
            .values()
            .next()
            .unwrap()
            .saved_tokens,
        result.report.saved_tokens()
    );
    assert_eq!(
        nikyu_store::lines(&source, 2, 3).unwrap(),
        "WARNING customer=123 café 東京🙂\r\n".repeat(2)
    );
    assert!(
        Store::open(root.path(), "session_b")
            .unwrap()
            .read(&id)
            .is_err()
    );
}

#[test]
fn rejects_traversal_expiry_and_quota_overflow() {
    let root = tempfile::tempdir().unwrap();
    assert!(Store::open(root.path(), "../escape").is_err());
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1024 * 1024);
    assert!(store.read("../../secrets").is_err());
    let id = handle();
    let source = "long repeating record with critical number 9007199254740993\n".repeat(100);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Cl100kBase,
        &id,
        &Policy::default(),
    );
    store.record(&id, &source, &result).unwrap();
    assert!(store.read(&id).unwrap_err().to_string().contains("expired"));
    assert_eq!(store.prune().unwrap(), 1);
    let store = Store::open(root.path(), "s").unwrap().with_limits(100, 1);
    assert!(store.record(&id, &source, &result).is_err());
}

#[test]
fn corrupt_original_is_not_returned_and_existing_handle_is_not_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let id = handle();
    let source = "critical evidence repeated many times\n".repeat(100);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Cl100kBase,
        &id,
        &Policy::default(),
    );
    store.record(&id, &source, &result).unwrap();
    assert!(store.record(&id, &source, &result).is_err());
    let path = root.path().join("sessions/s").join(format!("{id}.json"));
    std::fs::write(path.with_extension("txt"), "tampered").unwrap();
    assert!(
        store
            .read(&id)
            .unwrap_err()
            .to_string()
            .contains("integrity")
    );
}

#[cfg(unix)]
#[test]
fn refuses_symlink_store() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(target.path(), &link).unwrap();
    assert!(Store::open(&link, "s").is_err());
}

#[cfg(windows)]
fn make_junction(link: &std::path::Path, target: &std::path::Path) {
    let output = std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .output()
        .expect("failed to run cmd /C mklink /J");
    assert!(
        output.status.success(),
        "creating directory junction failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(windows)]
fn try_open_and_record(root: &std::path::Path) -> bool {
    let id = handle();
    let source = "WARNING customer=123\n".repeat(200);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Cl100kBase,
        &id,
        &Policy::default(),
    );
    match Store::open(root, "s") {
        Err(_) => false,
        Ok(store) => store.record(&id, &source, &result).is_ok(),
    }
}

#[cfg(windows)]
#[test]
fn refuses_junction_store_root() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let link = root.path().join("link");
    make_junction(&link, target.path());
    assert!(!try_open_and_record(&link), "junction store root accepted");
    assert_eq!(std::fs::read_dir(target.path()).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn refuses_junction_session_directory() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("sessions")).unwrap();
    make_junction(&root.path().join("sessions").join("s"), target.path());
    assert!(
        !try_open_and_record(root.path()),
        "junction session directory accepted"
    );
    assert_eq!(std::fs::read_dir(target.path()).unwrap().count(), 0);
}

#[test]
fn metadata_stays_small_and_mixed_encodings_remain_separate() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let source = "repeated event customer=12345 status=503\n".repeat(5000);
    for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
        let id = handle();
        let result = compact(&source, Format::Logs, tokenizer, &id, &Policy::default());
        store.record(&id, &source, &result).unwrap();
        let path = root.path().join("sessions/s").join(format!("{id}.json"));
        assert!(std::fs::metadata(path).unwrap().len() < 4096);
        assert_eq!(store.read(&id).unwrap(), source);
    }
    assert_eq!(store.stats().unwrap().by_encoding.len(), 2);
}

#[test]
fn prune_recovers_orphaned_blob_space_after_expiry() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap().with_limits(0, 1000);
    let orphan = root
        .path()
        .join("sessions/s")
        .join(format!("{}.txt", handle()));
    std::fs::write(&orphan, "interrupted write").unwrap();
    assert_eq!(store.prune().unwrap(), 1);
    assert!(!orphan.exists());
}

#[test]
fn record_batch_is_all_or_nothing() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let source = "repeated batch line\n".repeat(100);
    let make = |id: &str| {
        compact(
            &source,
            Format::Logs,
            Tokenizer::Cl100kBase,
            id,
            &Policy::default(),
        )
    };
    let (a, b) = (handle(), handle());
    let (ra, rb) = (make(&a), make(&b));
    store
        .record_batch(&[(&a, &source, &ra), (&b, &source, &rb)])
        .unwrap();
    assert_eq!(store.read(&a).unwrap(), source);
    assert_eq!(store.read(&b).unwrap(), source);

    // The second entry reuses an existing handle: nothing of the batch is written.
    let c = handle();
    let rc = make(&c);
    assert!(
        store
            .record_batch(&[(&c, &source, &rc), (&a, &source, &ra)])
            .is_err()
    );
    assert!(store.read(&c).is_err());
    assert_eq!(store.stats().unwrap().records, 2);
    // A batch over quota writes nothing either.
    let tight = Store::open(root.path(), "s").unwrap().with_limits(3600, 1);
    let d = handle();
    let rd = make(&d);
    assert!(tight.record_batch(&[(&d, &source, &rd)]).is_err());
    assert_eq!(store.stats().unwrap().records, 2);
}

/// The second entry's metadata cannot be persisted (its name is taken by a
/// dangling symlink, which the existence check does not see): every file the
/// batch already wrote is rolled back and the symlink is left alone.
#[cfg(unix)]
#[test]
fn record_batch_rolls_back_when_a_later_persist_fails() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let dir = root.path().join("sessions/s");
    let source = "repeated batch line\n".repeat(100);
    let make = |id: &str| {
        compact(
            &source,
            Format::Logs,
            Tokenizer::Cl100kBase,
            id,
            &Policy::default(),
        )
    };
    let (a, b) = (handle(), handle());
    let (ra, rb) = (make(&a), make(&b));
    let blocker = dir.join(format!("{b}.json"));
    std::os::unix::fs::symlink(root.path().join("missing"), &blocker).unwrap();

    assert!(
        store
            .record_batch(&[(&a, &source, &ra), (&b, &source, &rb)])
            .is_err()
    );
    for name in [format!("{a}.json"), format!("{a}.txt"), format!("{b}.txt")] {
        assert!(
            std::fs::symlink_metadata(dir.join(&name)).is_err(),
            "{name} was not rolled back"
        );
    }
    assert!(
        std::fs::symlink_metadata(&blocker)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(store.read(&a).is_err());
    assert_eq!(store.stats().unwrap().records, 0);
}

#[test]
fn line_ranges_select_without_changing_bytes_and_report_the_source_length() {
    let text = "a\r\nb\nc";
    assert_eq!(nikyu_store::lines(text, 2, 2).unwrap(), "b\n");
    assert_eq!(nikyu_store::lines(text, 2, 99).unwrap(), "b\nc");
    assert_eq!(nikyu_store::lines(text, 1, 3).unwrap(), text);
    let error = nikyu_store::lines(text, 4, 5).unwrap_err().to_string();
    assert!(error.contains("source length (3)"), "{error}");
    assert!(nikyu_store::lines(text, 0, 1).is_err());
    assert!(nikyu_store::lines(text, 3, 2).is_err());
}
