//! Dynamic Material 3 CSS variable generation + `PaletteMotion` crossfade.
//!
//! §A.1.7 requires the client to re-theme in real time when the user tweaks
//! `contrast`, `saturation`, `variant` or `spec`, with zero server round-trips,
//! and to crossfade the 32 `--md-sys-color-*` custom properties over `160 ms`
//! when browsing between works. This module is the native (host-testable) core
//! of that bridge; `wasm-bindgen` converts [`ThemeEngine`] into the JS
//! `WasmTheme` class in the private `bridge` module.
//!
//! The palette math itself lives in [`luthesca_theme`] — the same crate the
//! server uses to cache `dark_json` / `light_json` per cover. This module adds
//! the CSS surface, JS-name parsing and the stateful motion engine:
//!
//! - the first applied scheme **snaps** (opening a work never fades from the
//!   resting palette),
//! - a later scheme/mode/option change animates from whatever is painted at
//!   that instant (retargeting mid-flight never jumps),
//! - `prefers-reduced-motion` (or an explicit flag) snaps every update.
//!
//! The clock is a caller-supplied monotonic time in **seconds**
//! (`performance.now() / 1000.0` in the browser), which keeps the engine
//! deterministic in unit tests.

use std::fmt;

use luthesca_theme::{
    ColorMode, ColorScheme, Palette, PaletteMotion, ROLE_COUNT, Rgb, STANDARD_MS, SeedError,
    SourceMode, Spec, ThemeOptions, VariantChoice,
};

/// How many CSS custom properties a complete Material 3 palette produces.
pub const CSS_VARIABLE_COUNT: usize = ROLE_COUNT;

/// Errors produced by the JS-facing theme bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeError {
    /// `"dark"` / `"light"` expected.
    UnknownMode(String),
    /// A [`VariantChoice`] name (e.g. `"vibrant"`, `"smart"`) was expected.
    UnknownVariant(String),
    /// A [`Spec`] name (`"dms"`, `"2025"`, `"2021"`) was expected.
    UnknownSpec(String),
    /// A [`SourceMode`] name (`"dominant"`, `"colorful"`) was expected.
    UnknownSource(String),
    /// A palette slice must contain exactly [`ROLE_COUNT`] ARGB values.
    PaletteLength {
        /// Which of the two palettes was malformed.
        which: &'static str,
        /// The length that was actually supplied.
        len: usize,
    },
    /// A numeric option was `NaN`/infinite.
    InvalidNumber(&'static str),
    /// Cover seed extraction failed (no opaque/usable pixels).
    Seed(SeedError),
}

impl fmt::Display for ThemeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMode(name) => write!(formatter, "unknown color mode: {name:?}"),
            Self::UnknownVariant(name) => write!(formatter, "unknown M3 variant: {name:?}"),
            Self::UnknownSpec(name) => write!(formatter, "unknown M3 spec: {name:?}"),
            Self::UnknownSource(name) => write!(formatter, "unknown seed source: {name:?}"),
            Self::PaletteLength { which, len } => write!(
                formatter,
                "{which} palette must contain exactly {ROLE_COUNT} ARGB values, got {len}"
            ),
            Self::InvalidNumber(field) => write!(formatter, "{field} must be a finite number"),
            Self::Seed(error) => write!(formatter, "seed extraction failed: {error}"),
        }
    }
}

impl std::error::Error for ThemeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Seed(error) => Some(error),
            Self::UnknownMode(_)
            | Self::UnknownVariant(_)
            | Self::UnknownSpec(_)
            | Self::UnknownSource(_)
            | Self::PaletteLength { .. }
            | Self::InvalidNumber(_) => None,
        }
    }
}

impl From<SeedError> for ThemeError {
    fn from(error: SeedError) -> Self {
        Self::Seed(error)
    }
}

/// Parses a `dark` / `light` mode name.
///
/// # Errors
///
/// Returns [`ThemeError::UnknownMode`] for any other string.
pub fn parse_mode(name: &str) -> Result<ColorMode, ThemeError> {
    ColorMode::from_name(name).ok_or_else(|| ThemeError::UnknownMode(name.to_owned()))
}

