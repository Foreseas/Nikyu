use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn pip_list_columns_keeps_header_head_and_tail_and_omits_middle() {
    let input = read("pip-list/columns.stdout.txt");
    let out = compact(
        &input,
        Format::PipList,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines >= 50);
    assert!(out.content.contains("Package                Version"));
    assert!(out.content.contains("---------------------- ----------"));
    // First and last packages preserved
    assert!(out.content.contains("bcrypt                 4.2.0"));
    assert!(out.content.contains("yt-dlp                 2026.10.26"));
}

#[test]
fn uv_pip_list_preserves_env_header_and_compacts_middle() {
    let input = read("pip-list/uv.stdout.txt");
    let out = compact(
        &input,
        Format::PipList,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(
        out.content
            .contains("Using Python 3.13.5 environment at: /usr")
    );
    assert!(out.content.contains("beautifulsoup4     4.15.0"));
    assert!(out.content.contains("xlsxwriter         3.3.5"));
}

#[test]
fn small_table_and_errors_pass_through_unchanged() {
    for fixture in ["pip-list/small.stdout.txt", "pip-list/error.stderr.txt"] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::PipList,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{fixture} should stay unchanged");
        assert_eq!(out.content, input, "{fixture}");
    }
}

#[test]
fn outdated_table_passes_through_unchanged() {
    let mut input = String::from("Package  Version Latest Type\n-------- ------- ------ -----\n");
    for i in 1..=30 {
        input.push_str(&format!("pkg{i:<5} 1.0.{i}   2.0.0  wheel\n"));
    }
    let out = compact(
        &input,
        Format::PipList,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.content, input);
}

#[test]
fn preserves_editable_rows_keep_policy_and_trailing_warnings() {
    let mut input = String::from(
        "Package   Version Editable project location\n--------- ------- -------------------------\n",
    );
    for i in 1..=30 {
        if i == 15 {
            input.push_str("my-app    0.1.0   /work/my-app\n");
        } else if i == 20 {
            input.push_str("important 9.9.9\n");
        } else {
            input.push_str(&format!("pkg-{i:02}    1.0.{i}\n"));
        }
    }
    input.push_str("\n[notice] A new release of pip is available: 24.0 -> 25.0\n");

    let policy = Policy {
        keep: vec!["important".to_owned()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::PipList,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(out.report.changed);
    assert!(out.content.contains("my-app    0.1.0   /work/my-app"));
    assert!(out.content.contains("important 9.9.9"));
    assert!(
        out.content
            .contains("[notice] A new release of pip is available")
    );
    assert!(out.content.contains("pkg-01    1.0.1"));
    assert!(out.content.contains("pkg-30    1.0.30"));
}
