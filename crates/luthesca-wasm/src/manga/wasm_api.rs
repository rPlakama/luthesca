//! `wasm-bindgen` surface of the manga/PDF canvas engine (`reader_manga`).
//!
//! Consumed by `web/js/worker.js` (ring prefetcher / bitmap budget / spread
//! pairing / crop / night LUT) and `web/js/reader_manga.js` (camera math). The
//! bindings are deliberately thin wrappers over the native-tested modules above;
//! no logic lives here that is not covered by a native unit test.
//!
//! All JS-facing names are documented in the crate root table ([`crate::manga`]).
//! The Worker loads the package through the `--target web` glue and falls back
//! to an equivalent JS implementation when WebAssembly is unavailable.

use wasm_bindgen::prelude::*;

use super::budget::BitmapBudget;
use super::crop::{self, DEFAULT_CROP_PADDING, DEFAULT_CROP_THRESHOLD};
use super::geometry::{FitMode, PageViewport, fit_page, fit_spread};
use super::lut::NightLut as CoreNightLut;
use super::prefetch::prefetch_plan;
use super::spread::{PairingConfig, ReadingDirection, SpreadMode, page_is_wide, spread_for};
use super::transform::{Camera, CameraLimits};

fn bytes_or_zero(value: f64) -> u64 {
    if value.is_finite() && value > 0.0 {
        value as u64
    } else {
        0
    }
}

fn positive_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

fn pairing(mode: u8, direction: u8, cover_alone: bool) -> PairingConfig {
    PairingConfig::new(
        SpreadMode::from_u8(mode),
        ReadingDirection::from_u8(direction),
        cover_alone,
        true,
    )
}

/* ------------------------------------------------------------------------- */
/* Ring prefetcher + decoded-bitmap budget                                   */
/* ------------------------------------------------------------------------- */

/// Stateful ring prefetcher + `< 150 MiB` LRU bitmap budget.
///
/// The Worker creates one instance per work, calls [`MangaRing::set_page`] on
/// every seek, reads [`MangaRing::window`] / [`MangaRing::priority`] to drive
/// fetches, and passes every decoded bitmap through [`MangaRing::insert`]:
/// the returned page indices are the ones whose `bitmap.close()` must be called.
#[wasm_bindgen]
pub struct MangaRing {
    budget: BitmapBudget,
    page_count: u32,
    current: u32,
    config: PairingConfig,
}

#[wasm_bindgen]
impl MangaRing {
    /// `ceiling_bytes <= 0` falls back to the §A.1.7 150 MiB ceiling.
    #[wasm_bindgen(constructor)]
    pub fn new(page_count: u32, ceiling_bytes: f64) -> Self {
        let ceiling = bytes_or_zero(ceiling_bytes);
        let budget = if ceiling == 0 {
            BitmapBudget::default()
        } else {
            BitmapBudget::new(ceiling)
        };
        Self {
            budget,
            page_count,
            current: 0,
            config: PairingConfig::default(),
        }
    }

    /// Updates the work length (metadata may arrive after `init`).
    pub fn set_page_count(&mut self, page_count: u32) {
        self.page_count = page_count;
        if page_count == 0 {
            self.current = 0;
        } else {
            self.current = self.current.min(page_count - 1);
        }
    }

    /// Number of pages in the work.
    #[wasm_bindgen(getter)]
    pub fn page_count(&self) -> u32 {
        self.page_count
    }

    /// Current page (0-based), clamped to the work.
    #[wasm_bindgen(getter)]
    pub fn current(&self) -> u32 {
        self.current
    }

    /// Moves the prefetch ring to `page` and returns the pages whose
    /// `bitmap.close()` should run because they left the ring window.
    pub fn set_page(&mut self, page: u32) -> Vec<u32> {
        self.current = if self.page_count == 0 {
            0
        } else {
            page.min(self.page_count - 1)
        };
        self.evict_outside()
    }

    /// Closes bitmaps outside the active ring window.
    pub fn evict_outside(&mut self) -> Vec<u32> {
        let window = self.window();
        self.budget.evict_outside(&window)
    }

    /// Ring window `[p-1 ..= p+4]` clipped to the work.
    pub fn window(&self) -> Vec<u32> {
        prefetch_plan(self.current, self.page_count, self.config).window
    }

    /// Decode/fetch order (current page excluded).
    pub fn priority(&self) -> Vec<u32> {
        prefetch_plan(self.current, self.page_count, self.config).priority
    }

