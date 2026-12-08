//! Line-boundary page map for the reflowable reader (`reader_novel`, §A.1.7).
//!
//! The original paginator in [`super::paginate`] models a page as a fixed
//! `k × viewport_height` window over one continuous block column, which cuts
//! text lines in half whenever the viewport height is not an exact multiple of
//! the line grid. This module replaces that projection for **paginated** mode
//! with a page map whose boundaries are snapped to measured *line boxes* (and
//! atomic replaced-element boxes), so a page always starts/ends between lines.
//!
//! Inputs are measured once per reflow by the browser (`Range.getClientRects()`
//! per top-level block, grouped by `y`, plus atomic boxes for images/tables/…)
//! and passed to [`build_page_map`], a pure function covered by host tests:
//!
//! ```text
//! lines   = [(top, bottom, block_idx)]  content-space CSS px, sorted by top
//! atomics = [(top, bottom, block_idx)]  boxes that must not be broken if they fit
//! page_height = visible reading band height
//! ```
//!
//! Pages are the sequence `[cursor, end)` where `end` is the bottom of the last
//! line/atomic that fits in `cursor + page_height`. A box taller than the page
//! (e.g. a huge table) is allowed to overflow its page and is reported through
//! [`PageMap::clipped`] instead of silently corrupting the line grid.
//!
//! Continuous scroll keeps using [`super::paginate::paginate`] + block
//! geometry for its scroll clamp; the page map is paginated-mode only (and the
//! fallback when line measurement is unavailable).

/// Upper bound on generated pages: hostile input must never allocate an
/// unbounded page vector.
pub const PAGE_MAP_MAX_PAGES: u32 = 100_000;

/// One rendered text line in content-space CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineGeometry {
    /// Top edge of the line box.
    pub top: f64,
    /// Bottom edge of the line box (strictly greater than `top`).
    pub bottom: f64,
    /// Top-level block this line belongs to.
    pub block_idx: u32,
}

/// One atomic (non-breakable if it fits) replaced-element box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtomicGeometry {
    /// Top edge of the box.
    pub top: f64,
    /// Bottom edge of the box.
    pub bottom: f64,
    /// Top-level block this box belongs to.
    pub block_idx: u32,
}

/// One flipped page in content space: `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSpan {
    /// 0-based page index.
    pub idx: u32,
    /// Content-space top of the page (start of its first line).
    pub start: f64,
    /// Content-space bottom of the page (end of its last line).
    pub end: f64,
}

/// Paginated-mode layout derived from measured line/atomic geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct PageMap {
    /// Page spans, at least one entry.
    pub pages: Vec<PageSpan>,
    /// Page height the map was computed for (the visible reading band).
    pub page_height: f64,
    /// Content height (bottom of the last line/atomic).
    pub content_height: f64,
    /// `true` when at least one box was taller than the page and had to
    /// overflow its page (the reader should scale/scroll such content).
    pub clipped: bool,
}

impl PageMap {
    /// Number of pages (always `>= 1`).
    #[must_use]
    pub fn page_count(&self) -> u32 {
        u32::try_from(self.pages.len()).unwrap_or(u32::MAX)
    }

    /// Content-space top of page `page` (clamped into range).
    #[must_use]
    pub fn page_top(&self, page: u32) -> f64 {
        self.pages
            .get(usize::try_from(page).unwrap_or(usize::MAX))
            .map_or(0.0, |entry| entry.start)
    }

    /// Content-space bottom of page `page` (clamped into range).
    #[must_use]
    pub fn page_end(&self, page: u32) -> f64 {
        self.pages
            .get(usize::try_from(page).unwrap_or(usize::MAX))
            .map_or(self.content_height, |entry| entry.end)
    }

    /// Visible height of page `page` (`end - start`; may exceed `page_height`
    /// only for a clipped oversized box).
    #[must_use]
    pub fn page_height(&self, page: u32) -> f64 {
        (self.page_end(page) - self.page_top(page)).max(0.0)
    }

