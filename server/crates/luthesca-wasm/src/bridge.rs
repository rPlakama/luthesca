//! `wasm-bindgen` surface for the browser client (`wasm32` only).
//!
//! Thin wrappers around [`crate::theme::ThemeEngine`] and
//! [`crate::grid::layout`]. Everything here is `#[cfg(target_arch = "wasm32")]`
//! so the native unit tests and `cargo clippy --all-targets` on the host never
//! pull in the DOM crates.
//!
//! All times crossing the boundary are **milliseconds** from
//! `performance.now()` (see [`now_ms`]); the Rust engine converts them to the
//! seconds its monotonic clock expects.

use wasm_bindgen::prelude::*;

use luthesca_theme::{Rgb, parse_hex};

use crate::grid::{GridConfig, GridWindow, layout};
use crate::theme::{CSS_VARIABLE_COUNT, ThemeEngine, ThemeError, parse_mode};

/// `#[wasm_bindgen]` cannot carry `Result<_, ThemeError>`, so bridge errors are
/// string-valued exceptions with the `Display` form of [`ThemeError`].
fn js_error(error: &ThemeError) -> JsValue {
    JsValue::from_str(&error.to_string())
}

/// Converts browser milliseconds to the engine's monotonic seconds.
fn seconds(now_ms: f64) -> f64 {
    let now_ms = if now_ms.is_finite() { now_ms } else { 0.0 };
    now_ms / 1000.0
}

/// The 32 M3 role names in palette order; JS uses this table to turn the
/// server's `dark_json` / `light_json` role maps into `Uint32Array`s for
/// [`WasmTheme::apply_argbs`].
#[wasm_bindgen(js_name = "roleNames")]
#[must_use]
pub fn role_names() -> Vec<String> {
    luthesca_theme::Role::ALL
        .iter()
        .map(|role| role.name().to_owned())
        .collect()
}

/// `window.matchMedia("(prefers-reduced-motion: reduce)")`, `false` when the
/// browser has no `matchMedia` (e.g. a plain worker).
#[wasm_bindgen(js_name = "prefersReducedMotion")]
#[must_use]
pub fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|query| query.matches())
}

/// Monotonic `performance.now()` in milliseconds; falls back to `Date.now()`
/// in environments without `window.performance` (dedicated workers).
#[wasm_bindgen(js_name = "nowMs")]
#[must_use]
pub fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or_else(js_sys::Date::now, |performance| performance.now())
}

/// The `PaletteMotion` crossfade duration in milliseconds (160, §B.1.2).
#[wasm_bindgen(js_name = "motionDurationMs")]
#[must_use]
pub fn motion_duration_ms() -> f64 {
    ThemeEngine::duration_ms()
}

/// Version of the `luthesca-wasm` crate, for the Admin diagnostics view.
#[wasm_bindgen(js_name = "crateVersion")]
#[must_use]
pub fn crate_version() -> String {
    crate::CRATE_VERSION.to_owned()
}

/// One-shot cover palette generation with default settings (preview/testing);
/// the stateful [`WasmTheme`] is the production path.
#[wasm_bindgen(js_name = "themeCssFromCover")]
pub fn theme_css_from_cover(rgba: &[u8], mode: &str) -> Result<String, JsValue> {
    let mode = parse_mode(mode).map_err(|error| js_error(&error))?;
    crate::theme::css_from_cover_rgba8(rgba, mode, &luthesca_theme::ThemeOptions::default())
        .map_err(|error| js_error(&error))
}

/// Stateful Material 3 engine: settings knobs, dark/light palettes and the
/// 160 ms crossfade.
#[wasm_bindgen]
pub struct WasmTheme {
    inner: ThemeEngine,
}

#[wasm_bindgen]
impl WasmTheme {
    /// Creates an engine showing the resting palette for `"dark"`/`"light"`.
    #[wasm_bindgen(constructor)]
    pub fn new(mode: &str) -> Result<WasmTheme, JsValue> {
        let mode = parse_mode(mode).map_err(|error| js_error(&error))?;
        Ok(Self {
            inner: ThemeEngine::new(mode),
        })
    }

    /// Active appearance mode (`"dark"`/`"light"`).
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn mode(&self) -> String {
        self.inner.mode().name().to_owned()
    }

    /// Number of `--md-sys-color-*` custom properties produced (32).
    #[wasm_bindgen(getter, js_name = "roleCount")]
    #[must_use]
    pub fn role_count(&self) -> usize {
        CSS_VARIABLE_COUNT
    }

