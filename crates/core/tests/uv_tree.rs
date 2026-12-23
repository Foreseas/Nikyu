use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn uv_tree_keeps_roots_and_direct_deps_and_omits_deep_transitives() {
    let input = read("uv-tree/tree.stdout.txt");
    let out = compact(
        &input,
        Format::UvTree,
        Tokenizer::Estimate,
        HANDLE,
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines > 0);
    // Root packages and direct depth-1 dependencies stay visible
    assert!(out.content.contains("markitdown v0.1.7"));
    assert!(out.content.contains("├── beautifulsoup4 v4.15.0"));
    assert!(out.content.contains("├── magika v0.6.3"));
    assert!(out.content.contains("└── requests v2.34.2"));
    assert!(out.content.contains("pandas v3.0.6"));
    assert!(out.content.contains("(*) Package tree already displayed"));
    // Deep transitive nodes (depth >= 2) are omitted
    assert!(!out.content.contains("soupsieve"));
    assert!(!out.content.contains("onnxruntime"));
    assert!(!out.content.contains("flatbuffers"));
    assert!(!out.content.contains("urllib3"));
    assert!(!out.content.contains("tzdata"));
}

#[test]
fn shallow_tree_and_errors_pass_through_unchanged() {
    for fixture in ["uv-tree/shallow.stdout.txt", "uv-tree/error.stderr.txt"] {
        let input = read(fixture);
        let out = compact(
            &input,
            Format::UvTree,
            Tokenizer::Estimate,
            HANDLE,
            &Policy::default(),
        );
        assert!(!out.report.changed, "{fixture} must stay unchanged");
        assert_eq!(out.report.omitted_lines, 0);
        assert_eq!(out.content, input);
    }
}

#[test]
fn keep_policy_and_warnings_are_preserved() {
    let input = concat!(
        "warning: environment metadata is stale\n",
        "app v1.0.0\n",
        "├── dep-a v2.0.0\n",
        "│   ├── transitive-keep v0.1.0\n",
        "│   ├── transitive-drop-1 v0.2.0\n",
        "│   ├── transitive-drop-2 v0.2.1\n",
        "│   ├── transitive-drop-3 v0.2.2\n",
        "│   ├── transitive-drop-4 v0.2.3\n",
        "│   ├── transitive-drop-5 v0.2.4\n",
        "│   └── transitive-drop-6 v0.2.5\n",
        "└── dep-b v3.0.0\n",
        "    ├── nested-drop-1 v0.3.0\n",
        "    ├── nested-drop-2 v0.3.1\n",
        "    └── nested-drop-3 v0.3.2\n",
    );
    let policy = Policy {
        keep: vec!["transitive-keep".into()],
        ..Policy::default()
    };
    let out = compact(input, Format::UvTree, Tokenizer::Estimate, HANDLE, &policy);
    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 9);
    assert!(
        out.content
            .contains("warning: environment metadata is stale")
    );
    assert!(out.content.contains("transitive-keep v0.1.0"));
    assert!(!out.content.contains("transitive-drop-1"));
    assert!(!out.content.contains("nested-drop-1"));
}
