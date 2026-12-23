//! pnpm, yarn and bun on real captured output (see tests/fixtures/*/README.md).
use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};
use std::collections::HashMap;

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, format: Format, policy: &Policy) -> Compacted {
    compact(input, format, Tokenizer::O200kBase, HANDLE, policy)
}

/// The emitted view after its recovery marker; checks that it saves tokens and that the
/// marker counts the omitted lines.
fn emitted(result: &Compacted) -> String {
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
    body.to_owned()
}

fn is_progress(line: &str) -> bool {
    line.starts_with("Progress: resolved ")
}

#[test]
fn pnpm_keeps_the_last_progress_line_and_every_other_line() {
    for name in [
        "pnpm/install-small.stdout.txt",
        "pnpm/install-legacy-v12.stdout.txt",
        "pnpm/install-legacy-v9.stdout.txt",
    ] {
        let input = fixture(name);
        let last = input.lines().rfind(|l| is_progress(l)).unwrap();
        assert!(last.ends_with(", done"), "{name}");
        let result = view(&input, Format::Pnpm, &Policy::default());
        let body = emitted(&result);
        // The summary line of the install is the only progress line left.
        assert_eq!(body.lines().filter(|l| is_progress(l)).count(), 1, "{name}");
        assert!(body.lines().any(|l| l == last), "{name}");
        // Nothing but progress lines and the bar of "+" and "↓" characters is gone.
        let expected: Vec<&str> = input
            .lines()
            .filter(|l| !is_progress(l) || *l == last)
            .filter(|l| !(l.len() >= 10 && l.chars().all(|c| "+-↓↑".contains(c))))
            .collect();
        assert_eq!(body.lines().collect::<Vec<_>>(), expected, "{name}");
        assert_eq!(
            result.report.omitted_lines,
            input.lines().count() - expected.len()
        );
    }
}

#[test]
fn pnpm_keeps_the_context_of_the_install() {
    let input = fixture("pnpm/install-legacy-v9.stdout.txt");
    let body = emitted(&view(&input, Format::Pnpm, &Policy::default()));
    for kept in [
        "\u{2009}WARN\u{2009} deprecated rimraf@3.0.2: Rimraf versions prior to v4 are no longer supported",
        "Packages: +786",
        "devDependencies:",
        "+ webpack 4.46.0 (5.113.0 is available)",
        "Done in 1m 4.3s using pnpm v9.15.9",
    ] {
        assert!(body.lines().any(|l| l == kept), "{kept}");
    }
    let input = fixture("pnpm/install-legacy-v12.stdout.txt");
    let body = emitted(&view(&input, Format::Pnpm, &Policy::default()));
    assert!(body.contains("✗ 27 packages are deprecated: "));
    assert!(body.contains("Done in 1m 13.8s using pnpm v12.29.0"));
}

#[test]
fn a_kept_progress_line_and_the_other_output_of_a_run_stay() {
    let input = fixture("pnpm/install-legacy-v12.stdout.txt");
    let policy = Policy {
        keep: vec!["reused 110, downloaded 681, added 661".to_owned()],
        ..Policy::default()
    };
    let body = emitted(&view(&input, Format::Pnpm, &policy));
    assert_eq!(body.lines().filter(|l| is_progress(l)).count(), 2);
    assert!(body.contains("reused 110, downloaded 681, added 661\n"));
}

/// The deprecation warnings of a yarn classic install as (spec, message), in order.
fn yarn_warnings(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("warning ") else {
            continue;
        };
        // "<spec>, <spec> (2x): <message>" or "<spec>: <message>"; a spec ends in
        // "@<version>" and the message follows the first ": " after it.
        let (specs, message) = rest.split_once(": ").unwrap();
        for spec in specs.split(", ") {
            let (spec, times) = match spec.strip_suffix("x)").and_then(|s| s.rsplit_once(" (")) {
                Some((spec, n)) => (spec, n.parse().unwrap()),
                None => (spec, 1),
            };
            for _ in 0..times {
                out.push((spec.to_owned(), message.to_owned()));
            }
        }
    }
    out
}