    /// Read-order page indices of the spread containing `page`; `wide` is a
    /// per-page flag array (`1` = double-page scan) that may be shorter than the
    /// work (unknown pages are treated as normal).
    pub fn spread(&self, page: u32, wide: &[u8]) -> Vec<u32> {
        let is_wide = |candidate: u32| wide.get(candidate as usize).is_some_and(|flag| *flag != 0);
        spread_for(page, self.page_count, self.config, is_wide).read
    }

    /// `true` when the page is a double-page scan (`width > height * 1.15`).
    pub fn is_wide_page(&self, width: u32, height: u32) -> bool {
        page_is_wide(width, height)
    }

    /// Registers one decoded bitmap. The returned page indices must be closed.
    ///
    /// The page is only resident afterwards when the bitmap fits the ceiling;
    /// the Worker checks [`MangaRing::contains`] to detect rejection.
    pub fn insert(&mut self, page: u32, bytes: f64) -> Vec<u32> {
        let window = self.window();
        let bytes = bytes_or_zero(bytes);
        let outcome = self.budget.insert(page, bytes, &window, self.current);
        outcome.evicted
    }

    /// Marks a page as most-recently-used (it was painted).
    pub fn touch(&mut self, page: u32) {
        self.budget.touch(page);
    }

    /// Trims the budget to the ceiling, returning pages to close.
    pub fn evict(&mut self) -> Vec<u32> {
        let window = self.window();
        self.budget.evict_until_fit(&window, self.current)
    }

    /// Removes one page from accounting (bitmap already closed).
    pub fn remove(&mut self, page: u32) -> bool {
        self.budget.remove(page)
    }

    /// `true` when the page's bitmap is resident.
    pub fn contains(&self, page: u32) -> bool {
        self.budget.contains(page)
    }

    /// Decoded bytes currently accounted to resident bitmaps.
    pub fn bytes_used(&self) -> f64 {
        self.budget.used() as f64
    }

    /// Active decoded-bitmap ceiling in bytes.
    pub fn bytes_ceiling(&self) -> f64 {
        self.budget.ceiling() as f64
    }

    /// Resident pages (insertion order).
    pub fn resident(&self) -> Vec<u32> {
        self.budget.resident()
    }

    /// Changes the ceiling at runtime (e.g. a memory-pressure profile).
    pub fn set_ceiling(&mut self, bytes: f64) {
        let ceiling = bytes_or_zero(bytes);
        if ceiling > 0 {
            self.budget.set_ceiling(ceiling);
        }
    }

    /// Updates the layout mode (`0 = single`, `1 = double`, `2 = webtoon`).
    pub fn set_mode(&mut self, mode: u8) {
        self.config.mode = SpreadMode::from_u8(mode);
    }

    /// Updates the reading direction (`0 = ltr`, `1 = rtl`, `2 = webtoon`).
    pub fn set_direction(&mut self, direction: u8) {
        self.config.direction = ReadingDirection::from_u8(direction);
    }

    /// Toggles the cover-page offset for double spreads.
    pub fn set_cover_alone(&mut self, cover_alone: bool) {
        self.config.cover_alone = cover_alone;
    }
}

/* ------------------------------------------------------------------------- */
/* Spring pan / pinch-zoom camera                                            */
/* ------------------------------------------------------------------------- */

/// Spring pan/pinch-zoom camera used by the 60/120 fps render loop.
#[wasm_bindgen]
pub struct PageCamera {
    camera: Camera,
}

