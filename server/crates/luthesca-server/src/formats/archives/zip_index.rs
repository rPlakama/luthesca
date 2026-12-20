//! O(1) `pread`-based random access for `.cbz`/`.zip` and `.cbt`/`.tar` pages.
//!
//! Keeps a bounded LRU of open `Arc<File>` descriptors keyed by `(path, mtime, size)`
//! and reads entry payloads directly from recorded byte offsets via
//! `std::os::unix::fs::FileExt::read_exact_at` without re-parsing the ZIP
//! central directory or scanning TAR headers on every page request.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use flate2::read::DeflateDecoder;
use parking_lot::Mutex;

use super::{ArchiveEntryInfo, ArchiveKind, EntryCompression, MAX_PAGE_ENTRY_BYTES};
use crate::formats::images::read_stream_capped;
use crate::formats::{FormatError, FormatResult};

/// Maximum number of open archive file descriptors held in the process LRU.
const MAX_OPEN_ARCHIVES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenKey {
    path: PathBuf,
    mtime_ns: u128,
    size: u64,
}

impl OpenKey {
    fn from_path(path: &Path) -> FormatResult<Self> {
        let meta = fs::metadata(path).map_err(FormatError::Io)?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0u128, |d| d.as_nanos());
        Ok(Self {
            path: path.to_path_buf(),
            mtime_ns,
            size: meta.len(),
        })
    }
}

struct OpenArchiveCache {
    entries: VecDeque<(OpenKey, Arc<File>)>,
}

impl OpenArchiveCache {
    fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(MAX_OPEN_ARCHIVES),
        }
    }

    fn get(&mut self, key: &OpenKey) -> Option<Arc<File>> {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == *key)
            && let Some(item) = self.entries.remove(pos)
        {
            let file = Arc::clone(&item.1);
            self.entries.push_back(item);
            return Some(file);
        }
        None
    }

    fn insert(&mut self, key: OpenKey, file: Arc<File>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            let _ = self.entries.remove(pos);
        } else if self.entries.len() >= MAX_OPEN_ARCHIVES {
            let _ = self.entries.pop_front();
        }
        self.entries.push_back((key, file));
    }
}

static OPEN_ARCHIVES: LazyLock<Mutex<OpenArchiveCache>> =
    LazyLock::new(|| Mutex::new(OpenArchiveCache::new()));

fn open_cached_archive(path: &Path) -> FormatResult<Arc<File>> {
    let key = OpenKey::from_path(path)?;
    if let Some(file) = OPEN_ARCHIVES.lock().get(&key) {
        return Ok(file);
    }
    let file = Arc::new(File::open(path).map_err(FormatError::Io)?);
    OPEN_ARCHIVES.lock().insert(key, Arc::clone(&file));
    Ok(file)
}

/// Reads one archive page in O(1) via `pread` when `data_start > 0`, falling
/// back to `ZipArchive::by_index` only for exotic compression methods.
pub(super) fn read_page_pread(
    path: &Path,
    kind: ArchiveKind,
    page: &ArchiveEntryInfo,
) -> FormatResult<Vec<u8>> {
    if page.data_start == 0 {
        return read_fallback(path, kind, page);
    }
    match (kind, page.compression) {
        (ArchiveKind::Zip | ArchiveKind::Tar, EntryCompression::Stored) => {
            if page.uncompressed > MAX_PAGE_ENTRY_BYTES {
                return Err(FormatError::too_large(format!(
                    "archive entry {} exceeds {MAX_PAGE_ENTRY_BYTES} byte cap",
                    page.name
                )));
            }
            let len = usize::try_from(page.uncompressed)
                .map_err(|_| FormatError::too_large("archive entry size overflow"))?;
            let file = open_cached_archive(path)?;
            let mut buf = vec![0u8; len];
            file.read_exact_at(&mut buf, page.data_start)
                .map_err(FormatError::Io)?;
            Ok(buf)
        }
        (ArchiveKind::Zip, EntryCompression::Deflated) => {
            if page.compressed > MAX_PAGE_ENTRY_BYTES || page.uncompressed > MAX_PAGE_ENTRY_BYTES {
                return Err(FormatError::too_large(format!(
                    "archive entry {} exceeds {MAX_PAGE_ENTRY_BYTES} byte cap",
                    page.name
                )));
            }
            let comp_len = usize::try_from(page.compressed)
                .map_err(|_| FormatError::too_large("compressed entry size overflow"))?;
            let file = open_cached_archive(path)?;
            let mut compressed = vec![0u8; comp_len];
            file.read_exact_at(&mut compressed, page.data_start)
                .map_err(FormatError::Io)?;
            let mut decoder = DeflateDecoder::new(&compressed[..]);
            read_stream_capped(&mut decoder, MAX_PAGE_ENTRY_BYTES, path)
        }
        _ => read_fallback(path, kind, page),
    }
}

fn read_fallback(path: &Path, kind: ArchiveKind, page: &ArchiveEntryInfo) -> FormatResult<Vec<u8>> {
    match kind {
        ArchiveKind::Zip => {
            let file = File::open(path).map_err(FormatError::Io)?;
            let mut archive = zip::ZipArchive::new(file)
                .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
            let mut entry = archive
                .by_index(page.raw_index)
                .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
            read_stream_capped(&mut entry, MAX_PAGE_ENTRY_BYTES, path)
        }
        ArchiveKind::Tar => {
            let file = File::open(path).map_err(FormatError::Io)?;
            let mut archive = tar::Archive::new(file);
            for (index, entry) in archive.entries().map_err(FormatError::Io)?.enumerate() {
                if index != page.raw_index {
                    continue;
                }
                let mut entry = entry.map_err(FormatError::Io)?;
                return read_stream_capped(&mut entry, MAX_PAGE_ENTRY_BYTES, path);
            }
            Err(FormatError::invalid(format!(
                "tar entry {} disappeared between listing and read",
                page.name
            )))
        }
        ArchiveKind::Rar | ArchiveKind::SevenZ => Err(FormatError::Unsupported(
            "solid backend has no random access".to_owned(),
        )),
    }
}
