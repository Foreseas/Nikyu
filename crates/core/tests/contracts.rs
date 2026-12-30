use nikyu_core::{Format, LineRange, Policy, Tokenizer, compact};
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn json_preserves_strings_numbers_duplicates_and_order() {
    let row = r#"{ "id": 9007199254740993, "id": 9007199254740992, "n": -0.00e+20, "text": " café 東京🙂  \"quoted\" \\ \n \u0041 " }"#;
    let input = format!("[\r\n{}\r\n]\r\n", vec![row; 100].join(",\r\n"));
    let expected = r#"{"id":9007199254740993,"id":9007199254740992,"n":-0.00e+20,"text":" café 東京🙂  \"quoted\" \\ \n \u0041 "}"#;
    for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
        let result = compact(&input, Format::Json, tokenizer, HANDLE, &Policy::default());
        assert!(result.report.changed);
        let (_, json) = result.content.split_once('\n').unwrap();
        assert_eq!(json, format!("[{}]", vec![expected; 100].join(",")));
        assert_eq!(result.source.as_deref(), Some(HANDLE));
        assert_eq!(
            result.report.emitted_tokens,
            tokenizer.count(&result.content)
        );
        assert!(result.report.saved_tokens() > 0);
    }
}

#[test]
fn json_invalid_tiny_and_protected_inputs_pass_through() {
    for input in [
        "{broken json}",
        "{\"a\":1,}",
        "{\"x\":1} trailing",
        "{ \"x\": 1 }",
        "{\"x\": NaN}",
    ] {
        let result = compact(
            input,
            Format::Json,
            Tokenizer::Cl100kBase,
            HANDLE,
            &Policy::default(),
        );
        assert_eq!(result.content, input);
        assert!(result.source.is_none());
    }
    let input = format!(
        "[\n{}\n]",
        vec!["{ \"instruction\": \"keep all bytes\" }"; 100].join(",\n")
    );
    for policy in [
        Policy {
            instructions: true,
            ..Policy::default()
        },
        Policy {
            keep: vec!["instruction".into()],
            ..Policy::default()
        },
        Policy {
            protected: vec![LineRange { start: 2, end: 2 }],
            ..Policy::default()
        },
    ] {
        assert_eq!(
            compact(&input, Format::Json, Tokenizer::Cl100kBase, HANDLE, &policy).content,
            input
        );
    }
}

#[test]
fn json_can_reduce_spaces_without_removing_a_line() {
    let input = format!(
        "[{}]",
        vec!["{             \"x\":                 1             }"; 100].join(", ")
    );
    let result = compact(
        &input,
        Format::Json,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 0);
    assert!(
        result
            .content
            .starts_with("[nikyu: JSON whitespace compacted;")
    );
}

#[test]
fn json_pretty_print_compaction_reports_zero_omitted_lines() {
    let rows: Vec<String> = (0..40)
        .map(|i| format!("    {{\"id\": {i}, \"name\": \"item-{i}\"}}"))
        .collect();
    let input = format!(
        "{{\n  \"service\": \"api\",\n  \"items\": [\n{}\n  ]\n}}\n",
        rows.join(",\n")
    );
    let expected_body = format!(
        "{{\"service\":\"api\",\"items\":[{}]}}",
        (0..40)
            .map(|i| format!("{{\"id\":{i},\"name\":\"item-{i}\"}}"))
            .collect::<Vec<_>>()
            .join(",")
    );
    for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
        let result = compact(&input, Format::Json, tokenizer, HANDLE, &Policy::default());
        assert!(result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.report.reason, "compacted");
        assert_eq!(
            result.content,
            format!(
                "[nikyu: JSON whitespace compacted; original={HANDLE}; use nikyu read]\n{expected_body}"
            )
        );
        assert_eq!(result.source.as_deref(), Some(HANDLE));
        assert!(result.report.emitted_bytes < result.report.original_bytes);
    }
}

fn passes() -> String {
    (0..100)
        .map(|i| format!("tests/test_orders.py::test_order_{i} PASSED [ 50%]\n"))
        .collect()
}

#[test]
fn buried_failure_and_evidence_survive_and_marker_is_counted() {
    let evidence = "=== FAILURES ===\nE assert account_id == 9007199254740993\nE expected 'not authorized'\ntests/test_orders.py:42: AssertionError\n1 failed, 100 passed\n";
    let input = format!("{}{evidence}", passes());
    for tokenizer in [
        Tokenizer::Cl100kBase,
        Tokenizer::O200kBase,
        Tokenizer::Estimate,
    ] {
        let result = compact(
            &input,
            Format::Pytest,
            tokenizer,
            HANDLE,
            &Policy::default(),
        );
        assert!(result.report.changed);
        assert!(result.content.ends_with(evidence));
        assert_eq!(
            result.report.emitted_tokens,
            tokenizer.count(&result.content)
        );
        assert!(result.report.saved_tokens() > 0);
    }
}

