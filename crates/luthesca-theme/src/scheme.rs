//! Material 3 dynamic color scheme generation.
//!
//! Ported from MUSIKA's `colors/scheme.rs` (THM-6 R2): one seed color becomes
//! the complete dark *and* light 32-role palettes through the crate's
//! `DynamicScheme`.
//!
//! Three palette specs are available:
//! - [`Spec::Spec2021`] — the `material-colors` default (what matugen emits);
//! - [`Spec::Spec2025`] — Material's 2025 spec;
//! - [`Spec::Dms`] — the default: DMS parity (2025 palettes with DMS's raised
//!   accent chromas and calm Tonal Spot neutral surfaces, ported from DMS
//!   `spec.go`), paired with [`DEFAULT_CONTRAST`] `0.4` as in §B.1.1.
//!
//! [`VariantChoice::Smart`] converts the cover's Hasler–Süsstrunk
//! colorfulness into the scheme family (`> 70` Vibrant, `20..=70` Tonal Spot,
//! `6..20` Neutral, `< 6` Monochrome), so a neon manga cover and a quiet novel
//! both get an appropriate palette without user tweaking.

use std::collections::BTreeMap;

use material_colors::color::Rgb;
use material_colors::dynamic_color::{
    DynamicScheme, Platform, Role as MaterialRole, SpecVersion, Variant,
};
use material_colors::hct::Hct;
use material_colors::palette::TonalPalette;

use crate::palette::{ColorMode, Palette, ROLE_COUNT, Role};
use crate::seed::{self, SeedError, SourceMode};

/// Default Material contrast offset (`0.4`).
///
/// The Material scale is `-1..=1`; `0` is the spec baseline and `0.4` gives the
/// palette roughly 40% more separation than the baseline, as pinned in §B.1.1.
pub const DEFAULT_CONTRAST: f64 = 0.4;

/// Palette spec versions exposed by the settings screen (`dms` / `2025` /
/// `2021`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Spec {
    /// The crate default (matugen parity).
    Spec2021,
    /// Material's 2025 spec.
    Spec2025,
    /// The default: DMS parity (2025 + raised accent chromas).
    #[default]
    Dms,
}

impl Spec {
    /// Every spec, in settings order.
    pub const ALL: [Self; 3] = [Self::Dms, Self::Spec2025, Self::Spec2021];

    /// Stable spec name (`dms` / `2025` / `2021`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Spec2021 => "2021",
            Self::Spec2025 => "2025",
            Self::Dms => "dms",
        }
    }

    /// Parses `dms`, `2025`/`spec2025`, `2021`/`spec2021`.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("dms") {
            Some(Self::Dms)
        } else if name.eq_ignore_ascii_case("2025") || name.eq_ignore_ascii_case("spec2025") {
            Some(Self::Spec2025)
        } else if name.eq_ignore_ascii_case("2021") || name.eq_ignore_ascii_case("spec2021") {
            Some(Self::Spec2021)
        } else {
            None
        }
    }
}

/// The scheme family to build; [`VariantChoice::Smart`] picks per cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VariantChoice {
    /// Choose by Hasler-Süsstrunk colorfulness (the default).
    #[default]
    Smart,
    /// Calm, low-chroma M3 tonal spot.
    TonalSpot,
    /// Loud, high-chroma scheme.
    Vibrant,
    /// Expressive rotated-hue scheme.
    Expressive,
    /// Near-greyscale neutral scheme.
    Neutral,
    /// Fully greyscale scheme.
    Monochrome,
    /// Faithful to the seed color's chroma.
    Fidelity,
    /// Content-based (seed-driven) scheme.
    Content,
    /// Rainbow multi-hue scheme.
    Rainbow,
    /// Fruit-salad multi-hue scheme.
    FruitSalad,
}

impl VariantChoice {
    /// Every choice, `Smart` first.
    pub const ALL: [Self; 10] = [
        Self::Smart,
        Self::TonalSpot,
        Self::Vibrant,
        Self::Expressive,
        Self::Neutral,
        Self::Monochrome,
        Self::Fidelity,
        Self::Content,
        Self::Rainbow,
        Self::FruitSalad,
    ];

