//! Scheme-generation integration tests.
//!
//! These live outside `src/scheme.rs` so every engine module stays under the
//! 800 LOC budget; they exercise the crate's public API exactly like
//! `luthesca-server` and `luthesca-wasm` do.

use std::collections::BTreeSet;

use luthesca_theme::{
    ColorMode, ColorScheme, DEFAULT_CONTRAST, Palette, Rgb, Role, SourceMode, Spec, ThemeOptions,
    Variant, VariantChoice, colorfulness, smart_variant, variant_name,
};
use material_colors::contrast::ratio_of_tones;
use material_colors::hct::Hct;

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

fn sample_seed() -> Rgb {
    Rgb::new(0x67, 0x50, 0xa4)
}

#[test]
fn all_32_roles_are_present_and_unique_in_dark_and_light() {
    let options = ThemeOptions {
        variant: VariantChoice::TonalSpot,
        contrast: 0.0,
        ..ThemeOptions::default()
    };
    let scheme = ColorScheme::from_seed(sample_seed(), &options);

    for mode in ColorMode::ALL {
        let map = scheme.hex_map(mode);
        assert_eq!(map.len(), 32, "{} map size", mode.name());

        let names: BTreeSet<&str> = map.keys().copied().collect();
        assert_eq!(names.len(), 32, "{} role names must be unique", mode.name());
        for role in Role::ALL {
            assert!(
                map.contains_key(role.name()),
                "{} missing {}",
                mode.name(),
                role.name()
            );
            assert_eq!(map.get(role.name()).map(String::len), Some(7));
        }
    }

    assert_ne!(
        scheme.hex_map(ColorMode::Dark),
        scheme.hex_map(ColorMode::Light)
    );
    assert_eq!(
        scheme.hex_map(ColorMode::Dark),
        scheme.palette(ColorMode::Dark).hex_map()
    );
    assert_eq!(scheme.dark(), scheme.palette(ColorMode::Dark));
    assert_eq!(scheme.light(), scheme.palette(ColorMode::Light));
}

#[test]
fn generation_is_deterministic_for_the_same_seed() {
    let options = ThemeOptions::default();
    let first = ColorScheme::from_seed(sample_seed(), &options);
    let second = ColorScheme::from_seed(sample_seed(), &options);
    assert_eq!(first, second);
    assert_eq!(first.dark(), second.dark());
    assert_eq!(first.light(), second.light());
    assert_eq!(
        first.hex_map(ColorMode::Dark),
        second.hex_map(ColorMode::Dark)
    );
    assert_eq!(
        first.css_variables(ColorMode::Light),
        second.css_variables(ColorMode::Light)
    );

    // Pixel-driven generation is deterministic too (quantizer + scorer).
    let pixels = vivid_pixels();
    let first = ColorScheme::from_pixels(&pixels, &options).unwrap();
    let second = ColorScheme::from_pixels(&pixels, &options).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.seed, second.seed);
}

#[test]
fn smart_variant_picks_the_colorfulness_winner() {
    // The band table from §B.1.1: > 70 Vibrant, 20..=70 Tonal Spot,
    // 6..20 Neutral, < 6 Monochrome.
    assert_eq!(smart_variant(300.0), Variant::Vibrant);
    assert_eq!(smart_variant(70.01), Variant::Vibrant);
    assert_eq!(smart_variant(70.0), Variant::TonalSpot);
    assert_eq!(smart_variant(46.0), Variant::TonalSpot);
    assert_eq!(smart_variant(20.0), Variant::TonalSpot);
    assert_eq!(smart_variant(19.5), Variant::Neutral);
    assert_eq!(smart_variant(6.0), Variant::Neutral);
    assert_eq!(smart_variant(5.9), Variant::Monochrome);
    assert_eq!(smart_variant(0.0), Variant::Monochrome);
    assert_eq!(smart_variant(f64::NAN), Variant::Monochrome);

    // A known (synthetic) vivid cover: colorfulness > 70 → the Smart
    // scheme must resolve to Vibrant, not Tonal Spot/Monochrome.
    let pixels = vivid_pixels();
    assert!(colorfulness(&pixels) > 70.0);
    let scheme = ColorScheme::from_pixels(&pixels, &ThemeOptions::default()).unwrap();
    assert_eq!(scheme.colorfulness, colorfulness(&pixels));
    assert_eq!(scheme.resolved_variant, Variant::Vibrant);
    assert_eq!(scheme.variant_name(), "vibrant");
    assert_eq!(scheme.variant(), VariantChoice::Smart);

    // Explicit non-Smart choices bypass the colorfulness guess.
    let options = ThemeOptions {
        variant: VariantChoice::Monochrome,
        ..ThemeOptions::default()
    };
    let scheme = ColorScheme::from_pixels(&pixels, &options).unwrap();
    assert_eq!(scheme.resolved_variant, Variant::Monochrome);
    assert_eq!(scheme.variant_name(), "monochrome");
}

