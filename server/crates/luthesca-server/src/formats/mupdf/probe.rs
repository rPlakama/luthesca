//! Page media-box probing for the MuPDF worker (no pixel rasterization).
//!
//! Kept in its own submodule so `mupdf/mod.rs` stays below the 800-LOC
//! modularity ceiling; the public entry point is
//! [`MupdfAdapter::page_dimensions`].

use std::path::Path;

use super::{FormatResult, MupdfAdapter, Request, Worker, map_mupdf};

impl MupdfAdapter {
    /// Probes page dimensions (PDF points, rounded to whole units) for up to
    /// `page_count` pages without allocating or encoding any pixel buffer.
    ///
    /// Used by the page-manifest builder so PDFs get accurate aspect ratios and
    /// spread detection without rasterizing every page at thumbnail size.
    pub async fn page_dimensions(
        &self,
        path: &Path,
        page_count: u32,
    ) -> FormatResult<Vec<(u32, u32)>> {
        let path = path.to_path_buf();
        self.send_interactive(move |reply| Request::Probe {
            path,
            page_count,
            reply,
        })
        .await
    }
}

impl Worker {
    /// Reads each page's media box (`Page::bounds`) on the dedicated MuPDF
    /// worker thread; `page_count == 0` means all pages.
    pub(super) fn probe_dimensions(
        &mut self,
        path: &Path,
        page_count: u32,
    ) -> FormatResult<Vec<(u32, u32)>> {
        let document = self.document(path)?;
        let actual = u32::try_from(document.page_count().map_err(map_mupdf)?).unwrap_or(0);
        let total = if page_count == 0 {
            actual
        } else {
            page_count.min(actual)
        };
        let mut dims = Vec::with_capacity(usize::try_from(total).unwrap_or(0));
        for idx in 0..total {
            let page = document.load_page(idx as i32).map_err(map_mupdf)?;
            let bounds = page.bounds().map_err(map_mupdf)?;
            let width = bounds.width().max(1.0).round() as u32;
            let height = bounds.height().max(1.0).round() as u32;
            dims.push((width.max(1), height.max(1)));
        }
        Ok(dims)
    }
}
