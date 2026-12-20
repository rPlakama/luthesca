//! `fd --print0` incremental library scanner (InitialIMPL.md §A.1.6, lines 680-748).
//!
//! Module layout:
//!
//! * [`fd`] — T3.2: root validation + empty-root abort guard, `fd` process
//!   spawning (`close_range` + `SCHED_IDLE` in `pre_exec`), NUL-separated
//!   `OsStr` discovery, `(inode, size, mtime_ns)` fast-stat gate, symlink-escape
//!   canonicalization, generic-archive media/non-media classification and the
//!   per-file [`fd::FileClassification`] used by the catalog writer.
//! * [`covers`] — T3.5: cover extract, 8192 px pre-decode guard, 320 px
//!   thumbnails, Material 3 color seeds (owned by another task; this module
//!   only declares it).
//!
//! # Pipeline
//!
//! 1. **Stage 1 — discovery & root guards.** Validate every configured root
//!    (exists, directory, readable, canonicalizable) and stream `fd` stdout.
//!    `fd` runs without `--follow`; every processed path is canonicalized and
//!    must stay inside its canonical root (T3 symlink-escape rule). Roots that
//!    used to hold works but now return zero entries are surfaced as
//!    [`fd::AbortedRoot`] instead of letting the catalog writer prune them.
//! 2. **Stage 2 — fast-stat gate.** A stat-gate map from `(fs_path, fs_inode,
//!    fs_size, fs_mtime_ns)` skips files whose fingerprint is unchanged, so a
//!    100k-file rescan only decompresses new/changed files.
//! 3. **Stage 3 — bounded extraction / covers** (T3.5, another module).
//! 4. **Stage 4 — batched commit / prune / SSE** (catalog layer; progress
//!    events are shared here through [`ScanProgress`]).
//!
//! The `fd` layer is I/O-bound and intentionally synchronous around file
//! metadata: production callers run [`fd::FdScanner::scan`] from a dedicated
//! blocking task (`tokio::task::spawn_blocking`) or an idle-priority worker.

pub mod covers;
pub mod fallbacks;
pub mod fd;
pub mod series_order;

pub use fd::{
    AbortedRoot, ArchiveClassification, ArchiveContainer, DiscoveredFile, EmptyRootGuard,
    FdScanner, FileClassification, FileFingerprint, RootBaseline, RootVerdict, ScanOptions,
    ScanOutcome, ScanStats, ScannedFile, StatGate, ValidatedRoot, classify_archive, classify_file,
    ensure_within_root, validate_roots,
};

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Result alias for the scanning subsystem.
pub type ScanResult<T> = Result<T, ScanError>;

