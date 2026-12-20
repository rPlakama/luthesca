//! Page-fit / DPR geometry calculator (`reader_manga`, §A.1.7).
//!
//! The canvas backing store is sized in **device pixels** (`CSS × DPR`) while a
//! page is positioned in **CSS pixels**; this module owns that conversion so
//! the reader never guesses. It covers four fit modes, single pages and
//! double-spread panes, and clamps every value so hostile DPR/viewport values
//! can never produce `NaN` geometry or an oversized canvas.
//!
//! All returned rectangles are centered inside the available area; negative
//! offsets are intentional for `FitWidth`/`ActualSize` when the page is taller
//! than the stage (the reader pans vertically).

/// Smallest supported `devicePixelRatio` (defensive fallback).
pub const MIN_DPR: f64 = 0.5;
/// Largest supported `devicePixelRatio` (mobile 3× and desktop 4× are common;
/// 8× covers browser zoom quirks).
pub const MAX_DPR: f64 = 8.0;
/// Canvas backing-store dimension ceiling (browsers refuse/allocate-lazily past
/// this; §T4 image-bomb spirit: never request an unbounded surface).
pub const MAX_CANVAS_EDGE: f64 = 16384.0;
/// Gap between the two pages of a spread, in CSS pixels.
pub const SPREAD_GAP_CSS: f64 = 8.0;

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

/// How a page is scaled into the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FitMode {
    /// Entire page visible, aspect preserved (default reader mode).
    #[default]
    Contain,
    /// Page width fills the stage; vertical panning for the rest.
    FitWidth,
    /// Page height fills the stage; horizontal panning for the rest.
    FitHeight,
    /// 1 bitmap pixel = 1 device pixel (no resampling, maps via DPR).
    ActualSize,
}

impl FitMode {
    /// Stable discriminants shared with JS (`0 = contain`, `1 = width`,
    /// `2 = height`, `3 = actual`).
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::FitWidth,
            2 => Self::FitHeight,
            3 => Self::ActualSize,
            _ => Self::Contain,
        }
    }

    /// JS-facing discriminant.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Contain => 0,
            Self::FitWidth => 1,
            Self::FitHeight => 2,
            Self::ActualSize => 3,
        }
    }
}

/// Stage viewport in CSS pixels plus the device pixel ratio.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageViewport {
    /// Stage width in CSS pixels.
    pub width: f64,
    /// Stage height in CSS pixels.
    pub height: f64,
    /// `window.devicePixelRatio`.
    pub dpr: f64,
}

impl Default for PageViewport {
    fn default() -> Self {
        Self {
            width: 1280.0,
            height: 800.0,
            dpr: 1.0,
        }
    }
}

impl PageViewport {
    /// Builds a viewport (sanitized lazily by [`PageViewport::sanitized`]).
    #[must_use]
    pub const fn new(width: f64, height: f64, dpr: f64) -> Self {
        Self { width, height, dpr }
    }

    /// Clamps dimensions/DPR into physically meaningful ranges.
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            width: finite_or(self.width, 1280.0).clamp(1.0, MAX_CANVAS_EDGE),
            height: finite_or(self.height, 800.0).clamp(1.0, MAX_CANVAS_EDGE),
            dpr: finite_or(self.dpr, 1.0).clamp(MIN_DPR, MAX_DPR),
        }
    }
}

/// Resolved page rectangle + canvas sizing for one decode.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageFit {
    /// Left offset in CSS pixels relative to the stage (pane) origin.
    pub css_x: f64,
    /// Top offset in CSS pixels relative to the stage (pane) origin.
    pub css_y: f64,
    /// Rendered page width in CSS pixels.
    pub css_width: f64,
    /// Rendered page height in CSS pixels.
    pub css_height: f64,
    /// Bitmap pixels → CSS pixels scale.
    pub scale: f64,
    /// Bitmap pixels → device pixels scale (`scale * dpr`).
    pub device_scale: f64,
    /// Canvas backing-store width in device pixels.
    pub canvas_width: u32,
    /// Canvas backing-store height in device pixels.
    pub canvas_height: u32,
}

impl PageFit {
    /// Device-pixel rectangle as `[x, y, width, height]` for `drawImage`.
    #[must_use]
    pub fn device_rect(&self, dpr: f64) -> [f64; 4] {
        let dpr = finite_or(dpr, 1.0).clamp(MIN_DPR, MAX_DPR);
        [
            self.css_x * dpr,
            self.css_y * dpr,
            self.css_width * dpr,
            self.css_height * dpr,
        ]
    }
}

