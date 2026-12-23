//! Token savings on real captured output of the package managers, bundlers' type checkers
//! and linters. Every fixture was captured on a Windows PC with the tool's own
//! non-interactive (piped) output; the paths of the temporary project were replaced by
//! `C:\work`. Run with `--nocapture` to print the table.
use nikyu_core::{Compacted, Format, Policy, Tokenizer, compact};

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

fn read(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn view(input: &str, format: Format) -> Compacted {
    compact(
        input,
        format,
        Tokenizer::O200kBase,
        HANDLE,
        &Policy::default(),
    )
}

/// (fixture, format, least percentage of tokens that must be saved; 0 = output unchanged)
const FIXTURES: [(&str, Format, usize); 91] = [
    ("pnpm/install-small.stdout.txt", Format::Pnpm, 40),
    ("pnpm/install-legacy-v12.stdout.txt", Format::Pnpm, 75),
    ("pnpm/install-legacy-v9.stdout.txt", Format::Pnpm, 60),
    ("yarn/install-classic-small.stdout.txt", Format::Yarn, 0),
    ("yarn/install-classic-legacy.stdout.txt", Format::Yarn, 20),
    ("yarn/install-berry-legacy.stdout.txt", Format::Yarn, 0),
    ("bun/install-small.stdout.txt", Format::Bun, 0),
    ("bun/install-legacy.stdout.txt", Format::Bun, 0),
    ("bun/test-pass.stdout.txt", Format::Bun, 60),
    ("bun/test-fail.stdout.txt", Format::Bun, 30),
    ("bun/test-skip-todo.txt", Format::Bun, 30),
    ("bun/test-syntax-error.txt", Format::Bun, 0),
    ("tsc/errors.stdout.txt", Format::Tsc, 45),
    ("tsc/errors-multiline.stdout.txt", Format::Tsc, 20),
    ("tsc/npm-run-build.stdout.txt", Format::Tsc, 45),
    ("eslint/stylish.stdout.txt", Format::Eslint, 15),
    ("eslint/npm-run-lint.stdout.txt", Format::Eslint, 15),
    ("mypy/errors.stdout.txt", Format::Mypy, 20),
    ("vitest/npm-test-pass.stdout.txt", Format::Vitest, 0),
    ("vitest/npm-test-fail.stdout.txt", Format::Vitest, 0),
    ("go-test/pass-verbose.stdout.txt", Format::GoTest, 50),
    ("go-test/fail-verbose.stdout.txt", Format::GoTest, 35),
    ("node-test/pass.stdout.txt", Format::NodeTest, 65),
    ("node-test/fail.stdout.txt", Format::NodeTest, 15),
    ("unittest/pass.stderr.txt", Format::Unittest, 70),
    ("unittest/fail.stderr.txt", Format::Unittest, 25),
    ("cargo-tree/workspace.stdout.txt", Format::CargoTree, 75),
    ("cargo-tree/ascii.stdout.txt", Format::CargoTree, 75),
    ("cargo-tree/depth1.stdout.txt", Format::CargoTree, 0),
    ("cargo-tree/error.stderr.txt", Format::CargoTree, 0),
    ("npm-ls/all.stdout.txt", Format::NpmLs, 80),
    ("npm-ls/ascii.stdout.txt", Format::NpmLs, 80),
    ("npm-ls/shallow.stdout.txt", Format::NpmLs, 0),
    ("npm-ls/problems.stdout.txt", Format::NpmLs, 5),
    ("pnpm-ls/deep.stdout.txt", Format::PnpmLs, 50),
    ("pnpm-ls/workspace.stdout.txt", Format::PnpmLs, 50),
    ("pnpm-ls/shallow.stdout.txt", Format::PnpmLs, 0),
    ("pnpm-ls/error.stdout.txt", Format::PnpmLs, 0),
    ("pip-list/columns.stdout.txt", Format::PipList, 65),
    ("pip-list/uv.stdout.txt", Format::PipList, 45),
    ("pip-list/small.stdout.txt", Format::PipList, 0),
    ("pip-list/error.stderr.txt", Format::PipList, 0),
    ("pip-freeze/freeze.stdout.txt", Format::PipFreeze, 70),
    ("pip-freeze/uv.stdout.txt", Format::PipFreeze, 45),
    ("pip-freeze/small.stdout.txt", Format::PipFreeze, 0),
    ("pip-freeze/error.stderr.txt", Format::PipFreeze, 0),
    ("go-list/all.stdout.txt", Format::GoList, 60),
    ("go-list/small.stdout.txt", Format::GoList, 0),
    ("go-list/error.stderr.txt", Format::GoList, 0),
    ("uv-tree/tree.stdout.txt", Format::UvTree, 35),
    ("uv-tree/shallow.stdout.txt", Format::UvTree, 0),
    ("uv-tree/error.stderr.txt", Format::UvTree, 0),
    ("git/ls-files-large.stdout.txt", Format::GitLsFiles, 80),
    ("git/ls-files-small.stdout.txt", Format::GitLsFiles, 0),
    ("git/ls-files-error.stderr.txt", Format::GitLsFiles, 0),
    ("git/branch-large.stdout.txt", Format::GitBranch, 70),
    ("git/branch-small.stdout.txt", Format::GitBranch, 0),
    ("git/branch-error.stderr.txt", Format::GitBranch, 0),
    ("git/tag-large.stdout.txt", Format::GitTag, 80),
    ("git/tag-small.stdout.txt", Format::GitTag, 0),
    ("git/tag-error.stderr.txt", Format::GitTag, 0),
    ("git/stash-list-large.stdout.txt", Format::GitStashList, 75),
    ("git/stash-list-small.stdout.txt", Format::GitStashList, 0),
    ("git/stash-list-error.stderr.txt", Format::GitStashList, 0),
    ("git/reflog-large.stdout.txt", Format::GitReflog, 75),
    ("git/reflog-small.stdout.txt", Format::GitReflog, 0),
    ("git/reflog-error.stderr.txt", Format::GitReflog, 0),
    (
        "git/submodule-status-large.stdout.txt",
        Format::GitSubmoduleStatus,
        60,
    ),
    (
        "git/submodule-status-small.stdout.txt",
        Format::GitSubmoduleStatus,
        0,
    ),
    (
        "git/submodule-status-error.stderr.txt",
        Format::GitSubmoduleStatus,
        0,
    ),
    (
        "git/worktree-list-large.stdout.txt",
        Format::GitWorktreeList,
        55,
    ),
    (
        "git/worktree-list-small.stdout.txt",
        Format::GitWorktreeList,
        0,
    ),
    (
        "git/worktree-list-error.stderr.txt",
        Format::GitWorktreeList,
        0,
    ),
    ("git/remote-v-large.stdout.txt", Format::GitRemote, 65),
    ("git/remote-v-small.stdout.txt", Format::GitRemote, 0),
    ("git/remote-v-error.stderr.txt", Format::GitRemote, 0),
    ("git/shortlog-sn-large.stdout.txt", Format::GitShortlog, 70),
    ("git/shortlog-sn-small.stdout.txt", Format::GitShortlog, 0),
    ("git/shortlog-sn-error.stderr.txt", Format::GitShortlog, 0),
    ("git/ls-tree-large.stdout.txt", Format::GitLsTree, 80),
    ("git/ls-tree-small.stdout.txt", Format::GitLsTree, 0),
    ("git/ls-tree-error.stderr.txt", Format::GitLsTree, 0),
    ("git/show-ref-large.stdout.txt", Format::GitShowRef, 80),
    ("git/show-ref-small.stdout.txt", Format::GitShowRef, 0),
    ("git/show-ref-error.stderr.txt", Format::GitShowRef, 0),
    ("git/ls-remote-large.stdout.txt", Format::GitLsRemote, 80),
    ("git/ls-remote-small.stdout.txt", Format::GitLsRemote, 0),
    ("git/ls-remote-error.stderr.txt", Format::GitLsRemote, 0),
    (
        "git/for-each-ref-large.stdout.txt",
        Format::GitForEachRef,
        80,
    ),
    (
        "git/for-each-ref-small.stdout.txt",
        Format::GitForEachRef,
        0,
    ),
    (
        "git/for-each-ref-error.stderr.txt",
        Format::GitForEachRef,
        0,
    ),
];

#[test]
fn real_output_saves_tokens_or_stays_as_it_was() {
    let mut table = format!(
        "{:<44} {:<7} {:>7} {:>7} {:>6}\n",
        "fixture", "format", "before", "after", "saved"
    );
    for (name, format, least) in FIXTURES {
        let input = read(name);
        let result = view(&input, format);
        let (before, after) = (result.report.original_tokens, result.report.emitted_tokens);
        let saved = (before - after) * 100 / before;
        table += &format!("{name:<44} {format:<7?} {before:>7} {after:>7} {saved:>5}%\n");
        if least == 0 {
            assert_eq!(result.content, input, "{name}");
        } else {
            assert!(saved >= least, "{name}: saved {saved}%, wanted {least}%");
        }
    }
    print!("{table}");
    if let Some(path) = std::env::var_os("NIKYU_SAVINGS_TABLE") {
        std::fs::write(path, table).unwrap();
    }
}
