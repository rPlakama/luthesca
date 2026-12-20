//! The [`FormatAdapter`] trait and its error type.
//!
//! Re-exported from [`crate::formats`].

use std::path::Path;

use super::payload::{AcceptCaps, PagePayload, SanitizedChapter};
use super::types::{InspectedWork, RenderPipeline, WorkRecord};
// ---------------------------------------------------------------------------
// Shared payload types.
// ---------------------------------------------------------------------------

/// Result type used by every adapter entry point.
pub type FormatResult<T> = Result<T, FormatError>;

/// Errors surfaced by format adapters.
#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    /// The container/format is not served by the adapter.
    #[error("unsupported format: {0}")]
    Unsupported(String),
    /// The container is recognized but its payload is corrupt/inconsistent.
    #[error("invalid format data: {0}")]
    InvalidData(String),
    /// Underlying filesystem/stream failure.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// A defensive resource cap (entry size, decompression ratio, ...) tripped.
    #[error("format resource limit exceeded: {0}")]
    TooLarge(String),
    /// An archive entry name would escape the archive root (`../`, absolute, NUL).
    #[error("archive entry escapes the archive root: {0}")]
    PathTraversal(String),
    /// A page index outside `0..page_count` was requested.
    #[error("page index {page_idx} out of range (page_count = {page_count})")]
    PageOutOfRange {
        /// Requested 0-based page index.
        page_idx: u32,
        /// Total pages known for the work.
        page_count: u32,
    },
    /// A chapter index outside `1..=chapter_count` was requested.
    #[error("chapter index {chapter_idx} out of range (chapter_count = {chapter_count})")]
    ChapterOutOfRange {
        /// Requested 1-based chapter index.
        chapter_idx: u32,
        /// Total chapters known for the work.
        chapter_count: u32,
    },
    /// The adapter was asked for a pipeline it does not serve.
    ///
    /// Returned by the default [`FormatAdapter::read_page`] /
    /// [`FormatAdapter::read_chapter`] implementations when the opposite
    /// pipeline is requested.
    #[error("adapter {format_id} does not serve {requested} content (pipeline = {actual})")]
    WrongPipeline {
        /// Adapter format id.
        format_id: &'static str,
        /// Requested pipeline.
        requested: RenderPipeline,
        /// Actual adapter pipeline.
        actual: RenderPipeline,
    },
    /// Any other adapter-internal failure, converted at the adapter boundary.
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl FormatError {
    /// Shorthand for [`FormatError::InvalidData`].
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidData(message.into())
    }

    /// Shorthand for [`FormatError::TooLarge`].
    pub fn too_large(message: impl Into<String>) -> Self {
        Self::TooLarge(message.into())
    }
}

// ---------------------------------------------------------------------------
// The adapter trait.
// ---------------------------------------------------------------------------

/// A pluggable container format implementation (InitialIMPL.md §A.1.6).
///
/// Implementations must be safe to call concurrently and must serve any
/// work/page from the [`WorkRecord::fs_path`] alone: no per-scan state. An
/// adapter may keep bounded, container-version keyed parse caches internally
/// (a cache miss must run the exact same parse), but it must never depend on
/// having inspected the work in the same process. The default
/// [`read_page`](FormatAdapter::read_page) /
/// [`read_chapter`](FormatAdapter::read_chapter) bodies return
/// [`FormatError::WrongPipeline`], so fixed-page adapters only implement
/// `inspect` + `read_page` and text adapters only `inspect` + `read_chapter`.
#[async_trait::async_trait]
pub trait FormatAdapter: Send + Sync {
    /// Canonical `works.format` id served by this adapter (`FORMAT_MATRIX`).
    fn format_id(&self) -> &'static str;

    /// Default render pipeline served by this adapter.
    fn pipeline(&self) -> RenderPipeline;

    /// Extract metadata, TOC and the embedded cover from `path`.
    ///
    /// The returned [`InspectedWork::format_id`] and [`InspectedWork::pipeline`]
    /// are authoritative even when they refine the adapter defaults: content
    /// detection can switch pipelines (EPUB fixed-layout reports
    /// `format_id == "epub_fxl"` + [`RenderPipeline::Pages`] from the same
    /// `.epub` extension). Stage 3/catalog code must persist the *returned*
    /// pair, and later content reads must be routed by
    /// [`Registry::get_by_format_id`](crate::formats::Registry::get_by_format_id)
    /// on that persisted id.
    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork>;

    /// Render one page of a [`RenderPipeline::Pages`] work.
    async fn read_page(
        &self,
        _work: &WorkRecord,
        _page_idx: u32,
        _accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        Err(FormatError::WrongPipeline {
            format_id: self.format_id(),
            requested: RenderPipeline::Pages,
            actual: self.pipeline(),
        })
    }

    /// Return one sanitized chapter of a [`RenderPipeline::Text`] work.
    async fn read_chapter(
        &self,
        _work: &WorkRecord,
        _chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        Err(FormatError::WrongPipeline {
            format_id: self.format_id(),
            requested: RenderPipeline::Text,
            actual: self.pipeline(),
        })
    }
}
