//! Archive listing/validation backends (`zip`, `libunrar`, `sevenz-rust2`, `tar`).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use super::{
    ArchiveKind, ArchiveProbe, MAX_MAGIC_PROBE_BYTES, MAX_META_ENTRY_BYTES, check_entry_limits,
    is_comic_info_name, map_unrar_error, parse_comic_info, validate_entry_name,
};
use crate::formats::images::read_stream_capped;
use crate::formats::{FormatError, FormatResult};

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
        if entry.is_dir() {
            continue;
        }
        let (uncompressed, compressed) = (entry.size(), entry.compressed_size());
        check_entry_limits(&name, uncompressed, compressed)?;
        if is_comic_info_name(&name) {
            let bytes = read_stream_capped(&mut entry, MAX_META_ENTRY_BYTES, path)?;
            probe.comic_info = Some(parse_comic_info(&bytes));
        }
        probe.note(name, index, uncompressed, compressed);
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
        if header.is_directory() {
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
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let size = entry.header().size().map_err(FormatError::Io)?;
        check_entry_limits(&name, size, size)?;
        if is_comic_info_name(&name) {
            let bytes = read_stream_capped(&mut entry, MAX_META_ENTRY_BYTES, path)?;
            probe.comic_info = Some(parse_comic_info(&bytes));
        }
        probe.note(name, index, size, size);
    }
    probe.finish()?;
    Ok(probe)
}
