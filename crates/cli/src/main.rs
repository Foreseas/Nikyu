mod mcp;
mod runner;

use anyhow::{Context as _, Result, bail, ensure};
use clap::{CommandFactory, Parser, Subcommand};
use nikyu_core::{Compacted, Format, Policy, Tokenizer};
use nikyu_store::Store;
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// Like `println!`, but a closed stdout becomes an error (a broken pipe exits
/// 0 in `main`) instead of a panic with exit code 101.
macro_rules! out {
    ($($arg:tt)*) => {
        writeln!(io::stdout(), $($arg)*)
    };
}

pub const MAX_INPUT: usize = 16 * 1024 * 1024;

#[derive(Parser, Debug)]
#[command(
    version,
    about = "Local, recoverable context compression for LLM tools"
)]
struct Cli {
    #[arg(long, global = true, env = "NIKYU_STORE")]
    store: Option<PathBuf>,
    #[arg(long, global = true, default_value = "default", env = "NIKYU_SESSION")]
    session: String,
    /// Text encoding, not a claim about an entire provider request.
    #[arg(long, global = true, default_value = "cl100k_base")]
    tokenizer: Tokenizer,
    /// Original retention in seconds, per session.
    #[arg(long, global = true, default_value_t = 86400)]
    ttl_seconds: u64,
    /// Session disk quota, including original content and metadata.
    #[arg(long, global = true, default_value_t = 134217728)]
    quota_bytes: u64,
    /// Longest wait for a session lock held by another process (tests, slow disks).
    #[arg(long, global = true, default_value_t = 5, hide = true)]
    lock_timeout_seconds: u64,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Compact a UTF-8 file or stdin (-); exact originals are stored locally.
    Compact {
        #[arg(default_value = "-")]
        input: PathBuf,
        #[arg(long, default_value = "raw")]
        format: Format,
        /// Emit content and metrics as JSON (metrics count content only).
        #[arg(long)]
        json: bool,
        /// Retain all lines containing this literal string; repeatable.
        #[arg(long)]
        keep: Vec<String>,
        /// Fail explicitly if safe compaction cannot satisfy this text-token budget.
        #[arg(long)]
        max_tokens: Option<usize>,
    },
    /// Run argv once; eligible output is buffered and compacted after exit.
    Run {
        /// Override conservative command detection; use raw for passthrough.
        #[arg(long)]
        format: Option<Format>,
        /// Optional deadline in seconds; terminates the child process tree.
        #[arg(long)]
        timeout_seconds: Option<u64>,
        #[arg(required = true, last = true)]
        command: Vec<OsString>,
    },
    /// Recover an original from the current store/session.
    Read {
        handle: String,
        /// One-based inclusive range, e.g. 80:130.
        #[arg(long, conflicts_with_all = ["head", "tail"])]
        lines: Option<String>,
        /// Recover only the first N lines (1-based).
        #[arg(long, conflicts_with_all = ["lines", "tail"])]
        head: Option<usize>,
        /// Recover only the last N lines (1-based).
        #[arg(long, conflicts_with_all = ["lines", "head"])]
        tail: Option<usize>,
        /// Filter recovered lines by a regular expression (prints 1-based line numbers).
        #[arg(long)]
        grep: Option<String>,
        /// Lines of context before and after each --grep match (0..=100).
        #[arg(short = 'C', long, requires = "grep")]
        context: Option<usize>,
        /// Lines of context before each --grep match (0..=100).
        #[arg(short = 'B', long, requires = "grep")]
        before_context: Option<usize>,
        /// Lines of context after each --grep match (0..=100).
        #[arg(short = 'A', long, requires = "grep")]
        after_context: Option<usize>,
        /// Case-insensitive matching for --grep.
        #[arg(short = 'i', long, requires = "grep")]
        ignore_case: bool,
        /// Treat --grep as a literal substring rather than a regular expression.
        #[arg(short = 'F', long, requires = "grep")]
        fixed_strings: bool,
        /// Select non-matching lines for --grep.
        #[arg(short = 'v', long, requires = "grep")]
        invert_match: bool,
        /// Print only the count of matching lines for --grep.
        #[arg(short = 'c', long, requires = "grep")]
        count: bool,
        /// Stop --grep after matching at most N lines.
        #[arg(long, requires = "grep")]
        max_matches: Option<usize>,
        #[arg(long, default_value_t = 1048576)]
        max_bytes: usize,
        /// Write recovered output atomically to a file instead of stdout.
        #[arg(short = 'o', long)]
        output: Option<PathBuf>,
        /// Overwrite an existing regular destination file when using --output.
        #[arg(long, requires = "output")]
        force: bool,
    },
    /// Count UTF-8 text using the selected encoding.
    Count {
        #[arg(default_value = "-")]
        input: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Show metadata for one stored handle without dumping its payload.
    Info {
        handle: String,
        /// Search across all local sessions (read-only, no locks).
        #[arg(long)]
        all_sessions: bool,
        /// Emit metadata as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List handles in the current store/session (newest first).
    List {
        /// Filter entries to a single format.
        #[arg(long)]
        format: Option<Format>,
        /// Include expired records that have not yet been pruned.
        #[arg(long)]
        expired: bool,
        /// Maximum number of entries to show (0 for all).
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// List records across all local sessions without locking or modifying store files.
        #[arg(long)]
        all_sessions: bool,
        /// Emit entries as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Local recorded output savings; does not estimate your API bill.
    Stats {
        /// Break down recorded outputs and savings by format.
        #[arg(long)]
        by_format: bool,
        /// Aggregate active recorded totals across all local sessions (read-only).
        #[arg(long)]
        all_sessions: bool,
        #[arg(long)]
        json: bool,
    },
    /// Verify integrity of stored records and archived originals without modifying the store.
    Verify {
        /// Verify integrity across all local sessions (read-only, no locks).
        #[arg(long)]
        all_sessions: bool,
        /// Emit verification report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List local sessions in the store (read-only, newest first) or delete an inactive session.
    Sessions {
        /// Optional subcommand (omit to list sessions).
        #[command(subcommand)]
        action: Option<SessionAction>,
        /// Emit a JSON array instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Delete a single stored handle (metadata and archived original) from the session.
    #[command(visible_alias = "delete")]
    Rm {
        handle: String,
        /// Emit delete summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete only expired records in the selected session (or across all sessions with --all-sessions).
    Prune {
        /// Preview expired records, orphans, and bytes that would be removed without deleting anything.
        #[arg(long)]
        dry_run: bool,
        /// Prune expired records across all local sessions and remove empty inactive session directories.
        #[arg(long)]
        all_sessions: bool,
        /// Emit prune summary as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check store access, selected encoding, and supported capabilities.
    Doctor {
        /// Emit diagnostics as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print a completion script for a shell (bash, zsh, fish, powershell, elvish).
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Serve file compaction and recovery over MCP stdio, confined to one root.
    Mcp {
        #[arg(long, default_value = ".")]
        root: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
enum SessionAction {
    /// Delete an inactive local session and all of its stored records.
    #[command(visible_alias = "delete")]
    Rm {
        /// Session ID to delete (must not be the active session).
        #[arg(value_name = "SESSION")]
        session_id: String,
        /// Emit delete summary as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug)]
pub(crate) struct Context {
    pub store: PathBuf,
    pub session: String,
    pub tokenizer: Tokenizer,
    pub ttl: u64,
    pub quota: u64,
    pub lock_timeout: std::time::Duration,
}

impl Context {
    pub fn open_store(&self) -> Result<Store> {
        Ok(Store::open(&self.store, &self.session)?
            .with_limits(self.ttl, self.quota)
            .with_lock_timeout(self.lock_timeout))
    }

    pub fn compact(&self, input: &str, format: Format, policy: &Policy) -> Result<Compacted> {
        self.compact_limited(input, format, policy, usize::MAX)
    }

    pub fn compact_limited(
        &self,
        input: &str,
        format: Format,
        policy: &Policy,
        max_bytes: usize,
    ) -> Result<Compacted> {
        let (id, result) = self.prepare(input, format, policy, max_bytes)?;
        // Persist before exposing a handle. Failure propagates to compact/MCP.
        self.open_store()?.record(&id, input, &result)?;
        Ok(result)
    }

    /// Compact several inputs without holding the store lock, then persist
    /// them together under one lock. All or nothing; the command wrapper
    /// emits every captured original when this fails.
    pub fn compact_batch(
        &self,
        inputs: &[&str],
        format: Format,
        no_summary: bool,
    ) -> Result<Vec<Compacted>> {
        let policy = Policy {
            no_summary,
            ..Policy::default()
        };
        let prepared = inputs
            .iter()
            .map(|input| self.prepare(input, format, &policy, usize::MAX))
            .collect::<Result<Vec<_>>>()?;
        let entries: Vec<_> = prepared
            .iter()
            .zip(inputs)
            .map(|((id, result), input)| (id.as_str(), *input, result))
            .collect();
        self.open_store()?.record_batch(&entries)?;
        Ok(prepared.into_iter().map(|(_, result)| result).collect())
    }

    /// Validate and compact one input under a fresh handle; nothing is stored yet.
    fn prepare(
        &self,
        input: &str,
        format: Format,
        policy: &Policy,
        max_bytes: usize,
    ) -> Result<(String, Compacted)> {
        ensure!(
            input.len() <= MAX_INPUT,
            "input exceeds 16 MiB; select a smaller source range"
        );
        ensure!(
            self.ttl > 0,
            "ttl-seconds must be positive so recovery remains available"
        );
        ensure!(
            policy.max_tokens.is_none() || self.tokenizer != Tokenizer::Estimate,
            "a token budget requires a supported exact encoding"
        );
        // Every line contains "" and most contain " ": such a value would
        // silently protect everything and disable compaction.
        ensure!(
            policy.keep.iter().all(|value| !value.trim().is_empty()),
            "keep values must not be empty or whitespace-only; they would protect every line"
        );
        let id = nikyu_store::handle();
        let result = nikyu_core::compact(input, format, self.tokenizer, &id, policy);
        ensure!(
            result.content.len() <= max_bytes,
            "result exceeds byte limit; request a smaller line range"
        );
        ensure!(
            result.report.within_budget,
            "cannot fit protected output: {} text tokens required; budget is {}",
            result.report.emitted_tokens,
            policy.max_tokens.unwrap_or_default()
        );
        Ok((id, result))
    }
}

/// Say what a session-lock timeout means for this command; other errors pass unchanged.
pub(crate) fn explain_busy(error: anyhow::Error, outcome: &'static str) -> anyhow::Error {
    if nikyu_store::is_busy(&error) {
        error.context(outcome)
    } else {
        error
    }
}

pub fn read_bounded(reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "input exceeds byte limit ({limit})");
    Ok(bytes)
}

fn input_text(path: &Path) -> Result<String> {
    let bytes = if path == Path::new("-") {
        read_bounded(io::stdin().lock(), MAX_INPUT)?
    } else {
        read_bounded(
            File::open(path).with_context(|| format!("cannot open {}", path.display()))?,
            MAX_INPUT,
        )?
    };
    String::from_utf8(bytes)
        .context("input is not UTF-8; use raw command passthrough for binary data")
}

const LINES_HINT: &str = "use --lines START:END with one-based inclusive line numbers, e.g. 80:130";

struct TempOutputGuard {
    path: PathBuf,
    keep: bool,
}

impl Drop for TempOutputGuard {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn check_output_destination(dest: &Path, force: bool) -> Result<()> {
    match std::fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!(
                    "refusing to write to symlink destination: {}",
                    dest.display()
                );
            }
            if meta.is_dir() {
                bail!("destination is a directory: {}", dest.display());
            }
            if !force {
                bail!(
                    "destination file already exists (pass --force to overwrite): {}",
                    dest.display()
                );
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("inspecting destination {}", dest.display())),
    }
}

pub(crate) fn write_output_atomically<F>(dest: &Path, force: bool, write_fn: F) -> Result<u64>
where
    F: FnOnce(&mut std::fs::File) -> Result<u64>,
{
    ensure!(
        !dest.as_os_str().is_empty(),
        "output path must not be empty"
    );
    check_output_destination(dest, force)?;

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    let mut tmp_path = None;
    let mut tmp_file = None;
    for attempt in 0u32..64 {
        let candidate = parent.join(format!(".nikyu-export-{pid}-{nanos}-{attempt}.tmp"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                tmp_path = Some(candidate);
                tmp_file = Some(file);
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("creating temporary output file in {}", parent.display())
                });
            }
        }
    }
    let tmp_path = tmp_path.ok_or_else(|| {
        anyhow::anyhow!(
            "failed to allocate temporary output file in {}",
            parent.display()
        )
    })?;
    let mut file = tmp_file.expect("file opened alongside tmp_path");
    let mut guard = TempOutputGuard {
        path: tmp_path.clone(),
        keep: false,
    };

    let written = write_fn(&mut file)?;
    file.flush()
        .with_context(|| format!("flushing temporary output file {}", tmp_path.display()))?;
    drop(file);

    // Re-check destination immediately before committing so a symlink cannot be replaced or followed.
    check_output_destination(dest, force)?;
    if force {
        std::fs::rename(&tmp_path, dest)
            .with_context(|| format!("replacing destination {}", dest.display()))?;
        guard.keep = true;
    } else {
        match std::fs::hard_link(&tmp_path, dest) {
            Ok(()) => {
                // Hard link succeeded atomically; let guard remove the temporary name.
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                bail!(
                    "destination file already exists (pass --force to overwrite): {}",
                    dest.display()
                );
            }
            Err(_) => {
                // Fallback for filesystems that disallow hard links.
                check_output_destination(dest, false)?;
                std::fs::rename(&tmp_path, dest)
                    .with_context(|| format!("writing destination {}", dest.display()))?;
                guard.keep = true;
            }
        }
    }
    Ok(written)
}

/// Parse `--lines START:END` before touching the store, so a typo is reported first.
fn parse_lines(spec: &str) -> Result<(usize, usize)> {
    let invalid = || format!("invalid --lines {spec:?}; {LINES_HINT}");
    let (start, end) = spec.split_once(':').with_context(invalid)?;
    let start: usize = start.trim().parse().with_context(invalid)?;
    let end: usize = end.trim().parse().with_context(invalid)?;
    ensure!(start > 0 && end >= start, "{}", invalid());
    Ok((start, end))
}

fn execute(cli: Cli) -> Result<i32> {
    let store = match cli.store {
        Some(path) => path,
        None => {
            let scope = match &cli.command {
                Commands::Mcp { root } => root.canonicalize()?,
                _ => std::env::current_dir()?.canonicalize()?,
            };
            let scope = scope
                .to_str()
                .context("project path must be valid Unicode")?;
            directories::ProjectDirs::from("", "Foreseas", "Nikyu")
                .context("cannot determine user data directory; provide --store")?
                .data_local_dir()
                .join(nikyu_store::hash(scope.as_bytes()))
        }
    };
    let ctx = Context {
        store,
        session: cli.session,
        tokenizer: cli.tokenizer,
        ttl: cli.ttl_seconds,
        quota: cli.quota_bytes,
        lock_timeout: std::time::Duration::from_secs(cli.lock_timeout_seconds),
    };
    match cli.command {
        Commands::Compact {
            input,
            format,
            json,
            keep,
            max_tokens,
        } => {
            let text = input_text(&input)?;
            let result = ctx
                .compact(
                    &text,
                    format,
                    &Policy {
                        keep,
                        max_tokens,
                        ..Policy::default()
                    },
                )
                .map_err(|e| {
                    explain_busy(
                        e,
                        "no output emitted because the original could not be stored; retry or use a separate --session",
                    )
                })?;
            if json {
                out!("{}", serde_json::to_string(&result)?)?;
            } else {
                io::stdout().lock().write_all(result.content.as_bytes())?;
            }
        }
        Commands::Run {
            format,
            timeout_seconds,
            command,
        } => return runner::run(&ctx, &command, format, timeout_seconds),
        Commands::Read {
            handle,
            lines,
            head,
            tail,
            grep,
            context,
            before_context,
            after_context,
            ignore_case,
            fixed_strings,
            invert_match,
            count,
            max_matches,
            max_bytes,
            output: output_path,
            force,
        } => {
            ensure!(head != Some(0), "--head must be at least 1");
            ensure!(tail != Some(0), "--tail must be at least 1");
            ensure!(max_matches != Some(0), "--max-matches must be at least 1");
            let range = lines.as_deref().map(parse_lines).transpose()?;
            if let Some(dest) = output_path.as_deref()
                && range.is_none()
                && head.is_none()
                && tail.is_none()
                && grep.is_none()
            {
                let store = ctx.open_store()?;
                let written = write_output_atomically(dest, force, |file| {
                    store
                        .export_to_writer(&handle, file)
                        .map_err(|e| explain_busy(e, "original not read; retry"))
                })?;
                nikyu_store::warn!("wrote {written} bytes to {}", dest.display());
                return Ok(0);
            }
            let map_grep_err = |err: anyhow::Error| {
                if matches!(
                    err.downcast_ref::<nikyu_core::GrepError>(),
                    Some(nikyu_core::GrepError::OutputTooLarge { .. })
                ) {
                    anyhow::anyhow!(
                        "grep output exceeds max-bytes; narrow --grep, reduce --context, add --lines START:END, --max-matches N, or increase --max-bytes"
                    )
                } else {
                    explain_busy(err, "original not read; retry")
                }
            };
            let output = if let Some(pattern) = grep.as_deref()
                && head.is_none()
                && tail.is_none()
                && range.is_none()
            {
                let res = ctx
                    .open_store()?
                    .grep(
                        &handle,
                        pattern,
                        nikyu_core::GrepOptions {
                            ignore_case,
                            fixed_strings,
                            invert_match,
                            context: context.unwrap_or(0),
                            before_context: before_context.unwrap_or(0),
                            after_context: after_context.unwrap_or(0),
                            max_matches,
                            count_only: count,
                            start_line: 1,
                            max_bytes,
                        },
                    )
                    .map_err(map_grep_err)?;
                if count {
                    format!("{}\n", res.matches)
                } else {
                    if res.matches == 0 {
                        nikyu_store::warn!("no lines matched --grep pattern");
                    }
                    res.text
                }
            } else {
                let (content, start_line) = if let Some(count) = head {
                    let slice = ctx
                        .open_store()?
                        .read_head(&handle, count, max_bytes)
                        .map_err(|e| explain_busy(e, "original not read; retry"))?;
                    if slice.truncated {
                        nikyu_store::warn!(
                            "--head {count} output truncated to {max_bytes} bytes; increase --max-bytes for more"
                        );
                    }
                    (slice.text, slice.start_line)
                } else if let Some(count) = tail {
                    let slice = ctx
                        .open_store()?
                        .read_tail(&handle, count, max_bytes)
                        .map_err(|e| explain_busy(e, "original not read; retry"))?;
                    if slice.truncated {
                        nikyu_store::warn!(
                            "--tail {count} output truncated to {max_bytes} bytes; increase --max-bytes for more"
                        );
                    }
                    (slice.text, slice.start_line)
                } else if let Some((start, end)) = range {
                    let slice = ctx
                        .open_store()?
                        .read_range(&handle, start, end, max_bytes)
                        .map_err(|e| {
                            let e = explain_busy(e, "original not read; retry");
                            if e.to_string()
                                .starts_with("start line exceeds source length")
                            {
                                e.context(format!("--lines {start}:{end} is out of range"))
                            } else {
                                e
                            }
                        })?;
                    if slice.truncated {
                        nikyu_store::warn!(
                            "--lines {start}:{end} output truncated to {max_bytes} bytes; increase --max-bytes for more"
                        );
                    } else if end > slice.end_line {
                        nikyu_store::warn!(
                            "--lines {start}:{end} ends after the last line; returned lines {start}:{}",
                            slice.end_line
                        );
                    }
                    (slice.text, slice.start_line)
                } else {
                    let slice = ctx
                        .open_store()?
                        .read_bounded(&handle, max_bytes)
                        .map_err(|e| explain_busy(e, "original not read; retry"))?;
                    ensure!(
                        !slice.truncated,
                        "source exceeds max-bytes; request --lines START:END, --head N, --tail N, or increase --max-bytes"
                    );
                    (slice.text, 1)
                };
                if let Some(pattern) = grep.as_deref() {
                    let res = nikyu_core::grep(
                        &content,
                        pattern,
                        nikyu_core::GrepOptions {
                            ignore_case,
                            fixed_strings,
                            invert_match,
                            context: context.unwrap_or(0),
                            before_context: before_context.unwrap_or(0),
                            after_context: after_context.unwrap_or(0),
                            max_matches,
                            count_only: count,
                            start_line,
                            max_bytes,
                        },
                    )
                    .map_err(|e| map_grep_err(anyhow::Error::new(e)))?;
                    if count {
                        format!("{}\n", res.matches)
                    } else {
                        if res.matches == 0 {
                            nikyu_store::warn!("no lines matched --grep pattern");
                        }
                        res.text
                    }
                } else {
                    ensure!(
                        content.len() <= max_bytes,
                        "source exceeds max-bytes; request --lines START:END, --head N, --tail N, or increase --max-bytes"
                    );
                    content
                }
            };
            if let Some(dest) = output_path.as_deref() {
                let bytes = output.as_bytes();
                let written = write_output_atomically(dest, force, |file| {
                    file.write_all(bytes)?;
                    Ok(bytes.len() as u64)
                })?;
                nikyu_store::warn!("wrote {written} bytes to {}", dest.display());
            } else {
                io::stdout().lock().write_all(output.as_bytes())?;
            }
        }
        Commands::Count { input, json } => {
            let text = input_text(&input)?;
            let count = ctx.tokenizer.count(&text);
            if json {
                out!(
                    "{}",
                    serde_json::json!({"tokenizer":ctx.tokenizer,"count_kind":ctx.tokenizer.count_kind(),"text_tokens":count,"bytes":text.len()})
                )?;
            } else {
                out!(
                    "{count} text tokens ({:?}, {})",
                    ctx.tokenizer,
                    ctx.tokenizer.count_kind()
                )?;
            }
        }
        Commands::Info {
            handle,
            all_sessions,
            json,
        } => {
            if all_sessions {
                let found = ctx.open_store()?.info_all_sessions(&handle)?;
                if json {
                    out!("{}", serde_json::to_string(&found)?)?;
                } else {
                    out!("Session: {}", found.session_id)?;
                    print_handle_info(&found.info)?;
                }
            } else {
                let info = ctx
                    .open_store()?
                    .info(&handle)
                    .map_err(|e| explain_busy(e, "handle metadata unavailable; retry"))?;
                if json {
                    out!("{}", serde_json::to_string(&info)?)?;
                } else {
                    print_handle_info(&info)?;
                }
            }
        }
        Commands::List {
            format,
            expired,
            limit,
            all_sessions,
            json,
        } => {
            if all_sessions {
                let list =
                    ctx.open_store()?
                        .list_all_sessions(&nikyu_store::AllSessionsListOptions {
                            format,
                            include_expired: expired,
                            limit: Some(limit),
                        })?;
                if json {
                    out!("{}", serde_json::to_string(&list)?)?;
                } else if list.entries.is_empty() {
                    if format.is_none() && !expired {
                        out!(
                            "No active records across {} session(s).",
                            list.sessions_scanned
                        )?;
                    } else {
                        out!(
                            "No matching records across {} session(s).",
                            list.sessions_scanned
                        )?;
                    }
                } else {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    if expired {
                        out!(
                            "{:<14}  {:<32}  {:<10}  {:<7}  {:>10}  {:>10}  {:<8}  AGE",
                            "SESSION",
                            "HANDLE",
                            "FORMAT",
                            "STATUS",
                            "ORIG_B",
                            "EMIT_B",
                            "ARCHIVED"
                        )?;
                        for item in &list.entries {
                            let entry = &item.entry;
                            let age = format_age(now.saturating_sub(entry.created_at));
                            out!(
                                "{:<14}  {:<32}  {:<10}  {:<7}  {:>10}  {:>10}  {:<8}  {age}",
                                item.session_id,
                                entry.handle,
                                entry.format.as_str(),
                                if entry.expired { "expired" } else { "active" },
                                entry.original_bytes,
                                entry.emitted_bytes,
                                if entry.archived { "yes" } else { "no" },
                            )?;
                        }
                    } else {
                        out!(
                            "{:<14}  {:<32}  {:<10}  {:>10}  {:>10}  {:<8}  AGE",
                            "SESSION",
                            "HANDLE",
                            "FORMAT",
                            "ORIG_B",
                            "EMIT_B",
                            "ARCHIVED"
                        )?;
                        for item in &list.entries {
                            let entry = &item.entry;
                            let age = format_age(now.saturating_sub(entry.created_at));
                            out!(
                                "{:<14}  {:<32}  {:<10}  {:>10}  {:>10}  {:<8}  {age}",
                                item.session_id,
                                entry.handle,
                                entry.format.as_str(),
                                entry.original_bytes,
                                entry.emitted_bytes,
                                if entry.archived { "yes" } else { "no" },
                            )?;
                        }
                    }
                    if list.total_matching > list.entries.len() {
                        let kind = if format.is_none() && !expired {
                            "active"
                        } else {
                            "matching"
                        };
                        out!(
                            "Showing {} of {} {kind} records across {} session(s); use --limit 0 for all.",
                            list.entries.len(),
                            list.total_matching,
                            list.sessions_scanned
                        )?;
                    }
                }
                return Ok(0);
            }
            let mut entries = ctx
                .open_store()?
                .list_with(&nikyu_store::ListOptions {
                    format,
                    include_expired: expired,
                })
                .map_err(|e| explain_busy(e, "store list unavailable; retry"))?;
            let total = entries.len();
            if limit > 0 && entries.len() > limit {
                entries.truncate(limit);
            }
            if json {
                out!("{}", serde_json::to_string(&entries)?)?;
            } else if entries.is_empty() {
                if format.is_none() && !expired {
                    out!("No active records in this session.")?;
                } else {
                    out!("No matching records in this session.")?;
                }
            } else {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                if expired {
                    out!(
                        "{:<32}  {:<10}  {:<7}  {:>10}  {:>10}  {:<8}  AGE",
                        "HANDLE",
                        "FORMAT",
                        "STATUS",
                        "ORIG_B",
                        "EMIT_B",
                        "ARCHIVED"
                    )?;
                    for entry in &entries {
                        let age = format_age(now.saturating_sub(entry.created_at));
                        out!(
                            "{:<32}  {:<10}  {:<7}  {:>10}  {:>10}  {:<8}  {age}",
                            entry.handle,
                            entry.format.as_str(),
                            if entry.expired { "expired" } else { "active" },
                            entry.original_bytes,
                            entry.emitted_bytes,
                            if entry.archived { "yes" } else { "no" },
                        )?;
                    }
                } else {
                    out!(
                        "{:<32}  {:<10}  {:>10}  {:>10}  {:<8}  AGE",
                        "HANDLE",
                        "FORMAT",
                        "ORIG_B",
                        "EMIT_B",
                        "ARCHIVED"
                    )?;
                    for entry in &entries {
                        let age = format_age(now.saturating_sub(entry.created_at));
                        out!(
                            "{:<32}  {:<10}  {:>10}  {:>10}  {:<8}  {age}",
                            entry.handle,
                            entry.format.as_str(),
                            entry.original_bytes,
                            entry.emitted_bytes,
                            if entry.archived { "yes" } else { "no" },
                        )?;
                    }
                }
                if total > entries.len() {
                    let kind = if format.is_none() && !expired {
                        "active"
                    } else {
                        "matching"
                    };
                    out!(
                        "Showing {} of {total} {kind} records; use --limit 0 for all.",
                        entries.len()
                    )?;
                }
            }
        }
        Commands::Stats {
            by_format,
            all_sessions,
            json,
        } => {
            let store = ctx.open_store()?;
            if all_sessions {
                let detailed = store
                    .stats_all_sessions_detailed()
                    .map_err(|e| explain_busy(e, "stats unavailable; retry"))?;
                if json {
                    if by_format {
                        out!("{}", serde_json::to_string(&detailed)?)?;
                    } else {
                        let summary = nikyu_store::AllSessionsStats {
                            sessions_scanned: detailed.sessions_scanned,
                            stats: detailed.stats,
                        };
                        out!("{}", serde_json::to_string(&summary)?)?;
                    }
                } else {
                    let stats = &detailed.stats;
                    out!(
                        "Sessions scanned: {} | Recorded outputs: {} | Compacted: {}",
                        detailed.sessions_scanned,
                        stats.records,
                        stats.compactions
                    )?;
                    for (encoding, totals) in &stats.by_encoding {
                        out!(
                            "{encoding}: {} -> {} text tokens ({} saved)",
                            totals.original_tokens,
                            totals.emitted_tokens,
                            totals.saved_tokens
                        )?;
                    }
                    if by_format {
                        if detailed.by_format.is_empty() {
                            out!("By format: (none)")?;
                        } else {
                            out!("By format:")?;
                            for entry in &detailed.by_format {
                                out!(
                                    "  {}: {} handles ({} compacted) | {} -> {} B ({} B saved) | {} text tokens saved",
                                    entry.format.as_str(),
                                    entry.records,
                                    entry.compactions,
                                    entry.original_bytes,
                                    entry.emitted_bytes,
                                    entry.saved_bytes,
                                    entry.saved_tokens
                                )?;
                            }
                        }
                    }
                    out!(
                        "Local output counts only. Excludes provider framing, caching, recovery calls, and unrecorded passthrough."
                    )?;
                }
            } else {
                let detailed = store
                    .stats_detailed()
                    .map_err(|e| explain_busy(e, "stats unavailable; retry"))?;
                if json {
                    if by_format {
                        out!("{}", serde_json::to_string(&detailed)?)?;
                    } else {
                        out!("{}", serde_json::to_string(&detailed.stats)?)?;
                    }
                } else {
                    let stats = &detailed.stats;
                    out!(
                        "Recorded outputs: {} | Compacted: {}",
                        stats.records,
                        stats.compactions
                    )?;
                    for (encoding, totals) in &stats.by_encoding {
                        out!(
                            "{encoding}: {} -> {} text tokens ({} saved)",
                            totals.original_tokens,
                            totals.emitted_tokens,
                            totals.saved_tokens
                        )?;
                    }
                    if by_format {
                        if detailed.by_format.is_empty() {
                            out!("By format: (none)")?;
                        } else {
                            out!("By format:")?;
                            for entry in &detailed.by_format {
                                out!(
                                    "  {}: {} handles ({} compacted) | {} -> {} B ({} B saved) | {} text tokens saved",
                                    entry.format.as_str(),
                                    entry.records,
                                    entry.compactions,
                                    entry.original_bytes,
                                    entry.emitted_bytes,
                                    entry.saved_bytes,
                                    entry.saved_tokens
                                )?;
                            }
                        }
                    }
                    out!(
                        "Local output counts only. Excludes provider framing, caching, recovery calls, and unrecorded passthrough."
                    )?;
                }
            }
        }
        Commands::Verify { all_sessions, json } => {
            if all_sessions {
                let report = ctx.open_store()?.verify_all_sessions()?;
                if json {
                    out!("{}", serde_json::to_string(&report)?)?;
                } else {
                    out!("Sessions scanned: {}", report.sessions_scanned)?;
                    out!(
                        "Checked: {} records ({} active, {} expired, {} corrupt, {} skipped)",
                        report.checked_records,
                        report.valid_active,
                        report.valid_expired,
                        report.corrupt_records,
                        report.skipped_records
                    )?;
                    out!(
                        "Orphans: {} | Quarantined: {}",
                        report.orphan_files,
                        report.quarantined_files
                    )?;
                    if report.is_clean() {
                        out!("Store integrity OK.")?;
                    } else {
                        for issue in &report.issues {
                            out!(
                                "  [{}] {}/{}: {}",
                                issue.kind.as_str(),
                                issue.session_id,
                                issue.file,
                                issue.detail
                            )?;
                        }
                    }
                }
                if !report.is_clean() {
                    return Ok(1);
                }
            } else {
                let report = ctx
                    .open_store()?
                    .verify()
                    .map_err(|e| explain_busy(e, "store verification unavailable; retry"))?;
                if json {
                    out!("{}", serde_json::to_string(&report)?)?;
                } else {
                    out!(
                        "Checked: {} records ({} active, {} expired, {} corrupt, {} skipped)",
                        report.checked_records,
                        report.valid_active,
                        report.valid_expired,
                        report.corrupt_records,
                        report.skipped_records
                    )?;
                    out!(
                        "Orphans: {} | Quarantined: {}",
                        report.orphan_files,
                        report.quarantined_files
                    )?;
                    if report.is_clean() {
                        out!("Store integrity OK.")?;
                    } else {
                        for issue in &report.issues {
                            out!(
                                "  [{}] {}: {}",
                                issue.kind.as_str(),
                                issue.file,
                                issue.detail
                            )?;
                        }
                    }
                }
                if !report.is_clean() {
                    return Ok(1);
                }
            }
        }
        Commands::Sessions { action, json } => match action {
            Some(SessionAction::Rm {
                session_id,
                json: rm_json,
            }) => {
                let report = ctx
                    .open_store()?
                    .delete_session(&session_id)
                    .map_err(|e| explain_busy(e, "session deletion unavailable; retry"))?;
                if json || rm_json {
                    out!("{}", serde_json::to_string(&report)?)?;
                } else {
                    out!(
                        "Deleted session {} ({} records, {} files, {} bytes freed).",
                        report.session_id,
                        report.removed_records,
                        report.removed_files,
                        report.freed_bytes
                    )?;
                }
            }
            None => {
                let sessions = ctx.open_store()?.list_sessions()?;
                if json {
                    out!("{}", serde_json::to_string(&sessions)?)?;
                } else if sessions.is_empty() {
                    out!("No sessions found in this store.")?;
                } else {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    out!(
                        "{:<24}  {:<7}  {:>7}  {:>6}  {:>7}  {:>10}  UPDATED",
                        "SESSION",
                        "CURRENT",
                        "RECORDS",
                        "ACTIVE",
                        "EXPIRED",
                        "BYTES"
                    )?;
                    for s in &sessions {
                        let updated = if s.last_updated_unix == 0 {
                            "-".to_owned()
                        } else {
                            format_age(now.saturating_sub(s.last_updated_unix))
                        };
                        out!(
                            "{:<24}  {:<7}  {:>7}  {:>6}  {:>7}  {:>10}  {updated}",
                            s.session_id,
                            if s.current { "*" } else { "-" },
                            s.records,
                            s.active_records,
                            s.expired_records,
                            s.total_bytes
                        )?;
                    }
                }
            }
        },
        Commands::Rm { handle, json } => {
            let report = ctx
                .open_store()?
                .delete(&handle)
                .map_err(|e| explain_busy(e, "handle deletion unavailable; retry"))?;
            if json {
                out!("{}", serde_json::to_string(&report)?)?;
            } else {
                out!(
                    "Deleted {} ({} bytes freed).",
                    report.handle,
                    report.freed_bytes
                )?;
            }
        }
        Commands::Prune {
            dry_run,
            all_sessions,
            json,
        } => {
            if all_sessions {
                let store = ctx.open_store()?;
                let report = if dry_run {
                    store
                        .prune_all_sessions_dry_run()
                        .map_err(|e| explain_busy(e, "prune preview unavailable; retry"))?
                } else {
                    store
                        .prune_all_sessions()
                        .map_err(|e| explain_busy(e, "nothing pruned; retry"))?
                };
                if json {
                    out!("{}", serde_json::to_string(&report)?)?;
                } else {
                    let total = report.pruned_records + report.pruned_orphans;
                    if dry_run {
                        out!(
                            "Would remove {total} expired entries ({} files, {} bytes) and {} empty sessions across {} sessions.",
                            report.removed_files,
                            report.freed_bytes,
                            report.sessions_removed,
                            report.sessions_scanned
                        )?;
                    } else {
                        out!(
                            "Removed {total} expired entries ({} files, {} bytes) and {} empty sessions across {} sessions.",
                            report.removed_files,
                            report.freed_bytes,
                            report.sessions_removed,
                            report.sessions_scanned
                        )?;
                    }
                }
            } else if dry_run {
                let report = ctx
                    .open_store()?
                    .prune_dry_run()
                    .map_err(|e| explain_busy(e, "prune preview unavailable; retry"))?;
                if json {
                    out!("{}", serde_json::to_string(&report)?)?;
                } else {
                    let total = report.removed_records + report.removed_orphans;
                    out!(
                        "Would remove {total} expired entries ({} files, {} bytes).",
                        report.removed_files,
                        report.reclaimed_bytes
                    )?;
                }
            } else if json {
                let report = ctx
                    .open_store()?
                    .prune_report()
                    .map_err(|e| explain_busy(e, "nothing pruned; retry"))?;
                out!("{}", serde_json::to_string(&report)?)?;
            } else {
                let removed = ctx
                    .open_store()?
                    .prune()
                    .map_err(|e| explain_busy(e, "nothing pruned; retry"))?;
                out!("Removed {removed} expired records.")?;
            }
        }
        Commands::Doctor { json } => {
            ctx.open_store()?
                .stats()
                .map_err(|e| explain_busy(e, "store check incomplete; retry"))?;
            if json {
                out!(
                    "{}",
                    serde_json::json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "store": ctx.store,
                        "session": ctx.session,
                        "tokenizer": ctx.tokenizer,
                        "count_kind": ctx.tokenizer.count_kind(),
                        "formats": Format::all_names(),
                        "ttl_seconds": ctx.ttl,
                        "quota_bytes": ctx.quota,
                        "network": false,
                        "telemetry": false,
                    })
                )?;
            } else {
                out!("Nikyu {}", env!("CARGO_PKG_VERSION"))?;
                out!("Store: {} | Session: {}", ctx.store.display(), ctx.session)?;
                out!(
                    "Encoding: {:?} ({})",
                    ctx.tokenizer,
                    ctx.tokenizer.count_kind()
                )?;
                out!("Formats: {}", Format::all_names().join(", "))?;
                out!("MCP: confined file access and recovery, no command execution")?;
                out!(
                    "Originals: local, expires after {} seconds; session quota {} bytes",
                    ctx.ttl,
                    ctx.quota
                )?;
                out!(
                    "No network requests or telemetry. Host permissions still govern command execution."
                )?;
            }
        }
        Commands::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "nikyu", &mut script);
            io::stdout().lock().write_all(&script)?;
        }
        Commands::Mcp { root } => mcp::serve(&ctx, &root)?,
    }
    Ok(0)
}

fn format_age(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

fn main() {
    match execute(Cli::parse()) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
            {
                std::process::exit(0);
            }
            nikyu_store::warn!("{error:#}");
            std::process::exit(2);
        }
    }
}

fn print_handle_info(info: &nikyu_store::HandleInfo) -> Result<()> {
    out!("Handle: {}", info.handle)?;
    out!("Status: {}", info.status)?;
    out!(
        "Format: {} | Changed: {}",
        info.format.as_str(),
        info.changed
    )?;
    out!(
        "Archived: {} | Source present: {}",
        if info.archived { "yes" } else { "no" },
        if info.source_present { "yes" } else { "no" }
    )?;
    if let Some(lines) = info.source_lines {
        out!(
            "Original: {} bytes ({lines} lines) | Emitted: {} bytes | Omitted lines: {}",
            info.original_bytes,
            info.emitted_bytes,
            info.omitted_lines
        )?;
    } else {
        out!(
            "Original: {} bytes | Emitted: {} bytes | Omitted lines: {}",
            info.original_bytes,
            info.emitted_bytes,
            info.omitted_lines
        )?;
    }
    out!(
        "Tokens ({:?}/{}): {} -> {} ({} saved)",
        info.tokenizer,
        info.count_kind,
        info.original_tokens,
        info.emitted_tokens,
        info.saved_tokens
    )?;
    out!("SHA-256: {}", info.sha256)?;
    out!(
        "Created: {} | Expires: {}",
        info.created_at,
        info.expires_at
    )?;
    Ok(())
}
