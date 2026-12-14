use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/dotnet/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, policy: &Policy) -> Compacted {
    compact(input, Format::Dotnet, Tokenizer::O200kBase, HANDLE, policy)
}

/// The emitted view after its recovery marker; checks that the view saves tokens.
fn body(result: &Compacted, input: &str) -> String {
    assert!(result.report.changed, "{}", result.report.reason);
    assert_eq!(result.source.as_deref(), Some(HANDLE));
    assert!(result.report.emitted_tokens < result.report.original_tokens);
    let (marker, body) = result.content.split_once('\n').unwrap();
    assert_eq!(
        marker,
        format!(
            "[nikyu: {} lines omitted; original={HANDLE}; use nikyu read]",
            result.report.omitted_lines
        )
    );
    // Every emitted line is an original line: nothing is rewritten.
    for line in body.lines() {
        assert!(input.lines().any(|l| l == line), "{line:?}");
    }
    body.to_owned()
}

fn count(text: &str, needle: &str) -> usize {
    text.lines().filter(|l| l.contains(needle)).count()
}

#[test]
fn restore_chatter_and_the_second_copy_of_each_diagnostic_are_omitted() {
    let input = fixture("build-warnings.stdout.txt");
    assert_eq!(count(&input, "warning CS"), 4);
    let body = body(&view(&input, &Policy::default()), &input);
    assert_eq!(count(&body, "warning CS8602"), 1);
    assert_eq!(count(&body, "warning CS0219"), 1);
    assert_eq!(count(&body, "Determining projects"), 0);
    assert_eq!(count(&body, "Restored "), 0);
    for kept in [
        "  App.Tests -> C:\\work\\App.Tests\\bin\\Debug\\net9.0\\App.Tests.dll",
        "Build succeeded.",
        "    2 Warning(s)",
        "    0 Error(s)",
        "Time Elapsed 00:00:01.99",
    ] {
        assert!(body.lines().any(|l| l == kept), "{kept}");
    }
}

#[test]
fn every_distinct_error_and_warning_of_a_failed_build_stays() {
    let input = fixture("build-errors.stdout.txt");
    let body = body(&view(&input, &Policy::default()), &input);
    assert_eq!(count(&body, "error CS0103: The name 'total'"), 1);
    assert_eq!(count(&body, "error CS0103: The name 'missing'"), 1);
    assert_eq!(count(&body, "warning CS0219"), 1);
    for kept in ["Build FAILED.", "    1 Warning(s)", "    2 Error(s)"] {
        assert!(body.lines().any(|l| l == kept), "{kept}");
    }
}

#[test]
fn passing_tests_are_omitted_and_failures_stay_exact() {
    let input = fixture("test-failures.stdout.txt");
    assert_eq!(count(&input, "  Passed App.Tests."), 12);
    let body = body(&view(&input, &Policy::default()), &input);
    assert_eq!(count(&body, "  Passed "), 0);
    // Warnings that precede the test run are not a repeat and stay.
    assert_eq!(count(&body, "warning CS"), 2);
    for kept in [
        "  Failed App.Tests.UnitTest1.Broken [1 ms]",
        "  Failed App.Tests.UnitTest1.Test1 [< 1 ms]",
        "[xUnit.net 00:00:00.69]     App.Tests.UnitTest1.Broken [FAIL]",
        "Actual:   4",
        "Test Run Failed.",
        "Total tests: 14",
        "     Passed: 12",
        "     Failed: 2",
    ] {
        assert!(body.lines().any(|l| l == kept), "{kept}");
    }
    // The failure report, with its stack traces, is byte for byte what dotnet printed.
    let report = &input[input.find("  Failed App.Tests.UnitTest1.Broken").unwrap()..];
    assert!(body.ends_with(report));
}

#[test]
fn an_all_green_run_keeps_the_totals() {
    let input = fixture("test-passed.stdout.txt");
    assert_eq!(count(&input, "  Passed App.Tests."), 13);
    let body = body(&view(&input, &Policy::default()), &input);
    assert_eq!(count(&body, "  Passed "), 0);
    for kept in ["Test Run Successful.", "Total tests: 13", "     Passed: 13"] {
        assert!(body.lines().any(|l| l == kept), "{kept}");
    }
}

#[test]
fn kept_lines_stay_even_when_they_would_be_omitted() {
    let input = fixture("test-passed.stdout.txt");
    let policy = Policy {
        keep: vec!["Doubles(n: 9)".to_owned()],
        ..Policy::default()
    };
    let body = body(&view(&input, &policy), &input);
    assert_eq!(count(&body, "  Passed "), 1);
    assert_eq!(count(&body, "Doubles(n: 9)"), 1);
}

#[test]
fn a_diagnostic_is_only_a_repeat_after_the_build_result() {
    let diagnostic =
        |n: usize| format!("A.cs({n},1): warning CS0001: unused variable {n} [A.csproj]");
    let only_in_summary = "A.cs(99,1): warning CS0002: only in the summary [A.csproj]";
    // The same line twice before the result (two target frameworks) is information.
    let shown: Vec<String> = [1, 1, 2, 3, 4, 5, 6, 7, 8].map(diagnostic).to_vec();
    let again: Vec<String> = (1..=8).map(diagnostic).collect();
    let input = format!(
        "{}\nBuild succeeded.\n\n{}\n{only_in_summary}\n    9 Warning(s)\n",
        shown.join("\n"),
        again.join("\n")
    );
    let result = view(&input, &Policy::default());
    assert!(result.report.changed);
    let (_, body) = result.content.split_once('\n').unwrap();
    assert_eq!(
        body,
        format!(
            "{}\nBuild succeeded.\n\n{only_in_summary}\n    9 Warning(s)\n",
            shown.join("\n")
        )
    );
    assert_eq!(result.report.omitted_lines, 8);
}

#[test]
fn output_in_another_language_passes_through() {
    let input = "  Wiederherzustellende Projekte werden ermittelt...\n  Alle Projekte sind auf dem neuesten Stand.\nBuild succeeded.\n";
    let result = view(input, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, input);
}
