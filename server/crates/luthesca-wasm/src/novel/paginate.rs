//! Pagination calculator for **Continuous Scroll** and **Column Paginated** modes.
//!
//! Two geometries are supported:
//!
//! * [`estimate_geometry`] derives block boxes from typography alone (viewport
//!   height, font size, line-height, measure and column count). It is
//!   deterministic, available before the DOM exists and unit-tested here.
//! * [`paginate`] consumes **measured** block tops/heights. The reader measures
//!   the rendered prose once per reflow (`offsetTop`/`offsetHeight`, never per
//!   scroll tick) and hands the flat array to the WASM engine, so page breaks
//!   and restore offsets match the real DOM exactly.
//!
//! Pages are `viewport_height`-tall windows of content space; flipping page
//! `k` translates the prose by `k * viewport_height`. A block that straddles a
//! page boundary is reported as `(block_idx, within_block)` so anchors inside
//! one long paragraph still land on the exact page.

use super::anchor::{ResolvedAnchor, sanitize_fraction};
use super::tokenizer::{BlockKind, ChapterBlocks};

/// Rendered geometry of one top-level block, in content-space CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockGeometry {
    /// `offsetTop` of the block relative to the prose content origin.
    pub top: f64,
    /// `offsetHeight` of the block (margins included by the reader wrapper).
    pub height: f64,
}

impl BlockGeometry {
    /// Builds a geometry pair with non-finite/negative values clamped.
    #[must_use]
    pub fn new(top: f64, height: f64) -> Self {
        Self {
            top: sanitize_non_negative(top),
            height: sanitize_non_negative(height),
        }
    }
}

impl Default for BlockGeometry {
    fn default() -> Self {
        Self::new(0.0, 0.0)
    }
}

/// Typography knobs used before the browser can measure the rendered prose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// Visible page height in CSS pixels.
    pub viewport_height: f64,
    /// Prose column width in CSS pixels.
    pub viewport_width: f64,
    /// Reader font size in CSS pixels (`14..=28` per §B.1.2).
    pub font_size: f64,
    /// Line height multiplier (`1.35..=2.0`).
    pub line_height: f64,
    /// Line measure in `ch` units (`50..=80`).
    pub measure_ch: f64,
    /// Page columns (`1` or `2`) in Column Paginated mode.
    pub columns: u32,
}

impl Default for FontMetrics {
    fn default() -> Self {
        Self {
            viewport_height: 900.0,
            viewport_width: 720.0,
            font_size: 18.0,
            line_height: 1.6,
            measure_ch: 68.0,
            columns: 1,
        }
    }
}

impl FontMetrics {
    /// Clamps every knob into the ranges the reader UI exposes.
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            viewport_height: finite_or(self.viewport_height, 900.0).clamp(120.0, 8192.0),
            viewport_width: finite_or(self.viewport_width, 720.0).clamp(160.0, 8192.0),
            font_size: finite_or(self.font_size, 18.0).clamp(8.0, 96.0),
            line_height: finite_or(self.line_height, 1.6).clamp(1.0, 3.0),
            measure_ch: finite_or(self.measure_ch, 68.0).clamp(20.0, 200.0),
            columns: self.columns.clamp(1, 3),
        }
    }

    /// Line box height in CSS pixels.
    #[must_use]
    pub fn line_height_px(self) -> f64 {
        let metrics = self.sanitized();
        metrics.font_size * metrics.line_height
    }

    /// Estimated characters that fit on one line of one column.
    ///
    /// `1 ch` is the advance of `"0"` (≈ `0.55 em`), while average prose
    /// characters are narrower than a digit, hence the `1.05` factor; the
    /// measured geometry path bypasses this estimate in the browser.
    #[must_use]
    pub fn chars_per_line(self) -> f64 {
        let metrics = self.sanitized();
        let per_column = metrics.measure_ch * 1.05 / f64::from(metrics.columns);
        per_column.max(8.0)
    }
}

/// Start of one flipped page in content space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageBreak {
    /// 0-based page index.
    pub page_idx: u32,
    /// Content-space offset of the page's first line (`page_idx * viewport`).
    pub content_top: f64,
    /// Block containing the first line of the page.
    pub block_idx: u32,
    /// Fraction into that block where the page starts (`0.0..=1.0`).
    pub within_block: f64,
}