    /// Stable name used by the settings screen and the cache tag.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Smart => "smart",
            Self::TonalSpot => "tonal_spot",
            Self::Vibrant => "vibrant",
            Self::Expressive => "expressive",
            Self::Neutral => "neutral",
            Self::Monochrome => "monochrome",
            Self::Fidelity => "fidelity",
            Self::Content => "content",
            Self::Rainbow => "rainbow",
            Self::FruitSalad => "fruit_salad",
        }
    }

    /// Parses a [`VariantChoice`] name (trimmed, case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|choice| name.eq_ignore_ascii_case(choice.name()))
    }

    /// Resolves the concrete scheme for an image's colorfulness.
    pub fn resolve(self, colorfulness: f64) -> Variant {
        match self {
            Self::Smart => smart_variant(colorfulness),
            Self::TonalSpot => Variant::TonalSpot,
            Self::Vibrant => Variant::Vibrant,
            Self::Expressive => Variant::Expressive,
            Self::Neutral => Variant::Neutral,
            Self::Monochrome => Variant::Monochrome,
            Self::Fidelity => Variant::Fidelity,
            Self::Content => Variant::Content,
            Self::Rainbow => Variant::Rainbow,
            Self::FruitSalad => Variant::FruitSalad,
        }
    }
}

/// matugen's `smart_scheme` mapping (dark-only): loud covers get a vibrant
/// scheme, flat ones settle for neutral or monochrome (§B.1.1).
pub fn smart_variant(colorfulness: f64) -> Variant {
    if !colorfulness.is_finite() || colorfulness < 6.0 {
        Variant::Monochrome
    } else if colorfulness < 20.0 {
        Variant::Neutral
    } else if colorfulness <= 70.0 {
        Variant::TonalSpot
    } else {
        Variant::Vibrant
    }
}

/// Stable name of a resolved [`Variant`] (`tonal_spot`, `vibrant`, …).
pub fn variant_name(variant: Variant) -> &'static str {
    match variant {
        Variant::Monochrome => "monochrome",
        Variant::Neutral => "neutral",
        Variant::TonalSpot => "tonal_spot",
        Variant::Vibrant => "vibrant",
        Variant::Expressive => "expressive",
        Variant::Fidelity => "fidelity",
        Variant::Content => "content",
        Variant::Rainbow => "rainbow",
        Variant::FruitSalad => "fruit_salad",
        Variant::Cmf => "cmf",
    }
}

/// Generation knobs. Anything that changes the role map must be part of
/// [`ThemeOptions::generator`] so stored schemes invalidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeOptions {
    /// Scheme family; `Smart` by default.
    pub variant: VariantChoice,
    /// Material contrast offset `-1..=1`; [`DEFAULT_CONTRAST`] by default.
    pub contrast: f64,
    /// HCT chroma offset: `-1` greyscale, `0` unchanged, `+1` double chroma.
    pub saturation: f64,
    /// Seed extraction mode.
    pub source: SourceMode,
    /// Palette spec version.
    pub spec: Spec,
}

impl Default for ThemeOptions {
    fn default() -> Self {
        Self {
            variant: VariantChoice::Smart,
            contrast: DEFAULT_CONTRAST,
            saturation: 0.0,
            source: SourceMode::Dominant,
            spec: Spec::Dms,
        }
    }
}

impl ThemeOptions {
    /// Cache tag: any knob change invalidates stored schemes.
    pub fn generator(&self) -> String {
        format!(
            "luthesca-theme/{}/{}/{}/{:.2}/{:.2}",
            self.spec.name(),
            self.variant.name(),
            self.source.name(),
            self.contrast,
            self.saturation
        )
    }
}

/// A generated cover scheme: one seed, its colorfulness, the resolved variant
/// and the complete dark + light 32-role palettes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorScheme {
    /// ARGB-free sRGB seed color the palettes were generated from.
    pub seed: Rgb,
    /// Image colorfulness that drove [`VariantChoice::Smart`].
    pub colorfulness: f64,
    /// Concrete scheme family after `Smart` resolution.
    pub resolved_variant: Variant,
    /// The knobs the scheme was generated with.
    pub options: ThemeOptions,
    dark: Palette,
    light: Palette,
}

impl ColorScheme {
    /// Builds both palettes from an explicit seed color.
    ///
    /// Mirrors MUSIKA's explicit-seed-override path: an explicit seed carries
    /// no image, so colorfulness is `0.0` and `Smart` resolves to Monochrome
    /// (pass [`ColorScheme::from_seed_with_colorfulness`] to override).
    pub fn from_seed(seed: Rgb, options: &ThemeOptions) -> Self {
        Self::build(seed, 0.0, options)
    }

    /// Builds both palettes from a cached seed + colorfulness pair.
    pub fn from_seed_with_colorfulness(
        seed: Rgb,
        colorfulness: f64,
        options: &ThemeOptions,
    ) -> Self {
        Self::build(seed, colorfulness, options)
    }

    /// Extracts a seed from opaque sampled pixels and builds both palettes.
    pub fn from_pixels(pixels: &[Rgb], options: &ThemeOptions) -> Result<Self, SeedError> {
        let seed = seed::extract(pixels, options.source)?;
        Ok(Self::from_seed_with_colorfulness(
            seed.color,
            seed.colorfulness,
            options,
        ))
    }

