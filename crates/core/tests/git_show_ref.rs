use nikyu_core::{Format, Policy, Tokenizer, compact};

const LARGE: &str = include_str!("fixtures/git/show-ref-large.stdout.txt");
const SMALL: &str = include_str!("fixtures/git/show-ref-small.stdout.txt");
const ERROR: &str = include_str!("fixtures/git/show-ref-error.stderr.txt");
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_git_show_ref_and_preserves_important_head_and_tail() {
    let result = compact(
        LARGE,
        Format::GitShowRef,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(result.report.changed, "large show-ref must be compacted");
    // 103 lines total: 3 important (HEAD, refs/heads/dev, refs/heads/main) + 100 omittable -> 100 - 12 = 88 omitted.
    assert_eq!(result.report.omitted_lines, 88);
    // Important refs are preserved even when in the middle.
    assert!(result.content.contains(" HEAD\n"));
    assert!(result.content.contains(" refs/heads/dev\n"));
    assert!(result.content.contains(" refs/heads/main\n"));
    // First 8 and last 4 omittable refs are preserved.
    assert!(result.content.contains("refs/heads/feature/module-01"));
    assert!(result.content.contains("refs/heads/feature/module-08"));
    assert!(result.content.contains("refs/tags/v1.4.0\n"));
    assert!(result.content.contains("refs/tags/v1.4.0^{}\n"));
    assert!(result.content.contains("refs/tags/v1.5.0\n"));
    assert!(result.content.contains("refs/tags/v1.5.0^{}\n"));
    // Middle refs are omitted.
    assert!(!result.content.contains("refs/heads/feature/module-09"));
    assert!(!result.content.contains("refs/heads/feature/module-25"));
    assert!(!result.content.contains("refs/tags/v0.25.0"));
    assert!(!result.content.contains("refs/tags/v1.3.0^{}"));
    assert!(result.content.contains(HANDLE));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-show-ref large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(pct >= 80, "expected >= 80% o200k_base savings, got {pct}%");
}

#[test]
fn preserves_small_and_error_output_byte_for_byte() {
    for fixture in [SMALL, ERROR] {
        let result = compact(
            fixture,
            Format::GitShowRef,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, fixture);
    }
}

#[test]
fn supports_sha256_important_refs_keep_and_diagnostics() {
    let mut input = String::new();
    for i in 1..=15 {
        input.push_str(&format!("{:064x} refs/heads/topic-{i:02}\n", i));
    }
    input.push_str(&format!("{:064x} refs/heads/master\n", 100));
    input.push_str(&format!("{:064x} refs/heads/develop\n", 101));
    input.push_str("warning: ignoring broken ref refs/heads/broken\n");
    for i in 16..=30 {
        input.push_str(&format!("{:040x} refs/tags/v0.{i:02}.0\n", i));
    }

    let policy = Policy {
        keep: vec!["refs/tags/v0.20.0".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitShowRef,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(result.report.changed);
    // 30 non-important entries: 1 protected (v0.20.0) -> 29 omittable -> 29 - 12 = 17 omitted.
    assert_eq!(result.report.omitted_lines, 17);
    assert!(result.content.contains("refs/heads/master"));
    assert!(result.content.contains("refs/heads/develop"));
    assert!(result.content.contains("warning: ignoring broken ref"));
    assert!(result.content.contains("refs/tags/v0.20.0"));
    assert!(result.content.contains("refs/heads/topic-01"));
    assert!(result.content.contains("refs/heads/topic-08"));
    assert!(result.content.contains("refs/tags/v0.27.0"));
    assert!(result.content.contains("refs/tags/v0.30.0"));
    assert!(!result.content.contains("refs/heads/topic-12"));
    assert!(!result.content.contains("refs/tags/v0.22.0"));
}

#[test]
fn preserves_hash_only_tabbed_and_non_ref_output_byte_for_byte() {
    let hash_only = (1..=30)
        .map(|i| format!("{:040x}\n", i))
        .collect::<String>();
    let tabbed = (1..=30)
        .map(|i| format!("{:040x}\trefs/heads/topic-{i:02}\n", i))
        .collect::<String>();
    let non_ref = (1..=30)
        .map(|i| format!("{:040x} branch-{i:02}\n", i))
        .collect::<String>();

    for raw in [hash_only, tabbed, non_ref] {
        let result = compact(
            &raw,
            Format::GitShowRef,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}
