use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_real_git_ls_remote_and_preserves_important_refs() {
    let raw = include_str!("fixtures/git/ls-remote-large.stdout.txt");
    let result = compact(
        raw,
        Format::GitLsRemote,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(result.report.changed);
    assert!(result.report.omitted_lines >= 80);
    assert!(result.content.contains("\tHEAD\n"));
    assert!(result.content.contains("\trefs/heads/main\n"));
    assert!(result.content.contains("\trefs/heads/dev\n"));
    assert!(result.content.contains("\trefs/heads/develop\n"));
    assert!(result.content.contains("refs/heads/feature/task-01"));
    assert!(result.content.contains("refs/heads/feature/task-08"));
    assert!(result.content.contains("refs/tags/v1.0.19\n"));
    assert!(result.content.contains("refs/tags/v1.0.20^{}\n"));
    assert!(!result.content.contains("refs/heads/feature/task-20"));
    assert!(!result.content.contains("refs/tags/v0.1.10"));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-ls-remote large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(
        pct >= 80,
        "git-ls-remote large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens,
        result.report.emitted_tokens,
    );
}

#[test]
fn passes_through_small_and_error_fixtures_byte_for_byte() {
    for raw in [
        include_str!("fixtures/git/ls-remote-small.stdout.txt"),
        include_str!("fixtures/git/ls-remote-error.stderr.txt"),
    ] {
        let result = compact(
            raw,
            Format::GitLsRemote,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}

#[test]
fn preserves_from_header_keep_lines_diagnostics_and_important_refs() {
    let mut input = String::new();
    input.push_str("From https://example.com/org/repo.git\n");
    for i in 1..=15 {
        input.push_str(&format!("{:040x}\trefs/heads/topic-{i:02}\n", i));
    }
    input.push_str(&format!("{:040x}\trefs/heads/master\n", 900));
    input.push_str(&format!("{:040x}\trefs/heads/develop\n", 901));
    input.push_str("warning: redirecting to https://example.com/org/repo.git\n");
    for i in 16..=30 {
        input.push_str(&format!("{:040x}\trefs/tags/v0.{i:02}.0\n", i));
    }

    let policy = Policy {
        keep: vec!["refs/tags/v0.20.0".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitLsRemote,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(result.report.changed);
    // 30 non-important entries: 1 protected (v0.20.0) -> 29 omittable -> 29 - 12 = 17 omitted.
    assert_eq!(result.report.omitted_lines, 17);
    assert!(
        result
            .content
            .contains("From https://example.com/org/repo.git\n")
    );
    assert!(result.content.contains("refs/heads/master"));
    assert!(result.content.contains("refs/heads/develop"));
    assert!(result.content.contains("warning: redirecting to"));
    assert!(result.content.contains("refs/tags/v0.20.0"));
    assert!(result.content.contains("refs/heads/topic-01"));
    assert!(result.content.contains("refs/heads/topic-08"));
    assert!(result.content.contains("refs/tags/v0.27.0"));
    assert!(result.content.contains("refs/tags/v0.30.0"));
    assert!(!result.content.contains("refs/heads/topic-12"));
    assert!(!result.content.contains("refs/tags/v0.22.0"));
}

#[test]
fn preserves_symref_space_separated_and_non_ref_output_byte_for_byte() {
    let mut symref = String::from("ref: refs/heads/main\tHEAD\n");
    for i in 1..=30 {
        symref.push_str(&format!("{:040x}\trefs/heads/topic-{i:02}\n", i));
    }
    let space_separated = (1..=30)
        .map(|i| format!("{:040x} refs/heads/topic-{i:02}\n", i))
        .collect::<String>();
    let non_ref = (1..=30)
        .map(|i| format!("{:040x}\tbranch-{i:02}\n", i))
        .collect::<String>();

    for raw in [symref, space_separated, non_ref] {
        let result = compact(
            &raw,
            Format::GitLsRemote,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}
