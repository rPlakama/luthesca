//! `wasm-bindgen` surface for the reflowable novel engine (`wasm32` only).
//!
//! `web/js/reader_novel.js` drives the reader through two classes:
//!
//! | Export | Purpose |
//! | --- | --- |
//! | `tokenizeNovelChapter(chapterIdx, html)` | deterministic `NovelChapter` token vector |
//! | `NovelEngine` | one chapter's token stream + measured geometry + pagination |
//!
//! `NovelEngine` lifecycle in the browser:
//!
//! 1. `new NovelEngine()`
//! 2. `setMetrics(viewportHeight, viewportWidth, fontPx, lineHeight, measureCh, columns)`
//! 3. `loadChapter(chapterIdx, sanitizedHtml)`
//! 4. render the blocks (`blockHtmlStart`/`blockHtmlEnd` slices)
//! 5. `setMeasuredGeometry(new Float64Array([top0, height0, top1, height1, …]))`
//! 6. `resolve(...)`, `positionAt(...)`, `pageTop(...)`, `search(...)` per interaction
//!
//! Every method clamps hostile numeric input instead of throwing; geometry that
//! does not match the current block count is rejected (`setMeasuredGeometry`
//! returns `false`) so a stale measurement never corrupts the layout.

use wasm_bindgen::JsValue;
use wasm_bindgen::prelude::*;

use web_sys::CanvasRenderingContext2d;

use super::anchor::{Anchor, AnchorClamp, anchor_at, anchor_at_fraction, resolve_anchor};
use super::canvas_pages::{CanvasBookPages, CanvasLayoutConfig, RunStyle};
use super::canvas_render::{
    CanvasHighlight, CanvasPalette, build_font_strings, layout_on_canvas, paint_page,
};
use super::paginate::{
    BlockGeometry, ColumnLayout, FontMetrics, paginate, position_at, scroll_target,
};
use super::search::{DEFAULT_SEARCH_LIMIT, SearchOutcome, search};
use super::tokenizer::{ChapterBlocks, tokenize};

fn set(object: &JsValue, key: &str, value: &JsValue) {
    let _ = js_sys::Reflect::set(object, &JsValue::from_str(key), value);
}

fn object(fields: &[(&str, JsValue)]) -> JsValue {
    let object = js_sys::Object::new();
    for (key, value) in fields {
        set(object.as_ref(), key, value);
    }
    object.into()
}

fn number(value: f64) -> JsValue {
    JsValue::from_f64(if value.is_finite() { value } else { 0.0 })
}

fn unsigned(value: u32) -> JsValue {
    JsValue::from_f64(f64::from(value))
}

fn boolean(value: bool) -> JsValue {
    JsValue::from_bool(value)
}

fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

fn reason(clamp: AnchorClamp) -> &'static str {
    match clamp {
        AnchorClamp::Aligned => "aligned",
        AnchorClamp::BlockMissing => "block-missing",
        AnchorClamp::ContentChanged => "content-changed",
        AnchorClamp::EmptyChapter => "empty-chapter",
    }
}

/// Deterministic block token stream of one sanitized chapter.
#[wasm_bindgen(js_name = "NovelChapter")]
pub struct NovelChapter {
    inner: ChapterBlocks,
}

impl NovelChapter {
    fn new(inner: ChapterBlocks) -> Self {
        Self { inner }
    }
}

#[wasm_bindgen(js_name = "tokenizeNovelChapter")]
#[must_use]
pub fn tokenize_novel_chapter(chapter_idx: u32, html: &str) -> NovelChapter {
    NovelChapter::new(tokenize(chapter_idx, html))
}

#[wasm_bindgen]
impl NovelChapter {
    /// Number of top-level blocks (server `BlockRef` count parity).
    #[wasm_bindgen(getter, js_name = "blockCount")]
    #[must_use]
    pub fn block_count(&self) -> u32 {
        u32::try_from(self.inner.blocks.len()).unwrap_or(u32::MAX)
    }

    /// Chapter index passed to [`tokenize_novel_chapter`].
    #[wasm_bindgen(getter, js_name = "chapterIdx")]
    #[must_use]
    pub fn chapter_idx(&self) -> u32 {
        self.inner.chapter_idx
    }

    /// UTF-8 byte length of the tokenized HTML.
    #[wasm_bindgen(getter, js_name = "htmlLength")]
    #[must_use]
    pub fn html_length(&self) -> u32 {
        self.inner.html_len
    }

    /// Total Unicode scalar count of the chapter plain text.
    #[wasm_bindgen(getter, js_name = "totalChars")]
    #[must_use]
    pub fn total_chars(&self) -> u32 {
        self.inner.total_chars
    }

