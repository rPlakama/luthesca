//! Cover seed extraction: `QuantizerCelebi`, `Dominant`/`Colorful` scoring and
//! the Hasler–Süsstrunk colorfulness metric.
//!
//! Ported from MUSIKA's `colors/seed.rs` (§B.1.1: *"Every scanned cover
//! extracts a seed color (`QuantizerCelebi`, 128 clusters, 112 px sample) +
//! Hasler–Süsstrunk `colorfulness` metric"*).
//!
//! The image decoder itself stays on the server (`luthesca-server` owns
//! `image`/`jpeg-decoder`): this module consumes the already-sampled opaque
//! pixels so the exact same scoring code runs natively and inside the WASM
//! client. Sampling guidance lives in the constants below
//! ([`THUMBNAIL`], [`MAX_SOURCE_EDGE`], [`MAX_COLORS`]).
//!
//! Two extraction modes follow DMS (`sourcecolor.go` / caelestia):
//! - [`SourceMode::Dominant`] is matugen's `Score` pick — the most suitable
//!   cluster for a UI theme, filtered for enough chroma and usage;
//! - [`SourceMode::Colorful`] is caelestia's scoring with hue-excitement
//!   windows and a descending chroma/tone cutoff so a small vivid region can
//!   beat a large muted one.

use std::fmt;

use material_colors::color::Rgb;
use material_colors::dislike::fix_if_disliked;
use material_colors::hct::Hct;
use material_colors::quantize::{Quantizer, QuantizerCelebi, QuantizerResult};
use material_colors::score::Score;

/// Quantizer cluster budget fed to `QuantizerCelebi` (matugen uses 128).
pub const MAX_COLORS: usize = 128;
/// Thumbnail side the palette pipeline samples before quantizing
/// (matugen/MUSIKA use 112 px).
pub const THUMBNAIL: u32 = 112;
/// Refuse pathological art before decoding it (same `8192 px` pre-decode
/// guard as the cover pipeline in §A.1.4).
pub const MAX_SOURCE_EDGE: u32 = 8192;
/// Extraction pipeline version; any scoring change must bump it so cached
/// seeds invalidate.
pub const ENGINE: &str = "seed-v1";

/// caelestia scoring weights, ported from DMS `sourcecolor.go`.
const SCORE_TARGET_CHROMA: f64 = 48.0;
const SCORE_WEIGHT_PROPORTION: f64 = 0.7;
const SCORE_WEIGHT_CHROMA_ABOVE: f64 = 0.3;
const SCORE_WEIGHT_CHROMA_BELOW: f64 = 0.1;
/// Half-width of the hue-excitement window (matugen uses `hue - 14 ..= hue + 15`).
const HUE_WINDOW: i32 = 14;
/// Last cutoff tried by [`colorful`]'s descending chroma/tone scan.
const COLORFUL_CUTOFF_MAX: i32 = 20;

/// Where an image's seed color comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SourceMode {
    /// matugen's own [`Score`] pick (the historical default).
    #[default]
    Dominant,
    /// caelestia-style vivid scoring (DMS `scoreColors`).
    Colorful,
}

impl SourceMode {
    /// Every mode, dominant first.
    pub const ALL: [Self; 2] = [Self::Dominant, Self::Colorful];

    /// Stable mode name used in cache keys (`dominant` / `colorful`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dominant => "dominant",
            Self::Colorful => "colorful",
        }
    }

    /// Parses `dominant` (also `default`) / `colorful` (trimmed,
    /// case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("dominant") || name.eq_ignore_ascii_case("default") {
            Some(Self::Dominant)
        } else if name.eq_ignore_ascii_case("colorful") {
            Some(Self::Colorful)
        } else {
            None
        }
    }
}

/// A resolved cover seed plus the image colorfulness that drives
/// `VariantChoice::Smart`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seed {
    /// The quantized, scored source color.
    pub color: Rgb,
    /// Hasler–Süsstrunk colorfulness of the sampled pixels (0–255 scale).
    pub colorfulness: f64,
    /// The extraction mode that produced the color.
    pub mode: SourceMode,
}

