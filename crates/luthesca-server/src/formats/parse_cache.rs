//! Bounded in-process caches for reader-side container parses.
//!
//! The pre-cache reader path re-parsed the whole container on every request:
//! comic archives listed their central directory (`probe`) for each page and
//! EPUB re-read the book and sanitized every spine item for each chapter. Both
//! adapters now keep the immutable part of that parse here — [`FileCache`] —
//! keyed by the container version ([`FileVersion`]: path + byte size + mtime)
//! captured immediately before parsing.
//!
//! Properties the adapters rely on:
//!
//! * **Version keyed** — a rewrite, a size or mtime change, or a different path
//!   is always a miss, so the cached probe/chapter skeleton can never be served
//!   for changed bytes. A deleted file simply misses (and the miss path reports
//!   the same I/O error it always did).
//! * **Cache-then-verify** — callers re-capture the version after the parse and
//!   only insert when it is unchanged, so a file rewritten mid-parse never seeds
//!   the cache with a half-matching version.
//! * **Bounded** — an entry-count cap and an approximate-byte cap; insertion
//!   evicts least-recently-used entries (reads promote) and the most recently
//!   inserted entry is never evicted, so a single oversized container cannot
//!   thrash the cache empty.
//! * **Shared across `spawn_blocking` workers** — a `parking_lot::Mutex` held
//!   only for the map operation; never across a filesystem parse.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use parking_lot::Mutex;

/// Identity of one on-disk container version: `path + byte size + mtime`.
///
/// `mtime` is stored as nanoseconds since the Unix epoch; a filesystem that
/// cannot report an mtime still keys on path + size (`None`), which is the
/// coarsest safe identity available there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct FileVersion {
    path: PathBuf,
    len: u64,
    modified_nanos: Option<u128>,
}

impl FileVersion {
    /// Capture the current version of `path` (one `stat`).
    ///
    /// # Errors
    ///
    /// Propagates the filesystem error (`NotFound` for a deleted container).
    pub(crate) fn capture(path: &Path) -> std::io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        let modified_nanos = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|elapsed| elapsed.as_nanos());
        Ok(Self {
            path: path.to_path_buf(),
            len: metadata.len(),
            modified_nanos,
        })
    }

    /// Container path this version belongs to.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Human-readable identity used by the cache's debug trace.
    pub(crate) fn describe(&self) -> String {
        let modified = self
            .modified_nanos
            .map_or_else(|| "unknown".to_owned(), |nanos| nanos.to_string());
        format!(
            "{} ({} bytes, mtime_nanos={modified})",
            self.path.display(),
            self.len
        )
    }
}

/// Point-in-time [`FileCache`] counters (tests/diagnostics).
#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CacheStats {
    /// Lookups answered from the cache.
    pub(crate) hits: u64,
    /// Lookups that had to run the parse path.
    pub(crate) misses: u64,
    /// Resident entries.
    pub(crate) entries: usize,
    /// Resident approximate bytes (sum of inserted weights).
    pub(crate) resident_bytes: u64,
}

#[derive(Debug)]
struct Entry<V> {
    value: V,
    bytes: u64,
    used: u64,
}

#[derive(Debug)]
struct CacheInner<V> {
    hits: u64,
    misses: u64,
    tick: u64,
    total_bytes: u64,
    entries: HashMap<FileVersion, Entry<V>>,
}

/// Bounded LRU cache of parsed container state keyed by [`FileVersion`].
///
/// The value type is stored behind the cache's mutex; lookups clone the value,
/// so callers store `Arc<T>` for large parses. The byte figure passed to
/// [`Self::insert`] is the caller's approximate resident size of the value.
#[derive(Debug)]
pub(crate) struct FileCache<V> {
    name: &'static str,
    max_entries: usize,
    max_bytes: u64,
    inner: Mutex<CacheInner<V>>,
}

impl<V: Clone> FileCache<V> {
    /// Create a cache with explicit caps.
    ///
    /// `name` only labels tracing output; `max_entries` must be non-zero and
    /// `max_bytes` bounds the sum of the caller-supplied entry weights.
    pub(crate) fn new(name: &'static str, max_entries: usize, max_bytes: u64) -> Self {
        Self {
            name,
            max_entries: max_entries.max(1),
            max_bytes,
            inner: Mutex::new(CacheInner {
                hits: 0,
                misses: 0,
                tick: 0,
                total_bytes: 0,
                entries: HashMap::new(),
            }),
        }
    }

