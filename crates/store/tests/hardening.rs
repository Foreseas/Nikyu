use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle, lines};
use std::fs;

#[test]
fn rejects_path_traversal_and_malformed_handles_and_sessions() {
    let root = tempfile::tempdir().unwrap();
    for bad_session in [
        "",
        "../escape",
        "a/b",
        "a\\b",
        "bad session",
        &"a".repeat(65),
    ] {
        assert!(
            Store::open(root.path(), bad_session).is_err(),
            "accepted bad session: {bad_session:?}"
        );
    }

    let store = Store::open(root.path(), "safe-session").unwrap();
    for bad_handle in [
        "",
        "../../etc/passwd",
        "../default/0123456789abcdef0123456789abcdef",
        "0123456789ABCDEF0123456789ABCDEF",
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdef0",
        "0123456789abcdef0123456789abcdeg",
    ] {
        let err = store.read(bad_handle).unwrap_err();
        assert!(
            format!("{err:#}").contains("invalid source handle"),
            "{bad_handle:?}: {err:#}"
        );
    }
}

#[test]
fn empty_store_returns_zero_stats_and_zero_pruned() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "empty").unwrap();
    let stats = store.stats().unwrap();
    assert_eq!(stats.records, 0);
    assert_eq!(stats.compactions, 0);
    assert_eq!(stats.original_bytes, 0);
    assert_eq!(stats.emitted_bytes, 0);
    assert!(stats.by_encoding.is_empty());
    assert_eq!(store.prune().unwrap(), 0);
}

#[test]
fn missing_blob_and_corrupt_metadata_are_handled_without_panic() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "audit").unwrap();
    let id = handle();
    let input = "repeated line
"
    .repeat(40);
    let compacted = compact(
        &input,
        Format::Logs,
        Tokenizer::Estimate,
        &id,
        &Policy::default(),
    );
    assert!(compacted.report.changed);
    store.record(&id, &input, &compacted).unwrap();

    // Corrupt a second metadata file (truncated JSON).
    let bad_id = handle();
    let session_dir = root.path().join("sessions").join("audit");
    fs::write(
        session_dir.join(format!("{bad_id}.json")),
        r#"{"schema":2,"handle":"#,
    )
    .unwrap();

    // stats() quarantines the corrupt record and still counts the healthy one.
    let stats = store.stats().unwrap();
    assert_eq!(stats.records, 1);
    assert_eq!(stats.compactions, 1);

    // Removing the .txt blob behind a valid metadata record fails cleanly on read().
    fs::remove_file(session_dir.join(format!("{id}.txt"))).unwrap();
    assert!(store.read(&id).is_err());
}

#[test]
fn lines_handles_extreme_and_invalid_ranges_without_overflow_or_panic() {
    let text = "one
two
three
";
    // start=1, end=usize::MAX previously overflowed (end - start + 1).
    assert_eq!(lines(text, 1, usize::MAX).unwrap(), text);
    assert_eq!(
        lines(text, 2, usize::MAX).unwrap(),
        "two
three
"
    );
    assert_eq!(
        lines(text, 2, 2).unwrap(),
        "two
"
    );
    assert!(lines(text, 0, 1).is_err());
    assert!(lines(text, 3, 2).is_err());
    assert!(lines(text, 4, 4).is_err());
    assert!(lines("", 1, 1).is_err());
}
