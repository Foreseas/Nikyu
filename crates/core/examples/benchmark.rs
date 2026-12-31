//! Reproducible synthetic output benchmark, not a model-quality or billing eval.
use nikyu_core::{Format, Policy, Tokenizer, compact};
use std::time::Instant;

struct Case {
    name: &'static str,
    format: Format,
    input: String,
    evidence: &'static str,
}

fn main() {
    let cases = vec![
        Case { name: "pytest_buried_failure", format: Format::Pytest,
            input: (0..500).map(|i| format!("tests/orders.py::test_customer_{i} PASSED [ 50%]\n")).collect::<String>()
                + "=== FAILURES ===\nE assert customer_id == 9007199254740993\norders.py:42: AssertionError\n1 failed, 500 passed\n",
            evidence: "E assert customer_id == 9007199254740993" },
        Case { name: "vitest_failure", format: Format::Vitest,
            input: (0..300).map(|i| format!(" ✓ tests/component_{i}.test.ts (4 tests) 12ms\n")).collect::<String>()
                + "FAIL tests/billing.test.ts > rejects invalid currency\nExpected: EUR\nReceived: USD\n1 failed, 1200 passed\n",
            evidence: "Expected: EUR\nReceived: USD" },
        Case { name: "repeated_log_events", format: Format::Logs,
            input: "2026-09-27T12:00:00Z WARN upstream=orders attempt=3 status=503\n".repeat(200)
                + "ERROR payment=9007199254740993 status=409 must not retry\n"
                + &"2026-09-27T12:01:00Z INFO health=ready\n".repeat(200),
            evidence: "ERROR payment=9007199254740993 status=409 must not retry" },
        Case { name: "repeated_lint_diagnostic", format: Format::Ruff,
            input: "src/orders.py:42:8: F821 Undefined name `customer_id`\n".repeat(100)
                + "src/payment.py:19:4: E999 invalid syntax\nFound 101 errors.\n",
            evidence: "src/payment.py:19:4: E999 invalid syntax" },
        Case { name: "distinct_log_events", format: Format::Logs,
            input: (0..100).map(|i| format!("ERROR customer={i} amount={} currency=EUR\n", i * 7)).collect(),
            evidence: "ERROR customer=99 amount=693 currency=EUR" },
        Case { name: "code_passthrough", format: Format::Raw,
            input: "def authorize(user):\n    if not user.is_admin:\n        raise PermissionError('not authorized')\n    return 9007199254740993\n".into(),
            evidence: "if not user.is_admin:" },
        // Large unfiltered input (about 1.3 MB), e.g. a big file read through MCP nikyu_file.
        Case { name: "large_raw_passthrough", format: Format::Raw,
            input: (0..20_000).map(|i| format!("row {i}: customer={} amount={} currency=EUR status=ok\n", i * 13, i * 7)).collect(),
            evidence: "row 19999: customer=259987 amount=139993 currency=EUR status=ok" },
        Case { name: "small_input", format: Format::Logs, input: "ok\nok\nok\n".into(), evidence: "ok\nok\nok\n" },
        // Captured pytest 9.1.1 + pytest-xdist 3.8.0 output; see crates/core/tests/fixtures/pytest/README.md.
        Case { name: "pytest_xdist_failure", format: Format::Pytest,
            input: include_str!("../tests/fixtures/pytest/orders-xdist-verbose.stdout.txt").into(),
            evidence: "E       assert 9007199254740994 == 9007199254740993" },
        // Captured cargo 1.98.1 output; see crates/core/tests/fixtures/cargo/README.md.
        Case { name: "cargo_test_failure", format: Format::Cargo,
            input: include_str!("../tests/fixtures/cargo/orders-test.stdout.txt").into(),
            evidence: "assertion `left == right` failed: customer id changed\n  left: Some(9007199254740993)\n right: Some(9007199254740994)" },
        Case { name: "cargo_clippy_warnings", format: Format::Cargo,
            input: include_str!("../tests/fixtures/cargo/orders-clippy.stderr.txt").into(),
            evidence: "warning: length comparison to zero\n  --> src/lib.rs:17:8" },
    ];
    let mut rows = Vec::new();
    let mut startup = Vec::new();
    for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
        let begin = Instant::now();
        let _ = tokenizer.count("warm up tokenizer");
        startup.push(serde_json::json!({"tokenizer":tokenizer,"initialization_ms":begin.elapsed().as_secs_f64()*1000.0}));
        for case in &cases {
            let mut timings = Vec::new();
            let mut result = None;
            for _ in 0..20 {
                let begin = Instant::now();
                let value = compact(
                    &case.input,
                    case.format,
                    tokenizer,
                    "0123456789abcdef0123456789abcdef",
                    &Policy::default(),
                );
                timings.push(begin.elapsed().as_secs_f64() * 1000.0);
                assert!(value.content.contains(case.evidence));
                assert!(value.report.emitted_tokens <= value.report.original_tokens);
                result = Some(value);
            }
            timings.sort_by(f64::total_cmp);
            let report = result.unwrap().report;
            rows.push(serde_json::json!({
                "case":case.name,"tokenizer":tokenizer,"input_bytes":case.input.len(),
                "original_tokens":report.original_tokens,"emitted_tokens":report.emitted_tokens,
                "reduction_percent":100.0 * report.saved_tokens() as f64 / report.original_tokens.max(1) as f64,
                "protected_evidence_present":true,"warm_p95_ms":timings[18],"iterations":20
            }));
        }
    }
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "suite":"synthetic-output-v1","version":env!("CARGO_PKG_VERSION"),
        "os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "scope":"core text and recovery marker only; excludes process startup, storage, API envelopes, recovery calls, and model quality",
        "tokenizer_initialization":startup,"results":rows
    })).unwrap());
}
