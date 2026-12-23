use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn compacts_large_git_for_each_ref_and_preserves_important_head_and_tail() {
    let input = fixture("git/for-each-ref-large.stdout.txt");
    let result = compact(
        &input,
        Format::GitForEachRef,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(result.report.changed);
    assert!(result.report.omitted_lines > 0);
    // Important refs must be preserved.
    assert!(result.content.contains("\trefs/heads/main\n"));
    assert!(result.content.contains("\trefs/heads/dev\n"));
    assert!(result.content.contains("\trefs/heads/develop\n"));
    // First 8 and last 4 omittable refs must be preserved (including blob, commit, tag, tree).
    assert!(result.content.contains(" blob\trefs/blobs/readme-01\n"));
    assert!(
        result
            .content
            .contains(" commit\trefs/heads/feature/task-01\n")
    );
    assert!(
        result
            .content
            .contains(" commit\trefs/heads/feature/task-07\n")
    );
    assert!(result.content.contains(" tag\trefs/tags/v0.18.0\n"));
    assert!(result.content.contains(" tag\trefs/tags/v0.20.0\n"));
    assert!(result.content.contains(" tree\trefs/trees/snapshot-01\n"));
    // Middle omittable refs must be omitted.
    assert!(!result.content.contains("refs/heads/feature/task-30"));

    let pct = (result.report.saved_tokens() * 100) / result.report.original_tokens;
    eprintln!(
        "git-for-each-ref large: {} -> {} tokens ({pct}% savings, {} omitted)",
        result.report.original_tokens, result.report.emitted_tokens, result.report.omitted_lines
    );
    assert!(pct >= 80, "expected >= 80% savings, got {pct}%");
}

#[test]
fn passes_through_small_and_error_git_for_each_ref_byte_identically() {
    for name in [
        "git/for-each-ref-small.stdout.txt",
        "git/for-each-ref-error.stderr.txt",
    ] {
        let input = fixture(name);
        let result = compact(
            &input,
            Format::GitForEachRef,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!result.report.changed, "{name}");
        assert_eq!(result.content, input, "{name}");
    }
}

#[test]
fn preserves_keep_matches_diagnostics_and_sha256_oids() {
    let oid64 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let mut input = String::from("warning: refname 'refs/heads/main' is ambiguous.\n");
    for i in 1..=25 {
        input.push_str(&format!("{oid64} commit\trefs/heads/feature/item-{i:02}\n"));
    }
    input.push_str(&format!("{oid64} commit\trefs/heads/master\n"));
    input.push_str("error: broken ref\n");

    let policy = Policy {
        keep: vec!["item-15".to_string()],
        ..Policy::default()
    };
    let result = compact(
        &input,
        Format::GitForEachRef,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(result.report.changed);
    assert!(
        result
            .content
            .contains("warning: refname 'refs/heads/main' is ambiguous.")
    );
    assert!(result.content.contains("error: broken ref"));
    assert!(result.content.contains("refs/heads/master"));
    assert!(result.content.contains("refs/heads/feature/item-15"));
    assert!(!result.content.contains("refs/heads/feature/item-14"));
}

#[test]
fn passes_through_custom_format_or_invalid_object_type_byte_identically() {
    let oid = "0123456789abcdef0123456789abcdef01234567";
    let mut bad_type = String::new();
    for i in 1..=20 {
        bad_type.push_str(&format!("{oid} unknown\trefs/heads/f-{i:02}\n"));
    }
    let res1 = compact(
        &bad_type,
        Format::GitForEachRef,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(!res1.report.changed);
    assert_eq!(res1.content, bad_type);

    let mut custom_fmt = String::new();
    for i in 1..=20 {
        custom_fmt.push_str(&format!("refs/heads/f-{i:02}\n"));
    }
    let res2 = compact(
        &custom_fmt,
        Format::GitForEachRef,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(!res2.report.changed);
    assert_eq!(res2.content, custom_fmt);
}
