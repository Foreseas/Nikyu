use nikyu_core::{Format, Policy, Tokenizer, compact};

const LARGE: &str = include_str!("fixtures/git/submodule-status-large.stdout.txt");
const SMALL: &str = include_str!("fixtures/git/submodule-status-small.stdout.txt");
const ERROR: &str = include_str!("fixtures/git/submodule-status-error.stderr.txt");
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_git_submodule_status_and_preserves_dirty_and_head_tail() {
    let result = compact(
        LARGE,
        Format::GitSubmoduleStatus,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(
        result.report.changed,
        "large submodule status must be compacted"
    );
    assert_eq!(result.report.omitted_lines, 36);
    assert!(result.content.contains("libs/pkg-01"));
    assert!(result.content.contains("libs/pkg-08"));
    assert!(result.content.contains("libs/pkg-49"));
    assert!(result.content.contains("libs/pkg-52"));
    // Dirty (+) and uninitialized (-) entries in the middle are always preserved.
    assert!(
        result
            .content
            .contains("+063a22d0bd153b14bd491da1f1c18e29ad8d7192 libs/pkg-17")
    );
    assert!(
        result
            .content
            .contains("-edc2e7e73181d64c5be807fd62cf7e7703843080 libs/pkg-24")
    );
    assert!(
        result
            .content
            .contains("+063a22d0bd153b14bd491da1f1c18e29ad8d7192 libs/pkg-33")
    );
    assert!(
        result
            .content
            .contains("-edc2e7e73181d64c5be807fd62cf7e7703843080 libs/pkg-41")
    );
    // Clean middle entries are omitted.
    assert!(!result.content.contains("libs/pkg-20"));
    assert!(!result.content.contains("libs/pkg-30"));
    assert!(result.content.contains(HANDLE));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-submodule-status large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(pct >= 60, "expected >= 60% o200k_base savings, got {pct}%");
}

#[test]
fn preserves_small_and_error_output_byte_for_byte() {
    for fixture in [SMALL, ERROR] {
        let result = compact(
            fixture,
            Format::GitSubmoduleStatus,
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
fn preserves_merge_conflict_u_prefix_keep_patterns_and_diagnostics() {
    let sha = "a".repeat(40);
    let mut input = String::new();
    for i in 1..=25 {
        if i == 12 {
            input.push_str(&format!("U{sha} libs/conflict-mod (heads/main)\n"));
        } else if i == 15 {
            input.push_str("warning: submodule 'libs/pkg-15' is not on a branch\n");
            input.push_str(&format!(" {sha} libs/pkg-{i:02} (v1.0.0)\n"));
        } else {
            input.push_str(&format!(" {sha} libs/pkg-{i:02} (v1.0.0)\n"));
        }
    }

    let policy = Policy {
        keep: vec!["pkg-18".to_owned()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitSubmoduleStatus,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(result.report.changed);
    assert!(
        result
            .content
            .contains("Uaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa libs/conflict-mod")
    );
    assert!(
        result
            .content
            .contains("warning: submodule 'libs/pkg-15' is not on a branch")
    );
    assert!(result.content.contains("libs/pkg-18"));
    assert!(!result.content.contains("libs/pkg-14"));
}

#[test]
fn accepts_sha256_entries_and_passes_through_invalid_or_tab_or_nul_lines() {
    let sha256 = "b".repeat(64);
    let mut valid_sha256 = String::new();
    for i in 1..=20 {
        valid_sha256.push_str(&format!(" {sha256} sub/mod-{i:02}\n"));
    }
    let res = compact(
        &valid_sha256,
        Format::GitSubmoduleStatus,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(res.report.changed);
    assert_eq!(res.report.omitted_lines, 8);

    // Invalid prefix, short sha, tab, NUL, or non-status prose must pass through unchanged.
    for bad in [
        format!("*{} libs/mod-01\n", "a".repeat(40)).repeat(20),
        format!(" {} libs/mod-01\n", "a".repeat(12)).repeat(20),
        format!(" {}\tlibs/mod-01\n", "a".repeat(40)).repeat(20),
        format!(" {} libs/mod-01\0\n", "a".repeat(40)).repeat(20),
        "not a submodule status line\n".repeat(20),
    ] {
        let r = compact(
            &bad,
            Format::GitSubmoduleStatus,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!r.report.changed, "expected passthrough for invalid input");
        assert_eq!(r.content, bad);
    }
}