/// Why seed extraction failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedError {
    /// The cover contained no opaque pixels (or an empty pixel slice).
    NoPixels,
    /// Quantization/scoring produced no color suitable for a theme.
    NoUsableColor,
}

impl fmt::Display for SeedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPixels => formatter.write_str("cover has no opaque pixels"),
            Self::NoUsableColor => formatter.write_str("cover produced no usable seed color"),
        }
    }
}

impl std::error::Error for SeedError {}

/// Extracts the seed color and colorfulness from opaque sRGB pixels.
///
/// `pixels` is normally a 112² thumbnail's opaque pixels (see [`THUMBNAIL`]);
/// the caller owns decoding, downscaling and the [`MAX_SOURCE_EDGE`] guard.
pub fn extract(pixels: &[Rgb], mode: SourceMode) -> Result<Seed, SeedError> {
    if pixels.is_empty() {
        return Err(SeedError::NoPixels);
    }

    let population = QuantizerCelebi::quantize(pixels, MAX_COLORS);
    let color = match mode {
        SourceMode::Dominant => dominant(&population)?,
        SourceMode::Colorful => colorful(&population)?,
    };
    Ok(Seed {
        color,
        colorfulness: colorfulness(pixels),
        mode,
    })
}

/// Extracts the seed from tightly packed RGBA8 pixels, ignoring transparent
/// pixels exactly like MUSIKA's decoder (`alpha == 255`).
pub fn extract_rgba8(rgba: &[u8], mode: SourceMode) -> Result<Seed, SeedError> {
    let pixels: Vec<Rgb> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[3] == u8::MAX)
        .map(|pixel| Rgb::new(pixel[0], pixel[1], pixel[2]))
        .collect();
    extract(&pixels, mode)
}

/// matugen's pick: quantize, drop low-chroma/rare clusters, take the highest
/// scored color (`Score::score` guarantees a fallback color).
fn dominant(population: &QuantizerResult) -> Result<Rgb, SeedError> {
    Score::score(&population.color_to_count, None, None, Some(true))
        .first()
        .copied()
        .ok_or(SeedError::NoUsableColor)
}

/// caelestia's pick (DMS `scoreColors`): no chroma filtering, hue excitement
/// windows and a descending chroma/tone cutoff, so a small vivid region beats
/// a large muted one.
fn colorful(population: &QuantizerResult) -> Result<Rgb, SeedError> {
    // Sorted so the stable sort below and the cutoff scan resolve ties the
    // same way every run; the quantizer's insertion order is not a contract.
    let mut keys: Vec<Rgb> = population.color_to_count.keys().copied().collect();
    keys.sort_by_key(|color| color.as_argb_u32());

    let mut hue_population = [0_u32; 360];
    let mut total = 0_u64;
    let mut colors: Vec<Hct> = Vec::with_capacity(keys.len());
    for key in keys {
        let count = population.color_to_count.get(&key).copied().unwrap_or(0);
        let hct = Hct::new(key);
        hue_population[normalize_degree(hct.get_hue() as i32)] += count;
        total += u64::from(count);
        colors.push(hct);
    }
    if total == 0 {
        return Err(SeedError::NoUsableColor);
    }

    // Hues with more usage in a neighbouring 30 degree slice score higher.
    let mut excited = [0.0_f64; 360];
    for (hue, count) in hue_population.iter().enumerate() {
        let proportion = f64::from(*count) / total as f64;
        for degree in hue as i32 - HUE_WINDOW..=hue as i32 + HUE_WINDOW + 1 {
            excited[normalize_degree(degree)] += proportion;
        }
    }

    let mut scored: Vec<(Hct, f64)> = colors
        .iter()
        .map(|hct| {
            let proportion = excited[normalize_degree(hct.get_hue().round() as i32)];
            let chroma_weight = if hct.get_chroma() < SCORE_TARGET_CHROMA {
                SCORE_WEIGHT_CHROMA_BELOW
            } else {
                SCORE_WEIGHT_CHROMA_ABOVE
            };
            let score = proportion * 100.0 * SCORE_WEIGHT_PROPORTION
                + (hct.get_chroma() - SCORE_TARGET_CHROMA) * chroma_weight;
            (*hct, score)
        })
        .collect();
    scored.sort_by(|left, right| right.1.total_cmp(&left.1));

    for cutoff in (0..=COLORFUL_CUTOFF_MAX).rev() {
        let cutoff = f64::from(cutoff);
        for (hct, _) in &scored {
            if hct.get_chroma() > cutoff && hct.get_tone() > cutoff * 3.0 {
                return Ok(fix_if_disliked(*hct).into());
            }
        }
    }
    Err(SeedError::NoUsableColor)
}

