use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, format: Format, policy: &Policy) -> Compacted {
    compact(input, format, Tokenizer::O200kBase, HANDLE, policy)
}

/// The emitted view after its recovery marker; checks that the view saves tokens.
fn body(result: &Compacted, input: &str) -> String {
    assert!(result.report.changed, "{}", result.report.reason);
    assert_eq!(result.source.as_deref(), Some(HANDLE));
    assert!(result.content.len() < input.len());
    assert!(result.report.emitted_tokens < result.report.original_tokens);
    assert_eq!(
        result.report.emitted_tokens,
        Tokenizer::O200kBase.count(&result.content)
    );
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

/// Every line of `expected` appears among `lines`, in the same order.
fn assert_in_order(expected: &[&str], lines: &[&str]) {
    let mut rest = lines.iter();
    for line in expected {
        assert!(rest.any(|l| l == line), "missing or out of order: {line:?}");
    }
}

/// Every emitted line is an original line or a Nikyu marker.
fn assert_only_original_lines(body: &str, input: &str) {
    for line in body.lines() {
        assert!(
            line.trim_start().starts_with("[nikyu: ") || input.lines().any(|l| l == line),
            "{line:?}"
        );
    }
}

fn is_npm_http_ok(line: &str) -> bool {
    line.starts_with("npm http cache ")
        || line.starts_with("npm http fetch GET 200 ")
        || line.starts_with("npm http fetch POST 200 ")
}

#[test]
fn npm_http_log_collapses_successful_requests_and_keeps_the_summary() {
    let input = fixture("npm/install-loglevel-http.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    let body = body(&result, &input);
    let requests = input.lines().filter(|l| is_npm_http_ok(l)).count();
    assert_eq!(requests, 174);
    // The explanation of the funding count below the summary is fixed npm text.
    let summary: Vec<&str> = input
        .lines()
        .filter(|l| !is_npm_http_ok(l) && *l != "  run `npm fund` for details")
        .collect();
    let mut expected = vec![format!(
        "[nikyu: {requests} successful npm http requests and cache hits omitted]"
    )];
    expected.extend(summary.iter().map(|l| l.to_string()));
    assert_eq!(body.lines().collect::<Vec<_>>(), expected);
    assert_eq!(result.report.omitted_lines, requests + 1);
}

#[test]
fn npm_failures_and_failed_requests_stay() {
    let input = fixture("npm/install-not-found.stderr.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    let evidence: Vec<&str> = input.lines().filter(|l| !is_npm_http_ok(l)).collect();
    assert!(
        evidence
            .iter()
            .any(|l| l.starts_with("npm http fetch GET 404 "))
    );
    assert!(
        evidence
            .iter()
            .filter(|l| l.starts_with("npm error"))
            .count()
            >= 8
    );
    assert_in_order(&evidence, &lines);
    assert_only_original_lines(&body, &input);
    // A protected request line splits the run and stays.
    let target = input
        .lines()
        .find(|l| is_npm_http_ok(l))
        .unwrap()
        .to_owned();
    let policy = Policy {
        keep: vec![target.clone()],
        ..Policy::default()
    };
    let kept = view(&input, Format::Npm, &policy).content;
    assert!(kept.lines().any(|l| l == target));
}

#[test]
fn pip_install_omits_progress_and_second_downloads_and_keeps_versions() {
    let input = fixture("pip/install.txt");
    let result = view(&input, Format::Pip, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    let omitted: Vec<&str> = input
        .lines()
        .filter(|l| l.starts_with("Downloading ") || l.starts_with("   ---"))
        .collect();
    assert_eq!(omitted.len(), 11);
    assert_eq!(result.report.omitted_lines, 11);
    let kept: Vec<&str> = input.lines().filter(|l| !omitted.contains(l)).collect();
    assert_eq!(lines, kept);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Successfully installed certifi-2026.11.20 "))
    );
    assert!(lines.contains(&"  Downloading requests-2.34.2-py3-none-any.whl.metadata (4.8 kB)"));
}

#[test]
fn pip_download_omits_cached_files_named_before_and_keeps_saved_paths() {
    let input = fixture("pip/download.stdout.txt");
    let result = view(&input, Format::Pip, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    let omitted: Vec<&str> = input
        .lines()
        .filter(|l| l.starts_with("Downloading ") || l.starts_with("Using cached "))
        .collect();
    assert_eq!(omitted.len(), 9);
    let kept: Vec<&str> = input.lines().filter(|l| !omitted.contains(l)).collect();
    assert_eq!(lines, kept);
    assert_eq!(lines.iter().filter(|l| l.starts_with("Saved ")).count(), 9);
    // A file that pip did not name before (older pip, no metadata line) stays.
    let old = "Collecting six\n  Downloading six-1.16.0-py2.py3-none-any.whl (11 kB)\nDownloading six-1.16.0-py2.py3-none-any.whl (11 kB)\nInstalling collected packages: six\nSuccessfully installed six-1.16.0\n";
    let result = view(old, Format::Pip, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, old);
}

/// Every (package version, message) pair of the deprecation warnings in `text`, with
/// how often it was reported. Reads both the original lines and the grouped ones.
fn deprecations(text: &str) -> std::collections::BTreeMap<(String, String), usize> {
    let mut found = std::collections::BTreeMap::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("npm warn deprecated ") else {
            continue;
        };
        let (specs, message) = rest.split_once(": ").unwrap();
        for spec in specs.split(", ") {
            let (name, count) = match spec.strip_suffix("x)").and_then(|s| s.rsplit_once(" (")) {
                Some((name, count)) => (name, count.parse().unwrap()),
                None => (spec, 1),
            };
            *found
                .entry((name.to_owned(), message.to_owned()))
                .or_default() += count;
        }
    }
    found
}

#[test]
fn npm_deprecations_state_each_message_once_and_keep_every_package_version() {
    let input = fixture("npm/install-deprecated.stderr.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    let body = body(&result, &input);
    // Nothing is lost: the same package versions with the same messages and counts.
    assert_eq!(deprecations(&body), deprecations(&input));
    assert_eq!(deprecations(&input).len(), 17);
    let before = input.lines().count();
    assert_eq!(result.report.omitted_lines, before - body.lines().count());
    assert_eq!(result.report.omitted_lines, 2);
    let line = "npm warn deprecated path-dirname@1.0.2, clone-buffer@1.0.0, default-resolution@2.0.0: Package no longer supported. Contact Support at https://www.npmjs.com/support for more info.";
    assert_eq!(body.lines().next(), Some(line));
    // A message that stands alone keeps its original line.
    assert!(
        body.lines()
            .any(|l| l == "npm warn deprecated rimraf@3.0.2: Rimraf versions prior to v4 are no longer supported")
    );
    assert_only_original_lines_or_grouped(&body, &input);
}

/// Every emitted line is an original line, a Nikyu marker or a grouped deprecation line.
fn assert_only_original_lines_or_grouped(body: &str, input: &str) {
    for line in body.lines() {
        assert!(
            line.starts_with("[nikyu: ")
                || line.starts_with("npm warn deprecated ") && line.contains(", ")
                || input.lines().any(|l| l == line),
            "{line:?}"
        );
    }
}

#[test]
fn npm_deprecations_count_a_version_reported_twice() {
    let input = fixture("npm/install-deprecated-duplicates.stderr.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    let body = body(&result, &input);
    assert_eq!(deprecations(&body), deprecations(&input));
    let glob = "Old versions of glob are not supported, and contain widely publicized security vulnerabilities, which have been fixed in the current version. Please update. Support for old versions may be purchased (at exorbitant rates) by contacting i@izs.me";
    assert!(
        body.lines().any(|l| l
            == format!("npm warn deprecated glob@7.2.3 (2x), glob@8.1.0, glob@10.5.0: {glob}"))
    );
    assert!(body.lines().any(|l| l
        == "npm warn deprecated npmlog@6.0.2, are-we-there-yet@3.0.1, gauge@4.0.4: This package is no longer supported."));
    assert_eq!(result.report.omitted_lines, 5);
}

#[test]
fn npm_deprecations_of_unique_messages_stay_and_protected_lines_split_a_run() {
    let unique = "npm warn deprecated a@1.0.0: first\nnpm warn deprecated b@2.0.0: second\nnpm warn deprecated c@3.0.0: third\n";
    let result = view(unique, Format::Npm, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, unique);
    let message = "This package is no longer supported. Use something else instead.";
    let repeated: String = [
        "a@1.0.0", "b@2.0.0", "c@3.0.0", "d@4.0.0", "e@5.0.0", "f@6.0.0",
    ]
    .iter()
    .map(|spec| format!("npm warn deprecated {spec}: {message}\n"))
    .collect();
    let grouped = view(&repeated, Format::Npm, &Policy::default());
    assert!(grouped.content.ends_with(&format!(
        "npm warn deprecated a@1.0.0, b@2.0.0, c@3.0.0, d@4.0.0, e@5.0.0, f@6.0.0: {message}\n"
    )));
    // A protected line is never merged into another one.
    let policy = Policy {
        keep: vec!["c@3.0.0".to_owned()],
        ..Policy::default()
    };
    let kept = view(&repeated, Format::Npm, &policy).content;
    assert!(
        kept.lines()
            .any(|l| l.starts_with("npm warn deprecated c@3.0.0: "))
    );
    assert!(kept.lines().any(|l| l.contains("a@1.0.0, b@2.0.0: ")));
    assert!(
        kept.lines()
            .any(|l| l.contains("d@4.0.0, e@5.0.0, f@6.0.0: "))
    );
    // CRLF line breaks stay CRLF.
    let crlf = repeated.replace('\n', "\r\n");
    let result = view(&crlf, Format::Npm, &Policy::default());
    assert!(result.report.changed);
    assert!(result.content.ends_with("instead.\r\n"));
    // The marker line has a plain line break; the lines below it keep their own.
    let (_, lines) = result.content.split_once('\n').unwrap();
    assert_eq!(lines.matches('\n').count(), lines.matches("\r\n").count());
}

#[test]
fn npm_install_summary_drops_the_fixed_funding_and_audit_advice() {
    let input = fixture("npm/install-deprecated.stdout.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    let body = body(&result, &input);
    let lines: Vec<&str> = body.lines().collect();
    for kept in [
        "added 493 packages, and audited 494 packages in 5s",
        "43 packages are looking for funding",
        "25 vulnerabilities (17 moderate, 6 high, 2 critical)",
    ] {
        assert!(lines.contains(&kept), "{kept}");
    }
    for dropped in [
        "  run `npm fund` for details",
        "  npm audit fix",
        "  npm audit fix --force",
        "Run `npm audit` for details.",
        "a different dependency.",
    ] {
        assert!(!lines.contains(&dropped), "{dropped}");
    }
    assert_eq!(result.report.omitted_lines, 11);
    assert_only_original_lines(&body, &input);
    // A hint without a funding line before it, and a protected line, stay.
    let other =
        "added 1 package in 1s\n\n  run `npm fund` for details\nTo address all issues, run:\n";
    assert!(!view(other, Format::Npm, &Policy::default()).report.changed);
    let policy = Policy {
        keep: vec!["npm audit fix --force".to_owned()],
        ..Policy::default()
    };
    let kept = view(&input, Format::Npm, &policy).content;
    assert!(kept.lines().any(|l| l == "  npm audit fix --force"));
}

#[test]
fn npm_default_output_without_repetition_passes_through() {
    // An install of one package: the funding hint alone is not worth a marker.
    let small = "\nadded 82 packages in 2s\n\n20 packages are looking for funding\n  run `npm fund` for details\n";
    let result = view(small, Format::Npm, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, small);
    // An ERESOLVE report has nothing that repeats.
    let input = fixture("npm/install-peer-conflict.stderr.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    assert!(!result.report.changed);
    assert_eq!(result.content, input);
}

#[test]
fn npm_build_failure_keeps_every_error_and_cleanup_line() {
    let input = fixture("npm/install-native-build-failure.stderr.txt");
    let result = view(&input, Format::Npm, &Policy::default());
    let body = body(&result, &input);
    assert_eq!(deprecations(&body), deprecations(&input));
    let not_deprecated = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| !l.starts_with("npm warn deprecated ") && !l.starts_with("[nikyu: "))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(not_deprecated(&body), not_deprecated(&input));
    assert!(
        body.lines()
            .any(|l| l.starts_with("npm error gyp ERR! stack SyntaxError"))
    );
    assert!(body.lines().any(|l| l.starts_with("npm error code 1")));
}