/// Parses a [`VariantChoice`] name (`"smart"`, `"vibrant"`, `"tonal_spot"`, …).
///
/// # Errors
///
/// Returns [`ThemeError::UnknownVariant`] for any other string.
pub fn parse_variant(name: &str) -> Result<VariantChoice, ThemeError> {
    VariantChoice::from_name(name).ok_or_else(|| ThemeError::UnknownVariant(name.to_owned()))
}

/// Parses a [`Spec`] name (`"dms"`, `"2025"`, `"2021"`).
///
/// # Errors
///
/// Returns [`ThemeError::UnknownSpec`] for any other string.
pub fn parse_spec(name: &str) -> Result<Spec, ThemeError> {
    Spec::from_name(name).ok_or_else(|| ThemeError::UnknownSpec(name.to_owned()))
}

/// Parses a [`SourceMode`] name (`"dominant"`, `"colorful"`).
///
/// # Errors
///
/// Returns [`ThemeError::UnknownSource`] for any other string.
pub fn parse_source(name: &str) -> Result<SourceMode, ThemeError> {
    SourceMode::from_name(name).ok_or_else(|| ThemeError::UnknownSource(name.to_owned()))
}

/// The 32 `--md-sys-color-*: #rrggbb;` declarations for one palette (one per
/// line, two-space indented so they drop straight into a CSS rule).
#[must_use]
pub fn css_declarations(palette: &Palette) -> String {
    palette.css_variables()
}

/// A complete CSS rule (`selector { … }`) carrying all 32 custom properties.
#[must_use]
pub fn css_block(selector: &str, palette: &Palette) -> String {
    let selector = selector.trim();
    let selector = if selector.is_empty() {
        ":root"
    } else {
        selector
    };
    let mut css = String::with_capacity(selector.len() + 32 * 32 + 8);
    css.push_str(selector);
    css.push_str(" {\n");
    css.push_str(&palette.css_variables());
    css.push_str("}\n");
    css
}

/// Rebuilds a [`Palette`] from exactly [`ROLE_COUNT`] ARGB values in
/// [`luthesca_theme::Role::ALL`] order (the shape of the server's cached
/// `dark_json` / `light_json` columns after the JS bridge converts each
/// `#rrggbb` string to `0xff000000 | rgb`).
///
/// # Errors
///
/// Returns [`ThemeError::PaletteLength`] whenever the slice is not exactly 32
/// entries long.
pub fn palette_from_argb(which: &'static str, values: &[u32]) -> Result<Palette, ThemeError> {
    if values.len() != ROLE_COUNT {
        return Err(ThemeError::PaletteLength {
            which,
            len: values.len(),
        });
    }
    let mut palette = Palette::resting(ColorMode::Dark);
    for (role, value) in luthesca_theme::Role::ALL.into_iter().zip(values) {
        palette.set(role, luthesca_theme::from_argb(*value));
    }
    Ok(palette)
}

/// One-shot helper: generate the CSS declarations for a cover thumbnail.
///
/// `rgba` is a tightly packed RGBA8 sample (usually a 112 px thumbnail); the
/// server and the WASM module both use [`luthesca_theme::ColorScheme`] so the
/// resulting role map is identical on both sides.
///
/// # Errors
///
/// Propagates [`SeedError`] (transparent/empty sample) through [`ThemeError`].
pub fn css_from_cover_rgba8(
    rgba: &[u8],
    mode: ColorMode,
    options: &ThemeOptions,
) -> Result<String, ThemeError> {
    let scheme = ColorScheme::from_rgba8(rgba, options)?;
    Ok(scheme.css_variables(mode))
}

/// Parses and sanitizes the two numeric theme knobs.
fn sanitized_number(
    value: f64,
    field: &'static str,
    min: f64,
    max: f64,
) -> Result<f64, ThemeError> {
    if !value.is_finite() {
        return Err(ThemeError::InvalidNumber(field));
    }
    Ok(value.clamp(min, max))
}