/// Hasler–Süsstrunk colorfulness of the sampled pixels (0–255 scale):
/// `sqrt(σrg² + σyb²) + 0.3·sqrt(μrg² + μyb²)`.
///
/// `> 70` means a vivid cover (Smart → Vibrant), `< 6` a monochrome one
/// (Smart → Monochrome), see §B.1.1.
pub fn colorfulness(pixels: &[Rgb]) -> f64 {
    if pixels.is_empty() {
        return 0.0;
    }
    let count = pixels.len() as f64;

    let mut mean_rg = 0.0;
    let mut mean_yb = 0.0;
    for pixel in pixels {
        let (red, green, blue) = (
            f64::from(pixel.red),
            f64::from(pixel.green),
            f64::from(pixel.blue),
        );
        mean_rg += red - green;
        mean_yb += 0.5 * (red + green) - blue;
    }
    mean_rg /= count;
    mean_yb /= count;

    let mut variance_rg = 0.0;
    let mut variance_yb = 0.0;
    for pixel in pixels {
        let (red, green, blue) = (
            f64::from(pixel.red),
            f64::from(pixel.green),
            f64::from(pixel.blue),
        );
        let rg = red - green - mean_rg;
        let yb = 0.5 * (red + green) - blue - mean_yb;
        variance_rg += rg * rg;
        variance_yb += yb * yb;
    }
    let sigma_rg = (variance_rg / count).sqrt();
    let sigma_yb = (variance_yb / count).sqrt();

    (sigma_rg.powi(2) + sigma_yb.powi(2)).sqrt() + 0.3 * (mean_rg.powi(2) + mean_yb.powi(2)).sqrt()
}

