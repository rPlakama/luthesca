//! Generic-archive media/non-media classifier (Stage 2 content sniffing).
//!
//! `.zip`/`.rar`/`.7z`/`.tar` containers are inspected entry-by-entry for a
//! FictionBook payload (`.fb2.zip` -> text) or sequential raster pages
//! (-> comic archive). Non-media archives are skipped cleanly. Payloads are
//! never extracted here; ZIP reads the central directory, 7z parses its header,
//! tar streams headers and RAR lists entries.
//!
//! Kept out of `fd/mod.rs` to hold the repository's <800 LOC per-file ceiling.

use std::ffi::OsStr;
use std::io::Read as _;
use std::path::Path;

use crate::formats::{
    FormatError, format_id_for_extension, is_raster_image_extension, natural_cmp,
};
use crate::scanner::{ScanError, ScanResult};

/// Max entries inspected per generic archive before classification gives up.
pub const MAX_ARCHIVE_ENTRIES: usize = 100_000;

/// Min raster entries that turn a generic archive into a comic archive.
///
/// InitialIMPL.md §A.1.6: "if they contain `>= 1` sequential raster images
/// (plus optional `ComicInfo.xml`), they index as comic archives".
pub const MIN_COMIC_PAGES: usize = 1;

/// Bytes read from the head of a file to sniff its container magic.
const MAX_MAGIC_PROBE_BYTES: usize = 512;
// ---------------------------------------------------------------------------

/// Generic archive container detected by magic (with extension fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveContainer {
    /// ZIP (`PK\x03\x04`, `.zip/.cbz/.epub`).
    Zip,
    /// RAR (`Rar!\x1a\x07`, `.rar/.cbr`).
    Rar,
    /// 7-Zip (`7z\xbc\xaf\x27\x1c`, `.7z/.cb7`).
    SevenZip,
    /// POSIX tar (`ustar` at offset 257, `.tar/.cbt`).
    Tar,
}

impl ArchiveContainer {
    /// Detect a container from the canonical comic-archive extension.
    #[must_use]
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "zip" | "cbz" => Some(Self::Zip),
            "rar" | "cbr" => Some(Self::Rar),
            "7z" | "cb7" => Some(Self::SevenZip),
            "tar" | "cbt" => Some(Self::Tar),
            _ => None,
        }
    }

    /// Detect a container from the first bytes of a file.
    #[must_use]
    pub fn from_magic(probe: &[u8]) -> Option<Self> {
        if probe.starts_with(b"PK\x03\x04")
            || probe.starts_with(b"PK\x05\x06")
            || probe.starts_with(b"PK\x07\x08")
        {
            return Some(Self::Zip);
        }
        if probe.starts_with(b"Rar!\x1a\x07") {
            return Some(Self::Rar);
        }
        if probe.starts_with(b"7z\xbc\xaf\x27\x1c") {
            return Some(Self::SevenZip);
        }
        if probe.len() > 262 && &probe[257..262] == b"ustar" {
            return Some(Self::Tar);
        }
        None
    }

    /// Default `works.format` id for this container (before content inspection).
    #[must_use]
    pub const fn format_id(self) -> &'static str {
        match self {
            Self::Zip => "cbz",
            Self::Rar => "cbr",
            Self::SevenZip => "cb7",
            Self::Tar => "cbt",
        }
    }
}

/// Content classification of a generic archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveClassification {
    /// Sequential raster entries (+ optional `ComicInfo.xml`): a comic archive.
    Comic {
        /// Concrete `works.format` id (`cbz`/`cbr`/`cb7`/`cbt`).
        format_id: &'static str,
        /// Raster entry names, naturally sorted.
        pages: Vec<String>,
        /// Whether a `ComicInfo.xml` metadata entry is present.
        comic_info: bool,
    },
    /// Contains a FictionBook payload (`.fb2.zip`): index as reflowable text.
    FictionBook {
        /// Always `"fb2"`.
        format_id: &'static str,
        /// Inner `.fb2` entry name.
        entry: String,
    },
    /// No media entries; skip cleanly without polluting the catalog.
    NonMedia {
        /// Why the archive was skipped (for logs/admin diagnostics).
        reason: String,
    },
}

impl ArchiveClassification {
    /// Concrete `works.format` id when the archive is media.
    #[must_use]
    pub fn format_id(&self) -> Option<&'static str> {
        match self {
            Self::Comic { format_id, .. } | Self::FictionBook { format_id, .. } => Some(format_id),
            Self::NonMedia { .. } => None,
        }
    }
}

/// Classification of one discovered file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileClassification {
    /// Comic archive with its raster page entries.
    ComicArchive {
        /// Concrete `works.format` id.
        format_id: &'static str,
        /// Raster page entry names, naturally sorted.
        pages: Vec<String>,
        /// Whether `ComicInfo.xml` is present.
        comic_info: bool,
    },
    /// `.fb2.zip`-style archive carrying a FictionBook payload.
    FictionBook {
        /// Always `"fb2"`.
        format_id: &'static str,
        /// Inner `.fb2` entry name.
        entry: String,
    },
    /// Single-file document served by the format adapters as a work.
    Document {
        /// Concrete `works.format` id (`pdf`, `epub`, `txt`, ...).
        format_id: &'static str,
    },
    /// Loose raster image: candidate page for parent-directory `img_dir` grouping.
    RasterImage,
    /// Not a media work: skip without polluting the catalog.
    NonMedia {
        /// Why the file was skipped.
        reason: String,
    },
}

