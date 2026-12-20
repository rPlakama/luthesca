//! Virtualized library grid calculator (§A.1.7).
//!
//! The JS shell keeps a scroll container whose height is [`GridWindow::total_height`]
//! and mounts only the cards returned for the current scroll offset, so even a
//! 25 000-work library keeps ~30–50 DOM nodes alive. This module does the pure
//! arithmetic: responsive M3 card sizing (minimum cover width + aspect ratio),
//! column count, row bucketing, overscan and absolute `(x, y)` coordinates.
//!
//! Coordinates are **content-space** pixels: `y` already includes the scroll
//! offset, so JS can absolutely position cards inside a spacer element or use
//! them for `transform: translate(...)` without subtracting `scrollTop`.
//!
//! All inputs are sanitized (`NaN`, infinities, negative viewports and
//! overscroll are clamped), and `total_items == 0` yields an empty window.

/// Layout knobs for the responsive cover grid.
///
/// Values mirror the M3 Expressive library grid: `168 px` minimum cover width,
/// `3:2` card aspect (cover + caption), `12 px` gaps and `16 px` page padding,
/// two rows of overscan, at most eight columns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridConfig {
    /// Smallest card width the breakpoint allows before dropping a column.
    pub min_card_width: f64,
    /// Card height divided by card width (cover + caption block).
    pub card_aspect: f64,
    /// Horizontal **and** vertical gutter between cards.
    pub gap: f64,
    /// Outer padding on every side of the scroll content.
    pub padding: f64,
    /// Extra rows mounted above and below the viewport for fast scrolling.
    pub overscan_rows: u32,
    /// Responsive column cap for very wide windows.
    pub max_columns: u32,
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            min_card_width: 168.0,
            card_aspect: 1.5,
            gap: 12.0,
            padding: 16.0,
            overscan_rows: 2,
            max_columns: 8,
        }
    }
}

impl GridConfig {
    /// Builds a configuration; values are clamped by [`GridConfig::sanitized`]
    /// when a layout is computed.
    #[must_use]
    pub const fn new(
        min_card_width: f64,
        card_aspect: f64,
        gap: f64,
        padding: f64,
        overscan_rows: u32,
        max_columns: u32,
    ) -> Self {
        Self {
            min_card_width,
            card_aspect,
            gap,
            padding,
            overscan_rows,
            max_columns,
        }
    }

    /// Clamps every knob into a physically meaningful range so hostile or
    /// stale JS values can never produce `NaN` geometry.
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            min_card_width: finite_or(self.min_card_width, 168.0).clamp(48.0, 1024.0),
            card_aspect: finite_or(self.card_aspect, 1.5).clamp(0.5, 4.0),
            gap: finite_or(self.gap, 12.0).clamp(0.0, 128.0),
            padding: finite_or(self.padding, 16.0).clamp(0.0, 256.0),
            overscan_rows: self.overscan_rows.min(64),
            max_columns: self.max_columns.clamp(1, 24),
        }
    }
}

/// The visible slice of the library grid at one scroll offset.
#[derive(Debug, Clone, PartialEq)]
pub struct GridWindow {
    start: u32,
    end: u32,
    columns: u32,
    rows: u32,
    card_width: f64,
    card_height: f64,
    total_height: f64,
    first_visible_row: u32,
    last_visible_row: u32,
    /// Flattened `(x, y)` pairs, one per mounted item, in item order.
    positions: Vec<f64>,
}

impl GridWindow {
    /// Index of the first mounted card (inclusive).
    #[must_use]
    pub const fn start(&self) -> u32 {
        self.start
    }

    /// Index one past the last mounted card (exclusive).
    #[must_use]
    pub const fn end(&self) -> u32 {
        self.end
    }

    /// Number of mounted cards (`end - start`).
    #[must_use]
    pub fn len(&self) -> usize {
        self.positions.len() / 2
    }

    /// Whether no card is mounted (empty library).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Responsive column count for the viewport width.
    #[must_use]
    pub const fn columns(&self) -> u32 {
        self.columns
    }

