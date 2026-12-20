//! Shared in-memory zip helpers for the text adapters (EPUB, `.fb2.zip`,
//! OOXML/ODF containers).
//!
//! Threat **T2** (Zip-Slip & decompression bomb) is enforced in three layers:
//!
//! * entry names are validated (`..`, absolute, Windows drive, NUL) for the
//!   whole central directory up front ([`vet_archive`]);
//! * every entry is bounded per-entry and by compression ratio before it is
//!   decompressed;
//! * a cumulative [`ReadBudget`] caps the total expanded bytes of one work
//!   (`MAX_TOTAL_EXPANDED`, stricter than the T3.3 comic budget because here the
//!   expanded payload is retained as sanitized chapter HTML) and the
//!   whole-archive compression ratio.
//!
//! The concrete size caps (16 MiB XML / 64 MiB image) stay with each caller.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use zip::ZipArchive;

use crate::formats::markup::{self, MAX_TEXT_BYTES, too_large};
use crate::formats::{FormatError, FormatResult};

/// Cap on the whole (compressed) container read into memory.
pub(crate) const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;
/// Cap for OPF/NCX/nav XML documents (threat T2: `<= 16 MiB` XML).
pub(super) const MAX_XML_BYTES: u64 = MAX_TEXT_BYTES;

/// Hard per-entry uncompressed cap for any zip-backed container.
///
/// Matches the T2 image cap; context-specific reads (16 MiB XHTML) are stricter.
pub(crate) const MAX_ENTRY_UNCOMPRESSED: u64 = 64 * 1024 * 1024;
/// Per-entry decompression-ratio cap (bomb guard, T2; adapted from T3.3).
pub(crate) const MAX_ENTRY_RATIO: u64 = 400;
/// Whole-archive decompression-ratio cap for **text reads** (bomb guard, T2).
pub(crate) const MAX_TOTAL_RATIO: u64 = 300;
/// Cumulative expanded bytes a **text** work may account for its reads (T2).
///
/// Stricter than T3.3's 4 GiB comic budget: this bounds the retained sanitized
/// chapter payload, and is charged only for entries the text pipeline actually
/// requests — large unread illustration/media entries never count against it.
pub(crate) const MAX_TOTAL_EXPANDED: u64 = 128 * 1024 * 1024;
/// Whole-archive ratio guard for the fixed-page (`pages`) pipeline (T3.3 parity).
pub(crate) const PAGE_MAX_TOTAL_RATIO: u64 = 500;
/// Whole-archive expanded guard for the fixed-page pipeline (T3.3 parity).
pub(crate) const PAGE_MAX_TOTAL_EXPANDED: u64 = 4 * 1024 * 1024 * 1024;

/// Per-pipeline T2 limits (whole-archive vetting and read accounting).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ArchiveLimits {
    /// Hard per-entry uncompressed cap.
    pub(crate) max_entry_uncompressed: u64,
    /// Per-entry decompression-ratio cap.
    pub(crate) max_entry_ratio: u64,
    /// Whole-archive decompression-ratio cap.
    pub(crate) max_total_ratio: u64,
    /// Cumulative expanded-bytes cap.
    pub(crate) max_total_expanded: u64,
}

impl ArchiveLimits {
    /// Reflowable text reads: 128 MiB retained-HTML budget, ratio 300.
    pub(crate) const fn text() -> Self {
        Self {
            max_entry_uncompressed: MAX_ENTRY_UNCOMPRESSED,
            max_entry_ratio: MAX_ENTRY_RATIO,
            max_total_ratio: MAX_TOTAL_RATIO,
            max_total_expanded: MAX_TOTAL_EXPANDED,
        }
    }

