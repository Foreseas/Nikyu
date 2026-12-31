//! Project/session-scoped originals, atomic records, expiry, and local metrics.
use anyhow::{Context, Result, bail, ensure};
use nikyu_core::{Compacted, Report};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_RECORD_BYTES: u64 = 64 * 1024;
const MAX_SOURCE_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_QUOTA: u64 = 128 * 1024 * 1024;
/// Print a `nikyu:`-prefixed warning on stderr. Never panics: a closed or
/// broken stderr (for example `2>&1 | head`) must not change an exit status.
#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => {
        $crate::warn_args(::std::format_args!($($arg)*))
    };
}

#[doc(hidden)]
pub fn warn_args(args: std::fmt::Arguments<'_>) {
    if capturing_warnings() {
        eprintln!("nikyu: {args}");
        return;
    }
    let _ = writeln!(io::stderr().lock(), "nikyu: {args}");
}

static CAPTURE_WARNINGS: AtomicBool = AtomicBool::new(false);

/// Test hook: route warnings through `eprintln!` so libtest captures them.
/// Integration tests opt in; binaries never call it and keep the
/// non-panicking `io::stderr()` path.
#[doc(hidden)]
pub fn capture_warnings_in_tests() {
    CAPTURE_WARNINGS.store(true, Ordering::Relaxed);
}

fn capturing_warnings() -> bool {
    cfg!(test) || CAPTURE_WARNINGS.load(Ordering::Relaxed)
}

/// Longest wait for another process holding the session lock.
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const LOCK_BACKOFF_START: Duration = Duration::from_millis(10);
const LOCK_BACKOFF_MAX: Duration = Duration::from_millis(250);
/// Writes prune expired records at most this often per session.
pub const DEFAULT_PRUNE_INTERVAL: Duration = Duration::from_secs(60);
/// Unix seconds of the last completed prune, one per session directory.
const PRUNE_MARKER: &str = ".last-prune";

/// The session lock stayed held by another process for the whole wait.
/// Callers decide how to fall back; the error itself makes no promise.
#[derive(Debug)]
pub struct StoreBusy {
    pub waited: Duration,
}

impl std::fmt::Display for StoreBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "store is busy: another nikyu process held the session lock for {:.1} s",
            self.waited.as_secs_f64()
        )
    }
}

impl std::error::Error for StoreBusy {}

/// True when `error` (or any cause) is a [`StoreBusy`] timeout.
#[must_use]
pub fn is_busy(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<StoreBusy>())
}

/// Schema of the records this version writes. Schema 1 records are still read.
/// Schema 2 marks records whose report may name a format or tokenizer that a 0.1
/// reader does not know: such a reader skips them instead of quarantining them.
const SCHEMA: u8 = 2;

/// The fields of a record that do not depend on the formats a version knows.
#[derive(Deserialize)]
#[allow(dead_code)]
struct RecordHeader {
    handle: String,
    created_at: u64,
    expires_at: u64,
    sha256: String,
    archived: bool,
    report: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Record {
    pub schema: u8,
    pub handle: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub sha256: String,
    pub archived: bool,
    pub report: Report,
}

/// Detailed metadata for one stored handle together with its owning session ID,
/// returned by [`Store::info_all_sessions`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionHandleInfo {
    pub session_id: String,
    #[serde(flatten)]
    pub info: HandleInfo,
}

/// Detailed metadata for one stored handle, returned by [`Store::info`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandleInfo {
    pub handle: String,
    pub status: String,
    pub created_at: u64,
    pub expires_at: u64,
    pub sha256: String,
    pub archived: bool,
    pub source_present: bool,
    pub source_lines: Option<usize>,
    pub format: nikyu_core::Format,
    pub tokenizer: nikyu_core::Tokenizer,
    pub count_kind: String,
    pub changed: bool,
    pub reason: String,
    pub original_bytes: usize,
    pub emitted_bytes: usize,
    pub original_tokens: usize,
    pub emitted_tokens: usize,
    pub saved_tokens: usize,
    pub omitted_lines: usize,
}

/// Summary of a record in the session store, returned by [`Store::list`] and [`Store::list_with`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredEntry {
    pub handle: String,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default)]
    pub expired: bool,
    pub archived: bool,
    pub format: nikyu_core::Format,
    pub changed: bool,
    pub original_bytes: usize,
    pub emitted_bytes: usize,
    pub original_tokens: usize,
    pub emitted_tokens: usize,
    pub saved_tokens: usize,
    pub omitted_lines: usize,
}

/// Filter and pagination options for [`Store::list_all_sessions`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AllSessionsListOptions {
    pub format: Option<nikyu_core::Format>,
    pub include_expired: bool,
    /// Maximum number of entries to return (`0` or `None` returns all matching entries).
    pub limit: Option<usize>,
}

/// One stored handle together with its owning session ID, returned inside [`AllSessionsList`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionStoredEntry {
    pub session_id: String,
    #[serde(flatten)]
    pub entry: StoredEntry,
}

/// Read-only listing across all local sessions, returned by [`Store::list_all_sessions`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AllSessionsList {
    pub sessions_scanned: usize,
    pub total_matching: usize,
    pub entries: Vec<SessionStoredEntry>,
}

/// Filter options for [`Store::list_with`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListOptions {
    pub format: Option<nikyu_core::Format>,
    pub include_expired: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Stats {
    pub records: usize,
    pub compactions: usize,
    pub original_bytes: usize,
    pub emitted_bytes: usize,
    pub by_encoding: std::collections::BTreeMap<String, TokenTotals>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenTotals {
    pub original_tokens: usize,
    pub emitted_tokens: usize,
    pub saved_tokens: usize,
}

/// Local recorded output totals for one format, returned by [`Store::stats_by_format`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FormatStats {
    pub format: nikyu_core::Format,
    pub records: usize,
    pub compactions: usize,
    pub original_bytes: usize,
    pub emitted_bytes: usize,
    pub saved_bytes: usize,
    pub original_tokens: usize,
    pub emitted_tokens: usize,
    pub saved_tokens: usize,
    pub by_encoding: std::collections::BTreeMap<String, TokenTotals>,
}

/// Overall session stats together with per-format totals, returned by [`Store::stats_detailed`].
#[derive(Debug, Default, Serialize)]
pub struct StatsWithFormats {
    #[serde(flatten)]
    pub stats: Stats,
    pub by_format: Vec<FormatStats>,
}

/// Aggregated local stats across all sessions, returned by [`Store::stats_all_sessions`].
#[derive(Debug, Default, Serialize)]
pub struct AllSessionsStats {
    pub sessions_scanned: usize,
    #[serde(flatten)]
    pub stats: Stats,
}

/// Aggregated local stats across all sessions together with per-format totals,
/// returned by [`Store::stats_all_sessions_detailed`].
#[derive(Debug, Default, Serialize)]
pub struct AllSessionsDetailedStats {
    pub sessions_scanned: usize,
    #[serde(flatten)]
    pub stats: Stats,
    pub by_format: Vec<FormatStats>,
}

/// Classification of one integrity or cleanliness issue found by [`Store::verify`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VerifyIssueKind {
    CorruptMetadata,
    UnsupportedMetadata,
    MissingSource,
    SourceTooLarge,
    Sha256Mismatch,
    SourceReadError,
    OrphanSource,
    StaleStaging,
    QuarantinedFile,
    NonRegularEntry,
}

impl VerifyIssueKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CorruptMetadata => "corrupt_metadata",
            Self::UnsupportedMetadata => "unsupported_metadata",
            Self::MissingSource => "missing_source",
            Self::SourceTooLarge => "source_too_large",
            Self::Sha256Mismatch => "sha256_mismatch",
            Self::SourceReadError => "source_read_error",
            Self::OrphanSource => "orphan_source",
            Self::StaleStaging => "stale_staging",
            Self::QuarantinedFile => "quarantined_file",
            Self::NonRegularEntry => "non_regular_entry",
        }
    }
}

/// One problem discovered by [`Store::verify`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyIssue {
    pub kind: VerifyIssueKind,
    pub file: String,
    pub handle: Option<String>,
    pub detail: String,
}

/// Read-only integrity report returned by [`Store::verify`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyReport {
    pub checked_records: usize,
    pub valid_active: usize,
    pub valid_expired: usize,
    pub corrupt_records: usize,
    pub skipped_records: usize,
    pub orphan_files: usize,
    pub quarantined_files: usize,
    pub issues: Vec<VerifyIssue>,
}

impl VerifyReport {
    /// True when no corrupt/damaged records, missing/mismatched sources,
    /// orphan/staging files, or quarantined files were found.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }
}

/// One integrity finding discovered across local sessions by [`Store::verify_all_sessions`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionVerifyIssue {
    pub session_id: String,
    pub kind: VerifyIssueKind,
    pub file: String,
    pub handle: Option<String>,
    pub detail: String,
}

/// Read-only integrity report across all local sessions, returned by
/// [`Store::verify_all_sessions`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyAllReport {
    pub sessions_scanned: usize,
    pub ok: bool,
    pub checked_records: usize,
    pub valid_active: usize,
    pub valid_expired: usize,
    pub valid_records: usize,
    pub corrupt_records: usize,
    pub skipped_records: usize,
    pub orphan_files: usize,
    pub quarantined_files: usize,
    pub issues: Vec<SessionVerifyIssue>,
}

impl VerifyAllReport {
    /// True when no corrupt/damaged records, missing/mismatched sources,
    /// orphan/staging files, or quarantined files were found in any session.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }
}

/// Classification of one file targeted by [`Store::prune_dry_run`] or [`Store::prune_report`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PruneEntryKind {
    ExpiredMetadata,
    ExpiredSource,
    OrphanSource,
    StaleStaging,
    QuarantinedFile,
}

/// One file targeted by [`Store::prune_dry_run`] or [`Store::prune_report`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PruneEntry {
    pub file: String,
    pub kind: PruneEntryKind,
    pub bytes: u64,
}

/// Summary of expired/orphan entries removed (or that would be removed in dry-run mode).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PruneReport {
    pub dry_run: bool,
    pub removed_records: usize,
    pub removed_orphans: usize,
    pub removed_files: usize,
    pub reclaimed_bytes: u64,
    pub entries: Vec<PruneEntry>,
}

/// Summary of expired/orphan entries and empty inactive sessions removed across
/// all local sessions (or that would be removed in dry-run mode).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PruneAllReport {
    pub dry_run: bool,
    pub sessions_scanned: usize,
    pub sessions_removed: usize,
    pub pruned_records: usize,
    pub pruned_orphans: usize,
    pub removed_files: usize,
    pub freed_bytes: u64,
}

/// Read-only summary of one local session directory, returned by [`Store::list_sessions`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSummary {
    pub session_id: String,
    pub records: usize,
    pub active_records: usize,
    pub expired_records: usize,
    pub total_bytes: u64,
    pub last_updated_unix: u64,
    pub current: bool,
}

/// Summary of a single handle removed by [`Store::delete`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeleteReport {
    pub handle: String,
    pub deleted: bool,
    pub freed_bytes: u64,
}

/// Summary of an inactive local session removed by [`Store::delete_session`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeleteSessionReport {
    pub session_id: String,
    pub deleted: bool,
    pub removed_records: usize,
    pub removed_files: usize,
    pub freed_bytes: u64,
}

#[derive(Debug)]
pub struct Store {
    root: PathBuf,
    sessions_dir: PathBuf,
    dir: PathBuf,
    ttl: u64,
    quota: u64,
    lock_timeout: Duration,
    prune_interval: Duration,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[must_use]
pub fn handle() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
#[must_use]
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn is_internal_session_file(name: &str) -> bool {
    name == ".lock" || name == PRUNE_MARKER
}

fn is_known_session_store_file(name: &str) -> bool {
    is_internal_session_file(name)
        || name.starts_with("staging-")
        || is_quarantined(name)
        || name
            .strip_suffix(".json")
            .or_else(|| name.strip_suffix(".txt"))
            .is_some_and(valid_handle)
}

fn valid_session_name(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 64
        && session
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn valid_handle(handle: &str) -> bool {
    handle.len() == 32
        && handle
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn secure_dir(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "store path is not a regular directory: {}",
            path.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                secure_dir(parent)?;
            }
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(path) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(path)?;
                    ensure!(
                        meta.is_dir() && !meta.file_type().is_symlink(),
                        "unsafe store directory"
                    );
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn regular_file(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "refusing non-regular store file"
    );
    Ok(())
}

/// Count lines in a regular source file using a fixed buffer without loading
/// the payload into memory. Matches `str::split_inclusive('\n').count()`.
fn count_file_lines(path: &Path) -> Result<usize> {
    let file = File::open(path)?;
    let mut reader = file.take(MAX_SOURCE_BYTES + 1);
    let mut buf = [0u8; 8192];
    let mut total_bytes = 0u64;
    let mut newlines = 0usize;
    let mut last_byte = None;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total_bytes += n as u64;
        ensure!(
            total_bytes <= MAX_SOURCE_BYTES,
            "archived source exceeds size limit"
        );
        newlines += buf[..n].iter().filter(|&&b| b == b'\n').count();
        last_byte = Some(buf[n - 1]);
    }
    Ok(match last_byte {
        None => 0,
        Some(b'\n') => newlines,
        Some(_) => newlines + 1,
    })
}

/// A regular file that is not a symlink. Never follows links.
fn is_regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// `<handle>.json.corrupt-<suffix>` or `<handle>.txt.corrupt-<suffix>`.
fn is_quarantined(name: &str) -> bool {
    name.split_once(".corrupt-").is_some_and(|(base, _)| {
        base.strip_suffix(".json")
            .or_else(|| base.strip_suffix(".txt"))
            .is_some_and(valid_handle)
    })
}

/// Result of reading one metadata record.
enum Loaded {
    Record(Record),
    /// Not parseable as a record: moved to quarantine.
    Corrupt(String),
    /// Readable but not usable by this version (schema, handle, size, file type): left in place.
    Skipped(String),
}

/// A record that was quarantined because its metadata could not be parsed.
#[derive(Debug)]
pub struct QuarantinedRecord {
    pub handle: String,
}

impl std::fmt::Display for QuarantinedRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "source {} was quarantined as corrupt; it cannot be recovered by handle",
            self.handle
        )
    }
}

impl std::error::Error for QuarantinedRecord {}

impl Store {
    /// Open (creating it if needed) the store for `session` under `root`.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `session` is not 1-64 ASCII letters, digits, `-` or `_`;
    /// - a store directory cannot be created or is not a regular directory (for example a symlink).
    pub fn open(root: &Path, session: &str) -> Result<Self> {
        ensure!(
            !session.is_empty()
                && session.len() <= 64
                && session
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_'),
            "session must contain 1-64 letters, digits, '-' or '_'"
        );
        let sessions_dir = root.join("sessions");
        let dir = sessions_dir.join(session);
        secure_dir(root)?;
        secure_dir(&sessions_dir)?;
        secure_dir(&dir)?;
        Ok(Self {
            root: root.to_path_buf(),
            sessions_dir,
            dir,
            ttl: 24 * 3600,
            quota: DEFAULT_QUOTA,
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
            prune_interval: DEFAULT_PRUNE_INTERVAL,
        })
    }

    /// Bound the wait for a session lock held by another process.
    #[must_use]
    pub fn with_lock_timeout(mut self, timeout: Duration) -> Self {
        self.lock_timeout = timeout;
        self
    }

    /// Minimum time between prunes triggered by writes. `prune` always runs,
    /// and a write that would exceed the quota prunes first regardless.
    #[must_use]
    pub fn with_prune_interval(mut self, interval: Duration) -> Self {
        self.prune_interval = interval;
        self
    }

    #[must_use]
    pub fn with_limits(mut self, ttl_seconds: u64, quota_bytes: u64) -> Self {
        self.ttl = ttl_seconds;
        self.quota = quota_bytes;
        self
    }