    /// Look up a version, promoting a hit to most-recently-used.
    pub(crate) fn get(&self, version: &FileVersion) -> Option<V> {
        let mut inner = self.inner.lock();
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        let value = inner.entries.get_mut(version).map(|entry| {
            entry.used = tick;
            entry.value.clone()
        });
        match value {
            Some(value) => {
                inner.hits = inner.hits.saturating_add(1);
                Some(value)
            }
            None => {
                inner.misses = inner.misses.saturating_add(1);
                None
            }
        }
    }

    /// Insert (or replace) the value of `version`, evicting LRU entries over a
    /// cap. Older versions of the same path are dropped: a rewritten container
    /// has a new [`FileVersion`], and keeping the old value can only waste
    /// memory.
    pub(crate) fn insert(&self, version: FileVersion, value: V, bytes: u64) {
        let mut inner = self.inner.lock();
        let path = version.path().to_path_buf();
        let stale: Vec<FileVersion> = inner
            .entries
            .keys()
            .filter(|candidate| candidate.path() == path)
            .cloned()
            .collect();
        for candidate in stale {
            if let Some(entry) = inner.entries.remove(&candidate) {
                inner.total_bytes = inner.total_bytes.saturating_sub(entry.bytes);
            }
        }
        tracing::debug!(
            cache = self.name,
            version = %version.describe(),
            bytes,
            "parse cache insert"
        );
        inner.tick = inner.tick.wrapping_add(1);
        let used = inner.tick;
        inner.total_bytes = inner.total_bytes.saturating_add(bytes);
        inner.entries.insert(version, Entry { value, bytes, used });
        while inner.entries.len() > 1
            && (inner.entries.len() > self.max_entries || inner.total_bytes > self.max_bytes)
        {
            let Some(victim) = inner
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(candidate, _)| candidate.clone())
            else {
                break;
            };
            if let Some(entry) = inner.entries.remove(&victim) {
                inner.total_bytes = inner.total_bytes.saturating_sub(entry.bytes);
            }
        }
    }

    /// Drop one version (used when a cached parse turns out to be unusable).
    pub(crate) fn remove(&self, version: &FileVersion) -> Option<V> {
        let mut inner = self.inner.lock();
        let entry = inner.entries.remove(version)?;
        inner.total_bytes = inner.total_bytes.saturating_sub(entry.bytes);
        Some(entry.value)
    }

    /// Drop every entry.
    #[cfg(test)]
    pub(crate) fn clear(&self) {
        let mut inner = self.inner.lock();
        inner.entries.clear();
        inner.total_bytes = 0;
    }

    /// Current counters.
    #[cfg(test)]
    pub(crate) fn stats(&self) -> CacheStats {
        let inner = self.inner.lock();
        CacheStats {
            hits: inner.hits,
            misses: inner.misses,
            entries: inner.entries.len(),
            resident_bytes: inner.total_bytes,
        }
    }

    /// Resident entries.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner.lock().entries.len()
    }

    /// Resident approximate bytes.
    #[cfg(test)]
    pub(crate) fn resident_bytes(&self) -> u64 {
        self.inner.lock().total_bytes
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use tempfile::TempDir;

    fn version_of(path: &Path) -> FileVersion {
        FileVersion::capture(path).expect("capture fixture version")
    }

    fn fixture(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).expect("write fixture");
        path
    }

    #[test]
    fn version_captures_path_size_and_mtime() {
        let dir = TempDir::new().expect("tempdir");
        let path = fixture(&dir, "a.bin", b"first");
        let first = version_of(&path);
        let second = version_of(&path);
        assert_eq!(first, second, "an unchanged file keeps its version");
        assert_eq!(first.path(), path.as_path());
        assert!(first.describe().contains("5 bytes"));

        std::fs::write(&path, b"rewritten-longer").expect("rewrite");
        let rewritten = version_of(&path);
        assert_ne!(first, rewritten, "a size change invalidates the version");

        std::fs::write(dir.path().join("b.bin"), b"first").expect("second file");
        let other = version_of(&dir.path().join("b.bin"));
        assert_ne!(
            version_of(&path),
            other,
            "the same size/mtime in another path is another version"
        );
    }

    #[test]
    fn miss_then_hit_promotes_and_counts() {
        let dir = TempDir::new().expect("tempdir");
        let path = fixture(&dir, "a.bin", b"first");
        let version = version_of(&path);
        let cache: FileCache<Arc<Vec<u8>>> = FileCache::new("test", 4, 4096);
        assert!(cache.get(&version).is_none());
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().hits, 0);

        let value = Arc::new(vec![1_u8, 2, 3]);
        cache.insert(version.clone(), Arc::clone(&value), 3);
        let hit = cache.get(&version).expect("hit after insert");
        assert_eq!(*hit, *value);
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.misses, stats.entries), (1, 1, 1));
        assert_eq!(stats.resident_bytes, 3);
        assert_eq!(cache.len(), 1);
        cache.clear();
        assert!(cache.get(&version).is_none());
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.resident_bytes(), 0);
    }

    #[test]
    fn entry_cap_evicts_least_recently_used() {
        let dir = TempDir::new().expect("tempdir");
        let cache: FileCache<u64> = FileCache::new("test", 2, 1024);
        let mut versions = Vec::new();
        for index in 0..3_u8 {
            let path = fixture(&dir, &format!("{index}.bin"), &[index]);
            versions.push(version_of(&path));
        }
        cache.insert(versions[0].clone(), 0, 1);
        cache.insert(versions[1].clone(), 1, 1);
        // Promote the oldest entry so entry 2 becomes the LRU victim.
        assert_eq!(cache.get(&versions[0]), Some(0));
        cache.insert(versions[2].clone(), 2, 1);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&versions[0]), Some(0));
        assert_eq!(cache.get(&versions[1]), None, "LRU entry was evicted");
        assert_eq!(cache.get(&versions[2]), Some(2));
    }

    #[test]
    fn byte_cap_evicts_lru_and_keeps_the_newest_entry() {
        let dir = TempDir::new().expect("tempdir");
        let cache: FileCache<u8> = FileCache::new("test", 16, 100);
        let mut versions = Vec::new();
        for index in 0..2_u8 {
            let path = fixture(&dir, &format!("{index}.bin"), &[index]);
            versions.push(version_of(&path));
        }
        cache.insert(versions[0].clone(), 0, 60);
        cache.insert(versions[1].clone(), 1, 60);
        assert_eq!(cache.len(), 1, "byte cap evicts the older entry");
        assert_eq!(cache.get(&versions[0]), None);
        assert_eq!(cache.get(&versions[1]), Some(1));
        assert!(cache.resident_bytes() <= 100);

        // A single entry larger than the whole budget is kept (never thrash to
        // empty), but it is the only entry that survives.
        cache.insert(versions[0].clone(), 0, 4096);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&versions[0]), Some(0));
        assert!(cache.resident_bytes() > 100);
    }

    #[test]
    fn newer_version_of_same_path_replaces_the_old_value() {
        let dir = TempDir::new().expect("tempdir");
        let path = fixture(&dir, "a.bin", b"first");
        let first = version_of(&path);
        let cache: FileCache<&'static str> = FileCache::new("test", 8, 4096);
        cache.insert(first.clone(), "old", 3);
        std::fs::write(&path, b"second-and-longer").expect("rewrite");
        let second = version_of(&path);
        assert_ne!(first, second);
        cache.insert(second.clone(), "new", 3);
        assert_eq!(
            cache.len(),
            1,
            "the stale version of the same path is dropped"
        );
        assert_eq!(cache.get(&first), None);
        assert_eq!(cache.get(&second), Some("new"));
    }

    #[test]
    fn remove_drops_only_the_requested_version() {
        let dir = TempDir::new().expect("tempdir");
        let path = fixture(&dir, "a.bin", b"first");
        let version = version_of(&path);
        let cache: FileCache<u8> = FileCache::new("test", 8, 4096);
        cache.insert(version.clone(), 7, 1);
        assert_eq!(cache.remove(&version), Some(7));
        assert_eq!(cache.remove(&version), None);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.resident_bytes(), 0);
    }

    #[test]
    fn cache_is_shareable_across_blocking_workers() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<FileCache<Arc<Vec<u8>>>>();

        let dir = TempDir::new().expect("tempdir");
        let cache = Arc::new(FileCache::<u64>::new("test", 8, 4096));
        let versions: Vec<FileVersion> = (0..8_u8)
            .map(|index| version_of(&fixture(&dir, &format!("{index}.bin"), &[index])))
            .collect();
        let mut workers = Vec::new();
        for worker in 0..4_u64 {
            let cache = Arc::clone(&cache);
            let versions = versions.clone();
            workers.push(std::thread::spawn(move || {
                for (index, version) in versions.iter().enumerate() {
                    cache.insert(version.clone(), worker + index as u64, 8);
                    let _ = cache.get(version);
                }
            }));
        }
        for worker in workers {
            worker.join().expect("cache worker");
        }
        assert!(cache.len() <= 8);
        assert_eq!(cache.stats().entries, cache.len());
    }

    #[test]
    fn zero_entry_cap_is_clamped_to_one() {
        let dir = TempDir::new().expect("tempdir");
        let cache: FileCache<u8> = FileCache::new("test", 0, 4096);
        let version = version_of(&fixture(&dir, "a.bin", b"x"));
        cache.insert(version.clone(), 1, 1);
        assert_eq!(cache.get(&version), Some(1));
        assert_eq!(cache.len(), 1);
    }

    use std::path::PathBuf;
}
