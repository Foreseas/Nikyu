use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn git_tag_keeps_head_and_tail_and_omits_middle() {
    let input = read("git/tag-large.stdout.txt");
    let out = compact(
        &input,
        Format::GitTag,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    // 96 real release tags -> 8 head + 4 tail kept, 84 omitted.
    assert_eq!(out.report.omitted_lines, 84);
    // First 8 tags
    assert!(out.content.contains("v0.0.0\n"));
    assert!(out.content.contains("v0.1.3\n"));
    // Middle tags omitted
    assert!(!out.content.contains("v1.2.0\n"));
    assert!(!out.content.contains("v2.3.1\n"));
    // Last 4 tags
    assert!(out.content.contains("v3.5.0\n"));
    assert!(out.content.contains("v3.5.3\n"));
    let pct =
        100 * (out.report.original_tokens - out.report.emitted_tokens) / out.report.original_tokens;
    assert!(pct >= 80, "expected >= 80% o200k_base savings, got {pct}%");
}

#[test]
fn small_tag_list_and_errors_pass_through_unchanged() {
    for fixture in ["git/tag-small.stdout.txt", "git/tag-error.stderr.txt"] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::GitTag,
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
    for i in 1..=30 {
        if i == 12 {
            input.push_str("v1.12.0-hotfix\n");
        } else if i == 16 {
            input.push_str("warning: refname 'v1.16.0' is ambiguous.\n");
        } else if i == 20 {
            input.push_str("error: broken ref refs/tags/v1.20.0\n");
        } else {
            input.push_str(&format!("v1.{i}.0\n"));
        }
    }
    let policy = Policy {
        keep: vec!["hotfix".into()],
        ..Policy::default()
    };
    let out = compact(&input, Format::GitTag, Tokenizer::Estimate, HANDLE, &policy);
    assert!(out.report.changed);
    assert!(out.content.contains("v1.12.0-hotfix\n"));
    assert!(
        out.content
            .contains("warning: refname 'v1.16.0' is ambiguous.\n")
    );
    assert!(
        out.content
            .contains("error: broken ref refs/tags/v1.20.0\n")
    );
    assert!(out.content.contains("v1.1.0\n"));
    assert!(out.content.contains("v1.30.0\n"));
    assert!(!out.content.contains("v1.15.0\n"));
}

#[test]
fn annotated_column_tab_and_nul_outputs_pass_through_unchanged() {
    let mut annotated = String::new();
    let mut column = String::new();
    let mut tabbed = String::new();
    let mut nul = String::new();
    for i in 1..=30 {
        annotated.push_str(&format!("v1.{i}.0         Release v1.{i}.0\n"));
        column.push_str(&format!("v1.{i}.0  v2.{i}.0  v3.{i}.0\n"));
        tabbed.push_str(&format!("v1.{i}.0\tabcdef1234\n"));
        nul.push_str(&format!("v1.{i}.0\0"));
    }
    for (label, sample) in [
        ("annotated (-n)", annotated),
        ("column (--column)", column),
        ("tabbed", tabbed),
        ("nul", nul),
    ] {
        let out = compact(
            &sample,
            Format::GitTag,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{label} should stay unchanged");
        assert_eq!(out.content, sample, "{label}");
    }
}