/// Fatal scanner errors.
///
/// Per-file problems (a corrupt archive, one unreadable file, a symlink escape)
/// are *warnings* collected in [`ScanOutcome::warnings`], never fatal: one bad
/// file must not abort a 100k-file scan or the catalog prune behind it.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// No library roots are configured; discovery cannot run.
    #[error("no library roots are configured")]
    NoRootsConfigured,
    /// A configured root does not exist (missing mount/share).
    #[error("library root {root} does not exist")]
    RootMissing {
        /// Configured root path.
        root: PathBuf,
    },
    /// A configured root exists but is not a directory.
    #[error("library root {root} is not a directory")]
    RootNotDirectory {
        /// Configured root path.
        root: PathBuf,
    },
    /// A configured root cannot be opened for directory listing.
    #[error("library root {root} is unreadable: {source}")]
    RootUnreadable {
        /// Configured root path.
        root: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
    /// A configured root cannot be canonicalized (dangling symlink, permission).
    #[error("failed to canonicalize library root {root}: {source}")]
    RootCanonicalize {
        /// Configured root path.
        root: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
    /// The `fd` binary could not be spawned (missing/not executable).
    #[error("failed to spawn the fd scanner {bin}: {source}")]
    FdSpawn {
        /// Configured `scanner.fd_bin`.
        bin: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
    /// Reading the child's stdout pipe failed.
    #[error("failed to read fd scanner output: {0}")]
    FdRead(std::io::Error),
    /// The blocking `fd` stdout/stderr pump thread could not be started.
    #[error("failed to start the fd stream reader thread: {source}")]
    FdThread {
        /// Underlying thread spawn error.
        source: std::io::Error,
    },
    /// The `fd` process exited with a non-zero status.
    #[error("fd scanner {bin} failed with {status}: {stderr}")]
    FdFailed {
        /// Configured `scanner.fd_bin`.
        bin: PathBuf,
        /// Human-readable exit status.
        status: String,
        /// Captured stderr (bounded, lossily decoded).
        stderr: String,
    },
    /// A discovered path is not under any validated root (`fd` misbehaved).
    #[error("discovered path {path} is outside every configured library root")]
    UnexpectedPath {
        /// Offending path.
        path: PathBuf,
    },
    /// A discovered path canonicalizes outside its library root (symlink attack).
    #[error("path {path} escapes library root {root} through a symlink")]
    SymlinkEscape {
        /// Discovered path.
        path: PathBuf,
        /// Root it was discovered under.
        root: PathBuf,
    },
    /// An archive could not be inspected by the media/non-media classifier.
    #[error("archive {path} could not be inspected: {source}")]
    ArchiveInspect {
        /// Archive path.
        path: PathBuf,
        /// Format-layer error.
        source: crate::formats::FormatError,
    },
    /// A file's metadata could not be read during the stat-gate pass.
    #[error("failed to stat {path}: {source}")]
    Stat {
        /// File path.
        path: PathBuf,
        /// Underlying I/O error.
        source: std::io::Error,
    },
    /// The scan was cancelled cooperatively; partial results must be discarded.
    #[error("scan was cancelled")]
    Cancelled,
}

/// Non-fatal scanning problems, surfaced through SSE and the admin console.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanWarning {
    /// Stable machine-readable warning kind.
    pub code: ScanWarningCode,
    /// Human-readable explanation (never includes file contents).
    pub message: String,
}

impl ScanWarning {
    /// Build a warning event.
    #[must_use]
    pub fn new(code: ScanWarningCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Stable warning codes (used by the admin UI/SSE clients).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanWarningCode {
    /// A previously populated root returned zero entries; pruning was skipped.
    EmptyRootAbort,
    /// A discovered path escaped its root through a symlink and was rejected.
    SymlinkEscape,
    /// A generic archive could not be inspected (corrupt/encrypted/unsupported).
    ArchiveInspect,
    /// A file's metadata changed or disappeared between discovery and stat.
    UnreadableFile,
    /// `fd` itself printed diagnostics on stderr while still exiting 0.
    FdStderr,
}

/// Stages of the incremental scan pipeline (for SSE progress segmentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanStage {
    /// Stage 1: `fd` discovery.
    Discover,
    /// Stage 2: fast-stat gate.
    Stat,
    /// Stage 2b: archive/content classification.
    Classify,
    /// Stage 3: bounded extraction + cover pipeline.
    Extract,
    /// Stage 4: batched commit, prune and search refresh.
    Commit,
}

/// SSE scan progress events (`/api/v1/events`).
///
/// The enum is internally tagged (`{"type": "scan_started", ...}`) so the SSE
/// bridge can forward events verbatim. Paths are lossily UTF-8 encoded for JSON
/// display only; persistence always uses the raw `OsStr`/`PathBuf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScanProgress {
    /// A scan started over `roots` validated library roots.
    ScanStarted {
        /// Number of validated roots in this scan.
        roots: usize,
    },
    /// Progress within one pipeline stage.
    ///
    /// During [`ScanStage::Discover`] the total is not known yet (`fd` streams
    /// matches while it walks): `total` is always `0` and `processed` is the
    /// number of matching files found so far. Later stages report both values,
    /// so the admin HUD can render a determinate `processed/total` bar after
    /// discovery finishes.
    StageProgress {
        /// Pipeline stage.
        stage: ScanStage,
        /// Items processed (or, while discovering, files found) so far.
        processed: u64,
        /// Total items known for the stage (`0` when unbounded).
        total: u64,
    },
    /// `fd` discovery finished; `count` files matched the extension filter.
    FilesDiscovered {
        /// Discovered file count.
        count: u64,
    },
    /// The fast-stat gate skipped `count` unchanged files.
    StatSkipped {
        /// Unchanged file count.
        count: u64,
    },
    /// A populated root returned zero entries and must not be pruned.
    RootEmptyAborted {
        /// Root path (lossy display form).
        root: String,
        /// Works currently catalogued under that root.
        existing_works: u64,
    },
    /// Non-fatal scanner warning.
    Warning {
        /// Stable warning kind.
        code: ScanWarningCode,
        /// Human-readable explanation.
        message: String,
    },
    /// The scan finished successfully.
    ScanCompleted {
        /// Files discovered through `fd`.
        discovered: u64,
        /// Files requiring extraction/indexing.
        changed: u64,
        /// Files skipped by the stat gate.
        unchanged: u64,
        /// New/changed files classified as non-media (skipped cleanly).
        non_media: u64,
        /// Roots protected by the empty-root abort guard.
        aborted_roots: u64,
        /// Wall-clock scan duration.
        duration_ms: u64,
    },
    /// The scan was cancelled.
    ScanCancelled,
    /// The scan failed fatally.
    ScanFailed {
        /// Error summary (no file contents, no secrets).
        message: String,
    },
}

impl ScanProgress {
    /// Convert a [`ScanWarning`] into its progress event.
    #[must_use]
    pub fn warning(warning: &ScanWarning) -> Self {
        Self::Warning {
            code: warning.code,
            message: warning.message.clone(),
        }
    }
}

/// Cheap cooperative cancellation token for background scans.
///
/// Built on a `tokio::sync::watch` channel so waking a blocked discovery loop
/// is race-free. Clones share the same flag.
#[derive(Debug, Clone)]
pub struct ScanCancellation {
    sender: tokio::sync::watch::Sender<bool>,
}

impl ScanCancellation {
    /// Create an un-cancelled token.
    #[must_use]
    pub fn new() -> Self {
        let (sender, _receiver) = tokio::sync::watch::channel(false);
        Self { sender }
    }

    /// Request cancellation; idempotent.
    pub fn cancel(&self) {
        let _ = self.sender.send_replace(true);
    }

    /// Whether cancellation has already been requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.sender.borrow()
    }

    /// Resolve once cancellation is requested (returns immediately if already
    /// cancelled).
    pub async fn cancelled(&self) {
        let mut receiver = self.sender.subscribe();
        if *receiver.borrow() {
            return;
        }
        let _ = receiver.changed().await;
    }
}

impl Default for ScanCancellation {
    fn default() -> Self {
        Self::new()
    }
}