    /// Total number of grid rows (`ceil(total_items / columns)`).
    #[must_use]
    pub const fn rows(&self) -> u32 {
        self.rows
    }

    /// Rendered card width in CSS pixels.
    #[must_use]
    pub const fn card_width(&self) -> f64 {
        self.card_width
    }

    /// Rendered card height in CSS pixels.
    #[must_use]
    pub const fn card_height(&self) -> f64 {
        self.card_height
    }

    /// Height of the scroll content, for the outer spacer element.
    #[must_use]
    pub const fn total_height(&self) -> f64 {
        self.total_height
    }

    /// First grid row intersecting the viewport (without overscan).
    #[must_use]
    pub const fn first_visible_row(&self) -> u32 {
        self.first_visible_row
    }

    /// Last grid row intersecting the viewport (without overscan).
    #[must_use]
    pub const fn last_visible_row(&self) -> u32 {
        self.last_visible_row
    }

    /// Flattened `[x0, y0, x1, y1, …]` content-space coordinates.
    #[must_use]
    pub fn positions(&self) -> &[f64] {
        &self.positions
    }

    /// `(x, y)` content-space coordinate of the `offset`-th mounted card.
    #[must_use]
    pub fn coord(&self, offset: usize) -> Option<(f64, f64)> {
        let x = *self.positions.get(offset * 2)?;
        let y = *self.positions.get(offset * 2 + 1)?;
        Some((x, y))
    }

    /// Item index of the `offset`-th mounted card.
    #[must_use]
    pub fn index(&self, offset: usize) -> Option<u32> {
        let index = self.start.checked_add(u32::try_from(offset).ok()?)?;
        (index < self.end).then_some(index)
    }
}

/// Computes the mounted window for the given viewport and scroll offset.
///
/// `viewport_width` / `viewport_height` are the scroll container's client
/// dimensions; `scroll_top` is its current vertical scroll offset.
#[must_use]
pub fn layout(
    config: &GridConfig,
    total_items: u32,
    viewport_width: f64,
    viewport_height: f64,
    scroll_top: f64,
) -> GridWindow {
    let config = config.sanitized();
    if total_items == 0 {
        return GridWindow {
            start: 0,
            end: 0,
            columns: 1,
            rows: 0,
            card_width: 0.0,
            card_height: 0.0,
            total_height: 0.0,
            first_visible_row: 0,
            last_visible_row: 0,
            positions: Vec::new(),
        };
    }

    let viewport_width = finite_or(viewport_width, 0.0).max(0.0);
    let viewport_height = finite_or(viewport_height, 0.0).max(0.0);
    let scroll_top = finite_or(scroll_top, 0.0).max(0.0);

    let columns = column_count(&config, viewport_width);
    let rows = total_items.div_ceil(columns);

    let gaps = config.gap * f64::from(columns - 1);
    let usable = (viewport_width - 2.0 * config.padding).max(0.0);
    let card_width = ((usable - gaps) / f64::from(columns)).max(0.0);
    let card_height = card_width * config.card_aspect;
    let row_height = card_height + config.gap;

    let total_height = if row_height > 0.0 {
        2.0 * config.padding + f64::from(rows) * card_height + f64::from(rows - 1) * config.gap
    } else {
        0.0
    };

    let (first_visible_row, last_visible_row) = visible_rows(
        rows,
        row_height,
        config.padding,
        scroll_top,
        viewport_height,
    );
    let start_row = first_visible_row.saturating_sub(config.overscan_rows);
    let end_row = last_visible_row
        .saturating_add(config.overscan_rows)
        .min(rows - 1);
    let start = start_row * columns;
    let end = total_items.min((end_row + 1) * columns);

    let mut positions = Vec::with_capacity((end - start) as usize * 2);
    for index in start..end {
        let row = index / columns;
        let column = index % columns;
        positions.push(config.padding + f64::from(column) * (card_width + config.gap));
        positions.push(config.padding + f64::from(row) * row_height);
    }

    GridWindow {
        start,
        end,
        columns,
        rows,
        card_width,
        card_height,
        total_height,
        first_visible_row,
        last_visible_row,
        positions,
    }
}

