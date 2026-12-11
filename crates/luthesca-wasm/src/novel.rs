//! Novel / EPUB reflowable engine (`reader_novel`, §A.1.7).
//!
//! The reflowable reader is split into four native-testable parts plus the
//! `wasm32` bridge:
//!
//! | Module | Responsibility |
//! | --- | --- |
//! | [`tokenizer`] | deterministic top-level block stream from sanitized chapter HTML (`BlockRef` parity) |
//! | [`anchor`] | content-anchored progress `(block_idx, char_offset, pct)` + exact resolution and clamping |
//! | [`paginate`] | page breaks for Column Paginated mode; content-space offsets for Continuous Scroll |
//! | [`search`] | in-chapter `/` search hits with Unicode-correct DOM and byte offsets |
//!
//! Everything here is pure Rust and covered on the host (`cargo test
//! -p luthesca-wasm novel`); [`wasm`] adds the browser surface (`NovelEngine`,
//! `NovelChapter`) for `web/js/reader_novel.js` and compiles only for
//! `wasm32-unknown-unknown`.
//!
//! # Anchor model
//!
//! Progress is a *content* anchor, never a pixel offset (ao3instance parity,
//! `migrations_library/0001_init.sql` `reading_progress`):
//!
//! ```text
//! (chapter_idx, block_idx, char_offset, pct)
//!              │            │            └ chapter character fraction 0.0..=1.0
//!              │            └ intra-block UTF-8 byte offset
//!              └ 0-based top-level block from the tokenizer
//! ```
//!
//! Font size, measure, viewport size and tab reopen all change the pixels but
//! not the anchor, so the same position is restored exactly; when the chapter
//! HTML changed under a saved anchor, [`anchor::resolve_anchor`] falls back to
//! `pct` and reports the clamp instead of jumping to a wrong paragraph.

pub mod anchor;
mod canvas_inline;
pub mod canvas_pages;
pub mod paginate;
pub mod search;
pub mod tokenizer;

#[cfg(target_arch = "wasm32")]
mod canvas_render;
#[cfg(target_arch = "wasm32")]
mod wasm;

pub use anchor::{
    Anchor, AnchorClamp, PCT_TOLERANCE, ResolvedAnchor, anchor_at, anchor_at_char,
    anchor_at_fraction, byte_offset_to_char_index, char_index_to_byte_offset, resolve_anchor,
};
pub use canvas_pages::{
    CanvasBookPages, CanvasLayoutConfig, LineRun, MAX_CANVAS_PAGES, RenderedLine, RenderedPage,
    RunStyle, layout_canvas_pages,
};
pub use paginate::{
    BlockGeometry, ColumnLayout, FontMetrics, MAX_PAGES, PageBreak, ScrollTarget, content_offset,
    estimate_geometry, estimate_layout, paginate, position_at, scroll_target,
};
pub use search::{DEFAULT_SEARCH_LIMIT, SearchHit, SearchOutcome, search};
pub use tokenizer::{Block, BlockKind, ChapterBlocks, extract_text, tokenize};
