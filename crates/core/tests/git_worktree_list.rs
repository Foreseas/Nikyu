use nikyu_core::{Format, Policy, Tokenizer, compact};

const LARGE: &str = include_str!("fixtures/git/worktree-list-large.stdout.txt");
const SMALL: &str = include_str!("fixtures/git/worktree-list-small.stdout.txt");
const ERROR: &str = include_str!("fixtures/git/worktree-list-error.stderr.txt");
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_git_worktree_list_and_preserves_main_special_and_head_tail() {
    let result = compact(
        LARGE,
        Format::GitWorktreeList,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(
        result.report.changed,
        "large worktree list must be compacted"
    );
    assert_eq!(result.report.omitted_lines, 33);
    // Main worktree (first entry) is always preserved.
    assert!(result.content.contains("/tmp/repo        9f85d96 [main]"));
    // First 8 and last 4 remaining normal entries are preserved.
    assert!(result.content.contains("/tmp/repo-wt-06"));
    assert!(result.content.contains("/tmp/repo-wt-12"));
    assert!(result.content.contains("/tmp/repo-wt-47"));
    assert!(result.content.contains("/tmp/repo-wt-5 "));
    // Special entries (detached HEAD, locked, prunable) in the middle are preserved.
    assert!(
        result
            .content
            .contains("/tmp/repo-wt-15  1e06def (detached HEAD)")
    );
    assert!(
        result
            .content
            .contains("/tmp/repo-wt-22  9f85d96 [feat/wt-22] locked")
    );
    assert!(
        result
            .content
            .contains("/tmp/repo-wt-32  1e06def (detached HEAD)")
    );
    assert!(
        result
            .content
            .contains("/tmp/repo-wt-38  9f85d96 [feat/wt-38] prunable")
    );
    // Normal middle entries are omitted.
    assert!(!result.content.contains("/tmp/repo-wt-20"));
    assert!(!result.content.contains("/tmp/repo-wt-30"));
    assert!(result.content.contains(HANDLE));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-worktree-list large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(pct >= 55, "expected >= 55% o200k_base savings, got {pct}%");
}

#[test]
fn preserves_small_and_error_output_byte_for_byte() {
    for fixture in [SMALL, ERROR] {
        let result = compact(
            fixture,
            Format::GitWorktreeList,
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
fn preserves_bare_keep_patterns_diagnostics_and_paths_with_spaces() {
    let mut input = String::from("/tmp/my bare repo.git  (bare)\n");
    for i in 1..=25 {
        if i == 12 {
            input.push_str("warning: worktree '/tmp/my repo/wt-12' is missing\n");
        }
        input.push_str(&format!(
            "/tmp/my repo/wt-{i:02}  deadbee [feat/wt-{i:02}]\n"
        ));
    }

    let policy = Policy {
        keep: vec!["wt-18".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitWorktreeList,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(result.report.changed);
    assert_eq!(result.report.omitted_lines, 12);
    assert!(result.content.contains("/tmp/my bare repo.git  (bare)"));
    assert!(
        result
            .content
            .contains("warning: worktree '/tmp/my repo/wt-12' is missing")
    );
    assert!(
        result
            .content
            .contains("/tmp/my repo/wt-18  deadbee [feat/wt-18]")
    );
    assert!(!result.content.contains("/tmp/my repo/wt-15"));
}

#[test]
fn preserves_porcelain_tab_nul_and_non_worktree_output_byte_for_byte() {
    let porcelain = (1..=20)
        .map(|i| {
            format!(
                "worktree /tmp/repo-wt-{i:02}\nHEAD 0123456789abcdef0123456789abcdef01234567\nbranch refs/heads/feat/wt-{i:02}\n\n"
            )
        })
        .collect::<String>();
    let tab_delimited = (1..=20)
        .map(|i| format!("/tmp/repo-wt-{i:02}\tdeadbee [feat/wt-{i:02}]\n"))
        .collect::<String>();
    let nul_delimited = (1..=20)
        .map(|i| format!("/tmp/repo-wt-{i:02}  deadbee [feat/wt-{i:02}]\0"))
        .collect::<String>();

    for raw in [porcelain, tab_delimited, nul_delimited] {
        let result = compact(
            &raw,
            Format::GitWorktreeList,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}
