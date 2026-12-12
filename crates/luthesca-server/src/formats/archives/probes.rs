//! Archive listing/validation backends (`zip`, `libunrar`, `sevenz-rust2`, `tar`).

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use super::{
    ArchiveKind, ArchiveProbe, ComicInfo, EntryCompression, MAX_MAGIC_PROBE_BYTES,
    MAX_META_ENTRY_BYTES, MAX_PAGE_ENTRY_BYTES, check_entry_limits, is_comic_info_name,
    map_unrar_error, parse_comic_info, validate_entry_name,
};
use crate::formats::images::read_stream_capped;
use crate::formats::{FormatError, FormatResult};

/// Maximum archive entries examined by one scan-time RAR extras pass.
///
/// Solid RARs decompress sequentially, so the pass stops as soon as the
/// ComicInfo/cover targets have been read; this is the hard entry-count guard
/// for pathological archives whose targets are missing.
pub(crate) const RAR_EXTRAS_MAX_ENTRIES: usize = 4096;
/// Wall-clock guard for one scan-time RAR extras pass.
///
/// The reference collection's 85 CBRs finish their cover pass in a few
/// milliseconds each; a pathological/solid archive that would exceed this
/// budget is simply left without a scan-time cover (the page pipeline can
/// still serve pages later).
pub(crate) const RAR_EXTRAS_TIME_BUDGET: Duration = Duration::from_secs(5);

/// Bytes extracted from a RAR archive in the optional scan-time extras pass.
#[derive(Debug, Default)]
pub(crate) struct RarExtras {
    /// Parsed root `ComicInfo.xml`, when present.
    pub(crate) comic_info: Option<ComicInfo>,
    /// First raster page payload (scan-time cover candidate).
    pub(crate) cover: Option<Vec<u8>>,
}

/// Opens a RAR archive and reads only the `ComicInfo.xml` and first-page
/// entries selected by name, skipping everything else.
///
/// Used at scan time for the two things the cheap listing pass cannot provide:
/// the embedded ComicInfo metadata and the first-page cover. Both the declared
/// per-entry caps ([`MAX_PAGE_ENTRY_BYTES`] / [`MAX_META_ENTRY_BYTES`]) and the
/// entry/time guards apply; the caller treats any error as "no extras" so a
/// malformed CBR can never fail the scan.
pub(crate) fn extract_rar_extras(
    path: &Path,
    cover_name: Option<&str>,
    comic_info_name: Option<&str>,
) -> FormatResult<RarExtras> {
    let mut extras = RarExtras::default();
    if cover_name.is_none() && comic_info_name.is_none() {
        return Ok(extras);
    }
    let mut archive = unrar::Archive::new(path)
        .open_for_processing()
        .map_err(map_unrar_error)?;
    let started = Instant::now();
    let mut seen = 0usize;
    while let Some(headers) = archive.read_header().map_err(map_unrar_error)? {
        let header = headers.entry();
        let name = header.filename.to_string_lossy().into_owned();
        seen += 1;
        let want_cover = extras.cover.is_none()
            && header.is_file()
            && cover_name.is_some_and(|target| target == name);
        let want_info = extras.comic_info.is_none()
            && header.is_file()
            && comic_info_name.is_some_and(|target| target == name);
        if want_cover || want_info {
            let declared = header.unpacked_size;
            let cap = if want_cover {
                MAX_PAGE_ENTRY_BYTES
            } else {
                MAX_META_ENTRY_BYTES
            };
            if declared > cap {
                return Err(FormatError::too_large(format!(
                    "rar entry {name} declares {declared} bytes above the {cap} byte cap"
                )));
            }
            let (bytes, rest) = headers.read().map_err(map_unrar_error)?;
            archive = rest;
            if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > cap {
                return Err(FormatError::too_large(format!(
                    "rar entry {name} expanded above the {cap} byte cap"
                )));
            }
            if want_info {
                extras.comic_info = Some(parse_comic_info(&bytes));
            } else {
                extras.cover = Some(bytes);
            }
        } else {
            archive = headers.skip().map_err(map_unrar_error)?;
        }
        let satisfied =
            extras.cover.is_some() && (comic_info_name.is_none() || extras.comic_info.is_some());
        if satisfied || seen >= RAR_EXTRAS_MAX_ENTRIES || started.elapsed() > RAR_EXTRAS_TIME_BUDGET
        {
            break;
        }
    }
    Ok(extras)
}

