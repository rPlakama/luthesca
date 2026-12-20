//! Manga / PDF Canvas engine (`reader_manga`, §A.1.7).
//!
//! Fixed-page rendering pipeline shared by comic archives (`.cbz`/`.cbr`/`.cb7`/
//! `.cbt`/`img_dir`/fixed-layout EPUB) and server-rasterized PDF/XPS/DjVu tiles.
//! Everything here is pure, native-testable arithmetic; the browser bindings and
//! bitmap ownership live in the Web Worker (`web/js/worker.js`).
//!
//! # Subsystems
//!
//! - [`budget`] — strict `< 150 MiB` decoded-bitmap ceiling: `(w * h * 4)` byte
//!   accounting with LRU eviction order, ring-window protection and the
//!   "too large to cache" rejection used when a single tile exceeds the cap.
//! - [`prefetch`] — the predictive ring prefetcher window `[p-1 ..= p+4]` plus a
//!   decode/fetch priority order conditioned on layout mode/direction.
//! - [`spread`] — Single / Double-Spread / Webtoon pairing with RTL/LTR visual
//!   ordering, cover-page offset and `width > height * 1.15` auto-single.
//! - [`geometry`] — page-fit calculator at DPR 1/2/3 (contain / fit-width /
//!   fit-height / actual size) for one page or a two-page spread.
//! - [`crop`] — margin auto-crop detection over a downsampled luma buffer
//!   (whitespace trimming on manga scans).
//! - [`lut`] — monotonic warm-night color LUT applied to RGBA tiles.
//! - [`transform`] — spring pan/pinch-zoom camera math (60/120 fps render loop).
//!
//! # JavaScript surface (`wasm32` only, `wasm-bindgen --target web`)
//!
//! | Export | Purpose |
//! | --- | --- |
//! | `MangaRing` | ring window, spread pairing, priority order and LRU bitmap accounting |
//! | `MangaRing.insert(page, bytes)` | account one decoded bitmap, returning pages to `bitmap.close()` |
//! | `MangaRing.evict()` | trim to the ceiling, protecting the active ring window |
//! | `PageCamera` | spring pan/pinch-zoom state + `matrix()` for CSS transforms |
//! | `NightLut` | warm-night LUT builder / `apply(rgba)` |
//! | `manga_crop_insets(luma, w, h, threshold)` | margin auto-crop detector |
//! | `manga_page_fit(...)` | DPR-aware fit rectangle for the canvas |
//! | `manga_ring_window` / `manga_spread` / `manga_decoded_bytes` | stateless helpers |
//!
//! The Web Worker imports this package through `wasm-bindgen`'s `--target web`
//! glue and degrades to an equivalent JS implementation when WebAssembly is
//! unavailable (strict CSP / older deployment).

pub mod budget;
pub mod crop;
pub mod geometry;
pub mod lut;
pub mod prefetch;
pub mod spread;
pub mod transform;

#[cfg(target_arch = "wasm32")]
mod wasm_api;

pub use budget::{
    BITMAP_CEILING_BYTES, BYTES_PER_PIXEL, BitmapBudget, InsertOutcome, decoded_bytes,
};
pub use crop::{CropInsets, CropRect, detect_crop};
pub use geometry::{FitMode, PageFit, PageViewport, fit_page, fit_spread};
pub use lut::NightLut;
pub use prefetch::{PrefetchPlan, RING_AHEAD, RING_BEHIND, ring_window};
pub use spread::{PairingConfig, ReadingDirection, Spread, SpreadMode, WIDE_ASPECT_RATIO};
pub use transform::{Camera, CameraLimits};

/// Default decoded-bitmap ceiling mandated by §A.1.7: **150 MiB**.
pub const BITMAP_CEILING_MIB: u64 = 150;

/// Returns the decoded RGBA footprint (bytes) of a `width × height` bitmap.
///
/// This is the accounting unit used by [`BitmapBudget`]; it intentionally does
/// not know about codec-internal stride padding because `ImageBitmap` exposes
/// `(width, height)` and the browser allocates at least `w * h * 4` bytes.
#[must_use]
pub fn decoded_bitmap_bytes(width: u32, height: u32) -> u64 {
    budget::decoded_bytes(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ceiling_is_one_hundred_fifty_mib() {
        assert_eq!(BITMAP_CEILING_BYTES, BITMAP_CEILING_MIB * 1024 * 1024);
        assert_eq!(BitmapBudget::default().ceiling(), BITMAP_CEILING_BYTES);
    }

    #[test]
    fn decoded_bytes_matches_rgba_footprint() {
        assert_eq!(decoded_bytes(1000, 1500), 6_000_000);
        assert_eq!(decoded_bytes(0, 1500), 0);
        assert_eq!(BYTES_PER_PIXEL, 4);
    }

    #[test]
    fn realistic_volume_exceeds_ceiling() {
        // A 300-page volume of 1500×2200 scans is ~4 GiB decoded; the ring
        // window (6 pages) must fit while the rest is evicted.
        let page_bytes = decoded_bytes(1500, 2200);
        assert_eq!(page_bytes, 13_200_000);
        assert!(page_bytes * 300 > 20 * BITMAP_CEILING_BYTES);
        assert!(page_bytes * 6 < BITMAP_CEILING_BYTES);
    }
}