fn normalize_degree(degree: i32) -> usize {
    degree.rem_euclid(360) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repeat(pixels: &[Rgb], times: usize) -> Vec<Rgb> {
        let mut repeated = Vec::with_capacity(pixels.len() * times);
        for _ in 0..times {
            repeated.extend_from_slice(pixels);
        }
        repeated
    }

    fn vivid_pixels() -> Vec<Rgb> {
        repeat(&[Rgb::new(255, 0, 0), Rgb::new(0, 255, 0)], 32)
    }

    fn flat_grey_pixels() -> Vec<Rgb> {
        repeat(&[Rgb::new(128, 128, 128)], 64)
    }

    fn duo_pixels() -> Vec<Rgb> {
        repeat(&[Rgb::new(220, 40, 40), Rgb::new(30, 60, 220)], 48)
    }

    #[test]
    fn pipeline_constants_are_pinned() {
        assert_eq!(MAX_COLORS, 128);
        assert_eq!(THUMBNAIL, 112);
        assert_eq!(MAX_SOURCE_EDGE, 8192);
        assert_eq!(ENGINE, "seed-v1");
    }

    #[test]
    fn colorfulness_matches_the_known_fixtures() {
        assert_eq!(colorfulness(&[]), 0.0);
        assert_eq!(colorfulness(&flat_grey_pixels()), 0.0);

        // Red/green opponents: σrg = 255, μyb = 127.5, all other terms zero.
        let vivid = vivid_pixels();
        assert!((colorfulness(&vivid) - 293.25).abs() < 1e-9);

        // Bands used by `VariantChoice::Smart` (§B.1.1).
        let tonal = repeat(&[Rgb::new(140, 100, 100), Rgb::new(100, 140, 100)], 32);
        assert!((colorfulness(&tonal) - 46.0).abs() < 1e-9);
        let neutral = repeat(&[Rgb::new(110, 100, 100), Rgb::new(100, 110, 100)], 32);
        assert!((colorfulness(&neutral) - 11.5).abs() < 1e-9);
        let monochrome = repeat(&[Rgb::new(103, 100, 100), Rgb::new(100, 103, 100)], 32);
        assert!((colorfulness(&monochrome) - 3.45).abs() < 1e-9);
    }

    #[test]
    fn extraction_is_deterministic_for_the_same_pixels() {
        let pixels = duo_pixels();
        for mode in SourceMode::ALL {
            let first = extract(&pixels, mode).unwrap();
            let second = extract(&pixels, mode).unwrap();
            assert_eq!(first, second, "{} extraction drifted", mode.name());
            assert_eq!(first.mode, mode);
        }

        let vivid = vivid_pixels();
        assert_eq!(
            extract(&vivid, SourceMode::Dominant).unwrap(),
            extract(&vivid, SourceMode::Dominant).unwrap()
        );
    }

    #[test]
    fn both_modes_return_a_usable_seed_for_a_vivid_cover() {
        let pixels = vivid_pixels();
        let dominant = extract(&pixels, SourceMode::Dominant).unwrap();
        let colorful = extract(&pixels, SourceMode::Colorful).unwrap();

        assert!(dominant.colorfulness > 70.0);
        assert_eq!(dominant.colorfulness, colorful.colorfulness);
        for seed in [dominant, colorful] {
            let hct = Hct::new(seed.color);
            assert!(
                hct.get_chroma() > 30.0,
                "{} seed must be saturated: {hct}",
                seed.mode.name()
            );
            assert!(hct.get_tone() > 0.0);
        }
    }

    #[test]
    fn dominant_falls_back_for_a_flat_grey_cover() {
        let seed = extract(&flat_grey_pixels(), SourceMode::Dominant).unwrap();
        // `Score::score` returns matugen's Google-Blue fallback when every
        // cluster is rejected (no chroma / no usage).
        assert_eq!(seed.color, Rgb::new(66, 133, 244));
        assert_eq!(seed.colorfulness, 0.0);
    }

    #[test]
    fn rgba_sampling_ignores_transparent_pixels() {
        let mut rgba = Vec::new();
        for _ in 0..16 {
            rgba.extend_from_slice(&[220, 40, 40, 255]);
        }
        rgba.extend_from_slice(&[0, 255, 0, 0]); // transparent green: dropped

        let seed = extract_rgba8(&rgba, SourceMode::Dominant).unwrap();
        assert_eq!(seed.color, Rgb::new(220, 40, 40));
        // A flat saturated red still has a non-zero mean opponent magnitude
        // (the metric only collapses to zero for neutral greys).
        assert!(seed.colorfulness > 50.0);
    }

    #[test]
    fn empty_or_transparent_input_is_rejected() {
        assert_eq!(extract(&[], SourceMode::Dominant), Err(SeedError::NoPixels));
        assert_eq!(extract(&[], SourceMode::Colorful), Err(SeedError::NoPixels));
        assert_eq!(
            extract_rgba8(&[1, 2, 3, 0, 4, 5, 6, 0], SourceMode::Colorful),
            Err(SeedError::NoPixels)
        );
        assert_eq!(
            SeedError::NoPixels.to_string(),
            "cover has no opaque pixels"
        );
        assert_eq!(
            SeedError::NoUsableColor.to_string(),
            "cover produced no usable seed color"
        );
    }

    #[test]
    fn source_mode_names_round_trip() {
        for mode in SourceMode::ALL {
            assert_eq!(SourceMode::from_name(mode.name()), Some(mode));
        }
        assert_eq!(SourceMode::from_name("default"), Some(SourceMode::Dominant));
        assert_eq!(
            SourceMode::from_name(" COLORFUL "),
            Some(SourceMode::Colorful)
        );
        assert_eq!(SourceMode::from_name("vibrant"), None);
    }
}