    fn lock(&self) -> Result<File> {
        secure_dir(&self.root)?;
        secure_dir(&self.sessions_dir)?;
        secure_dir(&self.dir)?;
        let path = self.dir.join(".lock");
        match fs::symlink_metadata(&path) {
            Ok(_) => regular_file(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path)?;
        // Concurrent agent tool calls are normal: wait with bounded backoff
        // instead of failing on the first contended attempt.
        let start = Instant::now();
        let mut delay = LOCK_BACKOFF_START;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) => {
                    let waited = start.elapsed();
                    if waited >= self.lock_timeout {
                        return Err(StoreBusy { waited }.into());
                    }
                    std::thread::sleep(delay.min(self.lock_timeout - waited));
                    delay = (delay * 2).min(LOCK_BACKOFF_MAX);
                }
                Err(std::fs::TryLockError::Error(e)) => {
                    return Err(anyhow::Error::new(e).context("cannot lock store session"));
                }
            }
        }
    }

    /// Metadata records named `<handle>.json`. Other files, directories and
    /// symlinks are ignored and never followed.
    fn paths(&self) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(valid_handle)
                && is_regular(&path)
            {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    fn load_path(&self, path: &Path) -> Result<Loaded> {
        if !is_regular(path) {
            return Ok(Loaded::Skipped("not a regular file".into()));
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_RECORD_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Ok(Loaded::Skipped("oversized store record".into()));
        }
        // Only a parse failure means corrupt. A readable record from another
        // schema or with a mismatched handle is left alone.
        let value: serde_json::Value = match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(e) => return Ok(Loaded::Corrupt(e.to_string())),
        };
        if !matches!(
            value.get("schema").and_then(serde_json::Value::as_u64),
            Some(1 | 2)
        ) {
            return Ok(Loaded::Skipped("unsupported store schema".into()));
        }
        let record = match Record::deserialize(&value) {
            Ok(record) => record,
            // A complete record whose report names a format or tokenizer this
            // version does not know was written by a newer version.
            Err(e) if RecordHeader::deserialize(&value).is_ok() => {
                return Ok(Loaded::Skipped(format!("record from a newer version: {e}")));
            }
            Err(e) => return Ok(Loaded::Corrupt(e.to_string())),
        };
        if Some(record.handle.as_str()) != path.file_stem().and_then(|s| s.to_str()) {
            return Ok(Loaded::Skipped("store handle mismatch".into()));
        }
        Ok(Loaded::Record(record))
    }

    /// Load a record for iteration under the session lock. Corrupt metadata is
    /// quarantined and reported on stderr. Unusable records (another schema, a
    /// report from a newer version, a mismatched handle, an oversized file) are
    /// skipped and left alone; they
    /// are reported only when `report_skipped` is set (explicit `prune`), so a
    /// record from a newer Nikyu does not warn on every `stats` or `run`.
    fn load_locked(&self, path: &Path, report_skipped: bool) -> Result<Option<Record>> {
        match self.load_path(path)? {
            Loaded::Record(record) => Ok(Some(record)),
            Loaded::Corrupt(reason) => {
                // Skipped either way; a failed rename was already reported.
                let _ = self.quarantine(path, &reason);
                Ok(None)
            }
            Loaded::Skipped(reason) => {
                if report_skipped {
                    warn!("skipping store record {}: {reason}", file_name(path));
                }
                Ok(None)
            }
        }
    }

    /// Move `<id>.json` and its `<id>.txt` aside as `*.corrupt-<unix seconds>[-n]`.
    /// Caller holds the session lock. Never overwrites, never follows symlinks;
    /// a failed rename only warns and leaves the files in place. Returns
    /// whether the metadata record was actually moved aside.
    fn quarantine(&self, json: &Path, reason: &str) -> bool {
        let name = file_name(json).to_owned();
        let txt = json.with_extension("txt");
        let has_txt = is_regular(&txt);
        let stamp = now();
        let mut suffix = format!("corrupt-{stamp}");
        let mut n = 0;
        while [json, txt.as_path()].iter().any(|path| {
            fs::symlink_metadata(self.dir.join(format!("{}.{suffix}", file_name(path)))).is_ok()
        }) {
            n += 1;
            suffix = format!("corrupt-{stamp}-{n}");
        }
        let target = |path: &Path| self.dir.join(format!("{}.{suffix}", file_name(path)));
        // The original first: if it cannot move, keep the pair together.
        if has_txt && let Err(e) = fs::rename(&txt, target(&txt)) {
            warn!("could not quarantine corrupt store record {name}: {e}; skipping it");
            return false;
        }
        match fs::rename(json, target(json)) {
            Ok(()) => {
                warn!(
                    "quarantined corrupt store record {name} as {}: {reason}",
                    file_name(&target(json))
                );
                true
            }
            Err(e) => {
                warn!("could not quarantine corrupt store record {name}: {e}; skipping it");
                if has_txt {
                    // Restore the pair; a leftover quarantined original is pruned by age.
                    let _ = fs::rename(target(&txt), &txt);
                }
                false
            }
        }
    }

    /// Persist one result under `id`; equivalent to a single-entry [`Store::record_batch`].
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Store::record_batch`].
    pub fn record(&self, id: &str, original: &str, result: &Compacted) -> Result<()> {
        self.record_batch(&[(id, original, result)])
    }

    /// Persist several results under one session lock with one prune and one
    /// quota check. All or nothing: on any failure the written files are removed
    /// again (see `rollback`); a file that cannot be removed is reported.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - a handle is invalid or duplicated within the batch, or already exists in the session;
    /// - an original exceeds 16 MiB, a record exceeds the storage limit, or a result's source handle does not match its id;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the session would exceed its storage quota even after pruning expired records;
    /// - a write-triggered prune, a size scan or writing a file fails; files already written by the call are then removed again.
    pub fn record_batch(&self, entries: &[(&str, &str, &Compacted)]) -> Result<()> {
        let mut prepared = Vec::with_capacity(entries.len());
        let mut records = Vec::with_capacity(entries.len());
        for &(id, original, result) in entries {
            ensure!(valid_handle(id), "invalid source handle");
            ensure!(
                original.len() as u64 <= MAX_SOURCE_BYTES,
                "original exceeds 16 MiB"
            );
            ensure!(
                !result.report.changed || result.source.as_deref() == Some(id),
                "source handle mismatch"
            );
            ensure!(
                prepared
                    .iter()
                    .all(|(other, ..): &(&str, _, _)| *other != id),
                "duplicate source handle in batch"
            );
            let record = Record {
                schema: SCHEMA,
                handle: id.to_owned(),
                created_at: now(),
                expires_at: now().saturating_add(self.ttl),
                sha256: hash(original.as_bytes()),
                archived: result.report.changed,
                report: result.report.clone(),
            };
            let bytes = serde_json::to_vec(&record)?;
            ensure!(
                bytes.len() as u64 <= MAX_RECORD_BYTES,
                "record exceeds storage limit"
            );
            prepared.push((id, original, (record.archived, bytes)));
            records.push(record);
        }
        let _lock = self.lock()?;
        let pruned = self.prune_due();
        if pruned {
            self.prune_locked(PruneMode::Write)?;
        }
        // Waiting for the lock and pruning can take seconds. Stamp the records only now,
        // so that an emitted handle never starts out already expired or aged.
        let stamp = now();
        for ((.., (_, bytes)), record) in prepared.iter_mut().zip(&mut records) {
            record.created_at = stamp;
            record.expires_at = stamp.saturating_add(self.ttl);
            *bytes = serde_json::to_vec(&*record)?;
            ensure!(
                bytes.len() as u64 <= MAX_RECORD_BYTES,
                "record exceeds storage limit"
            );
        }
        for (id, ..) in &prepared {
            ensure!(
                !self.dir.join(format!("{id}.json")).try_exists()?
                    && !self.dir.join(format!("{id}.txt")).try_exists()?,
                "source handle already exists"
            );
        }
        let needed = prepared
            .iter()
            .fold(0u64, |total, (_, original, (archived, bytes))| {
                let source = if *archived { original.len() as u64 } else { 0 };
                total
                    .saturating_add(bytes.len() as u64)
                    .saturating_add(source)
            });
        let mut used = self.used_bytes()?;
        if used.saturating_add(needed) > self.quota && !pruned {
            // Expired records may be holding the space: prune before refusing.
            self.prune_locked(PruneMode::Write)?;
            used = self.used_bytes()?;
        }
        ensure!(
            used.saturating_add(needed) <= self.quota,
            "session storage quota exceeded; prune expired records or choose a new session"
        );
        let mut written: Vec<Written> = Vec::new();
        for (id, original, (archived, bytes)) in &prepared {
            let source_path = self.dir.join(format!("{id}.txt"));
            let metadata_path = self.dir.join(format!("{id}.json"));
            let mut entry = Written::default();
            let step = (|| -> Result<()> {
                if *archived {
                    self.persist(&source_path, original.as_bytes())?;
                    entry.source = Some(source_path);
                }
                self.persist(&metadata_path, bytes)?;
                entry.metadata = Some(metadata_path);
                Ok(())
            })();
            written.push(entry);
            if let Err(error) = step {
                rollback(&written, |path| fs::remove_file(path));
                return Err(error);
            }
        }
        Ok(())
    }

    /// Every regular file counts, including quarantined and foreign files;
    /// directories and symlinks are ignored. Directory-entry metadata never
    /// follows symlinks and, on Windows, needs no extra open per file.
    fn used_bytes(&self) -> Result<u64> {
        fs::read_dir(&self.dir)?.try_fold(0u64, |total, entry| -> Result<u64> {
            let meta = entry?.metadata()?;
            Ok(if meta.is_file() && !meta.file_type().is_symlink() {
                total.saturating_add(meta.len())
            } else {
                total
            })
        })
    }

    /// Whether a write should prune now. Caller holds the session lock. A
    /// missing, unreadable, non-regular or future-dated marker means due.
    fn prune_due(&self) -> bool {
        let path = self.dir.join(PRUNE_MARKER);
        if !is_regular(&path) {
            return true;
        }
        let Some(last) = fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
        else {
            return true;
        };
        let now = now();
        last > now || now - last >= self.prune_interval.as_secs()
    }

    /// Record a completed prune. Best effort: on failure the next write
    /// prunes again. Never writes through a symlink or other non-regular entry.
    fn mark_pruned(&self) {
        let path = self.dir.join(PRUNE_MARKER);
        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => return,
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return,
            _ => (),
        }
        let _ = fs::write(&path, now().to_string());
    }

    fn persist(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let mut temp = tempfile::Builder::new()
            .prefix("staging-")
            .tempfile_in(&self.dir)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)
            .context("cannot persist original; refusing to emit a recovery handle")?;
        Ok(())
    }

    /// Load metadata for one handle while holding the session lock.
    fn load_record_locked(&self, id: &str) -> Result<Record> {
        let metadata = self.dir.join(format!("{id}.json"));
        let quarantined = || -> Result<bool> {
            let prefix = format!("{id}.json.corrupt-");
            for entry in fs::read_dir(&self.dir)? {
                if entry?
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with(&prefix))
                {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        match fs::symlink_metadata(&metadata) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if quarantined()? {
                    return Err(QuarantinedRecord { handle: id.into() }.into());
                }
                bail!("source missing or unavailable in this session");
            }
            _ => match self.load_path(&metadata)? {
                Loaded::Record(record) => Ok(record),
                Loaded::Corrupt(reason) => {
                    if self.quarantine(&metadata, &reason) {
                        return Err(QuarantinedRecord { handle: id.into() }.into());
                    }
                    bail!(
                        "source record is corrupt and could not be quarantined: {reason}; \
                         it cannot be recovered by handle"
                    );
                }
                Loaded::Skipped(reason) => {
                    bail!("source missing or unavailable in this session: {reason}")
                }
            },
        }
    }

    /// Validate handle, load unexpired archived metadata, and open the regular source file.
    /// Caller must hold the session lock.
    fn open_source_locked(&self, id: &str) -> Result<(Record, File)> {
        let record = self.load_record_locked(id)?;
        ensure!(record.expires_at > now(), "source expired");
        ensure!(record.archived, "unchanged output has no archived original");
        let path = self.dir.join(format!("{id}.txt"));
        regular_file(&path)?;
        let file = File::open(path)?;
        Ok((record, file))
    }

    fn build_handle_info(session_dir: &Path, id: &str, record: Record, current: u64) -> HandleInfo {
        let status = if record.expires_at > current {
            "active"
        } else {
            "expired"
        }
        .to_owned();
        let source_path = session_dir.join(format!("{id}.txt"));
        let source_present = is_regular(&source_path);
        let source_lines = if record.archived && source_present {
            count_file_lines(&source_path).ok()
        } else {
            None
        };
        let saved_tokens = record.report.saved_tokens();
        HandleInfo {
            handle: record.handle,
            status,
            created_at: record.created_at,
            expires_at: record.expires_at,
            sha256: record.sha256,
            archived: record.archived,
            source_present,
            source_lines,
            format: record.report.format,
            tokenizer: record.report.tokenizer,
            count_kind: record.report.count_kind,
            changed: record.report.changed,
            reason: record.report.reason,
            original_bytes: record.report.original_bytes,
            emitted_bytes: record.report.emitted_bytes,
            original_tokens: record.report.original_tokens,
            emitted_tokens: record.report.emitted_tokens,
            saved_tokens,
            omitted_lines: record.report.omitted_lines,
        }
    }

    /// Inspect metadata for a single handle without loading the archived payload into memory.
    ///
    /// Returns both active and still-unpruned expired records (distinguished by
    /// [`HandleInfo::status`] being `"active"` or `"expired"`).
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the record is missing or unavailable, or is corrupt (it is then quarantined and [`QuarantinedRecord`] is returned);
    /// - reading the store fails with an I/O error.
    pub fn info(&self, id: &str) -> Result<HandleInfo> {
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let record = self.load_record_locked(id)?;
        Ok(Self::build_handle_info(&self.dir, id, record, now()))
    }

    /// Inspect metadata for a single handle across all local sessions without acquiring
    /// locks, quarantining files, or modifying any store data.
    ///
    /// Checks the active session first, then all remaining valid local sessions in
    /// deterministic lexicographical order.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the sessions directory cannot be read;
    /// - the handle is not found in any local session.
    pub fn info_all_sessions(&self, id: &str) -> Result<SessionHandleInfo> {
        ensure!(valid_handle(id), "invalid source handle");
        let current = now();
        let active_session = file_name(&self.dir).to_owned();

        let active_meta = self.dir.join(format!("{id}.json"));
        if is_regular(&active_meta)
            && let Ok(Loaded::Record(record)) = self.load_path(&active_meta)
        {
            return Ok(SessionHandleInfo {
                session_id: active_session,
                info: Self::build_handle_info(&self.dir, id, record, current),
            });
        }

        let mut sessions: Vec<(String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            let session_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&session_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let session_id = file_name(&session_path);
            if !valid_session_name(session_id) || session_id == active_session {
                continue;
            }
            sessions.push((session_id.to_owned(), session_path));
        }
        sessions.sort_by(|a, b| a.0.cmp(&b.0));

        for (session_id, session_path) in sessions {
            let meta_path = session_path.join(format!("{id}.json"));
            if !is_regular(&meta_path) {
                continue;
            }
            if let Ok(Loaded::Record(record)) = self.load_path(&meta_path) {
                return Ok(SessionHandleInfo {
                    session_id,
                    info: Self::build_handle_info(&session_path, id, record, current),
                });
            }
        }

        bail!("handle not found in any local session")
    }

    /// Read the whole archived original for `id` into memory.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check;
    /// - the original is not valid UTF-8;
    /// - reading the store fails with an I/O error.
    pub fn read(&self, id: &str) -> Result<String> {
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut bytes = Vec::new();
        file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_SOURCE_BYTES,
            "archived source exceeds size limit"
        );
        let original = String::from_utf8(bytes).context("original is not UTF-8")?;
        ensure!(
            hash(original.as_bytes()) == record.sha256,
            "original failed SHA-256 integrity check"
        );
        Ok(original)
    }

    /// Stream the full archived original directly into `writer` in O(1) memory while
    /// verifying the full-file SHA-256 digest and size bound.
    ///
    /// Returns the exact number of bytes written. Callers writing to a final destination
    /// should write to a temporary file and rename only after this returns `Ok`, because
    /// SHA-256 verification completes only after the final chunk is read.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check (checked after the last chunk was written);
    /// - reading the original or writing to `writer` fails.
    pub fn export_to_writer<W: Write>(&self, id: &str, writer: &mut W) -> Result<u64> {
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut hashing = HashingReader::new(file, MAX_SOURCE_BYTES);
        let mut buf = [0u8; 64 * 1024];
        let mut written: u64 = 0;
        loop {
            let n = hashing.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            written = written.saturating_add(n as u64);
        }
        writer.flush()?;
        hashing.verify(&record.sha256)?;
        Ok(written)
    }

    /// Stream up to `max_bytes` UTF-8 bytes of an archived original without loading
    /// the whole file into memory, while still verifying the full-file SHA-256 digest
    /// and size bound.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check;
    /// - the original is not valid UTF-8;
    /// - reading the store fails with an I/O error.
    pub fn read_bounded(&self, id: &str, max_bytes: usize) -> Result<BoundedSlice> {
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut hashing = HashingReader::new(file, MAX_SOURCE_BYTES);
        let slice = {
            let mut reader = BufReader::new(&mut hashing);
            bounded_reader(&mut reader, max_bytes)?
        };
        hashing.verify(&record.sha256)?;
        Ok(slice)
    }

    /// Stream the first `count` lines of an archived original without loading the
    /// whole file into memory, while still verifying the full-file SHA-256 digest
    /// and size bound.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `count` is zero;
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check;
    /// - the original is not valid UTF-8;
    /// - reading the store fails with an I/O error.
    pub fn read_head(&self, id: &str, count: usize, max_bytes: usize) -> Result<LineSlice> {
        ensure!(count > 0, "head line count must be positive");
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut hashing = HashingReader::new(file, MAX_SOURCE_BYTES);
        let slice = head_reader(&mut hashing, count, max_bytes)?;
        hashing.verify(&record.sha256)?;
        Ok(slice)
    }

    /// Stream the last `count` lines of an archived original using a bounded ring
    /// buffer (at most `max_bytes` buffered), while verifying the full-file SHA-256
    /// digest and size bound.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `count` is zero;
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check;
    /// - the original is not valid UTF-8;
    /// - reading the store fails with an I/O error.
    pub fn read_tail(&self, id: &str, count: usize, max_bytes: usize) -> Result<LineSlice> {
        ensure!(count > 0, "tail line count must be positive");
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut hashing = HashingReader::new(file, MAX_SOURCE_BYTES);
        let slice = tail_reader(&mut hashing, count, max_bytes)?;
        hashing.verify(&record.sha256)?;
        Ok(slice)
    }

    /// Stream one-based inclusive lines `start..=end` of an archived original
    /// without loading the whole file into memory, while still verifying the
    /// full-file SHA-256 digest and size bound.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `start` is zero or greater than `end`;
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check;
    /// - `start` is beyond the last line of the original;
    /// - the original is not valid UTF-8;
    /// - reading the store fails with an I/O error.
    pub fn read_range(
        &self,
        id: &str,
        start: usize,
        end: usize,
        max_bytes: usize,
    ) -> Result<RangeSlice> {
        ensure!(
            start > 0 && end >= start,
            "line range must be START:END, one-based and inclusive"
        );
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut hashing = HashingReader::new(file, MAX_SOURCE_BYTES);
        let slice = {
            let mut reader = BufReader::new(&mut hashing);
            range_reader(&mut reader, start, end, max_bytes)?
        };
        hashing.verify(&record.sha256)?;
        Ok(slice)
    }

    /// Stream an archived original line by line through [`nikyu_core::grep_reader`]
    /// without loading the whole file into memory, while still verifying the full-file
    /// SHA-256 digest and size bound.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle has no readable record, its record was quarantined as corrupt ([`QuarantinedRecord`]) or skipped, or it has expired;
    /// - the record has no archived original (the output was unchanged), or the archived original is not a regular file or cannot be opened;
    /// - the pattern or options are rejected by [`nikyu_core::grep_reader`], or the original is not valid UTF-8;
    /// - the archived original exceeds the size limit or fails the SHA-256 integrity check;
    /// - reading the store fails with an I/O error.
    pub fn grep(
        &self,
        id: &str,
        pattern: &str,
        options: nikyu_core::GrepOptions,
    ) -> Result<nikyu_core::GrepOutput> {
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;
        let (record, file) = self.open_source_locked(id)?;
        let mut hashing = HashingReader::new(file, MAX_SOURCE_BYTES);
        let output = {
            let mut reader = BufReader::new(&mut hashing);
            nikyu_core::grep_reader(&mut reader, pattern, options)?
        };
        hashing.verify(&record.sha256)?;
        Ok(output)
    }

    /// List active (unexpired) records in this session, newest first.
    ///
    /// Corrupt metadata is quarantined and skipped; foreign files and records
    /// from an unknown schema are ignored without failing the call.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Store::list_with`].
    pub fn list(&self) -> Result<Vec<StoredEntry>> {
        self.list_with(&ListOptions::default())
    }

    /// List records in the session store matching `opts`, newest first.
    ///
    /// Corrupt metadata is quarantined and skipped; foreign files and records
    /// from an unknown schema are ignored without failing the call.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the session directory or a record file cannot be read.
    pub fn list_with(&self, opts: &ListOptions) -> Result<Vec<StoredEntry>> {
        let _lock = self.lock()?;
        let current = now();
        let mut entries = Vec::new();
        for path in self.paths()? {
            let Some(record) = self.load_locked(&path, false)? else {
                continue;
            };
            let expired = record.expires_at <= current;
            if expired && !opts.include_expired {
                continue;
            }
            if let Some(format) = opts.format
                && record.report.format != format
            {
                continue;
            }
            entries.push(StoredEntry {
                handle: record.handle,
                created_at: record.created_at,
                expires_at: record.expires_at,
                expired,
                archived: record.archived,
                format: record.report.format,
                changed: record.report.changed,
                original_bytes: record.report.original_bytes,
                emitted_bytes: record.report.emitted_bytes,
                original_tokens: record.report.original_tokens,
                emitted_tokens: record.report.emitted_tokens,
                saved_tokens: record.report.saved_tokens(),
                omitted_lines: record.report.omitted_lines,
            });
        }
        entries.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.handle.cmp(&b.handle))
        });
        Ok(entries)
    }

    /// List records across all local sessions matching `opts`, newest first,
    /// without acquiring locks, quarantining files, or modifying any store data.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the sessions directory cannot be read.
    pub fn list_all_sessions(&self, opts: &AllSessionsListOptions) -> Result<AllSessionsList> {
        let current = now();

        let mut sessions: Vec<(String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            let session_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&session_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let session_id = file_name(&session_path);
            if !valid_session_name(session_id) {
                continue;
            }
            sessions.push((session_id.to_owned(), session_path));
        }
        sessions.sort_by(|a, b| a.0.cmp(&b.0));

        let mut sessions_scanned = 0usize;
        let mut entries = Vec::new();

        for (session_id, session_path) in sessions {
            sessions_scanned += 1;
            if let Ok(dir_entries) = fs::read_dir(&session_path) {
                for item in dir_entries.flatten() {
                    let path = item.path();
                    let stem = path.file_stem().and_then(|v| v.to_str());
                    let ext = path.extension().and_then(|v| v.to_str());
                    if ext != Some("json") || !stem.is_some_and(valid_handle) {
                        continue;
                    }
                    if !is_regular(&path) {
                        continue;
                    }
                    let Ok(Loaded::Record(record)) = self.load_path(&path) else {
                        continue;
                    };
                    let expired = record.expires_at <= current;
                    if expired && !opts.include_expired {
                        continue;
                    }
                    if let Some(format) = opts.format
                        && record.report.format != format
                    {
                        continue;
                    }
                    entries.push(SessionStoredEntry {
                        session_id: session_id.clone(),
                        entry: StoredEntry {
                            handle: record.handle,
                            created_at: record.created_at,
                            expires_at: record.expires_at,
                            expired,
                            archived: record.archived,
                            format: record.report.format,
                            changed: record.report.changed,
                            original_bytes: record.report.original_bytes,
                            emitted_bytes: record.report.emitted_bytes,
                            original_tokens: record.report.original_tokens,
                            emitted_tokens: record.report.emitted_tokens,
                            saved_tokens: record.report.saved_tokens(),
                            omitted_lines: record.report.omitted_lines,
                        },
                    });
                }
            }
        }

        entries.sort_by(|a, b| {
            b.entry
                .created_at
                .cmp(&a.entry.created_at)
                .then_with(|| a.session_id.cmp(&b.session_id))
                .then_with(|| a.entry.handle.cmp(&b.entry.handle))
        });

        let total_matching = entries.len();
        if let Some(limit) = opts.limit
            && limit > 0
            && entries.len() > limit
        {
            entries.truncate(limit);
        }

        Ok(AllSessionsList {
            sessions_scanned,
            total_matching,
            entries,
        })
    }

    /// List all local sessions in this store without modifying, locking,
    /// quarantining, or deleting any files.
    ///
    /// Sorted deterministically by `last_updated_unix` descending (newest
    /// updated session first), then by `session_id` ascending.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the sessions directory cannot be read.
    pub fn list_sessions(&self) -> Result<Vec<SessionSummary>> {
        let current_session = file_name(&self.dir);
        let current_time = now();

        let mut summaries = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            let session_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&session_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let session_id = file_name(&session_path).to_owned();
            if !valid_session_name(&session_id) {
                continue;
            }

            let mut records = 0usize;
            let mut active_records = 0usize;
            let mut expired_records = 0usize;
            let mut total_bytes = 0u64;
            let mut last_updated_unix = 0u64;

            if let Ok(entries) = fs::read_dir(&session_path) {
                for item in entries.flatten() {
                    let path = item.path();
                    let stem = path.file_stem().and_then(|v| v.to_str());
                    let ext = path.extension().and_then(|v| v.to_str());
                    if ext != Some("json") || !stem.is_some_and(valid_handle) {
                        continue;
                    }
                    if !is_regular(&path) {
                        continue;
                    }
                    if let Ok(Loaded::Record(record)) = self.load_path(&path) {
                        records += 1;
                        if record.expires_at <= current_time {
                            expired_records += 1;
                        } else {
                            active_records += 1;
                        }
                        if record.created_at > last_updated_unix {
                            last_updated_unix = record.created_at;
                        }
                        if record.archived {
                            let src_path = session_path.join(format!("{}.txt", record.handle));
                            if let Ok(src_meta) = fs::symlink_metadata(&src_path)
                                && src_meta.is_file()
                                && !src_meta.file_type().is_symlink()
                            {
                                total_bytes = total_bytes.saturating_add(src_meta.len());
                            }
                        }
                    }
                }
            }

            summaries.push(SessionSummary {
                current: session_id == current_session,
                session_id,
                records,
                active_records,
                expired_records,
                total_bytes,
                last_updated_unix,
            });
        }

        if !summaries.iter().any(|s| s.current) {
            for summary in &mut summaries {
                if summary.session_id.eq_ignore_ascii_case(current_session) {
                    summary.current = true;
                }
            }
        }

        summaries.sort_by(|a, b| {
            b.last_updated_unix
                .cmp(&a.last_updated_unix)
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        Ok(summaries)
    }

    /// Return overall recorded output totals for this session.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Store::stats_detailed`].
    pub fn stats(&self) -> Result<Stats> {
        Ok(self.stats_detailed()?.stats)
    }

    /// Return local recorded output totals grouped by format, sorted deterministically
    /// by saved tokens descending, then saved bytes descending, then original bytes
    /// descending, then format name ascending.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Store::stats_detailed`].
    pub fn stats_by_format(&self) -> Result<Vec<FormatStats>> {
        Ok(self.stats_detailed()?.by_format)
    }

    fn accumulate_stats_record(
        stats: &mut Stats,
        formats: &mut std::collections::BTreeMap<&'static str, FormatStats>,
        record: &Record,
    ) {
        let saved_tokens = record.report.saved_tokens();
        let saved_bytes = record
            .report
            .original_bytes
            .saturating_sub(record.report.emitted_bytes);

        stats.records += 1;
        stats.compactions += usize::from(record.report.changed);
        stats.original_bytes = stats
            .original_bytes
            .saturating_add(record.report.original_bytes);
        stats.emitted_bytes = stats
            .emitted_bytes
            .saturating_add(record.report.emitted_bytes);
        let label = format!("{:?}/{}", record.report.tokenizer, record.report.count_kind);
        let totals = stats.by_encoding.entry(label.clone()).or_default();
        totals.original_tokens = totals
            .original_tokens
            .saturating_add(record.report.original_tokens);
        totals.emitted_tokens = totals
            .emitted_tokens
            .saturating_add(record.report.emitted_tokens);
        totals.saved_tokens = totals.saved_tokens.saturating_add(saved_tokens);

        let fmt_entry = formats
            .entry(record.report.format.as_str())
            .or_insert_with(|| FormatStats {
                format: record.report.format,
                ..FormatStats::default()
            });
        fmt_entry.records += 1;
        fmt_entry.compactions += usize::from(record.report.changed);
        fmt_entry.original_bytes = fmt_entry
            .original_bytes
            .saturating_add(record.report.original_bytes);
        fmt_entry.emitted_bytes = fmt_entry
            .emitted_bytes
            .saturating_add(record.report.emitted_bytes);
        fmt_entry.saved_bytes = fmt_entry.saved_bytes.saturating_add(saved_bytes);
        fmt_entry.original_tokens = fmt_entry
            .original_tokens
            .saturating_add(record.report.original_tokens);
        fmt_entry.emitted_tokens = fmt_entry
            .emitted_tokens
            .saturating_add(record.report.emitted_tokens);
        fmt_entry.saved_tokens = fmt_entry.saved_tokens.saturating_add(saved_tokens);
        let fmt_enc = fmt_entry.by_encoding.entry(label).or_default();
        fmt_enc.original_tokens = fmt_enc
            .original_tokens
            .saturating_add(record.report.original_tokens);
        fmt_enc.emitted_tokens = fmt_enc
            .emitted_tokens
            .saturating_add(record.report.emitted_tokens);
        fmt_enc.saved_tokens = fmt_enc.saved_tokens.saturating_add(saved_tokens);
    }

    fn sort_format_stats(
        formats: std::collections::BTreeMap<&'static str, FormatStats>,
    ) -> Vec<FormatStats> {
        let mut by_format: Vec<FormatStats> = formats.into_values().collect();
        by_format.sort_by(|a, b| {
            b.saved_tokens
                .cmp(&a.saved_tokens)
                .then_with(|| b.saved_bytes.cmp(&a.saved_bytes))
                .then_with(|| b.original_bytes.cmp(&a.original_bytes))
                .then_with(|| a.format.as_str().cmp(b.format.as_str()))
        });
        by_format
    }

    /// Return overall session stats together with per-format totals in a single locked pass.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the session directory or a record file cannot be read.
    pub fn stats_detailed(&self) -> Result<StatsWithFormats> {
        let _lock = self.lock()?;
        let current = now();
        let mut stats = Stats::default();
        let mut formats: std::collections::BTreeMap<&'static str, FormatStats> =
            std::collections::BTreeMap::new();
        for path in self.paths()? {
            let Some(record) = self.load_locked(&path, false)? else {
                continue;
            };
            if record.expires_at <= current {
                continue;
            }
            Self::accumulate_stats_record(&mut stats, &mut formats, &record);
        }
        let by_format = Self::sort_format_stats(formats);
        Ok(StatsWithFormats { stats, by_format })
    }

    /// Aggregate active recorded output stats across all local sessions without
    /// acquiring locks, quarantining files, or modifying any store data.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Store::stats_all_sessions_detailed`].
    pub fn stats_all_sessions(&self) -> Result<AllSessionsStats> {
        let detailed = self.stats_all_sessions_detailed()?;
        Ok(AllSessionsStats {
            sessions_scanned: detailed.sessions_scanned,
            stats: detailed.stats,
        })
    }

    /// Aggregate active recorded output stats and per-format totals across all
    /// local sessions without acquiring locks, quarantining files, or modifying
    /// any store data.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the sessions directory cannot be read.
    pub fn stats_all_sessions_detailed(&self) -> Result<AllSessionsDetailedStats> {
        let current_time = now();

        let mut sessions_scanned = 0usize;
        let mut stats = Stats::default();
        let mut formats: std::collections::BTreeMap<&'static str, FormatStats> =
            std::collections::BTreeMap::new();

        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            let session_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&session_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let session_id = file_name(&session_path);
            if !valid_session_name(session_id) {
                continue;
            }
            sessions_scanned += 1;

            if let Ok(entries) = fs::read_dir(&session_path) {
                for item in entries.flatten() {
                    let path = item.path();
                    let stem = path.file_stem().and_then(|v| v.to_str());
                    let ext = path.extension().and_then(|v| v.to_str());
                    if ext != Some("json") || !stem.is_some_and(valid_handle) {
                        continue;
                    }
                    if !is_regular(&path) {
                        continue;
                    }
                    if let Ok(Loaded::Record(record)) = self.load_path(&path) {
                        if record.expires_at <= current_time {
                            continue;
                        }
                        Self::accumulate_stats_record(&mut stats, &mut formats, &record);
                    }
                }
            }
        }

        let by_format = Self::sort_format_stats(formats);
        Ok(AllSessionsDetailedStats {
            sessions_scanned,
            stats,
            by_format,
        })
    }

    /// Delete a single handle (its metadata and archived original, if present)
    /// from the session. Returns an error if the handle is invalid or does not exist.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `id` is not a valid handle;
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the handle does not exist in this session;
    /// - the metadata or archived original is not a regular file;
    /// - inspecting or removing a file fails.
    pub fn delete(&self, id: &str) -> Result<DeleteReport> {
        ensure!(valid_handle(id), "invalid source handle");
        let _lock = self.lock()?;

        let meta_path = self.dir.join(format!("{id}.json"));
        let meta = match fs::symlink_metadata(&meta_path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                bail!("source handle not found: {id}");
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            meta.is_file() && !meta.file_type().is_symlink(),
            "refusing to delete non-regular metadata file"
        );
        let meta_bytes = meta.len();

        let source_path = self.dir.join(format!("{id}.txt"));
        let source_bytes = match fs::symlink_metadata(&source_path) {
            Ok(src_meta) => {
                ensure!(
                    src_meta.is_file() && !src_meta.file_type().is_symlink(),
                    "refusing to delete non-regular source file"
                );
                Some(src_meta.len())
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };

        let mut freed_bytes = 0u64;
        fs::remove_file(&meta_path)
            .with_context(|| format!("removing metadata for handle {id}"))?;
        freed_bytes = freed_bytes.saturating_add(meta_bytes);
        if let Some(src_bytes) = source_bytes {
            fs::remove_file(&source_path)
                .with_context(|| format!("removing archived source for handle {id}"))?;
            freed_bytes = freed_bytes.saturating_add(src_bytes);
        }

        Ok(DeleteReport {
            handle: id.to_owned(),
            deleted: true,
            freed_bytes,
        })
    }

    /// Delete an inactive local session directory and its stored records/files.
    ///
    /// Refuses invalid session IDs, the currently active session (matched
    /// ASCII case-insensitively on all platforms to protect case-insensitive
    /// filesystems), symlinks, subdirectories, and unknown non-store files
    /// inside the session directory.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - `session_id` is not a valid session name;
    /// - `session_id` is the active session (compared ASCII case-insensitively) or does not exist;
    /// - the session path is a symlink or not a directory, or the session contains a symlink, a subdirectory or an unknown file;
    /// - the target session's lock cannot be acquired within the lock timeout ([`StoreBusy`]);
    /// - listing or removing files or the directory fails.
    pub fn delete_session(&self, session_id: &str) -> Result<DeleteSessionReport> {
        ensure!(
            valid_session_name(session_id),
            "invalid session id: must contain 1-64 ASCII letters, digits, '-' or '_'"
        );

        let current_session = file_name(&self.dir);
        ensure!(
            !session_id.eq_ignore_ascii_case(current_session),
            "refusing to delete the active session: {session_id}"
        );

        let session_path = self.sessions_dir.join(session_id);

        let dir_meta = match fs::symlink_metadata(&session_path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                bail!("session not found: {session_id}");
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            dir_meta.is_dir() && !dir_meta.file_type().is_symlink(),
            "refusing to delete non-directory or symlink session path: {session_id}"
        );

        let target = Store {
            root: self.root.clone(),
            sessions_dir: self.sessions_dir.clone(),
            dir: session_path.clone(),
            ttl: self.ttl,
            quota: self.quota,
            lock_timeout: self.lock_timeout,
            prune_interval: self.prune_interval,
        };
        let lock = target.lock()?;

        let mut data_files: Vec<(PathBuf, bool, u64)> = Vec::new();
        let mut internal_files: Vec<PathBuf> = Vec::new();
        for entry in fs::read_dir(&session_path)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            let name = file_name(&path);
            ensure!(
                meta.is_file() && !meta.file_type().is_symlink(),
                "refusing to delete session {session_id}: contains non-regular or symlink entry {name:?}"
            );
            ensure!(
                is_known_session_store_file(name),
                "refusing to delete session {session_id}: contains unexpected file {name:?}"
            );
            if is_internal_session_file(name) {
                internal_files.push(path);
            } else {
                let is_record = name.strip_suffix(".json").is_some_and(valid_handle);
                data_files.push((path, is_record, meta.len()));
            }
        }

        // Remove metadata (.json) before archived sources (.txt) so an interrupted
        // deletion never leaves a metadata record pointing at a missing original.
        data_files.sort_by_key(|(_, is_record, _)| !*is_record);
        let mut removed_records = 0usize;
        let mut removed_files = 0usize;
        let mut freed_bytes = 0u64;
        for (path, is_record, len) in data_files {
            fs::remove_file(&path)
                .with_context(|| format!("removing store file in session {session_id}"))?;
            if is_record {
                removed_records += 1;
            }
            removed_files += 1;
            freed_bytes = freed_bytes.saturating_add(len);
        }

        drop(lock);
        for path in internal_files {
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                    fs::remove_file(&path).with_context(|| {
                        format!("removing internal file in session {session_id}")
                    })?;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Ok(_) => {
                    bail!("refusing to remove non-regular internal file in session {session_id}")
                }
                Err(e) => return Err(e.into()),
            }
        }

        fs::remove_dir(&session_path)
            .with_context(|| format!("removing empty session directory {session_id}"))?;

        Ok(DeleteSessionReport {
            session_id: session_id.to_owned(),
            deleted: true,
            removed_records,
            removed_files,
            freed_bytes,
        })
    }

    /// Delete expired records and expired orphans in this session, returning how many files were removed.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - expired files cannot be read or removed (all candidates are still attempted and the failures are reported together), or the session directory cannot be read.
    pub fn prune(&self) -> Result<usize> {
        let _lock = self.lock()?;
        self.prune_locked(PruneMode::Explicit)
    }

    /// Stream-verify every stored record and archived original in O(1) memory
    /// without modifying, quarantining, or deleting any file in the store.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - the session directory cannot be read or a file cannot be inspected.
    pub fn verify(&self) -> Result<VerifyReport> {
        let _lock = self.lock()?;
        self.verify_dir(&self.dir, now())
    }

    /// Stream-verify every stored record and archived original across all local
    /// sessions in O(1) memory without acquiring locks, quarantining files, or
    /// modifying any store data.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the sessions directory or a session directory cannot be read, or a file cannot be inspected.
    pub fn verify_all_sessions(&self) -> Result<VerifyAllReport> {
        let current_time = now();

        let mut sessions: Vec<(String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            let session_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&session_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let session_id = file_name(&session_path);
            if !valid_session_name(session_id) {
                continue;
            }
            sessions.push((session_id.to_owned(), session_path));
        }
        sessions.sort_by(|a, b| a.0.cmp(&b.0));

        let mut report = VerifyAllReport::default();
        for (session_id, session_path) in sessions {
            report.sessions_scanned += 1;
            let session_report = self.verify_dir(&session_path, current_time)?;
            report.checked_records += session_report.checked_records;
            report.valid_active += session_report.valid_active;
            report.valid_expired += session_report.valid_expired;
            report.valid_records += session_report.valid_active + session_report.valid_expired;
            report.corrupt_records += session_report.corrupt_records;
            report.skipped_records += session_report.skipped_records;
            report.orphan_files += session_report.orphan_files;
            report.quarantined_files += session_report.quarantined_files;
            for issue in session_report.issues {
                report.issues.push(SessionVerifyIssue {
                    session_id: session_id.clone(),
                    kind: issue.kind,
                    file: issue.file,
                    handle: issue.handle,
                    detail: issue.detail,
                });
            }
        }
        report.ok = report.issues.is_empty();
        Ok(report)
    }

    fn verify_dir(&self, dir: &Path, now: u64) -> Result<VerifyReport> {
        let mut dir_entries: Vec<(String, PathBuf)> = Vec::new();
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            dir_entries.push((file_name(&path).to_owned(), path));
        }
        dir_entries.sort_by(|a, b| a.0.cmp(&b.0));

        let mut report = VerifyReport::default();

        for (name, path) in &dir_entries {
            if name == ".lock" || name == PRUNE_MARKER {
                continue;
            }
            if is_quarantined(name) {
                report.quarantined_files += 1;
                report.issues.push(VerifyIssue {
                    kind: VerifyIssueKind::QuarantinedFile,
                    file: name.clone(),
                    handle: None,
                    detail: "quarantined corrupt store file".into(),
                });
                continue;
            }
            if name.starts_with("staging-") {
                report.orphan_files += 1;
                report.issues.push(VerifyIssue {
                    kind: VerifyIssueKind::StaleStaging,
                    file: name.clone(),
                    handle: None,
                    detail: "leftover staging file".into(),
                });
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str());
            let ext = path.extension().and_then(|s| s.to_str());

            if ext == Some("json")
                && let Some(handle) = stem.filter(|s| valid_handle(s))
            {
                let handle = handle.to_owned();
                report.checked_records += 1;
                if !is_regular(path) {
                    report.corrupt_records += 1;
                    report.issues.push(VerifyIssue {
                        kind: VerifyIssueKind::NonRegularEntry,
                        file: name.clone(),
                        handle: Some(handle),
                        detail: "metadata path is not a regular file".into(),
                    });
                    continue;
                }
                match self.load_path(path)? {
                    Loaded::Corrupt(reason) => {
                        report.corrupt_records += 1;
                        report.issues.push(VerifyIssue {
                            kind: VerifyIssueKind::CorruptMetadata,
                            file: name.clone(),
                            handle: Some(handle),
                            detail: reason,
                        });
                    }
                    Loaded::Skipped(reason) => {
                        report.skipped_records += 1;
                        report.issues.push(VerifyIssue {
                            kind: VerifyIssueKind::UnsupportedMetadata,
                            file: name.clone(),
                            handle: Some(handle),
                            detail: reason,
                        });
                    }
                    Loaded::Record(record) => {
                        if record.archived {
                            let source = dir.join(format!("{}.txt", record.handle));
                            let source_name = format!("{}.txt", record.handle);
                            match fs::symlink_metadata(&source) {
                                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                                    report.corrupt_records += 1;
                                    report.issues.push(VerifyIssue {
                                        kind: VerifyIssueKind::MissingSource,
                                        file: source_name,
                                        handle: Some(handle),
                                        detail: "archived source file is missing".into(),
                                    });
                                    continue;
                                }
                                Err(e) => {
                                    report.corrupt_records += 1;
                                    report.issues.push(VerifyIssue {
                                        kind: VerifyIssueKind::SourceReadError,
                                        file: source_name,
                                        handle: Some(handle),
                                        detail: e.to_string(),
                                    });
                                    continue;
                                }
                                Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                                    report.corrupt_records += 1;
                                    report.issues.push(VerifyIssue {
                                        kind: VerifyIssueKind::NonRegularEntry,
                                        file: source_name,
                                        handle: Some(handle),
                                        detail: "archived source is not a regular file".into(),
                                    });
                                    continue;
                                }
                                Ok(meta) if meta.len() > MAX_SOURCE_BYTES => {
                                    report.corrupt_records += 1;
                                    report.issues.push(VerifyIssue {
                                        kind: VerifyIssueKind::SourceTooLarge,
                                        file: source_name,
                                        handle: Some(handle),
                                        detail: format!(
                                            "archived source exceeds {} byte limit",
                                            MAX_SOURCE_BYTES
                                        ),
                                    });
                                    continue;
                                }
                                Ok(_) => match stream_verify_sha256(&source, &record.sha256) {
                                    Ok(()) => (),
                                    Err(SourceVerifyError::TooLarge) => {
                                        report.corrupt_records += 1;
                                        report.issues.push(VerifyIssue {
                                            kind: VerifyIssueKind::SourceTooLarge,
                                            file: source_name,
                                            handle: Some(handle),
                                            detail: format!(
                                                "archived source exceeds {} byte limit",
                                                MAX_SOURCE_BYTES
                                            ),
                                        });
                                        continue;
                                    }
                                    Err(SourceVerifyError::DigestMismatch { actual }) => {
                                        report.corrupt_records += 1;
                                        report.issues.push(VerifyIssue {
                                            kind: VerifyIssueKind::Sha256Mismatch,
                                            file: source_name,
                                            handle: Some(handle),
                                            detail: format!(
                                                "expected SHA-256 {}, got {actual}",
                                                record.sha256
                                            ),
                                        });
                                        continue;
                                    }
                                    Err(SourceVerifyError::Io(e)) => {
                                        report.corrupt_records += 1;
                                        report.issues.push(VerifyIssue {
                                            kind: VerifyIssueKind::SourceReadError,
                                            file: source_name,
                                            handle: Some(handle),
                                            detail: e.to_string(),
                                        });
                                        continue;
                                    }
                                },
                            }
                        }
                        if record.expires_at <= now {
                            report.valid_expired += 1;
                        } else {
                            report.valid_active += 1;
                        }
                    }
                }
                continue;
            }

            if ext == Some("txt") && stem.is_some_and(valid_handle) {
                let json_path = path.with_extension("json");
                if fs::symlink_metadata(&json_path).is_err() {
                    report.orphan_files += 1;
                    report.issues.push(VerifyIssue {
                        kind: VerifyIssueKind::OrphanSource,
                        file: name.clone(),
                        handle: stem.map(str::to_owned),
                        detail: "archived source has no matching metadata record".into(),
                    });
                }
            }
        }

        Ok(report)
    }

    /// Preview expired records, expired orphans, bytes, and empty inactive
    /// session directories that [`Store::prune_all_sessions`] would remove
    /// across all local sessions, strictly read-only (0 disk mutations).
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the sessions directory cannot be read;
    /// - a session's records cannot be read or its directory cannot be listed.
    pub fn prune_all_sessions_dry_run(&self) -> Result<PruneAllReport> {
        self.prune_all_sessions_inner(true)
    }

    /// Delete expired records and expired orphans across all local sessions and
    /// remove empty inactive session directories (never removing the active
    /// session directory or any active records).
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the sessions directory cannot be read;
    /// - a session's lock cannot be acquired within the lock timeout ([`StoreBusy`]), or pruning or removing files or empty session directories fails.
    pub fn prune_all_sessions(&self) -> Result<PruneAllReport> {
        self.prune_all_sessions_inner(false)
    }

    fn prune_all_sessions_inner(&self, dry_run: bool) -> Result<PruneAllReport> {
        let current_session = file_name(&self.dir);

        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)? {
            let entry = entry?;
            let session_path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&session_path) else {
                continue;
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                continue;
            }
            let session_id = file_name(&session_path).to_owned();
            if !valid_session_name(&session_id) {
                continue;
            }
            sessions.push((session_id, session_path));
        }
        sessions.sort_by(|a, b| a.0.cmp(&b.0));

        let mut report = PruneAllReport {
            dry_run,
            ..PruneAllReport::default()
        };

        for (session_id, session_path) in sessions {
            report.sessions_scanned += 1;
            let sibling = Store {
                root: self.root.clone(),
                sessions_dir: self.sessions_dir.clone(),
                dir: session_path.clone(),
                ttl: self.ttl,
                quota: self.quota,
                lock_timeout: self.lock_timeout,
                prune_interval: self.prune_interval,
            };

            let is_current = session_id.eq_ignore_ascii_case(current_session);

            if dry_run {
                let session_report = sibling.prune_report_locked(true)?;
                report.pruned_records += session_report.removed_records;
                report.pruned_orphans += session_report.removed_orphans;
                report.removed_files += session_report.removed_files;
                report.freed_bytes = report
                    .freed_bytes
                    .saturating_add(session_report.reclaimed_bytes);

                if !is_current {
                    let would_remove: std::collections::HashSet<&str> = session_report
                        .entries
                        .iter()
                        .map(|e| e.file.as_str())
                        .collect();
                    let mut all_removable = true;
                    if let Ok(entries) = fs::read_dir(&session_path) {
                        for item in entries {
                            let Ok(item) = item else {
                                all_removable = false;
                                break;
                            };
                            let path = item.path();
                            let name = file_name(&path);
                            if !is_regular(&path)
                                || (!is_internal_session_file(name) && !would_remove.contains(name))
                            {
                                all_removable = false;
                                break;
                            }
                        }
                    } else {
                        all_removable = false;
                    }
                    if all_removable {
                        report.sessions_removed += 1;
                    }
                }
            } else {
                let lock = sibling.lock()?;
                let session_report = sibling.prune_report_locked(false)?;
                report.pruned_records += session_report.removed_records;
                report.pruned_orphans += session_report.removed_orphans;
                report.removed_files += session_report.removed_files;
                report.freed_bytes = report
                    .freed_bytes
                    .saturating_add(session_report.reclaimed_bytes);

                if !is_current {
                    let mut internal_files = Vec::new();
                    let mut only_internal = true;
                    if let Ok(entries) = fs::read_dir(&session_path) {
                        for item in entries {
                            let Ok(item) = item else {
                                only_internal = false;
                                break;
                            };
                            let path = item.path();
                            let name = file_name(&path);
                            if is_regular(&path) && is_internal_session_file(name) {
                                internal_files.push(path);
                            } else {
                                only_internal = false;
                                break;
                            }
                        }
                    } else {
                        only_internal = false;
                    }
                    drop(lock);
                    if only_internal {
                        for file in internal_files {
                            if is_regular(&file) {
                                let _ = fs::remove_file(&file);
                            }
                        }
                        if fs::remove_dir(&session_path).is_ok() {
                            report.sessions_removed += 1;
                        }
                    }
                }
            }
        }

        Ok(report)
    }

    /// Preview expired records, expired orphans, and bytes that [`Store::prune`]
    /// would remove, without modifying, quarantining, or deleting any file.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - a record cannot be read or the session directory cannot be listed.
    pub fn prune_dry_run(&self) -> Result<PruneReport> {
        let _lock = self.lock()?;
        self.prune_report_locked(true)
    }

    /// Delete expired records and expired orphans in the session, returning a
    /// structured breakdown of removed files and reclaimed bytes.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    ///
    /// - the session lock cannot be acquired within the lock timeout ([`StoreBusy`]) or locking fails, or a store directory is not a regular directory;
    /// - expired files cannot be read or removed (all candidates are still attempted and the failures are reported together), or the session directory cannot be read.
    pub fn prune_report(&self) -> Result<PruneReport> {
        let _lock = self.lock()?;
        self.prune_report_locked(false)
    }

    fn prune_report_locked(&self, dry_run: bool) -> Result<PruneReport> {
        let mut report = PruneReport {
            dry_run,
            ..PruneReport::default()
        };
        let mut failures: Vec<String> = Vec::new();
        let now = now();

        let mut paths = self.paths()?;
        paths.sort_by(|a, b| file_name(a).cmp(file_name(b)));

        for path in paths {
            let record = if dry_run {
                match self.load_path(&path) {
                    Ok(Loaded::Record(record)) => record,
                    Ok(Loaded::Corrupt(_) | Loaded::Skipped(_)) => continue,
                    Err(e) => {
                        failures.push(format!("{}: {e:#}", file_name(&path)));
                        continue;
                    }
                }
            } else {
                match self.load_locked(&path, true) {
                    Ok(Some(record)) => record,
                    Ok(None) => continue,
                    Err(e) => {
                        failures.push(format!("{}: {e:#}", file_name(&path)));
                        continue;
                    }
                }
            };
            if record.expires_at <= now {
                let meta_bytes = fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
                if !dry_run && let Err(e) = fs::remove_file(&path) {
                    failures.push(format!("{}: {e}", file_name(&path)));
                    continue;
                }
                report.removed_records += 1;
                report.removed_files += 1;
                report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(meta_bytes);
                report.entries.push(PruneEntry {
                    file: file_name(&path).to_owned(),
                    kind: PruneEntryKind::ExpiredMetadata,
                    bytes: meta_bytes,
                });

                let source = path.with_extension("txt");
                if is_regular(&source) {
                    let source_bytes = fs::symlink_metadata(&source).map(|m| m.len()).unwrap_or(0);
                    if !dry_run && let Err(e) = fs::remove_file(&source) {
                        failures.push(format!("{}: {e}", file_name(&source)));
                    } else {
                        report.removed_files += 1;
                        report.reclaimed_bytes =
                            report.reclaimed_bytes.saturating_add(source_bytes);
                        report.entries.push(PruneEntry {
                            file: file_name(&source).to_owned(),
                            kind: PruneEntryKind::ExpiredSource,
                            bytes: source_bytes,
                        });
                    }
                }
            }
        }

        let mut dir_entries: Vec<PathBuf> = fs::read_dir(&self.dir)?
            .collect::<io::Result<Vec<_>>>()?
            .into_iter()
            .map(|e| e.path())
            .collect();
        dir_entries.sort_by(|a, b| file_name(a).cmp(file_name(b)));

        for path in dir_entries {
            let name = file_name(&path);
            let blob = path.extension().is_some_and(|s| s == "txt")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(valid_handle)
                && fs::symlink_metadata(path.with_extension("json")).is_err();
            let kind = if blob {
                Some(PruneEntryKind::OrphanSource)
            } else if name.starts_with("staging-") {
                Some(PruneEntryKind::StaleStaging)
            } else if is_quarantined(name) {
                Some(PruneEntryKind::QuarantinedFile)
            } else {
                None
            };
            if let Some(kind) = kind
                && is_regular(&path)
            {
                let age = match age_seconds(&path, name) {
                    Ok(age) => age,
                    Err(e) => {
                        failures.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                if age >= self.ttl {
                    let bytes = fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
                    if !dry_run && let Err(e) = fs::remove_file(&path) {
                        failures.push(format!("{name}: {e}"));
                        continue;
                    }
                    report.removed_orphans += 1;
                    report.removed_files += 1;
                    report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(bytes);
                    report.entries.push(PruneEntry {
                        file: name.to_owned(),
                        kind,
                        bytes,
                    });
                }
            }
        }

        if failures.is_empty() {
            if !dry_run {
                self.mark_pruned();
            }
            return Ok(report);
        }
        bail!(
            "could not prune {} expired store file(s): {}",
            failures.len(),
            failures.join("; ")
        );
    }

    fn prune_locked(&self, mode: PruneMode) -> Result<usize> {
        self.prune_with(mode, |path| fs::remove_file(path))
    }

    /// Delete expired records, expired orphans and old quarantined files.
    /// Every candidate is attempted. Files that cannot be read or deleted are
    /// collected: a write-triggered prune only warns about them, so one stuck
    /// file cannot block every write, while `prune` reports them as an error.
    /// A write-triggered prune sets the marker even after failures: a file
    /// that stays locked would otherwise cost a full prune and a warning on
    /// every write, and quota pressure prunes regardless of the marker.
    /// `prune` with failures leaves the marker alone.
    fn prune_with(
        &self,
        mode: PruneMode,
        mut remove: impl FnMut(&Path) -> io::Result<()>,
    ) -> Result<usize> {
        let mut removed = 0;
        let mut failures: Vec<String> = Vec::new();
        for path in self.paths()? {
            let record = match self.load_locked(&path, mode == PruneMode::Explicit) {
                Ok(Some(record)) => record,
                Ok(None) => continue,
                Err(e) => {
                    failures.push(format!("{}: {e:#}", file_name(&path)));
                    continue;
                }
            };
            if record.expires_at <= now() {
                // Metadata first: a leftover original is an orphan, pruned by age.
                if let Err(e) = remove(&path) {
                    failures.push(format!("{}: {e}", file_name(&path)));
                    continue;
                }
                removed += 1;
                let source = path.with_extension("txt");
                // Never follow or delete a symlink in place of the original.
                if is_regular(&source)
                    && let Err(e) = remove(&source)
                {
                    failures.push(format!("{}: {e}", file_name(&source)));
                }
            }
        }
        // A process crash between blob and metadata publication can leave an
        // orphan. Only recognized, expired staging files, handle blobs and
        // quarantined records qualify; non-regular entries are never touched.
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            let name = file_name(&path);
            let blob = path.extension().is_some_and(|s| s == "txt")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(valid_handle)
                && fs::symlink_metadata(path.with_extension("json")).is_err();
            if (blob || name.starts_with("staging-") || is_quarantined(name)) && is_regular(&path) {
                let age = match age_seconds(&path, name) {
                    Ok(age) => age,
                    Err(e) => {
                        failures.push(format!("{name}: {e}"));
                        continue;
                    }
                };
                if age >= self.ttl {
                    match remove(&path) {
                        Ok(()) => removed += 1,
                        Err(e) => failures.push(format!("{name}: {e}")),
                    }
                }
            }
        }
        if failures.is_empty() {
            self.mark_pruned();
            return Ok(removed);
        }
        match mode {
            PruneMode::Write => {
                for failure in &failures {
                    warn!(
                        "could not prune expired store file {failure}; retrying with the next prune"
                    );
                }
                self.mark_pruned();
                Ok(removed)
            }
            PruneMode::Explicit => bail!(
                "removed {removed} expired records, but could not prune {} file(s): {}",
                failures.len(),
                failures.join("; ")
            ),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PruneMode {
    /// `prune`: report skipped records, fail if a file cannot be deleted.
    Explicit,
    /// Triggered by a write: stay quiet about skipped records, only warn.
    Write,
}

/// Unix seconds in a quarantine suffix `.corrupt-<seconds>[-<n>]`.
fn quarantine_stamp(name: &str) -> Option<u64> {
    let (_, suffix) = name.split_once(".corrupt-")?;
    suffix.split('-').next()?.parse().ok()
}

/// Age of a prune candidate. A quarantined file counts from the time in its
/// name: a rename keeps the old modification time, which would otherwise let
/// the same prune quarantine and delete a long-untouched record. A time in
/// the future (clock change, hand-made name) falls back to the modification
/// time, so the file still expires eventually.
fn age_seconds(path: &Path, name: &str) -> io::Result<u64> {
    let current = now();
    if is_quarantined(name)
        && let Some(stamp) = quarantine_stamp(name)
        && stamp <= current
    {
        return Ok(current.saturating_sub(stamp));
    }
    Ok(fs::metadata(path)?
        .modified()?
        .elapsed()
        .unwrap_or_default()
        .as_secs())
}

/// Files one batch entry has written so far.
#[derive(Default)]
struct Written {
    source: Option<PathBuf>,
    metadata: Option<PathBuf>,
}

/// Undo a partially written batch entry by entry, newest first. Within an
/// entry the metadata goes first and the original only once its metadata is
/// gone, so no remaining record ever points at a removed original. A file that
/// cannot be removed is reported and the other entries are still rolled back.
/// Returns how many files were left behind.
fn rollback(written: &[Written], mut remove: impl FnMut(&Path) -> io::Result<()>) -> usize {
    let mut left = 0;
    for entry in written.iter().rev() {
        if let Some(metadata) = &entry.metadata
            && let Err(e) = remove(metadata)
        {
            let kept = if entry.source.is_some() {
                left += 2;
                " and its original"
            } else {
                left += 1;
                ""
            };
            warn!(
                "could not roll back store record {}: {e}; keeping it{kept} (pruned when expired)",
                file_name(metadata)
            );
            continue;
        }
        if let Some(source) = &entry.source
            && let Err(e) = remove(source)
        {
            left += 1;
            warn!(
                "could not roll back store original {}: {e}; it is unreferenced and pruned by age",
                file_name(source)
            );
        }
    }
    left
}

/// Select one-based inclusive source lines without changing their bytes/newlines.
///
/// # Errors
///
/// Returns an error if:
///
/// - `start` is zero or greater than `end`;
/// - `start` is beyond the last line of `text`.
pub fn lines(text: &str, start: usize, end: usize) -> Result<String> {
    ensure!(
        start > 0 && end >= start,
        "line range must be START:END, one-based and inclusive"
    );
    // Iterate instead of indexing every line: a 16 MiB source of short lines would
    // otherwise allocate a slice per line just to select a small range.
    let selected: String = text
        .split_inclusive('\n')
        .skip(start - 1)
        .take((end - start).saturating_add(1))
        .collect();
    if selected.is_empty() {
        bail!(
            "start line exceeds source length ({})",
            text.split_inclusive('\n').count()
        );
    }
    Ok(selected)
}

/// Bounded slice of leading or trailing lines produced by [`head_reader`],
/// [`tail_reader`], [`Store::read_head`], or [`Store::read_tail`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineSlice {
    /// Selected UTF-8 text preserving exact original line endings.
    pub text: String,
    /// One-based line number of the first line in `text` (1 when empty).
    pub start_line: usize,
    /// True when the slice was capped by `max_bytes`.
    pub truncated: bool,
}

enum SourceVerifyError {
    TooLarge,
    DigestMismatch { actual: String },
    Io(io::Error),
}

/// Stream a source file through SHA-256 in fixed 64 KiB chunks (O(1) memory).
fn stream_verify_sha256(
    path: &Path,
    expected_sha256: &str,
) -> std::result::Result<(), SourceVerifyError> {
    let mut file = File::open(path).map_err(SourceVerifyError::Io)?;
    let mut hasher = Sha256::new();
    let mut scratch = [0u8; 64 * 1024];
    let mut seen: u64 = 0;
    loop {
        let n = file.read(&mut scratch).map_err(SourceVerifyError::Io)?;
        if n == 0 {
            break;
        }
        seen = seen.saturating_add(n as u64);
        if seen > MAX_SOURCE_BYTES {
            return Err(SourceVerifyError::TooLarge);
        }
        hasher.update(&scratch[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected_sha256 {
        return Err(SourceVerifyError::DigestMismatch { actual });
    }
    Ok(())
}

struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
    seen: u64,
    limit: u64,
}

impl<R: Read> HashingReader<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            seen: 0,
            limit,
        }
    }

    fn verify(mut self, expected_sha256: &str) -> Result<()> {
        let mut scratch = [0u8; 64 * 1024];
        loop {
            let n = self.read(&mut scratch)?;
            if n == 0 {
                break;
            }
        }
        ensure!(
            self.seen <= self.limit,
            "archived source exceeds size limit"
        );
        let digest = format!("{:x}", self.hasher.finalize());
        ensure!(
            digest == expected_sha256,
            "original failed SHA-256 integrity check"
        );
        Ok(())
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.seen = self.seen.saturating_add(n as u64);
            if self.seen > self.limit {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archived source exceeds size limit",
                ));
            }
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

/// Stream the first `count` lines from `reader`, preserving exact bytes/newlines
/// and bounding buffered output to `max_bytes` on a valid UTF-8 boundary.
///
/// # Errors
///
/// Returns an error if:
///
/// - `count` is zero;
/// - reading from `reader` fails;
/// - the input is not valid UTF-8.
pub fn head_reader<R: Read>(reader: R, count: usize, max_bytes: usize) -> Result<LineSlice> {
    ensure!(count > 0, "head line count must be positive");
    let mut br = BufReader::new(reader);
    let mut out = Vec::new();
    let mut lines = 0usize;
    let mut truncated = false;

    loop {
        let buf = br.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        if max_bytes == 0 {
            truncated = true;
            break;
        }
        let mut consumed = 0usize;
        while consumed < buf.len() && lines < count {
            let rem = &buf[consumed..];
            let seg_len = rem
                .iter()
                .position(|&b| b == b'\n')
                .map_or(rem.len(), |i| i + 1);
            let seg = &rem[..seg_len];
            let space = max_bytes - out.len();
            if seg.len() <= space {
                out.extend_from_slice(seg);
                consumed += seg_len;
                if seg.ends_with(b"\n") {
                    lines += 1;
                }
            } else {
                out.extend_from_slice(&seg[..space]);
                consumed += space;
                truncated = true;
                break;
            }
        }
        br.consume(consumed);
        if truncated || lines >= count {
            break;
        }
    }

    let text = match String::from_utf8(out) {
        Ok(s) => s,
        Err(err) => {
            let utf8_err = err.utf8_error();
            if truncated && utf8_err.error_len().is_none() {
                let valid = utf8_err.valid_up_to();
                let mut bytes = err.into_bytes();
                bytes.truncate(valid);
                String::from_utf8(bytes).context("original is not UTF-8")?
            } else {
                return Err(err).context("original is not UTF-8");
            }
        }
    };

    Ok(LineSlice {
        text,
        start_line: 1,
        truncated,
    })
}

/// Keep a suffix of `bytes` of at most `max_bytes` bytes, advancing past any
/// leading UTF-8 continuation bytes so the suffix begins on a valid character
/// boundary.
fn trim_utf8_suffix(bytes: &mut Vec<u8>, max_bytes: usize) {
    if bytes.len() > max_bytes {
        let mut start = bytes.len() - max_bytes;
        while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
        bytes.drain(..start);
    } else {
        let mut start = 0;
        while start < bytes.len() && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
            start += 1;
        }
        if start > 0 {
            bytes.drain(..start);
        }
    }
}

