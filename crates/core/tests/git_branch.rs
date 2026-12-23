use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn git_branch_keeps_current_standard_head_and_tail_and_omits_middle() {
    let input = read("git/branch-large.stdout.txt");
    let out = compact(
        &input,
        Format::GitBranch,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    // 91 total lines: 5 kept standard/current (* main, dev, remotes/origin/HEAD -> origin/main,
    // remotes/origin/dev, remotes/origin/main), 86 omittable -> 12 kept, 74 omitted.
    assert_eq!(out.report.omitted_lines, 74);
    assert!(out.content.contains("* main"));
    assert!(out.content.contains("  dev"));
    assert!(out.content.contains("  remotes/origin/HEAD -> origin/main"));
    assert!(out.content.contains("  remotes/origin/dev"));
    assert!(out.content.contains("  remotes/origin/main"));
    // First 8 omittable branches
    assert!(out.content.contains("  chore/deps-update-01"));
    assert!(out.content.contains("  chore/deps-update-08"));
    // Middle omittable branches omitted
    assert!(!out.content.contains("  feature/api-endpoint-05"));
    assert!(!out.content.contains("  remotes/origin/fix/parser-edge-05"));
    // Last 4 omittable branches
    assert!(out.content.contains("  remotes/origin/release/v0.1"));
    assert!(out.content.contains("  remotes/origin/release/v0.4"));
    // Measure exact o200k_base savings >= 70%
    let pct =
        100 * (out.report.original_tokens - out.report.emitted_tokens) / out.report.original_tokens;
    assert!(pct >= 75, "expected >= 75% o200k_base savings, got {pct}%");
}

#[test]
fn small_repo_and_errors_pass_through_unchanged() {
    for fixture in ["git/branch-small.stdout.txt", "git/branch-error.stderr.txt"] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::GitBranch,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{fixture} should stay unchanged");
        assert_eq!(out.content, input, "{fixture}");
    }
}

#[test]
fn preserves_worktree_keep_policy_warnings_and_errors() {
    let mut input = String::from(
        "* main
",
    );
    for i in 1..=25 {
        if i == 11 {
            input.push_str(
                "+ feature/worktree-active
",
            );
        } else if i == 14 {
            input.push_str(
                "  feature/critical-auth
",
            );
        } else if i == 17 {
            input.push_str(
                "warning: ignoring broken ref refs/heads/stale
",
            );
        } else if i == 19 {
            input.push_str(
                "error: some local refs could not be updated
",
            );
        } else {
            input.push_str(&format!(
                "  feature/topic-{i:02}
"
            ));
        }
    }

    let policy = Policy {
        keep: vec!["critical-auth".to_owned()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::GitBranch,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(out.report.changed);
    assert!(out.content.contains("* main"));
    assert!(out.content.contains("+ feature/worktree-active"));
    assert!(out.content.contains("  feature/critical-auth"));
    assert!(
        out.content
            .contains("warning: ignoring broken ref refs/heads/stale")
    );
    assert!(
        out.content
            .contains("error: some local refs could not be updated")
    );
    assert!(out.content.contains("  feature/topic-01"));
    assert!(out.content.contains("  feature/topic-25"));
    assert!(!out.content.contains("  feature/topic-12"));
}

#[test]
fn verbose_column_and_tab_delimited_outputs_stay_unchanged() {
    let mut verbose = String::from(
        "* main    a1b2c3d Initial commit
",
    );
    let mut columns = String::from(
        "* main   dev   feature/a
",
    );
    let mut tabbed = String::from(
        "* main\trefs/heads/main
",
    );
    for i in 1..=20 {
        verbose.push_str(&format!(
            "  feat-{i:02} 1234567 Commit {i}
"
        ));
        columns.push_str(&format!(
            "  feat-{i:02}   fix-{i:02}   chore-{i:02}
"
        ));
        tabbed.push_str(&format!(
            "  feat-{i:02}\trefs/heads/feat-{i:02}
"
        ));
    }
    for (label, input) in [
        ("verbose", verbose),
        ("columns", columns),
        ("tabbed", tabbed),
    ] {
        let out = compact(
            &input,
            Format::GitBranch,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{label} should stay unchanged");
        assert_eq!(out.content, input, "{label}");
    }
}