/// Column/scroll layout for one chapter at the current geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnLayout {
    /// Page height the layout was computed for.
    pub viewport_height: f64,
    /// Total content height (last block bottom).
    pub content_height: f64,
    /// Page starts, at least one entry.
    pub pages: Vec<PageBreak>,
}

impl ColumnLayout {
    /// Number of pages (always `>= 1`, even for an empty chapter).
    #[must_use]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.pages.len()).unwrap_or(u32::MAX)
    }

    /// Maximum continuous-scroll offset (`content_height - viewport`).
    #[must_use]
    pub fn max_scroll(&self) -> f64 {
        (self.content_height - self.viewport_height).max(0.0)
    }

    /// Content-space top of a page, clamped into range.
    #[must_use]
    pub fn page_top(&self, page: u32) -> f64 {
        self.pages
            .get(usize::try_from(page).unwrap_or(usize::MAX))
            .map_or(0.0, |entry| entry.content_top)
    }

    /// Page that contains a content-space offset (clamped into range).
    #[must_use]
    pub fn page_at(&self, content_y: f64) -> u32 {
        let y = sanitize_non_negative(content_y);
        if self.pages.len() <= 1 {
            return 0;
        }
        let estimate = (y / self.viewport_height).floor();
        let last = self.page_count() - 1;
        u32::try_from(estimate as u64).unwrap_or(last).min(last)
    }

    /// Clamps a page index into `0..page_count`.
    #[must_use]
    pub fn clamp_page(&self, page: i64) -> u32 {
        let last = i64::from(self.page_count().saturating_sub(1));
        u32::try_from(page.clamp(0, last)).unwrap_or(0)
    }

    /// Page containing a resolved anchor.
    #[must_use]
    pub fn page_for(&self, content_y: f64) -> u32 {
        self.page_at(content_y)
    }

    /// Clamps a continuous-scroll target into the scrollable range.
    #[must_use]
    pub fn clamp_scroll(&self, content_y: f64) -> f64 {
        sanitize_non_negative(content_y).min(self.max_scroll())
    }
}

/// Paginates a chapter from typography alone (deterministic pre-measurement).
#[must_use]
pub fn estimate_geometry(chapter: &ChapterBlocks, metrics: FontMetrics) -> Vec<BlockGeometry> {
    let metrics = metrics.sanitized();
    let line_px = metrics.line_height_px();
    let chars_per_line = metrics.chars_per_line();
    let mut top = 0.0f64;
    let mut geometry = Vec::with_capacity(chapter.blocks.len());
    for block in &chapter.blocks {
        let (line_scale, spacing_scale) = match block.kind {
            BlockKind::Heading(level) => (1.0 + f64::from(7u8.saturating_sub(level)) * 0.08, 0.65),
            BlockKind::Preformatted => (1.0, 0.4),
            _ => (1.0, 0.55),
        };
        let block_line_px = line_px * line_scale;
        let effective_chars = if block.chars == 0 {
            1.0
        } else {
            f64::from(block.chars)
        };
        let lines = (effective_chars / chars_per_line).ceil().max(1.0);
        let height = lines * block_line_px + metrics.font_size * spacing_scale;
        geometry.push(BlockGeometry::new(top, height));
        top += height;
    }
    geometry
}

/// Builds the estimated column layout (pre-DOM fallback used by unit tests).
#[must_use]
pub fn estimate_layout(chapter: &ChapterBlocks, metrics: FontMetrics) -> ColumnLayout {
    let metrics = metrics.sanitized();
    let geometry = estimate_geometry(chapter, metrics);
    paginate(&geometry, metrics.viewport_height)
}

/// Upper bound on generated pages: a hostile measured geometry (e.g. a broken
/// 10^9-pixel block) must never allocate an unbounded page vector.
pub const MAX_PAGES: u32 = 100_000;

