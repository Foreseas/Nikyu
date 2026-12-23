use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn pip_freeze_keeps_head_and_tail_and_omits_middle_pins() {
    let input = read("pip-freeze/freeze.stdout.txt");
    let out = compact(
        &input,
        Format::PipFreeze,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines >= 50);
    assert!(out.content.contains("bcrypt==4.2.0"));
    assert!(out.content.contains("yt-dlp==2026.10.26"));
}

#[test]
fn uv_pip_freeze_compacts_middle_pins() {
    let input = read("pip-freeze/uv.stdout.txt");
    let out = compact(
        &input,
        Format::PipFreeze,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.content.contains("beautifulsoup4==4.15.0"));
    assert!(out.content.contains("xlsxwriter==3.3.5"));
}

#[test]
fn small_freeze_and_errors_pass_through_unchanged() {
    for fixture in ["pip-freeze/small.stdout.txt", "pip-freeze/error.stderr.txt"] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::PipFreeze,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{fixture} should stay unchanged");
        assert_eq!(out.content, input, "{fixture}");
    }
}

#[test]
fn preserves_editable_vcs_urls_comments_keep_policy_and_warnings() {
    let mut input = String::from("# generated requirements\n");
    for i in 1..=30 {
        if i == 14 {
            input.push_str("-e git+https://example.com/org/app.git@abcdef#egg=my-app\n");
        } else if i == 18 {
            input.push_str("localpkg @ file:///opt/wheels/localpkg-0.1.0-py3-none-any.whl\n");
        } else if i == 22 {
            input.push_str("important==9.9.9\n");
        } else {
            input.push_str(&format!("pkg-{i:02}==1.0.{i}\n"));
        }
    }
    input.push_str("WARNING: Requirement file contains unresolved entry\n");

    let policy = Policy {
        keep: vec!["important".to_owned()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::PipFreeze,
        Tokenizer::Estimate,
        HANDLE,
        &policy,
    );
    assert!(out.report.changed);
    assert!(out.content.contains("# generated requirements"));
    assert!(
        out.content
            .contains("-e git+https://example.com/org/app.git@abcdef#egg=my-app")
    );
    assert!(
        out.content
            .contains("localpkg @ file:///opt/wheels/localpkg-0.1.0-py3-none-any.whl")
    );
    assert!(out.content.contains("important==9.9.9"));
    assert!(
        out.content
            .contains("WARNING: Requirement file contains unresolved entry")
    );
    assert!(out.content.contains("pkg-01==1.0.1"));
    assert!(out.content.contains("pkg-30==1.0.30"));
}