fn canvas_edges(viewport: &PageViewport) -> (u32, u32) {
    let width = (viewport.width * viewport.dpr)
        .round()
        .clamp(1.0, MAX_CANVAS_EDGE);
    let height = (viewport.height * viewport.dpr)
        .round()
        .clamp(1.0, MAX_CANVAS_EDGE);
    (width as u32, height as u32)
}

fn scale_for(bitmap_width: f64, bitmap_height: f64, viewport: &PageViewport, mode: FitMode) -> f64 {
    if bitmap_width <= 0.0 || bitmap_height <= 0.0 {
        return 0.0;
    }
    match mode {
        FitMode::Contain => (viewport.width / bitmap_width).min(viewport.height / bitmap_height),
        FitMode::FitWidth => viewport.width / bitmap_width,
        FitMode::FitHeight => viewport.height / bitmap_height,
        FitMode::ActualSize => 1.0 / viewport.dpr,
    }
}

fn resolve(
    bitmap_width: u32,
    bitmap_height: u32,
    viewport: PageViewport,
    mode: FitMode,
) -> PageFit {
    let viewport = viewport.sanitized();
    let bitmap_width = f64::from(bitmap_width);
    let bitmap_height = f64::from(bitmap_height);
    let scale =
        finite_or(scale_for(bitmap_width, bitmap_height, &viewport, mode), 0.0).clamp(0.0, 16.0);
    let css_width = finite_or(bitmap_width * scale, 0.0);
    let css_height = finite_or(bitmap_height * scale, 0.0);
    let (canvas_width, canvas_height) = canvas_edges(&viewport);
    PageFit {
        css_x: (viewport.width - css_width) / 2.0,
        css_y: (viewport.height - css_height) / 2.0,
        css_width,
        css_height,
        scale,
        device_scale: scale * viewport.dpr,
        canvas_width,
        canvas_height,
    }
}

/// Fits one bitmap into the whole stage.
#[must_use]
pub fn fit_page(
    bitmap_width: u32,
    bitmap_height: u32,
    viewport: PageViewport,
    mode: FitMode,
) -> PageFit {
    resolve(bitmap_width, bitmap_height, viewport, mode)
}

/// Width of one spread pane for the given **CSS** stage width.
///
/// The stage is split in half around [`SPREAD_GAP_CSS`]; the pane never
/// collapses below `1 px`.
#[must_use]
pub fn spread_pane_width(viewport_width: f64) -> f64 {
    let width = finite_or(viewport_width, 1280.0).clamp(1.0, MAX_CANVAS_EDGE);
    ((width - SPREAD_GAP_CSS) / 2.0).max(1.0)
}

