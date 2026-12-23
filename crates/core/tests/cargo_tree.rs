use nikyu_core::{Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/cargo-tree/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn workspace_tree_keeps_roots_and_direct_deps_and_omits_transitive_lines() {
    let input = fixture("workspace.stdout.txt");
    let res = compact(
        &input,
        Format::CargoTree,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(res.report.changed);
    assert!(res.report.omitted_lines > 90);
    assert!(res.content.contains("nikyu v0.1.1"));
    assert!(res.content.contains("├── anyhow v1.0.104"));
    assert!(res.content.contains("├── clap v4.6.7"));
    assert!(res.content.contains("[dev-dependencies]"));
    assert!(res.content.contains("└── tempfile v3.27.0"));
    // Deep transitive crates are omitted
    assert!(!res.content.contains("utf8parse"));
    assert!(!res.content.contains("proc-macro2"));
}

#[test]
fn ascii_tree_compacts_identically_to_utf8_tree() {
    let input = fixture("ascii.stdout.txt");
    let res = compact(
        &input,
        Format::CargoTree,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(res.report.changed);
    assert!(res.report.omitted_lines > 90);
    assert!(res.content.contains("|-- anyhow v1.0.104"));
    assert!(res.content.contains("`-- tempfile v3.27.0"));
    assert!(!res.content.contains("utf8parse"));
}

#[test]
fn shallow_depth1_error_and_non_tree_output_pass_through_unchanged() {
    for name in ["depth1.stdout.txt", "error.stderr.txt"] {
        let input = fixture(name);
        let res = compact(
            &input,
            Format::CargoTree,
            Tokenizer::O200kBase,
            HANDLE,
            &Policy::default(),
        );
        assert!(!res.report.changed, "{name}");
        assert_eq!(res.content, input, "{name}");
    }

    let random = "plain text\n    indented line\n    ├── not preceded by depth1\n";
    let res = compact(
        random,
        Format::CargoTree,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    );
    assert!(!res.report.changed);
    assert_eq!(res.content, random);
}

#[test]
fn keep_policy_preserves_matching_transitive_dependency_lines() {
    let input = fixture("workspace.stdout.txt");
    let policy = Policy {
        keep: vec!["proc-macro2".to_owned()],
        ..Policy::default()
    };
    let res = compact(
        &input,
        Format::CargoTree,
        Tokenizer::O200kBase,
        HANDLE,
        &policy,
    );
    assert!(res.report.changed);
    assert!(res.content.contains("proc-macro2"));
    assert!(!res.content.contains("utf8parse"));
}
