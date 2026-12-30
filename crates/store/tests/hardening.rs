use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle, lines};
use std::fs;

#[test]
fn rejects_path_traversal_and_malformed_handles_and_sessions() {
    nikyu_store::capture_warnings_in_tests();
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
    nikyu_store::capture_warnings_in_tests();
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
    nikyu_store::capture_warnings_in_tests();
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
    nikyu_store::capture_warnings_in_tests();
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

#[test]
fn stats_by_format_sorts_deterministically_and_matches_totals() {
    nikyu_store::capture_warnings_in_tests();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), "fmt-stats").unwrap();

    // Empty store returns empty breakdown.
    assert!(store.stats_by_format().unwrap().is_empty());

    // 1. High-savings logs record
    let logs_input = "2026-01-01T00:00:00Z INFO steady heartbeat line\n".repeat(40);
    let id1 = handle();
    let logs_compacted = compact(
        &logs_input,
        Format::Logs,
        Tokenizer::Estimate,
        &id1,
        &Policy::default(),
    );
    store.record(&id1, &logs_input, &logs_compacted).unwrap();

    // 2. Medium-savings pytest record
    let mut pytest_input = String::from(
        "============================= test session starts ==============================\n",
    );
    for i in 0..18 {
        pytest_input.push_str(&format!("tests/test_mod.py::test_case_{i} PASSED [  5%]\n"));
    }
    pytest_input.push_str(
        "============================== 18 passed in 0.12s ==============================\n",
    );
    let id2 = handle();
    let pytest_compacted = compact(
        &pytest_input,
        Format::Pytest,
        Tokenizer::Estimate,
        &id2,
        &Policy::default(),
    );
    store
        .record(&id2, &pytest_input, &pytest_compacted)
        .unwrap();

    // 3. Unchanged raw record (0 saved tokens, 0 saved bytes)
    let raw_input = "plain unmodified output\n";
    let id3 = handle();
    let raw_compacted = compact(
        raw_input,
        Format::Raw,
        Tokenizer::Estimate,
        &id3,
        &Policy::default(),
    );
    store.record(&id3, raw_input, &raw_compacted).unwrap();

    // 4. Second logs record to verify aggregation per format
    let logs_input2 = "2026-01-01T00:00:01Z INFO steady heartbeat line\n".repeat(20);
    let id4 = handle();
    let logs_compacted2 = compact(
        &logs_input2,
        Format::Logs,
        Tokenizer::Estimate,
        &id4,
        &Policy::default(),
    );
    store.record(&id4, &logs_input2, &logs_compacted2).unwrap();

    let detailed = store.stats_detailed().unwrap();
    assert_eq!(detailed.stats.records, 4);
    assert_eq!(detailed.stats.compactions, 3);
    assert_eq!(detailed.by_format.len(), 3);

    // Logs (60 lines across 2 records) saves the most tokens, then pytest, then raw.
    assert_eq!(detailed.by_format[0].format, Format::Logs);
    assert_eq!(detailed.by_format[0].records, 2);
    assert_eq!(detailed.by_format[0].compactions, 2);
    assert!(detailed.by_format[0].saved_tokens > detailed.by_format[1].saved_tokens);
    assert!(detailed.by_format[0].saved_bytes > 0);

    assert_eq!(detailed.by_format[1].format, Format::Pytest);
    assert_eq!(detailed.by_format[1].records, 1);
    assert_eq!(detailed.by_format[1].compactions, 1);
    assert!(detailed.by_format[1].saved_tokens > 0);

    assert_eq!(detailed.by_format[2].format, Format::Raw);
    assert_eq!(detailed.by_format[2].records, 1);
    assert_eq!(detailed.by_format[2].compactions, 0);
    assert_eq!(detailed.by_format[2].saved_tokens, 0);
    assert_eq!(detailed.by_format[2].saved_bytes, 0);

    // Sum of per-format records and bytes matches overall Stats.
    let sum_records: usize = detailed.by_format.iter().map(|f| f.records).sum();
    let sum_orig: usize = detailed.by_format.iter().map(|f| f.original_bytes).sum();
    let sum_emitted: usize = detailed.by_format.iter().map(|f| f.emitted_bytes).sum();
    assert_eq!(sum_records, detailed.stats.records);
    assert_eq!(sum_orig, detailed.stats.original_bytes);
    assert_eq!(sum_emitted, detailed.stats.emitted_bytes);

    // stats_by_format() returns the exact same vector.
    assert_eq!(store.stats_by_format().unwrap(), detailed.by_format);
}