/// Stream the last `count` lines from `reader` using a bounded ring buffer
/// capped at `max_bytes`, preserving exact bytes/newlines and computing the
/// original one-based `start_line`.
///
/// # Errors
///
/// Returns an error if:
///
/// - `count` is zero;
/// - reading from `reader` fails;
/// - the input is not valid UTF-8.
pub fn tail_reader<R: Read>(reader: R, count: usize, max_bytes: usize) -> Result<LineSlice> {
    ensure!(count > 0, "tail line count must be positive");
    let mut br = BufReader::new(reader);
    let mut ring: VecDeque<Vec<u8>> = VecDeque::with_capacity(count.min(1024));
    let mut buffered_bytes = 0usize;
    let mut total_lines = 0usize;
    let mut truncated = false;
    let mut cur_line: Vec<u8> = Vec::new();
    let mut cur_truncated = false;
    let mut saw_any_byte = false;

    let push_line = |ring: &mut VecDeque<Vec<u8>>,
                     buffered_bytes: &mut usize,
                     total_lines: &mut usize,
                     truncated: &mut bool,
                     mut line: Vec<u8>,
                     was_trimmed: bool| {
        *total_lines += 1;
        if max_bytes == 0 {
            *truncated = true;
            return;
        }
        if was_trimmed || line.len() > max_bytes {
            trim_utf8_suffix(&mut line, max_bytes);
            *truncated = true;
        }
        if ring.len() == count
            && let Some(old) = ring.pop_front()
        {
            *buffered_bytes -= old.len();
        }
        *buffered_bytes += line.len();
        ring.push_back(line);
        while *buffered_bytes > max_bytes && ring.len() > 1 {
            if let Some(old) = ring.pop_front() {
                *buffered_bytes -= old.len();
                *truncated = true;
            }
        }
    };

    let cur_cap = max_bytes.saturating_add(4);

    loop {
        let buf = br.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        saw_any_byte = true;
        let mut offset = 0usize;
        while offset < buf.len() {
            let rem = &buf[offset..];
            if let Some(nl) = rem.iter().position(|&b| b == b'\n') {
                let seg = &rem[..=nl];
                if max_bytes > 0 {
                    cur_line.extend_from_slice(seg);
                    if cur_line.len() > cur_cap {
                        let drop = cur_line.len() - cur_cap;
                        cur_line.drain(..drop);
                        cur_truncated = true;
                    }
                }
                let finished = std::mem::take(&mut cur_line);
                let was_trimmed = std::mem::replace(&mut cur_truncated, false);
                push_line(
                    &mut ring,
                    &mut buffered_bytes,
                    &mut total_lines,
                    &mut truncated,
                    finished,
                    was_trimmed,
                );
                offset += nl + 1;
            } else {
                if max_bytes > 0 {
                    cur_line.extend_from_slice(rem);
                    if cur_line.len() > cur_cap {
                        let drop = cur_line.len() - cur_cap;
                        cur_line.drain(..drop);
                        cur_truncated = true;
                    }
                }
                offset = buf.len();
            }
        }
        br.consume(offset);
    }

    if !cur_line.is_empty() || (max_bytes == 0 && saw_any_byte && total_lines == 0) {
        let finished = std::mem::take(&mut cur_line);
        let was_trimmed = std::mem::replace(&mut cur_truncated, false);
        push_line(
            &mut ring,
            &mut buffered_bytes,
            &mut total_lines,
            &mut truncated,
            finished,
            was_trimmed,
        );
    }

    let mut text = String::with_capacity(buffered_bytes);
    for line in &ring {
        let s = std::str::from_utf8(line).context("original is not UTF-8")?;
        text.push_str(s);
    }

    let start_line = if ring.is_empty() {
        1
    } else {
        total_lines - ring.len() + 1
    };

    Ok(LineSlice {
        text,
        start_line,
        truncated,
    })
}

