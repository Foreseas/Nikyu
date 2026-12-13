use nikyu_core::{Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle, is_busy};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant},
};

fn record(store: &Store) -> anyhow::Result<()> {
    let id = handle();
    let source = "same repeated log line\n".repeat(50);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Estimate,
        &id,
        &Policy::default(),
    );
    store.record(&id, &source, &result)
}

/// Hold the session lock through a separate file handle, as another process would.
fn hold_lock(root: &Path) -> File {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("sessions/s/.lock"))
        .unwrap();
    file.lock().unwrap();
    file
}

#[test]
fn held_lock_times_out_as_store_busy_without_promising_a_fallback() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_lock_timeout(Duration::from_millis(300));
    let holder = hold_lock(root.path());
    let start = Instant::now();
    let error = record(&store).unwrap_err();
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert!(is_busy(&error), "{error:#}");
    let message = format!("{error:#}");
    assert!(message.contains("store is busy"), "{message}");
    assert!(!message.contains("preserved"), "{message}");
    assert!(is_busy(&store.read(&handle()).unwrap_err()));
    assert!(is_busy(&store.stats().unwrap_err()));
    assert!(is_busy(&store.prune().unwrap_err()));
    drop(holder);
    record(&store).unwrap();
    assert_eq!(store.stats().unwrap().records, 1);
}

#[test]
fn briefly_held_lock_is_awaited() {
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path(), "s").unwrap();
    let ready = Arc::new(Barrier::new(2));
    let holder = {
        let ready = Arc::clone(&ready);
        let path = root.path().to_owned();
        thread::spawn(move || {
            let file = hold_lock(&path);
            ready.wait();
            thread::sleep(Duration::from_millis(300));
            drop(file);
        })
    };
    ready.wait();
    let start = Instant::now();
    record(&store).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(200));
    holder.join().unwrap();
}

#[test]
fn parallel_writers_in_one_session_all_succeed() {
    let root = tempfile::tempdir().unwrap();
    Store::open(root.path(), "s").unwrap();
    let start = Arc::new(Barrier::new(8));
    let writers: Vec<_> = (0..8)
        .map(|_| {
            let start = Arc::clone(&start);
            let path = root.path().to_owned();
            thread::spawn(move || {
                // A separate Store and lock handle per thread, like separate processes.
                // Generous wait: this test checks correctness, not the 5 s default.
                let store = Store::open(&path, "s")
                    .unwrap()
                    .with_lock_timeout(Duration::from_secs(30));
                start.wait();
                for _ in 0..10 {
                    record(&store).unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    let stats = Store::open(root.path(), "s").unwrap().stats().unwrap();
    assert_eq!(stats.records, 80);
}

#[test]
fn handle_is_stamped_after_a_delayed_lock_acquisition() {
    let root = tempfile::tempdir().unwrap();
    // A two-second retention is shorter than the wait for the lock below.
    let store = Store::open(root.path(), "s")
        .unwrap()
        .with_limits(2, 128 * 1024 * 1024);
    let ready = Arc::new(Barrier::new(2));
    let holder = {
        let ready = Arc::clone(&ready);
        let path = root.path().to_owned();
        thread::spawn(move || {
            let file = hold_lock(&path);
            ready.wait();
            thread::sleep(Duration::from_millis(2200));
            drop(file);
        })
    };
    ready.wait();
    let id = handle();
    let source = "same repeated log line\n".repeat(50);
    let result = compact(
        &source,
        Format::Logs,
        Tokenizer::Estimate,
        &id,
        &Policy::default(),
    );
    assert!(result.report.changed);
    store.record(&id, &source, &result).unwrap();
    // Recorded after the wait, so it is readable now instead of already expired.
    assert_eq!(store.read(&id).unwrap(), source);
    holder.join().unwrap();
}