#[test]
fn explicit_seed_without_an_image_resolves_monochrome_under_smart() {
    let scheme = ColorScheme::from_seed(sample_seed(), &ThemeOptions::default());
    assert_eq!(scheme.colorfulness, 0.0);
    assert_eq!(scheme.variant_name(), "monochrome");

    // Cached colorfulness restores the Smart decision without the pixels.
    let cached =
        ColorScheme::from_seed_with_colorfulness(sample_seed(), 88.0, &ThemeOptions::default());
    assert_eq!(cached.variant_name(), "vibrant");
    assert_eq!(cached.seed, scheme.seed);
}

#[test]
fn contrast_and_saturation_are_sanitized_and_effective() {
    let neutral = ThemeOptions {
        contrast: f64::NAN,
        saturation: f64::INFINITY,
        variant: VariantChoice::TonalSpot,
        ..ThemeOptions::default()
    };
    let scheme = ColorScheme::from_seed(sample_seed(), &neutral);
    assert!(scheme.options.contrast.is_nan(), "options are echoed as-is");
    // NaN contrast / infinite saturation fall back to the defaults instead
    // of poisoning the HCT solver: the result matches the explicit options.
    let sanitized = ColorScheme::from_seed(
        sample_seed(),
        &ThemeOptions {
            contrast: DEFAULT_CONTRAST,
            saturation: 0.0,
            ..neutral
        },
    );
    assert_eq!(
        scheme.hex_map(ColorMode::Dark),
        sanitized.hex_map(ColorMode::Dark)
    );

    // Saturation rescales the seed chroma; Fidelity keeps the seed's own
    // chroma, so `-1` really desaturates the accent while `0` keeps it.
    let faithful = ThemeOptions {
        variant: VariantChoice::Fidelity,
        contrast: 0.4,
        ..ThemeOptions::default()
    };
    let grey = ColorScheme::from_seed(
        Rgb::new(0xe0, 0x20, 0x40),
        &ThemeOptions {
            saturation: -1.0,
            ..faithful
        },
    );
    let primary = grey.palette(ColorMode::Dark).role(Role::Primary);
    assert!(Hct::new(primary).get_chroma() < 5.0, "disabled chroma");

    let loud = ColorScheme::from_seed(Rgb::new(0xe0, 0x20, 0x40), &faithful);
    let primary = loud.palette(ColorMode::Dark).role(Role::Primary);
    assert!(Hct::new(primary).get_chroma() > 10.0, "kept chroma");
}

#[test]
fn generated_scheme_is_a_coherent_material_3_family() {
    // Spec 2021 + Tonal Spot + standard contrast is the M3 baseline family:
    // this pins the material-colors 0.5.0 solver output for the baseline
    // purple seed and checks the palette semantics consumers rely on.
    let options = ThemeOptions {
        spec: Spec::Spec2021,
        variant: VariantChoice::TonalSpot,
        contrast: 0.0,
        saturation: 0.0,
        source: SourceMode::Dominant,
    };
    let scheme = ColorScheme::from_seed(Rgb::new(0x67, 0x50, 0xa4), &options);
    let dark = scheme.palette(ColorMode::Dark);
    let light = scheme.palette(ColorMode::Light);

    // Pinned solver output (within a couple of 8-bit steps of the published
    // material-color-utilities baseline: #D0BCFF / #6750A4).
    assert_eq!(dark.hex(Role::Primary), "#cfbdfe");
    assert_eq!(light.hex(Role::Primary), "#65558f");
    assert_eq!(dark.hex(Role::Background), "#141218");
    assert_eq!(light.hex(Role::Background), "#fdf7ff");

    let tone = |palette: &Palette, role: Role| Hct::new(palette.role(role)).get_tone();

    // Dark accents are lighter than light-mode accents; surfaces stay in
    // their comfortable tone bands.
    assert!(tone(dark, Role::Primary) > tone(light, Role::Primary));
    assert!(tone(dark, Role::Background) < 20.0);
    assert!(tone(light, Role::Background) > 90.0);

    // The surface-container ladder steps up in dark mode and down in light.
    let containers = [
        Role::SurfaceContainerLowest,
        Role::SurfaceContainerLow,
        Role::SurfaceContainer,
        Role::SurfaceContainerHigh,
        Role::SurfaceContainerHighest,
    ];
    for pair in containers.windows(2) {
        assert!(
            tone(dark, pair[1]) > tone(dark, pair[0]),
            "dark container ladder must rise: {} -> {}",
            pair[0].name(),
            pair[1].name()
        );
        assert!(
            tone(light, pair[1]) < tone(light, pair[0]),
            "light container ladder must fall: {} -> {}",
            pair[0].name(),
            pair[1].name()
        );
    }

    // Foreground roles keep readable contrast against their backgrounds.
    for palette in [dark, light] {
        for (foreground, background) in [
            (Role::OnPrimary, Role::Primary),
            (Role::OnSurface, Role::Surface),
            (Role::OnPrimaryContainer, Role::PrimaryContainer),
            (Role::OnError, Role::Error),
        ] {
            let ratio = ratio_of_tones(tone(palette, foreground), tone(palette, background));
            assert!(
                ratio >= 4.5,
                "{} on {} contrast {ratio:.2} < 4.5",
                foreground.name(),
                background.name()
            );
        }
    }
}

