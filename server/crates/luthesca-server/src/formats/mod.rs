//! Format-adapter contract and registry (`FormatAdapter`, shared payload types).
//!
//! Every supported container is parsed by a pluggable [`FormatAdapter`] into one
//! of two uniform internal pipelines (InitialIMPL.md §A.1.6, lines 698-748):
//!
//! * [`RenderPipeline::Pages`] — fixed-page canvas (comic archives, `img_dir`,
//!   PDF/XPS, DjVu, fixed-layout EPUB).
//! * [`RenderPipeline::Text`] — reflowable sanitized chapters (EPUB, FB2, MOBI,
//!   HTML, TXT, Markdown, DOCX/ODT, RTF).
//!
//! # Ownership and contract stability
//!
//! Task T3.2 owns this module tree (trait, payload types, static format matrix,
//! registry). The concrete adapters live in the sibling leaf modules and are
//! implemented by T3.3 (fixed-page: `archives`, `images`, `mupdf`, `djvu`) and
//! T3.4 (reflowable: `epub`, `fb2`, `mobi`, `markup`, `plain`, `office`, `rtf`).
//! Those tasks implement [`FormatAdapter`] against the re-exported paths
//! (`crate::formats::{FormatAdapter, InspectedWork, ...}`); they must not edit
//! this tree. If a *shared* shape genuinely must change, coordinate with the
//! scanner/server owners first.
//!
//! # Internal layout
//!
//! * [`types`] — pipelines, static [`FORMAT_MATRIX`]/[`SCAN_EXTENSIONS`],
//!   natural sort and the work-metadata records ([`InspectedWork`],
//!   [`WorkRecord`], [`ChapterInfo`], ...).
//! * [`traits`] — [`FormatAdapter`] and [`FormatError`]/[`FormatResult`].
//! * [`payload`] — client capabilities ([`AcceptCaps`]), encoded pages
//!   ([`PagePayload`]) and sanitized chapters ([`SanitizedChapter`]).
//! * [`registry`] — the extension/magic/format-id [`Registry`].
//!
//! Everything is re-exported flat from this module, so adapter code only ever
//! imports `crate::formats::X`.
//!
//! # How a work flows through the system
//!
//! 1. The scanner (`crate::scanner::fd`) discovers a file and classifies the
//!    generic container (`.zip`/`.rar`/`.7z`/`.tar`) into a concrete
//!    `works.format` id from [`FORMAT_MATRIX`].
//! 2. The registration/integration layer looks the adapter up in a [`Registry`]
//!    (by format id, extension or magic) and calls [`FormatAdapter::inspect`] to
//!    produce an [`InspectedWork`].
//! 3. The catalog persists the work; later requests build a [`WorkRecord`] from
//!    the row and call [`FormatAdapter::read_page`] or
//!    [`FormatAdapter::read_chapter`]. Adapters are stateless: they must be able
//!    to serve any work/page from the filesystem path in the record, with no
//!    scan-time state cached inside the adapter.

pub mod archives;
pub mod djvu;
pub mod epub;
pub mod fb2;
pub mod images;
pub mod markup;
pub mod mobi;
pub mod mupdf;
pub mod office;
pub mod plain;
pub mod rtf;

pub(crate) mod parse_cache;
mod payload;
mod registry;
mod traits;
mod types;

#[cfg(test)]
mod tests;

pub use payload::{AcceptCaps, BlockRef, EDGE_BUCKETS, PagePayload, SanitizedChapter, snap_edge};
pub use registry::Registry;
pub use traits::{FormatAdapter, FormatError, FormatResult};
pub use types::{
    ChapterInfo, CoverImage, FORMAT_MATRIX, FormatSpec, InspectedWork, MIME_AVIF, MIME_GIF,
    MIME_JPEG, MIME_JXL, MIME_PNG, MIME_WEBP, RASTER_IMAGE_EXTENSIONS, RenderPipeline,
    SCAN_EXTENSIONS, TocEntry, WorkRecord, clean_filename_title, filename_title_fallback,
    format_id_for_extension, format_spec, is_raster_image_extension, natural_cmp,
    pipeline_for_format_id,
};