    /// UTF-8 byte offset of block `index`'s opening tag (server `BlockRef` parity).
    #[wasm_bindgen(js_name = "blockHtmlStart")]
    #[must_use]
    pub fn block_html_start(&self, index: u32) -> u32 {
        self.inner.block(index).map_or(0, |block| block.html_start)
    }

    /// Exclusive UTF-8 byte end of block `index`'s outer HTML span.
    #[wasm_bindgen(js_name = "blockHtmlEnd")]
    #[must_use]
    pub fn block_html_end(&self, index: u32) -> u32 {
        self.inner
            .block(index)
            .map_or(0, |block| block.html_end.min(self.inner.html_len))
    }

    /// Plain text of block `index` (equal to the rendered DOM `textContent`).
    #[wasm_bindgen(js_name = "blockText")]
    #[must_use]
    pub fn block_text(&self, index: u32) -> String {
        self.inner
            .block(index)
            .map_or_else(String::new, |block| block.text.clone())
    }

    /// Lower-case tag name block `index` was derived from (`p`, `h2`, …).
    #[wasm_bindgen(js_name = "blockTag")]
    #[must_use]
    pub fn block_tag(&self, index: u32) -> String {
        self.inner
            .block(index)
            .map_or_else(String::new, |block| block.kind.tag_name().to_owned())
    }

    /// UTF-8 byte length of block `index`'s plain text.
    #[wasm_bindgen(js_name = "blockTextBytes")]
    #[must_use]
    pub fn block_text_bytes(&self, index: u32) -> u32 {
        self.inner.block(index).map_or(0, |block| block.text_bytes)
    }

    /// Unicode scalar count of block `index`'s plain text.
    #[wasm_bindgen(js_name = "blockChars")]
    #[must_use]
    pub fn block_chars(&self, index: u32) -> u32 {
        self.inner.block(index).map_or(0, |block| block.chars)
    }

    /// Chapter character fraction where block `index` starts (`0.0..=1.0`).
    #[wasm_bindgen(js_name = "blockPct")]
    #[must_use]
    pub fn block_pct(&self, index: u32) -> f64 {
        self.inner.block(index).map_or(0.0, |block| block.pct)
    }
}

/// Stateful engine: one chapter token stream at the current geometry.
#[wasm_bindgen(js_name = "NovelEngine")]
pub struct NovelEngine {
    chapter: Option<ChapterBlocks>,
    html: String,
    metrics: FontMetrics,
    geometry: Vec<BlockGeometry>,
    layout: ColumnLayout,
    measured: bool,
    canvas_pages: Option<CanvasBookPages>,
    canvas_fonts: [String; RunStyle::COUNT],
}

impl Default for NovelEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl NovelEngine {
    /// Creates an empty engine (no chapter loaded, 1 empty page).
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new() -> Self {
        let metrics = FontMetrics::default();
        Self {
            chapter: None,
            html: String::new(),
            geometry: Vec::new(),
            layout: paginate(&[], metrics.viewport_height),
            metrics,
            measured: false,
            canvas_pages: None,
            canvas_fonts: build_font_strings(18.0, "Georgia, serif", "ui-monospace, monospace"),
        }
    }

    /// Applies reader typography and recomputes the **estimated** layout.
    #[wasm_bindgen(js_name = "setMetrics")]
    pub fn set_metrics(
        &mut self,
        viewport_height: f64,
        viewport_width: f64,
        font_size: f64,
        line_height: f64,
        measure_ch: f64,
        columns: u32,
    ) {
        self.metrics = FontMetrics {
            viewport_height,
            viewport_width,
            font_size,
            line_height,
            measure_ch,
            columns,
        }
        .sanitized();
        self.recompute_estimated();
    }

    /// Loads a sanitized chapter; resets measured geometry to the estimate.
    #[wasm_bindgen(js_name = "loadChapter")]
    pub fn load_chapter(&mut self, chapter_idx: u32, html: &str) {
        self.chapter = Some(tokenize(chapter_idx, html));
        self.html = html.to_owned();
        self.measured = false;
        self.canvas_pages = None;
        self.recompute_estimated();
    }