#[test]
fn yarn_states_each_deprecation_message_once_with_every_dependency_path() {
    let input = fixture("yarn/install-classic-legacy.stdout.txt");
    let result = view(&input, Format::Yarn, &Policy::default());
    let body = emitted(&result);
    let mut before = yarn_warnings(&input);
    let mut after = yarn_warnings(&body);
    assert_eq!(before.len(), 42);
    before.sort();
    after.sort();
    assert_eq!(before, after, "every path and message stays");
    // The glob message is stated once for the 8 paths that carry it.
    let glob = "Old versions of glob are not supported";
    assert_eq!(input.lines().filter(|l| l.contains(glob)).count(), 8);
    assert_eq!(body.lines().filter(|l| l.contains(glob)).count(), 1);
    // The other lines are untouched and keep their order.
    let others = |text: &str| {
        text.lines()
            .filter(|l| !l.starts_with("warning "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(others(&input), others(&body));
    // One line per message at most; the order of the messages is the first occurrence.
    let messages: Vec<&str> = body
        .lines()
        .filter_map(|l| l.strip_prefix("warning ")?.split_once(": ").map(|(_, m)| m))
        .collect();
    let mut distinct = messages.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(messages.len(), distinct.len());
}

#[test]
fn yarn_output_without_repeated_messages_is_unchanged() {
    for name in [
        "yarn/install-classic-small.stdout.txt",
        "yarn/install-berry-legacy.stdout.txt",
    ] {
        let input = fixture(name);
        let result = view(&input, Format::Yarn, &Policy::default());
        assert!(!result.report.changed, "{name}");
        assert_eq!(result.content, input, "{name}");
    }
}

#[test]
fn a_kept_yarn_warning_is_not_grouped() {
    let input = fixture("yarn/install-classic-legacy.stdout.txt");
    let kept = "warning jest > @jest/core > jest-runtime > glob@7.2.3: Old versions of glob";
    let policy = Policy {
        keep: vec![kept.to_owned()],
        ..Policy::default()
    };
    let body = emitted(&view(&input, Format::Yarn, &policy));
    assert!(body.lines().any(|l| l.starts_with(kept)));
}

#[test]
fn bun_omits_only_the_lines_of_passing_tests() {
    for (name, omitted) in [
        ("bun/test-pass.stdout.txt", 25),
        ("bun/test-fail.stdout.txt", 25),
    ] {
        let input = fixture(name);
        let result = view(&input, Format::Bun, &Policy::default());
        let body = emitted(&result);
        let expected: Vec<&str> = input
            .lines()
            .filter(|l| !l.starts_with("(pass) "))
            .collect();
        assert_eq!(body.lines().collect::<Vec<_>>(), expected, "{name}");
        assert_eq!(result.report.omitted_lines, omitted, "{name}");
    }
}

#[test]
fn bun_preserves_skips_todos_failures_and_syntax_errors() {
    let mixed = fixture("bun/test-skip-todo.txt");
    let res = view(&mixed, Format::Bun, &Policy::default());
    let body = emitted(&res);
    assert_eq!(res.report.omitted_lines, 15);
    assert!(body.contains("(skip) math > skipped check"));
    assert!(body.contains("(todo) math > todo check"));
    assert!(body.contains("(fail) math > fails on mismatch [0.25ms]"));
    assert!(body.contains("error: expect(received).toBe(expected)"));
    assert!(body.contains("Expected: 5"));
    assert!(body.contains("Received: 4"));
    assert!(body.contains("Ran 18 tests across 1 file."));

    let syntax = fixture("bun/test-syntax-error.txt");
    let syn_res = view(&syntax, Format::Bun, &Policy::default());
    assert!(!syn_res.report.changed);
    assert_eq!(syn_res.content, syntax);
}

#[test]
fn bun_failures_stay_complete() {
    let input = fixture("bun/test-fail.stdout.txt");
    let body = emitted(&view(&input, Format::Bun, &Policy::default()));
    for kept in [
        "(fail) broken > fails on math [0.66ms]",
        "(fail) broken > fails on text [0.49ms]",
        "error: expect(received).toBe(expected)",
        "Expected to contain: \"z\"",
        "2 tests failed:",
        " 25 pass",
        " 2 fail",
        "Ran 27 tests across 6 files. [14.00ms]",
    ] {
        assert!(body.lines().any(|l| l == kept), "{kept}");
    }
    let counts = |text: &str| {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for line in text.lines().filter(|l| l.starts_with("(fail)")) {
            *counts.entry(line.to_owned()).or_default() += 1;
        }
        counts
    };
    assert_eq!(counts(&input), counts(&body));
}

#[test]
fn bun_install_output_is_unchanged() {
    for name in [
        "bun/install-small.stdout.txt",
        "bun/install-legacy.stdout.txt",
    ] {
        let input = fixture(name);
        assert_eq!(view(&input, Format::Bun, &Policy::default()).content, input);
    }
}
