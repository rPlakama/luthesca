//! WAL sibling path and size helpers for the fsync batcher.
//!
//! Kept in a submodule so `fsync_batcher.rs` stays below the 800-LOC cap; the
//! async probe runs on Tokio's blocking pool rather than a worker thread.

use std::path::{Path, PathBuf};

/// Path of the `-wal` sibling for a database file.
pub(super) fn wal_path(database: &Path) -> PathBuf {
    let mut raw = database.as_os_str().to_os_string();
    raw.push("-wal");
    PathBuf::from(raw)
}

/// Async size of a database's `-wal` sibling in bytes; an absent WAL is 0 bytes.
pub(super) async fn wal_size_async(database: &Path) -> u64 {
    tokio::fs::metadata(wal_path(database))
        .await
        .map_or(0, |metadata| metadata.len())
}

/// Synchronous WAL size used by unit tests.
#[cfg(test)]
pub(super) fn wal_size(database: &Path) -> u64 {
    std::fs::metadata(wal_path(database)).map_or(0, |metadata| metadata.len())
}
