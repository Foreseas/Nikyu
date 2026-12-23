use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/git/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

#[test]
fn large_reflog_keeps_head_and_tail_and_saves_tokens() {
    let input = fixture("reflog-large.stdout.txt");
    let out = compact(
        &input,
        Format::GitReflog,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 69);
    assert!(out.content.contains("HEAD@{0}:"));
    assert!(out.content.contains("HEAD@{7}:"));
    assert!(!out.content.contains("HEAD@{8}:"));
    assert!(!out.content.contains("HEAD@{76}:"));
    assert!(out.content.contains("HEAD@{77}:"));
    assert!(out.content.contains("HEAD@{80}:"));
    let saved_pct =
        (out.report.original_tokens - out.report.emitted_tokens) * 100 / out.report.original_tokens;
    assert!(
        saved_pct >= 75,
        "expected >= 75% o200k_base savings, got {saved_pct}% ({} -> {})",
        out.report.original_tokens,
        out.report.emitted_tokens
    );
}

#[test]
fn small_reflog_and_errors_stay_byte_identical() {
    for name in ["reflog-small.stdout.txt", "reflog-error.stderr.txt"] {
        let input = fixture(name);
        let out = compact(
            &input,
            Format::GitReflog,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{name} should stay unchanged");
        assert_eq!(out.content, input, "{name}");
    }
}

#[test]
fn keep_policy_and_diagnostics_are_preserved() {
    let mut input = String::new();
    input.push_str("warning: reflog entry truncated\n");
    for i in 0..30 {
        input.push_str(&format!("{i:07x} HEAD@{{{i}}}: commit: checkpoint {i}\n"));
    }
    input.push_str("fatal: unable to read reflog\n");

    let policy = Policy {
        keep: vec!["checkpoint 15".to_string()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::GitReflog,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(out.report.changed);
    assert!(out.content.contains("warning: reflog entry truncated"));
    assert!(out.content.contains("fatal: unable to read reflog"));
    assert!(
        out.content
            .contains("000000f HEAD@{15}: commit: checkpoint 15")
    );
    assert!(out.content.contains("HEAD@{0}:"));
    assert!(out.content.contains("HEAD@{7}:"));
    assert!(out.content.contains("HEAD@{29}:"));
    assert!(!out.content.contains("HEAD@{14}:"));
}

#[test]
fn diff_stat_tabbed_nul_and_non_reflog_outputs_stay_byte_identical() {
    let mut stat_like = String::new();
    for i in 0..20 {
        stat_like.push_str(&format!("{i:07x} HEAD@{{{i}}}: commit: msg {i}\n"));
        stat_like.push_str(" src/lib.rs | 4 ++--\n");
    }

    let mut patch_like = String::new();
    for i in 0..20 {
        patch_like.push_str(&format!("{i:07x} HEAD@{{{i}}}: commit: change {i}\n"));
        patch_like.push_str("diff --git a/a.rs b/a.rs\n");
        patch_like.push_str("+let x = 1;\n");
    }

    let mut pretty_like = String::new();
    for i in 0..20 {
        pretty_like.push_str(&format!("commit {i:040x}\n"));
        pretty_like.push_str(&format!("Reflog: HEAD@{{{i}}} (Test <test@example.com>)\n"));
        pretty_like.push_str("Reflog message: commit: change\n");
    }

    let mut tabbed = String::new();
    for i in 0..20 {
        tabbed.push_str(&format!("{i:07x} HEAD@{{{i}}}:\tcommit: msg {i}\n"));
    }

    let mut nul = String::new();
    for i in 0..20 {
        nul.push_str(&format!("{i:07x} HEAD@{{{i}}}: commit: msg {i}\0\n"));
    }

    let mut plain = String::new();
    for i in 0..20 {
        plain.push_str(&format!("not a reflog line {i}\n"));
    }

    for (label, sample) in [
        ("stat (--stat)", stat_like),
        ("patch (-p)", patch_like),
        ("pretty (--pretty)", pretty_like),
        ("tabbed", tabbed),
        ("nul", nul),
        ("plain", plain),
    ] {
        let out = compact(
            &sample,
            Format::GitReflog,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{label} should stay unchanged");
        assert_eq!(out.content, sample, "{label}");
    }
}
