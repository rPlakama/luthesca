//! Cover cache storage: content-addressed filenames and atomic temp+rename
//! writes, so concurrent readers never observe a half-written cover.
//!
//! The write/rename pattern is ported from `references/musika/src/cache.rs`
//! (`write_atomic`, lines 40-55): the temp file must live in the same directory
//! as its target for `rename(2)` to stay atomic.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::pipeline::{CoverArt, CoverError};

// Cover cache storage (atomic writes)
// ---------------------------------------------------------------------------

/// Makes concurrent writers of the same target use distinct temp files.
static TMP_GEN: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` to `dir/file` atomically: temp file in the same directory,
/// then `rename(2)` over the target. A reader either sees the previous file or
/// the new one, never a partial write.
pub fn write_atomic(dir: &Path, file: &str, bytes: &[u8]) -> Result<PathBuf, CoverError> {
    let final_path = dir.join(file);
    let tmp_path = dir.join(format!(
        "{file}.{}.{}.tmp",
        std::process::id(),
        TMP_GEN.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&tmp_path, bytes)?;
    if let Err(error) = std::fs::rename(&tmp_path, &final_path) {
        // A failed replace must not litter the cache directory.
        _ = std::fs::remove_file(&tmp_path);
        return Err(CoverError::Io(error));
    }
    Ok(final_path)
}

/// The cover cache directories (`<cache>/covers` + `<cache>/covers/thumbs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverStore {
    source_dir: PathBuf,
    thumb_dir: PathBuf,
}

impl CoverStore {
    /// Creates both cache directories (idempotent).
    pub fn new(
        source_dir: impl Into<PathBuf>,
        thumb_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoverError> {
        let source_raw = source_dir.into();
        let thumb_raw = thumb_dir.into();
        std::fs::create_dir_all(&source_raw)?;
        std::fs::create_dir_all(&thumb_raw)?;
        let source_dir = std::fs::canonicalize(&source_raw).unwrap_or(source_raw);
        let thumb_dir = std::fs::canonicalize(&thumb_raw).unwrap_or(thumb_raw);
        Ok(Self {
            source_dir,
            thumb_dir,
        })
    }

    /// Directory holding full-size cover sources.
    pub fn source_dir(&self) -> &Path {
        &self.source_dir
    }

    /// Directory holding 320 px thumbnails.
    pub fn thumb_dir(&self) -> &Path {
        &self.thumb_dir
    }
}

/// A [`CoverArt`] whose two cache files have been written.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredCover {
    /// The processed cover.
    pub art: CoverArt,
    /// Absolute path of the written full-size source.
    pub source_path: PathBuf,
    /// Absolute path of the written thumbnail.
    pub thumb_path: PathBuf,
}

/// Persists both cache files atomically; the thumbnail is written last so a
/// visible thumbnail implies its source exists.
pub fn store_cover(store: &CoverStore, art: CoverArt) -> Result<StoredCover, CoverError> {
    let source_path = write_atomic(
        &store.source_dir,
        &art.source_file_name(),
        &art.source_bytes,
    )?;
    let thumb_path = write_atomic(&store.thumb_dir, &art.thumb_file_name(), &art.thumb_bytes)?;
    Ok(StoredCover {
        art,
        source_path,
        thumb_path,
    })
}

// ---------------------------------------------------------------------------
