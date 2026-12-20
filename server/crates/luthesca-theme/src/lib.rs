//! Shared Material 3 HCT dynamic color engine for Luthesca.
//!
//! One crate, two targets: `luthesca-server` computes and caches the
//! `dark_json` / `light_json` role maps for every scanned cover, while
//! `luthesca-wasm` compiles *this same crate* to `wasm32-unknown-unknown` so
//! the settings screen can re-theme in real time (§A.1.7: *"Compiles
//! `luthesca-theme` directly to WASM so users tweaking `contrast`,
//! `saturation`, `variant`, or `spec` (`dms` / `2025` / `2021`) see real-time
//! 60 fps updates to all 32 `--md-sys-color-*` CSS variables with zero server
//! round-trips, plus smooth `PaletteMotion` crossfades"*).
//!
//! The pipeline is a port of MUSIKA's color engine (§B.1.1):
//!
//! 1. [`seed`] — `QuantizerCelebi` (128 clusters) + `Dominant`/`Colorful`
//!    scoring over a 112 px sample, plus the Hasler–Süsstrunk
//!    [`colorfulness`] metric;
//! 2. [`scheme`] — [`Spec`] (`Dms` default, `2025`, `2021`),
//!    [`VariantChoice::Smart`] and [`ColorScheme`]: a seed becomes complete
//!    dark **and** light 32-role [`Palette`]s;
//! 3. [`palette`] — the [`Role`] enum, the resting dark/warm-paper palettes and
//!    CSS/JSON role-map output;
//! 4. [`anim`] — the M3 motion tokens plus [`PaletteMotion`], the 160 ms
//!    crossfade between two palettes.
//!
//! # WASM safety
//!
//! Nothing here touches the filesystem, network, threads, environment
//! variables, `std::time::Instant`/`SystemTime` or Linux-only APIs. Images are
//! decoded by the caller; this crate only scores pixels. The `PaletteMotion`
//! clock is a plain `f64` of monotonic seconds supplied by the caller
//! (`performance.now() / 1000.0` in the browser), which is what makes the same
//! animation logic usable on `wasm32-unknown-unknown`, where `Instant::now()`
//! has no runtime backing without a JS shim.
//!
//! # Example
//!
//! ```
//! use luthesca_theme::{ColorMode, ColorScheme, Palette, PaletteMotion, Rgb, ThemeOptions};
//!
//! // 3x1 RGBA cover sample: two colours (the server/JS side decodes images).
//! let rgba = [220, 40, 40, 255, 30, 60, 220, 255, 220, 40, 40, 255];
//! let scheme = ColorScheme::from_rgba8(&rgba, &ThemeOptions::default())?;
//!
//! // 32 CSS tokens for the JS theme bridge.
//! let dark = scheme.palette(ColorMode::Dark);
//! assert_eq!(dark.hex_map().len(), 32);
//!
//! // 160 ms crossfade between works (the client owns the clock).
//! let mut motion = PaletteMotion::new(Palette::resting(ColorMode::Dark));
//! motion.set(*dark, 0.0, true); // first target snaps
//! assert_eq!(motion.value(0.0), *dark);
//! # Ok::<(), luthesca_theme::SeedError>(())
//! ```

#![forbid(unsafe_code)]

pub mod anim;
pub mod palette;
pub mod scheme;
pub mod seed;

pub use anim::{Curve, EMPHASIZED_MS, PaletteMotion, QUICK_MS, STANDARD_MS, lerp_rgb};
pub use material_colors::color::Rgb;
pub use material_colors::dynamic_color::Variant;
pub use palette::{ColorMode, Palette, ROLE_COUNT, Role, argb, from_argb, hex, parse_hex};
pub use scheme::{
    ColorScheme, DEFAULT_CONTRAST, Spec, ThemeOptions, VariantChoice, dynamic_scheme,
    smart_variant, variant_name,
};
pub use seed::{
    ENGINE as SEED_ENGINE, MAX_COLORS, MAX_SOURCE_EDGE, Seed, SeedError, SourceMode, THUMBNAIL,
    colorfulness, extract, extract_rgba8,
};

/// Workspace identifier exposed so the server and the WASM client can assert
/// that both were built from the same source tree.
pub const CRATE_NAME: &str = "luthesca-theme";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_is_stable() {
        assert_eq!(CRATE_NAME, "luthesca-theme");
    }

    #[test]
    fn wasm_compatible_end_to_end_usage() {
        // The WASM client's entry point: Score/CSS/animation from bytes in
        // memory. No filesystem, network, thread or `Instant` involved.
        let mut rgba = Vec::new();
        for _ in 0..8 {
            rgba.extend_from_slice(&[220, 40, 40, 255]);
        }
        for _ in 0..8 {
            rgba.extend_from_slice(&[20, 160, 170, 255]);
        }
        rgba.extend_from_slice(&[0, 0, 0, 0]); // transparent: ignored

        let options = ThemeOptions::default();
        let scheme = ColorScheme::from_rgba8(&rgba, &options).unwrap();
        assert_eq!(scheme.spec(), Spec::Dms);
        assert_eq!(scheme.variant(), VariantChoice::Smart);
        assert!(scheme.colorfulness > 0.0);

        for mode in ColorMode::ALL {
            let css = scheme.css_variables(mode);
            assert_eq!(css.matches("--md-sys-color-").count(), ROLE_COUNT);
            let map = scheme.hex_map(mode);
            assert_eq!(map.len(), ROLE_COUNT);
            // The JS bridge can restore a cached map losslessly.
            let owned: std::collections::BTreeMap<String, String> = map
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect();
            assert_eq!(Palette::from_hex_map(&owned), Some(*scheme.palette(mode)));
        }

        // 160 ms crossfade with a caller-owned clock (performance.now()).
        let dark = *scheme.palette(ColorMode::Dark);
        let light = *scheme.palette(ColorMode::Light);
        let mut motion = PaletteMotion::new(Palette::resting(ColorMode::Dark));
        motion.set(dark, 0.0, true); // first target snaps
        assert_eq!(motion.value(0.0), dark);
        motion.set(light, 1.0, true);
        assert!(motion.is_animating(1.0));
        assert_eq!(motion.value(1.0), dark);
        let duration = f64::from(STANDARD_MS) / 1000.0;
        assert_eq!(motion.value(1.0 + duration), light);
        assert!(motion.settled(1.0 + duration));
    }

    #[test]
    fn seed_and_hex_helpers_are_exposed() {
        let color = parse_hex("#6750a4").unwrap();
        assert_eq!(hex(color), "#6750a4");
        assert_eq!(from_argb(argb(color)), color);
        assert_eq!(ColorMode::from_name(" light "), Some(ColorMode::Light));
        assert_eq!(
            SourceMode::from_name("colorful"),
            Some(SourceMode::Colorful)
        );
        assert_eq!(SEED_ENGINE, "seed-v1");
        assert_eq!(MAX_COLORS, 128);
    }
}
