use nikyu_core::{Format, Policy, Tokenizer, compact};

const LARGE: &str = include_str!("fixtures/git/ls-tree-large.stdout.txt");
const SMALL: &str = include_str!("fixtures/git/ls-tree-small.stdout.txt");
const ERROR: &str = include_str!("fixtures/git/ls-tree-error.stderr.txt");
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_git_ls_tree_and_preserves_head_and_tail() {
    let result = compact(
        LARGE,
        Format::GitLsTree,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(result.report.changed, "large ls-tree must be compacted");
    assert_eq!(result.report.omitted_lines, 84);
    // First 8 and last 4 lines are preserved.
    assert!(result.content.contains("docs/guide_01.md"));
    assert!(result.content.contains("docs/guide_08.md"));
    assert!(result.content.contains("tests/case_07.rs"));
    assert!(result.content.contains("tests/case_10.rs"));
    // Middle entries are omitted.
    assert!(!result.content.contains("docs/guide_09.md"));
    assert!(!result.content.contains("src/core/mod_15.rs"));
    assert!(!result.content.contains("tests/case_06.rs"));
    assert!(result.content.contains(HANDLE));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-ls-tree large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(pct >= 80, "expected >= 80% o200k_base savings, got {pct}%");
}

#[test]
fn preserves_small_and_error_output_byte_for_byte() {
    for fixture in [SMALL, ERROR] {
        let result = compact(
            fixture,
            Format::GitLsTree,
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
fn supports_long_format_sha256_keep_and_diagnostics() {
    let mut input = String::new();
    for i in 1..=15 {
        input.push_str(&format!(
            "100644 blob {:040x}     {:>3}\tsrc/file_{i:02}.rs\n",
            i,
            i * 10
        ));
    }
    input.push_str("warning: sparse index mismatch\n");
    for i in 16..=30 {
        let kind = if i == 16 { "tree" } else { "blob" };
        let mode = if i == 16 { "040000" } else { "100644" };
        let size = if i == 16 { "-" } else { "42" };
        input.push_str(&format!(
            "{mode} {kind} {:064x}       {size}\tsrc/file_{i:02}.rs\n",
            i
        ));
    }

    let policy = Policy {
        keep: vec!["src/file_20.rs".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitLsTree,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(result.report.changed);
    // 30 entries total: 1 protected (src/file_20.rs) -> 29 omittable -> 29 - 12 = 17 omitted.
    assert_eq!(result.report.omitted_lines, 17);
    assert!(result.content.contains("warning: sparse index mismatch"));
    assert!(result.content.contains("src/file_20.rs"));
    assert!(result.content.contains("src/file_01.rs"));
    assert!(result.content.contains("src/file_08.rs"));
    assert!(result.content.contains("src/file_27.rs"));
    assert!(result.content.contains("src/file_30.rs"));
    assert!(!result.content.contains("src/file_12.rs"));
    assert!(!result.content.contains("src/file_22.rs"));
}

#[test]
fn preserves_nul_name_only_and_non_tree_output_byte_for_byte() {
    let nul_delimited = (1..=30)
        .map(|i| format!("100644 blob {:040x}\tsrc/file_{i:02}.rs\0", i))
        .collect::<String>();
    let name_only = (1..=30)
        .map(|i| format!("src/file_{i:02}.rs\n"))
        .collect::<String>();
    let non_tree = (1..=30)
        .map(|i| format!("commit {:040x}\n", i))
        .collect::<String>();

    for raw in [nul_delimited, name_only, non_tree] {
        let result = compact(
            &raw,
            Format::GitLsTree,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}
