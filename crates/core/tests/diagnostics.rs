//! tsc, mypy and ESLint on real captured output (see tests/fixtures/*/README.md).
use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, format: Format, policy: &Policy) -> Compacted {
    compact(input, format, Tokenizer::O200kBase, HANDLE, policy)
}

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

/// Every diagnostic as (location, message), whether it is on a line of its own or in a
/// grouped line ("<message> [3x: <location>; <location>; <location>]").
fn tsc_like(text: &str, split: fn(&str) -> Option<(&str, &str)>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some((message, group)) = line.strip_suffix(']').and_then(|l| l.rsplit_once(" ["))
            && let Some((count, locs)) = group.split_once("x: ")
            && let Ok(count) = count.parse::<usize>()
        {
            let locs: Vec<&str> = locs.split("; ").collect();
            assert_eq!(locs.len(), count, "{line}");
            out.extend(locs.iter().map(|l| ((*l).to_owned(), message.to_owned())));
            continue;
        }
        if let Some((loc, message)) = split(line) {
            out.push((loc.to_owned(), message.to_owned()));
        }
    }
    out.sort();
    out
}

fn split_tsc(line: &str) -> Option<(&str, &str)> {
    let end = line.find("): ")? + 1;
    (line[end + 2..].starts_with("error TS") || line[end + 2..].starts_with("warning TS"))
        .then(|| (&line[..end], &line[end + 2..]))
}

fn split_mypy(line: &str) -> Option<(&str, &str)> {
    let (loc, message) = line.split_once(": ")?;
    (message.starts_with("error: ") || message.starts_with("warning: ")).then_some((loc, message))
}

fn lines_of(text: &str, pick: impl Fn(&str) -> bool) -> Vec<&str> {
    text.lines().filter(|l| pick(l)).collect()
}

