use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle};
use std::{
    fs,
    sync::{Arc, Barrier},
    thread,
    time::Duration,
};

fn sample_log(tag: &str) -> String {
    let mut s = format!("INFO start {tag}\n");
    for _ in 0..45 {
        s.push_str("INFO heartbeat ok\n");
    }
    s.push_str(&format!("ERROR done {tag}\n"));
    s
}

#[test]
fn concurrent_record_read_info_list_and_prune_leave_store_consistent() {
    nikyu_store::capture_warnings_in_tests();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let threads = 8usize;
    let per_thread = 6usize;
    let barrier = Arc::new(Barrier::new(threads));

    let handles: Vec<_> = (0..threads)
        .map(|tid| {
            let root = root.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                let store = Store::open(&root, "stress")
                    .unwrap()
                    .with_lock_timeout(Duration::from_secs(15));
                let mut recorded = Vec::new();
                for i in 0..per_thread {
                    let id = handle();
                    let input = sample_log(&format!("t{tid}-{i}"));
                    let compacted = compact(
                        &input,
                        Format::Logs,
                        Tokenizer::Estimate,
                        &id,
                        &Policy::default(),
                    );
                    store.record(&id, &input, &compacted).unwrap();
                    assert_eq!(store.read(&id).unwrap(), input);
                    let info = store.info(&id).unwrap();
                    assert_eq!(info.status, "active");
                    assert_eq!(info.source_lines, Some(47));
                    let head = store.read_head(&id, 1, 1024).unwrap();
                    assert_eq!(head.text, format!("INFO start t{tid}-{i}\n"));
                    let tail = store.read_tail(&id, 1, 1024).unwrap();
                    assert_eq!(tail.text, format!("ERROR done t{tid}-{i}\n"));
                    if i % 2 == 0 {
                        let _ = store.list().unwrap();
                        let _ = store.stats().unwrap();
                    } else {
                        let _ = store.prune().unwrap();
                    }
                    recorded.push((id, input));
                }
                recorded
            })
        })
        .collect();

    let mut all = Vec::new();
    for h in handles {
        all.extend(h.join().unwrap());
    }
    assert_eq!(all.len(), threads * per_thread);

    let store = Store::open(&root, "stress").unwrap();
    let listed = store.list().unwrap();
    assert_eq!(listed.len(), threads * per_thread);
    for (id, expected) in &all {
        assert_eq!(store.read(id).unwrap(), *expected);
    }

    // No leftover staging temp files after concurrent writes
    let session_dir = root.join("sessions").join("stress");
    for entry in fs::read_dir(&session_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with("staging-"),
            "leftover staging temp file: {name}"
        );
    }
}

#[test]
fn invalid_and_traversal_handles_are_rejected_across_all_store_operations() {
    nikyu_store::capture_warnings_in_tests();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), "handles").unwrap();
    let valid_input = sample_log("x");
    let valid_id = handle();
    let compacted = compact(
        &valid_input,
        Format::Logs,
        Tokenizer::Estimate,
        &valid_id,
        &Policy::default(),
    );

    let bad_handles = [
        "",
        "../foo",
        "../../etc/passwd",
        "/etc/passwd",
        "0123456789abcdef0123456789abcde",   // 31 chars
        "0123456789abcdef0123456789abcdef0", // 33 chars
        "0123456789ABCDEF0123456789ABCDEF",  // uppercase hex
        "0123456789abcdef0123456789abcde\0",
    ];
    for bad in bad_handles {
        assert!(
            store.record(bad, &valid_input, &compacted).is_err(),
            "record({bad:?})"
        );
        assert!(store.read(bad).is_err(), "read({bad:?})");
        assert!(store.read_head(bad, 1, 1024).is_err(), "read_head({bad:?})");
        assert!(store.read_tail(bad, 1, 1024).is_err(), "read_tail({bad:?})");
        assert!(store.info(bad).is_err(), "info({bad:?})");
    }
}

#[test]
fn corrupt_payload_missing_payload_corrupt_meta_and_expired_lifecycle() {
    nikyu_store::capture_warnings_in_tests();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), "integrity").unwrap();
    let session_dir = dir.path().join("sessions").join("integrity");

    // 1. Truncated payload -> SHA-256 mismatch on read / read_head / read_tail
    let id1 = handle();
    let input1 = sample_log("trunc");
    let c1 = compact(
        &input1,
        Format::Logs,
        Tokenizer::Estimate,
        &id1,
        &Policy::default(),
    );
    store.record(&id1, &input1, &c1).unwrap();
    fs::write(session_dir.join(format!("{id1}.txt")), "INFO start trunc\n").unwrap();
    assert!(store.read(&id1).is_err());
    assert!(store.read_head(&id1, 1, 1024).is_err());
    assert!(store.read_tail(&id1, 1, 1024).is_err());

    // 2. Missing payload -> read fails cleanly, info still reports source_present == false
    let id2 = handle();
    let input2 = sample_log("missing");
    let c2 = compact(
        &input2,
        Format::Logs,
        Tokenizer::Estimate,
        &id2,
        &Policy::default(),
    );
    store.record(&id2, &input2, &c2).unwrap();
    fs::remove_file(session_dir.join(format!("{id2}.txt"))).unwrap();
    assert!(store.read(&id2).is_err());
    let info2 = store.info(&id2).unwrap();
    assert!(!info2.source_present);
    assert_eq!(info2.source_lines, None);

    // 3. Truncated/corrupt metadata -> quarantined by info, skipped by list
    let id3 = handle();
    let input3 = sample_log("badmeta");
    let c3 = compact(
        &input3,
        Format::Logs,
        Tokenizer::Estimate,
        &id3,
        &Policy::default(),
    );
    store.record(&id3, &input3, &c3).unwrap();
    fs::write(session_dir.join(format!("{id3}.json")), b"{\"schema\":2").unwrap();
    assert!(store.info(&id3).is_err());
    assert!(store.list().unwrap().iter().all(|e| e.handle != id3));

    // 4. Expired handle lifecycle: info -> expired, read -> err, list -> excluded, prune -> removes
    let id4 = handle();
    let input4 = sample_log("exp");
    let c4 = compact(
        &input4,
        Format::Logs,
        Tokenizer::Estimate,
        &id4,
        &Policy::default(),
    );
    store.record(&id4, &input4, &c4).unwrap();
    let meta4 = session_dir.join(format!("{id4}.json"));
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&meta4).unwrap()).unwrap();
    raw["expires_at"] = serde_json::json!(1u64);
    fs::write(&meta4, serde_json::to_vec(&raw).unwrap()).unwrap();

    assert_eq!(store.info(&id4).unwrap().status, "expired");
    assert!(store.read(&id4).is_err());
    assert!(store.read_head(&id4, 1, 1024).is_err());
    assert!(store.read_tail(&id4, 1, 1024).is_err());
    assert!(store.list().unwrap().iter().all(|e| e.handle != id4));

    let pruned = store.prune().unwrap();
    assert!(pruned >= 1);
    assert!(!meta4.exists());
    assert!(!session_dir.join(format!("{id4}.txt")).exists());
    assert!(store.info(&id4).is_err());
}