    /// Page containing a content-space offset (clamped into range).
    #[must_use]
    pub fn page_at(&self, content_y: f64) -> u32 {
        if self.pages.len() <= 1 {
            return 0;
        }
        let y = sanitize_non_negative(content_y);
        // Last page whose start <= y; linear scan is fine for a chapter and
        // avoids a subtle binary-search off-by-one at shared boundaries.
        let mut page = 0u32;
        for (index, entry) in self.pages.iter().enumerate() {
            if entry.start <= y + 0.01 {
                page = u32::try_from(index).unwrap_or(u32::MAX);
            } else {
                break;
            }
        }
        page.min(self.page_count().saturating_sub(1))
    }
}

/// Builds the paginated-mode page map from measured line/atomic geometry.
///
/// Both slices are sorted defensively; non-finite/negative values are dropped
/// or clamped. The result always contains at least one page. Page starts are
/// strictly monotonic and never split a line/atomic that fits on one page.
#[must_use]
pub fn build_page_map(
    lines: &[LineGeometry],
    atomics: &[AtomicGeometry],
    content_height: f64,
    page_height: f64,
) -> PageMap {
    let viewport = sanitize_page_height(page_height);
    let mut clean_lines: Vec<LineGeometry> = lines
        .iter()
        .filter_map(|line| {
            let top = sanitize_non_negative(line.top);
            let bottom = sanitize_non_negative(line.bottom);
            if bottom <= top + 0.01 {
                return None;
            }
            Some(LineGeometry {
                top,
                bottom,
                block_idx: line.block_idx,
            })
        })
        .collect();
    clean_lines.sort_by(|left, right| {
        left.top
            .partial_cmp(&right.top)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                left.bottom
                    .partial_cmp(&right.bottom)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut clean_atomics: Vec<AtomicGeometry> = atomics
        .iter()
        .filter_map(|atomic| {
            let top = sanitize_non_negative(atomic.top);
            let bottom = sanitize_non_negative(atomic.bottom);
            if bottom <= top + 0.01 {
                return None;
            }
            Some(AtomicGeometry {
                top,
                bottom,
                block_idx: atomic.block_idx,
            })
        })
        .collect();
    clean_atomics.sort_by(|left, right| {
        left.top
            .partial_cmp(&right.top)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                left.bottom
                    .partial_cmp(&right.bottom)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let measured_content = clean_lines
        .iter()
        .map(|line| line.bottom)
        .chain(clean_atomics.iter().map(|atomic| atomic.bottom))
        .fold(0.0f64, f64::max);
    let content = sanitize_non_negative(content_height).max(measured_content);

    if content <= 0.0 {
        return PageMap {
            pages: vec![PageSpan {
                idx: 0,
                start: 0.0,
                end: 0.0,
            }],
            page_height: viewport,
            content_height: 0.0,
            clipped: false,
        };
    }

    let mut pages: Vec<PageSpan> = Vec::new();
    let mut cursor = 0.0f64;
    let mut clipped = false;
    while cursor < content - 0.5
        && pages.len() < usize::try_from(PAGE_MAP_MAX_PAGES).unwrap_or(usize::MAX)
    {
        let limit = cursor + viewport;
        let end = page_end_for(
            &clean_lines,
            &clean_atomics,
            cursor,
            limit,
            content,
            &mut clipped,
        );
        let end = end.max(cursor + 0.5).min(content);
        let idx = u32::try_from(pages.len()).unwrap_or(u32::MAX);
        pages.push(PageSpan {
            idx,
            start: cursor,
            end,
        });
        cursor = end;
    }
    if pages.is_empty() {
        pages.push(PageSpan {
            idx: 0,
            start: 0.0,
            end: content,
        });
    }
    PageMap {
        pages,
        page_height: viewport,
        content_height: content,
        clipped,
    }
}

/// Finds the content-space end of the page beginning at `cursor`.
fn page_end_for(
    lines: &[LineGeometry],
    atomics: &[AtomicGeometry],
    cursor: f64,
    limit: f64,
    content: f64,
    clipped: &mut bool,
) -> f64 {
    const EPS: f64 = 0.5;
    let mut end = cursor;
    for line in lines {
        if line.bottom <= cursor + EPS {
            continue;
        }
        if line.top >= limit - EPS && line.bottom > limit + EPS {
            // A line that starts beyond the page bottom: this page stays blank.
            break;
        }
        if line.bottom <= limit + EPS {
            end = end.max(line.bottom);
        } else {
            break;
        }
    }
    for atomic in atomics {
        if atomic.bottom <= cursor + EPS || atomic.top >= limit - EPS {
            continue;
        }
        if atomic.bottom <= limit + EPS {
            end = end.max(atomic.bottom);
        }
    }
    if end > cursor + EPS {
        return end;
    }
    // Nothing fits: find the first box that starts at/after the cursor.
    let mut next: Option<(f64, f64)> = None; // (top, bottom)
    for line in lines {
        if line.bottom <= cursor + EPS {
            continue;
        }
        next = Some((line.top, line.bottom));
        break;
    }
    for atomic in atomics {
        if atomic.bottom <= cursor + EPS {
            continue;
        }
        let candidate = (atomic.top, atomic.bottom);
        if next.is_none_or(|(existing_top, _)| candidate.0 < existing_top) {
            next = Some(candidate);
        }
    }
    let Some((top, bottom)) = next else {
        return content;
    };
    if top > limit {
        // A blank gap taller than a page: end the page at the limit.
        return limit.min(content);
    }
    // A single box taller than the page: let it overflow the page (flagged)
    // instead of splitting it; the reader scales/clips it.
    if bottom - top > limit - cursor + EPS {
        *clipped = true;
    }
    bottom.min(content)
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn sanitize_page_height(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(120.0, 8192.0)
    } else {
        900.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(top: f64, bottom: f64, block: u32) -> LineGeometry {
        LineGeometry {
            top,
            bottom,
            block_idx: block,
        }
    }

    fn atomic(top: f64, bottom: f64, block: u32) -> AtomicGeometry {
        AtomicGeometry {
            top,
            bottom,
            block_idx: block,
        }
    }

    #[test]
    fn empty_content_still_has_one_page() {
        let map = build_page_map(&[], &[], 0.0, 800.0);
        assert_eq!(map.page_count(), 1);
        assert_eq!(map.page_top(0), 0.0);
        assert_eq!(map.page_end(0), 0.0);
        assert_eq!(map.page_at(500.0), 0);
    }

    #[test]
    fn lines_are_never_split_and_pages_are_line_aligned() {
        // 23 lines of 28.8 px in an 800 px window: 27.7 lines fit -> 27 lines,
        // the 28th starts page 2 (the old fixed-slice paginator cut line 28).
        let mut lines = Vec::new();
        for index in 0..60 {
            let top = index as f64 * 28.8;
            lines.push(line(
                top,
                top + 28.8,
                u32::try_from(index / 10).unwrap_or(0),
            ));
        }
        let content = 60.0 * 28.8;
        let map = build_page_map(&lines, &[], content, 800.0);
        assert!(map.page_count() > 1);
        let mut expected_start = 0.0;
        for page in 0..map.page_count() {
            assert!((map.page_top(page) - expected_start).abs() < 1e-9);
            let end = map.page_end(page);
            assert!(end - map.page_top(page) <= 800.0 + 1e-6);
            // Boundaries must be line bottoms from the input.
            assert!(lines.iter().any(|entry| (entry.bottom - end).abs() < 1e-9) || end == content);
            expected_start = end;
        }
        assert!((map.page_end(map.page_count() - 1) - content).abs() < 1e-9);
        assert!(!map.clipped);
    }

    #[test]
    fn a_line_that_would_straddle_the_limit_is_pushed_to_the_next_page() {
        // Page height 120, lines 50 px tall: two lines fit (100), the third
        // (100..150) would straddle -> page 2 starts at 100, never at 120.
        let lines = vec![
            line(0.0, 50.0, 0),
            line(50.0, 100.0, 0),
            line(100.0, 150.0, 0),
        ];
        let map = build_page_map(&lines, &[], 150.0, 120.0);
        assert_eq!(map.page_count(), 2);
        assert_eq!(map.page_top(1), 100.0);
        assert_eq!(map.page_end(0), 100.0);
    }

    #[test]
    fn blank_gap_taller_than_a_page_is_split_at_the_limit() {
        let lines = [line(0.0, 50.0, 0), line(300.0, 350.0, 1)];
        let map = build_page_map(&lines, &[], 350.0, 100.0);
        assert!(map.page_count() >= 3);
        // No page start lands inside a line.
        for page in 0..map.page_count() {
            let start = map.page_top(page);
            assert!(start < 0.01 || lines.iter().all(|entry| (entry.top - start).abs() > 1e-9));
        }
        assert!((map.page_end(map.page_count() - 1) - 350.0).abs() < 1e-9);
    }

    #[test]
    fn atomic_boxes_are_kept_whole_when_they_fit() {
        // A 160 px image after 60 px of text in a 200 px page: it fits (60+160=220 >
        // 200) -> image moves whole to page 2.
        let lines = [line(0.0, 60.0, 0), line(220.0, 250.0, 2)];
        let atomics = [atomic(60.0, 220.0, 1)];
        let map = build_page_map(&lines, &atomics, 250.0, 200.0);
        assert_eq!(map.page_top(1), 60.0);
        assert_eq!(map.page_end(0), 60.0);
        assert_eq!(map.page_end(1), 250.0);
        assert!(!map.clipped);
    }

    #[test]
    fn oversized_atomic_marks_clipped_and_does_not_loop() {
        let atomics = [atomic(0.0, 900.0, 0)];
        let map = build_page_map(&[], &atomics, 900.0, 300.0);
        assert!(map.clipped);
        assert_eq!(map.page_count(), 1);
        assert_eq!(map.page_end(0), 900.0);
    }

    #[test]
    fn page_at_clamps_and_handles_boundaries() {
        let lines = [
            line(0.0, 100.0, 0),
            line(100.0, 200.0, 0),
            line(200.0, 300.0, 0),
        ];
        let map = build_page_map(&lines, &[], 300.0, 150.0);
        // 100 px lines in a 150 px window: one line per page.
        assert_eq!(map.page_count(), 3);
        assert_eq!(map.page_at(0.0), 0);
        assert_eq!(map.page_at(99.9), 0);
        assert_eq!(map.page_at(100.0), 1);
        assert_eq!(map.page_at(9_999.0), 2);
    }

    #[test]
    fn hostile_input_is_sanitized() {
        let lines = [
            line(f64::NAN, 10.0, 0),
            line(-5.0, -1.0, 0),
            line(10.0, 10.0, 0),
            line(20.0, 40.0, 0),
        ];
        let map = build_page_map(&lines, &[], f64::INFINITY, -3.0);
        assert!(map.page_count() >= 1);
        assert!(map.page_height >= 120.0);
        assert!(map.page_height.is_finite());
        assert!((map.page_end(0) - 40.0).abs() < 1e-9);
    }

    #[test]
    fn map_is_monotonic_and_covers_all_content() {
        let mut lines = Vec::new();
        let mut top = 0.0;
        for index in 0..200 {
            let height = 18.0 + (index % 5) as f64 * 3.3;
            lines.push(line(top, top + height, u32::try_from(index).unwrap_or(0)));
            top += height + 4.0;
        }
        let map = build_page_map(&lines, &[], top, 700.0);
        let mut previous = 0.0;
        for page in 0..map.page_count() {
            assert!(map.page_top(page) >= previous - 1e-9);
            assert!(map.page_end(page) > map.page_top(page) - 1e-9);
            previous = map.page_end(page);
        }
        assert!((map.page_end(map.page_count() - 1) - top).abs() < 1e-9);
    }
}