/// Groups measured block geometry into flipped pages.
///
/// The page count is `ceil(content_height / viewport_height)`, minimum one; the
/// returned page starts always describe where the page's first line lives, so
/// flipping never lands between two blocks.
#[must_use]
pub fn paginate(geometry: &[BlockGeometry], viewport_height: f64) -> ColumnLayout {
    let viewport = sanitize_non_negative(viewport_height).max(1.0);
    let cleaned: Vec<BlockGeometry> = geometry
        .iter()
        .map(|entry| BlockGeometry::new(entry.top, entry.height))
        .collect();
    let content_height = cleaned
        .iter()
        .fold(0.0f64, |height, entry| height.max(entry.top + entry.height));
    let page_count = if content_height <= 0.0 {
        1
    } else {
        let estimate = (content_height / viewport).ceil();
        if estimate >= f64::from(MAX_PAGES) {
            MAX_PAGES
        } else {
            u32::try_from(estimate as u64).unwrap_or(MAX_PAGES).max(1)
        }
    };
    let mut pages = Vec::with_capacity(usize::try_from(page_count).unwrap_or(1));
    for index in 0..page_count {
        let content_top = f64::from(index) * viewport;
        let (block_idx, within_block) = if index == 0 {
            (0, 0.0)
        } else {
            position_at(&cleaned, content_top)
        };
        pages.push(PageBreak {
            page_idx: index,
            content_top,
            block_idx,
            within_block,
        });
    }
    ColumnLayout {
        viewport_height: viewport,
        content_height,
        pages,
    }
}

/// Maps a content-space offset to `(block_idx, within_block)`.
///
/// Offsets inside the margin gap between two blocks resolve to the start of the
/// following block; offsets past the content clamp to the end of the last block.
#[must_use]
pub fn position_at(geometry: &[BlockGeometry], content_y: f64) -> (u32, f64) {
    if geometry.is_empty() {
        return (0, 0.0);
    }
    let y = sanitize_non_negative(content_y);
    let mut last_index = 0u32;
    for (index, entry) in geometry.iter().enumerate() {
        last_index = u32::try_from(index).unwrap_or(u32::MAX);
        let bottom = entry.top + entry.height;
        if y < bottom {
            let within = if entry.height <= 0.0 || y <= entry.top {
                0.0
            } else {
                ((y - entry.top) / entry.height).clamp(0.0, 1.0)
            };
            return (last_index, within);
        }
    }
    (last_index, 1.0)
}

/// Content-space offset of a resolved anchor in the measured geometry.
#[must_use]
pub fn content_offset(geometry: &[BlockGeometry], resolved: ResolvedAnchor) -> f64 {
    let index = usize::try_from(resolved.block_idx).unwrap_or(usize::MAX);
    let Some(entry) = geometry.get(index) else {
        return if geometry.is_empty() {
            0.0
        } else {
            geometry.last().map_or(0.0, |last| last.top + last.height)
        };
    };
    entry.top + sanitize_fraction(resolved.within_block) * entry.height
}

/// Everything the reader needs to restore one anchor in either mode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollTarget {
    /// Continuous mode: exact content-space scroll offset, clamped to the
    /// scrollable range.
    pub content_y: f64,
    /// Column Paginated mode: exact page index.
    pub page_idx: u32,
    /// `true` when the offset was clamped to the scrollable range (the anchor
    /// was physically unreachable, e.g. the last paragraph of a chapter).
    pub clamped: bool,
}

