use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/git/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

#[test]
fn large_stash_list_keeps_head_and_tail_and_saves_tokens() {
    let input = fixture("stash-list-large.stdout.txt");
    let out = compact(
        &input,
        Format::GitStashList,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );

    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 64);
    assert!(out.content.contains("stash@{0}:"));
    assert!(out.content.contains("stash@{7}:"));
    assert!(!out.content.contains("stash@{8}:"));
    assert!(!out.content.contains("stash@{71}:"));
    assert!(out.content.contains("stash@{72}:"));
    assert!(out.content.contains("stash@{75}:"));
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
fn small_stash_list_and_errors_stay_byte_identical() {
    for name in ["stash-list-small.stdout.txt", "stash-list-error.stderr.txt"] {
        let input = fixture(name);
        let out = compact(
            &input,
            Format::GitStashList,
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
        input.push_str(&format!("stash@{{{i}}}: On main: checkpoint {i}\n"));
    }
    input.push_str("fatal: unable to read reflog\n");

    let policy = Policy {
        keep: vec!["checkpoint 15".to_string()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::GitStashList,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );

    assert!(out.report.changed);
    assert!(out.content.contains("warning: reflog entry truncated"));
    assert!(out.content.contains("fatal: unable to read reflog"));
    assert!(out.content.contains("stash@{15}: On main: checkpoint 15"));
    assert!(out.content.contains("stash@{0}:"));
    assert!(out.content.contains("stash@{7}:"));
    assert!(out.content.contains("stash@{29}:"));
    assert!(!out.content.contains("stash@{14}:"));
}

#[test]
fn diff_stat_tabbed_nul_and_non_stash_outputs_stay_byte_identical() {
    let mut stat_like = String::new();
    for i in 0..20 {
        stat_like.push_str(&format!("stash@{{{i}}}: WIP on main: abc1234 msg {i}\n"));
        stat_like.push_str(" src/lib.rs | 4 ++--\n");
    }

    let mut patch_like = String::new();
    for i in 0..20 {
        patch_like.push_str(&format!("stash@{{{i}}}: On main: change {i}\n"));
        patch_like.push_str("diff --git a/a.rs b/a.rs\n");
        patch_like.push_str("+let x = 1;\n");
    }

    let mut tabbed = String::new();
    for i in 0..20 {
        tabbed.push_str(&format!("stash@{{{i}}}:\tWIP on main: msg {i}\n"));
    }

    let mut nul = String::new();
    for i in 0..20 {
        nul.push_str(&format!("stash@{{{i}}}: On main: msg {i}\0\n"));
    }

    let mut plain = String::new();
    for i in 0..20 {
        plain.push_str(&format!("not a stash line {i}\n"));
    }

    for (label, sample) in [
        ("stat (--stat)", stat_like),
        ("patch (-p)", patch_like),
        ("tabbed", tabbed),
        ("nul", nul),
        ("plain", plain),
    ] {
        let out = compact(
            &sample,
            Format::GitStashList,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{label} should stay unchanged");
        assert_eq!(out.content, sample, "{label}");
    }
}