/// Select the first `count` lines of `text`, bounded to `max_bytes`.
///
/// # Errors
///
/// Returns the same errors as [`head_reader`].
pub fn head_lines(text: &str, count: usize, max_bytes: usize) -> Result<LineSlice> {
    head_reader(text.as_bytes(), count, max_bytes)
}

/// Select the last `count` lines of `text`, bounded to `max_bytes`.
///
/// # Errors
///
/// Returns the same errors as [`tail_reader`].
pub fn tail_lines(text: &str, count: usize, max_bytes: usize) -> Result<LineSlice> {
    tail_reader(text.as_bytes(), count, max_bytes)
}

/// Bounded UTF-8 prefix of a stream produced by [`bounded_reader`] or
/// [`Store::read_bounded`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedSlice {
    /// UTF-8 text up to `max_bytes` bytes (truncated cleanly on a UTF-8
    /// character boundary when the stream exceeds `max_bytes`).
    pub text: String,
    /// Whether the stream contained additional bytes beyond `max_bytes`.
    pub truncated: bool,
    /// Total byte length of the stream.
    pub total_bytes: usize,
}

/// Stream up to `max_bytes` UTF-8 bytes from `reader` in O(1) extra memory beyond
/// `max_bytes`, draining any remaining bytes so wrapping readers (such as SHA-256
/// verifiers) see the entire stream and `total_bytes` reflects the full length.
///
/// # Errors
///
/// Returns an error if:
///
/// - reading from `reader` fails;
/// - the input is not valid UTF-8.
pub fn bounded_reader<R: BufRead>(mut reader: R, max_bytes: usize) -> Result<BoundedSlice> {
    let mut out = Vec::new();
    let mut total_bytes = 0usize;
    let mut truncated = false;

    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        let n = buf.len();
        total_bytes = total_bytes.saturating_add(n);
        if out.len() < max_bytes {
            let space = max_bytes - out.len();
            let take = n.min(space);
            out.extend_from_slice(&buf[..take]);
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
        reader.consume(n);
    }

    let text = match String::from_utf8(out) {
        Ok(s) => s,
        Err(err) => {
            let utf8_err = err.utf8_error();
            if truncated && utf8_err.error_len().is_none() {
                let valid = utf8_err.valid_up_to();
                let mut bytes = err.into_bytes();
                bytes.truncate(valid);
                String::from_utf8(bytes).context("original is not UTF-8")?
            } else {
                return Err(err).context("original is not UTF-8");
            }
        }
    };

    Ok(BoundedSlice {
        text,
        truncated,
        total_bytes,
    })
}