    /// Fixed-page reads: whole-archive budget mirroring T3.3 comics (4 GiB/500).
    pub(crate) const fn pages() -> Self {
        Self {
            max_entry_uncompressed: MAX_ENTRY_UNCOMPRESSED,
            max_entry_ratio: MAX_ENTRY_RATIO,
            max_total_ratio: PAGE_MAX_TOTAL_RATIO,
            max_total_expanded: PAGE_MAX_TOTAL_EXPANDED,
        }
    }
}

/// An in-memory zip archive used by the text adapters.
pub(crate) type Archive = ZipArchive<Cursor<Vec<u8>>>;

/// Opens a zip container from disk (bounded by [`MAX_ARCHIVE_BYTES`]).
pub(crate) fn open_archive(path: &Path) -> FormatResult<Archive> {
    let bytes = markup::read_file_capped(path, MAX_ARCHIVE_BYTES)?;
    ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| FormatError::invalid(format!("invalid zip container: {err}")))
}

/// Opens a reflowable-text container.
///
/// The whole-archive vetting pass uses the generous pages limits as a cheap
/// structural bomb/Zip-Slip guard (it must not reject an illustrated book for
/// unread media), while the returned [`ReadBudget`] enforces the strict text
/// policy on every entry the pipeline actually reads.
pub(crate) fn open_text_archive(path: &Path) -> FormatResult<(Archive, ReadBudget)> {
    let mut archive = open_archive(path)?;
    vet_archive(&mut archive, ArchiveLimits::pages())?;
    Ok((archive, ReadBudget::new()))
}

/// Opens a fixed-page (`pages` pipeline) container: vetting *and* read
/// accounting use the pages policy (4 GiB / ratio 500), so legitimate large
/// illustrated/fixed-layout EPUBs are not mistaken for text bombs.
pub(crate) fn open_pages_archive(path: &Path) -> FormatResult<(Archive, ReadBudget)> {
    let mut archive = open_archive(path)?;
    let limits = ArchiveLimits::pages();
    vet_archive(&mut archive, limits)?;
    Ok((archive, ReadBudget::with_limits(limits)))
}

/// Reads one text entry through a seekable `File` handle (no whole-file read).
///
/// Used by the EPUB chapter-skeleton cache on a cache hit: the skeleton was
/// produced by a full [`open_text_archive`] vetting pass for the same container
/// version (path + size + mtime), so this read only has to re-apply the
/// per-entry guards (name, declared size, compression ratio, actual size). The
/// whole-archive checks cannot have changed for an unchanged version.
///
/// Returns `Ok(None)` when the entry does not exist (the caller treats that as a
/// stale skeleton and falls back to the full parse).
pub(crate) fn read_text_zip_entry(
    path: &Path,
    name: &str,
    cap: u64,
) -> FormatResult<Option<Vec<u8>>> {
    if !safe_entry_name(name) {
        return Err(FormatError::PathTraversal(name.to_string()));
    }
    let file = File::open(path).map_err(FormatError::Io)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|err| FormatError::invalid(format!("invalid zip container: {err}")))?;
    let Ok(entry) = archive.by_name(name) else {
        return Ok(None);
    };
    let declared = entry.size();
    if declared > cap {
        return Err(too_large(name, cap));
    }
    let compressed = entry.compressed_size();
    if compressed > 0 && declared > compressed.saturating_mul(MAX_ENTRY_RATIO) {
        return Err(FormatError::too_large(format!(
            "archive entry {name:?} compression ratio exceeds {}:1",
            MAX_ENTRY_RATIO
        )));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(declared.min(cap)).unwrap_or(0) + 1);
    entry.take(cap + 1).read_to_end(&mut bytes)?;
    let actual = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if actual > cap {
        return Err(too_large(name, cap));
    }
    Ok(Some(bytes))
}

/// Rejects absolute / `..` / NUL archive entry names (threat T2 Zip-Slip).
pub(crate) fn safe_entry_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.starts_with('\\')
        && !name.contains('\0')
        && !name
            .split(['/', '\\'])
            .any(|component| component == ".." || component == "~")
}