/// Responsive column count for one viewport width.
fn column_count(config: &GridConfig, viewport_width: f64) -> u32 {
    let usable = (viewport_width - 2.0 * config.padding).max(0.0);
    let stride = config.min_card_width + config.gap;
    if stride <= 0.0 {
        return config.max_columns;
    }
    let fitted = ((usable + config.gap) / stride).floor();
    let columns = if fitted.is_finite() && fitted >= 1.0 {
        // `fitted` is a small positive count; the clamp keeps the cast safe.
        fitted.min(f64::from(config.max_columns)) as u32
    } else {
        1
    };
    columns.clamp(1, config.max_columns)
}

/// First and last grid row intersecting the viewport (inclusive).
fn visible_rows(
    rows: u32,
    row_height: f64,
    padding: f64,
    scroll_top: f64,
    viewport_height: f64,
) -> (u32, u32) {
    if rows == 0 || row_height <= 0.0 {
        return (0, 0);
    }
    let last_row = rows - 1;
    let top = (scroll_top - padding).max(0.0);
    let bottom = (scroll_top + viewport_height - padding).max(0.0);
    let first = row_at(top, row_height).min(last_row);
    let last = row_at(bottom, row_height).min(last_row).max(first);
    (first, last)
}

/// Row index containing content-space `offset` (clamped for absurd values).
fn row_at(offset: f64, row_height: f64) -> u32 {
    let row = (offset / row_height).floor();
    if !row.is_finite() || row <= 0.0 {
        return 0;
    }
    // Grids are far smaller than u32::MAX rows; the cast saturates on overflow.
    row.min(f64::from(u32::MAX)) as u32
}