/// Bounded slice of one-based inclusive lines produced by [`range_reader`],
/// [`range_lines`], or [`Store::read_range`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeSlice {
    /// Selected UTF-8 text preserving exact original line endings.
    pub text: String,
    /// One-based line number of the first line in `text`.
    pub start_line: usize,
    /// One-based line number of the last line reached in `text` (when not
    /// truncated and `end_line < requested_end`, this equals the source's total
    /// line count).
    pub end_line: usize,
    /// True when the slice was capped by `max_bytes`.
    pub truncated: bool,
}

/// Stream one-based inclusive lines `start..=end` from `reader`, preserving
/// exact bytes/newlines and bounding buffered output to `max_bytes` on a valid
/// UTF-8 boundary.
///
/// Matches [`lines`] on invalid ranges (`start == 0` or `start > end`), empty
/// inputs, `start > total_lines`, and `end == usize::MAX`.
///
/// # Errors
///
/// Returns an error if:
///
/// - `start` is zero or greater than `end`;
/// - reading from `reader` fails;
/// - `start` is beyond the last line of the input;
/// - the input is not valid UTF-8.
pub fn range_reader<R: BufRead>(
    mut reader: R,
    start: usize,
    end: usize,
    max_bytes: usize,
) -> Result<RangeSlice> {
    ensure!(
        start > 0 && end >= start,
        "line range must be START:END, one-based and inclusive"
    );
    let mut out = Vec::new();
    let mut line_no = 1usize;
    let mut total_lines = 0usize;
    let mut last_included = 0usize;
    let mut saw_byte_in_line = false;
    let mut truncated = false;
    let mut done = false;

    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            if saw_byte_in_line {
                total_lines = line_no;
                if line_no >= start && line_no <= end {
                    last_included = line_no;
                }
            }
            break;
        }
        let mut consumed = 0usize;
        while consumed < buf.len() {
            let rem = &buf[consumed..];
            let (seg_len, ends_nl) = match rem.iter().position(|&b| b == b'\n') {
                Some(i) => (i + 1, true),
                None => (rem.len(), false),
            };
            let seg = &rem[..seg_len];
            saw_byte_in_line = true;
            if line_no < start {
                consumed += seg_len;
                if ends_nl {
                    total_lines = line_no;
                    line_no += 1;
                    saw_byte_in_line = false;
                }
            } else if line_no <= end {
                last_included = line_no;
                if max_bytes == 0 {
                    truncated = true;
                    consumed += seg_len;
                    break;
                }
                let space = max_bytes - out.len();
                if seg.len() <= space {
                    out.extend_from_slice(seg);
                    consumed += seg_len;
                    if ends_nl {
                        total_lines = line_no;
                        saw_byte_in_line = false;
                        if line_no == end {
                            done = true;
                            break;
                        }
                        line_no += 1;
                    }
                } else {
                    out.extend_from_slice(&seg[..space]);
                    consumed += space;
                    truncated = true;
                    break;
                }
            } else {
                done = true;
                break;
            }
        }
        reader.consume(consumed);
        if truncated || done {
            break;
        }
    }

    if last_included == 0 {
        bail!("start line exceeds source length ({total_lines})");
    }

    let text = match String::from_utf8(out) {
        Ok(s) => s,
        Err(err) => {
            let utf8_err = err.utf8_error();
            if truncated && utf8_err.error_len().is_none() {
                let valid = utf8_err.valid_up_to();
                let mut bytes = err.into_bytes();
                bytes.truncate(valid);
                String::from_utf8(bytes).context("original is not UTF-8")?
            } else {
                return Err(err).context("original is not UTF-8");
            }
        }
    };

    Ok(RangeSlice {
        text,
        start_line: start,
        end_line: last_included,
        truncated,
    })
}

