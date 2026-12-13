//! Small store benchmark: cost of one `record` call (open + lock + prune +
//! quota + persist) in a session that already holds N records. Each call opens
//! the store again, like a separate CLI process. Synthetic data only.
use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};
use nikyu_store::{Store, handle};
use std::time::Instant;

const SAMPLES: usize = 50;

fn entry() -> (String, String, Compacted) {
    let id = handle();
    let source = (0..200)
        .map(|i| format!("tests/orders.py::test_customer_{i} PASSED [ 50%]\n"))
        .collect::<String>()
        + "=== FAILURES ===\nE assert customer_id == 9007199254740993\n1 failed, 200 passed\n";
    let result = compact(
        &source,
        Format::Pytest,
        Tokenizer::Estimate,
        &id,
        &Policy::default(),
    );
    (id, source, result)
}

fn main() -> anyhow::Result<()> {
    let mut rows = Vec::new();
    for existing in [0usize, 100, 500] {
        let root = tempfile::tempdir()?;
        let store = Store::open(root.path(), "bench")?;
        let filler: Vec<_> = (0..existing).map(|_| entry()).collect();
        for chunk in filler.chunks(50) {
            let batch: Vec<_> = chunk
                .iter()
                .map(|(id, source, result)| (id.as_str(), source.as_str(), result))
                .collect();
            store.record_batch(&batch)?;
        }
        let mut samples = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let (id, source, result) = entry();
            let start = Instant::now();
            Store::open(root.path(), "bench")?.record(&id, &source, &result)?;
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        samples.sort_by(f64::total_cmp);
        let p95 = samples[(samples.len() * 95).div_ceil(100) - 1];
        rows.push(serde_json::json!({
            "existing_records": existing,
            "samples": SAMPLES,
            "mean_ms": (mean * 1000.0).round() / 1000.0,
            "p95_ms": (p95 * 1000.0).round() / 1000.0,
        }));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({ "store_record": rows }))?
    );
    Ok(())
}