impl FileClassification {
    /// Concrete `works.format` id when the file is a work (not a loose page).
    #[must_use]
    pub fn format_id(&self) -> Option<&'static str> {
        match self {
            Self::ComicArchive { format_id, .. }
            | Self::FictionBook { format_id, .. }
            | Self::Document { format_id } => Some(format_id),
            Self::RasterImage | Self::NonMedia { .. } => None,
        }
    }

    /// Whether this file becomes a catalogued work (loose images are grouped later).
    #[must_use]
    pub fn is_work(&self) -> bool {
        !matches!(self, Self::RasterImage | Self::NonMedia { .. })
    }
}

impl From<ArchiveClassification> for FileClassification {
    fn from(classification: ArchiveClassification) -> Self {
        match classification {
            ArchiveClassification::Comic {
                format_id,
                pages,
                comic_info,
            } => Self::ComicArchive {
                format_id,
                pages,
                comic_info,
            },
            ArchiveClassification::FictionBook { format_id, entry } => {
                Self::FictionBook { format_id, entry }
            }
            ArchiveClassification::NonMedia { reason } => Self::NonMedia { reason },
        }
    }
}

/// Classify a discovered file by magic/extension (Stage 2).
///
/// Generic `.zip/.rar/.7z/.tar` containers are inspected entry-by-entry (never
/// extracted): a `.fb2` payload wins (text), then >= [`MIN_COMIC_PAGES`] raster
/// entries become a comic archive, otherwise the archive is non-media. Other
/// extensions map through the static format matrix; loose raster images are
/// reported as [`FileClassification::RasterImage`] for later `img_dir` grouping.
pub fn classify_file(path: &Path) -> ScanResult<FileClassification> {
    let Some(extension) = path.extension().and_then(OsStr::to_str) else {
        return Ok(FileClassification::NonMedia {
            reason: "missing file extension".to_owned(),
        });
    };
    let extension = extension.to_ascii_lowercase();
    if ArchiveContainer::from_extension(&extension).is_some() {
        return Ok(classify_archive(path)?.into());
    }
    if is_raster_image_extension(&extension) {
        return Ok(FileClassification::RasterImage);
    }
    match format_id_for_extension(&extension) {
        Some(format_id) => Ok(FileClassification::Document { format_id }),
        None => Ok(FileClassification::NonMedia {
            reason: format!("unsupported extension .{extension}"),
        }),
    }
}

/// Classify a generic archive (comic, `.fb2.zip`, or non-media).
///
/// Uses container magic first (a `.zip` full of 7z data is read as 7z) and the
/// extension as fallback. Never extracts payloads: ZIP reads only the central
/// directory, 7z only parses its header, tar streams headers, RAR lists entries.
pub fn classify_archive(path: &Path) -> ScanResult<ArchiveClassification> {
    let Some(container) = sniff_archive_container(path)? else {
        return Ok(ArchiveClassification::NonMedia {
            reason: "unrecognized archive container".to_owned(),
        });
    };
    let entries = list_archive_entries(path, container)?;
    let mut pages: Vec<String> = Vec::new();
    let mut fb2_entry: Option<String> = None;
    let mut comic_info = false;
    let mut total = 0usize;
    for raw_name in entries {
        total += 1;
        let raw = raw_name.replace('\\', "/");
        // Reject Zip-Slip names before normalization trims the leading slash.
        if is_unsafe_entry_name(&raw) {
            return Ok(ArchiveClassification::NonMedia {
                reason: format!("unsafe archive entry name {raw_name:?} rejected"),
            });
        }
        let name = normalize_entry_name(&raw);
        if name.is_empty() || is_ignored_archive_entry(&name) {
            continue;
        }
        if name.eq_ignore_ascii_case("comicinfo.xml") {
            comic_info = true;
            continue;
        }
        match Path::new(&name)
            .extension()
            .and_then(OsStr::to_str)
            .map(str::to_ascii_lowercase)
        {
            Some(extension) if extension == "fb2" => {
                if fb2_entry.is_none() {
                    fb2_entry = Some(name);
                }
            }
            Some(extension) if is_raster_image_extension(&extension) => pages.push(name),
            _ => {}
        }
    }
    if container == ArchiveContainer::Zip
        && let Some(entry) = fb2_entry
    {
        return Ok(ArchiveClassification::FictionBook {
            format_id: "fb2",
            entry,
        });
    }
    if pages.len() >= MIN_COMIC_PAGES {
        pages.sort_by(|a, b| natural_cmp(a, b));
        return Ok(ArchiveClassification::Comic {
            format_id: container.format_id(),
            pages,
            comic_info,
        });
    }
    Ok(ArchiveClassification::NonMedia {
        reason: format!("no comic pages or FB2 payload in {total} archive entr(ies)"),
    })
}