    /// Lays out and paginates the loaded chapter directly in WebAssembly for
    /// Canvas2D rendering. Returns the page count (`>= 1`).
    #[wasm_bindgen(js_name = "layoutCanvasPages")]
    #[allow(
        clippy::too_many_arguments,
        reason = "wasm-bindgen JS ABI passes scalar layout metrics directly without JS object reflection"
    )]
    pub fn layout_canvas_pages(
        &mut self,
        ctx: &CanvasRenderingContext2d,
        width: f64,
        height: f64,
        font_size: f64,
        line_height: f64,
        col_gap: f64,
        columns: u8,
        font_family: &str,
        mono_family: &str,
    ) -> u32 {
        let Some(chapter) = &self.chapter else {
            self.canvas_pages = None;
            return 1;
        };
        let cfg = CanvasLayoutConfig {
            width,
            height,
            font_size,
            line_height,
            col_gap,
            columns,
        }
        .sanitized();
        self.canvas_fonts = build_font_strings(cfg.font_size, font_family, mono_family);
        let laid = layout_on_canvas(ctx, chapter, &self.html, cfg, &self.canvas_fonts);
        let count = laid.page_count();
        self.canvas_pages = Some(laid);
        self.measured = true;
        count
    }

    /// Paints page `page_idx` directly from WebAssembly onto `ctx` (< 1 ms).
    #[wasm_bindgen(js_name = "renderCanvasPage")]
    #[allow(
        clippy::too_many_arguments,
        reason = "wasm-bindgen JS ABI passes palette and highlight scalars directly for zero-allocation page paints"
    )]
    pub fn render_canvas_page(
        &self,
        ctx: &CanvasRenderingContext2d,
        page_idx: u32,
        dpr: f64,
        bg: &str,
        fg: &str,
        muted: &str,
        accent: &str,
        border: &str,
        hl_block: i32,
        hl_start: u32,
        hl_end: u32,
    ) -> bool {
        let Some(pages) = &self.canvas_pages else {
            return false;
        };
        let palette = CanvasPalette {
            bg,
            fg,
            muted,
            accent,
            border,
        };
        let highlight = u32::try_from(hl_block).ok().and_then(|block_idx| {
            (hl_end > hl_start).then_some(CanvasHighlight {
                block_idx,
                byte_start: hl_start,
                byte_end: hl_end,
            })
        });
        paint_page(
            ctx,
            pages,
            &self.canvas_fonts,
            page_idx,
            dpr,
            &palette,
            highlight,
        )
    }

    /// Number of WASM-laid-out canvas pages (always `>= 1`).
    #[wasm_bindgen(getter, js_name = "canvasPageCount")]
    #[must_use]
    pub fn canvas_page_count(&self) -> u32 {
        self.canvas_pages
            .as_ref()
            .map_or(1, CanvasBookPages::page_count)
    }

    /// O(1) exact `(blockIdx, charOffset, pct)` anchor of canvas page `page_idx`.
    #[wasm_bindgen(js_name = "canvasPageAnchor")]
    #[must_use]
    pub fn canvas_page_anchor(&self, page_idx: u32) -> JsValue {
        let (Some(chapter), Some(pages)) = (&self.chapter, &self.canvas_pages) else {
            return JsValue::NULL;
        };
        let (block_idx, char_offset) = pages.page_anchor(page_idx);
        anchor_at(chapter, block_idx, char_offset).map_or(JsValue::NULL, anchor_object)
    }

    /// O(log P) canvas page index containing `(blockIdx, charOffset)`.
    #[wasm_bindgen(js_name = "canvasPageForAnchor")]
    #[must_use]
    pub fn canvas_page_for_anchor(&self, block_idx: u32, char_offset: u32) -> u32 {
        self.canvas_pages
            .as_ref()
            .map_or(0, |pages| pages.page_for_anchor(block_idx, char_offset))
    }

    /// Installs browser-measured block boxes (`[top0, height0, top1, …]`).
    ///
    /// Returns `false` when the array length does not match the block count
    /// (stale measurement); the previous layout is kept untouched.
    #[wasm_bindgen(js_name = "setMeasuredGeometry")]
    pub fn set_measured_geometry(&mut self, flat: &[f64]) -> bool {
        let Some(chapter) = &self.chapter else {
            return false;
        };
        if flat.len() < 2 || flat.len() % 2 != 0 {
            return false;
        }
        let pairs = flat.len() / 2;
        if pairs != chapter.blocks.len() {
            return false;
        }
        self.geometry = flat
            .chunks_exact(2)
            .map(|pair| BlockGeometry::new(pair[0], pair[1]))
            .collect();
        self.layout = paginate(&self.geometry, self.metrics.viewport_height);
        self.measured = true;
        true
    }

    /// `true` once real DOM measurements replaced the typography estimate.
    #[wasm_bindgen(getter, js_name = "measured")]
    #[must_use]
    pub fn measured(&self) -> bool {
        self.measured
    }

    /// Number of blocks in the loaded chapter.
    #[wasm_bindgen(getter, js_name = "blockCount")]
    #[must_use]
    pub fn block_count(&self) -> u32 {
        self.chapter.as_ref().map_or(0, |chapter| {
            u32::try_from(chapter.blocks.len()).unwrap_or(u32::MAX)
        })
    }

    /// Total flipped pages for the current geometry (always `>= 1`).
    #[wasm_bindgen(getter, js_name = "pageCount")]
    #[must_use]
    pub fn page_count(&self) -> u32 {
        self.layout.page_count()
    }

    /// Content height in CSS pixels for the current geometry.
    #[wasm_bindgen(getter, js_name = "contentHeight")]
    #[must_use]
    pub fn content_height(&self) -> f64 {
        self.layout.content_height
    }

    /// Current page height in CSS pixels.
    #[wasm_bindgen(getter, js_name = "viewportHeight")]
    #[must_use]
    pub fn viewport_height(&self) -> f64 {
        self.metrics.viewport_height
    }

    /// Content-space top of block `index` (`offsetTop` equivalent).
    #[wasm_bindgen(js_name = "blockTop")]
    #[must_use]
    pub fn block_top(&self, index: u32) -> f64 {
        self.geometry
            .get(usize::try_from(index).unwrap_or(usize::MAX))
            .map_or(0.0, |entry| entry.top)
    }

    /// Content-space height of block `index`.
    #[wasm_bindgen(js_name = "blockHeight")]
    #[must_use]
    pub fn block_height(&self, index: u32) -> f64 {
        self.geometry
            .get(usize::try_from(index).unwrap_or(usize::MAX))
            .map_or(0.0, |entry| entry.height)
    }

    /// Top of flipped page `page` (clamped into range).
    #[wasm_bindgen(js_name = "pageTop")]
    #[must_use]
    pub fn page_top(&self, page: u32) -> f64 {
        self.layout.page_top(page)
    }

    /// Bottom of flipped page `page` in content space (clamped into range).
    #[wasm_bindgen(js_name = "pageEnd")]
    #[must_use]
    pub fn page_end(&self, page: u32) -> f64 {
        let top = self.layout.page_top(page);
        (top + self.layout.viewport_height).min(self.layout.content_height.max(top))
    }

    /// Page containing a content-space offset.
    #[wasm_bindgen(js_name = "pageAt")]
    #[must_use]
    pub fn page_at(&self, content_y: f64) -> u32 {
        self.layout.page_at(content_y)
    }

    /// Builds the progress anchor for `(blockIdx, intra-block byte offset)`.
    #[wasm_bindgen(js_name = "anchorAt")]
    #[must_use]
    pub fn anchor_at(&self, block_idx: u32, char_offset: u32) -> JsValue {
        let Some(chapter) = &self.chapter else {
            return JsValue::NULL;
        };
        anchor_at(chapter, block_idx, char_offset)
            .map_or(JsValue::NULL, |anchor| anchor_object(anchor))
    }

    /// Builds the progress anchor for a visual fraction into a block.
    #[wasm_bindgen(js_name = "anchorAtFraction")]
    #[must_use]
    pub fn anchor_at_fraction(&self, block_idx: u32, fraction: f64) -> JsValue {
        let Some(chapter) = &self.chapter else {
            return JsValue::NULL;
        };
        anchor_at_fraction(chapter, block_idx, fraction)
            .map_or(JsValue::NULL, |anchor| anchor_object(anchor))
    }

    /// Resolves a saved anchor into both reader modes (exact scroll + page).
    #[wasm_bindgen(js_name = "resolve")]
    #[must_use]
    pub fn resolve(&self, block_idx: u32, char_offset: u32, pct: f64) -> JsValue {
        self.resolved_object(Anchor::new(block_idx, char_offset, pct))
    }

    /// Anchor + page for an arbitrary content-space offset (progress capture).
    #[wasm_bindgen(js_name = "positionAt")]
    #[must_use]
    pub fn position_at(&self, content_y: f64) -> JsValue {
        let Some(chapter) = &self.chapter else {
            return JsValue::NULL;
        };
        let (block_idx, within) = position_at(&self.geometry, content_y);
        let Some(anchor) = anchor_at_fraction(chapter, block_idx, within) else {
            return JsValue::NULL;
        };
        let mut fields = resolved_fields(self, anchor);
        fields.push(("contentY", number(self.layout.clamp_scroll(content_y))));
        object(&fields)
    }

    /// Anchor at the first line of flipped page `page`.
    #[wasm_bindgen(js_name = "pageAnchor")]
    #[must_use]
    pub fn page_anchor(&self, page: u32) -> JsValue {
        let page = self.layout.clamp_page(i64::from(page));
        self.position_at(self.layout.page_top(page))
    }

    /// In-chapter search ordered by document position.
    ///
    /// Each hit carries the DOM mapping (`charStart`/`charEnd`), the anchor
    /// fields (`byteStart`/`byteEnd`/`pct`) and the restore geometry
    /// (`contentY`/`pageIdx`) so the UI can highlight and jump without a
    /// second lookup.
    #[wasm_bindgen(js_name = "search")]
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> JsValue {
        let array = js_sys::Array::new();
        let Some(chapter) = &self.chapter else {
            return array.into();
        };
        let outcome: SearchOutcome = search(chapter, query, limit.max(1));
        let total = u32::try_from(outcome.len()).unwrap_or(u32::MAX);
        for hit in outcome.hits {
            let anchor = Anchor::new(
                hit.block_idx,
                hit.byte_start,
                anchor_pct(chapter, hit.block_idx, hit.char_start),
            );
            let resolved = resolve_anchor(chapter, anchor);
            let target = scroll_target(&self.geometry, &self.layout, resolved);
            let _ = array.push(&object(&[
                ("blockIdx", unsigned(hit.block_idx)),
                ("charStart", unsigned(hit.char_start)),
                ("charEnd", unsigned(hit.char_end)),
                ("byteStart", unsigned(hit.byte_start)),
                ("byteEnd", unsigned(hit.byte_end)),
                ("pct", number(hit.pct)),
                ("contentY", number(target.content_y)),
                ("pageIdx", unsigned(target.page_idx)),
                ("total", unsigned(total)),
            ]));
        }
        array.into()
    }
}

