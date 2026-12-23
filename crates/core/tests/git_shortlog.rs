use nikyu_core::{Format, Policy, Tokenizer, compact};

const LARGE: &str = include_str!("fixtures/git/shortlog-sn-large.stdout.txt");
const SMALL: &str = include_str!("fixtures/git/shortlog-sn-small.stdout.txt");
const ERROR: &str = include_str!("fixtures/git/shortlog-sn-error.stderr.txt");
const HANDLE: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn compacts_large_git_shortlog_sn_and_preserves_head_and_tail() {
    let result = compact(
        LARGE,
        Format::GitShortlog,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(result.report.changed, "large shortlog must be compacted");
    assert_eq!(result.report.omitted_lines, 68);
    // First 8 (top contributors) and last 4 lines are preserved.
    assert!(result.content.contains("    13\tContributor 01"));
    assert!(result.content.contains("     3\tContributor 08"));
    assert!(result.content.contains("     1\tContributor 77"));
    assert!(result.content.contains("     1\tContributor 80"));
    // Middle contributors are omitted.
    assert!(!result.content.contains("Contributor 09"));
    assert!(!result.content.contains("Contributor 40"));
    assert!(!result.content.contains("Contributor 76"));
    assert!(result.content.contains(HANDLE));

    let pct = (result.report.original_tokens - result.report.emitted_tokens) * 100
        / result.report.original_tokens;
    eprintln!(
        "git-shortlog large: {} -> {} tokens ({pct}% savings)",
        result.report.original_tokens, result.report.emitted_tokens
    );
    assert!(pct >= 70, "expected >= 70% o200k_base savings, got {pct}%");
}

#[test]
fn preserves_small_and_error_output_byte_for_byte() {
    for fixture in [SMALL, ERROR] {
        let result = compact(
            fixture,
            Format::GitShortlog,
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
fn preserves_middle_keep_and_diagnostics() {
    let mut input = String::new();
    for i in 1..=15 {
        input.push_str(&format!("{:>6}\tContributor {i:02}\n", 40 - i));
    }
    input.push_str("warning: mailmap entry ignored\n");
    for i in 16..=30 {
        input.push_str(&format!("{:>6}\tContributor {i:02}\n", 40 - i));
    }

    let policy = Policy {
        keep: vec!["Contributor 20".into()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitShortlog,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(result.report.changed);
    // 30 entries total: 1 protected (Contributor 20) -> 29 omittable -> 29 - 12 = 17 omitted.
    assert_eq!(result.report.omitted_lines, 17);
    assert!(result.content.contains("warning: mailmap entry ignored"));
    assert!(result.content.contains("Contributor 20"));
    assert!(result.content.contains("Contributor 01"));
    assert!(result.content.contains("Contributor 08"));
    assert!(result.content.contains("Contributor 27"));
    assert!(result.content.contains("Contributor 30"));
    assert!(!result.content.contains("Contributor 12"));
    assert!(!result.content.contains("Contributor 22"));
}

#[test]
fn preserves_non_summary_nul_and_non_shortlog_output_byte_for_byte() {
    let full_shortlog = (1..=20)
        .map(|i| format!("Contributor {i:02} (2):\n      feat: change a\n      fix: change b\n\n"))
        .collect::<String>();
    let nul_delimited = (1..=30)
        .map(|i| format!("{i:>6}\tContributor {i:02}\0"))
        .collect::<String>();
    let non_shortlog = (1..=30)
        .map(|i| format!("commit {i:040x}\n"))
        .collect::<String>();

    for raw in [full_shortlog, nul_delimited, non_shortlog] {
        let result = compact(
            &raw,
            Format::GitShortlog,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed);
        assert_eq!(result.report.omitted_lines, 0);
        assert_eq!(result.content, raw);
    }
}
