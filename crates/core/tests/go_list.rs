use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn go_list_keeps_main_module_head_tail_and_replaces() {
    let input = read("go-list/all.stdout.txt");
    let out = compact(
        &input,
        Format::GoList,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 32);
    // Main module
    assert!(out.content.contains("example.com/service/api"));
    // First 8 transitive modules
    assert!(out.content.contains("example.com/acme/cache v1.4.2"));
    assert!(out.content.contains("example.com/acme/events v1.3.1"));
    // Middle transitive modules omitted
    assert!(!out.content.contains("example.com/acme/metrics v1.9.2"));
    // Last 4 transitive modules
    assert!(out.content.contains("example.com/acme/trace v1.10.2"));
    assert!(out.content.contains("example.com/acme/yaml v1.2.3"));
    // Replace lines
    assert!(
        out.content
            .contains("example.com/local/auth v0.0.0 => ./local/auth")
    );
    assert!(
        out.content
            .contains("example.com/local/core v0.0.0 => ./local/core")
    );
}

#[test]
fn small_list_and_errors_pass_through_unchanged() {
    for fixture in ["go-list/small.stdout.txt", "go-list/error.stderr.txt"] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::GoList,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{fixture} should stay unchanged");
        assert_eq!(out.content, input, "{fixture}");
    }
}

#[test]
fn preserves_replaces_keep_policy_warnings_and_errors() {
    let mut input = String::from("example.com/my/app\n");
    for i in 1..=25 {
        if i == 12 {
            input.push_str("example.com/override v1.0.0 => ../override\n");
        } else if i == 16 {
            input.push_str("example.com/important v1.2.3\n");
        } else if i == 19 {
            input.push_str("go: warning: deprecated module path\n");
        } else {
            input.push_str(&format!("example.com/dep-{i:02} v1.0.{i}\n"));
        }
    }

    let policy = Policy {
        keep: vec!["important".to_owned()],
        ..Policy::default()
    };
    let out = compact(&input, Format::GoList, Tokenizer::Estimate, HANDLE, &policy);
    assert!(out.report.changed);
    assert!(out.content.contains("example.com/my/app"));
    assert!(
        out.content
            .contains("example.com/override v1.0.0 => ../override")
    );
    assert!(out.content.contains("example.com/important v1.2.3"));
    assert!(out.content.contains("go: warning: deprecated module path"));
    assert!(out.content.contains("example.com/dep-01 v1.0.1"));
    assert!(out.content.contains("example.com/dep-25 v1.0.25"));
}
