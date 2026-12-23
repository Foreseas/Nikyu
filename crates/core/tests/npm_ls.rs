use nikyu_core::{Format, Policy, Tokenizer, compact};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/npm-ls/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn unicode_npm_ls_all_keeps_root_and_direct_deps_and_omits_deep_transitive_nodes() {
    let input = fixture("all.stdout.txt");
    let out = compact(
        &input,
        Format::NpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000001",
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines > 200);
    assert!(
        out.content
            .contains("npm@11.21.1 /usr/local/lib/node_modules/npm")
    );
    assert!(
        out.content
            .contains("├── @isaacs/string-locale-compare@1.1.0")
    );
    assert!(out.content.contains("├─┬ @npmcli/arborist@9.9.3"));
    assert!(!out.content.contains("│ ├── @gar/promise-retry@1.0.3"));
    assert!(!out.content.contains("deduped"));
}

#[test]
fn ascii_npm_ls_all_omits_deep_transitive_nodes() {
    let input = fixture("ascii.stdout.txt");
    let out = compact(
        &input,
        Format::NpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000002",
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines > 200);
    assert!(
        out.content
            .contains("+-- @isaacs/string-locale-compare@1.1.0")
    );
    assert!(out.content.contains("+-- @npmcli/arborist@9.9.3"));
    assert!(!out.content.contains("| +-- @gar/promise-retry@1.0.3"));
}

#[test]
fn shallow_npm_ls_passes_through_unchanged() {
    let input = fixture("shallow.stdout.txt");
    let out = compact(
        &input,
        Format::NpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000003",
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.report.omitted_lines, 0);
    assert_eq!(out.content, input);
}

#[test]
fn problems_fixture_preserves_deep_unmet_dependency_and_npm_errors() {
    let input = fixture("problems.stdout.txt");
    let out = compact(
        &input,
        Format::NpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000004",
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 4);
    assert!(out.content.contains("demo-app@1.0.0 /tmp/demo-app"));
    assert!(out.content.contains("├─┬ alpha@1.0.0"));
    assert!(
        out.content
            .contains("└── UNMET DEPENDENCY missing-deep@^3.0.0")
    );
    assert!(
        out.content
            .contains("└── UNMET DEPENDENCY missing-top@^2.0.0")
    );
    assert!(out.content.contains("npm error code ELSPROBLEMS"));
    assert!(
        out.content
            .contains("npm error missing: missing-deep@^3.0.0")
    );
    assert!(!out.content.contains("│ ├─┬ beta@1.0.0"));
    assert!(!out.content.contains("gamma@1.0.0"));
    assert!(!out.content.contains("delta@1.0.0"));
    assert!(!out.content.contains("epsilon@1.0.0"));
}

#[test]
fn keep_policy_protects_matching_deep_npm_ls_line() {
    let input = fixture("all.stdout.txt");
    let policy = Policy {
        keep: vec!["cssesc@3.0.0".into()],
        ..Policy::default()
    };
    let out = compact(
        &input,
        Format::NpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000005",
        &policy,
    );
    assert!(out.report.changed);
    assert!(out.content.contains("cssesc@3.0.0"));
}

#[test]
fn non_tree_output_passes_through_unchanged() {
    let input = "plain text line\n  indented line without connector\n";
    let out = compact(
        input,
        Format::NpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000006",
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.content, input);
}