    /// Enables the `prefers-reduced-motion` snap behaviour.
    #[wasm_bindgen(js_name = "setReduceMotion")]
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.inner.set_reduce_motion(reduce_motion);
    }

    /// Switches dark/light mode (crossfaded unless reduced motion).
    #[wasm_bindgen(js_name = "setMode")]
    pub fn set_mode(&mut self, mode: &str, now_ms: f64, animate: bool) -> Result<bool, JsValue> {
        let mode = parse_mode(mode).map_err(|error| js_error(&error))?;
        Ok(self.inner.set_mode(mode, seconds(now_ms), animate))
    }

    /// Updates the scheme family (`"smart"`, `"vibrant"`, `"tonal_spot"`, …).
    #[wasm_bindgen(js_name = "setVariant")]
    pub fn set_variant(
        &mut self,
        variant: &str,
        now_ms: f64,
        animate: bool,
    ) -> Result<bool, JsValue> {
        let mut options = self.inner.options();
        options.variant = crate::theme::parse_variant(variant).map_err(|error| js_error(&error))?;
        self.inner
            .set_options(options, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Updates the palette spec (`"dms"`, `"2025"`, `"2021"`).
    #[wasm_bindgen(js_name = "setSpec")]
    pub fn set_spec(&mut self, spec: &str, now_ms: f64, animate: bool) -> Result<bool, JsValue> {
        let mut options = self.inner.options();
        options.spec = crate::theme::parse_spec(spec).map_err(|error| js_error(&error))?;
        self.inner
            .set_options(options, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Updates the seed extraction mode (`"dominant"`, `"colorful"`).
    #[wasm_bindgen(js_name = "setSource")]
    pub fn set_source(
        &mut self,
        source: &str,
        now_ms: f64,
        animate: bool,
    ) -> Result<bool, JsValue> {
        let mut options = self.inner.options();
        options.source = crate::theme::parse_source(source).map_err(|error| js_error(&error))?;
        self.inner
            .set_options(options, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Updates the Material contrast offset (`-1..=1`).
    #[wasm_bindgen(js_name = "setContrast")]
    pub fn set_contrast(
        &mut self,
        contrast: f64,
        now_ms: f64,
        animate: bool,
    ) -> Result<bool, JsValue> {
        let mut options = self.inner.options();
        options.contrast = contrast;
        self.inner
            .set_options(options, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Updates the HCT chroma offset (`-1` greyscale … `+1` doubled chroma).
    #[wasm_bindgen(js_name = "setSaturation")]
    pub fn set_saturation(
        &mut self,
        saturation: f64,
        now_ms: f64,
        animate: bool,
    ) -> Result<bool, JsValue> {
        let mut options = self.inner.options();
        options.saturation = saturation;
        self.inner
            .set_options(options, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Applies a scheme extracted from a tightly packed RGBA8 cover thumbnail
    /// (transparent pixels ignored). The first application snaps.
    #[wasm_bindgen(js_name = "applySeedRgba")]
    pub fn apply_seed_rgba(
        &mut self,
        rgba: &[u8],
        now_ms: f64,
        animate: bool,
    ) -> Result<(), JsValue> {
        self.inner
            .apply_seed_rgba8(rgba, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Applies an explicit server seed (`"#rrggbb"`) + colorfulness metric.
    #[wasm_bindgen(js_name = "applySeedHex")]
    pub fn apply_seed_hex(
        &mut self,
        hex: &str,
        colorfulness: f64,
        now_ms: f64,
        animate: bool,
    ) -> Result<(), JsValue> {
        let seed: Rgb = parse_hex(hex)
            .ok_or_else(|| JsValue::from_str(&format!("invalid seed color: {hex:?}")))?;
        let colorfulness = if colorfulness.is_finite() {
            colorfulness
        } else {
            0.0
        };
        self.inner
            .apply_seed(seed, colorfulness, seconds(now_ms), animate);
        Ok(())
    }

    /// Applies the server-cached `dark_json` / `light_json` palettes as 32
    /// ARGB values each, in [`role_names`] order.
    #[wasm_bindgen(js_name = "applyArgbs")]
    pub fn apply_argbs(
        &mut self,
        dark: &[u32],
        light: &[u32],
        now_ms: f64,
        animate: bool,
    ) -> Result<(), JsValue> {
        self.inner
            .apply_argbs(dark, light, seconds(now_ms), animate)
            .map_err(|error| js_error(&error))
    }

    /// Restores the resting palette for `mode` without animating.
    #[wasm_bindgen(js_name = "reset")]
    pub fn reset(&mut self, mode: &str, now_ms: f64) -> Result<(), JsValue> {
        let mode = parse_mode(mode).map_err(|error| js_error(&error))?;
        self.inner.reset(mode, seconds(now_ms));
        Ok(())
    }

    /// The 32 declarations painted at `now_ms` (call per animation frame).
    #[wasm_bindgen(js_name = "css")]
    #[must_use]
    pub fn css(&self, now_ms: f64) -> String {
        self.inner.css(seconds(now_ms))
    }

    /// The complete `:root { … }` rule painted at `now_ms`.
    #[wasm_bindgen(js_name = "rule")]
    #[must_use]
    pub fn rule(&self, now_ms: f64) -> String {
        self.inner.rule(seconds(now_ms))
    }

    /// The 32 settled declarations (the crossfade target).
    #[wasm_bindgen(js_name = "targetCss")]
    #[must_use]
    pub fn target_css(&self) -> String {
        self.inner.target_css()
    }

    /// Whether a crossfade is in flight at `now_ms`.
    #[wasm_bindgen(js_name = "isAnimating")]
    #[must_use]
    pub fn is_animating(&self, now_ms: f64) -> bool {
        self.inner.is_animating(seconds(now_ms))
    }

    /// Whether the crossfade has settled by `now_ms`.
    #[wasm_bindgen(js_name = "settled")]
    #[must_use]
    pub fn settled(&self, now_ms: f64) -> bool {
        self.inner.settled(seconds(now_ms))
    }

    /// `dark`, `dark`, `light`, … — the cached scheme seed when known.
    #[wasm_bindgen(js_name = "seed")]
    #[must_use]
    pub fn seed(&self) -> Option<String> {
        self.inner
            .scheme()
            .map(|scheme| luthesca_theme::hex(scheme.seed))
    }

    /// Cache tag of the current knobs (must match the server's stored
    /// `*_generator` columns before reusing cached hex maps).
    #[wasm_bindgen(js_name = "generator")]
    #[must_use]
    pub fn generator(&self) -> String {
        self.inner.options().generator()
    }
}

/// Virtualized library grid calculator: one instance per shell view, reused for
/// every scroll event.
#[wasm_bindgen]
pub struct GridCalculator {
    config: GridConfig,
}

#[wasm_bindgen]
impl GridCalculator {
    /// Builds a calculator from the responsive card knobs (see
    /// [`GridConfig`]; hostile values are clamped on every layout).
    #[wasm_bindgen(constructor)]
    pub fn new(
        min_card_width: f64,
        card_aspect: f64,
        gap: f64,
        padding: f64,
        overscan_rows: u32,
        max_columns: u32,
    ) -> GridCalculator {
        Self {
            config: GridConfig::new(
                min_card_width,
                card_aspect,
                gap,
                padding,
                overscan_rows,
                max_columns,
            ),
        }
    }

    /// Computes the mounted slice at `scroll_top`.
    #[wasm_bindgen(js_name = "layout")]
    pub fn layout(
        &self,
        total_items: u32,
        viewport_width: f64,
        viewport_height: f64,
        scroll_top: f64,
    ) -> GridSlice {
        GridSlice {
            inner: layout(
                &self.config,
                total_items,
                viewport_width,
                viewport_height,
                scroll_top,
            ),
        }
    }
}

/// One mounted grid window (see [`GridWindow`]).
#[wasm_bindgen]
pub struct GridSlice {
    inner: GridWindow,
}

#[wasm_bindgen]
impl GridSlice {
    /// First mounted item index (inclusive).
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn start(&self) -> u32 {
        self.inner.start()
    }

    /// One past the last mounted item index (exclusive).
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn end(&self) -> u32 {
        self.inner.end()
    }

    /// Number of mounted cards.
    #[wasm_bindgen(getter, js_name = "length")]
    #[must_use]
    pub fn length(&self) -> usize {
        self.inner.len()
    }

    /// Responsive column count.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn columns(&self) -> u32 {
        self.inner.columns()
    }

    /// Total grid row count.
    #[wasm_bindgen(getter)]
    #[must_use]
    pub fn rows(&self) -> u32 {
        self.inner.rows()
    }

    /// Card width in CSS pixels.
    #[wasm_bindgen(getter, js_name = "cardWidth")]
    #[must_use]
    pub fn card_width(&self) -> f64 {
        self.inner.card_width()
    }

    /// Card height in CSS pixels.
    #[wasm_bindgen(getter, js_name = "cardHeight")]
    #[must_use]
    pub fn card_height(&self) -> f64 {
        self.inner.card_height()
    }

    /// Height of the scroll content (spacer element).
    #[wasm_bindgen(getter, js_name = "totalHeight")]
    #[must_use]
    pub fn total_height(&self) -> f64 {
        self.inner.total_height()
    }

    /// Flattened `[x0, y0, x1, y1, …]` coordinates for the mounted cards.
    #[wasm_bindgen(js_name = "positions")]
    #[must_use]
    pub fn positions(&self) -> Vec<f64> {
        self.inner.positions().to_vec()
    }

    /// Item index of the `offset`-th mounted card.
    #[wasm_bindgen(js_name = "index")]
    #[must_use]
    pub fn index(&self, offset: usize) -> Option<u32> {
        self.inner.index(offset)
    }
}

/// Convenience one-shot layout with the default responsive knobs.
#[wasm_bindgen(js_name = "layoutGrid")]
#[must_use]
pub fn layout_grid(
    total_items: u32,
    viewport_width: f64,
    viewport_height: f64,
    scroll_top: f64,
) -> GridSlice {
    GridSlice {
        inner: layout(
            &GridConfig::default(),
            total_items,
            viewport_width,
            viewport_height,
            scroll_top,
        ),
    }
}

/// Default grid knobs `[minCardWidth, cardAspect, gap, padding, overscanRows,
/// maxColumns]`, so JS and Rust cannot drift.
#[wasm_bindgen(js_name = "defaultGridConfig")]
#[must_use]
pub fn default_grid_config() -> Vec<f64> {
    let config = GridConfig::default();
    vec![
        config.min_card_width,
        config.card_aspect,
        config.gap,
        config.padding,
        f64::from(config.overscan_rows),
        f64::from(config.max_columns),
    ]
}
