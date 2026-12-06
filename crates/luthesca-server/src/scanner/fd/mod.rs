//! Stage 1/2 of the incremental scanner: `fd --print0` discovery, root guards,
//! the `(inode, size, mtime_ns)` stat gate and the generic-archive classifier.
//!
//! # `fd` invocation
//!
//! `fd` 10.x (the version pinned in `flake.nix`) rejects the blueprint's
//! `--hidden=false` spelling (it takes no value) and has no `--sort` flag, so
//! the intent is expressed with the supported equivalents:
//!
//! ```text
//! fd --print0 --type file --no-hidden --no-ignore --no-follow \
//!    -e cbz -e zip ... -e tiff . <canonical_root>...
//! ```
//!
//! * `--no-hidden` is the explicit form of `--hidden=false` (and overrides a
//!   user `~/.config/fd/config` that might enable hidden files).
//! * `--no-ignore` keeps a stray `.gitignore`/`.fdignore` from silently hiding
//!   library files; a catalog scanner must see every media file.
//! * `--no-follow` pins `follow_symlinks: false`, overrides config, and makes
//!   the T3 symlink-escape guard a defence-in-depth check rather than the only
//!   line of defence.
//! * Deterministic ordering is applied in Rust because fd's parallel traversal
//!   order is not stable.
//!
//! stdout is parsed incrementally as NUL-separated bytes with
//! `read_until(b'\0', ...)` and `OsStr::from_bytes`, so spaces, quotes, newlines
//! and non-UTF-8 filenames are preserved exactly. The child is throttled in
//! `pre_exec` (`SCHED_IDLE` + `IOPRIO_CLASS_IDLE`) and every inherited
//! descriptor >= 3 is marked close-on-exec, so the scanner never leaks SQLite /
//! socket descriptors into `fd` and never competes with HTTP handlers.
//!
//! Per-file failures (corrupt archive, vanished file, symlink escape) are
//! accumulated as [`ScanWarning`](crate::scanner::ScanWarning)s; they never
//! abort the scan.
//!
//! # Internal layout (kept under the <800 LOC per-file ceiling)
//!
//! * [`args`] — `fd` argv, throttled spawn, NUL stream, cancellable driver.
//! * [`classify`] — generic-archive media/non-media classification.
//! * [`stat_gate`] — stat fingerprints, symlink containment, empty-root guard.
//! * [`tests`] — discovery/guard/classifier tests.

mod args;
mod classify;
mod stat_gate;

#[cfg(test)]
mod tests;

pub use args::{FD_BASE_ARGS, build_fd_args, stream_nul_paths};
pub use classify::{
    ArchiveClassification, ArchiveContainer, FileClassification, MAX_ARCHIVE_ENTRIES,
    MIN_COMIC_PAGES, classify_archive, classify_file,
};
pub use stat_gate::{
    AbortedRoot, EmptyRootGuard, FileFingerprint, RootBaseline, RootVerdict, StatGate,
    ensure_within_root,
};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use tokio::sync::mpsc::UnboundedSender;

use crate::scanner::{
    ScanCancellation, ScanError, ScanProgress, ScanResult, ScanStage, ScanWarning, ScanWarningCode,
};

use args::discover_paths;
/// Scanner configuration for one incremental scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOptions {
    /// `scanner.fd_bin` (absolute path or bare `fd` resolved via `PATH`).
    pub fd_bin: PathBuf,
    /// Configured library roots (canonicalized by [`validate_roots`]).
    pub roots: Vec<PathBuf>,
    /// Abort pruning for a previously populated root that returns no entries.
    pub empty_root_abort_guard: bool,
    /// Per-root catalogued-work counts used by the guard.
    pub root_baselines: Vec<RootBaseline>,
}

impl ScanOptions {
    /// Create options for `roots` with `fd` resolved from `PATH` and the
    /// empty-root abort guard enabled.
    #[must_use]
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            fd_bin: PathBuf::from("fd"),
            roots: roots.into_iter().collect(),
            empty_root_abort_guard: true,
            root_baselines: Vec::new(),
        }
    }

    /// Override the `fd` binary path.
    #[must_use]
    pub fn with_fd_bin(mut self, fd_bin: impl Into<PathBuf>) -> Self {
        self.fd_bin = fd_bin.into();
        self
    }

    /// Enable/disable the empty-root abort guard.
    #[must_use]
    pub fn with_empty_root_abort_guard(mut self, enabled: bool) -> Self {
        self.empty_root_abort_guard = enabled;
        self
    }

    /// Add a root baseline for the empty-root abort guard.
    #[must_use]
    pub fn with_root_baseline(mut self, root: impl Into<PathBuf>, existing_works: u64) -> Self {
        self.root_baselines.push(RootBaseline {
            root: root.into(),
            existing_works,
        });
        self
    }
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self::new(Vec::<PathBuf>::new())
    }
}