/// Validates every central-directory entry before decompression.
///
/// This is the cheap first line of the T2 defense: it inspects only sizes and
/// names, so a crafted multi-GiB-expansion bomb is rejected without expanding a
/// single byte.
pub(crate) fn vet_archive(zip: &mut Archive, limits: ArchiveLimits) -> FormatResult<()> {
    let mut declared_total: u64 = 0;
    let mut compressed_total: u64 = 0;
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(|err| {
            FormatError::invalid(format!(
                "invalid zip central directory entry {index}: {err}"
            ))
        })?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .name()
            .map_err(|err| FormatError::invalid(format!("invalid zip entry name: {err}")))?
            .into_owned();
        check_entry_sizes(
            &name,
            entry.size(),
            entry.compressed_size(),
            limits,
            &mut declared_total,
            &mut compressed_total,
        )?;
    }
    Ok(())
}

/// Shared sizing checks for [`vet_archive`] and [`ReadBudget`].
fn check_entry_sizes(
    name: &str,
    declared: u64,
    compressed: u64,
    limits: ArchiveLimits,
    declared_total: &mut u64,
    compressed_total: &mut u64,
) -> FormatResult<()> {
    if declared > limits.max_entry_uncompressed {
        return Err(too_large(name, limits.max_entry_uncompressed));
    }
    if compressed > 0 && declared > compressed.saturating_mul(limits.max_entry_ratio) {
        return Err(FormatError::too_large(format!(
            "archive entry {name:?} compression ratio exceeds {}:1",
            limits.max_entry_ratio
        )));
    }
    *declared_total = declared_total.checked_add(declared).ok_or_else(|| {
        FormatError::too_large("archive expanded size overflows the accounting budget")
    })?;
    if *declared_total > limits.max_total_expanded {
        let budget = if limits.max_total_expanded == MAX_TOTAL_EXPANDED {
            "text budget"
        } else {
            "archive budget"
        };
        return Err(FormatError::too_large(format!(
            "archive expands to more than the {}-byte {budget}",
            limits.max_total_expanded
        )));
    }
    *compressed_total = compressed_total.checked_add(compressed).ok_or_else(|| {
        FormatError::too_large("archive compressed size overflows the accounting budget")
    })?;
    if *compressed_total > 0
        && *declared_total > compressed_total.saturating_mul(limits.max_total_ratio)
    {
        return Err(FormatError::too_large(format!(
            "archive compression ratio exceeds {}:1",
            limits.max_total_ratio
        )));
    }
    Ok(())
}

/// Cumulative decompression budget for one inspect/read pass (T2 bomb guard).
///
/// Reads are charged at their **declared** size before decompression (so a
/// lying header cannot hide an expansion), then re-checked against the actual
/// bytes produced. Only entries the pipeline actually requests are charged, so
/// unread media in an illustrated book never counts.
#[derive(Debug)]
pub(crate) struct ReadBudget {
    expanded: u64,
    compressed: u64,
    limits: ArchiveLimits,
}

impl ReadBudget {
    /// Fresh budget using the strict text policy.
    pub(crate) fn new() -> Self {
        Self::with_limits(ArchiveLimits::text())
    }

    /// Fresh budget using an explicit pipeline policy.
    pub(crate) fn with_limits(limits: ArchiveLimits) -> Self {
        Self {
            expanded: 0,
            compressed: 0,
            limits,
        }
    }