/// Opens a 7z archive and streams only the selected `ComicInfo.xml` and
/// first-page entries, stopping as soon as both are collected or the scan-time
/// entry/time guard triggers (`B9`).
pub(crate) fn extract_sevenz_extras(
    path: &Path,
    cover_name: Option<&str>,
    comic_info_name: Option<&str>,
) -> FormatResult<RarExtras> {
    let mut extras = RarExtras::default();
    if cover_name.is_none() && comic_info_name.is_none() {
        return Ok(extras);
    }
    let mut reader = sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty())
        .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
    let started = Instant::now();
    let mut seen = 0usize;
    let mut failure: Option<FormatError> = None;
    let _ = reader.for_each_entries(|entry, data| {
        seen += 1;
        let name = entry.name();
        let want_cover = extras.cover.is_none()
            && !entry.is_directory()
            && cover_name.is_some_and(|target| target == name);
        let want_info = extras.comic_info.is_none()
            && !entry.is_directory()
            && comic_info_name.is_some_and(|target| target == name);
        if want_cover || want_info {
            let cap = if want_cover {
                MAX_PAGE_ENTRY_BYTES
            } else {
                MAX_META_ENTRY_BYTES
            };
            match read_stream_capped(data, cap, path) {
                Ok(bytes) => {
                    if want_info {
                        extras.comic_info = Some(parse_comic_info(&bytes));
                    } else {
                        extras.cover = Some(bytes);
                    }
                }
                Err(error) => {
                    failure = Some(error);
                    return Ok(false);
                }
            }
        }
        let satisfied = (cover_name.is_none() || extras.cover.is_some())
            && (comic_info_name.is_none() || extras.comic_info.is_some());
        if satisfied || seen >= RAR_EXTRAS_MAX_ENTRIES || started.elapsed() > RAR_EXTRAS_TIME_BUDGET
        {
            return Ok(false);
        }
        Ok(true)
    });
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(extras)
}

/// Returns `true` for macOS AppleDouble (`._*`), `__MACOSX/` forks, or hidden
/// dotfiles that must never be indexed as comic pages or metadata (`B6`).
fn is_ignored_archive_entry(name: &str) -> bool {
    let normalized = name.replace('\\', "/");
    let mut last = "";
    for segment in normalized.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment.eq_ignore_ascii_case("__MACOSX") {
            return true;
        }
        last = segment;
    }
    last.starts_with('.')
}

// ---------------------------------------------------------------------------
// Listing.
// ---------------------------------------------------------------------------

/// List and validate an archive without decompressing its pages.
///
/// The backend is chosen by container magic first (the scanner classifies
/// generic archives by content, so `works.format` may say `cbr` for a
/// `.zip`-named file), with the extension as fallback.
pub fn probe(path: &Path) -> FormatResult<ArchiveProbe> {
    match detect_kind(path)? {
        ArchiveKind::Zip => probe_zip(path),
        ArchiveKind::Rar => probe_rar(path),
        ArchiveKind::SevenZ => probe_sevenz(path),
        ArchiveKind::Tar => probe_tar(path),
    }
}

fn detect_kind(path: &Path) -> FormatResult<ArchiveKind> {
    let mut file = File::open(path).map_err(FormatError::Io)?;
    let mut head = [0u8; MAX_MAGIC_PROBE_BYTES];
    let read = file.read(&mut head).map_err(FormatError::Io)?;
    if let Some(kind) = ArchiveKind::from_magic(&head[..read]) {
        return Ok(kind);
    }
    ArchiveKind::from_path(path).ok_or_else(|| {
        FormatError::Unsupported(format!("unknown archive kind: {}", path.display()))
    })
}

