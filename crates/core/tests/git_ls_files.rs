use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn git_ls_files_keeps_head_and_tail_and_omits_middle() {
    let input = read("git/ls-files-large.stdout.txt");
    let out = compact(
        &input,
        Format::GitLsFiles,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 129 - 12);
    // First 8 files
    assert!(out.content.contains(".gitignore"));
    assert!(out.content.contains("README.md"));
    assert!(out.content.contains("assets/icons/icon-03.svg"));
    // Middle files omitted
    assert!(!out.content.contains("src/api/router.rs"));
    assert!(!out.content.contains("src/db/queries.rs"));
    // Last 4 files
    assert!(out.content.contains("tests/unit/test_module_15.rs"));
    assert!(out.content.contains("tests/unit/test_module_18.rs"));
}

#[test]
fn small_repo_and_errors_pass_through_unchanged() {
    for fixture in [
        "git/ls-files-small.stdout.txt",
        "git/ls-files-error.stderr.txt",
    ] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::GitLsFiles,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{fixture} should stay unchanged");
        assert_eq!(out.content, input, "{fixture}");
    }
}

#[test]
fn preserves_keep_policy_warnings_and_errors() {
    let mut input = String::new();
    for i in 1..=25 {
        if i == 13 {
            input.push_str("src/critical/auth_token.rs\n");
        } else if i == 17 {
            input.push_str("warning: unable to access 'sub/.gitignore': Permission denied\n");
        } else if i == 19 {
            input.push_str("error: pathspec 'missing' did not match any file(s)\n");
        } else {
            input.push_str(&format!("src/module_{i:02}.rs\n"));
        }
    }

    let policy = Policy {
        keep: vec!["auth_token".to_owned()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::GitLsFiles,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(out.report.changed);
    assert!(out.content.contains("src/module_01.rs"));
    assert!(out.content.contains("src/critical/auth_token.rs"));
    assert!(
        out.content
            .contains("warning: unable to access 'sub/.gitignore': Permission denied")
    );
    assert!(
        out.content
            .contains("error: pathspec 'missing' did not match any file(s)")
    );
    assert!(out.content.contains("src/module_25.rs"));
    assert!(!out.content.contains("src/module_12.rs"));
}

#[test]
fn tab_delimited_stage_output_stays_unchanged() {
    let mut input = String::new();
    for i in 1..=25 {
        input.push_str(&format!(
            "100644 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 0\tsrc/file_{i:02}.rs\n"
        ));
    }
    let out = compact(
        &input,
        Format::GitLsFiles,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.content, input);
}