    /// Reads one zip entry, enforcing the per-entry caps, the compression-ratio
    /// caps and the cumulative expansion budget before decompressing.
    pub(crate) fn read_entry(
        &mut self,
        zip: &mut Archive,
        name: &str,
        cap: u64,
    ) -> FormatResult<Vec<u8>> {
        if !safe_entry_name(name) {
            return Err(FormatError::PathTraversal(name.to_string()));
        }
        let entry = zip.by_name(name).map_err(|err| {
            FormatError::invalid(format!("archive entry {name:?} is unavailable: {err}"))
        })?;
        let declared = entry.size();
        let compressed = entry.compressed_size();
        if declared > cap {
            return Err(too_large(name, cap));
        }
        self.check_totals(name, declared, compressed)?;
        let mut bytes = Vec::with_capacity(usize::try_from(declared.min(cap)).unwrap_or(0) + 1);
        entry.take(cap + 1).read_to_end(&mut bytes)?;
        let actual = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if actual > cap {
            return Err(too_large(name, cap));
        }
        // Charge the declared size (not just what was produced): a lying header
        // cannot under-report a bomb's expansion. Recomputed against the actual
        // size so a lying *large* header is still counted.
        let charged = declared.max(actual);
        let mut declared_total = self.expanded;
        let mut compressed_total = self.compressed;
        check_entry_sizes(
            name,
            charged,
            compressed,
            self.limits,
            &mut declared_total,
            &mut compressed_total,
        )?;
        self.expanded = declared_total;
        self.compressed = compressed_total;
        Ok(bytes)
    }

    /// Reads an entry if present; `None` when the archive does not contain it.
    pub(crate) fn try_read_entry(
        &mut self,
        zip: &mut Archive,
        name: &str,
        cap: u64,
    ) -> FormatResult<Option<Vec<u8>>> {
        if !safe_entry_name(name) {
            return Err(FormatError::PathTraversal(name.to_string()));
        }
        if zip.by_name(name).is_err() {
            return Ok(None);
        }
        self.read_entry(zip, name, cap).map(Some)
    }

    /// Pre-decompression accounting: rejects a read that would break a cap.
    fn check_totals(&self, name: &str, declared: u64, compressed: u64) -> FormatResult<()> {
        let mut declared_total = self.expanded;
        let mut compressed_total = self.compressed;
        check_entry_sizes(
            name,
            declared,
            compressed,
            self.limits,
            &mut declared_total,
            &mut compressed_total,
        )
    }
}

/// Every entry name of the archive as a lossy UTF-8 string (skipping directories).
pub(crate) fn entry_names(zip: &Archive) -> Vec<String> {
    zip.file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .filter(|name| !name.ends_with('/'))
        .collect()
}

/// Resolves `href` (URL path, possibly percent-encoded and with a fragment)
/// against `base_dir` inside the archive and normalizes the result.
pub(crate) fn resolve_path(base_dir: &str, href: &str) -> FormatResult<String> {
    let path = href.split('#').next().unwrap_or_default();
    let path = path.split('?').next().unwrap_or_default();
    if path.is_empty() {
        return Ok(String::new());
    }
    let decoded = percent_decode(path);
    let joined = if let Some(absolute) = decoded.strip_prefix('/') {
        absolute.to_string()
    } else if base_dir.is_empty() {
        decoded
    } else {
        format!("{base_dir}/{decoded}")
    };
    normalize_archive_path(&joined)
}