/// Select one-based inclusive lines `start..=end` of `text`, bounded to `max_bytes`.
///
/// # Errors
///
/// Returns the same errors as [`range_reader`].
pub fn range_lines(text: &str, start: usize, end: usize, max_bytes: usize) -> Result<RangeSlice> {
    range_reader(text.as_bytes(), start, end, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(source: Option<&str>, metadata: &str) -> Written {
        Written {
            source: source.map(PathBuf::from),
            metadata: Some(PathBuf::from(metadata)),
        }
    }

    fn batch() -> Vec<Written> {
        vec![
            entry(Some("a.txt"), "a.json"),
            entry(Some("b.txt"), "b.json"),
            entry(None, "c.json"),
        ]
    }

    /// Roll back `batch()`, failing on `failing`; returns attempts and files left.
    fn roll(failing: &str) -> (Vec<String>, usize) {
        let mut attempts = Vec::new();
        let left = rollback(&batch(), |path| {
            attempts.push(file_name(path).to_owned());
            if file_name(path) == failing {
                Err(std::io::ErrorKind::PermissionDenied.into())
            } else {
                Ok(())
            }
        });
        (attempts, left)
    }

    #[test]
    fn warning_capture_opt_in_is_off_by_default() {
        assert!(!CAPTURE_WARNINGS.load(Ordering::Relaxed));
    }

    #[test]
    fn store_keeps_root_and_sessions_dir_for_lock_and_cross_session() {
        const SRC: &str = include_str!("lib.rs");
        let prod_end = SRC.find("#[cfg(test)]").expect("test module");
        assert!(
            !SRC[..prod_end].contains(".unwrap("),
            "non-test code must not call .unwrap()"
        );

        let try_root = |root: &Path, expected: &Path| {
            let store = Store::open(root, "main").expect("open");
            assert_eq!(store.root, expected);
            assert_eq!(store.sessions_dir, root.join("sessions"));
            assert_eq!(store.dir, root.join("sessions").join("main"));

            let id = handle();
            let compacted = nikyu_core::compact(
                "line\n",
                nikyu_core::Format::Logs,
                nikyu_core::Tokenizer::Estimate,
                &id,
                &nikyu_core::Policy::default(),
            );
            store.record(&id, "line\n", &compacted).expect("record");
            assert_eq!(store.list().expect("list").len(), 1);

            let peer_id = handle();
            let peer = nikyu_core::compact(
                "peer\n",
                nikyu_core::Format::Logs,
                nikyu_core::Tokenizer::Estimate,
                &peer_id,
                &nikyu_core::Policy::default(),
            );
            Store::open(root, "peer")
                .expect("peer session")
                .record(&peer_id, "peer\n", &peer)
                .expect("peer record");
            assert_eq!(store.list_sessions().expect("list_sessions").len(), 2);
        };

        let rel_dir = tempfile::Builder::new()
            .prefix("nikyu-store-rel-root-")
            .tempdir_in(".")
            .unwrap();
        let rel = Path::new(rel_dir.path().file_name().expect("tempdir name"));
        try_root(rel, rel);

        let tmp = tempfile::tempdir().unwrap();
        try_root(tmp.path(), tmp.path());
    }

    #[test]
    fn a_failed_write_prune_still_sets_the_marker_and_explicit_prune_fails() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path(), "s")
            .unwrap()
            .with_limits(0, 1 << 20);
        let id = handle();
        let result = nikyu_core::compact(
            &"same repeated log line\n".repeat(50),
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &id,
            &nikyu_core::Policy::default(),
        );
        store
            .record(&id, &"same repeated log line\n".repeat(50), &result)
            .unwrap();
        let marker = store.dir.join(PRUNE_MARKER);
        fs::remove_file(&marker).unwrap();
        let stuck = |_: &Path| -> io::Result<()> { Err(io::ErrorKind::PermissionDenied.into()) };

        // A stuck file costs one warning per interval, not one per write.
        assert_eq!(store.prune_with(PruneMode::Write, stuck).unwrap(), 0);
        assert!(marker.exists());
        assert!(!store.prune_due());
        fs::remove_file(&marker).unwrap();
        let error = store.prune_with(PruneMode::Explicit, stuck).unwrap_err();
        assert!(format!("{error:#}").contains("could not prune 1 file(s)"));
        assert!(!marker.exists());

        assert_eq!(store.prune_locked(PruneMode::Write).unwrap(), 1);
        assert!(marker.exists());
        assert!(!store.dir.join(format!("{id}.json")).exists());
        assert!(!store.dir.join(format!("{id}.txt")).exists());
    }

    #[test]
    fn quarantine_stamps_are_read_from_the_suffix() {
        assert_eq!(
            quarantine_stamp("a.json.corrupt-1700000000"),
            Some(1_700_000_000)
        );
        assert_eq!(
            quarantine_stamp("a.txt.corrupt-1700000000-2"),
            Some(1_700_000_000)
        );
        assert_eq!(quarantine_stamp("a.json.corrupt-x"), None);
    }

    #[test]
    fn rollback_keeps_an_original_whose_metadata_stays_and_continues() {
        // b.json stays, so b.txt is never touched; a is still rolled back.
        let (attempts, left) = roll("b.json");
        assert_eq!(attempts, ["c.json", "b.json", "a.json", "a.txt"]);
        assert_eq!(left, 2);
    }

    #[test]
    fn rollback_continues_after_an_original_cannot_be_removed() {
        let (attempts, left) = roll("b.txt");
        assert_eq!(attempts, ["c.json", "b.json", "b.txt", "a.json", "a.txt"]);
        assert_eq!(left, 1);
    }

    #[test]
    fn rollback_removes_everything_when_possible() {
        let (attempts, left) = roll("");
        assert_eq!(attempts, ["c.json", "b.json", "b.txt", "a.json", "a.txt"]);
        assert_eq!(left, 0);
    }

    #[test]
    fn rollback_of_an_entry_without_metadata_removes_its_original() {
        let written = [Written {
            source: Some(PathBuf::from("d.txt")),
            metadata: None,
        }];
        let mut removed = Vec::new();
        let left = rollback(&written, |path| {
            removed.push(file_name(path).to_owned());
            Ok(())
        });
        assert_eq!((removed, left), (vec!["d.txt".to_owned()], 0));
    }

    #[test]
    fn list_orders_newest_first_and_ignores_expired_corrupt_and_foreign() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "list-test").unwrap();
        assert!(store.list().unwrap().is_empty());

        let input = format!("{}\nERROR: boom\n", "INFO ok\n".repeat(40));
        let h1 = handle();
        let c1 = nikyu_core::compact(
            &input,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h1,
            &nikyu_core::Policy::default(),
        );
        store.record(&h1, &input, &c1).unwrap();

        let h2 = handle();
        let c2 = nikyu_core::compact(
            "plain text\n",
            nikyu_core::Format::Raw,
            nikyu_core::Tokenizer::Estimate,
            &h2,
            &nikyu_core::Policy::default(),
        );
        store.record(&h2, "plain text\n", &c2).unwrap();

        // Adjust h1 created_at to be older than h2 to test deterministic newest-first ordering.
        let p1 = store.dir.join(format!("{h1}.json"));
        let mut r1: Record = serde_json::from_slice(&fs::read(&p1).unwrap()).unwrap();
        r1.created_at = r1.created_at.saturating_sub(100);
        fs::write(&p1, serde_json::to_vec(&r1).unwrap()).unwrap();

        // Add an expired record.
        let h_exp = handle();
        let c_exp = nikyu_core::compact(
            "old\n",
            nikyu_core::Format::Raw,
            nikyu_core::Tokenizer::Estimate,
            &h_exp,
            &nikyu_core::Policy::default(),
        );
        store.record(&h_exp, "old\n", &c_exp).unwrap();
        let p_exp = store.dir.join(format!("{h_exp}.json"));
        let mut r_exp: Record = serde_json::from_slice(&fs::read(&p_exp).unwrap()).unwrap();
        r_exp.expires_at = 1;
        fs::write(&p_exp, serde_json::to_vec(&r_exp).unwrap()).unwrap();

        // Add a corrupt handle record and a foreign file.
        let h_bad = handle();
        fs::write(store.dir.join(format!("{h_bad}.json")), b"{not valid json").unwrap();
        fs::write(store.dir.join("notes.json"), b"foreign").unwrap();

        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].handle, h2);
        assert!(!entries[0].archived);
        assert_eq!(entries[0].format, nikyu_core::Format::Raw);
        assert_eq!(entries[1].handle, h1);
        assert!(entries[1].archived);
        assert_eq!(entries[1].format, nikyu_core::Format::Logs);
        assert_eq!(entries[1].original_bytes, input.len());
        assert!(entries[1].omitted_lines > 0);
    }

    #[test]
    fn head_and_tail_handle_empty_overflow_crlf_and_byte_truncation() {
        // Empty input
        let h = head_lines("", 5, 1024).unwrap();
        assert_eq!(
            h,
            LineSlice {
                text: String::new(),
                start_line: 1,
                truncated: false
            }
        );
        let t = tail_lines("", 5, 1024).unwrap();
        assert_eq!(
            t,
            LineSlice {
                text: String::new(),
                start_line: 1,
                truncated: false
            }
        );

        // Zero count rejected
        assert!(head_lines("a\n", 0, 1024).is_err());
        assert!(tail_lines("a\n", 0, 1024).is_err());

        // CRLF + no trailing newline + N > total_lines
        let crlf = "one\r\ntwo\r\nthree";
        let h_all = head_lines(crlf, 10, 1024).unwrap();
        assert_eq!(h_all.text, crlf);
        assert_eq!(h_all.start_line, 1);
        assert!(!h_all.truncated);

        let h_two = head_lines(crlf, 2, 1024).unwrap();
        assert_eq!(h_two.text, "one\r\ntwo\r\n");
        assert_eq!(h_two.start_line, 1);
        assert!(!h_two.truncated);

        let t_two = tail_lines(crlf, 2, 1024).unwrap();
        assert_eq!(t_two.text, "two\r\nthree");
        assert_eq!(t_two.start_line, 2);
        assert!(!t_two.truncated);

        let t_all = tail_lines(crlf, 10, 1024).unwrap();
        assert_eq!(t_all.text, crlf);
        assert_eq!(t_all.start_line, 1);
        assert!(!t_all.truncated);

        // Byte-limit truncation on UTF-8 boundary (multi-byte char 'é' is 2 bytes)
        let utf8 = "café\nsecond\nthird\n";
        let h_trunc = head_lines(utf8, 5, 4).unwrap();
        assert!(h_trunc.truncated);
        assert_eq!(h_trunc.text, "caf");
        assert_eq!(h_trunc.start_line, 1);

        let t_trunc = tail_lines("line1\nline2\nline3\nline4\n", 4, 12).unwrap();
        assert!(t_trunc.truncated);
        assert_eq!(t_trunc.text, "line3\nline4\n");
        assert_eq!(t_trunc.start_line, 3);

        // Single line longer than max_bytes in tail_reader stays bounded and valid UTF-8
        let long_line = format!("{}ééé\n", "x".repeat(50));
        let t_single = tail_lines(&long_line, 1, 6).unwrap();
        assert!(t_single.truncated);
        assert!(t_single.text.len() <= 6);
        assert_eq!(t_single.text, "éé\n");
        assert_eq!(t_single.start_line, 1);
    }

    #[test]
    fn store_read_head_and_tail_verify_sha256_and_stream_correctly() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "head-tail").unwrap();
        let mut input = String::from("INFO line 01\nINFO line 02\n");
        for _ in 0..58 {
            input.push_str("INFO heartbeat ok\n");
        }
        input.push_str("ERROR final failure\n");
        let id = handle();
        let compacted = nikyu_core::compact(
            &input,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &id,
            &nikyu_core::Policy::default(),
        );
        store.record(&id, &input, &compacted).unwrap();

        let h = store.read_head(&id, 2, 1024).unwrap();
        assert_eq!(h.text, "INFO line 01\nINFO line 02\n");
        assert_eq!(h.start_line, 1);
        assert!(!h.truncated);

        let t = store.read_tail(&id, 2, 1024).unwrap();
        assert_eq!(t.text, "INFO heartbeat ok\nERROR final failure\n");
        assert_eq!(t.start_line, 60);
        assert!(!t.truncated);

        // Corrupt archived .txt -> both read_head and read_tail fail SHA-256 check
        let txt_path = store.dir.join(format!("{id}.txt"));
        fs::write(&txt_path, input.replace("final", "tampered")).unwrap();
        assert!(store.read_head(&id, 2, 1024).is_err());
        assert!(store.read_tail(&id, 2, 1024).is_err());
    }

    #[test]
    fn store_info_reports_active_expired_and_invalid_handles() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "info-test").unwrap();
        let mut input = String::new();
        for i in 0..50 {
            input.push_str("INFO repeated heartbeat\n");
            if i == 49 {
                input.push_str("ERROR final line");
            }
        }
        let id = handle();
        let compacted = nikyu_core::compact(
            &input,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &id,
            &nikyu_core::Policy::default(),
        );
        store.record(&id, &input, &compacted).unwrap();

        let info = store.info(&id).unwrap();
        assert_eq!(info.handle, id);
        assert_eq!(info.status, "active");
        assert!(info.archived);
        assert!(info.source_present);
        assert_eq!(info.source_lines, Some(51));
        assert_eq!(info.sha256, hash(input.as_bytes()));
        assert_eq!(info.original_bytes, input.len());
        assert_eq!(info.format, nikyu_core::Format::Logs);

        // Invalid & missing handles fail cleanly
        assert!(store.info("../etc/passwd").is_err());
        assert!(store.info(&handle()).is_err());

        // Expired record still on disk reports status == "expired"
        let meta_path = store.dir.join(format!("{id}.json"));
        let mut raw: serde_json::Value =
            serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        raw["expires_at"] = serde_json::json!(1u64);
        fs::write(&meta_path, serde_json::to_vec(&raw).unwrap()).unwrap();

        let expired = store.info(&id).unwrap();
        assert_eq!(expired.status, "expired");
    }

    #[test]
    fn store_list_with_filters_by_format_and_expired() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "list-filter").unwrap();

        let log_input = format!("{}ERROR final\n", "INFO repeat\n".repeat(40));
        let h_logs = handle();
        let c_logs = nikyu_core::compact(
            &log_input,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_logs,
            &nikyu_core::Policy::default(),
        );
        store.record(&h_logs, &log_input, &c_logs).unwrap();

        let h_raw = handle();
        let c_raw = nikyu_core::compact(
            "plain text\n",
            nikyu_core::Format::Raw,
            nikyu_core::Tokenizer::Estimate,
            &h_raw,
            &nikyu_core::Policy::default(),
        );
        store.record(&h_raw, "plain text\n", &c_raw).unwrap();

        let h_expired = handle();
        let c_expired = nikyu_core::compact(
            &log_input,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_expired,
            &nikyu_core::Policy::default(),
        );
        store.record(&h_expired, &log_input, &c_expired).unwrap();
        let meta_path = store.dir.join(format!("{h_expired}.json"));
        let mut raw_meta: serde_json::Value =
            serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        raw_meta["expires_at"] = serde_json::json!(1u64);
        fs::write(&meta_path, serde_json::to_vec(&raw_meta).unwrap()).unwrap();

        // Default list() excludes expired and includes all active formats
        let active = store.list().unwrap();
        assert_eq!(active.len(), 2);
        assert!(active.iter().all(|e| !e.expired));

        // Filter by format (active only)
        let only_logs = store
            .list_with(&ListOptions {
                format: Some(nikyu_core::Format::Logs),
                include_expired: false,
            })
            .unwrap();
        assert_eq!(only_logs.len(), 1);
        assert_eq!(only_logs[0].handle, h_logs);
        assert!(!only_logs[0].expired);

        // Include expired across all formats
        let with_expired = store
            .list_with(&ListOptions {
                format: None,
                include_expired: true,
            })
            .unwrap();
        assert_eq!(with_expired.len(), 3);
        let exp = with_expired.iter().find(|e| e.handle == h_expired).unwrap();
        assert!(exp.expired);

        // Filter by format + include expired
        let logs_all = store
            .list_with(&ListOptions {
                format: Some(nikyu_core::Format::Logs),
                include_expired: true,
            })
            .unwrap();
        assert_eq!(logs_all.len(), 2);
        assert!(logs_all.iter().any(|e| e.handle == h_logs && !e.expired));
        assert!(logs_all.iter().any(|e| e.handle == h_expired && e.expired));

        // Filter by format with no matches
        let none = store
            .list_with(&ListOptions {
                format: Some(nikyu_core::Format::Pytest),
                include_expired: true,
            })
            .unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn store_grep_streams_with_asymmetric_context_and_verifies_sha256() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "s").unwrap();
        let mut original = String::new();
        for _ in 0..35 {
            original.push_str("INFO ok\n");
        }
        original.push_str("WARN before\nERR first\nINFO a1\nINFO a2\nERR second\n");
        let h = handle();
        let compacted = nikyu_core::compact(
            &original,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h,
            &nikyu_core::Policy::default(),
        );
        assert!(compacted.report.changed);
        store.record(&h, &original, &compacted).unwrap();

        let out = store
            .grep(
                &h,
                "ERR",
                nikyu_core::GrepOptions {
                    before_context: 1,
                    after_context: 2,
                    max_matches: Some(1),
                    ..nikyu_core::GrepOptions::default()
                },
            )
            .unwrap();
        assert_eq!(out.matches, 1);
        assert_eq!(
            out.text,
            "36-WARN before\n37:ERR first\n38-INFO a1\n39-INFO a2\n"
        );

        // Tamper with the tail of the archived file: even with max_matches=1 early exit,
        // Store::grep must still verify the full-file SHA-256 digest and reject corruption.
        let txt_path = store.dir.join(format!("{h}.txt"));
        let tampered = original.replace("ERR second", "ERR TAMPERED");
        fs::write(&txt_path, tampered).unwrap();
        let err = store
            .grep(
                &h,
                "ERR",
                nikyu_core::GrepOptions {
                    max_matches: Some(1),
                    ..nikyu_core::GrepOptions::default()
                },
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("SHA-256"),
            "expected SHA-256 failure, got: {err}"
        );
    }

    #[test]
    fn range_reader_matches_lines_across_edge_cases() {
        let samples = [
            "",
            "single",
            "single\n",
            "a\nb\nc",
            "a\nb\nc\n",
            "a\r\nb\r\nc\r\n",
            "\n\n",
            "α\nβ\nγ\n",
        ];
        let ranges = [
            (0, 1),
            (3, 2),
            (1, 1),
            (1, 2),
            (2, 2),
            (2, 3),
            (2, 99),
            (1, usize::MAX),
            (2, usize::MAX),
            (4, 5),
        ];
        for sample in samples {
            for (start, end) in ranges {
                let expected = lines(sample, start, end);
                let actual_full = range_lines(sample, start, end, usize::MAX);
                let tiny = BufReader::with_capacity(3, sample.as_bytes());
                let actual_tiny = range_reader(tiny, start, end, usize::MAX);
                match expected {
                    Ok(exp_text) => {
                        let full = actual_full.unwrap_or_else(|e| {
                            panic!("full failed for {sample:?} {start}:{end}: {e}")
                        });
                        let chunked = actual_tiny.unwrap_or_else(|e| {
                            panic!("tiny failed for {sample:?} {start}:{end}: {e}")
                        });
                        assert_eq!(full.text, exp_text, "{sample:?} {start}:{end}");
                        assert_eq!(full.start_line, start);
                        assert!(!full.truncated);
                        assert_eq!(full, chunked);
                        let total = sample.split_inclusive('\n').count();
                        assert_eq!(full.end_line, end.min(total));
                    }
                    Err(exp_err) => {
                        let full_err = actual_full.unwrap_err().to_string();
                        let tiny_err = actual_tiny.unwrap_err().to_string();
                        assert_eq!(full_err, exp_err.to_string(), "{sample:?} {start}:{end}");
                        assert_eq!(tiny_err, exp_err.to_string(), "{sample:?} {start}:{end}");
                    }
                }
            }
        }
    }

    #[test]
    fn range_reader_truncates_on_utf8_boundary_and_handles_zero_max_bytes() {
        let text = "line1\n€€€\nline3\n";
        let slice = range_lines(text, 2, 3, 4).unwrap();
        assert_eq!(slice.text, "€");
        assert_eq!(slice.start_line, 2);
        assert_eq!(slice.end_line, 2);
        assert!(slice.truncated);

        let zero = range_lines(text, 2, 3, 0).unwrap();
        assert_eq!(zero.text, "");
        assert_eq!(zero.start_line, 2);
        assert!(zero.truncated);
        assert!(range_lines(text, 9, 10, 0).is_err());
    }

    #[test]
    fn store_read_range_verifies_full_file_sha256_even_when_stopping_early() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "range-sha").unwrap();
        let mut original = String::from("line-001\nline-002\nline-003\nline-004\n");
        for _ in 5..=200 {
            original.push_str("INFO heartbeat steady\n");
        }
        let h = handle();
        let compacted = nikyu_core::compact(
            &original,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h,
            &nikyu_core::Policy::default(),
        );
        store.record(&h, &original, &compacted).unwrap();

        let slice = store.read_range(&h, 2, 4, 1024).unwrap();
        assert_eq!(slice.text, "line-002\nline-003\nline-004\n");
        assert_eq!(slice.start_line, 2);
        assert_eq!(slice.end_line, 4);
        assert!(!slice.truncated);

        let blob_path = store.dir.join(format!("{h}.txt"));
        let mut bytes = fs::read(&blob_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] = b'X';
        fs::write(&blob_path, &bytes).unwrap();

        let err = store.read_range(&h, 2, 4, 1024).unwrap_err();
        assert!(
            err.to_string().contains("SHA-256"),
            "expected SHA-256 error, got: {err}"
        );
    }
    #[test]
    fn bounded_reader_streams_truncates_utf8_safely_and_counts_total_bytes() {
        let data = "hello €€€ world";
        let full = bounded_reader(std::io::Cursor::new(data.as_bytes()), 1024).unwrap();
        assert_eq!(full.text, data);
        assert!(!full.truncated);
        assert_eq!(full.total_bytes, data.len());

        // "hello " is 6 bytes, '€' is 3 bytes (6..9, 9..12, 12..15). Cutting at 10 lands mid-'€'.
        let cut = bounded_reader(std::io::Cursor::new(data.as_bytes()), 10).unwrap();
        assert_eq!(cut.text, "hello €");
        assert!(cut.truncated);
        assert_eq!(cut.total_bytes, data.len());

        let zero = bounded_reader(std::io::Cursor::new(data.as_bytes()), 0).unwrap();
        assert_eq!(zero.text, "");
        assert!(zero.truncated);
        assert_eq!(zero.total_bytes, data.len());

        let empty = bounded_reader(std::io::Cursor::new(&b""[..]), 0).unwrap();
        assert_eq!(empty.text, "");
        assert!(!empty.truncated);
        assert_eq!(empty.total_bytes, 0);

        let invalid = bounded_reader(std::io::Cursor::new(&[0xff, 0xfe][..]), 64);
        assert!(invalid.is_err());
    }

    #[test]
    fn store_read_bounded_verifies_full_file_sha256_even_beyond_max_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "bounded-sha").unwrap();
        let mut original = String::from("prefix €€€ line\n");
        for _ in 0..200 {
            original.push_str("INFO heartbeat steady\n");
        }
        let h = handle();
        let compacted = nikyu_core::compact(
            &original,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h,
            &nikyu_core::Policy::default(),
        );
        store.record(&h, &original, &compacted).unwrap();

        let slice = store.read_bounded(&h, 11).unwrap();
        assert_eq!(slice.text, "prefix €");
        assert!(slice.truncated);
        assert_eq!(slice.total_bytes, original.len());

        let full = store.read_bounded(&h, original.len()).unwrap();
        assert_eq!(full.text, original);
        assert!(!full.truncated);
        assert_eq!(full.total_bytes, original.len());

        // Corrupt a byte well past max_bytes and ensure SHA-256 verification still fails.
        let blob_path = store.dir.join(format!("{h}.txt"));
        let mut bytes = fs::read(&blob_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] = b'X';
        fs::write(&blob_path, &bytes).unwrap();

        let err = store.read_bounded(&h, 11).unwrap_err();
        assert!(
            err.to_string().contains("SHA-256"),
            "expected SHA-256 error, got: {err}"
        );
    }

    #[test]
    fn export_to_writer_streams_large_payload_and_rejects_sha256_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "s").unwrap();
        // > 1 MiB payload to exercise multi-chunk 64 KiB streaming.
        let mut payload = String::with_capacity(1_800_000);
        for _ in 0..40_000 {
            payload.push_str("2026-01-01 00:00:00 INFO worker heartbeat ok\n");
        }
        payload.push_str("2026-01-01 00:00:01 ERROR final sentinel line\n");
        assert!(payload.len() > 1024 * 1024);
        let handle = "abcdef0123456789abcdef0123456789";
        let compacted = nikyu_core::compact(
            &payload,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            handle,
            &nikyu_core::Policy::default(),
        );
        assert!(compacted.report.changed);
        store.record(handle, &payload, &compacted).unwrap();

        let mut out = Vec::new();
        let written = store.export_to_writer(handle, &mut out).unwrap();
        assert_eq!(written, payload.len() as u64);
        assert_eq!(out, payload.as_bytes());

        // Corrupt a single byte near the end and confirm export_to_writer fails integrity check.
        let txt_path = store.dir.join(format!("{handle}.txt"));
        let mut corrupted = fs::read(&txt_path).unwrap();
        let last = corrupted.len() - 2;
        corrupted[last] ^= 0x01;
        fs::write(&txt_path, corrupted).unwrap();

        let mut bad_out = Vec::new();
        let err = store.export_to_writer(handle, &mut bad_out).unwrap_err();
        assert!(
            err.to_string().contains("SHA-256"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn verify_clean_store_classifies_active_and_expired_without_modifying_files() {
        let dir = tempfile::tempdir().unwrap();
        let active_store = Store::open(dir.path(), "verify-clean").unwrap();
        let h_active = handle();
        let active_text = "INFO line 1
INFO line 2
INFO line 3
INFO line 4
INFO line 5
INFO line 6
INFO line 7
INFO line 8
INFO line 9
INFO line 10
INFO line 11
INFO line 12
INFO line 13
INFO line 14
INFO line 15
";
        let active_compacted = nikyu_core::compact(
            active_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_active,
            &nikyu_core::Policy::default(),
        );
        active_store
            .record(&h_active, active_text, &active_compacted)
            .unwrap();

        let expired_store = Store::open(dir.path(), "verify-clean")
            .unwrap()
            .with_limits(0, DEFAULT_QUOTA);
        let h_expired = handle();
        let expired_text = "short text
";
        let expired_compacted = nikyu_core::compact(
            expired_text,
            nikyu_core::Format::Raw,
            nikyu_core::Tokenizer::Estimate,
            &h_expired,
            &nikyu_core::Policy::default(),
        );
        expired_store
            .record(&h_expired, expired_text, &expired_compacted)
            .unwrap();

        let report = active_store.verify().unwrap();
        assert!(report.is_clean());
        assert_eq!(report.checked_records, 2);
        assert_eq!(report.valid_active, 1);
        assert_eq!(report.valid_expired, 1);
        assert_eq!(report.corrupt_records, 0);
        assert_eq!(report.skipped_records, 0);
        assert_eq!(report.orphan_files, 0);
        assert_eq!(report.quarantined_files, 0);
        assert!(report.issues.is_empty());
    }

    #[test]
    fn verify_detects_corruption_and_orphans_without_modifying_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "verify-issues").unwrap();

        // 1. Valid archived record whose .txt gets corrupted (SHA-256 mismatch)
        let h_mismatch = handle();
        let text = "INFO heartbeat
"
        .repeat(40);
        let compacted = nikyu_core::compact(
            &text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_mismatch,
            &nikyu_core::Policy::default(),
        );
        assert!(compacted.report.changed);
        store.record(&h_mismatch, &text, &compacted).unwrap();
        fs::write(
            store.dir.join(format!("{h_mismatch}.txt")),
            "tampered
",
        )
        .unwrap();

        // 2. Valid archived record whose .txt is deleted (missing source)
        let h_missing = handle();
        let compacted2 = nikyu_core::compact(
            &text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_missing,
            &nikyu_core::Policy::default(),
        );
        store.record(&h_missing, &text, &compacted2).unwrap();
        fs::remove_file(store.dir.join(format!("{h_missing}.txt"))).unwrap();

        // 3. Corrupt metadata JSON
        let h_corrupt = handle();
        let corrupt_json = store.dir.join(format!("{h_corrupt}.json"));
        fs::write(&corrupt_json, "{not valid json").unwrap();

        // 4. Orphan .txt without .json
        let h_orphan = handle();
        fs::write(
            store.dir.join(format!("{h_orphan}.txt")),
            "orphan payload
",
        )
        .unwrap();

        // 5. Leftover staging file and quarantined file
        fs::write(store.dir.join("staging-leftover"), "temp").unwrap();
        fs::write(
            store.dir.join(format!("{}.json.corrupt-100", handle())),
            "{}",
        )
        .unwrap();

        let before: Vec<String> = {
            let mut names: Vec<String> = fs::read_dir(&store.dir)
                .unwrap()
                .map(|e| file_name(&e.unwrap().path()).to_owned())
                .collect();
            names.sort();
            names
        };

        let report = store.verify().unwrap();
        assert!(!report.is_clean());
        assert_eq!(report.checked_records, 3);
        assert_eq!(report.valid_active, 0);
        assert_eq!(report.corrupt_records, 3);
        assert_eq!(report.orphan_files, 2);
        assert_eq!(report.quarantined_files, 1);

        let kinds: Vec<VerifyIssueKind> = report.issues.iter().map(|i| i.kind).collect();
        assert!(kinds.contains(&VerifyIssueKind::Sha256Mismatch));
        assert!(kinds.contains(&VerifyIssueKind::MissingSource));
        assert!(kinds.contains(&VerifyIssueKind::CorruptMetadata));
        assert!(kinds.contains(&VerifyIssueKind::OrphanSource));
        assert!(kinds.contains(&VerifyIssueKind::StaleStaging));
        assert!(kinds.contains(&VerifyIssueKind::QuarantinedFile));

        // Verify read-only guarantee: directory contents are completely untouched
        // (corrupt metadata was NOT quarantined, orphans were NOT deleted).
        assert!(corrupt_json.exists());
        let after: Vec<String> = {
            let mut names: Vec<String> = fs::read_dir(&store.dir)
                .unwrap()
                .map(|e| file_name(&e.unwrap().path()).to_owned())
                .collect();
            names.sort();
            names
        };
        assert_eq!(before, after);
    }

    #[test]
    fn prune_dry_run_matches_actual_prune_without_deleting_files() {
        let dir = tempfile::tempdir().unwrap();
        let active_store = Store::open(dir.path(), "prune-dry").unwrap();
        let text = "INFO heartbeat
"
        .repeat(40);

        // One active record
        let h_active = handle();
        let c_active = nikyu_core::compact(
            &text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_active,
            &nikyu_core::Policy::default(),
        );
        active_store.record(&h_active, &text, &c_active).unwrap();

        // One expired archived record (ttl = 0)
        let expired_store = Store::open(dir.path(), "prune-dry")
            .unwrap()
            .with_limits(0, DEFAULT_QUOTA);
        let h_expired = handle();
        let c_expired = nikyu_core::compact(
            &text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_expired,
            &nikyu_core::Policy::default(),
        );
        expired_store.record(&h_expired, &text, &c_expired).unwrap();

        // One orphan .txt (expired under ttl=0)
        let h_orphan = handle();
        let orphan_path = expired_store.dir.join(format!("{h_orphan}.txt"));
        fs::write(
            &orphan_path,
            "orphan data
",
        )
        .unwrap();

        let dry = expired_store.prune_dry_run().unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.removed_records, 1);
        assert_eq!(dry.removed_orphans, 1);
        assert_eq!(dry.removed_files, 3); // expired .json + expired .txt + orphan .txt
        assert!(dry.reclaimed_bytes > 0);
        // Nothing was deleted
        assert!(expired_store.dir.join(format!("{h_expired}.json")).exists());
        assert!(expired_store.dir.join(format!("{h_expired}.txt")).exists());
        assert!(orphan_path.exists());

        // Real prune_report matches dry-run counts and reclaimed bytes exactly
        let real = expired_store.prune_report().unwrap();
        assert!(!real.dry_run);
        assert_eq!(real.removed_records, dry.removed_records);
        assert_eq!(real.removed_orphans, dry.removed_orphans);
        assert_eq!(real.removed_files, dry.removed_files);
        assert_eq!(real.reclaimed_bytes, dry.reclaimed_bytes);
        assert!(!expired_store.dir.join(format!("{h_expired}.json")).exists());
        assert!(!expired_store.dir.join(format!("{h_expired}.txt")).exists());
        assert!(!orphan_path.exists());
        // Active record remains intact
        assert!(active_store.dir.join(format!("{h_active}.json")).exists());
        assert!(active_store.dir.join(format!("{h_active}.txt")).exists());
    }
    #[test]
    fn store_delete_removes_single_handle_and_keeps_store_consistent() {
        use nikyu_core::{Format, Policy, Tokenizer, compact};
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), "del").unwrap();

        let h1 = handle();
        let h2 = handle();
        let h3 = handle();

        let src1 = "INFO repeated line\n".repeat(40);
        let c1 = compact(
            &src1,
            Format::Logs,
            Tokenizer::Estimate,
            &h1,
            &Policy::default(),
        );
        store.record(&h1, &src1, &c1).unwrap();

        let src2 = "keep me\n".repeat(20);
        let c2 = compact(
            &src2,
            Format::Logs,
            Tokenizer::Estimate,
            &h2,
            &Policy::default(),
        );
        store.record(&h2, &src2, &c2).unwrap();

        // Passthrough (unarchived) record
        let src3 = "small\n";
        let c3 = compact(
            src3,
            Format::Raw,
            Tokenizer::Estimate,
            &h3,
            &Policy::default(),
        );
        store.record(&h3, src3, &c3).unwrap();

        let expected_h1_bytes = fs::symlink_metadata(store.dir.join(format!("{h1}.json")))
            .unwrap()
            .len()
            + fs::symlink_metadata(store.dir.join(format!("{h1}.txt")))
                .unwrap()
                .len();

        let rep = store.delete(&h1).unwrap();
        assert_eq!(rep.handle, h1);
        assert!(rep.deleted);
        assert_eq!(rep.freed_bytes, expected_h1_bytes);
        assert!(!store.dir.join(format!("{h1}.json")).exists());
        assert!(!store.dir.join(format!("{h1}.txt")).exists());

        // Subsequent info/read/delete on h1 fail
        assert!(store.info(&h1).is_err());
        assert!(store.read(&h1).is_err());
        let err = store.delete(&h1).unwrap_err();
        assert!(
            err.to_string().contains("not found"),
            "unexpected err: {err:#}"
        );

        // Delete unarchived record h3 (no .txt file)
        let rep3 = store.delete(&h3).unwrap();
        assert_eq!(rep3.handle, h3);
        assert!(rep3.deleted);
        assert!(rep3.freed_bytes > 0);
        assert!(!store.dir.join(format!("{h3}.json")).exists());

        // Other handle h2, list, stats, and verify remain 100% consistent
        assert_eq!(store.read(&h2).unwrap(), src2);
        let list = store.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].handle, h2);
        let stats = store.stats().unwrap();
        assert_eq!(stats.records, 1);
        let verify = store.verify().unwrap();
        assert!(verify.is_clean(), "verify failed: {verify:?}");
        assert_eq!(verify.checked_records, 1);
        assert_eq!(verify.orphan_files, 0);

        // Invalid / path-traversal handles are rejected
        for bad in [
            "",
            "../etc/passwd",
            "../../secret",
            "short",
            "0123456789ABCDEF0123456789ABCDEF",
            "0123456789abcdef0123456789abcde/",
        ] {
            let err = store.delete(bad).unwrap_err();
            assert!(
                err.to_string().contains("invalid source handle"),
                "bad handle {bad:?} gave: {err:#}"
            );
        }
    }

    #[test]
    fn prune_all_sessions_dry_run_is_readonly_and_live_removes_only_expired_and_empty_inactive() {
        let dir = tempfile::tempdir().unwrap();
        let current = Store::open(dir.path(), "current").unwrap();
        let mixed = Store::open(dir.path(), "mixed").unwrap();
        let all_expired_inactive = Store::open(dir.path(), "stale").unwrap();
        let _empty_inactive = Store::open(dir.path(), "empty_old").unwrap();

        let cur_active_h = handle();
        let cur_text = "INFO current active\n".repeat(15);
        let cur_comp = nikyu_core::compact(
            &cur_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &cur_active_h,
            &nikyu_core::Policy::default(),
        );
        current.record(&cur_active_h, &cur_text, &cur_comp).unwrap();

        let cur_exp_store = Store::open(dir.path(), "current")
            .unwrap()
            .with_limits(0, DEFAULT_QUOTA);
        let cur_exp_h = handle();
        let cur_exp_comp = nikyu_core::compact(
            &cur_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &cur_exp_h,
            &nikyu_core::Policy::default(),
        );
        cur_exp_store
            .record(&cur_exp_h, &cur_text, &cur_exp_comp)
            .unwrap();

        let mix_active_h = handle();
        let mix_comp = nikyu_core::compact(
            &cur_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &mix_active_h,
            &nikyu_core::Policy::default(),
        );
        mixed.record(&mix_active_h, &cur_text, &mix_comp).unwrap();

        let mix_exp_store = Store::open(dir.path(), "mixed")
            .unwrap()
            .with_limits(0, DEFAULT_QUOTA);
        let mix_exp_h = handle();
        let mix_exp_comp = nikyu_core::compact(
            &cur_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &mix_exp_h,
            &nikyu_core::Policy::default(),
        );
        mix_exp_store
            .record(&mix_exp_h, &cur_text, &mix_exp_comp)
            .unwrap();

        let stale_exp_store = all_expired_inactive.with_limits(0, DEFAULT_QUOTA);
        let stale_h = handle();
        let stale_comp = nikyu_core::compact(
            &cur_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &stale_h,
            &nikyu_core::Policy::default(),
        );
        stale_exp_store
            .record(&stale_h, &cur_text, &stale_comp)
            .unwrap();

        let empty_lock = dir.path().join("sessions").join("empty_old").join(".lock");
        assert!(!empty_lock.exists(), "empty_old should not have .lock yet");

        let dry = current.prune_all_sessions_dry_run().unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.sessions_scanned, 4);
        assert_eq!(dry.sessions_removed, 2);
        assert_eq!(dry.pruned_records, 3);
        assert_eq!(dry.removed_files, 6);
        assert!(dry.freed_bytes > 0);
        assert!(!empty_lock.exists(), "dry_run must not create .lock");
        assert!(dir.path().join("sessions").join("stale").exists());
        assert!(dir.path().join("sessions").join("empty_old").exists());

        let live = current.prune_all_sessions().unwrap();
        assert!(!live.dry_run);
        assert_eq!(live.sessions_scanned, dry.sessions_scanned);
        assert_eq!(live.sessions_removed, dry.sessions_removed);
        assert_eq!(live.pruned_records, dry.pruned_records);
        assert_eq!(live.removed_files, dry.removed_files);
        assert_eq!(live.freed_bytes, dry.freed_bytes);

        assert!(dir.path().join("sessions").join("current").exists());
        assert!(dir.path().join("sessions").join("mixed").exists());
        assert!(!dir.path().join("sessions").join("stale").exists());
        assert!(!dir.path().join("sessions").join("empty_old").exists());
        assert!(current.read(&cur_active_h).is_ok());
        assert!(mixed.read(&mix_active_h).is_ok());
        assert!(current.read(&cur_exp_h).is_err());
        assert!(mixed.read(&mix_exp_h).is_err());
    }

    #[test]
    fn list_sessions_reports_counts_bytes_current_and_is_readonly() {
        let dir = tempfile::tempdir().unwrap();
        let s_alpha = Store::open(dir.path(), "alpha").unwrap();
        let s_beta = Store::open(dir.path(), "beta").unwrap();
        let s_empty = Store::open(dir.path(), "empty").unwrap();

        let text_a = "INFO line 1\n".repeat(20);
        let h_a = handle();
        let comp_a = nikyu_core::compact(
            &text_a,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_a,
            &nikyu_core::Policy::default(),
        );
        s_alpha.record(&h_a, &text_a, &comp_a).unwrap();

        // Expired record in beta + active record in beta
        let s_beta_expired = Store::open(dir.path(), "beta")
            .unwrap()
            .with_limits(0, DEFAULT_QUOTA);
        let h_b_exp = handle();
        let text_b_exp = "INFO expired\n".repeat(15);
        let comp_b_exp = nikyu_core::compact(
            &text_b_exp,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_b_exp,
            &nikyu_core::Policy::default(),
        );
        s_beta_expired
            .record(&h_b_exp, &text_b_exp, &comp_b_exp)
            .unwrap();

        let h_b_act = handle();
        let text_b_act = "INFO active\n".repeat(18);
        let comp_b_act = nikyu_core::compact(
            &text_b_act,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_b_act,
            &nikyu_core::Policy::default(),
        );
        s_beta.record(&h_b_act, &text_b_act, &comp_b_act).unwrap();

        // Corrupt metadata in alpha must NOT be quarantined by list_sessions (read-only).
        let corrupt_path = dir
            .path()
            .join("sessions")
            .join("alpha")
            .join(format!("{}.json", handle()));
        fs::write(&corrupt_path, "{not json").unwrap();

        // Foreign invalid directory name is ignored.
        fs::create_dir(dir.path().join("sessions").join("bad name!")).unwrap();

        let sessions = s_beta.list_sessions().unwrap();
        assert_eq!(sessions.len(), 3);
        assert!(
            corrupt_path.exists(),
            "list_sessions must not quarantine files"
        );

        let by_id: std::collections::BTreeMap<&str, &SessionSummary> = sessions
            .iter()
            .map(|s| (s.session_id.as_str(), s))
            .collect();

        let alpha = by_id["alpha"];
        assert!(!alpha.current);
        assert_eq!(alpha.records, 1);
        assert_eq!(alpha.active_records, 1);
        assert_eq!(alpha.expired_records, 0);
        assert_eq!(alpha.total_bytes, text_a.len() as u64);
        assert!(alpha.last_updated_unix > 0);

        let beta = by_id["beta"];
        assert!(beta.current);
        assert_eq!(beta.records, 2);
        assert_eq!(beta.active_records, 1);
        assert_eq!(beta.expired_records, 1);
        assert_eq!(
            beta.total_bytes,
            (text_b_exp.len() + text_b_act.len()) as u64
        );
        assert!(beta.last_updated_unix > 0);

        let empty = by_id["empty"];
        assert!(!empty.current);
        assert_eq!(empty.records, 0);
        assert_eq!(empty.active_records, 0);
        assert_eq!(empty.expired_records, 0);
        assert_eq!(empty.total_bytes, 0);
        assert_eq!(empty.last_updated_unix, 0);
        // Empty session (last_updated_unix == 0) must sort last.
        assert_eq!(sessions.last().unwrap().session_id, "empty");

        // Opening from empty marks empty as current.
        let from_empty = s_empty.list_sessions().unwrap();
        assert!(
            from_empty
                .iter()
                .find(|s| s.session_id == "empty")
                .unwrap()
                .current
        );
        assert!(
            !from_empty
                .iter()
                .find(|s| s.session_id == "beta")
                .unwrap()
                .current
        );
    }

    #[test]
    fn delete_session_removes_inactive_session_and_rejects_active_invalid_missing_and_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let active = Store::open(root.path(), "active_sess").unwrap();
        let stale = Store::open(root.path(), "stale_sess").unwrap();

        let id1 = handle();
        let text1 = "WARN repeated stale line\n".repeat(40);
        let res1 = nikyu_core::compact(
            &text1,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &id1,
            &nikyu_core::Policy::default(),
        );
        stale.record(&id1, &text1, &res1).unwrap();

        let id2 = handle();
        let text2 = "INFO active session line\n".repeat(30);
        let res2 = nikyu_core::compact(
            &text2,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &id2,
            &nikyu_core::Policy::default(),
        );
        active.record(&id2, &text2, &res2).unwrap();

        // Refuses deleting the active session.
        let active_err = active.delete_session("active_sess").unwrap_err();
        assert!(
            active_err.to_string().contains("active session"),
            "unexpected error: {active_err}"
        );

        // Refuses invalid session IDs (traversal, slashes, NUL, empty).
        for bad in ["", "../outside", "a/b", "a\\b", "bad\0id", "..", "."] {
            let err = active.delete_session(bad).unwrap_err();
            assert!(
                err.to_string().contains("invalid session id"),
                "expected invalid session id for {bad:?}, got: {err}"
            );
        }

        // Refuses unknown session with NotFound error.
        let missing_err = active.delete_session("does_not_exist").unwrap_err();
        assert!(
            missing_err.to_string().contains("session not found"),
            "unexpected error: {missing_err}"
        );

        // Refuses symlink session directory on Unix.
        #[cfg(unix)]
        {
            let target_outside = tempfile::tempdir().unwrap();
            let link_path = root.path().join("sessions").join("sym_sess");
            std::os::unix::fs::symlink(target_outside.path(), &link_path).unwrap();
            let sym_err = active.delete_session("sym_sess").unwrap_err();
            assert!(
                sym_err.to_string().contains("symlink"),
                "unexpected error: {sym_err}"
            );
            assert!(target_outside.path().exists());
            fs::remove_file(&link_path).unwrap();
        }

        // Happy path: deletes inactive session and leaves active session untouched.
        let stale_dir = root.path().join("sessions").join("stale_sess");
        assert!(stale_dir.exists());
        let report = active.delete_session("stale_sess").unwrap();
        assert_eq!(report.session_id, "stale_sess");
        assert!(report.deleted);
        assert_eq!(report.removed_records, 1);
        assert_eq!(report.removed_files, 2);
        assert!(report.freed_bytes > text1.len() as u64);
        assert!(!stale_dir.exists());
        assert_eq!(active.list().unwrap().len(), 1);
    }

    #[test]
    fn delete_session_rejects_case_insensitive_active_session_and_preserves_distinct_listings() {
        let root = tempfile::tempdir().unwrap();
        let active = Store::open(root.path(), "default").unwrap();
        let _sibling_case = Store::open(root.path(), "Default").unwrap();
        let other = Store::open(root.path(), "other_sess").unwrap();

        let id = handle();
        let text = "INFO active case guard test\n".repeat(30);
        let res = nikyu_core::compact(
            &text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &id,
            &nikyu_core::Policy::default(),
        );
        active.record(&id, &text, &res).unwrap();

        // Active-session deletion check is ASCII case-insensitive on all platforms.
        for candidate in ["default", "Default", "DEFAULT", "dEfAuLt"] {
            let err = active.delete_session(candidate).unwrap_err();
            assert!(
                err.to_string().contains("active session"),
                "expected active session refusal for {candidate:?}, got: {err}"
            );
        }
        assert!(root.path().join("sessions").join("default").exists());

        // On case-sensitive filesystems, distinct-case sessions stay listed separately
        // and only the exact active session is marked current.
        let sessions = active.list_sessions().unwrap();
        let current_ids: Vec<&str> = sessions
            .iter()
            .filter(|s| s.current)
            .map(|s| s.session_id.as_str())
            .collect();
        assert_eq!(current_ids, vec!["default"]);
        if root.path().join("sessions").join("Default").exists()
            && sessions.iter().any(|s| s.session_id == "Default")
        {
            assert!(
                sessions
                    .iter()
                    .any(|s| s.session_id == "default" && s.current)
            );
            assert!(
                sessions
                    .iter()
                    .any(|s| s.session_id == "Default" && !s.current)
            );
        }

        // prune_all_sessions never removes an empty directory whose name matches the
        // active session ASCII case-insensitively, while still removing unrelated empty ones.
        drop(other);
        let prune = active.prune_all_sessions().unwrap();
        assert_eq!(prune.sessions_removed, 1);
        assert!(!root.path().join("sessions").join("other_sess").exists());
        assert!(root.path().join("sessions").join("default").exists());
    }

    #[test]
    fn stats_all_sessions_aggregates_active_records_readonly_and_skips_expired() {
        let dir = tempfile::tempdir().unwrap();
        let s_alpha = Store::open(dir.path(), "alpha").unwrap();
        let s_beta = Store::open(dir.path(), "beta").unwrap();
        let _s_empty = Store::open(dir.path(), "empty_sess").unwrap();

        let logs_payload = "2026-01-01T00:00:00Z INFO worker event\n".repeat(60);
        let h_a1 = handle();
        let c_a1 = nikyu_core::compact(
            &logs_payload,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_a1,
            &nikyu_core::Policy::default(),
        );
        assert!(c_a1.report.changed);
        s_alpha.record(&h_a1, &logs_payload, &c_a1).unwrap();

        // Expired record in alpha must be skipped.
        let h_a_exp = handle();
        let mut s_alpha_exp = Store::open(dir.path(), "alpha").unwrap();
        s_alpha_exp.ttl = 0;
        let c_a_exp = nikyu_core::compact(
            &logs_payload,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_a_exp,
            &nikyu_core::Policy::default(),
        );
        s_alpha_exp
            .record(&h_a_exp, &logs_payload, &c_a_exp)
            .unwrap();

        // Corrupt metadata in alpha must NOT be quarantined (strictly read-only).
        let corrupt_path = dir
            .path()
            .join("sessions")
            .join("alpha")
            .join(format!("{}.json", handle()));
        fs::write(&corrupt_path, "{broken json").unwrap();

        // Active record with different format in beta.
        let json_payload = format!(
            "{{\n  \"items\": [{}]\n}}\n",
            (0..80)
                .map(|i| format!("  {i}"))
                .collect::<Vec<_>>()
                .join(",\n")
        );
        let h_b1 = handle();
        let c_b1 = nikyu_core::compact(
            &json_payload,
            nikyu_core::Format::Json,
            nikyu_core::Tokenizer::Estimate,
            &h_b1,
            &nikyu_core::Policy::default(),
        );
        assert!(c_b1.report.changed);
        s_beta.record(&h_b1, &json_payload, &c_b1).unwrap();

        // Unchanged raw record in beta.
        let raw_payload = "short raw output\n";
        let h_b2 = handle();
        let c_b2 = nikyu_core::compact(
            raw_payload,
            nikyu_core::Format::Raw,
            nikyu_core::Tokenizer::Estimate,
            &h_b2,
            &nikyu_core::Policy::default(),
        );
        assert!(!c_b2.report.changed);
        s_beta.record(&h_b2, raw_payload, &c_b2).unwrap();

        // Invalid session dir name is ignored.
        fs::create_dir(dir.path().join("sessions").join("bad name!")).unwrap();

        let summary = s_beta.stats_all_sessions().unwrap();
        assert_eq!(summary.sessions_scanned, 3);
        assert_eq!(summary.stats.records, 3);
        assert_eq!(summary.stats.compactions, 2);
        assert_eq!(
            summary.stats.original_bytes,
            c_a1.report.original_bytes + c_b1.report.original_bytes + c_b2.report.original_bytes
        );

        let detailed = s_beta.stats_all_sessions_detailed().unwrap();
        assert_eq!(detailed.sessions_scanned, 3);
        assert_eq!(detailed.stats.records, 3);
        assert_eq!(detailed.stats.compactions, 2);
        assert_eq!(detailed.by_format.len(), 3);
        assert!(
            detailed.by_format[0].saved_tokens >= detailed.by_format[1].saved_tokens
                && detailed.by_format[1].saved_tokens >= detailed.by_format[2].saved_tokens
        );

        // Verify strictly read-only: corrupt file untouched, no quarantine dir created, expired record still present.
        assert!(corrupt_path.exists());
        assert!(
            !dir.path()
                .join("sessions")
                .join("alpha")
                .join("quarantine")
                .exists()
        );
        assert!(
            dir.path()
                .join("sessions")
                .join("alpha")
                .join(format!("{h_a_exp}.json"))
                .exists()
        );
    }

    #[test]
    fn list_all_sessions_filters_sorts_limits_and_stays_strictly_readonly() {
        let dir = tempfile::tempdir().unwrap();
        let s_alpha = Store::open(dir.path(), "alpha").unwrap();
        let s_beta = Store::open(dir.path(), "beta").unwrap();
        let s_empty = Store::open(dir.path(), "gamma").unwrap();
        let _ = &s_empty;

        let h_alpha_logs = handle();
        let logs_text = "INFO alpha log\n".repeat(40);
        let res_alpha = nikyu_core::compact(
            &logs_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_alpha_logs,
            &nikyu_core::Policy::default(),
        );
        s_alpha
            .record(&h_alpha_logs, &logs_text, &res_alpha)
            .unwrap();

        let h_beta_json = handle();
        let json_text = "{\n  \"key\": \"value\",\n  \"items\": [1, 2, 3, 4, 5]\n}\n";
        let res_beta = nikyu_core::compact(
            json_text,
            nikyu_core::Format::Json,
            nikyu_core::Tokenizer::Estimate,
            &h_beta_json,
            &nikyu_core::Policy::default(),
        );
        s_beta.record(&h_beta_json, json_text, &res_beta).unwrap();

        // Add an expired record and a corrupt json file in beta; neither may be pruned or quarantined.
        let h_beta_expired = handle();
        let expired_store = Store::open(dir.path(), "beta")
            .unwrap()
            .with_limits(0, 1024 * 1024);
        let res_exp = nikyu_core::compact(
            &logs_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_beta_expired,
            &nikyu_core::Policy::default(),
        );
        expired_store
            .record(&h_beta_expired, &logs_text, &res_exp)
            .unwrap();

        let set_ts = |session: &str, h: &str, created: u64, expires: u64| {
            let p = dir
                .path()
                .join("sessions")
                .join(session)
                .join(format!("{h}.json"));
            let mut val: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&p).unwrap()).unwrap();
            val["created_at"] = serde_json::json!(created);
            val["expires_at"] = serde_json::json!(expires);
            fs::write(&p, serde_json::to_string(&val).unwrap()).unwrap();
        };
        let far_future = now() + 3600;
        set_ts("alpha", &h_alpha_logs, 200, far_future);
        set_ts("beta", &h_beta_json, 300, far_future);
        set_ts("beta", &h_beta_expired, 100, 1);

        let corrupt_path = dir
            .path()
            .join("sessions")
            .join("beta")
            .join("deadbeefdeadbeefdeadbeefdeadbeef.json");
        fs::write(&corrupt_path, "{not valid json").unwrap();

        let beta_dir = dir.path().join("sessions").join("beta");
        let mut before_beta: Vec<String> = fs::read_dir(&beta_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        before_beta.sort();

        // Active only, all formats
        let active = s_alpha
            .list_all_sessions(&AllSessionsListOptions::default())
            .unwrap();
        assert_eq!(active.sessions_scanned, 3);
        assert_eq!(active.total_matching, 2);
        assert_eq!(active.entries.len(), 2);
        assert_eq!(active.entries[0].session_id, "beta");
        assert_eq!(active.entries[0].entry.handle, h_beta_json);
        assert_eq!(active.entries[1].session_id, "alpha");
        assert_eq!(active.entries[1].entry.handle, h_alpha_logs);

        // Include expired + filter by format=logs
        let logs_all = s_alpha
            .list_all_sessions(&AllSessionsListOptions {
                format: Some(nikyu_core::Format::Logs),
                include_expired: true,
                limit: None,
            })
            .unwrap();
        assert_eq!(logs_all.sessions_scanned, 3);
        assert_eq!(logs_all.total_matching, 2);
        assert_eq!(logs_all.entries[0].session_id, "alpha");
        assert!(!logs_all.entries[0].entry.expired);
        assert_eq!(logs_all.entries[1].session_id, "beta");
        assert!(logs_all.entries[1].entry.expired);

        // Limit = 1 preserves total_matching
        let limited = s_alpha
            .list_all_sessions(&AllSessionsListOptions {
                format: None,
                include_expired: true,
                limit: Some(1),
            })
            .unwrap();
        assert_eq!(limited.total_matching, 3);
        assert_eq!(limited.entries.len(), 1);
        assert_eq!(limited.entries[0].entry.handle, h_beta_json);

        // Strictly read-only: corrupt file untouched, no quarantine, no extra files
        let mut after_beta: Vec<String> = fs::read_dir(&beta_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        after_beta.sort();
        assert_eq!(before_beta, after_beta);
        assert!(corrupt_path.exists());
    }

    #[test]
    fn verify_all_sessions_checks_every_session_readonly_and_attributes_issues() {
        let dir = tempfile::tempdir().unwrap();
        let s_clean = Store::open(dir.path(), "alpha").unwrap();
        let s_bad = Store::open(dir.path(), "beta").unwrap();

        let h_clean = handle();
        let clean_text = "INFO clean line\n".repeat(40);
        let res_clean = nikyu_core::compact(
            &clean_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_clean,
            &nikyu_core::Policy::default(),
        );
        s_clean.record(&h_clean, &clean_text, &res_clean).unwrap();

        let h_bad = handle();
        let bad_text = "WARN original line\n".repeat(40);
        let res_bad = nikyu_core::compact(
            &bad_text,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            &h_bad,
            &nikyu_core::Policy::default(),
        );
        s_bad.record(&h_bad, &bad_text, &res_bad).unwrap();

        let clean_report = s_clean.verify_all_sessions().unwrap();
        assert!(clean_report.ok);
        assert!(clean_report.is_clean());
        assert_eq!(clean_report.sessions_scanned, 2);
        assert_eq!(clean_report.checked_records, 2);
        assert_eq!(clean_report.valid_active, 2);
        assert_eq!(clean_report.valid_expired, 0);
        assert_eq!(clean_report.valid_records, 2);
        assert_eq!(clean_report.corrupt_records, 0);
        assert_eq!(clean_report.orphan_files, 0);
        assert!(clean_report.issues.is_empty());

        let bad_dir = dir.path().join("sessions").join("beta");
        let bad_src = bad_dir.join(format!("{h_bad}.txt"));
        fs::write(&bad_src, "tampered payload\n").unwrap();
        let orphan_handle = "deadbeefdeadbeefdeadbeefdeadbeef";
        let orphan_path = bad_dir.join(format!("{orphan_handle}.txt"));
        fs::write(&orphan_path, "orphan data").unwrap();

        let mut before_beta: Vec<String> = fs::read_dir(&bad_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        before_beta.sort();

        let report = s_clean.verify_all_sessions().unwrap();
        assert!(!report.ok);
        assert!(!report.is_clean());
        assert_eq!(report.sessions_scanned, 2);
        assert_eq!(report.checked_records, 2);
        assert_eq!(report.valid_active, 1);
        assert_eq!(report.valid_records, 1);
        assert_eq!(report.corrupt_records, 1);
        assert_eq!(report.orphan_files, 1);
        assert_eq!(report.issues.len(), 2);
        assert!(report.issues.iter().all(|i| i.session_id == "beta"));
        assert!(report.issues.iter().any(|i| {
            i.kind == VerifyIssueKind::Sha256Mismatch && i.handle.as_deref() == Some(h_bad.as_str())
        }));
        assert!(report.issues.iter().any(|i| {
            i.kind == VerifyIssueKind::OrphanSource && i.handle.as_deref() == Some(orphan_handle)
        }));

        let mut after_beta: Vec<String> = fs::read_dir(&bad_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        after_beta.sort();
        assert_eq!(before_beta, after_beta);
        assert!(bad_src.exists());
        assert!(orphan_path.exists());
    }
    #[test]
    fn info_all_sessions_finds_handle_across_sessions_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let alpha = Store::open(dir.path(), "alpha").unwrap();
        let beta = Store::open(dir.path(), "beta").unwrap();

        let logs = "INFO line\n".repeat(40);
        let h_alpha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let res_a = nikyu_core::compact(
            &logs,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            h_alpha,
            &nikyu_core::Policy::default(),
        );
        alpha.record(h_alpha, &logs, &res_a).unwrap();

        let h_beta = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let res_b = nikyu_core::compact(
            &logs,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            h_beta,
            &nikyu_core::Policy::default(),
        );
        beta.record(h_beta, &logs, &res_b).unwrap();

        // Corrupt file in beta must not be quarantined or touched by read-only lookup.
        let beta_dir = dir.path().join("sessions").join("beta");
        let corrupt = beta_dir.join("cccccccccccccccccccccccccccccccc.json");
        fs::write(&corrupt, b"{broken").unwrap();

        let mut before_beta: Vec<String> = fs::read_dir(&beta_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        before_beta.sort();

        // Own-session lookup succeeds with active session_id.
        let own = alpha.info_all_sessions(h_alpha).unwrap();
        assert_eq!(own.session_id, "alpha");
        assert_eq!(own.info.handle, h_alpha);
        assert_eq!(own.info.status, "active");
        assert_eq!(own.info.source_lines, Some(40));

        // Cross-session lookup from alpha finds beta's handle with full metadata.
        let foreign = alpha.info_all_sessions(h_beta).unwrap();
        assert_eq!(foreign.session_id, "beta");
        assert_eq!(foreign.info.handle, h_beta);
        assert_eq!(foreign.info.status, "active");
        assert_eq!(foreign.info.format, nikyu_core::Format::Logs);
        assert_eq!(foreign.info.source_lines, Some(40));
        assert!(foreign.info.source_present);

        // Missing handle and invalid handle return clean errors.
        let missing = alpha.info_all_sessions("dddddddddddddddddddddddddddddddd");
        assert!(missing.is_err());
        let invalid = alpha.info_all_sessions("not-a-handle");
        assert!(invalid.is_err());

        // Strictly read-only: beta directory untouched (no lock file, no quarantine).
        let mut after_beta: Vec<String> = fs::read_dir(&beta_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        after_beta.sort();
        assert_eq!(before_beta, after_beta);
        assert!(corrupt.exists());
    }
    #[test]
    fn cross_session_content_recovery_and_single_delete_are_strictly_isolated() {
        let root = tempfile::tempdir().unwrap();
        let alpha = Store::open(root.path(), "alpha").unwrap();
        let beta = Store::open(root.path(), "beta").unwrap();

        let original = "INFO needle line\n".repeat(40);
        let h_beta = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let compacted = nikyu_core::compact(
            &original,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            h_beta,
            &nikyu_core::Policy::default(),
        );
        beta.record(h_beta, &original, &compacted).unwrap();

        // Active session alpha cannot read, export, grep, or delete beta's handle.
        assert!(alpha.read(h_beta).is_err());
        let mut buf = Vec::new();
        assert!(alpha.export_to_writer(h_beta, &mut buf).is_err());
        assert!(buf.is_empty());
        assert!(alpha.read_bounded(h_beta, 1024).is_err());
        assert!(alpha.read_head(h_beta, 2, 1024).is_err());
        assert!(alpha.read_tail(h_beta, 2, 1024).is_err());
        assert!(alpha.read_range(h_beta, 1, 2, 1024).is_err());
        assert!(
            alpha
                .grep(h_beta, "needle", nikyu_core::GrepOptions::default())
                .is_err()
        );
        assert!(alpha.delete(h_beta).is_err());

        // Beta's record and archived content remain completely intact.
        assert_eq!(beta.read(h_beta).unwrap(), original);
    }

    #[test]
    fn cross_session_scanners_ignore_invalid_session_names_and_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let alpha = Store::open(root.path(), "alpha").unwrap();
        let beta = Store::open(root.path(), "beta").unwrap();

        let original = "INFO secret payload\n".repeat(40);
        let h_beta = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let compacted = nikyu_core::compact(
            &original,
            nikyu_core::Format::Logs,
            nikyu_core::Tokenizer::Estimate,
            h_beta,
            &nikyu_core::Policy::default(),
        );
        beta.record(h_beta, &original, &compacted).unwrap();

        let sessions_dir = root.path().join("sessions");

        // Directory with invalid session name containing a copied valid record pair.
        let invalid_dir = sessions_dir.join("bad.session");
        fs::create_dir(&invalid_dir).unwrap();
        let fake_handle = "abcdef0123456789abcdef0123456789";
        let beta_json =
            fs::read_to_string(sessions_dir.join("beta").join(format!("{h_beta}.json"))).unwrap();
        let fake_json = beta_json.replace(h_beta, fake_handle);
        fs::write(invalid_dir.join(format!("{fake_handle}.json")), &fake_json).unwrap();
        fs::write(invalid_dir.join(format!("{fake_handle}.txt")), &original).unwrap();

        // External directory linked into sessions/ via symlink (Unix).
        #[cfg(unix)]
        let external = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            let ext_handle = "fedcba9876543210fedcba9876543210";
            let ext_json = beta_json.replace(h_beta, ext_handle);
            fs::write(
                external.path().join(format!("{ext_handle}.json")),
                &ext_json,
            )
            .unwrap();
            fs::write(external.path().join(format!("{ext_handle}.txt")), &original).unwrap();
            std::os::unix::fs::symlink(external.path(), sessions_dir.join("gamma_link")).unwrap();

            // Also place a symlinked .json inside beta to ensure file-level symlinks are never followed.
            std::os::unix::fs::symlink(
                external.path().join(format!("{ext_handle}.json")),
                sessions_dir.join("beta").join(format!("{ext_handle}.json")),
            )
            .unwrap();
        }

        // list_sessions: only alpha and beta.
        let sessions = alpha.list_sessions().unwrap();
        let ids: Vec<&str> = sessions.iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"alpha"));
        assert!(ids.contains(&"beta"));

        // list_all_sessions: only beta's real handle.
        let listed = alpha
            .list_all_sessions(&AllSessionsListOptions {
                include_expired: true,
                ..AllSessionsListOptions::default()
            })
            .unwrap();
        assert_eq!(listed.sessions_scanned, 2);
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].entry.handle, h_beta);

        // info_all_sessions: does not find handles in invalid or symlinked dirs.
        assert!(alpha.info_all_sessions(h_beta).is_ok());
        assert!(alpha.info_all_sessions(fake_handle).is_err());
        #[cfg(unix)]
        assert!(
            alpha
                .info_all_sessions("fedcba9876543210fedcba9876543210")
                .is_err()
        );

        // stats_all_sessions: scans only 2 valid sessions and 1 real record.
        let stats = alpha.stats_all_sessions_detailed().unwrap();
        assert_eq!(stats.sessions_scanned, 2);
        assert_eq!(stats.stats.records, 1);

        // verify_all_sessions: scans only 2 valid sessions.
        let verified = alpha.verify_all_sessions().unwrap();
        assert_eq!(verified.sessions_scanned, 2);

        // prune_all_sessions_dry_run & live: never touches invalid_dir or symlink target.
        let dry = alpha.prune_all_sessions_dry_run().unwrap();
        assert_eq!(dry.sessions_scanned, 2);
        let live = alpha.prune_all_sessions().unwrap();
        assert_eq!(live.sessions_scanned, 2);
        assert!(invalid_dir.join(format!("{fake_handle}.json")).exists());
        #[cfg(unix)]
        assert!(
            external
                .path()
                .join("fedcba9876543210fedcba9876543210.json")
                .exists()
        );

        // delete_session rejects path traversal, separators, empty, invalid names, and active session.
        for bad in ["..", ".", "a/b", "a\\b", "", "bad.session", "alpha"] {
            assert!(
                alpha.delete_session(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
        #[cfg(unix)]
        {
            assert!(alpha.delete_session("gamma_link").is_err());
            // beta currently contains a symlinked .json, so delete_session must refuse it.
            assert!(alpha.delete_session("beta").is_err());
        }
    }
}