impl NovelEngine {
    fn resolved_object(&self, anchor: Anchor) -> JsValue {
        let Some(chapter) = &self.chapter else {
            return JsValue::NULL;
        };
        let resolved = resolve_anchor(chapter, anchor);
        let mut fields = resolved_fields(self, anchor);
        if let Some(chapter_anchor) = anchor_at(chapter, resolved.block_idx, resolved.char_offset) {
            fields.push(("pct", number(chapter_anchor.pct)));
        }
        object(&fields)
    }

    fn recompute_estimated(&mut self) {
        let Some(chapter) = &self.chapter else {
            self.geometry.clear();
            self.layout = paginate(&[], self.metrics.viewport_height);
            self.measured = false;
            return;
        };
        self.geometry = super::paginate::estimate_geometry(chapter, self.metrics);
        self.layout = paginate(&self.geometry, self.metrics.viewport_height);
        self.measured = false;
    }
}

fn anchor_object(anchor: Anchor) -> JsValue {
    object(&[
        ("blockIdx", unsigned(anchor.block_idx)),
        ("charOffset", unsigned(anchor.char_offset)),
        ("pct", number(anchor.pct)),
    ])
}

fn resolved_fields(engine: &NovelEngine, anchor: Anchor) -> Vec<(&'static str, JsValue)> {
    let Some(chapter) = &engine.chapter else {
        return Vec::new();
    };
    let resolved = resolve_anchor(chapter, anchor);
    let target = scroll_target(&engine.geometry, &engine.layout, resolved);
    vec![
        ("blockIdx", unsigned(resolved.block_idx)),
        ("charOffset", unsigned(resolved.char_offset)),
        ("withinBlock", number(resolved.within_block)),
        ("pct", number(resolved.pct)),
        ("contentY", number(target.content_y)),
        ("maxScroll", number(engine.layout.max_scroll())),
        ("pageIdx", unsigned(target.page_idx)),
        ("pageCount", unsigned(engine.layout.page_count())),
        ("exact", boolean(resolved.exact)),
        ("clamped", boolean(!resolved.exact || target.clamped)),
        ("reason", text(reason(resolved.clamp))),
    ]
}

fn anchor_pct(chapter: &ChapterBlocks, block_idx: u32, char_index: u32) -> f64 {
    chapter
        .block(block_idx)
        .map_or(0.0, |block| block.pct_at_char(char_index, chapter))
}

/// Version of this engine, surfaced in reader diagnostics.
#[wasm_bindgen(js_name = "novelEngineVersion")]
#[must_use]
pub fn novel_engine_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Default in-chapter search cap (`[i/N]` can display at most this many hits).
#[wasm_bindgen(js_name = "novelSearchLimit")]
#[must_use]
pub fn novel_search_limit() -> u32 {
    u32::try_from(DEFAULT_SEARCH_LIMIT).unwrap_or(u32::MAX)
}