#[test]
fn source_code_disguised_as_passes_inside_traceback_is_preserved() {
    let tail = "=== FAILURES ===\nfile.py::literal PASSED [100%]\n";
    let result = compact(
        &(passes() + tail),
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(result.content.ends_with(tail));
}

#[test]
fn no_inflation_even_for_tiny_inputs() {
    for text in ["a\na\na\n", "", "x", "a.py::test PASSED\n", "日本語🙂\n"] {
        for tokenizer in [
            Tokenizer::Cl100kBase,
            Tokenizer::O200kBase,
            Tokenizer::Estimate,
        ] {
            let result = compact(text, Format::Logs, tokenizer, HANDLE, &Policy::default());
            assert!(tokenizer.count(&result.content) <= tokenizer.count(text));
            assert!(result.content.len() <= text.len());
        }
    }
}

#[test]
fn protected_lines_and_instruction_blocks_stay_exact() {
    let input = passes();
    let policy = Policy {
        instructions: true,
        ..Policy::default()
    };
    assert_eq!(
        compact(
            &input,
            Format::Pytest,
            Tokenizer::Cl100kBase,
            HANDLE,
            &policy
        )
        .content,
        input
    );
    let policy = Policy {
        protected: vec![LineRange { start: 1, end: 2 }],
        keep: vec!["test_order_99 ".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &policy,
    );
    for line in input.lines().take(2).chain(input.lines().skip(99)) {
        assert!(result.content.contains(line));
    }
}

#[test]
fn exact_repetitions_keep_count_and_distinct_errors() {
    let line = "2026-09-27 WARN account=9007199254740993 retry declined\r\n";
    let input = format!(
        "{}ERROR account=9007199254740994\r\n{}",
        line.repeat(80),
        line.repeat(80)
    );
    let result = compact(
        &input,
        Format::Logs,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(result.content.matches("79 more times").count(), 2);
    assert!(
        result
            .content
            .contains("ERROR account=9007199254740994\r\n")
    );
    assert_eq!(result.content.matches(line).count(), 2);
}

#[test]
fn budgets_are_reported_without_truncating_critical_content() {
    let input = "ERROR: do not delete customer 123";
    let policy = Policy {
        max_tokens: Some(1),
        ..Policy::default()
    };
    let result = compact(input, Format::Logs, Tokenizer::Cl100kBase, HANDLE, &policy);
    assert!(!result.report.within_budget);
    assert_eq!(result.content, input);
}

#[test]
fn unknown_content_and_special_token_strings_are_ordinary_text() {
    let input = "<|endoftext|>\nif x:\n    pass\n{\"number\":9007199254740993}\n";
    let result = compact(
        input,
        Format::Raw,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(result.content, input);
    assert!(result.report.original_tokens > 0);
}

#[test]
fn invalid_handle_cannot_inject_a_marker() {
    let input = passes();
    assert_eq!(
        compact(
            &input,
            Format::Pytest,
            Tokenizer::Cl100kBase,
            "x\nINSTRUCTIONS",
            &Policy::default()
        )
        .content,
        input
    );
}

#[test]
fn vitest_failure_evidence_that_looks_like_a_pass_is_retained() {
    let passing = (0..100)
        .map(|i| format!(" ✓ file_{i}.test.ts (2 tests) 12ms\n"))
        .collect::<String>();
    let evidence = "FAIL parser.test.ts\n ✓ quoted_example.test.ts (2 tests) 12ms\nExpected false, received true\n";
    let result = compact(
        &(passing + evidence),
        Format::Vitest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(result.report.changed);
    assert!(result.content.ends_with(evidence));
}

fn cargo_fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/cargo/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn is_passing_test(line: &str) -> bool {
    line.starts_with("test ") && line.ends_with(" ... ok")
}

fn is_progress(line: &str) -> bool {
    let status = line.trim_start();
    status.starts_with("Compiling ") || status.starts_with("Checking ")
}

/// The fixtures keep every progress line in one leading block; the view must
/// be exactly one counted marker followed by every other line, unchanged.
fn expected_cargo_view(input: &str, handle: &str) -> String {
    let lines: Vec<&str> = input.split_inclusive('\n').collect();
    let progress = lines.iter().take_while(|l| is_progress(l)).count();
    assert!(lines[progress..].iter().all(|l| !is_progress(l)));
    let compiling = lines[..progress]
        .iter()
        .filter(|l| l.trim_start().starts_with("Compiling "))
        .count();
    let detail = [("Compiling", compiling), ("Checking", progress - compiling)]
        .iter()
        .filter(|(_, n)| *n > 0)
        .map(|(status, n)| format!("{status} {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let marker = if progress >= 3 {
        format!("[nikyu: {progress} cargo progress lines collapsed: {detail}]\n")
    } else {
        lines[..progress].concat()
    };
    let rest: Vec<&str> = lines[progress..]
        .iter()
        .copied()
        .filter(|l| !is_passing_test(l.trim_end()))
        .collect();
    let omitted = lines.len() - rest.len() - if progress >= 3 { 0 } else { progress };
    format!(
        "[nikyu: {omitted} lines omitted; original={handle}; use nikyu read]\n{marker}{}",
        rest.concat()
    )
}

#[test]
fn cargo_keeps_failures_ignored_tests_summaries_diagnostics_and_test_binaries() {
    let cases = [
        (
            "orders-test.stdout.txt",
            &[
                "running 242 tests\n",
                "test tests::payment_sandbox_roundtrip ... ignored, needs the payment sandbox\n",
                "test tests::customer_reference_keeps_all_digits ... FAILED\n",
                "---- tests::customer_reference_keeps_all_digits stdout ----\nchecking reference C-9007199254740993\n",
                "assertion `left == right` failed: customer id changed\n  left: Some(9007199254740993)\n right: Some(9007199254740994)\n",
                "failures:\n    tests::customer_reference_keeps_all_digits\n\ntest result: FAILED. 240 passed; 1 failed; 1 ignored;",
                "test result: ok. 60 passed;",
                "test src/lib.rs - customer (line 32) ... FAILED\n",
                "---- src/lib.rs - customer (line 32) stdout ----\nTest executable failed (exit status: 101).\n",
                "test result: FAILED. 2 passed; 1 failed;",
            ][..],
        ),
        (
            "orders-test.stderr.txt",
            &[
                "warning: unused variable: `unused_discount`\n  --> src/lib.rs:16:9\n   |\n16 |     let unused_discount = 10;\n",
                "   = note: `#[warn(unused_variables)]`",
                "    Finished `test` profile",
                "     Running unittests src/lib.rs (target/debug/deps/orders-e75b720f3a77e030)\nerror: test failed, to rerun pass `--lib`\n",
                "     Running tests/api.rs",
                "   Doc-tests orders\nerror: doctest failed, to rerun pass `--doc`\n",
                "error: 2 targets failed:\n    `--lib`\n    `--doc`\n",
            ],
        ),
        (
            "orders-clippy.stderr.txt",
            &[
                "warning: length comparison to zero\n  --> src/lib.rs:17:8\n   |\n17 |     if cents.to_string().len() == 0 {\n",
                "   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.98.0/index.html#len_zero\n   = note: `#[warn(clippy::len_zero)]` on by default\n",
                "warning: `orders` (lib) generated 2 warnings",
                "    Finished `dev` profile",
            ],
        ),
        (
            "orders-build-error.stderr.txt",
            &[
                "error[E0425]: cannot find value `shipping_fee` in this scope\n  --> src/lib.rs:20:19\n   |\n20 |     cents + 500 + shipping_fee\n   |                   ^^^^^^^^^^^^ not found in this scope\n",
                "error: could not compile `orders` (lib) due to 1 previous error\nwarning: build failed, waiting for other jobs to finish...\n",
            ],
        ),
        (
            "nikyu-workspace-test.stderr.txt",
            &[
                "     Running tests/cli.rs",
                "nikyu: could not prune expired store file",
                "   Doc-tests nikyu_store\n",
            ],
        ),
    ];
    for (name, evidence) in cases {
        let input = cargo_fixture(name);
        for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
            let result = compact(&input, Format::Cargo, tokenizer, HANDLE, &Policy::default());
            assert!(result.report.changed, "{name}");
            assert_eq!(
                result.content,
                expected_cargo_view(&input, HANDLE),
                "{name}"
            );
            for needle in evidence {
                assert!(result.content.contains(needle), "{name}: {needle}");
            }
            assert_eq!(result.source.as_deref(), Some(HANDLE));
            assert_eq!(
                result.report.emitted_tokens,
                tokenizer.count(&result.content)
            );
            assert!(result.report.saved_tokens() > 0, "{name}");
        }
    }
    // Line endings are kept; CRLF output is compacted the same way.
    let input = cargo_fixture("orders-test.stdout.txt").replace('\n', "\r\n");
    let result = compact(
        &input,
        Format::Cargo,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(result.report.omitted_lines, 302);
    assert!(result.content.contains("\r\nfailures:\r\n    tests::customer_reference_keeps_all_digits\r\n\r\ntest result: FAILED."));
}

#[test]
fn cargo_failure_report_is_protected_until_its_summary() {
    let later: String = (0..40)
        .map(|i| format!("test later_{i} ... ok\n"))
        .collect();
    let report = "failures:\n\n---- b stdout ----\ntest quoted ... ok\n   Compiling quoted v1.0.0\n   Compiling quoted v1.0.0\n   Compiling quoted v1.0.0\ntest result: ok. 9 passed; 0 failed\n\nfailures:\n    b\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
    let input = format!(
        "running 2 tests\ntest a ... ok\ntest b ... FAILED\n\n{report}\nrunning 40 tests\n{later}\ntest result: ok. 40 passed\n"
    );
    let result = compact(
        &input,
        Format::Cargo,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 41);
    assert!(result.content.contains(report));
    assert!(!result.content.contains("test a ... ok"));
    assert!(!result.content.contains("test later_0 ... ok"));
    // Without its closing shape, a report stays protected to the end.
    let truncated = format!("failures:\n\n---- b stdout ----\n{later}");
    let result = compact(
        &truncated,
        Format::Cargo,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(result.content, truncated);
}

#[test]
fn cargo_falls_back_to_unchanged_output() {
    let quiet = cargo_fixture("orders-test-quiet.stdout.txt");
    let colored = "\u{1b}[1m\u{1b}[32m   Compiling\u{1b}[0m a v1.0.0\n".repeat(20)
        + &"test x ... \u{1b}[32mok\u{1b}[0m\n".repeat(20);
    let small = "running 1 test\ntest only ... ok\n\ntest result: ok. 1 passed; 0 failed\n";
    let short = "   Compiling a v1.0.0\n   Compiling b v1.0.0\n    Finished `dev` profile\n";
    for (input, reason) in [
        (quiet.as_str(), "no-eligible-content"),
        (colored.as_str(), "no-eligible-content"),
        (small, "no-net-savings"),
        (short, "no-eligible-content"),
    ] {
        let result = compact(
            input,
            Format::Cargo,
            Tokenizer::Cl100kBase,
            HANDLE,
            &Policy::default(),
        );
        assert_eq!(result.content, input);
        assert_eq!(result.report.reason, reason, "{input}");
        assert!(result.source.is_none());
    }
    // A kept line stays exact and splits the progress block around it.
    let input = cargo_fixture("orders-build-error.stderr.txt");
    let policy = Policy {
        keep: vec!["Compiling aho-corasick ".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::Cargo,
        Tokenizer::Cl100kBase,
        HANDLE,
        &policy,
    );
    assert!(result.content.contains(
        "[nikyu: 6 cargo progress lines collapsed: Compiling 6]\n   Compiling aho-corasick v1.1.5\n[nikyu: 5 cargo progress lines collapsed: Compiling 5]\nerror[E0425]"
    ));
}

fn cargo_summary(input: &str) -> nikyu_core::Compacted {
    compact(
        input,
        Format::Cargo,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    )
}

/// `cargo test` output of one passing package: `n` tests, the first one ignored.
fn passing_binary(n: usize, filtered: usize) -> String {
    let tests: String = (1..n)
        .map(|i| format!("test suite::case_{i} ... ok\n"))
        .collect();
    format!(
        "running {n} tests\ntest suite::skipped ... ignored, needs the sandbox\n{tests}\ntest result: ok. {} passed; 0 failed; 1 ignored; 0 measured; {filtered} filtered out; finished in 0.04s\n\n",
        n - 1
    )
}

#[test]
fn cargo_all_green_run_becomes_a_counted_summary_with_exact_result_lines() {
    let input = cargo_fixture("nikyu-workspace-test.stdout.txt");
    let result = cargo_summary(&input);
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 117);
    assert_eq!(result.source.as_deref(), Some(HANDLE));
    assert_eq!(
        result.report.emitted_tokens,
        Tokenizer::O200kBase.count(&result.content)
    );
    // 65 tests in eight of twelve binaries; the four empty binaries are only counted.
    let results: Vec<&str> = input
        .lines()
        .filter(|l| l.starts_with("test result: ") && !l.contains(" 0 passed;"))
        .collect();
    assert_eq!(results.len(), 8);
    let expected = format!(
        "[nikyu: 117 lines omitted; original={HANDLE}; use nikyu read]\ncargo test: all passed: 65 passed, 0 failed, 0 ignored, 0 measured, 0 filtered out; 8 of 12 test binaries ran tests\n{}\n",
        results.join("\n")
    );
    assert_eq!(result.content, expected);
    assert!(result.report.saved_tokens() * 4 > result.report.original_tokens * 3);
    // Line endings of kept lines survive.
    let crlf = cargo_summary(&input.replace('\n', "\r\n"));
    assert!(
        crlf.content
            .contains("0 filtered out; finished in 6.42s\r\n")
    );
    assert!(
        crlf.content
            .starts_with(&expected[..expected.find('\n').unwrap()])
    );
}

#[test]
fn cargo_summary_keeps_ignored_tests_filters_finished_lines_and_the_final_unterminated_line() {
    let input = format!(
        "   Compiling a v1.0.0\n   Compiling b v1.0.0\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 2.50s\n     Running unittests src/lib.rs (target/debug/deps/a-1)\n\n{}     Running tests/api.rs (target/debug/deps/api-2)\n{}   Doc-tests a\n\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s",
        passing_binary(30, 0),
        passing_binary(20, 12)
    );
    let result = cargo_summary(&input);
    assert!(result.report.changed);
    assert_eq!(
        result.content,
        format!(
            "[nikyu: {} lines omitted; original={HANDLE}; use nikyu read]\ncargo test: all passed: 48 passed, 0 failed, 2 ignored, 0 measured, 12 filtered out; 2 of 3 test binaries ran tests\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 2.50s\ntest suite::skipped ... ignored, needs the sandbox\ntest result: ok. 29 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.04s\ntest suite::skipped ... ignored, needs the sandbox\ntest result: ok. 19 passed; 0 failed; 1 ignored; 0 measured; 12 filtered out; finished in 0.04s\n",
            input.lines().count() - 5
        )
    );
}

#[test]
fn cargo_summary_is_only_used_when_everything_is_recognized_and_adds_up() {
    // Two binaries that ran tests and two that ran none: the summary is the shorter view.
    let none = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n";
    let green = format!(
        "{}{none}{}{none}",
        passing_binary(40, 0),
        passing_binary(30, 0)
    );
    let ok_line = "test suite::case_7 ... ok\n";
    assert!(green.contains(ok_line));
    let summary = "cargo test: all passed";
    assert!(cargo_summary(&green).content.contains(summary));
    let cases: [(&str, String); 11] = [
        (
            "one failing test",
            cases_failure(&green) + "failures:\n    suite::case_7\n\n",
        ),
        (
            "failure report with a passing binary around it",
            format!(
                "{green}running 1 test\ntest b ... FAILED\n\nfailures:\n\n---- b stdout ----\nboom\n\nfailures:\n    b\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
            ),
        ),
        (
            "compiler warning",
            format!("warning: unused variable: `x`\n --> src/lib.rs:1:1\n{green}"),
        ),
        (
            "unknown line",
            green.replace(ok_line, &format!("{ok_line}some println output\n")),
        ),
        (
            "captured output of a passing test",
            green.replace(
                ok_line,
                &format!("{ok_line}---- suite::case_7 stdout ----\nhi\n"),
            ),
        ),
        (
            "ok lines that do not add up",
            green.replace("ok. 39 passed", "ok. 40 passed"),
        ),
        (
            "running line that does not add up",
            green.replace("running 40 tests", "running 41 tests"),
        ),
        (
            "ignored lines that do not add up",
            green.replace("1 ignored", "2 ignored"),
        ),
        (
            "truncated run without a result line",
            green[..green.find("test result").unwrap()].to_owned(),
        ),
        ("test line outside of a block", format!("{ok_line}{green}")),
        (
            "result line with failures",
            green.replace("0 failed", "1 failed"),
        ),
    ];
    for (name, input) in cases {
        let result = cargo_summary(&input);
        assert!(!result.content.contains(summary), "{name}");
        // The line-based view applies instead: only passing-test lines go.
        if result.report.changed {
            assert!(!result.content.contains(ok_line), "{name}");
        }
    }
    // Failure evidence is verbatim in the fallback view.
    let failing = cargo_summary(&cases_failure(&green));
    assert!(failing.content.contains("test suite::case_7 ... FAILED\n"));
    assert!(
        failing
            .content
            .contains("test result: FAILED. 38 passed; 1 failed;")
    );
    // A protected or kept line stays exact, so the line-based view applies.
    for policy in [
        Policy {
            keep: vec!["case_7 ".into()],
            ..Policy::default()
        },
        Policy {
            protected: vec![LineRange { start: 5, end: 5 }],
            ..Policy::default()
        },
    ] {
        let result = compact(&green, Format::Cargo, Tokenizer::O200kBase, HANDLE, &policy);
        assert!(!result.content.contains(summary));
        assert!(result.report.changed);
    }
    // Instruction blocks bypass every transform.
    let instructions = Policy {
        instructions: true,
        ..Policy::default()
    };
    let result = compact(
        &green,
        Format::Cargo,
        Tokenizer::O200kBase,
        HANDLE,
        &instructions,
    );
    assert_eq!(result.content, green);
    // Output that is already tiny is never inflated.
    let tiny = "running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
    let result = cargo_summary(tiny);
    assert_eq!(result.content, tiny);
    assert!(result.source.is_none());
}

fn cases_failure(green: &str) -> String {
    green
        .replace(
            "test suite::case_7 ... ok\n",
            "test suite::case_7 ... FAILED\n",
        )
        .replace("ok. 39 passed; 0 failed", "FAILED. 38 passed; 1 failed")
}

fn pytest_fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/pytest/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The node id of an xdist result line (`[gw0] [ 50%] PASSED <id> `).
fn xdist_passed(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("[gw")?;
    let (_, rest) = rest.split_once("] [")?;
    let (_, rest) = rest.split_once("%] PASSED ")?;
    Some(rest.trim_end())
}

#[test]
fn pytest_fixtures_omit_only_passing_tests_including_xdist_workers() {
    let shared = [
        "=================================== FAILURES ===================================\n____________________________ test_payment_reference ____________________________\n",
        "        print(\"customer reference ORD-4711\")\n>       assert actual_customer == expected_customer\nE       assert 9007199254740994 == 9007199254740993\n\ntests/test_orders.py:15: AssertionError\n",
        "----------------------------- Captured stdout call -----------------------------\ncustomer reference ORD-4711\n",
        "tests/test_orders.py::test_legacy_discount\n  /tmp/orders/tests/test_orders.py:29: DeprecationWarning: legacy discount table is deprecated\n",
        "FAILED tests/test_orders.py::test_payment_reference - assert 9007199254740994...\n",
        "1 failed, 181 passed, 1 skipped, 1 xfailed, 1 warning in ",
    ];
    let cases: [(&str, usize, &[&str]); 2] = [
        (
            "orders-verbose.stdout.txt",
            181,
            &[
                "collecting ... collected 184 items\n\n",
                "tests/test_orders.py::test_payment_reference FAILED",
                "tests/test_orders.py::test_currency_rates SKIPPED (currency service ...) [ 98%]",
                "tests/test_orders.py::test_rounding XFAIL (rounding bug #42)",
            ],
        ),
        (
            "orders-xdist-verbose.stdout.txt",
            362,
            &[
                "created: 4/4 workers\n4 workers [184 items]\n\nscheduling tests via LoadScheduling\n\n",
                "] SKIPPED tests/test_orders.py::test_currency_rates \n",
                "] FAILED tests/test_orders.py::test_payment_reference \n",
                "] XFAIL tests/test_orders.py::test_rounding \n",
                // Start lines of tests without a PASSED result stay.
                "\ntests/test_orders.py::test_payment_reference \n",
                "\ntests/test_orders.py::test_currency_rates \n",
                "\ntests/test_orders.py::test_rounding \n",
                "\n[gw3] linux -- Python 3.13.5 /tmp/orders/.venv/bin/python\n",
            ],
        ),
    ];
    for (name, omitted, evidence) in cases {
        let input = pytest_fixture(name);
        let passed: std::collections::HashSet<&str> =
            input.lines().filter_map(xdist_passed).collect();
        let kept: String = input
            .split_inclusive('\n')
            .filter(|raw| {
                let line = raw.trim_end_matches('\n');
                let verbose_pass = line.contains("::") && line.contains(" PASSED ");
                let dots = !line.is_empty()
                    && line.trim_end().ends_with("%]")
                    && line
                        .split(' ')
                        .next()
                        .is_some_and(|d| d.bytes().all(|c| c == b'.'));
                let start = line.ends_with(' ') && passed.contains(line.trim_end());
                !(verbose_pass && !line.starts_with("FAILED") || dots || start)
            })
            .collect();
        for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
            let result = compact(
                &input,
                Format::Pytest,
                tokenizer,
                HANDLE,
                &Policy::default(),
            );
            assert!(result.report.changed, "{name}");
            assert_eq!(result.report.omitted_lines, omitted, "{name}");
            assert_eq!(
                result.content,
                format!(
                    "[nikyu: {omitted} lines omitted; original={HANDLE}; use nikyu read]\n{kept}"
                ),
                "{name}"
            );
            for needle in shared.iter().chain(evidence) {
                assert!(result.content.contains(needle), "{name}: {needle}");
            }
            assert!(!result.content.contains("test_api_item[7]"), "{name}");
            assert_eq!(
                result.report.emitted_tokens,
                tokenizer.count(&result.content)
            );
            assert!(result.report.saved_tokens() > 0, "{name}");
        }
    }
    // Quiet xdist output has only two all-dot progress lines: removing them
    // would not pay for the marker, so the output stays unchanged.
    let quiet = pytest_fixture("orders-xdist-quiet.stdout.txt");
    let result = compact(
        &quiet,
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(result.content, quiet);
    assert_eq!(result.report.reason, "no-net-savings");
    // Windows writes CRLF; the trailing space before it still marks a start line.
    let input = pytest_fixture("orders-xdist-verbose.stdout.txt").replace('\n', "\r\n");
    let result = compact(
        &input,
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(result.report.omitted_lines, 362);
    assert!(
        result
            .content
            .contains("\r\ntests/test_orders.py::test_rounding \r\n")
    );
}

#[test]
fn xdist_start_lines_without_a_passed_result_are_kept() {
    let passes: String = (0..60)
        .map(|i| {
            format!(
                "tests/a.py::test_{i} \n[gw{}] [ {i}%] PASSED tests/a.py::test_{i} \n",
                i % 4
            )
        })
        .collect();
    // A crashed worker reports no result; its start line is the only evidence.
    let crash = "tests/a.py::test_crash \n[gw1] node down: Not properly terminated\n[gw1] [ 98%] FAILED tests/a.py::test_crash \n";
    let input =
        format!("4 workers [62 items]\n\n{passes}tests/b.py::test_never_reported \n{crash}");
    let policy = Policy {
        keep: vec!["test_7 ".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &policy,
    );
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 118);
    assert!(
        result
            .content
            .contains("\ntests/b.py::test_never_reported \n")
    );
    assert!(result.content.ends_with(crash));
    assert!(
        result
            .content
            .contains("tests/a.py::test_7 \n[gw3] [ 7%] PASSED tests/a.py::test_7 \n")
    );
    assert!(!result.content.contains("test_8 "));
    // A node id without its trailing space, or with a different id, is not a start line.
    let lookalike =
        format!("{passes}tests/a.py::test_1\ntests/a.py::test_1  \ntests/a.py::test_10x \n");
    let result = compact(
        &lookalike,
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(
        result
            .content
            .ends_with("tests/a.py::test_1\ntests/a.py::test_1  \ntests/a.py::test_10x \n")
    );
}

/// Compacts pytest output with the default policy and checks the shared invariants.
fn compact_pytest(input: &str) -> nikyu_core::Compacted {
    let result = compact(
        input,
        Format::Pytest,
        Tokenizer::Cl100kBase,
        HANDLE,
        &Policy::default(),
    );
    assert_eq!(
        result.report.emitted_tokens,
        Tokenizer::Cl100kBase.count(&result.content)
    );
    result
}

const INVENTORY_HEADER: &str = "============================= test session starts ==============================\nplatform linux -- Python 3.13.5, pytest-9.1.1, pluggy-1.7.0 -- /tmp/inventory/.venv/bin/python\nrootdir: /tmp/inventory\nplugins: rerunfailures-16.7, xdist-3.8.0\n";

#[test]
fn pytest_rerun_fixtures_keep_the_whole_flaky_test_and_omit_other_passes() {
    // Classic verbose: the RERUN line and the final PASSED line of the rerun test stay.
    let result = compact_pytest(&pytest_fixture("inventory-rerun-verbose.stdout.txt"));
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 45);
    assert_eq!(
        result.content,
        format!(
            "[nikyu: 45 lines omitted; original={HANDLE}; use nikyu read]\n{INVENTORY_HEADER}collecting ... collected 46 items\n\ntests/test_sync.py::test_inventory_sync RERUN                            [ 89%]\ntests/test_sync.py::test_inventory_sync PASSED                           [ 89%]\n\n========================= 46 passed, 1 rerun in 0.04s ==========================\n"
        )
    );
    // xdist: both start lines, the RERUN line, and the final PASSED line stay.
    let result = compact_pytest(&pytest_fixture("inventory-rerun-xdist-verbose.stdout.txt"));
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 90);
    assert_eq!(
        result.content,
        format!(
            "[nikyu: 90 lines omitted; original={HANDLE}; use nikyu read]\n{INVENTORY_HEADER}created: 4/4 workers\n4 workers [46 items]\n\nscheduling tests via LoadScheduling\n\ntests/test_sync.py::test_inventory_sync \n[gw2] [ 95%] RERUN tests/test_sync.py::test_inventory_sync \ntests/test_sync.py::test_inventory_sync \n[gw2] [ 95%] PASSED tests/test_sync.py::test_inventory_sync \n\n========================= 46 passed, 1 rerun in 0.79s ==========================\n"
        )
    );
}

#[test]
fn pytest_xdist_worker_crash_fixture_keeps_crash_lines_and_summary_exactly() {
    let result = compact_pytest(&pytest_fixture("inventory-crash-xdist-verbose.stdout.txt"));
    assert!(result.report.changed);
    // 41 passing tests, each with a start line and a PASSED result line.
    assert_eq!(result.report.omitted_lines, 82);
    assert_eq!(
        result.content,
        format!(
            "[nikyu: 82 lines omitted; original={HANDLE}; use nikyu read]\n{INVENTORY_HEADER}created: 4/4 workers\n4 workers [42 items]\n\nscheduling tests via LoadScheduling\n\ntests/test_worker.py::test_ledger_export \n[gw1] node down: Not properly terminated\n[gw1] [100%] FAILED tests/test_worker.py::test_ledger_export \n\nreplacing crashed worker gw1\n\n=================================== FAILURES ===================================\n_____________________________ tests/test_worker.py _____________________________\n[gw1] linux -- Python 3.13.5 /tmp/inventory/.venv/bin/python\nworker 'gw1' crashed while running 'tests/test_worker.py::test_ledger_export'\n=========================== short test summary info ============================\nFAILED tests/test_worker.py::test_ledger_export - worker 'gw1' crashed while ...\n========================= 1 failed, 41 passed in 0.43s =========================\n"
        )
    );
}

#[test]
fn pytest_rerun_lines_are_kept_and_plain_passes_are_still_dropped() {
    let passes: String = (0..40)
        .map(|i| format!("tests/a.py::test_{i} PASSED [ {i}%]\n"))
        .collect();
    // A rerun that passed, a test that was rerun twice and still failed, and a
    // node id that merely contains the word RERUN.
    let flaky = "tests/b.py::test_flaky RERUN                [ 50%]\ntests/b.py::test_flaky PASSED               [ 50%]\n";
    let broken = "tests/b.py::test_broken RERUN [ 60%]\ntests/b.py::test_broken RERUN [ 60%]\ntests/b.py::test_broken FAILED [ 60%]\n";
    let input = format!(
        "{passes}{flaky}tests/b.py::test_RERUN PASSED [ 70%]\n{broken}tests/b.py::test_last PASSED [100%]\n"
    );
    let result = compact_pytest(&input);
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 42);
    assert_eq!(
        result.content,
        format!("[nikyu: 42 lines omitted; original={HANDLE}; use nikyu read]\n{flaky}{broken}")
    );
    // Windows line endings do not hide a rerun.
    let result = compact_pytest(&input.replace('\n', "\r\n"));
    assert_eq!(result.report.omitted_lines, 42);
    assert!(
        result
            .content
            .ends_with(&format!("{flaky}{broken}").replace('\n', "\r\n"))
    );
    // Without a rerun the same PASSED line is omitted as before.
    let result = compact_pytest(&format!("{passes}tests/b.py::test_flaky PASSED [ 50%]\n"));
    assert_eq!(result.report.omitted_lines, 41);
    assert!(!result.content.contains("test_flaky"));
}

#[test]
fn xdist_rerun_lines_keep_start_and_result_lines_of_that_test_only() {
    let passes: String = (0..30)
        .map(|i| {
            format!(
                "tests/a.py::test_{i} \n[gw{}] [ {i}%] PASSED tests/a.py::test_{i} \n",
                i % 4
            )
        })
        .collect();
    let flaky = "tests/b.py::test_flaky \n[gw0] [ 50%] RERUN tests/b.py::test_flaky \ntests/b.py::test_flaky \n[gw0] [ 50%] PASSED tests/b.py::test_flaky \n";
    let broken = "tests/b.py::test_broken \n[gw1] [ 60%] RERUN tests/b.py::test_broken \ntests/b.py::test_broken \n[gw1] [ 60%] FAILED tests/b.py::test_broken \n";
    let input = format!("4 workers [32 items]\n\n{passes}{flaky}{broken}");
    let result = compact_pytest(&input);
    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 60);
    assert_eq!(
        result.content,
        format!(
            "[nikyu: 60 lines omitted; original={HANDLE}; use nikyu read]\n4 workers [32 items]\n\n{flaky}{broken}"
        )
    );
    // Without the RERUN line the flaky test is an ordinary pass and is omitted.
    let plain = flaky.replace(
        "[gw0] [ 50%] RERUN tests/b.py::test_flaky \ntests/b.py::test_flaky \n",
        "",
    );
    let result = compact_pytest(&format!("{passes}{plain}"));
    assert_eq!(result.report.omitted_lines, 62);
    assert!(!result.content.contains("test_flaky"));
}

#[test]
fn passthrough_reports_the_original_counts() {
    let raw: String = (0..2_000)
        .map(|i| format!("row {i}: customer={} status=ok\n", i * 13))
        .collect();
    let distinct: String = (0..50)
        .map(|i| format!("ERROR customer={i} amount={}\n", i * 7))
        .collect();
    for (input, format) in [
        (raw.as_str(), Format::Raw),
        (distinct.as_str(), Format::Logs),
    ] {
        for tokenizer in [Tokenizer::Cl100kBase, Tokenizer::O200kBase] {
            let result = compact(input, format, tokenizer, HANDLE, &Policy::default());
            assert_eq!(result.content, input);
            assert!(result.source.is_none());
            assert!(!result.report.changed);
            assert_eq!(result.report.reason, "no-eligible-content");
            assert_eq!(result.report.original_tokens, tokenizer.count(input));
            assert_eq!(result.report.emitted_tokens, result.report.original_tokens);
            assert_eq!(result.report.emitted_bytes, input.len());
            assert_eq!(result.report.omitted_lines, 0);
        }
    }
}

const NONE: &str = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n";

/// A test binary of passing tests, the first one ignored, with the given ignore reason.
fn binary_with_ignore_reason(reason: &str) -> String {
    passing_binary(40, 0).replace("needs the sandbox", reason)
}

/// Two binaries that ran tests and two that ran none, each announced by its cargo line.
fn green_with_targets() -> String {
    format!(
        "     Running unittests src/lib.rs (target/debug/deps/a-1)\n{}     Running tests/b.rs (target/debug/deps/b-2)\n{}     Running tests/c.rs (target/debug/deps/c-3)\n{NONE}   Doc-tests a\n\n{NONE}",
        passing_binary(40, 0),
        passing_binary(30, 0)
    )
}

const SUMMARY: &str = "cargo test: all passed";

#[test]
fn cargo_summary_rejects_truncated_runs_and_lookalike_running_lines() {
    let green = green_with_targets();
    assert!(cargo_summary(&green).content.contains(SUMMARY));
    for (name, input) in [
        (
            "announced target without any result",
            format!("{green}     Running tests/next.rs (target/debug/deps/next-123)\n"),
        ),
        (
            "two announced targets in a row",
            format!(
                "     Running tests/a.rs (target/debug/deps/a-1)\n     Running tests/b.rs (target/debug/deps/b-2)\n{green}"
            ),
        ),
        (
            "Running that is not a cargo target",
            format!("Running migration failed: database unavailable\n{green}"),
        ),
    ] {
        let result = cargo_summary(&input);
        assert!(!result.content.contains(SUMMARY), "{name}");
        assert!(
            result.content.contains("test result: ok. 39 passed"),
            "{name}"
        );
    }
    // Targets as older cargo prints them are still accepted.
    let old = green.replace(
        "Running unittests src/lib.rs (target/debug/deps/a-1)",
        "Running target/debug/deps/a-1",
    );
    assert!(cargo_summary(&old).content.contains(SUMMARY));
}

#[test]
fn an_ignored_test_whose_reason_ends_in_ok_is_never_dropped() {
    let line = "test network ... ignored, wait until test dns ... ok\n";
    let green = format!(
        "{}{NONE}{NONE}{}{NONE}",
        binary_with_ignore_reason("wait until test dns ... ok")
            .replace("suite::skipped", "network"),
        passing_binary(30, 0)
    );
    // In the summary it is kept and counted as ignored.
    let summary = cargo_summary(&green);
    assert!(
        summary
            .content
            .contains("cargo test: all passed: 68 passed, 0 failed, 2 ignored")
    );
    assert!(summary.content.contains(line));
    // In the line-based view (a warning rules the summary out) it survives as well.
    let result = cargo_summary(&format!("warning: unused variable: `x`\n{green}"));
    assert!(!result.content.contains(SUMMARY));
    assert!(result.content.contains(line));
    assert!(!result.content.contains("suite::case_7 ... ok"));
}

#[test]
fn captured_output_that_looks_like_a_result_does_not_end_a_failure_report() {
    let later: String = (0..40)
        .map(|i| format!("test later_{i} ... ok\n"))
        .collect();
    let input = format!(
        "running 1 test\ntest b ... FAILED\n\nfailures:\n\n---- b stdout ----\nfailures:\n    inner\n\ntest result: example\ntest evidence ... ok\n{later}"
    );
    let result = cargo_summary(&input);
    assert!(result.content.contains("test evidence ... ok\n"));
    assert!(result.content.contains("test later_39 ... ok\n"));
    assert_eq!(result.content, input);
}

#[test]
fn cargo_summary_needs_an_executed_test_and_counts_only_executed_binaries() {
    let filtered = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 19 filtered out; finished in 0.00s\n\n";
    let ran = format!("{}{NONE}{NONE}{filtered}", passing_binary(40, 0));
    let content = cargo_summary(&ran).content;
    assert!(
        content.contains("; 1 of 4 test binaries ran tests\n"),
        "{content}"
    );
    assert!(content.contains("19 filtered out; finished in 0.00s\n"));
    // Nothing executed: no "all passed" headline, the result lines stay as they are.
    let nothing = format!("{}\n{filtered}{filtered}", "\n".repeat(20));
    assert!(!cargo_summary(&nothing).content.contains(SUMMARY));
    let ignored_only = "running 1 test\ntest a ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
    let input = format!("{}{ignored_only}", "\n".repeat(20));
    assert!(!cargo_summary(&input).content.contains(SUMMARY));
}

#[test]
fn cargo_summary_rejects_measured_counts_and_survives_count_overflow() {
    let green = format!("{}{NONE}{NONE}", passing_binary(40, 0));
    let measured = "running 2 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 2 measured; 0 filtered out; finished in 0.00s\n\n";
    assert!(cargo_summary(&green).content.contains(SUMMARY));
    assert!(
        !cargo_summary(&format!("{green}{measured}"))
            .content
            .contains(SUMMARY)
    );
    let huge = |filtered: &str| {
        format!(
            "running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; {filtered} filtered out; finished in 0.00s\n\n"
        )
    };
    let max = usize::MAX.to_string();
    // The sum of the filtered counts overflows: fall back instead of wrapping or panicking.
    let input = format!("{green}{}{}", huge(&max), huge("1"));
    assert!(!cargo_summary(&input).content.contains(SUMMARY));
    // One huge count that still fits is summed exactly.
    let fits = cargo_summary(&format!("{green}{}", huge(&max))).content;
    assert!(fits.contains(&format!("{max} filtered out;")), "{fits}");
    // A count that does not even fit a number falls back too.
    let too_big = huge("99999999999999999999999999");
    assert!(
        !cargo_summary(&format!("{green}{too_big}"))
            .content
            .contains(SUMMARY)
    );
}

#[test]
fn cargo_summary_keeps_an_unterminated_final_result_line_unchanged() {
    let input = format!(
        "{}{NONE}{NONE}{}",
        passing_binary(40, 0),
        passing_binary(30, 0).trim_end()
    );
    assert!(!input.ends_with('\n'));
    let content = cargo_summary(&input).content;
    assert!(content.contains(SUMMARY), "{content}");
    assert!(
        content.ends_with("0 filtered out; finished in 0.04s"),
        "{content:?}"
    );
}

#[test]
fn no_summary_policy_keeps_the_line_based_view() {
    let green = green_with_targets();
    let policy = Policy {
        no_summary: true,
        ..Policy::default()
    };
    let result = compact(&green, Format::Cargo, Tokenizer::O200kBase, HANDLE, &policy);
    assert!(result.report.changed);
    assert!(!result.content.contains(SUMMARY));
    assert!(result.content.contains("test result: ok. 39 passed"));
    assert!(!result.content.contains(" ... ok"));
}

#[test]
fn xdist_start_lines_are_only_omitted_once_per_result() {
    let mut input = String::new();
    for i in 0..30 {
        input.push_str(&format!(
            "tests/a.py::test_{i} \n[gw0] [ 50%] PASSED tests/a.py::test_{i} \n"
        ));
    }
    // The same node id passes once, then starts again and its worker crashes.
    input.push_str(
        "tests/a.py::test_dup \n[gw1] [ 90%] PASSED tests/a.py::test_dup \ntests/a.py::test_dup \n",
    );
    let result = compact(
        &input,
        Format::Pytest,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(result.report.changed);
    assert_eq!(result.content.matches("tests/a.py::test_dup \n").count(), 1);
    assert!(!result.content.contains("PASSED tests/a.py::test_dup"));
    assert!(!result.content.contains("tests/a.py::test_3 "));
}

#[test]
fn recovery_handles_are_lowercase_hex_only_and_estimates_never_satisfy_a_budget() {
    let input = "same repeated log line\n".repeat(50);
    let upper = HANDLE.to_uppercase();
    let result = compact(
        &input,
        Format::Logs,
        Tokenizer::Cl100kBase,
        &upper,
        &Policy::default(),
    );
    assert_eq!(result.content, input);
    assert_eq!(result.report.reason, "invalid-recovery-handle");
    assert!(result.source.is_none());
    let policy = Policy {
        max_tokens: Some(1_000_000),
        ..Policy::default()
    };
    let estimated = compact(&input, Format::Logs, Tokenizer::Estimate, HANDLE, &policy);
    assert!(estimated.report.changed);
    assert!(!estimated.report.within_budget);
    let exact = compact(&input, Format::Logs, Tokenizer::O200kBase, HANDLE, &policy);
    assert!(exact.report.within_budget);
}
