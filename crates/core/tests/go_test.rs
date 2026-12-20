use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/go-test/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, policy: &Policy) -> Compacted {
    compact(input, Format::GoTest, Tokenizer::O200kBase, HANDLE, policy)
}

fn body<'a>(result: &'a Compacted, input: &str) -> &'a str {
    assert!(result.report.changed, "expected compaction");
    assert!(result.report.emitted_tokens < result.report.original_tokens);
    assert!(result.report.emitted_bytes < input.len());
    result
        .content
        .split_once('\n')
        .map(|(_, rest)| rest)
        .unwrap_or(&result.content)
}

#[test]
fn passing_verbose_suite_drops_pass_lines_and_keeps_skip_and_summaries() {
    let input = fixture("pass-verbose.stdout.txt");
    let result = view(&input, &Policy::default());
    let body = body(&result, &input);
    assert!(!body.contains("--- PASS:"));
    assert!(!body.contains("=== PAUSE "));
    assert!(!body.contains("=== CONT  "));
    assert!(!body.contains("TestAdd"));
    assert!(!body.contains("checking subtraction"));
    for kept in [
        "=== RUN   TestSkipped",
        "    mathutil_test.go:54: requires external database",
        "--- SKIP: TestSkipped (0.00s)",
        "ok  \texample.com/demo/mathutil\t0.003s",
        "ok  \texample.com/demo/orders\t0.002s",
        "?   \texample.com/demo/empty\t[no test files]",
    ] {
        assert!(body.lines().any(|l| l == kept), "missing: {kept}\n{body}");
    }
}

#[test]
fn failing_suite_drops_passing_tests_and_preserves_every_failure_detail() {
    let input = fixture("fail-verbose.stdout.txt");
    let result = view(&input, &Policy::default());
    let body = body(&result, &input);
    assert!(!body.contains("--- PASS:"));
    assert!(!body.contains("TestHealthyOne"));
    assert!(!body.contains("TestHealthyTwo"));
    assert!(!body.contains("all good here"));
    assert!(!body.contains("TestCheckout/valid_card"));
    assert!(!body.contains("TestCheckout/empty_cart"));
    for kept in [
        "=== RUN   TestSkipped",
        "--- SKIP: TestSkipped (0.00s)",
        "ok  \texample.com/demo/mathutil\t0.002s",
        "=== RUN   TestDiscount",
        "    failing_test.go:12: applying seasonal coupon",
        "    failing_test.go:16: discount total = 95, want 80",
        "--- FAIL: TestDiscount (0.00s)",
        "=== RUN   TestCheckout",
        "=== RUN   TestCheckout/expired_card",
        "    failing_test.go:27: card expired in 2023",
        "    failing_test.go:28: expected ErrExpiredCard, got nil",
        "--- FAIL: TestCheckout (0.00s)",
        "    --- FAIL: TestCheckout/expired_card (0.00s)",
        "=== RUN   TestSkippedFeature",
        "    failing_test.go:34: feature flag disabled",
        "--- SKIP: TestSkippedFeature (0.00s)",
        "FAIL\texample.com/demo/failing\t0.002s",
        "FAIL",
    ] {
        assert!(body.lines().any(|l| l == kept), "missing: {kept}\n{body}");
    }
}

#[test]
fn panic_and_goroutine_stack_trace_stay_byte_for_byte() {
    let input = fixture("panic.stdout.txt");
    let result = view(&input, &Policy::default());
    // Dropping only two lines of TestBeforeCrash cannot beat the recovery marker,
    // so no-inflation keeps the whole output unchanged — and either way every line
    // of the panic and stack trace must remain intact.
    assert!(result.report.emitted_bytes <= input.len());
    assert!(result.report.emitted_tokens <= result.report.original_tokens);
    let panic_start = input.find("=== RUN   TestNilPointer").unwrap();
    assert!(result.content.contains(&input[panic_start..]));
}

#[test]
fn panic_after_many_passing_tests_compacts_passes_and_keeps_full_stack_trace() {
    let pass = fixture("pass-verbose.stdout.txt");
    let panic = fixture("panic.stdout.txt");
    let input = format!("{pass}{panic}");
    let result = view(&input, &Policy::default());
    let body = body(&result, &input);
    assert!(!body.contains("--- PASS:"));
    let panic_start = panic.find("=== RUN   TestNilPointer").unwrap();
    assert!(body.contains(&panic[panic_start..]));
}

#[test]
fn build_error_passes_through_unchanged() {
    let input = fixture("build-error.stdout.txt");
    let result = view(&input, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, input);
}

#[test]
fn unknown_output_passes_through_unchanged() {
    let input = "plain log line one\nplain log line two\nno go test markers here\n";
    let result = view(input, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, input);
}

#[test]
fn keep_policy_protects_matching_passing_lines() {
    let input = fixture("pass-verbose.stdout.txt");
    let policy = Policy {
        keep: vec!["checking subtraction".to_owned(), "TestAdd".to_owned()],
        ..Policy::default()
    };
    let result = view(&input, &policy);
    let body = body(&result, &input);
    assert!(body.contains("=== RUN   TestAdd"));
    assert!(body.contains("--- PASS: TestAdd (0.00s)"));
    assert!(body.contains("    mathutil_test.go:12: checking subtraction"));
}

#[test]
fn same_test_name_passing_and_failing_in_one_package_keeps_both() {
    let input = concat!(
        "=== RUN   TestFlaky\n",
        "--- PASS: TestFlaky (0.00s)\n",
        "=== RUN   TestFlaky\n",
        "    flaky_test.go:9: boom\n",
        "--- FAIL: TestFlaky (0.00s)\n",
        "=== RUN   TestOk1\n",
        "--- PASS: TestOk1 (0.00s)\n",
        "=== RUN   TestOk2\n",
        "--- PASS: TestOk2 (0.00s)\n",
        "=== RUN   TestOk3\n",
        "--- PASS: TestOk3 (0.00s)\n",
        "=== RUN   TestOk4\n",
        "--- PASS: TestOk4 (0.00s)\n",
        "FAIL\texample.com/demo/flaky\t0.001s\n",
    );
    let result = view(input, &Policy::default());
    let body = body(&result, input);
    assert_eq!(body.matches("TestFlaky").count(), 4);
    assert!(body.contains("flaky_test.go:9: boom"));
    assert!(!body.contains("TestOk1"));
}
