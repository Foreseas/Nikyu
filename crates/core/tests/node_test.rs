use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/node-test/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, policy: &Policy) -> Compacted {
    compact(
        input,
        Format::NodeTest,
        Tokenizer::O200kBase,
        HANDLE,
        policy,
    )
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
fn passing_suite_drops_passing_tests_and_empty_suites_and_keeps_summary() {
    let input = fixture("pass.stdout.txt");
    let result = view(&input, &Policy::default());
    let body = body(&result, &input);
    assert!(!body.contains("✔ adds pair"));
    assert!(!body.contains("✔ normalizes token"));
    assert!(!body.contains("▶ math utilities"));
    assert!(!body.contains("▶ string helpers"));
    for kept in [
        "ℹ tests 30",
        "ℹ suites 2",
        "ℹ pass 30",
        "ℹ fail 0",
        "ℹ cancelled 0",
        "ℹ skipped 0",
        "ℹ todo 0",
        "ℹ duration_ms 93.929107",
    ] {
        assert!(body.lines().any(|l| l == kept), "missing: {kept}\n{body}");
    }
}

#[test]
fn failing_suite_drops_passes_and_preserves_suite_header_skips_todos_and_failure_details() {
    let input = fixture("fail.stdout.txt");
    let result = view(&input, &Policy::default());
    let body = body(&result, &input);
    assert!(!body.contains("✔ validates item"));
    for kept in [
        "▶ checkout service",
        "  ✖ applies discount code (1.719223ms)",
        "  ﹣ handles expired coupon (0.057068ms) # pending v2 rules",
        "  ⚠ supports multi-currency (3.338108ms) # TODO",
        "  ✖ rejects negative quantity (0.071744ms)",
        "✖ checkout service (9.941016ms)",
        "ℹ tests 22",
        "ℹ fail 2",
        "✖ failing tests:",
        "test at test/fail.test.mjs:11:3",
        "  95 !== 90",
        "  RangeError [Error]: quantity must be positive",
    ] {
        assert!(body.lines().any(|l| l == kept), "missing: {kept}\n{body}");
    }
    // Everything from the failing tests heading onward stays byte-exact.
    let fail_section = input.find("✖ failing tests:").unwrap();
    assert!(body.contains(&input[fail_section..]));
}

#[test]
fn syntax_error_and_unknown_output_pass_through_unchanged() {
    let syntax = fixture("syntax-error.stdout.txt");
    let res = view(&syntax, &Policy::default());
    assert!(!res.report.changed);
    assert_eq!(res.content, syntax);

    let plain = "plain log line\n✔ not a node test report (1.2ms)\nno summary here\n";
    let res = view(plain, &Policy::default());
    assert!(!res.report.changed);
    assert_eq!(res.content, plain);
}

#[test]
fn keep_policy_protects_matching_passing_line_and_its_suite_header() {
    let input = fixture("pass.stdout.txt");
    let policy = Policy {
        keep: vec!["adds pair 7".to_owned()],
        ..Policy::default()
    };
    let result = view(&input, &policy);
    let body = body(&result, &input);
    assert!(body.contains("▶ math utilities"));
    assert!(body.contains("  ✔ adds pair 7 ("));
    assert!(!body.contains("adds pair 8"));
    assert!(!body.contains("▶ string helpers"));
}

#[test]
fn nested_suites_keep_only_failing_branch_and_drop_fully_passing_sibling() {
    let input = concat!(
        "▶ outer\n",
        "  ▶ passing branch\n",
        "    ✔ p1 (0.1ms)\n",
        "    ✔ p2 (0.1ms)\n",
        "    ✔ p3 (0.1ms)\n",
        "    ✔ p4 (0.1ms)\n",
        "    ✔ p5 (0.1ms)\n",
        "    ✔ p6 (0.1ms)\n",
        "  ✔ passing branch (1.0ms)\n",
        "  ▶ failing branch\n",
        "    ✔ ok1 (0.1ms)\n",
        "    ✖ broken (0.2ms)\n",
        "  ✖ failing branch (0.5ms)\n",
        "✖ outer (1.5ms)\n",
        "ℹ tests 8\n",
        "ℹ pass 7\n",
        "ℹ fail 1\n",
    );
    let result = view(input, &Policy::default());
    let body = body(&result, input);
    assert!(body.contains("▶ outer\n"));
    assert!(body.contains("  ▶ failing branch\n"));
    assert!(body.contains("    ✖ broken (0.2ms)\n"));
    assert!(!body.contains("passing branch"));
    assert!(!body.contains("✔ ok1"));
}