/// Sniff the archive container via magic with extension fallback.
fn sniff_archive_container(path: &Path) -> ScanResult<Option<ArchiveContainer>> {
    let mut file =
        std::fs::File::open(path).map_err(|source| archive_error(path, FormatError::Io(source)))?;
    let mut probe = [0u8; MAX_MAGIC_PROBE_BYTES];
    let read = file
        .read(&mut probe)
        .map_err(|source| archive_error(path, FormatError::Io(source)))?;
    if let Some(container) = ArchiveContainer::from_magic(&probe[..read]) {
        return Ok(Some(container));
    }
    Ok(path
        .extension()
        .and_then(OsStr::to_str)
        .and_then(ArchiveContainer::from_extension))
}

fn list_archive_entries(path: &Path, container: ArchiveContainer) -> ScanResult<Vec<String>> {
    match container {
        ArchiveContainer::Zip => list_zip_entries(path),
        ArchiveContainer::Tar => list_tar_entries(path),
        ArchiveContainer::Rar => list_rar_entries(path),
        ArchiveContainer::SevenZip => list_seven_zip_entries(path),
    }
}

fn list_zip_entries(path: &Path) -> ScanResult<Vec<String>> {
    let file =
        std::fs::File::open(path).map_err(|source| archive_error(path, FormatError::Io(source)))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| archive_invalid(path, error))?;
    let mut names = Vec::new();
    for index in 0..archive.len().min(MAX_ARCHIVE_ENTRIES) {
        let entry = archive
            .by_index_raw(index)
            .map_err(|error| archive_invalid(path, error))?;
        if entry.is_dir() {
            continue;
        }
        names.push(String::from_utf8_lossy(entry.name_raw()).into_owned());
    }
    Ok(names)
}

fn list_tar_entries(path: &Path) -> ScanResult<Vec<String>> {
    let file =
        std::fs::File::open(path).map_err(|source| archive_error(path, FormatError::Io(source)))?;
    let mut archive = tar::Archive::new(file);
    let entries = archive
        .entries()
        .map_err(|error| archive_invalid(path, error))?;
    let mut names = Vec::new();
    for entry in entries {
        if names.len() >= MAX_ARCHIVE_ENTRIES {
            break;
        }
        let entry = entry.map_err(|error| archive_invalid(path, error))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let entry_path = entry.path().map_err(|error| archive_invalid(path, error))?;
        names.push(entry_path.to_string_lossy().into_owned());
    }
    Ok(names)
}

fn list_rar_entries(path: &Path) -> ScanResult<Vec<String>> {
    let mut archive = unrar::Archive::new(path)
        .open_for_listing()
        .map_err(|error| archive_invalid(path, error))?;
    let mut names = Vec::new();
    loop {
        if names.len() >= MAX_ARCHIVE_ENTRIES {
            break;
        }
        let header = archive
            .read_header()
            .map_err(|error| archive_invalid(path, error))?;
        let Some(header) = header else {
            break;
        };
        let is_directory = header.entry().is_directory();
        let name = header.entry().filename.to_string_lossy().into_owned();
        archive = header
            .skip()
            .map_err(|error| archive_invalid(path, error))?;
        if !is_directory {
            names.push(name);
        }
    }
    Ok(names)
}

fn list_seven_zip_entries(path: &Path) -> ScanResult<Vec<String>> {
    let archive =
        sevenz_rust2::Archive::open(path).map_err(|error| archive_invalid(path, error))?;
    let mut names = Vec::new();
    for entry in archive.files.iter().take(MAX_ARCHIVE_ENTRIES) {
        if !entry.is_directory() {
            names.push(entry.name().to_owned());
        }
    }
    Ok(names)
}

/// Normalize an archive entry name to forward slashes, trimming a leading `./`.
fn normalize_entry_name(name: &str) -> String {
    let name = name.replace('\\', "/");
    let name = name.trim_start_matches("./");
    name.trim_start_matches('/').to_owned()
}

/// Junk entries never treated as pages/metadata: directories, macOS resource
/// forks, hidden dotfiles and empty names.
fn is_ignored_archive_entry(name: &str) -> bool {
    if name.is_empty() || name.ends_with('/') || name.starts_with("__MACOSX/") {
        return true;
    }
    match name.rsplit('/').next() {
        Some(base) => base.starts_with('.') || base.is_empty(),
        None => true,
    }
}

/// Reject Zip-Slip style entry names (`..`, absolute paths, NUL) during
/// classification as defence in depth; adapters re-check on extraction.
fn is_unsafe_entry_name(name: &str) -> bool {
    name.contains('\0')
        || name.starts_with('/')
        || name.split('/').any(|component| component == "..")
}

fn archive_error(path: &Path, source: FormatError) -> ScanError {
    ScanError::ArchiveInspect {
        path: path.to_path_buf(),
        source,
    }
}

fn archive_invalid(path: &Path, error: impl std::fmt::Display) -> ScanError {
    archive_error(path, FormatError::InvalidData(error.to_string()))
}
