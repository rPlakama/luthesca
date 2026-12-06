//! EPUB 2/3 reflowable adapter plus fixed-layout `epub_fxl` classification.
//!
//! Routing (InitialIMPL.md §A.1.6 text rows): `META-INF/container.xml` →
//! package `.opf` → Dublin Core metadata, manifest, spine, NCX / EPUB3 nav TOC
//! and `cover-image`. `rendition:layout="pre-paginated"` classifies the work as
//! `epub_fxl` (fixed-layout, Pages pipeline) and `inspect` reports that format
//! id + pipeline so the registry/catalog delegate it to the fixed-page canvas;
//! [`EpubAdapter::read_page`] still serves its raster spine pages directly.
//! Everything reflowable is sanitized through [`crate::formats::markup`]
//! (threat T1).
//!
//! The zip helpers ([`open_text_archive`], [`open_pages_archive`],
//! [`entry_names`], [`ReadBudget`]) — and their per-pipeline limits — are
//! re-exported for the FB2 (`.fb2.zip`) and OOXML/ODF (`.docx`/`.odt`) adapters.

use std::path::Path;

mod book;
mod nav;
mod opf;
mod pages;
mod zip;

#[cfg(test)]
mod tests;

pub(crate) use book::parse_epub_book;
pub(crate) use zip::{Archive, ReadBudget, entry_names, open_text_archive};
#[cfg(test)]
pub(crate) use zip::{resolve_path, safe_entry_name};

use opf::open_package;
pub(crate) use opf::resolve_xml_reference;
use pages::{inspect_fixed_layout, read_fixed_layout_page};

use crate::formats::markup;
use crate::formats::{
    AcceptCaps, FormatAdapter, FormatError, FormatResult, InspectedWork, PagePayload,
    RenderPipeline, SanitizedChapter, WorkRecord,
};

/// `works.format` id for reflowable EPUB 2/3.
pub(crate) const FORMAT_EPUB: &str = "epub";
/// `works.format` id for fixed-layout (`pre-paginated`) EPUB.
pub(crate) const FORMAT_EPUB_FXL: &str = "epub_fxl";

/// Reflowable EPUB 2/3 adapter; also classifies and serves fixed-layout EPUBs.
#[derive(Debug, Default, Clone, Copy)]
pub struct EpubAdapter;

#[async_trait::async_trait]
impl FormatAdapter for EpubAdapter {
    fn format_id(&self) -> &'static str {
        FORMAT_EPUB
    }

    fn pipeline(&self) -> RenderPipeline {
        RenderPipeline::Text
    }

    async fn inspect(&self, path: &Path) -> FormatResult<InspectedWork> {
        let owned = path.to_path_buf();
        let fallback = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_string());
        tokio::task::spawn_blocking(move || {
            let (mut zip, mut budget) = open_text_archive(&owned)?;
            let package = open_package(&mut zip, &mut budget)?;
            if package.fixed_layout {
                drop(zip);
                inspect_fixed_layout(&owned, &fallback)
            } else {
                parse_epub_book(&owned).map(|book| book.to_inspected(&fallback))
            }
        })
        .await
        .map_err(|err| FormatError::invalid(format!("EPUB parser task failed: {err}")))?
    }

    async fn read_page(
        &self,
        work: &WorkRecord,
        page_idx: u32,
        accept: &AcceptCaps,
    ) -> FormatResult<PagePayload> {
        if work.pipeline != RenderPipeline::Pages {
            return Err(FormatError::WrongPipeline {
                format_id: self.format_id(),
                requested: RenderPipeline::Pages,
                actual: self.pipeline(),
            });
        }
        let path = work.fs_path.clone();
        let accept = *accept;
        tokio::task::spawn_blocking(move || read_fixed_layout_page(&path, page_idx, &accept))
            .await
            .map_err(|err| FormatError::invalid(format!("EPUB page task failed: {err}")))?
    }

    async fn read_chapter(
        &self,
        work: &WorkRecord,
        chapter_idx: u32,
    ) -> FormatResult<SanitizedChapter> {
        if work.pipeline != RenderPipeline::Text {
            return Err(FormatError::WrongPipeline {
                format_id: self.format_id(),
                requested: RenderPipeline::Text,
                actual: self.pipeline(),
            });
        }
        markup::read_text_chapter(work, chapter_idx, parse_epub_book).await
    }
}