#[wasm_bindgen]
impl PageCamera {
    /// Identity camera (1× zoom, centered).
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            camera: Camera::new(),
        }
    }

    /// Current zoom factor.
    #[wasm_bindgen(getter)]
    pub fn zoom(&self) -> f64 {
        self.camera.zoom()
    }

    /// Current horizontal pan in CSS pixels.
    #[wasm_bindgen(getter)]
    pub fn pan_x(&self) -> f64 {
        self.camera.pan().0
    }

    /// Current vertical pan in CSS pixels.
    #[wasm_bindgen(getter)]
    pub fn pan_y(&self) -> f64 {
        self.camera.pan().1
    }

    /// Sets zoom immediately (clamped to `[1, 8]`).
    pub fn set_zoom(&mut self, zoom: f64) {
        self.camera.set_zoom(zoom);
    }

    /// Sets pan immediately (call `clamp` afterwards).
    pub fn set_pan(&mut self, x: f64, y: f64) {
        self.camera.set_pan(x, y);
    }

    /// Adds a drag delta in CSS pixels.
    pub fn pan_by(&mut self, dx: f64, dy: f64) {
        self.camera.pan_by(dx, dy);
    }

    /// Starts an inertia fling (CSS px/s).
    pub fn fling(&mut self, velocity_x: f64, velocity_y: f64) {
        self.camera.fling(velocity_x, velocity_y);
    }

    /// Pinch/ctrl-wheel zoom keeping `(anchor_x, anchor_y)` fixed.
    pub fn zoom_at(&mut self, factor: f64, anchor_x: f64, anchor_y: f64) {
        self.camera.zoom_at(factor, anchor_x, anchor_y);
    }

    /// Advances the spring by `dt_ms` milliseconds; returns `true` while moving.
    pub fn step(&mut self, dt_ms: f64) -> bool {
        let dt = if dt_ms.is_finite() {
            dt_ms / 1000.0
        } else {
            0.0
        };
        self.camera.step(dt)
    }

    /// Clamps pan so the artwork cannot leave the stage.
    pub fn clamp(
        &mut self,
        content_width: f64,
        content_height: f64,
        viewport_width: f64,
        viewport_height: f64,
    ) {
        self.camera.clamp(CameraLimits::new(
            content_width,
            content_height,
            viewport_width,
            viewport_height,
        ));
    }

    /// CSS `matrix(a, b, c, d, e, f)` values.
    pub fn matrix(&self) -> Vec<f64> {
        self.camera.matrix().to_vec()
    }

    /// Returns to identity (1×, centered).
    pub fn reset(&mut self) {
        self.camera.reset();
    }
}

impl Default for PageCamera {
    fn default() -> Self {
        Self::new()
    }
}

/* ------------------------------------------------------------------------- */
/* Warm-night LUT                                                            */
/* ------------------------------------------------------------------------- */

/// Warm-night color-grading LUT (identity when `strength == 0`).
#[wasm_bindgen]
pub struct NightLut {
    lut: CoreNightLut,
}

#[wasm_bindgen]
impl NightLut {
    /// Builds a LUT from `strength` (`0..=1`) and `warmth` (`-1..=1`).
    #[wasm_bindgen(constructor)]
    pub fn new(strength: f64, warmth: f64) -> Self {
        Self {
            lut: CoreNightLut::new(strength, warmth),
        }
    }

    /// `true` when the LUT is the identity (nothing to grade).
    pub fn is_identity(&self) -> bool {
        self.lut.is_identity()
    }

    /// Returns a graded copy of an RGBA byte buffer (alpha preserved).
    ///
    /// Returning a new `Uint8Array` avoids wasm-bindgen's slice-borrow copy
    /// semantics; the Worker writes it back into the `ImageData` buffer.
    pub fn apply(&self, rgba: &[u8]) -> Vec<u8> {
        self.lut.graded_rgba(rgba)
    }
}

/* ------------------------------------------------------------------------- */
/* Stateless helpers                                                         */
/* ------------------------------------------------------------------------- */

/// Ring window `[p-1 ..= p+4]` clipped to the work.
#[wasm_bindgen]
pub fn manga_ring_window(page: u32, page_count: u32) -> Vec<u32> {
    super::prefetch::ring_window(page, page_count)
}

/// Decode/fetch priority for the current page.
#[wasm_bindgen]
pub fn manga_prefetch_priority(
    page: u32,
    page_count: u32,
    mode: u8,
    direction: u8,
    cover_alone: bool,
) -> Vec<u32> {
    prefetch_plan(page, page_count, pairing(mode, direction, cover_alone)).priority
}

/// Read-order page indices of the spread containing `page`.
#[wasm_bindgen]
pub fn manga_spread(
    page: u32,
    page_count: u32,
    mode: u8,
    direction: u8,
    cover_alone: bool,
    wide: &[u8],
) -> Vec<u32> {
    let config = pairing(mode, direction, cover_alone);
    let is_wide = |candidate: u32| wide.get(candidate as usize).is_some_and(|flag| *flag != 0);
    spread_for(page, page_count, config, is_wide).read
}

/// `true` when `width > height * 1.15` (double-page scan).
#[wasm_bindgen]
pub fn manga_wide_page(width: u32, height: u32) -> bool {
    page_is_wide(width, height)
}

/// Decoded RGBA footprint `width * height * 4` in bytes.
#[wasm_bindgen]
pub fn manga_decoded_bytes(width: u32, height: u32) -> f64 {
    super::budget::decoded_bytes(width, height) as f64
}