/// Replaces `NaN`/infinities with a fallback while keeping valid values.
fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Desktop §B.1.2 breakpoint from T4.3's browser gate.
    const DESKTOP: (f64, f64) = (1440.0, 900.0);
    /// Mobile §B.1.2 breakpoint from T4.3's browser gate.
    const MOBILE: (f64, f64) = (390.0, 844.0);

    #[test]
    fn desktop_layout_has_seven_columns() {
        let window = layout(&GridConfig::default(), 25_000, DESKTOP.0, DESKTOP.1, 0.0);
        assert_eq!(window.columns(), 7);
        assert!(window.card_width() > 150.0);
        let expected_aspect = window.card_height() / window.card_width();
        assert!((expected_aspect - 1.5).abs() < 1e-9);
    }

    #[test]
    fn mobile_layout_drops_to_two_columns() {
        let window = layout(&GridConfig::default(), 100, MOBILE.0, MOBILE.1, 0.0);
        assert_eq!(window.columns(), 2);
        assert!(window.card_width() >= 160.0);
    }

    #[test]
    fn maximum_columns_cap_is_respected() {
        let window = layout(&GridConfig::default(), 1_000, 4_000.0, 900.0, 0.0);
        assert_eq!(window.columns(), 8);
    }

    #[test]
    fn top_of_list_mounts_the_first_rows() {
        let window = layout(&GridConfig::default(), 500, DESKTOP.0, DESKTOP.1, 0.0);
        assert_eq!(window.start(), 0);
        assert!(window.end() > 0);
        assert!(window.end() < 500);
        assert_eq!((window.first_visible_row(), window.last_visible_row()), {
            (0, window.last_visible_row())
        });
    }

    #[test]
    fn middle_scroll_mounts_the_visible_slice() {
        let window = layout(
            &GridConfig::default(),
            25_000,
            DESKTOP.0,
            DESKTOP.1,
            4_000.0,
        );
        // 7 columns * ~298 px rows: row 13..16 is visible, overscan adds two
        // rows above and below, so ~56 cards (well under the 60-node budget).
        assert!(window.start() > 0);
        assert!(window.start() < window.end());
        assert!(window.len() <= 60, "mounted {} cards", window.len());
        assert_eq!(window.start() % window.columns(), 0);
    }

    #[test]
    fn bottom_clamps_to_the_last_item() {
        let window = layout(&GridConfig::default(), 25_000, DESKTOP.0, DESKTOP.1, 1e9);
        assert_eq!(window.end(), 25_000);
        assert!(window.start() < window.end());
        let last = window.len() - 1;
        let (_, y) = window.coord(last).expect("last coordinate");
        assert!(y + window.card_height() <= window.total_height() + 1e-6);
    }

    #[test]
    fn small_libraries_mount_everything() {
        let window = layout(&GridConfig::default(), 5, DESKTOP.0, DESKTOP.1, 0.0);
        assert_eq!(window.start(), 0);
        assert_eq!(window.end(), 5);
        assert_eq!(window.len(), 5);
        assert!(window.total_height() > 0.0);
    }

    #[test]
    fn empty_library_has_no_geometry() {
        let window = layout(&GridConfig::default(), 0, DESKTOP.0, DESKTOP.1, 0.0);
        assert!(window.is_empty());
        assert_eq!(window.len(), 0);
        assert_eq!(window.start(), 0);
        assert_eq!(window.end(), 0);
        assert!(window.coord(0).is_none());
    }

    #[test]
    fn positions_are_ordered_and_inside_the_content_box() {
        let window = layout(
            &GridConfig::default(),
            25_000,
            DESKTOP.0,
            DESKTOP.1,
            2_000.0,
        );
        assert_eq!(window.positions().len(), window.len() * 2);
        let mut previous_y = f64::NEG_INFINITY;
        for offset in 0..window.len() {
            let (x, y) = window.coord(offset).expect("coordinate");
            assert!(x >= 0.0 && x + window.card_width() <= DESKTOP.0 + 1e-6);
            assert!(y >= 0.0 && y + window.card_height() <= window.total_height() + 1e-6);
            assert!(y >= previous_y, "items must be non-decreasing in y");
            previous_y = y;
        }
    }

    #[test]
    fn coordinates_follow_the_column_grid() {
        let window = layout(&GridConfig::default(), 100, DESKTOP.0, DESKTOP.1, 0.0);
        let config = GridConfig::default();
        let (x0, y0) = window.coord(0).expect("first");
        let (x1, y1) = window.coord(1).expect("second");
        assert!((x0 - config.padding).abs() < 1e-9);
        assert!((y0 - config.padding).abs() < 1e-9);
        assert!((x1 - x0 - window.card_width() - config.gap).abs() < 1e-9);
        assert!((y1 - y0).abs() < 1e-9, "same row keeps the same y");
        let (x7, y7) = window.coord(7).expect("eighth");
        assert!((x7 - config.padding).abs() < 1e-9);
        assert!((y7 - y0 - window.card_height() - config.gap).abs() < 1e-9);
    }

    #[test]
    fn overscroll_below_zero_clamps_to_the_top() {
        let window = layout(&GridConfig::default(), 1_000, DESKTOP.0, DESKTOP.1, -500.0);
        assert_eq!(window.start(), 0);
        assert_eq!(window.first_visible_row(), 0);
    }

    #[test]
    fn hostile_inputs_never_produce_nan_geometry() {
        let config = GridConfig::new(f64::NAN, f64::INFINITY, -4.0, f64::NAN, 99, 0);
        let window = layout(&config, 42, f64::NAN, -10.0, f64::INFINITY);
        assert!(window.card_width().is_finite());
        assert!(window.card_height().is_finite());
        assert!(window.total_height().is_finite());
        assert!(window.positions().iter().all(|value| value.is_finite()));
        assert!(window.columns() >= 1);
        assert_eq!(
            window.len(),
            window.end() as usize - window.start() as usize
        );
    }

    #[test]
    fn index_maps_mounted_offsets_back_to_items() {
        let window = layout(
            &GridConfig::default(),
            25_000,
            DESKTOP.0,
            DESKTOP.1,
            9_000.0,
        );
        assert_eq!(window.index(0), Some(window.start()));
        assert_eq!(window.index(window.len()), None);
        let last = window.len() - 1;
        assert_eq!(window.index(last), Some(window.end() - 1));
    }
}