/// The stateful Material 3 theme engine used by the web client: current
/// settings, current dark/light palettes and the running `PaletteMotion`.
#[derive(Debug, Clone)]
pub struct ThemeEngine {
    options: ThemeOptions,
    mode: ColorMode,
    motion: PaletteMotion,
    dark: Palette,
    light: Palette,
    scheme: Option<ColorScheme>,
}

impl ThemeEngine {
    /// Creates an engine showing the resting palette for `mode`.
    #[must_use]
    pub fn new(mode: ColorMode) -> Self {
        Self {
            options: ThemeOptions::default(),
            mode,
            motion: PaletteMotion::with_reduce_motion(Palette::resting(mode), false),
            dark: Palette::RESTING_DARK,
            light: Palette::RESTING_LIGHT,
            scheme: None,
        }
    }

    /// The active appearance mode.
    #[must_use]
    pub const fn mode(&self) -> ColorMode {
        self.mode
    }

    /// The generation knobs currently in force.
    #[must_use]
    pub const fn options(&self) -> ThemeOptions {
        self.options
    }

    /// The generated scheme, when a seed (rather than a cached hex map) is the
    /// palette source.
    #[must_use]
    pub const fn scheme(&self) -> Option<ColorScheme> {
        self.scheme
    }

    /// The settled palette for the active mode (the crossfade target).
    #[must_use]
    pub const fn palette(&self) -> Palette {
        self.palette_for(self.mode)
    }

    /// The settled palette for `mode`.
    #[must_use]
    pub const fn palette_for(&self, mode: ColorMode) -> Palette {
        match mode {
            ColorMode::Dark => self.dark,
            ColorMode::Light => self.light,
        }
    }

    /// The 32 declarations painted at `now` (monotonic seconds). Call this per
    /// animation frame while [`ThemeEngine::is_animating`] is true.
    #[must_use]
    pub fn css(&self, now: f64) -> String {
        self.motion.value(now).css_variables()
    }

    /// The complete `:root { … }` rule painted at `now`.
    #[must_use]
    pub fn rule(&self, now: f64) -> String {
        css_block(":root", &self.motion.value(now))
    }

    /// The 32 settled declarations (the crossfade target).
    #[must_use]
    pub fn target_css(&self) -> String {
        self.palette().css_variables()
    }

    /// Whether a crossfade is in flight at `now`.
    #[must_use]
    pub fn is_animating(&self, now: f64) -> bool {
        self.motion.is_animating(now)
    }

    /// Whether the crossfade has settled by `now`.
    #[must_use]
    pub fn settled(&self, now: f64) -> bool {
        self.motion.settled(now)
    }

    /// The standard `PaletteMotion` crossfade duration in milliseconds (160).
    #[must_use]
    pub fn duration_ms() -> f64 {
        f64::from(STANDARD_MS)
    }