/// A configured root that passed existence/directory/readability/canonicalize checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedRoot {
    /// Root path exactly as configured.
    pub configured: PathBuf,
    /// Canonical absolute root path used for `fd` and containment checks.
    pub canonical: PathBuf,
}

/// Verify every configured root exists, is a readable directory and canonicalizes.
///
/// Duplicate canonical roots are collapsed (the same path configured twice is
/// scanned once). Fails before any process is spawned.
pub fn validate_roots(roots: &[PathBuf]) -> ScanResult<Vec<ValidatedRoot>> {
    if roots.is_empty() {
        return Err(ScanError::NoRootsConfigured);
    }
    let mut validated: Vec<ValidatedRoot> = Vec::with_capacity(roots.len());
    for configured in roots {
        let metadata = match std::fs::metadata(configured) {
            Ok(metadata) => metadata,
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
                return Err(ScanError::RootMissing {
                    root: configured.clone(),
                });
            }
            Err(source) => {
                return Err(ScanError::RootUnreadable {
                    root: configured.clone(),
                    source,
                });
            }
        };
        if !metadata.is_dir() {
            return Err(ScanError::RootNotDirectory {
                root: configured.clone(),
            });
        }
        let canonical =
            std::fs::canonicalize(configured).map_err(|source| ScanError::RootCanonicalize {
                root: configured.clone(),
                source,
            })?;
        let mut entries =
            std::fs::read_dir(&canonical).map_err(|source| ScanError::RootUnreadable {
                root: configured.clone(),
                source,
            })?;
        if let Some(Err(source)) = entries.next() {
            return Err(ScanError::RootUnreadable {
                root: configured.clone(),
                source,
            });
        }
        if validated.iter().any(|root| root.canonical == canonical) {
            continue;
        }
        validated.push(ValidatedRoot {
            configured: configured.clone(),
            canonical,
        });
    }
    Ok(validated)
}

// ---------------------------------------------------------------------------
// Discovery.
// ---------------------------------------------------------------------------

/// One file produced by the `fd` process, attributed to its validated root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFile {
    /// Absolute path as printed by `fd` (NUL-separated, `OsStr`-safe).
    pub path: PathBuf,
    /// Canonical root the path was discovered under.
    pub root: PathBuf,
}

/// Nearest validated root containing `path` (deepest root wins for nested roots).
fn root_for_path(roots: &[ValidatedRoot], path: &Path) -> Option<PathBuf> {
    roots
        .iter()
        .filter(|root| path.starts_with(&root.canonical))
        .max_by_key(|root| root.canonical.as_os_str().len())
        .map(|root| root.canonical.clone())
}

// ---------------------------------------------------------------------------
// The scanner.
// ---------------------------------------------------------------------------

/// Stage 1/2 scanner: root validation, `fd` discovery and the fast-stat gate.
#[derive(Debug, Clone)]
pub struct FdScanner {
    options: ScanOptions,
    guard: EmptyRootGuard,
}

impl FdScanner {
    /// Create a scanner from validated-on-use [`ScanOptions`].
    #[must_use]
    pub fn new(options: ScanOptions) -> Self {
        let guard = EmptyRootGuard::new(
            options.empty_root_abort_guard,
            options.root_baselines.clone(),
        );
        Self { options, guard }
    }

    /// The scanner configuration.
    #[must_use]
    pub fn options(&self) -> &ScanOptions {
        &self.options
    }

    /// Stage 1 only: validate roots and return the discovered files.
    ///
    /// Non-fatal `fd` stderr output is dropped here; call
    /// [`Self::scan`]/[`Self::scan_with_progress`] to collect warnings and the
    /// stat-gate/classification outcome.
    pub async fn discover(
        &self,
        cancellation: Option<&ScanCancellation>,
    ) -> ScanResult<Vec<DiscoveredFile>> {
        let roots = validate_roots(&self.options.roots)?;
        let (files, _warnings) = self.discover_detailed(&roots, cancellation, None).await?;
        Ok(files)
    }