    /// Extracts a seed from tightly packed RGBA8 pixels and builds both
    /// palettes (transparent pixels are ignored).
    pub fn from_rgba8(rgba: &[u8], options: &ThemeOptions) -> Result<Self, SeedError> {
        let seed = seed::extract_rgba8(rgba, options.source)?;
        Ok(Self::from_seed_with_colorfulness(
            seed.color,
            seed.colorfulness,
            options,
        ))
    }

    fn build(seed: Rgb, colorfulness: f64, options: &ThemeOptions) -> Self {
        let colorfulness = sanitize_colorfulness(colorfulness);
        let contrast = unit(options.contrast, DEFAULT_CONTRAST);
        let saturation = unit(options.saturation, 0.0);
        let resolved_variant = options.variant.resolve(colorfulness);
        let seeded = saturated(seed, saturation);
        let spec = options.spec;

        Self {
            seed,
            colorfulness,
            resolved_variant,
            options: *options,
            dark: resolved_palette(&dynamic_scheme(
                seeded,
                resolved_variant,
                spec,
                contrast,
                true,
            )),
            light: resolved_palette(&dynamic_scheme(
                seeded,
                resolved_variant,
                spec,
                contrast,
                false,
            )),
        }
    }

    /// The palette for `mode`.
    pub const fn palette(&self, mode: ColorMode) -> &Palette {
        match mode {
            ColorMode::Dark => &self.dark,
            ColorMode::Light => &self.light,
        }
    }

    /// The dark palette.
    pub const fn dark(&self) -> &Palette {
        &self.dark
    }

    /// The light palette.
    pub const fn light(&self) -> &Palette {
        &self.light
    }

    /// The concrete scheme family name (`tonal_spot`, `vibrant`, …).
    pub fn variant_name(&self) -> &'static str {
        variant_name(self.resolved_variant)
    }

    /// The spec the scheme was generated with.
    pub const fn spec(&self) -> Spec {
        self.options.spec
    }

    /// The requested variant choice (`Smart` or an explicit family).
    pub const fn variant(&self) -> VariantChoice {
        self.options.variant
    }

    /// The complete `role name -> #rrggbb` map for `mode`, ready for the
    /// cached `dark_json` / `light_json` columns.
    pub fn hex_map(&self, mode: ColorMode) -> BTreeMap<&'static str, String> {
        self.palette(mode).hex_map()
    }

    /// The palette for `mode` rendered as 32 CSS custom properties.
    pub fn css_variables(&self, mode: ColorMode) -> String {
        self.palette(mode).css_variables()
    }
}

/// Builds the `DynamicScheme` for one spec; the palette source differs per
/// [`Spec`], role resolution always runs through the crate's `DynamicScheme`.
pub fn dynamic_scheme(
    seed: Rgb,
    variant: Variant,
    spec: Spec,
    contrast: f64,
    is_dark: bool,
) -> DynamicScheme {
    let hct = Hct::new(seed);
    let contrast = unit(contrast, DEFAULT_CONTRAST);
    match spec {
        Spec::Spec2021 => spec_scheme(hct, variant, SpecVersion::Spec2021, contrast, is_dark),
        Spec::Spec2025 => spec_scheme(hct, variant, SpecVersion::Spec2025, contrast, is_dark),
        Spec::Dms => dms_scheme(hct, variant, contrast, is_dark),
    }
}

fn spec_scheme(
    hct: Hct,
    variant: Variant,
    version: SpecVersion,
    contrast: f64,
    is_dark: bool,
) -> DynamicScheme {
    DynamicScheme::from_spec(
        hct,
        variant,
        is_dark,
        Some(contrast),
        Platform::Phone,
        version,
    )
}