    /// Enables/disables `prefers-reduced-motion` snapping.
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.motion.set_reduce_motion(reduce_motion);
    }

    /// Switches dark/light mode, crossfading the palettes.
    ///
    /// Returns `true` when the mode actually changed.
    pub fn set_mode(&mut self, mode: ColorMode, now: f64, animate: bool) -> bool {
        if self.mode == mode {
            return false;
        }
        self.mode = mode;
        self.retarget(now, animate);
        true
    }

    /// Replaces the generation knobs. When the palette source is a seed the
    /// scheme is regenerated (so settings sliders re-theme in real time); a
    /// palette restored from a cached hex map is left untouched until the next
    /// seed is applied.
    ///
    /// Returns `true` when the visible palette changed.
    ///
    /// # Errors
    ///
    /// Returns [`ThemeError::InvalidNumber`] when `contrast`/`saturation` are
    /// not finite; both are then clamped to `-1..=1`.
    pub fn set_options(
        &mut self,
        options: ThemeOptions,
        now: f64,
        animate: bool,
    ) -> Result<bool, ThemeError> {
        let mut next = options;
        next.contrast = sanitized_number(next.contrast, "contrast", -1.0, 1.0)?;
        next.saturation = sanitized_number(next.saturation, "saturation", -1.0, 1.0)?;
        if next == self.options {
            return Ok(false);
        }
        self.options = next;
        let Some(seed) = self.scheme else {
            return Ok(false);
        };
        let regenerated =
            ColorScheme::from_seed_with_colorfulness(seed.seed, seed.colorfulness, &self.options);
        self.scheme = Some(regenerated);
        self.dark = *regenerated.dark();
        self.light = *regenerated.light();
        self.retarget(now, animate);
        Ok(true)
    }

    /// Adopts a fully generated scheme (both palettes) and crossfades to the
    /// active mode.
    pub fn apply_scheme(&mut self, scheme: ColorScheme, now: f64, animate: bool) {
        self.options = scheme.options;
        self.dark = *scheme.dark();
        self.light = *scheme.light();
        self.scheme = Some(scheme);
        self.retarget(now, animate);
    }

    /// Applies both palettes (the server-cached `dark_json` / `light_json`
    /// path, or the settled palettes of a cached scheme) and crossfades.
    pub fn apply_palettes(&mut self, dark: Palette, light: Palette, now: f64, animate: bool) {
        self.dark = dark;
        self.light = light;
        self.scheme = None;
        self.retarget(now, animate);
    }

    /// Applies palettes from exactly 32 ARGB values per mode, in
    /// [`luthesca_theme::Role::ALL`] order.
    ///
    /// # Errors
    ///
    /// Returns [`ThemeError::PaletteLength`] for malformed slices.
    pub fn apply_argbs(
        &mut self,
        dark_argb: &[u32],
        light_argb: &[u32],
        now: f64,
        animate: bool,
    ) -> Result<(), ThemeError> {
        let dark = palette_from_argb("dark", dark_argb)?;
        let light = palette_from_argb("light", light_argb)?;
        self.apply_palettes(dark, light, now, animate);
        Ok(())
    }

    /// Extracts a seed from a tightly packed RGBA8 cover thumbnail (transparent
    /// pixels ignored), regenerates the scheme with the current knobs and
    /// crossfades to it.
    ///
    /// # Errors
    ///
    /// Propagates [`SeedError`] when the sample has no opaque/usable pixels.
    pub fn apply_seed_rgba8(
        &mut self,
        rgba: &[u8],
        now: f64,
        animate: bool,
    ) -> Result<(), ThemeError> {
        let scheme = ColorScheme::from_rgba8(rgba, &self.options)?;
        self.apply_scheme(scheme, now, animate);
        Ok(())
    }

    /// Applies an explicit seed + colorfulness pair (used when the server
    /// already extracted the seed but the client must re-derive per-mode roles
    /// for new settings values).
    pub fn apply_seed(&mut self, seed: Rgb, colorfulness: f64, now: f64, animate: bool) {
        let scheme = ColorScheme::from_seed_with_colorfulness(seed, colorfulness, &self.options);
        self.apply_scheme(scheme, now, animate);
    }

    /// Restores the resting §B.1.1 palette for `mode` without animating.
    pub fn reset(&mut self, mode: ColorMode, now: f64) {
        self.mode = mode;
        self.dark = Palette::RESTING_DARK;
        self.light = Palette::RESTING_LIGHT;
        self.scheme = None;
        self.motion.snap(Palette::resting(mode), now);
    }

    /// Points the motion at the palette for the active mode.
    fn retarget(&mut self, now: f64, animate: bool) {
        let target = self.palette_for(self.mode);
        self.motion.set(target, now, animate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_rgba(color: [u8; 3], pixels: usize) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(pixels * 4);
        for _ in 0..pixels {
            rgba.extend_from_slice(&[color[0], color[1], color[2], u8::MAX]);
        }
        rgba
    }

    #[test]
    fn resting_engine_emits_the_32_resting_dark_variables() {
        let engine = ThemeEngine::new(ColorMode::Dark);
        let css = engine.css(0.0);
        assert_eq!(css.matches("--md-sys-color-").count(), ROLE_COUNT);
        assert_eq!(css, Palette::RESTING_DARK.css_variables());
        assert!(css.contains("--md-sys-color-primary: #d0bcff;"));
        assert!(css.contains("--md-sys-color-background: #141218;"));
        assert_eq!(engine.target_css(), css);
        assert!(engine.settled(0.0));
    }

    #[test]
    fn light_mode_exposes_the_warm_paper_palette() {
        let engine = ThemeEngine::new(ColorMode::Light);
        let css = engine.css(0.0);
        assert!(css.contains("--md-sys-color-background: #faf8f5;"));
        assert!(css.contains("--md-sys-color-on-surface: #1c1b1f;"));
    }

    #[test]
    fn cover_seed_generates_a_complete_distinct_palette() {
        let rgba = solid_rgba([220, 40, 40], 16);
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine.apply_seed_rgba8(&rgba, 0.0, true).expect("seed");
        let css = engine.css(0.0);
        assert_eq!(css.matches("--md-sys-color-").count(), ROLE_COUNT);
        assert_ne!(css, Palette::RESTING_DARK.css_variables());
        assert!(engine.scheme().is_some());
        // The first applied scheme snaps: no fade from the resting canvas.
        assert!(!engine.is_animating(0.0));
        assert_eq!(css, engine.target_css());
    }

    #[test]
    fn transparent_cover_fails_cleanly() {
        let rgba = [0_u8, 0, 0, 0, 1, 2, 3, 0];
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        assert_eq!(
            engine.apply_seed_rgba8(&rgba, 0.0, false),
            Err(ThemeError::Seed(SeedError::NoPixels))
        );
    }

    #[test]
    fn palette_motion_crossfades_over_160ms() {
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine.apply_palettes(Palette::RESTING_DARK, Palette::RESTING_LIGHT, 0.0, false);
        // The first `set` after construction snaps, priming the motion state;
        // the second one runs the actual 160 ms crossfade.
        let target = Palette::RESTING_LIGHT;
        engine.apply_palettes(target, target, 1.0, true);
        assert!(engine.is_animating(1.0));
        let start = engine.css(1.0);
        assert_eq!(start, Palette::RESTING_DARK.css_variables());
        let mid = engine.css(1.0 + 0.08);
        assert_ne!(mid, start);
        let end = 1.0 + ThemeEngine::duration_ms() / 1000.0;
        assert!(!engine.is_animating(end));
        assert_eq!(engine.css(end), target.css_variables());
    }

    #[test]
    fn reduce_motion_snaps_every_update() {
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine.apply_palettes(Palette::RESTING_DARK, Palette::RESTING_LIGHT, 0.0, false);
        engine.set_reduce_motion(true);
        engine.set_mode(ColorMode::Light, 1.0, true);
        assert!(engine.settled(1.0));
        assert_eq!(engine.css(1.0), Palette::RESTING_LIGHT.css_variables());
    }

    #[test]
    fn mode_switch_crossfades_between_dark_and_light() {
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine.apply_palettes(Palette::RESTING_DARK, Palette::RESTING_LIGHT, 0.0, false);
        let rgba = solid_rgba([40, 90, 200], 12);
        engine.apply_seed_rgba8(&rgba, 1.0, false).expect("seed");
        let dark_css = engine.target_css();
        assert!(engine.set_mode(ColorMode::Light, 2.0, true));
        assert!(engine.is_animating(2.0));
        assert_eq!(engine.css(2.0), dark_css);
        let end = 2.0 + ThemeEngine::duration_ms() / 1000.0;
        let light_css = engine.css(end);
        assert_ne!(light_css, dark_css);
        assert_eq!(light_css, engine.target_css());
        assert!(!engine.set_mode(ColorMode::Light, 3.0, true));
    }

    #[test]
    fn option_changes_regenerate_a_seeded_scheme() {
        let rgba = solid_rgba([120, 160, 90], 12);
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine.apply_seed_rgba8(&rgba, 0.0, false).expect("seed");
        let before = engine.target_css();

        let mut options = engine.options();
        options.contrast = 0.8;
        options.variant = VariantChoice::Vibrant;
        assert!(engine.set_options(options, 1.0, false).expect("options"));
        let after = engine.target_css();
        assert_ne!(before, after);
        assert_eq!(engine.options().variant, VariantChoice::Vibrant);

        // Idempotent: unchanged knobs report no repaint.
        assert!(!engine.set_options(options, 2.0, false).expect("options"));
    }

    #[test]
    fn option_changes_are_validated() {
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        let mut options = engine.options();
        options.contrast = f64::NAN;
        assert_eq!(
            engine.set_options(options, 0.0, false),
            Err(ThemeError::InvalidNumber("contrast"))
        );
        options.contrast = 2.0;
        options.saturation = -9.0;
        engine.set_options(options, 0.0, false).expect("clamped");
        assert!(engine.options().contrast <= 1.0);
        assert!(engine.options().saturation >= -1.0);
    }

    #[test]
    fn cached_argb_palettes_round_trip() {
        let dark = Palette::RESTING_DARK;
        let light = Palette::RESTING_LIGHT;
        let dark_argb: Vec<u32> = luthesca_theme::Role::ALL
            .iter()
            .map(|role| luthesca_theme::argb(dark.role(*role)))
            .collect();
        let light_argb: Vec<u32> = luthesca_theme::Role::ALL
            .iter()
            .map(|role| luthesca_theme::argb(light.role(*role)))
            .collect();
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine
            .apply_argbs(&dark_argb, &light_argb, 0.0, false)
            .expect("argb");
        assert_eq!(engine.palette(), dark);
        assert_eq!(
            engine.apply_argbs(&dark_argb[..31], &light_argb, 0.0, false),
            Err(ThemeError::PaletteLength {
                which: "dark",
                len: 31
            })
        );
    }

    #[test]
    fn seed_and_rule_helpers_are_consistent() {
        let engine = ThemeEngine::new(ColorMode::Dark);
        let rule = engine.rule(0.0);
        assert!(rule.starts_with(":root {\n"));
        assert!(rule.ends_with("}\n"));
        assert_eq!(rule.matches("--md-sys-color-").count(), CSS_VARIABLE_COUNT);
        assert_eq!(
            css_block(" :root ", &Palette::RESTING_DARK),
            rule,
            "selector whitespace is trimmed"
        );
        assert!(css_block("", &Palette::RESTING_DARK).starts_with(":root {"));
    }

    #[test]
    fn js_name_parsing_errors_are_precise() {
        assert_eq!(parse_mode(" Light "), Ok(ColorMode::Light));
        assert_eq!(parse_variant("vibrant"), Ok(VariantChoice::Vibrant));
        assert_eq!(parse_spec("2021"), Ok(Spec::Spec2021));
        assert_eq!(parse_source("colorful"), Ok(SourceMode::Colorful));
        assert_eq!(
            parse_mode("sepia"),
            Err(ThemeError::UnknownMode("sepia".to_owned()))
        );
        assert_eq!(
            parse_spec("2022"),
            Err(ThemeError::UnknownSpec("2022".to_owned()))
        );
        assert!(parse_variant("not-a-variant").is_err());
        assert!(parse_source("not-a-source").is_err());
    }

    #[test]
    fn one_shot_cover_helper_matches_the_engine() {
        let rgba = solid_rgba([40, 90, 200], 8);
        let options = ThemeOptions::default();
        let css = css_from_cover_rgba8(&rgba, ColorMode::Dark, &options).expect("css");
        let mut engine = ThemeEngine::new(ColorMode::Dark);
        engine
            .apply_seed_rgba8(&rgba, 0.0, false)
            .expect("engine css");
        assert_eq!(css, engine.target_css());
    }
}
