//! Byte-accounted LRU cache of unpacked solid archives (512 MiB default).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

use super::CACHE_MARKER;
use crate::formats::{FormatError, FormatResult};

/// Atomic suffix generator for unique unpack staging directories.
static TEMP_GEN: AtomicU64 = AtomicU64::new(0);

/// Byte-accounted LRU cache of unpacked solid archives.
///
/// Layout: `<root>/<key>/pages/<ordinal>.bin` plus a `.complete` marker.
/// Unpacks stage in a unique `.tmp-*` directory and are committed with an
/// atomic rename, so concurrent readers never observe a partial work.
#[derive(Debug)]
pub struct HotUnpackCache {
    root: PathBuf,
    budget: u64,
    inner: Mutex<HotCacheInner>,
}

#[derive(Debug, Default)]
struct HotCacheInner {
    total: u64,
    tick: u64,
    works: HashMap<String, (u64, u64)>,
    pins: HashMap<String, usize>,
}

/// RAII pin guard preventing LRU eviction of an unpacked work while a reader
/// is actively reading pages from it.
#[derive(Debug)]
pub struct PinGuard<'a> {
    cache: &'a HotUnpackCache,
    key: String,
}

impl Drop for PinGuard<'_> {
    fn drop(&mut self) {
        let mut inner = self.cache.inner.lock();
        if let Some(count) = inner.pins.get_mut(&self.key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                let _ = inner.pins.remove(&self.key);
            }
        }
    }
}

impl HotUnpackCache {
    /// Create a cache rooted at `root` with an explicit byte budget.
    pub fn new(root: impl Into<PathBuf>, budget: u64) -> FormatResult<Self> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(FormatError::Io)?;
        Ok(Self {
            root,
            budget,
            inner: Mutex::new(HotCacheInner::default()),
        })
    }

    /// Pins `key` against LRU eviction for the lifetime of the returned guard.
    #[must_use]
    pub fn pin(&self, key: &str) -> PinGuard<'_> {
        let mut inner = self.inner.lock();
        *inner.pins.entry(key.to_owned()).or_insert(0) += 1;
        PinGuard {
            cache: self,
            key: key.to_owned(),
        }
    }

    /// Resolve a complete work directory, promoting it to most-recently-used.
    #[must_use]
    pub fn cached(&self, key: &str) -> Option<PathBuf> {
        let directory = self.work_dir(key);
        if !directory.join(CACHE_MARKER).is_file() {
            return None;
        }
        let mut inner = self.inner.lock();
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        if let Some(entry) = inner.works.get_mut(key) {
            entry.1 = tick;
            return Some(directory);
        }
        let bytes = directory_size(&directory);
        inner.total = inner.total.saturating_add(bytes);
        inner.works.insert(key.to_owned(), (bytes, tick));
        Some(directory)
    }

    /// Create a staging directory for one unpack.
    pub fn begin(&self) -> FormatResult<PathBuf> {
        let suffix = TEMP_GEN.fetch_add(1, Ordering::Relaxed);
        let staging = self
            .root
            .join(format!(".tmp-{}-{suffix}", std::process::id()));
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(FormatError::Io)?;
        Ok(staging)
    }

    /// Delete an abandoned staging directory.
    pub fn abort(&self, staging: &Path) {
        let _ = fs::remove_dir_all(staging);
    }

    /// Commit a complete unpack, evicting least-recently-used works over budget.
    pub fn commit(&self, key: &str, staging: &Path, bytes: u64) -> FormatResult<PathBuf> {
        fs::write(staging.join(CACHE_MARKER), b"").map_err(FormatError::Io)?;
        let directory = self.work_dir(key);
        let mut inner = self.inner.lock();
        if directory.join(CACHE_MARKER).is_file() {
            // Another reader finished the same work first: keep its live
            // directory instead of deleting it under the reader's feet.
            self.abort(staging);
            return Ok(directory);
        }
        if directory.exists() {
            let _ = fs::remove_dir_all(&directory);
        }
        if let Err(error) = fs::rename(staging, &directory) {
            self.abort(staging);
            if directory.join(CACHE_MARKER).is_file() {
                return Ok(directory);
            }
            return Err(FormatError::Io(error));
        }
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        if let Some(previous) = inner.works.insert(key.to_owned(), (bytes, tick)) {
            inner.total = inner.total.saturating_sub(previous.0);
        }
        inner.total = inner.total.saturating_add(bytes);
        while inner.total > self.budget && inner.works.len() > 1 {
            let victim = inner
                .works
                .iter()
                .filter(|(candidate, _)| {
                    candidate.as_str() != key
                        && inner.pins.get(candidate.as_str()).copied().unwrap_or(0) == 0
                })
                .min_by_key(|(_, entry)| entry.1)
                .map(|(candidate, _)| candidate.clone());
            let Some(victim) = victim else { break };
            if let Some(entry) = inner.works.remove(&victim) {
                inner.total = inner.total.saturating_sub(entry.0);
                let _ = fs::remove_dir_all(self.work_dir(&victim));
            }
        }
        Ok(directory)
    }

    /// Bytes currently accounted to resident works.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        self.inner.lock().total
    }

    /// Number of resident works.
    #[must_use]
    pub fn resident_works(&self) -> usize {
        self.inner.lock().works.len()
    }

    /// Whether a work is resident.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.inner.lock().works.contains_key(key)
    }

    fn work_dir(&self, key: &str) -> PathBuf {
        self.root.join(sanitize_key(key))
    }
}

pub(crate) fn sanitize_key(key: &str) -> String {
    let mut safe: String = key
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '-' || *character == '_'
        })
        .take(64)
        .collect();
    if safe.is_empty() {
        safe.push_str("work");
    }
    safe.push('-');
    safe.push_str(&format!("{:016x}", hash_bytes(key.as_bytes())));
    safe
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

pub(crate) fn cache_key(path: &Path) -> FormatResult<String> {
    let metadata = fs::metadata(path).map_err(FormatError::Io)?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0u128, |duration| duration.as_nanos());
    let mut hash = hash_bytes(path.as_os_str().as_encoded_bytes());
    hash ^= metadata.len().rotate_left(17);
    hash = hash.rotate_left(23) ^ (modified as u64);
    Ok(format!("{hash:016x}"))
}

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        total = total.saturating_add(if metadata.is_dir() {
            directory_size(&entry.path())
        } else {
            metadata.len()
        });
    }
    total
}