    /// Run Stage 1 + Stage 2 and return the classification outcome.
    ///
    /// `gate` is the previous scan's fingerprint map; unchanged files are
    /// reported in [`ScanOutcome::unchanged`] and never opened. `cancellation`
    /// aborts cooperatively (killing the `fd` child) with
    /// [`ScanError::Cancelled`].
    pub async fn scan(
        &self,
        gate: &StatGate,
        cancellation: Option<&ScanCancellation>,
    ) -> ScanResult<ScanOutcome> {
        self.scan_with_progress(gate, cancellation, None).await
    }

    /// [`Self::scan`] with SSE progress events pushed into `progress`.
    pub async fn scan_with_progress(
        &self,
        gate: &StatGate,
        cancellation: Option<&ScanCancellation>,
        progress: Option<&UnboundedSender<ScanProgress>>,
    ) -> ScanResult<ScanOutcome> {
        let started = Instant::now();
        let roots = validate_roots(&self.options.roots)?;
        emit(progress, ScanProgress::ScanStarted { roots: roots.len() });
        let (files, mut warnings) = self
            .discover_detailed(&roots, cancellation, progress)
            .await?;
        emit(
            progress,
            ScanProgress::FilesDiscovered {
                count: files.len() as u64,
            },
        );

        let mut outcome = ScanOutcome {
            roots,
            ..ScanOutcome::default()
        };
        let mut discovered_per_root: HashMap<PathBuf, u64> = HashMap::new();
        let mut unchanged = Vec::new();
        let mut changed = Vec::new();
        let mut non_media = 0u64;
        let mut raster_images = 0u64;
        let mut archive_errors = 0u64;
        let mut gate_skipped = 0u64;
        let total = files.len() as u64;

        for (index, file) in files.iter().enumerate() {
            if index % 256 == 0 {
                if let Some(cancellation) = cancellation
                    && cancellation.is_cancelled()
                {
                    emit(progress, ScanProgress::ScanCancelled);
                    return Err(ScanError::Cancelled);
                }
                emit(
                    progress,
                    ScanProgress::StageProgress {
                        stage: ScanStage::Stat,
                        processed: index as u64,
                        total,
                    },
                );
            }
            *discovered_per_root.entry(file.root.clone()).or_insert(0) += 1;

            let fingerprint = match FileFingerprint::from_path(&file.path) {
                Ok(fingerprint) => fingerprint,
                Err(source) => {
                    warnings.push(ScanWarning::new(
                        ScanWarningCode::UnreadableFile,
                        format!("failed to stat {}: {source}", file.path.display()),
                    ));
                    continue;
                }
            };
            if gate.is_unchanged(&file.path, &fingerprint) {
                gate_skipped += 1;
                unchanged.push(file.path.clone());
                continue;
            }
            // T3: never open a path that canonicalizes outside its root.
            let canonical = match ensure_within_root(&file.root, &file.path) {
                Ok(path) => path,
                Err(error) => {
                    let warning =
                        ScanWarning::new(ScanWarningCode::SymlinkEscape, error.to_string());
                    emit(progress, ScanProgress::warning(&warning));
                    warnings.push(warning);
                    continue;
                }
            };
            match classify_file(&canonical) {
                Ok(classification) => {
                    if matches!(classification, FileClassification::RasterImage) {
                        raster_images += 1;
                    }
                    if matches!(classification, FileClassification::NonMedia { .. }) {
                        non_media += 1;
                    }
                    changed.push(ScannedFile {
                        path: canonical,
                        root: file.root.clone(),
                        fingerprint,
                        classification,
                    });
                }
                Err(error) => {
                    archive_errors += 1;
                    let warning =
                        ScanWarning::new(ScanWarningCode::ArchiveInspect, error.to_string());
                    emit(progress, ScanProgress::warning(&warning));
                    warnings.push(warning);
                }
            }
            if index % 256 == 0 {
                emit(
                    progress,
                    ScanProgress::StageProgress {
                        stage: ScanStage::Classify,
                        processed: index as u64,
                        total,
                    },
                );
            }
        }

        for root in &outcome.roots {
            let discovered = discovered_per_root
                .get(&root.canonical)
                .copied()
                .unwrap_or(0);
            if let RootVerdict::EmptyButCatalogued { existing_works } =
                self.guard.verdict(&root.canonical, discovered)
            {
                outcome.aborted_roots.push(AbortedRoot {
                    root: root.canonical.clone(),
                    existing_works,
                });
                emit(
                    progress,
                    ScanProgress::RootEmptyAborted {
                        root: root.canonical.display().to_string(),
                        existing_works,
                    },
                );
                let warning = ScanWarning::new(
                    ScanWarningCode::EmptyRootAbort,
                    format!(
                        "root {} returned no entries but {} work(s) are catalogued; prune skipped",
                        root.canonical.display(),
                        existing_works
                    ),
                );
                emit(progress, ScanProgress::warning(&warning));
                warnings.push(warning);
            }
        }

        emit(
            progress,
            ScanProgress::StatSkipped {
                count: gate_skipped,
            },
        );
        let changed_count = changed.len() as u64;
        let unchanged_count = unchanged.len() as u64;
        outcome.stats = ScanStats {
            discovered: total,
            changed: changed_count,
            unchanged: unchanged_count,
            non_media,
            raster_images,
            archive_errors,
        };
        outcome.changed = changed;
        outcome.unchanged = unchanged;
        outcome.warnings = warnings;
        emit(
            progress,
            ScanProgress::ScanCompleted {
                discovered: total,
                changed: changed_count,
                unchanged: unchanged_count,
                non_media,
                aborted_roots: outcome.aborted_roots.len() as u64,
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
        );
        Ok(outcome)
    }

    /// Stage 1 against already-validated roots; also returns `fd` stderr warnings.
    async fn discover_detailed(
        &self,
        roots: &[ValidatedRoot],
        cancellation: Option<&ScanCancellation>,
        progress: Option<&UnboundedSender<ScanProgress>>,
    ) -> ScanResult<(Vec<DiscoveredFile>, Vec<ScanWarning>)> {
        let (discovered, warnings) =
            discover_paths(&self.options.fd_bin, roots, cancellation, progress).await?;
        let mut files = Vec::with_capacity(discovered.len());
        for path in discovered {
            let root = root_for_path(roots, &path)
                .ok_or_else(|| ScanError::UnexpectedPath { path: path.clone() })?;
            files.push(DiscoveredFile { path, root });
        }
        files.sort_by(|a, b| a.root.cmp(&b.root).then_with(|| a.path.cmp(&b.path)));
        files.dedup_by(|a, b| a.path == b.path);
        Ok((files, warnings))
    }
}

/// Push a progress event if a sink is configured; a closed SSE channel is not an
/// error for a background scan.
fn emit(progress: Option<&UnboundedSender<ScanProgress>>, event: ScanProgress) {
    if let Some(sender) = progress {
        let _ = sender.send(event);
    }
}
// ---------------------------------------------------------------------------
// Scan outcome.
// ---------------------------------------------------------------------------

/// One changed/new file with its classification, ready for extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedFile {
    /// Canonical path (symlink-escape checked) to open.
    pub path: PathBuf,
    /// Canonical library root it belongs to.
    pub root: PathBuf,
    /// Stat-gate fingerprint captured during this scan.
    pub fingerprint: FileFingerprint,
    /// Media/non-media classification.
    pub classification: FileClassification,
}

/// Aggregate counters for one scan (SSE/admin diagnostics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// Files produced by `fd` (extension-filtered).
    pub discovered: u64,
    /// Files that need opening/extraction.
    pub changed: u64,
    /// Files skipped by the stat gate.
    pub unchanged: u64,
    /// Changed files classified as non-media.
    pub non_media: u64,
    /// Changed loose raster images (candidates for `img_dir` grouping).
    pub raster_images: u64,
    /// Archives that failed inspection (corrupt/encrypted).
    pub archive_errors: u64,
}

/// Result of one Stage 1 + Stage 2 scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanOutcome {
    /// Validated roots used for the scan.
    pub roots: Vec<ValidatedRoot>,
    /// Changed/new files requiring extraction, canonical-path ordered.
    pub changed: Vec<ScannedFile>,
    /// Catalogued files skipped by the stat gate (still present).
    pub unchanged: Vec<PathBuf>,
    /// Non-fatal warnings (empty-root aborts, escapes, corrupt archives, ...).
    pub warnings: Vec<ScanWarning>,
    /// Roots protected from pruning by the empty-root abort guard.
    pub aborted_roots: Vec<AbortedRoot>,
    /// Aggregate counters.
    pub stats: ScanStats,
}