/// Margin auto-crop detector: returns `[top, right, bottom, left]` source-pixel
/// insets for a row-major 8-bit luma buffer.
#[wasm_bindgen]
pub fn manga_crop_insets(luma: &[u8], width: u32, height: u32, threshold: u8) -> Vec<u32> {
    let threshold = if threshold == 0 {
        DEFAULT_CROP_THRESHOLD
    } else {
        threshold
    };
    let insets = crop::detect_crop(luma, width, height, threshold, DEFAULT_CROP_PADDING);
    vec![insets.top, insets.right, insets.bottom, insets.left]
}

/// Margin auto-crop detector: returns the retained `[x, y, width, height]`
/// source rect, or an empty array when the page is blank.
#[wasm_bindgen]
pub fn manga_crop_rect(luma: &[u8], width: u32, height: u32, threshold: u8) -> Vec<u32> {
    let threshold = if threshold == 0 {
        DEFAULT_CROP_THRESHOLD
    } else {
        threshold
    };
    crop::detect_crop_rect(luma, width, height, threshold, DEFAULT_CROP_PADDING)
        .map(|rect| vec![rect.x, rect.y, rect.width, rect.height])
        .unwrap_or_default()
}

/// DPR-aware page-fit rectangle (single page).
#[wasm_bindgen]
pub fn manga_page_fit(
    bitmap_width: u32,
    bitmap_height: u32,
    viewport_width: f64,
    viewport_height: f64,
    dpr: f64,
    mode: u8,
) -> FitResult {
    let viewport = PageViewport::new(
        positive_or(viewport_width, 1280.0),
        positive_or(viewport_height, 800.0),
        dpr,
    );
    FitResult::from(fit_page(
        bitmap_width,
        bitmap_height,
        viewport,
        FitMode::from_u8(mode),
    ))
}

/// DPR-aware page-fit rectangle for one half of a double spread.
#[wasm_bindgen]
pub fn manga_spread_fit(
    bitmap_width: u32,
    bitmap_height: u32,
    viewport_width: f64,
    viewport_height: f64,
    dpr: f64,
    mode: u8,
) -> FitResult {
    let viewport = PageViewport::new(
        positive_or(viewport_width, 1280.0),
        positive_or(viewport_height, 800.0),
        dpr,
    );
    FitResult::from(fit_spread(
        bitmap_width,
        bitmap_height,
        viewport,
        FitMode::from_u8(mode),
    ))
}

/// Resolved fit rectangle + canvas sizing returned to JS.
#[wasm_bindgen]
pub struct FitResult {
    css_x: f64,
    css_y: f64,
    css_width: f64,
    css_height: f64,
    scale: f64,
    device_scale: f64,
    canvas_width: u32,
    canvas_height: u32,
}

impl From<super::geometry::PageFit> for FitResult {
    fn from(fit: super::geometry::PageFit) -> Self {
        Self {
            css_x: fit.css_x,
            css_y: fit.css_y,
            css_width: fit.css_width,
            css_height: fit.css_height,
            scale: fit.scale,
            device_scale: fit.device_scale,
            canvas_width: fit.canvas_width,
            canvas_height: fit.canvas_height,
        }
    }
}

#[wasm_bindgen]
impl FitResult {
    /// Left offset in CSS pixels.
    #[wasm_bindgen(getter)]
    pub fn x(&self) -> f64 {
        self.css_x
    }

    /// Top offset in CSS pixels.
    #[wasm_bindgen(getter)]
    pub fn y(&self) -> f64 {
        self.css_y
    }

    /// Rendered width in CSS pixels.
    #[wasm_bindgen(getter)]
    pub fn width(&self) -> f64 {
        self.css_width
    }

    /// Rendered height in CSS pixels.
    #[wasm_bindgen(getter)]
    pub fn height(&self) -> f64 {
        self.css_height
    }

    /// Bitmap pixels → CSS pixels scale.
    #[wasm_bindgen(getter)]
    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Bitmap pixels → device pixels scale.
    #[wasm_bindgen(getter)]
    pub fn device_scale(&self) -> f64 {
        self.device_scale
    }

    /// Canvas backing-store width in device pixels.
    #[wasm_bindgen(getter)]
    pub fn canvas_width(&self) -> u32 {
        self.canvas_width
    }

    /// Canvas backing-store height in device pixels.
    #[wasm_bindgen(getter)]
    pub fn canvas_height(&self) -> u32 {
        self.canvas_height
    }
}
