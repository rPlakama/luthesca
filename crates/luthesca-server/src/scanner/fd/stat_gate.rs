//! Stage 1/2 safety primitives: the `(inode, size, mtime_ns)` fast-stat gate,
//! the symlink-escape containment check and the empty-root abort guard.
//!
//! Kept out of `fd/mod.rs` to hold the repository's <800 LOC per-file ceiling.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::scanner::{ScanError, ScanResult};
// ---------------------------------------------------------------------------

/// Root baseline for the empty-root abort guard.
///
/// `root` is the canonical root path as persisted in `library_roots.paths_json`
/// and `existing_works` is the number of catalogued works under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootBaseline {
    /// Canonical library root path.
    pub root: PathBuf,
    /// Catalogued works currently associated with that root.
    pub existing_works: u64,
}

// ---------------------------------------------------------------------------
// Fast-stat gate.
// ---------------------------------------------------------------------------

/// Immutable file identity used by the Stage 2 fast-stat gate.
///
/// Mirrors the `works.(fs_inode, fs_size, fs_mtime_ns)` triple: when all three
/// match the catalogued row, opening/decompressing the file is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileFingerprint {
    /// `stat(2).st_ino`.
    pub inode: u64,
    /// `stat(2).st_size` in bytes.
    pub size: u64,
    /// `stat(2).st_mtime` as nanoseconds since the Unix epoch.
    pub mtime_ns: i64,
}

impl FileFingerprint {
    /// Build a fingerprint from an existing `Metadata` (no extra syscall).
    #[must_use]
    pub fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        Self {
            inode: metadata.ino(),
            size: metadata.size(),
            mtime_ns: metadata
                .mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(metadata.mtime_nsec()),
        }
    }

    /// `stat(2)` a path and build its fingerprint (follows symlinks).
    pub fn from_path(path: &Path) -> std::io::Result<Self> {
        std::fs::metadata(path).map(|metadata| Self::from_metadata(&metadata))
    }
}

/// Compact `fs_path -> FileFingerprint` map loaded from `library.db`.
#[derive(Debug, Clone, Default)]
pub struct StatGate {
    fingerprints: HashMap<PathBuf, FileFingerprint>,
}

impl StatGate {
    /// Create an empty gate (first scan: nothing is skipped).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert one known catalogued file.
    pub fn insert(&mut self, path: impl Into<PathBuf>, fingerprint: FileFingerprint) {
        self.fingerprints.insert(path.into(), fingerprint);
    }

    /// Look up the known fingerprint of a catalogued path.
    #[must_use]
    pub fn get(&self, path: &Path) -> Option<&FileFingerprint> {
        self.fingerprints.get(path)
    }

    /// Whether `path` is catalogued with exactly this `(inode, size, mtime_ns)`.
    #[must_use]
    pub fn is_unchanged(&self, path: &Path, fingerprint: &FileFingerprint) -> bool {
        self.fingerprints.get(path) == Some(fingerprint)
    }

    /// Number of known files.
    #[must_use]
    pub fn len(&self) -> usize {
        self.fingerprints.len()
    }

    /// Whether the gate is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fingerprints.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Symlink-escape containment check (T3).
// ---------------------------------------------------------------------------

/// Canonicalize `path` and require it to stay inside `canonical_root`.
///
/// Returns the canonical path to open (never the symlinked one). Rejects
/// `..`/absolute-symlink escapes that would let a link inside the library root
/// read `/etc/shadow` or similar.
pub fn ensure_within_root(canonical_root: &Path, path: &Path) -> ScanResult<PathBuf> {
    let canonical = std::fs::canonicalize(path).map_err(|source| ScanError::Stat {
        path: path.to_path_buf(),
        source,
    })?;
    if !canonical.starts_with(canonical_root) {
        return Err(ScanError::SymlinkEscape {
            path: path.to_path_buf(),
            root: canonical_root.to_path_buf(),
        });
    }
    Ok(canonical)
}

// ---------------------------------------------------------------------------
// Empty-root abort guard (Stage 1 safety).
// ---------------------------------------------------------------------------

/// Verdict for one root after discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootVerdict {
    /// Root is healthy (or has never been populated): pruning may proceed.
    Healthy,
    /// Root returned no entries but holds catalogued works: skip pruning it.
    EmptyButCatalogued {
        /// Works currently catalogued under the root.
        existing_works: u64,
    },
}

/// Protects a previously populated root that suddenly scans empty (unmounted
/// NFS/SMB share, unplugged external drive) from having its catalog pruned.
///
/// Mirrors `scanner.empty_root_abort_guard` + Stage 1 of InitialIMPL.md §A.1.6.
#[derive(Debug, Clone)]
pub struct EmptyRootGuard {
    enabled: bool,
    baselines: HashMap<PathBuf, u64>,
}

impl EmptyRootGuard {
    /// Build a guard from per-root catalogued-work baselines (canonical paths).
    #[must_use]
    pub fn new(enabled: bool, baselines: impl IntoIterator<Item = RootBaseline>) -> Self {
        Self {
            enabled,
            baselines: baselines
                .into_iter()
                .map(|baseline| (baseline.root, baseline.existing_works))
                .collect(),
        }
    }

    /// Decide whether pruning is safe for `canonical_root` after `discovered` entries.
    #[must_use]
    pub fn verdict(&self, canonical_root: &Path, discovered: u64) -> RootVerdict {
        if !self.enabled || discovered > 0 {
            return RootVerdict::Healthy;
        }
        match self.baselines.get(canonical_root) {
            Some(existing_works) if *existing_works > 0 => RootVerdict::EmptyButCatalogued {
                existing_works: *existing_works,
            },
            _ => RootVerdict::Healthy,
        }
    }
}

/// A root whose prune was aborted by [`EmptyRootGuard`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbortedRoot {
    /// Canonical root path.
    pub root: PathBuf,
    /// Catalogued works that would have been pruned.
    pub existing_works: u64,
}