fn probe_zip(path: &Path) -> FormatResult<ArchiveProbe> {
    let file = File::open(path).map_err(FormatError::Io)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
    let mut probe = ArchiveProbe::new(ArchiveKind::Zip);
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        validate_entry_name(&name)?;
        if entry.is_dir() || is_ignored_archive_entry(&name) {
            continue;
        }
        let (uncompressed, compressed) = (entry.size(), entry.compressed_size());
        check_entry_limits(&name, uncompressed, compressed)?;
        let data_start = entry.data_start().unwrap_or(0);
        let compression = match entry.compression() {
            zip::CompressionMethod::Stored => EntryCompression::Stored,
            zip::CompressionMethod::Deflated => EntryCompression::Deflated,
            _ => EntryCompression::Other,
        };
        if is_comic_info_name(&name) {
            let bytes = read_stream_capped(&mut entry, MAX_META_ENTRY_BYTES, path)?;
            probe.comic_info = Some(parse_comic_info(&bytes));
        }
        probe.note_at(
            name,
            index,
            uncompressed,
            compressed,
            data_start,
            compression,
        );
    }
    probe.finish()?;
    Ok(probe)
}

fn probe_rar(path: &Path) -> FormatResult<ArchiveProbe> {
    let listing = unrar::Archive::new(path)
        .open_for_listing()
        .map_err(map_unrar_error)?;
    let mut probe = ArchiveProbe::new(ArchiveKind::Rar);
    for (index, header) in listing.enumerate() {
        let header = header.map_err(map_unrar_error)?;
        let name = header.filename.to_string_lossy().into_owned();
        validate_entry_name(&name)?;
        if header.is_directory() || is_ignored_archive_entry(&name) {
            continue;
        }
        let size = header.unpacked_size;
        check_entry_limits(&name, size, size)?;
        probe.note(name, index, size, size);
    }
    probe.finish()?;
    Ok(probe)
}

fn probe_sevenz(path: &Path) -> FormatResult<ArchiveProbe> {
    let archive = sevenz_rust2::Archive::open(path)
        .map_err(|error| FormatError::invalid(format!("{}: {error}", path.display())))?;
    let mut probe = ArchiveProbe::new(ArchiveKind::SevenZ);
    for (index, entry) in archive.files.iter().enumerate() {
        if entry.is_directory() {
            continue;
        }
        let name = entry.name.clone();
        validate_entry_name(&name)?;
        if is_ignored_archive_entry(&name) {
            continue;
        }
        check_entry_limits(&name, entry.size(), entry.compressed_size)?;
        probe.note(name, index, entry.size(), entry.compressed_size);
    }
    probe.finish()?;
    Ok(probe)
}

fn probe_tar(path: &Path) -> FormatResult<ArchiveProbe> {
    let file = File::open(path).map_err(FormatError::Io)?;
    let mut archive = tar::Archive::new(file);
    let mut probe = ArchiveProbe::new(ArchiveKind::Tar);
    for (index, entry) in archive.entries().map_err(FormatError::Io)?.enumerate() {
        let mut entry = entry.map_err(FormatError::Io)?;
        let name = entry
            .path()
            .map_err(FormatError::Io)?
            .to_string_lossy()
            .into_owned();
        validate_entry_name(&name)?;
        if entry.header().entry_type().is_dir() || is_ignored_archive_entry(&name) {
            continue;
        }
        let size = entry.header().size().map_err(FormatError::Io)?;
        check_entry_limits(&name, size, size)?;
        let data_start = entry.raw_file_position();
        if is_comic_info_name(&name) {
            let bytes = read_stream_capped(&mut entry, MAX_META_ENTRY_BYTES, path)?;
            probe.comic_info = Some(parse_comic_info(&bytes));
        }
        probe.note_at(
            name,
            index,
            size,
            size,
            data_start,
            EntryCompression::Stored,
        );
    }
    probe.finish()?;
    Ok(probe)
}
