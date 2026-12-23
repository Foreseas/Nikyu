use nikyu_core::{Format, Policy, Tokenizer, compact};

const LARGE: &str = include_str!("fixtures/git/remote-v-large.stdout.txt");
const SMALL: &str = include_str!("fixtures/git/remote-v-small.stdout.txt");
const ERROR: &str = include_str!("fixtures/git/remote-v-error.stderr.txt");
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_git_remote_v_and_preserves_origin_upstream_and_head_tail() {
    let result = compact(
        LARGE,
        Format::GitRemote,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(result.report.changed, "large remote list must be compacted");
    assert_eq!(result.report.omitted_lines, 64);
    // origin and upstream (fetch & push) are always preserved.
    assert!(
        result
            .content
            .contains("origin\thttps://example.invalid/org/service-core.git (fetch)")
    );
    assert!(
        result
            .content
            .contains("origin\thttps://example.invalid/org/service-core.git (push)")
    );
    assert!(
        result
            .content
            .contains("upstream\thttps://example.invalid/upstream/service-core.git (fetch)")
    );
    assert!(
        result
            .content
            .contains("upstream\thttps://example.invalid/upstream/service-core.git (push)")
    );
    // First 8 and last 4 remaining normal lines are preserved.
    assert!(result.content.contains("mirror-01\t"));
    assert!(result.content.contains("mirror-04\t"));
    assert!(result.content.contains("mirror-37\t"));
    assert!(result.content.contains("mirror-38\t"));
    // Middle normal entries are omitted.
    assert!(!result.content.contains("mirror-10\t"));
    assert!(!result.content.contains("mirror-25\t"));
    assert!(result.content.contains(HANDLE));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-remote large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(pct >= 65, "expected >= 65% o200k_base savings, got {pct}%");
}

#[test]
fn preserves_small_and_error_output_byte_for_byte() {
    for fixture in [SMALL, ERROR] {
        let result = compact(
            fixture,
            Format::GitRemote,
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
fn preserves_middle_origin_upstream_keep_and_diagnostics() {
    let mut input = String::new();
    for i in 1..=10 {
        input.push_str(&format!(
            "a-{i:02}\thttps://example.invalid/a/{i:02}.git (fetch)\n"
        ));
        input.push_str(&format!(
            "a-{i:02}\thttps://example.invalid/a/{i:02}.git (push)\n"
        ));
    }
    input.push_str("warning: remote 'a-10' has multiple push URLs\n");
    input.push_str("origin\thttps://example.invalid/org/repo.git (fetch)\n");
    input.push_str("origin\thttps://example.invalid/org/repo.git (push)\n");
    input.push_str("upstream\thttps://example.invalid/up/repo.git (fetch)\n");
    input.push_str("upstream\thttps://example.invalid/up/repo.git (push)\n");
    for i in 1..=10 {
        input.push_str(&format!(
            "z-{i:02}\thttps://example.invalid/z/{i:02}.git (fetch)\n"
        ));
        input.push_str(&format!(
            "z-{i:02}\thttps://example.invalid/z/{i:02}.git (push)\n"
        ));
    }

    let policy = Policy {
        keep: vec!["z-03".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitRemote,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(result.report.changed);
    // 40 normal lines total: 2 protected (z-03 fetch/push) -> 38 omittable -> 38 - 12 = 26 omitted.
    assert_eq!(result.report.omitted_lines, 26);
    assert!(
        result
            .content
            .contains("warning: remote 'a-10' has multiple push URLs")
    );
    assert!(
        result
            .content
            .contains("origin\thttps://example.invalid/org/repo.git (fetch)")
    );
    assert!(
        result
            .content
            .contains("upstream\thttps://example.invalid/up/repo.git (push)")
    );
    assert!(
        result
            .content
            .contains("z-03\thttps://example.invalid/z/03.git (fetch)")
    );
    assert!(
        result
            .content
            .contains("z-03\thttps://example.invalid/z/03.git (push)")
    );
    assert!(result.content.contains("a-01\t"));
    assert!(result.content.contains("a-04\t"));
    assert!(result.content.contains("z-09\t"));
    assert!(result.content.contains("z-10\t"));
    assert!(!result.content.contains("a-08\t"));
    assert!(!result.content.contains("z-05\t"));
}

#[test]
fn preserves_non_verbose_nul_and_non_remote_output_byte_for_byte() {
    let bare_names = (1..=30)
        .map(|i| format!("mirror-{i:02}\n"))
        .collect::<String>();
    let nul_delimited = (1..=30)
        .map(|i| format!("mirror-{i:02}\thttps://example.invalid/m/{i:02}.git (fetch)\0"))
        .collect::<String>();
    let non_remote = (1..=30)
        .map(|i| format!("* remote mirror-{i:02}\n"))
        .collect::<String>();

    for raw in [bare_names, nul_delimited, non_remote] {
        let result = compact(
            &raw,
            Format::GitRemote,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}
