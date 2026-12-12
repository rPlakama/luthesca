//! Streaming unpack of solid RAR/7z archives into the hot cache.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;

use super::cache::{PinGuard, cache_key};
use super::{
    ArchiveEntryInfo, ArchiveKind, HotUnpackCache, MAX_PAGE_ENTRY_BYTES, MAX_TOTAL_UNCOMPRESSED,
    PAGE_DIR, STREAM_CHUNK, map_unrar_error, page_file_name,
};
use crate::formats::{FormatError, FormatResult};

static UNPACK_LOCKS: LazyLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn ensure_unpacked<'a>(
    path: &Path,
    kind: ArchiveKind,
    pages: &[ArchiveEntryInfo],
    cache: &'a HotUnpackCache,
) -> FormatResult<(PathBuf, PinGuard<'a>)> {
    let key = cache_key(path)?;
    if let Some(directory) = cache.cached(&key) {
        let pin = cache.pin(&key);
        if directory.join(super::CACHE_MARKER).is_file() {
            return Ok((directory, pin));
        }
    }
    let key_lock = {
        let mut map = UNPACK_LOCKS.lock();
        if map.len() > 256 {
            map.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        Arc::clone(
            map.entry(key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    };
    let _flight = key_lock.lock();
    if let Some(directory) = cache.cached(&key) {
        let pin = cache.pin(&key);
        return Ok((directory, pin));
    }
    let staging = cache.begin()?;
    let page_dir = staging.join(PAGE_DIR);
    fs::create_dir_all(&page_dir).map_err(FormatError::Io)?;
    let mut pending: HashMap<String, u32> = pages
        .iter()
        .enumerate()
        .map(|(ordinal, page)| {
            (
                page.name.clone(),
                u32::try_from(ordinal).unwrap_or(u32::MAX),
            )
        })
        .collect();
    let unpacked = unpack_solid(path, kind, &page_dir, &mut pending);
    match unpacked {
        Ok(written) => {
            if !pending.is_empty() {
                cache.abort(&staging);
                return Err(FormatError::invalid(format!(
                    "solid archive unpack missed {} page entries",
                    pending.len()
                )));
            }
            let pin = cache.pin(&key);
            let dir = cache.commit(&key, &staging, written)?;
            Ok((dir, pin))
        }
        Err(error) => {
            cache.abort(&staging);
            Err(error)
        }
    }
}

fn unpack_solid(
    path: &Path,
    kind: ArchiveKind,
    page_dir: &Path,
    pending: &mut HashMap<String, u32>,
) -> FormatResult<u64> {
    let mut written = 0u64;
    match kind {
        ArchiveKind::Rar => {
            let mut archive = unrar::Archive::new(path)
                .open_for_processing()
                .map_err(map_unrar_error)?;
            while let Some(entry) = archive.read_header().map_err(map_unrar_error)? {
                let header = entry.entry();
                let name = header.filename.to_string_lossy().into_owned();
                let is_page = header.is_file() && pending.contains_key(&name);
                let declared = header.unpacked_size;
                if is_page {
                    if declared > MAX_PAGE_ENTRY_BYTES {
                        return Err(FormatError::too_large(format!(
                            "rar entry {name} declares {declared} bytes above the page cap"
                        )));
                    }
                    let (bytes, rest) = entry.read().map_err(map_unrar_error)?;
                    archive = rest;
                    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PAGE_ENTRY_BYTES {
                        return Err(FormatError::too_large(format!(
                            "rar entry {name} expanded above the page cap"
                        )));
                    }
                    write_payload(pending, page_dir, &name, &mut &bytes[..], &mut written)?;
                } else {
                    archive = entry.skip().map_err(map_unrar_error)?;
                }
            }
        }
        ArchiveKind::SevenZ => {
            let mut reader =
                sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty()).map_err(
                    |error| FormatError::invalid(format!("{}: {error}", path.display())),
                )?;
            let mut failure: Option<FormatError> = None;
            let outcome = reader.for_each_entries(|entry, data| {
                if entry.is_directory() {
                    return Ok(true);
                }
                if let Err(error) =
                    write_payload(pending, page_dir, entry.name(), data, &mut written)
                {
                    failure = Some(error);
                    return Err(sevenz_rust2::Error::Other("aborted at page cap".into()));
                }
                Ok(true)
            });
            if let Some(error) = failure {
                return Err(error);
            }
            outcome.map_err(|error| FormatError::invalid(format!("7z extraction: {error}")))?;
        }
        ArchiveKind::Zip | ArchiveKind::Tar => {
            return Err(FormatError::Unsupported("not a solid archive".to_owned()));
        }
    }
    Ok(written)
}

fn write_payload(
    pending: &mut HashMap<String, u32>,
    page_dir: &Path,
    name: &str,
    reader: &mut dyn Read,
    written: &mut u64,
) -> FormatResult<()> {
    let Some(ordinal) = pending.remove(name) else {
        return Ok(());
    };
    let destination = page_dir.join(page_file_name(ordinal));
    *written = written.saturating_add(write_capped(reader, &destination, MAX_PAGE_ENTRY_BYTES)?);
    if *written > MAX_TOTAL_UNCOMPRESSED {
        return Err(FormatError::too_large(
            "archive exceeds the total unpack cap",
        ));
    }
    Ok(())
}

fn write_capped(reader: &mut dyn Read, destination: &Path, limit: u64) -> FormatResult<u64> {
    let mut file = File::create(destination).map_err(FormatError::Io)?;
    let mut buffer = [0u8; STREAM_CHUNK];
    let mut total = 0u64;
    loop {
        let read = reader.read(&mut buffer).map_err(FormatError::Io)?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        if total > limit {
            return Err(FormatError::too_large(format!(
                "archive entry exceeds the {limit} byte cap while extracting"
            )));
        }
        file.write_all(&buffer[..read]).map_err(FormatError::Io)?;
    }
    Ok(total)
}