/// Resolves the scroll/page target for an anchor.
#[must_use]
pub fn scroll_target(
    geometry: &[BlockGeometry],
    layout: &ColumnLayout,
    resolved: ResolvedAnchor,
) -> ScrollTarget {
    let raw = content_offset(geometry, resolved);
    let content_y = layout.clamp_scroll(raw);
    ScrollTarget {
        content_y,
        page_idx: layout.page_for(raw),
        clamped: (content_y - raw).abs() > 0.5,
    }
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::novel::tokenizer::tokenize;

    #[test]
    fn pagination_edge_cases() {
        // Empty content still has one page (the reader must render something).
        let empty = paginate(&[], 800.0);
        assert_eq!(empty.page_count(), 1);
        assert_eq!(empty.page_top(0), 0.0);
        assert_eq!(empty.page_at(0.0), 0);
        assert_eq!(empty.page_at(9_999.0), 0);
        assert_eq!(empty.max_scroll(), 0.0);
        // Content exactly three viewports tall -> three full pages, no phantom.
        let exact = vec![
            BlockGeometry::new(0.0, 800.0),
            BlockGeometry::new(800.0, 800.0),
            BlockGeometry::new(1600.0, 800.0),
        ];
        let layout = paginate(&exact, 800.0);
        assert_eq!(layout.page_count(), 3);
        assert_eq!(layout.content_height, 2400.0);
        assert_eq!(layout.page_top(2), 1600.0);
        assert_eq!(layout.page_at(0.0), 0);
        assert_eq!(layout.page_at(799.9), 0);
        assert_eq!(layout.page_at(800.0), 1);
        assert_eq!(layout.page_at(2400.0), 2); // clamped to the last page
        assert_eq!(layout.pages[1].block_idx, 1);
        assert!(layout.pages[1].within_block.abs() < f64::EPSILON);
        // A block straddling a page boundary is split by line fraction.
        let straddle = vec![
            BlockGeometry::new(0.0, 600.0),
            BlockGeometry::new(600.0, 600.0),
        ];
        let layout = paginate(&straddle, 800.0);
        assert_eq!(layout.page_count(), 2);
        assert_eq!(layout.pages[1].block_idx, 1);
        assert!((layout.pages[1].within_block - 200.0 / 600.0).abs() < 1e-9);
        // Margin gaps resolve to the following block start.
        let gapped = vec![
            BlockGeometry::new(0.0, 400.0),
            BlockGeometry::new(460.0, 400.0),
        ];
        let layout = paginate(&gapped, 800.0);
        assert_eq!(position_at(&gapped, 400.0), (1, 0.0));
        assert_eq!(position_at(&gapped, 430.0), (1, 0.0));
        assert_eq!(position_at(&gapped, 660.0), (1, 0.5));
        assert_eq!(position_at(&gapped, 9_999.0), (1, 1.0));
        // Page index clamps both ways.
        assert_eq!(layout.clamp_page(-3), 0);
        assert_eq!(layout.clamp_page(99), layout.page_count() - 1);
        // Deeper measurement arrays than necessary are still safe.
        assert_eq!(position_at(&[], 10.0), (0, 0.0));
    }

    #[test]
    fn content_offset_and_scroll_clamp() {
        let geometry = vec![
            BlockGeometry::new(0.0, 600.0),
            BlockGeometry::new(600.0, 600.0),
            BlockGeometry::new(1200.0, 300.0),
            BlockGeometry::new(1500.0, 500.0),
        ];
        let layout = paginate(&geometry, 800.0);
        let middle = ResolvedAnchor {
            block_idx: 1,
            char_offset: 30,
            within_block: 0.5,
            pct: 0.5,
            exact: true,
            clamp: crate::novel::anchor::AnchorClamp::Aligned,
        };
        assert!((content_offset(&geometry, middle) - 900.0).abs() < 1e-9);
        let target = scroll_target(&geometry, &layout, middle);
        assert!((target.content_y - 900.0).abs() < 1e-9);
        assert!(!target.clamped);
        assert_eq!(target.page_idx, 1);
        // The last block's end lies past the maximum scroll offset: clamp.
        let end = ResolvedAnchor {
            block_idx: 3,
            char_offset: 0,
            within_block: 1.0,
            pct: 1.0,
            exact: true,
            clamp: crate::novel::anchor::AnchorClamp::Aligned,
        };
        let target = scroll_target(&geometry, &layout, end);
        assert_eq!(target.content_y, layout.max_scroll());
        assert!(target.clamped);
        // The page index follows the unclamped anchor, not the scroll clamp.
        assert_eq!(target.page_idx, layout.page_count() - 1);
        // Out-of-range block falls back to the content end instead of panicking.
        let missing = ResolvedAnchor {
            block_idx: 99,
            char_offset: 0,
            within_block: 0.0,
            pct: 1.0,
            exact: false,
            clamp: crate::novel::anchor::AnchorClamp::BlockMissing,
        };
        assert!((content_offset(&geometry, missing) - 2000.0).abs() < 1e-9);
    }

    #[test]
    fn estimated_geometry_is_deterministic_and_monotonic() {
        let chapter = tokenize(
            1,
            "<h1>Title</h1><p>First paragraph.</p><p>Second paragraph that is quite a bit longer than the first one.</p><pre>code</pre>",
        );
        let metrics = FontMetrics::default();
        let first = estimate_geometry(&chapter, metrics);
        let second = estimate_geometry(&chapter, metrics);
        assert_eq!(first, second);
        assert_eq!(first.len(), chapter.blocks.len());
        assert!(first.iter().all(|entry| entry.height > 0.0));
        assert!(first.windows(2).all(|pair| pair[0].top < pair[1].top));
        // Heading line box is taller than a paragraph's.
        assert!(first[0].height > first[1].height);
        // Layout: estimate -> pages, and a taller chapter means more pages.
        let layout = estimate_layout(&chapter, metrics);
        assert!(layout.page_count() >= 1);
        assert_eq!(layout.page_top(0), 0.0);
        // Degenerate metrics are sanitized instead of producing NaN.
        let hostile = FontMetrics {
            viewport_height: f64::NAN,
            viewport_width: -1.0,
            font_size: f64::INFINITY,
            line_height: -2.0,
            measure_ch: f64::NAN,
            columns: 99,
        };
        let sanitized = hostile.sanitized();
        assert!(sanitized.viewport_height.is_finite() && sanitized.viewport_height > 0.0);
        assert_eq!(sanitized.columns, 3);
        assert!(sanitized.line_height_px() > 0.0);
        assert!(sanitized.chars_per_line() >= 8.0);
        let empty = tokenize(2, "");
        assert!(estimate_geometry(&empty, metrics).is_empty());
        assert_eq!(estimate_layout(&empty, metrics).page_count(), 1);
    }

    #[test]
    fn two_column_measure_wraps_sooner() {
        let chapter = tokenize(1, "<p>word</p>");
        let single = FontMetrics {
            columns: 1,
            ..FontMetrics::default()
        };
        let double = FontMetrics {
            columns: 2,
            ..FontMetrics::default()
        };
        assert!(double.chars_per_line() < single.chars_per_line());
        let one = estimate_geometry(&chapter, FontMetrics::default());
        let two = estimate_geometry(&chapter, double);
        assert!(two[0].height >= one[0].height);
    }

    #[test]
    fn anchor_restore_after_resize_clamps_to_nearest_pct_block() {
        use crate::novel::anchor::{Anchor, anchor_at, resolve_anchor};
        let chapter = tokenize(1, "<p>alpha</p><p>beta</p><p>gamma</p>");
        let anchor = anchor_at(&chapter, 2, 0).expect("anchor");
        // Desktop layout: three 300 px blocks in a 300 px window -> exact page 2.
        let desktop = vec![
            BlockGeometry::new(0.0, 300.0),
            BlockGeometry::new(300.0, 300.0),
            BlockGeometry::new(600.0, 300.0),
        ];
        let desktop_layout = paginate(&desktop, 300.0);
        let resolved = resolve_anchor(&chapter, anchor);
        let desktop_target = scroll_target(&desktop, &desktop_layout, resolved);
        assert!(!desktop_target.clamped);
        assert_eq!(desktop_target.page_idx, 2);
        assert!((desktop_target.content_y - 600.0).abs() < 1e-9);
        // Phone resize: half the height -> content shrinks under the anchor. The
        // restored offset clamps to the scrollable range and the page clamps to
        // the last page instead of pointing at an unreachable offset.
        let phone = vec![
            BlockGeometry::new(0.0, 150.0),
            BlockGeometry::new(150.0, 150.0),
            BlockGeometry::new(300.0, 150.0),
        ];
        let phone_layout = paginate(&phone, 300.0);
        let phone_target = scroll_target(&phone, &phone_layout, resolved);
        assert!(phone_target.clamped);
        assert_eq!(phone_target.content_y, phone_layout.max_scroll());
        assert_eq!(phone_target.page_idx, phone_layout.page_count() - 1);
        // Content re-rendered with a removed block: the stale block index falls
        // back to the nearest block selected by the saved `pct`.
        let updated = tokenize(1, "<p>alpha</p><p>beta</p>");
        let stale = Anchor::new(2, 0, anchor.pct);
        let clamped = resolve_anchor(&updated, stale);
        assert!(clamped.was_clamped());
        assert_eq!(
            clamped.clamp,
            crate::novel::anchor::AnchorClamp::BlockMissing
        );
        assert_eq!(clamped.block_idx, 1);
        assert!(clamped.within_block <= 1.0);
    }

    #[test]
    fn viewport_smaller_than_one_line_still_paginates() {
        let geometry = vec![BlockGeometry::new(0.0, 100.0)];
        let layout = paginate(&geometry, 10.0);
        assert_eq!(layout.page_count(), 10);
        assert_eq!(layout.page_at(0.0), 0);
        assert_eq!(layout.page_at(9.0), 0);
        assert_eq!(layout.page_at(10.0), 1);
    }
}