/// DMS parity (`newDMSScheme` in `spec.go`): 2025 palettes with raised accent
/// chromas, and neutral surfaces always taken from Tonal Spot. Tonal Spot runs
/// Vibrant's tone rules; Expressive keeps its 2021 rotated hues.
fn dms_scheme(hct: Hct, variant: Variant, contrast: f64, is_dark: bool) -> DynamicScheme {
    let neutral = spec_scheme(
        hct,
        Variant::TonalSpot,
        SpecVersion::Spec2025,
        contrast,
        is_dark,
    );

    let (rules, chromas) = match variant {
        Variant::TonalSpot => (Variant::Vibrant, (40.0, 28.0, 36.0)),
        Variant::Expressive => (Variant::TonalSpot, (48.0, 40.0, 48.0)),
        Variant::Neutral => (Variant::Neutral, (20.0, 12.0, 28.0)),
        _ => {
            // Vibrant, and anything the 2025 spec does not define: keep the
            // variant's own palettes, only the neutral surfaces come from
            // Tonal Spot.
            let mut scheme = spec_scheme(hct, variant, SpecVersion::Spec2025, contrast, is_dark);
            scheme.neutral_palette = neutral.neutral_palette;
            scheme.neutral_variant_palette = neutral.neutral_variant_palette;
            return scheme;
        }
    };

    let own = spec_scheme(hct, variant, SpecVersion::Spec2025, contrast, is_dark);
    let (secondary_hue, tertiary_hue) = if variant == Variant::Expressive {
        // 2025 Expressive dropped the rotated secondary/tertiary; they are its
        // identity, so take the hues from 2021.
        let old = spec_scheme(hct, variant, SpecVersion::Spec2021, contrast, is_dark);
        (old.secondary_palette.hue(), old.tertiary_palette.hue())
    } else {
        (own.secondary_palette.hue(), own.tertiary_palette.hue())
    };

    let mut scheme = spec_scheme(hct, rules, SpecVersion::Spec2025, contrast, is_dark);
    scheme.primary_palette = TonalPalette::of(own.primary_palette.hue(), chromas.0);
    scheme.secondary_palette = TonalPalette::of(secondary_hue, chromas.1);
    scheme.tertiary_palette = TonalPalette::of(tertiary_hue, chromas.2);
    scheme.neutral_palette = neutral.neutral_palette;
    scheme.neutral_variant_palette = neutral.neutral_variant_palette;
    scheme
}

/// Resolves all 32 roles of one scheme through a shared tone cache.
fn resolved_palette(scheme: &DynamicScheme) -> Palette {
    let resolver = scheme.resolver();
    let mut roles = [Rgb::default(); ROLE_COUNT];
    for role in Role::ALL {
        roles[role.index()] = resolver.rgb(material_role(role));
    }
    Palette::from_roles(roles)
}

fn material_role(role: Role) -> MaterialRole {
    match role {
        Role::Primary => MaterialRole::Primary,
        Role::OnPrimary => MaterialRole::OnPrimary,
        Role::PrimaryContainer => MaterialRole::PrimaryContainer,
        Role::OnPrimaryContainer => MaterialRole::OnPrimaryContainer,
        Role::Secondary => MaterialRole::Secondary,
        Role::OnSecondary => MaterialRole::OnSecondary,
        Role::SecondaryContainer => MaterialRole::SecondaryContainer,
        Role::OnSecondaryContainer => MaterialRole::OnSecondaryContainer,
        Role::Tertiary => MaterialRole::Tertiary,
        Role::OnTertiary => MaterialRole::OnTertiary,
        Role::TertiaryContainer => MaterialRole::TertiaryContainer,
        Role::OnTertiaryContainer => MaterialRole::OnTertiaryContainer,
        Role::Error => MaterialRole::Error,
        Role::OnError => MaterialRole::OnError,
        Role::ErrorContainer => MaterialRole::ErrorContainer,
        Role::OnErrorContainer => MaterialRole::OnErrorContainer,
        Role::Background => MaterialRole::Background,
        Role::OnBackground => MaterialRole::OnBackground,
        Role::Surface => MaterialRole::Surface,
        Role::OnSurface => MaterialRole::OnSurface,
        Role::SurfaceVariant => MaterialRole::SurfaceVariant,
        Role::OnSurfaceVariant => MaterialRole::OnSurfaceVariant,
        Role::SurfaceContainerLowest => MaterialRole::SurfaceContainerLowest,
        Role::SurfaceContainerLow => MaterialRole::SurfaceContainerLow,
        Role::SurfaceContainer => MaterialRole::SurfaceContainer,
        Role::SurfaceContainerHigh => MaterialRole::SurfaceContainerHigh,
        Role::SurfaceContainerHighest => MaterialRole::SurfaceContainerHighest,
        Role::Outline => MaterialRole::Outline,
        Role::OutlineVariant => MaterialRole::OutlineVariant,
        Role::InverseSurface => MaterialRole::InverseSurface,
        Role::InverseOnSurface => MaterialRole::InverseOnSurface,
        Role::SurfaceTint => MaterialRole::SurfaceTint,
    }
}

/// Scales the seed's HCT chroma: `-1` removes all color, `0` keeps the
/// extracted seed, `+1` doubles it (the HCT solver clamps to the sRGB gamut).
fn saturated(seed: Rgb, saturation: f64) -> Rgb {
    if !saturation.is_finite() || saturation.abs() < f64::EPSILON {
        return seed;
    }
    let mut hct = Hct::new(seed);
    hct.set_chroma((hct.get_chroma() * (1.0 + saturation.clamp(-1.0, 1.0))).clamp(0.0, 200.0));
    Rgb::from(hct)
}

/// Clamps an option to `-1..=1`, substituting `fallback` for NaN/inf.
fn unit(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        fallback
    }
}

fn sanitize_colorfulness(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}
