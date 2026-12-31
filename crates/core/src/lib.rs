//! Deterministic, recoverable views of tool output. No network or model calls.
mod filters;
mod search;
mod tokens;

pub use search::{GrepError, GrepOptions, GrepOutput, MAX_GREP_CONTEXT, grep, grep_reader};
use serde::{Deserialize, Serialize};
pub use tokens::Tokenizer;

/// Whether the output of a program contains a stack trace of Python, Node.js, the JVM,
/// .NET or Rust, so that `Format::Trace` has something to work on.
#[must_use]
pub fn looks_like_trace(text: &str) -> bool {
    filters::looks_like_trace(text)
}

pub const TRANSFORM_VERSION: &str = "nikyu/1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    #[default]
    Raw,
    Logs,
    Pytest,
    Vitest,
    Ruff,
    GitStatus,
    Json,
    Cargo,
    GitDiff,
    GitLog,
    Trace,
    Npm,
    Pip,
    Dotnet,
    Pnpm,
    Yarn,
    Bun,
    Tsc,
    Eslint,
    Mypy,
    GoTest,
    NodeTest,
    Unittest,
    CargoTree,
    NpmLs,
    PnpmLs,
    PipList,
    PipFreeze,
    GoList,
    UvTree,
    GitLsFiles,
    GitBranch,
    GitTag,
    GitStashList,
    GitReflog,
    GitSubmoduleStatus,
    GitWorktreeList,
    GitRemote,
    GitShortlog,
    GitLsTree,
    GitShowRef,
    GitLsRemote,
    GitForEachRef,
}

impl Format {
    /// Every supported format in canonical CLI/MCP order.
    pub const ALL: &'static [Format] = &[
        Self::Raw,
        Self::Logs,
        Self::Pytest,
        Self::Vitest,
        Self::Ruff,
        Self::GitStatus,
        Self::Json,
        Self::Cargo,
        Self::GitDiff,
        Self::GitLog,
        Self::Trace,
        Self::Npm,
        Self::Pip,
        Self::Dotnet,
        Self::Pnpm,
        Self::Yarn,
        Self::Bun,
        Self::Tsc,
        Self::Eslint,
        Self::Mypy,
        Self::GoTest,
        Self::NodeTest,
        Self::Unittest,
        Self::CargoTree,
        Self::NpmLs,
        Self::PnpmLs,
        Self::PipList,
        Self::PipFreeze,
        Self::GoList,
        Self::UvTree,
        Self::GitLsFiles,
        Self::GitBranch,
        Self::GitTag,
        Self::GitStashList,
        Self::GitReflog,
        Self::GitSubmoduleStatus,
        Self::GitWorktreeList,
        Self::GitRemote,
        Self::GitShortlog,
        Self::GitLsTree,
        Self::GitShowRef,
        Self::GitLsRemote,
        Self::GitForEachRef,
    ];

    /// Canonical kebab-case name accepted by `--format`, `FromStr` and MCP.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Logs => "logs",
            Self::Pytest => "pytest",
            Self::Vitest => "vitest",
            Self::Ruff => "ruff",
            Self::GitStatus => "git-status",
            Self::Json => "json",
            Self::Cargo => "cargo",
            Self::GitDiff => "git-diff",
            Self::GitLog => "git-log",
            Self::Trace => "trace",
            Self::Npm => "npm",
            Self::Pip => "pip",
            Self::Dotnet => "dotnet",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
            Self::Tsc => "tsc",
            Self::Eslint => "eslint",
            Self::Mypy => "mypy",
            Self::GoTest => "go-test",
            Self::NodeTest => "node-test",
            Self::Unittest => "unittest",
            Self::CargoTree => "cargo-tree",
            Self::NpmLs => "npm-ls",
            Self::PnpmLs => "pnpm-ls",
            Self::PipList => "pip-list",
            Self::PipFreeze => "pip-freeze",
            Self::GoList => "go-list",
            Self::UvTree => "uv-tree",
            Self::GitLsFiles => "git-ls-files",
            Self::GitBranch => "git-branch",
            Self::GitTag => "git-tag",
            Self::GitStashList => "git-stash-list",
            Self::GitReflog => "git-reflog",
            Self::GitSubmoduleStatus => "git-submodule-status",
            Self::GitWorktreeList => "git-worktree-list",
            Self::GitRemote => "git-remote",
            Self::GitShortlog => "git-shortlog",
            Self::GitLsTree => "git-ls-tree",
            Self::GitShowRef => "git-show-ref",
            Self::GitLsRemote => "git-ls-remote",
            Self::GitForEachRef => "git-for-each-ref",
        }
    }

    /// Every canonical format name in `Self::ALL` order.
    #[must_use]
    pub fn all_names() -> Vec<&'static str> {
        Self::ALL.iter().map(|f| f.as_str()).collect()
    }
}

