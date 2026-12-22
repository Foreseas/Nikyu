use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/unittest/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn passing_verbose_suite_drops_passing_lines_and_keeps_summary() {
    let input = fixture("pass.stderr.txt");
    let res = compact(
        &input,
        Format::Unittest,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(res.report.changed);
    assert_eq!(res.report.omitted_lines, 28);
    assert!(res.content.contains("Ran 28 tests in"));
    assert!(res.content.contains("\nOK\n"));
    assert!(!res.content.contains("... ok"));
    assert!(res.report.emitted_tokens < res.report.original_tokens);
}

#[test]
fn failing_verbose_suite_drops_passes_and_keeps_failures_errors_skips_and_tracebacks() {
    let input = fixture("fail.stderr.txt");
    let res = compact(
        &input,
        Format::Unittest,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(res.report.changed);
    assert_eq!(res.report.omitted_lines, 20);
    assert!(!res.content.contains("... ok"));
    assert!(res.content.contains("test_b01_fail_assertion"));
    assert!(res.content.contains("... FAIL"));
    assert!(res.content.contains("test_b02_skipped"));
    assert!(res.content.contains("skipped 'requires optional backend'"));
    assert!(res.content.contains("test_b03_error_runtime"));
    assert!(res.content.contains("... ERROR"));
    assert!(res.content.contains("test_b04_expected_failure"));
    assert!(res.content.contains("expected failure"));
    assert!(res.content.contains("ValueError: invalid payload format"));
    assert!(
        res.content
            .contains("AssertionError: 20 != 21 : mismatch in total")
    );
    assert!(
        res.content
            .contains("FAILED (failures=1, errors=1, skipped=1, expected failures=1)")
    );
}

#[test]
fn syntax_error_and_non_verbose_or_unknown_output_pass_through_unchanged() {
    let syntax = fixture("syntax-error.stderr.txt");
    let res = compact(
        &syntax,
        Format::Unittest,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(!res.report.changed);
    assert_eq!(res.content, syntax);

    let non_verbose = "....F..E\n======================================================================\nFAIL: test_x\n----------------------------------------------------------------------\nRan 8 tests in 0.002s\n\nFAILED (failures=1, errors=1)\n";
    let res2 = compact(
        non_verbose,
        Format::Unittest,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(!res2.report.changed);
    assert_eq!(res2.content, non_verbose);

    let unknown = "not unittest output ... ok\nstill not unittest\n";
    let res3 = compact(
        unknown,
        Format::Unittest,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(!res3.report.changed);
    assert_eq!(res3.content, unknown);
}

#[test]
fn keep_policy_protects_matching_passing_line_and_docstring_passes_are_omitted() {
    let input = concat!(
        "test_alpha (test_mod.TestSuite.test_alpha) ... ok\n",
        "test_doc (test_mod.TestSuite.test_doc)\n",
        "Check docstring behavior ... ok\n",
        "test_beta (test_mod.TestSuite.test_beta) ... ok\n",
        "\n",
        "----------------------------------------------------------------------\n",
        "Ran 3 tests in 0.001s\n",
        "\n",
        "OK\n",
    );
    let policy = Policy {
        keep: vec!["test_alpha".to_owned()],
        ..Policy::default()
    };
    let res = compact(
        input,
        Format::Unittest,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(res.report.changed);
    assert_eq!(res.report.omitted_lines, 3);
    assert!(
        res.content
            .contains("test_alpha (test_mod.TestSuite.test_alpha) ... ok")
    );
    assert!(!res.content.contains("test_doc"));
    assert!(!res.content.contains("Check docstring behavior"));
    assert!(!res.content.contains("test_beta"));
    assert!(res.content.contains("Ran 3 tests in 0.001s"));
}