#[test]
fn specs_and_options_change_the_generated_roles() {
    let seed = Rgb::new(0x67, 0x50, 0xa4);
    let base = ThemeOptions {
        variant: VariantChoice::TonalSpot,
        contrast: 0.0,
        ..ThemeOptions::default()
    };

    let mut maps = Vec::new();
    for spec in Spec::ALL {
        let scheme = ColorScheme::from_seed(seed, &ThemeOptions { spec, ..base });
        maps.push(scheme.hex_map(ColorMode::Dark));
    }
    // DMS (raised accent chromas) cannot equal plain 2025, and the
    // 2021 palette differs from the 2025 palette for this seed.
    assert_ne!(maps[0], maps[1], "dms vs 2025");
    assert_ne!(maps[1], maps[2], "2025 vs 2021");

    let raised = ColorScheme::from_seed(
        seed,
        &ThemeOptions {
            spec: Spec::Dms,
            ..base
        },
    );
    let plain = ColorScheme::from_seed(
        seed,
        &ThemeOptions {
            spec: Spec::Spec2025,
            ..base
        },
    );
    let raised_primary = Hct::new(raised.palette(ColorMode::Dark).role(Role::Primary));
    let plain_primary = Hct::new(plain.palette(ColorMode::Dark).role(Role::Primary));
    assert!(
        raised_primary.get_chroma() + 0.5 >= plain_primary.get_chroma(),
        "DMS raises accent chroma: raised {} plain {}",
        raised_primary.get_chroma(),
        plain_primary.get_chroma()
    );
}

#[test]
fn generator_tag_tracks_every_knob() {
    let base = ThemeOptions::default();
    let tag = base.generator();
    assert!(tag.starts_with("luthesca-theme/dms/smart/dominant/0.40/0.00"));

    let mut changed = base;
    changed.contrast = 0.0;
    assert_ne!(tag, changed.generator());
    changed = base;
    changed.saturation = 0.5;
    assert_ne!(tag, changed.generator());
    changed = base;
    changed.spec = Spec::Spec2021;
    assert_ne!(tag, changed.generator());
    changed = base;
    changed.variant = VariantChoice::Vibrant;
    assert_ne!(tag, changed.generator());
    changed = base;
    changed.source = SourceMode::Colorful;
    assert_ne!(tag, changed.generator());
}

#[test]
fn spec_and_variant_names_round_trip() {
    for spec in Spec::ALL {
        assert_eq!(Spec::from_name(spec.name()), Some(spec));
    }
    assert_eq!(Spec::from_name("SPEC2021"), Some(Spec::Spec2021));
    assert_eq!(Spec::from_name("spec2025"), Some(Spec::Spec2025));
    assert_eq!(Spec::from_name("2026"), None);

    for choice in VariantChoice::ALL {
        assert_eq!(VariantChoice::from_name(choice.name()), Some(choice));
    }
    assert_eq!(
        VariantChoice::from_name("TONAL_SPOT"),
        Some(VariantChoice::TonalSpot)
    );
    assert_eq!(VariantChoice::from_name("cmf"), None);

    for variant in [
        Variant::Monochrome,
        Variant::Neutral,
        Variant::TonalSpot,
        Variant::Vibrant,
        Variant::Expressive,
        Variant::Fidelity,
        Variant::Content,
        Variant::Rainbow,
        Variant::FruitSalad,
    ] {
        assert!(!variant_name(variant).is_empty());
    }
    assert_eq!(variant_name(Variant::Cmf), "cmf");
}
