use nikyu_core::{Format, Policy, Tokenizer, compact};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/pnpm-ls/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn deep_pnpm_ls_keeps_headers_sections_direct_deps_and_omits_transitive_nodes() {
    let input = fixture("deep.stdout.txt");
    let out = compact(
        &input,
        Format::PnpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000001",
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines >= 20);
    assert!(
        out.content
            .contains("acme-service@1.0.0 /tmp/pnpm-demo/app")
    );
    assert!(out.content.contains("dependencies:"));
    assert!(out.content.contains("devDependencies:"));
    assert!(out.content.contains("optionalDependencies:"));
    assert!(out.content.contains("├─┬ @acme/auth@file:../pkgs/auth"));
    assert!(out.content.contains("├─┬ @acme/router@file:../pkgs/router"));
    assert!(
        out.content
            .contains("└── @acme/crypto@file:../pkgs/crypto [deduped]")
    );
    assert!(out.content.contains("36 packages"));
    assert!(!out.content.contains("│ ├─┬ @acme/cache@file:../pkgs/cache"));
    assert!(
        !out.content
            .contains("│ │ │ │ ├── @acme/core@file:../pkgs/core")
    );
}

#[test]
fn workspace_pnpm_ls_keeps_every_workspace_project_and_omits_deep_nodes() {
    let input = fixture("workspace.stdout.txt");
    let out = compact(
        &input,
        Format::PnpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000002",
        &Policy::default(),
    );
    assert!(out.report.changed);
    assert!(out.report.omitted_lines >= 20);
    assert!(
        out.content
            .contains("@acme/api@1.0.0 /tmp/pnpm-demo/ws/packages/api")
    );
    assert!(
        out.content
            .contains("@acme/web@1.0.0 /tmp/pnpm-demo/ws/packages/web")
    );
    assert!(out.content.contains("└─┬ @acme/auth@file:../pkgs/auth"));
    assert!(out.content.contains("└─┬ @acme/router@file:../pkgs/router"));
    assert!(!out.content.contains("  ├─┬ @acme/cache@file:../pkgs/cache"));
}

#[test]
fn shallow_pnpm_ls_passes_through_unchanged() {
    let input = fixture("shallow.stdout.txt");
    let out = compact(
        &input,
        Format::PnpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000003",
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.report.omitted_lines, 0);
    assert_eq!(out.content, input);
}

#[test]
fn error_pnpm_ls_passes_through_unchanged() {
    let input = fixture("error.stdout.txt");
    let out = compact(
        &input,
        Format::PnpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000004",
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.report.omitted_lines, 0);
    assert_eq!(out.content, input);
}

#[test]
fn deep_problem_and_keep_policy_lines_stay_visible() {
    let input = concat!(
        "demo@1.0.0 /tmp/demo\n",
        "│\n",
        "│   dependencies:\n",
        "└─┬ alpha@1.0.0\n",
        "  ├── @acme/transitive-one@1.0.0\n",
        "  ├── @acme/transitive-two@1.0.0\n",
        "  ├── @acme/transitive-three@1.0.0\n",
        "  ├── @acme/transitive-four@1.0.0\n",
        "  ├── UNMET PEER DEPENDENCY react@^19.0.0\n",
        "  ├── gamma@1.0.0 missing: delta@^2.0.0\n",
        "  └── keep-me@1.0.0\n",
    );
    let policy = Policy {
        keep: vec!["keep-me".to_owned()],
        ..Policy::default()
    };
    let out = compact(
        input,
        Format::PnpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000005",
        &policy,
    );
    assert!(out.report.changed);
    assert_eq!(out.report.omitted_lines, 4);
    assert!(!out.content.contains("@acme/transitive-one@1.0.0"));
    assert!(out.content.contains("UNMET PEER DEPENDENCY react@^19.0.0"));
    assert!(out.content.contains("gamma@1.0.0 missing: delta@^2.0.0"));
    assert!(out.content.contains("keep-me@1.0.0"));
}

#[test]
fn unknown_text_passes_through_unchanged() {
    let input = "just some plain text\nnot a dependency tree\n";
    let out = compact(
        input,
        Format::PnpmLs,
        Tokenizer::Estimate,
        "00000000000000000000000000000006",
        &Policy::default(),
    );
    assert!(!out.report.changed);
    assert_eq!(out.content, input);
}
