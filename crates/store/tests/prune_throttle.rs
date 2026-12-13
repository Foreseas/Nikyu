use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle};
use std::{fs, path::Path, time::Duration};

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

fn exists(root: &Path, id: &str) -> bool {
    root.join(format!("sessions/s/{id}.json")).exists()
}

fn used(root: &Path) -> u64 {
    fs::read_dir(root.join("sessions/s"))
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

#[test]
fn writes_prune_at_most_once_per_interval_and_explicit_prune_always_runs() {
    let root = tempfile::tempdir().unwrap();
    // Zero retention: every record is expired as soon as it is written.
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20);
    let first = record(&store);
    let second = record(&store);
    // The second write falls inside the default interval and does not prune.
    assert!(exists(root.path(), &first));
    assert!(exists(root.path(), &second));

    let eager = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20)
        .with_prune_interval(Duration::ZERO);
    let third = record(&eager);
    assert!(!exists(root.path(), &first));
    assert!(!exists(root.path(), &second));
    assert!(exists(root.path(), &third));

    // `prune` ignores the interval.
    assert_eq!(store.prune().unwrap(), 1);
    assert!(!exists(root.path(), &third));
}

#[test]
fn quota_pressure_prunes_inside_the_interval_before_refusing() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20);
    let first = record(&store);
    let one = used(root.path());
    // Room for about one and a half records: the next write only fits if the
    // expired first record is pruned, although the interval has not passed.
    let tight = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, one + one / 2);
    let second = record(&tight);
    assert!(!exists(root.path(), &first));
    assert!(exists(root.path(), &second));
}

#[test]
fn unusable_markers_keep_prune_due_and_are_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let marker = root.path().join("sessions/s/.last-prune");
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20);

    // A future timestamp (clock moved backwards) or garbage means due.
    for content in [u64::MAX.to_string(), "not a number".to_owned()] {
        let first = record(&store);
        fs::write(&marker, &content).unwrap();
        let second = record(&store);
        assert!(!exists(root.path(), &first));
        assert!(exists(root.path(), &second));
    }

    // A directory in place of the marker is never replaced; every write prunes.
    fs::remove_file(&marker).unwrap();
    fs::create_dir(&marker).unwrap();
    let first = record(&store);
    let second = record(&store);
    assert!(!exists(root.path(), &first));
    assert!(exists(root.path(), &second));
    assert!(marker.is_dir());
}

#[test]
fn a_write_after_the_interval_has_passed_prunes_again() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20);
    let first = record(&store);
    let marker = root.path().join("sessions/s/.last-prune");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    // The last prune was 61 seconds ago, just past the default interval.
    fs::write(&marker, (now - 61).to_string()).unwrap();
    let second = record(&store);
    assert!(!exists(root.path(), &first));
    assert!(exists(root.path(), &second));
    let stamp: u64 = fs::read_to_string(&marker).unwrap().parse().unwrap();
    assert!(stamp >= now);
}

/// A file another program holds open without delete sharing (antivirus,
/// indexer) cannot be removed on Windows. Writes still succeed and warn once
/// per prune interval; an explicit prune reports the file.
#[cfg(windows)]
#[test]
fn an_undeletable_expired_file_does_not_block_writes() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(0, 1 << 20);
    let first = record(&store);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ only: no delete
        .open(root.path().join(format!("sessions/s/{first}.txt")))
        .unwrap();
    fs::remove_file(root.path().join("sessions/s/.last-prune")).unwrap();
    let second = record(&store);
    assert!(exists(root.path(), &second));
    assert!(!exists(root.path(), &first));
    assert!(root.path().join(format!("sessions/s/{first}.txt")).exists());
    // The failed prune still set the marker, so the next write skips pruning
    // and the expired second record stays until the interval has passed.
    assert!(root.path().join("sessions/s/.last-prune").exists());
    let third = record(&store);
    assert!(exists(root.path(), &second) && exists(root.path(), &third));
    assert!(store.prune().is_err());
    drop(held);
    store.prune().unwrap();
    assert!(!root.path().join(format!("sessions/s/{first}.txt")).exists());
}