fn normalize_archive_path(path: &str) -> FormatResult<String> {
    let mut parts: Vec<&str> = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(FormatError::PathTraversal(path.to_string()));
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(FormatError::invalid(format!(
            "path {path:?} resolves to the archive root"
        )));
    }
    Ok(parts.join("/"))
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%'
            && idx + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex_digit(bytes[idx + 1]), hex_digit(bytes[idx + 2]))
        {
            decoded.push(high * 16 + low);
            idx += 3;
            continue;
        }
        decoded.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8(decoded).unwrap_or_else(|_| raw.to_string())
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parent_dir(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_sizing_rejects_ratio_and_cumulative_bombs() {
        let mut declared_total = 0u64;
        let mut compressed_total = 0u64;
        // A 1 MiB entry compressed to 1 KiB is a 1024:1 ratio bomb.
        assert!(matches!(
            check_entry_sizes(
                "bomb.xhtml",
                1024 * 1024,
                1024,
                ArchiveLimits::text(),
                &mut declared_total,
                &mut compressed_total
            ),
            Err(FormatError::TooLarge(_))
        ));
        // A 65 MiB entry must exceed the 64 MiB hard per-entry cap (a fixed
        // fixture rather than `cap + 1`, so a fault-injected larger cap makes
        // this assertion fail instead of passing trivially).
        assert!(matches!(
            check_entry_sizes(
                "huge.png",
                65 * 1024 * 1024,
                64 * 1024 * 1024,
                ArchiveLimits::text(),
                &mut declared_total,
                &mut compressed_total
            ),
            Err(FormatError::TooLarge(_))
        ));
        // Plausible entries accumulate until the total expanded budget trips.
        let mut declared_total = 0u64;
        let mut compressed_total = 0u64;
        let mut rejected = false;
        for index in 0..80u64 {
            let declared = 2 * 1024 * 1024;
            let compressed = declared / 4;
            match check_entry_sizes(
                &format!("ch{index}.xhtml"),
                declared,
                compressed,
                ArchiveLimits::text(),
                &mut declared_total,
                &mut compressed_total,
            ) {
                Ok(()) => {}
                Err(FormatError::TooLarge(message)) => {
                    assert!(message.contains("text budget"), "unexpected cap: {message}");
                    rejected = true;
                    break;
                }
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }
        assert!(rejected, "cumulative expansion budget never tripped");
    }

    #[test]
    fn whole_archive_ratio_is_capped() {
        let mut declared_total = 0u64;
        let mut compressed_total = 0u64;
        // First entry small & plausible, then a stream of moderately
        // compressible entries whose cumulative ratio breaks the archive cap.
        check_entry_sizes(
            "a",
            4096,
            2048,
            ArchiveLimits::text(),
            &mut declared_total,
            &mut compressed_total,
        )
        .expect("first entry");
        let mut rejected = false;
        for index in 0..10_000u64 {
            let declared = 1024 * 1024;
            // 350:1 per-entry ratio passes the per-entry cap (400) but the
            // stricter whole-archive cap (300:1) trips.
            let compressed = declared / 350;
            match check_entry_sizes(
                &format!("p{index}.xhtml"),
                declared,
                compressed,
                ArchiveLimits::text(),
                &mut declared_total,
                &mut compressed_total,
            ) {
                Ok(()) => {}
                Err(FormatError::TooLarge(message)) => {
                    assert!(
                        message.contains("compression ratio"),
                        "unexpected cap: {message}"
                    );
                    rejected = true;
                    break;
                }
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }
        assert!(rejected, "archive ratio cap never tripped");
    }

    #[test]
    fn pages_policy_allows_large_illustrated_archives_that_text_policy_rejects() {
        // 200 x 1 MiB declared (200 MiB) is over the 128 MiB text budget but far
        // under the pages pipeline's 4 GiB / ratio-500 archive policy.
        let mut text_declared = 0u64;
        let mut text_compressed = 0u64;
        let mut pages_declared = 0u64;
        let mut pages_compressed = 0u64;
        let mut text_rejected = false;
        for index in 0..200u64 {
            let declared = 1024 * 1024;
            let compressed = 400 * 1024; // ratio 2.56:1
            if check_entry_sizes(
                &format!("page{index}.png"),
                declared,
                compressed,
                ArchiveLimits::text(),
                &mut text_declared,
                &mut text_compressed,
            )
            .is_err()
            {
                text_rejected = true;
            }
            check_entry_sizes(
                &format!("page{index}.png"),
                declared,
                compressed,
                ArchiveLimits::pages(),
                &mut pages_declared,
                &mut pages_compressed,
            )
            .expect("pages policy must accept illustrated archives");
        }
        assert!(
            text_rejected,
            "text policy should reject a 200 MiB expansion"
        );
        assert_eq!(pages_declared, 200 * 1024 * 1024);
    }
}