#[test]
fn tsc_names_every_location_of_a_repeated_message_once_in_one_line() {
    for name in ["tsc/errors.stdout.txt", "tsc/npm-run-build.stdout.txt"] {
        let input = fixture(name);
        let result = view(&input, Format::Tsc, &Policy::default());
        let body = emitted(&result);
        let before = tsc_like(&input, split_tsc);
        assert_eq!(before.len(), 80, "{name}");
        assert_eq!(
            tsc_like(&body, split_tsc),
            before,
            "{name}: every diagnostic stays"
        );
        // Eight files, one message each: 8x for most messages, 16x for the one that
        // appears twice per file.
        assert!(body.contains("[16x: src/auth.ts(8,9); src/auth.ts(13,9); src/billing.ts(8,9);"));
        assert!(body.contains(
            "error TS7006: Parameter 'raw' implicitly has an 'any' type. [8x: src/auth.ts(6,27); src/billing.ts(6,30);"
        ));
        // Messages that differ per file (the module name) stay as printed.
        assert!(body.lines().any(|l| l
            == "src/auth.ts(4,20): error TS2307: Cannot find module '../shared/helper-auth' or its corresponding type declarations."));
        // The npm banner and everything else that is not a diagnostic is unchanged.
        let other = |text: &str| {
            lines_of(text, |l| split_tsc(l).is_none() && !l.contains("x: src/"))
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(other(&input), other(&body), "{name}");
    }
}

#[test]
fn tsc_leaves_a_diagnostic_with_a_continuation_where_it_was() {
    let input = fixture("tsc/errors-multiline.stdout.txt");
    let result = view(&input, Format::Tsc, &Policy::default());
    let body = emitted(&result);
    // The four function-type errors have two indented lines each and stay verbatim.
    for file in ["cart", "invoice", "refund", "shipping"] {
        let at = body
            .find(&format!(
                "src/{file}.ts(5,14): error TS2322: Type '(a: string) => string'"
            ))
            .unwrap_or_else(|| panic!("{file}"));
        let block: Vec<&str> = body[at..].lines().take(3).collect();
        assert_eq!(
            block[1..],
            [
                "  Types of parameters 'a' and 'a' are incompatible.",
                "    Type 'number' is not assignable to type 'string'.",
            ],
            "{file}"
        );
    }
    // The single-line messages are grouped.
    assert!(body.contains(
        "error TS2741: Property 'email' is missing in type '{ id: number; name: string; }' but required in type 'User'. [4x: src/cart.ts(3,43); src/invoice.ts(3,46); src/refund.ts(3,45); src/shipping.ts(3,47)]"
    ));
    let before = tsc_like(&input, split_tsc);
    assert_eq!(tsc_like(&body, split_tsc), before);
    assert_eq!(before.len(), 20);
}

#[test]
fn tsc_leaves_a_kept_line_and_fewer_than_three_repeats_alone() {
    let input = fixture("tsc/errors.stdout.txt");
    let policy = Policy {
        keep: vec!["src/billing.ts(6,30)".to_owned()],
        ..Policy::default()
    };
    let body = emitted(&view(&input, Format::Tsc, &policy));
    let kept = "src/billing.ts(6,30): error TS7006: Parameter 'raw' implicitly has an 'any' type.";
    assert!(body.lines().any(|l| l == kept));
    assert!(body.contains("an 'any' type. [7x: src/auth.ts(6,27); src/cache.ts(6,28);"));
    assert_eq!(tsc_like(&body, split_tsc), tsc_like(&input, split_tsc));
    // Two diagnostics with the same message are not grouped.
    let two: String = input
        .lines()
        .filter(|l| l.contains("TS2307") && l.contains("'./missing-config'"))
        .filter(|l| l.starts_with("src/auth.ts") || l.starts_with("src/billing.ts"))
        .fold(String::new(), |acc, l| acc + l + "\n");
    assert_eq!(two.lines().count(), 2);
    let result = view(&two, Format::Tsc, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, two);
}

#[test]
fn mypy_groups_errors_and_keeps_an_error_that_has_notes() {
    let input = fixture("mypy/errors.stdout.txt");
    let result = view(&input, Format::Mypy, &Policy::default());
    let body = emitted(&result);
    assert_eq!(tsc_like(&body, split_mypy), tsc_like(&input, split_mypy));
    assert_eq!(tsc_like(&input, split_mypy).len(), 24);
    assert!(body.lines().any(|l| l
        == "error: Library stubs not installed for \"requests\"  [import-untyped] [3x: pkg\\users.py:1; pkg\\reports.py:1; pkg\\orders.py:1]"));
    // The two errors with notes, their notes and the totals are verbatim and in order.
    let tail: Vec<&str> = body.lines().rev().take(8).collect();
    assert_eq!(
        tail[0],
        "Found 24 errors in 4 files (checked 5 source files)"
    );
    let notes = lines_of(&body, |l| l.contains(": note: "));
    assert_eq!(notes, lines_of(&input, |l| l.contains(": note: ")));
    let lines: Vec<&str> = body.lines().collect();
    let at = lines
        .iter()
        .position(|l| *l == "pkg\\billing.py:1: error: Library stubs not installed for \"requests\"  [import-untyped]")
        .unwrap();
    assert!(lines[at + 1].starts_with("pkg\\billing.py:1: note: Hint: "));
    assert!(lines[at + 3].ends_with("#missing-imports"));
}

/// Every problem as (file, location, text without padding), grouped lines expanded.
fn eslint_problems(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut file = String::new();
    for line in text.lines() {
        if !line.starts_with(' ') {
            if !line.is_empty() && !line.starts_with('✖') {
                file = line.to_owned();
            }
            continue;
        }
        let normal = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let (locs, rest) = match line.trim_start().split_once("  ") {
            Some((locs, rest)) if locs.split(", ").all(|l| l.contains(':')) => (locs, rest),
            _ => continue,
        };
        let rest = match rest
            .trim_end()
            .strip_suffix("x]")
            .and_then(|r| r.rsplit_once(" ["))
        {
            Some((r, _)) => r,
            None => rest,
        };
        for loc in locs.split(", ") {
            out.push((file.clone(), loc.to_owned(), normal(rest)));
        }
    }
    out.sort();
    out
}

#[test]
fn eslint_groups_a_message_within_a_file_and_never_across_files() {
    for name in [
        "eslint/stylish.stdout.txt",
        "eslint/npm-run-lint.stdout.txt",
    ] {
        let input = fixture(name);
        let result = view(&input, Format::Eslint, &Policy::default());
        let body = emitted(&result);
        let before = eslint_problems(&input);
        assert_eq!(before.len(), 88, "{name}");
        assert_eq!(
            eslint_problems(&body),
            before,
            "{name}: every problem stays"
        );
        // The same message in six files is not merged: each file keeps its own line.
        assert_eq!(
            body.lines()
                .filter(|l| l.contains("'fs' is defined but never used"))
                .count(),
            6,
            "{name}"
        );
        // Fourteen console statements of one file become two lines.
        assert!(
            body.lines().any(|l| l.starts_with("   2:1, 3:1, 4:1, 5:1, 6:1, 7:1, 8:1, 9:1, 10:1, 11:1, 12:1, 13:1, 14:1, 15:1  warning  Unexpected console statement")
                && l.ends_with(" [14x]")),
            "{name}"
        );
        // The file headers, the totals and the fix hint are unchanged.
        for kept in [
            "C:\\work\\proj-lint\\src\\noisy.js",
            "✖ 88 problems (62 errors, 26 warnings)",
            "  0 errors and 6 warnings potentially fixable with the `--fix` option.",
        ] {
            assert!(body.lines().any(|l| l == kept), "{name}: {kept}");
        }
    }
}

#[test]
fn eslint_output_without_a_repeat_in_a_file_is_unchanged() {
    let input = fixture("eslint/stylish.stdout.txt");
    // Only the first two files: every message appears once per file.
    let start = input.find("C:\\work\\proj-lint\\src\\noisy.js").unwrap();
    let head = &input[..start];
    let result = view(head, Format::Eslint, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, head);
}

#[test]
fn a_kept_eslint_line_is_not_grouped() {
    let input = fixture("eslint/stylish.stdout.txt");
    let policy = Policy {
        keep: vec!["  9:1 ".to_owned()],
        ..Policy::default()
    };
    let body = emitted(&view(&input, Format::Eslint, &policy));
    assert!(
        body.lines()
            .any(|l| l.starts_with("   9:1   warning  Unexpected console statement"))
    );
    assert!(body.lines().any(|l| l.ends_with(" no-console [13x]")));
    assert_eq!(eslint_problems(&body), eslint_problems(&input));
}