/// Fits one bitmap into a half-width spread pane (offsets are pane-relative;
/// the reader adds `0` for the first page and `pane + gap` for the second).
#[must_use]
pub fn fit_spread(
    bitmap_width: u32,
    bitmap_height: u32,
    viewport: PageViewport,
    mode: FitMode,
) -> PageFit {
    let viewport = viewport.sanitized();
    let pane = spread_pane_width(viewport.width);
    resolve(
        bitmap_width,
        bitmap_height,
        PageViewport::new(pane, viewport.height, viewport.dpr),
        mode,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f64, expected: f64) -> bool {
        (actual - expected).abs() <= 1e-6
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!(close(actual, expected), "expected {expected}, got {actual}");
    }

    const BITMAP: (u32, u32) = (1000, 1500); // 2:3 portrait page
    const STAGE: (f64, f64) = (1000.0, 800.0);

    #[test]
    fn contain_fit_at_dpr_one() {
        let fit = fit_page(
            BITMAP.0,
            BITMAP.1,
            PageViewport::new(STAGE.0, STAGE.1, 1.0),
            FitMode::Contain,
        );
        assert_close(fit.scale, 800.0 / 1500.0);
        assert_close(fit.css_width, 1000.0 * 800.0 / 1500.0);
        assert_close(fit.css_height, 800.0);
        assert_close(fit.css_x, (1000.0 - 1000.0 * 800.0 / 1500.0) / 2.0);
        assert_close(fit.css_y, 0.0);
        assert_close(fit.device_scale, fit.scale);
        assert_eq!((fit.canvas_width, fit.canvas_height), (1000, 800));
    }

    #[test]
    fn contain_fit_at_dpr_two_and_three() {
        for dpr in [2.0_f64, 3.0] {
            let fit = fit_page(
                BITMAP.0,
                BITMAP.1,
                PageViewport::new(STAGE.0, STAGE.1, dpr),
                FitMode::Contain,
            );
            // CSS geometry is DPR-independent; only the backing store and the
            // device draw scale change.
            assert_close(fit.scale, 800.0 / 1500.0);
            assert_close(fit.css_height, 800.0);
            assert_close(fit.device_scale, fit.scale * dpr);
            assert_eq!(
                (fit.canvas_width, fit.canvas_height),
                (
                    (STAGE.0 * dpr).round() as u32,
                    (STAGE.1 * dpr).round() as u32
                )
            );
        }
        let retina = fit_page(
            BITMAP.0,
            BITMAP.1,
            PageViewport::new(STAGE.0, STAGE.1, 2.0),
            FitMode::Contain,
        );
        let rect = retina.device_rect(2.0);
        assert_close(rect[2], retina.css_width * 2.0);
        assert_close(rect[3], retina.css_height * 2.0);
    }

    #[test]
    fn fit_width_and_fit_height_modes() {
        let width = fit_page(
            BITMAP.0,
            BITMAP.1,
            PageViewport::new(STAGE.0, STAGE.1, 1.0),
            FitMode::FitWidth,
        );
        assert_close(width.scale, 1.0);
        assert_close(width.css_height, 1500.0);
        assert_close(width.css_y, (800.0 - 1500.0) / 2.0);
        let height = fit_page(
            BITMAP.0,
            BITMAP.1,
            PageViewport::new(STAGE.0, STAGE.1, 1.0),
            FitMode::FitHeight,
        );
        assert_close(height.scale, 800.0 / 1500.0);
    }

    #[test]
    fn actual_size_maps_bitmap_pixels_to_device_pixels() {
        let fit = fit_page(
            BITMAP.0,
            BITMAP.1,
            PageViewport::new(STAGE.0, STAGE.1, 2.0),
            FitMode::ActualSize,
        );
        assert_close(fit.scale, 0.5);
        assert_close(fit.device_scale, 1.0);
        assert_close(fit.css_width, 500.0);
        assert_close(fit.css_height, 750.0);
    }

    #[test]
    fn spread_panes_split_the_stage() {
        let viewport = PageViewport::new(STAGE.0, STAGE.1, 1.0);
        let pane = spread_pane_width(STAGE.0);
        assert_close(pane, (1000.0 - SPREAD_GAP_CSS) / 2.0);
        let fit = fit_spread(BITMAP.0, BITMAP.1, viewport, FitMode::Contain);
        assert_close(fit.scale, pane / 1000.0);
        assert_close(fit.css_width, pane);
        assert_close(fit.css_x, 0.0);
        assert_close(fit.css_y, (800.0 - 1500.0 * (pane / 1000.0)) / 2.0);
    }

    #[test]
    fn tiny_and_zero_bitmaps_stay_finite() {
        let fit = fit_page(
            0,
            0,
            PageViewport::new(STAGE.0, STAGE.1, 1.0),
            FitMode::Contain,
        );
        assert_close(fit.scale, 0.0);
        assert_close(fit.css_width, 0.0);
        assert!(fit.css_x.is_finite() && fit.css_y.is_finite());
        assert_eq!(fit.canvas_width, 1000);
    }

    #[test]
    fn hostile_viewports_are_clamped() {
        let viewport = PageViewport::new(f64::NAN, -50.0, 0.0).sanitized();
        assert!(viewport.width.is_finite() && viewport.width >= 1.0);
        assert!(viewport.height.is_finite() && viewport.height >= 1.0);
        assert_close(viewport.dpr, MIN_DPR);
        let huge = fit_page(
            4000,
            4000,
            PageViewport::new(1e9, 1e9, 99.0),
            FitMode::Contain,
        );
        assert!(huge.canvas_width <= MAX_CANVAS_EDGE as u32);
        assert!(huge.canvas_height <= MAX_CANVAS_EDGE as u32);
        assert!(huge.css_x.is_finite() && huge.css_y.is_finite());
    }

    #[test]
    fn fit_mode_roundtrip() {
        for mode in [
            FitMode::Contain,
            FitMode::FitWidth,
            FitMode::FitHeight,
            FitMode::ActualSize,
        ] {
            assert_eq!(FitMode::from_u8(mode.as_u8()), mode);
        }
        assert_eq!(FitMode::from_u8(200), FitMode::Contain);
    }

    #[test]
    fn center_anchors_are_centered() {
        for dpr in [1.0_f64, 2.0, 3.0] {
            let viewport = PageViewport::new(1440.0, 900.0, dpr);
            let fit = fit_page(1080, 1920, viewport, FitMode::Contain);
            assert_close(fit.css_x + fit.css_width / 2.0, viewport.width / 2.0);
            assert_close(fit.css_y + fit.css_height / 2.0, viewport.height / 2.0);
        }
    }
}