impl std::str::FromStr for Format {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .iter()
            .copied()
            .find(|f| f.as_str() == s)
            .ok_or_else(|| format!("unknown format {s:?}; use {}", Self::all_names().join(", ")))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct LineRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Default)]
pub struct Policy {
    /// Instruction blocks bypass every transform.
    pub instructions: bool,
    /// One-based inclusive ranges; matching lines remain byte-for-byte intact.
    pub protected: Vec<LineRange>,
    /// Protect every line containing any of these literal strings.
    pub keep: Vec<String>,
    pub max_tokens: Option<usize>,
    /// Never replace a view by a summary of the whole output (for example the
    /// all-green `cargo test` summary). Set it when the command did not succeed, so
    /// that a headline can never claim success for a failed or interrupted run.
    pub no_summary: bool,
}

impl Policy {
    pub(crate) fn protects(&self, line: usize, text: &str) -> bool {
        self.protected
            .iter()
            .any(|r| r.start <= line && line <= r.end)
            || self.keep.iter().any(|needle| text.contains(needle))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub version: String,
    pub format: Format,
    pub tokenizer: Tokenizer,
    pub count_kind: String,
    pub original_tokens: usize,
    pub emitted_tokens: usize,
    pub original_bytes: usize,
    pub emitted_bytes: usize,
    pub omitted_lines: usize,
    pub changed: bool,
    pub reason: String,
    pub within_budget: bool,
}

impl Report {
    #[must_use]
    pub fn saved_tokens(&self) -> usize {
        self.original_tokens.saturating_sub(self.emitted_tokens)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Compacted {
    pub content: String,
    /// Present only when recovering the full source is necessary.
    pub source: Option<String>,
    pub report: Report,
}

/// The caller must persist the original under `handle` before emitting a changed result.
/// Counts cover the exact returned content, including its recovery marker, not an API envelope.
pub fn compact(
    input: &str,
    format: Format,
    tokenizer: Tokenizer,
    handle: &str,
    policy: &Policy,
) -> Compacted {
    let before = tokenizer.count(input);
    // Lowercase only, exactly what the store accepts for recovery.
    let valid_handle = handle.len() == 32
        && handle
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    let transformed = if policy.instructions || !valid_handle || format == Format::Raw {
        None
    } else {
        filters::transform(input, format, policy)
    };
    let (candidate, removed, eligible) = match transformed {
        Some((body, removed)) if body != input => {
            let marker = if format == Format::Json {
                Some(format!(
                    "[nikyu: JSON whitespace compacted; original={handle}; use nikyu read]\n"
                ))
            } else if removed > 0 {
                Some(format!(
                    "[nikyu: {removed} lines omitted; original={handle}; use nikyu read]\n"
                ))
            } else {
                None
            };
            // Check byte guard before allocating a combined marker + body buffer.
            let total_len = marker.as_ref().map_or(0, String::len) + body.len();
            if total_len < input.len() {
                let marked = match marker {
                    Some(mut m) => {
                        m.reserve(body.len());
                        m.push_str(&body);
                        m
                    }
                    None => body,
                };
                (Some(marked), removed, true)
            } else {
                (None, removed, true)
            }
        }
        _ => (None, 0, false),
    };
    // Byte guard supplements the tokenizer guard. An estimate alone cannot promise
    // non-inflation for the eventual model, so the report always labels that case.
    // It runs first: an unchanged or byte-larger candidate is never emitted, so counting
    // it would only repeat the full tokenizer pass over large passthrough input.
    let after = candidate.as_deref().map(|c| tokenizer.count(c));
    let changed = after.is_some_and(|after| after < before);
    let content = match candidate {
        Some(c) if changed => c,
        _ => input.to_owned(),
    };
    let tokens = match after {
        Some(after) if changed => after,
        _ => before,
    };
    let reason = if policy.instructions {
        "protected-instructions"
    } else if !valid_handle {
        "invalid-recovery-handle"
    } else if changed {
        "compacted"
    } else if eligible {
        "no-net-savings"
    } else {
        "no-eligible-content"
    };
    Compacted {
        source: changed.then(|| handle.to_owned()),
        report: Report {
            version: TRANSFORM_VERSION.to_owned(),
            format,
            tokenizer,
            count_kind: tokenizer.count_kind().to_owned(),
            original_tokens: before,
            emitted_tokens: tokens,
            original_bytes: input.len(),
            emitted_bytes: content.len(),
            omitted_lines: if changed { removed } else { 0 },
            changed,
            reason: reason.to_owned(),
            // An estimate cannot prove a hard budget.
            within_budget: policy
                .max_tokens
                .is_none_or(|budget| tokenizer != Tokenizer::Estimate && tokens <= budget),
        },
        content,
    }
}
