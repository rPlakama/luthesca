//! Material 3 system color roles and the role → color palette table.
//!
//! The client paints the theme through CSS custom properties, exactly one per
//! role (§A.1.7: *"all 32 `--md-sys-color-*` CSS variables"*). [`Role`] names
//! those 32 roles and [`Palette`] stores their sRGB colors in role order.
//!
//! [`Palette::RESTING_DARK`] and [`Palette::RESTING_LIGHT`] encode the design
//! table from §B.1.1: MUSIKA's proven plum-charcoal dark canvas and the warm
//! paper light canvas, so a fresh install (or a scheme-less work) never shows
//! harsh `#000000`/`#FFFFFF` glare.
//!
//! Everything here is plain data + `format!`; there is no filesystem, clock or
//! image decoding, which keeps the module trivially `wasm32-unknown-unknown`
//! compatible.

use std::collections::BTreeMap;
use std::ops::Index;

use material_colors::color::Rgb;

/// The number of Material 3 system color roles exposed to the client.
pub const ROLE_COUNT: usize = 32;

/// The 32 Material 3 system color roles, in palette order.
///
/// The order is part of the crate contract: [`Palette`] arrays, the CSS output
/// and the generated role maps all follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Role {
    /// Accent color: filled buttons, active progress track.
    Primary = 0,
    /// Text/icons drawn on `Primary`.
    OnPrimary,
    /// Tonal accent container: nav indicator, split buttons.
    PrimaryContainer,
    /// Text/icons drawn on `PrimaryContainer`.
    OnPrimaryContainer,
    /// Secondary accent.
    Secondary,
    /// Text/icons drawn on `Secondary`.
    OnSecondary,
    /// Tonal secondary container: chips, tonal buttons.
    SecondaryContainer,
    /// Text/icons drawn on `SecondaryContainer`.
    OnSecondaryContainer,
    /// Tertiary accent: streak badges, bookmarks.
    Tertiary,
    /// Text/icons drawn on `Tertiary`.
    OnTertiary,
    /// Tonal tertiary container.
    TertiaryContainer,
    /// Text/icons drawn on `TertiaryContainer`.
    OnTertiaryContainer,
    /// Error color: scan failures, destructive actions.
    Error,
    /// Text/icons drawn on `Error`.
    OnError,
    /// Tonal error container.
    ErrorContainer,
    /// Text/icons drawn on `ErrorContainer`.
    OnErrorContainer,
    /// Base viewport backdrop.
    Background,
    /// Text/icons drawn on `Background`.
    OnBackground,
    /// Primary page canvas.
    Surface,
    /// Primary titles and body text.
    OnSurface,
    /// Dormant surface variant (M3 legacy token).
    SurfaceVariant,
    /// Author names, chapter counts, metadata.
    OnSurfaceVariant,
    /// Embedded media wells.
    SurfaceContainerLowest,
    /// Navigation rail, side sheets.
    SurfaceContainerLow,
    /// Work cards, docked toolbars.
    SurfaceContainer,
    /// Floating toolbars, vertical menus, dialogs.
    SurfaceContainerHigh,
    /// Hover surfaces, active search inputs.
    SurfaceContainerHighest,
    /// Outlined buttons, focused borders.
    Outline,
    /// Subtle hairlines, inactive dividers.
    OutlineVariant,
    /// Inverse canvas (snackbars, tooltips).
    InverseSurface,
    /// Text/icons drawn on `InverseSurface`.
    InverseOnSurface,
    /// Tint applied on surfaces for elevation.
    SurfaceTint,
}

impl Role {
    /// Every role, in palette order.
    pub const ALL: [Self; ROLE_COUNT] = [
        Self::Primary,
        Self::OnPrimary,
        Self::PrimaryContainer,
        Self::OnPrimaryContainer,
        Self::Secondary,
        Self::OnSecondary,
        Self::SecondaryContainer,
        Self::OnSecondaryContainer,
        Self::Tertiary,
        Self::OnTertiary,
        Self::TertiaryContainer,
        Self::OnTertiaryContainer,
        Self::Error,
        Self::OnError,
        Self::ErrorContainer,
        Self::OnErrorContainer,
        Self::Background,
        Self::OnBackground,
        Self::Surface,
        Self::OnSurface,
        Self::SurfaceVariant,
        Self::OnSurfaceVariant,
        Self::SurfaceContainerLowest,
        Self::SurfaceContainerLow,
        Self::SurfaceContainer,
        Self::SurfaceContainerHigh,
        Self::SurfaceContainerHighest,
        Self::Outline,
        Self::OutlineVariant,
        Self::InverseSurface,
        Self::InverseOnSurface,
        Self::SurfaceTint,
    ];

    /// Zero-based position of the role inside a [`Palette`].
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The role name as used by the JSON role maps and the scheme cache tag
    /// (for example `on_surface_variant`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::OnPrimary => "on_primary",
            Self::PrimaryContainer => "primary_container",
            Self::OnPrimaryContainer => "on_primary_container",
            Self::Secondary => "secondary",
            Self::OnSecondary => "on_secondary",
            Self::SecondaryContainer => "secondary_container",
            Self::OnSecondaryContainer => "on_secondary_container",
            Self::Tertiary => "tertiary",
            Self::OnTertiary => "on_tertiary",
            Self::TertiaryContainer => "tertiary_container",
            Self::OnTertiaryContainer => "on_tertiary_container",
            Self::Error => "error",
            Self::OnError => "on_error",
            Self::ErrorContainer => "error_container",
            Self::OnErrorContainer => "on_error_container",
            Self::Background => "background",
            Self::OnBackground => "on_background",
            Self::Surface => "surface",
            Self::OnSurface => "on_surface",
            Self::SurfaceVariant => "surface_variant",
            Self::OnSurfaceVariant => "on_surface_variant",
            Self::SurfaceContainerLowest => "surface_container_lowest",
            Self::SurfaceContainerLow => "surface_container_low",
            Self::SurfaceContainer => "surface_container",
            Self::SurfaceContainerHigh => "surface_container_high",
            Self::SurfaceContainerHighest => "surface_container_highest",
            Self::Outline => "outline",
            Self::OutlineVariant => "outline_variant",
            Self::InverseSurface => "inverse_surface",
            Self::InverseOnSurface => "inverse_on_surface",
            Self::SurfaceTint => "surface_tint",
        }
    }

    /// The CSS custom property that carries the role
    /// (for example `--md-sys-color-on-surface-variant`).
    pub const fn css_token(self) -> &'static str {
        match self {
            Self::Primary => "--md-sys-color-primary",
            Self::OnPrimary => "--md-sys-color-on-primary",
            Self::PrimaryContainer => "--md-sys-color-primary-container",
            Self::OnPrimaryContainer => "--md-sys-color-on-primary-container",
            Self::Secondary => "--md-sys-color-secondary",
            Self::OnSecondary => "--md-sys-color-on-secondary",
            Self::SecondaryContainer => "--md-sys-color-secondary-container",
            Self::OnSecondaryContainer => "--md-sys-color-on-secondary-container",
            Self::Tertiary => "--md-sys-color-tertiary",
            Self::OnTertiary => "--md-sys-color-on-tertiary",
            Self::TertiaryContainer => "--md-sys-color-tertiary-container",
            Self::OnTertiaryContainer => "--md-sys-color-on-tertiary-container",
            Self::Error => "--md-sys-color-error",
            Self::OnError => "--md-sys-color-on-error",
            Self::ErrorContainer => "--md-sys-color-error-container",
            Self::OnErrorContainer => "--md-sys-color-on-error-container",
            Self::Background => "--md-sys-color-background",
            Self::OnBackground => "--md-sys-color-on-background",
            Self::Surface => "--md-sys-color-surface",
            Self::OnSurface => "--md-sys-color-on-surface",
            Self::SurfaceVariant => "--md-sys-color-surface-variant",
            Self::OnSurfaceVariant => "--md-sys-color-on-surface-variant",
            Self::SurfaceContainerLowest => "--md-sys-color-surface-container-lowest",
            Self::SurfaceContainerLow => "--md-sys-color-surface-container-low",
            Self::SurfaceContainer => "--md-sys-color-surface-container",
            Self::SurfaceContainerHigh => "--md-sys-color-surface-container-high",
            Self::SurfaceContainerHighest => "--md-sys-color-surface-container-highest",
            Self::Outline => "--md-sys-color-outline",
            Self::OutlineVariant => "--md-sys-color-outline-variant",
            Self::InverseSurface => "--md-sys-color-inverse-surface",
            Self::InverseOnSurface => "--md-sys-color-inverse-on-surface",
            Self::SurfaceTint => "--md-sys-color-surface-tint",
        }
    }

    /// Parses a [`Role`] from its [`Role::name`].
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "primary" => Some(Self::Primary),
            "on_primary" => Some(Self::OnPrimary),
            "primary_container" => Some(Self::PrimaryContainer),
            "on_primary_container" => Some(Self::OnPrimaryContainer),
            "secondary" => Some(Self::Secondary),
            "on_secondary" => Some(Self::OnSecondary),
            "secondary_container" => Some(Self::SecondaryContainer),
            "on_secondary_container" => Some(Self::OnSecondaryContainer),
            "tertiary" => Some(Self::Tertiary),
            "on_tertiary" => Some(Self::OnTertiary),
            "tertiary_container" => Some(Self::TertiaryContainer),
            "on_tertiary_container" => Some(Self::OnTertiaryContainer),
            "error" => Some(Self::Error),
            "on_error" => Some(Self::OnError),
            "error_container" => Some(Self::ErrorContainer),
            "on_error_container" => Some(Self::OnErrorContainer),
            "background" => Some(Self::Background),
            "on_background" => Some(Self::OnBackground),
            "surface" => Some(Self::Surface),
            "on_surface" => Some(Self::OnSurface),
            "surface_variant" => Some(Self::SurfaceVariant),
            "on_surface_variant" => Some(Self::OnSurfaceVariant),
            "surface_container_lowest" => Some(Self::SurfaceContainerLowest),
            "surface_container_low" => Some(Self::SurfaceContainerLow),
            "surface_container" => Some(Self::SurfaceContainer),
            "surface_container_high" => Some(Self::SurfaceContainerHigh),
            "surface_container_highest" => Some(Self::SurfaceContainerHighest),
            "outline" => Some(Self::Outline),
            "outline_variant" => Some(Self::OutlineVariant),
            "inverse_surface" => Some(Self::InverseSurface),
            "inverse_on_surface" => Some(Self::InverseOnSurface),
            "surface_tint" => Some(Self::SurfaceTint),
            _ => None,
        }
    }

    /// The role at a [`Role::index`] position, if any.
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < ROLE_COUNT {
            Some(Self::ALL[index])
        } else {
            None
        }
    }
}

/// Which of the two Material 3 appearance modes a palette belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorMode {
    /// Resting dark (MUSIKA's plum-charcoal canvas).
    #[default]
    Dark,
    /// Resting light (warm paper canvas).
    Light,
}

impl ColorMode {
    /// Both modes, dark first.
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    /// `true` for [`ColorMode::Dark`].
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }

    /// Stable mode name used in cache keys and JSON (`dark` / `light`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    /// Parses `dark` / `light` (trimmed, case-insensitive).
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("dark") {
            Some(Self::Dark)
        } else if name.eq_ignore_ascii_case("light") {
            Some(Self::Light)
        } else {
            None
        }
    }
}

/// A complete 32-role sRGB palette (dark or light).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Palette {
    roles: [Rgb; ROLE_COUNT],
}

impl Palette {
    /// The resting dark palette from §B.1.1 (MUSIKA parity).
    pub const RESTING_DARK: Self = Self::from_roles([
        Rgb::new(0xd0, 0xbc, 0xff), // primary
        Rgb::new(0x38, 0x1e, 0x72), // on_primary
        Rgb::new(0x4f, 0x37, 0x8b), // primary_container
        Rgb::new(0xea, 0xdd, 0xff), // on_primary_container
        Rgb::new(0xcc, 0xc2, 0xdc), // secondary
        Rgb::new(0x33, 0x2d, 0x41), // on_secondary
        Rgb::new(0x4a, 0x44, 0x58), // secondary_container
        Rgb::new(0xe8, 0xde, 0xf8), // on_secondary_container
        Rgb::new(0xef, 0xb8, 0xc8), // tertiary
        Rgb::new(0x49, 0x25, 0x32), // on_tertiary
        Rgb::new(0x63, 0x3b, 0x48), // tertiary_container
        Rgb::new(0xff, 0xd8, 0xe4), // on_tertiary_container
        Rgb::new(0xf2, 0xb8, 0xb5), // error
        Rgb::new(0x60, 0x14, 0x10), // on_error
        Rgb::new(0x8c, 0x1d, 0x18), // error_container
        Rgb::new(0xf9, 0xde, 0xdc), // on_error_container
        Rgb::new(0x14, 0x12, 0x18), // background
        Rgb::new(0xe6, 0xe0, 0xe9), // on_background
        Rgb::new(0x14, 0x12, 0x18), // surface
        Rgb::new(0xe6, 0xe0, 0xe9), // on_surface
        Rgb::new(0x49, 0x45, 0x4f), // surface_variant
        Rgb::new(0xca, 0xc4, 0xd0), // on_surface_variant
        Rgb::new(0x0f, 0x0d, 0x13), // surface_container_lowest
        Rgb::new(0x1d, 0x1b, 0x20), // surface_container_low
        Rgb::new(0x21, 0x1f, 0x26), // surface_container
        Rgb::new(0x2b, 0x29, 0x30), // surface_container_high
        Rgb::new(0x36, 0x34, 0x3b), // surface_container_highest
        Rgb::new(0x93, 0x8f, 0x99), // outline
        Rgb::new(0x49, 0x45, 0x4f), // outline_variant
        Rgb::new(0xe6, 0xe0, 0xe9), // inverse_surface
        Rgb::new(0x32, 0x2f, 0x35), // inverse_on_surface
        Rgb::new(0xd0, 0xbc, 0xff), // surface_tint
    ]);

    /// The warm-paper light palette from §B.1.1 (Resting Light).
    pub const RESTING_LIGHT: Self = Self::from_roles([
        Rgb::new(0x67, 0x50, 0xa4), // primary
        Rgb::new(0xff, 0xff, 0xff), // on_primary
        Rgb::new(0xea, 0xdd, 0xff), // primary_container
        Rgb::new(0x21, 0x00, 0x5d), // on_primary_container
        Rgb::new(0x62, 0x5b, 0x71), // secondary
        Rgb::new(0xff, 0xff, 0xff), // on_secondary
        Rgb::new(0xe8, 0xde, 0xf8), // secondary_container
        Rgb::new(0x1d, 0x19, 0x2b), // on_secondary_container
        Rgb::new(0x7d, 0x52, 0x60), // tertiary
        Rgb::new(0xff, 0xff, 0xff), // on_tertiary
        Rgb::new(0xff, 0xd8, 0xe4), // tertiary_container
        Rgb::new(0x31, 0x11, 0x1d), // on_tertiary_container
        Rgb::new(0xb3, 0x26, 0x1e), // error
        Rgb::new(0xff, 0xff, 0xff), // on_error
        Rgb::new(0xf9, 0xde, 0xdc), // error_container
        Rgb::new(0x41, 0x0e, 0x0b), // on_error_container
        Rgb::new(0xfa, 0xf8, 0xf5), // background
        Rgb::new(0x1c, 0x1b, 0x1f), // on_background
        Rgb::new(0xfa, 0xf8, 0xf5), // surface
        Rgb::new(0x1c, 0x1b, 0x1f), // on_surface
        Rgb::new(0xe7, 0xe0, 0xec), // surface_variant
        Rgb::new(0x49, 0x45, 0x4f), // on_surface_variant
        Rgb::new(0xff, 0xff, 0xff), // surface_container_lowest
        Rgb::new(0xf4, 0xf1, 0xec), // surface_container_low
        Rgb::new(0xee, 0xea, 0xe3), // surface_container
        Rgb::new(0xe8, 0xe3, 0xdb), // surface_container_high
        Rgb::new(0xe2, 0xdd, 0xd4), // surface_container_highest
        Rgb::new(0x79, 0x74, 0x7e), // outline
        Rgb::new(0xca, 0xc4, 0xd0), // outline_variant
        Rgb::new(0x31, 0x30, 0x33), // inverse_surface
        Rgb::new(0xf4, 0xef, 0xf4), // inverse_on_surface
        Rgb::new(0x67, 0x50, 0xa4), // surface_tint
    ]);

    /// Builds a palette from a role-ordered color array.
    pub const fn from_roles(roles: [Rgb; ROLE_COUNT]) -> Self {
        Self { roles }
    }

    /// The color stored for `role`.
    pub const fn role(&self, role: Role) -> Rgb {
        self.roles[role.index()]
    }

    /// Overwrites the color stored for `role`.
    pub fn set(&mut self, role: Role, color: Rgb) {
        self.roles[role.index()] = color;
    }

    /// The role-ordered color array.
    pub const fn roles(&self) -> &[Rgb; ROLE_COUNT] {
        &self.roles
    }

    /// Iterates `(role, color)` pairs in palette order.
    pub fn iter(&self) -> impl Iterator<Item = (Role, Rgb)> + '_ {
        Role::ALL.into_iter().zip(self.roles.iter().copied())
    }

    /// The resting palette for `mode`.
    pub const fn resting(mode: ColorMode) -> Self {
        match mode {
            ColorMode::Dark => Self::RESTING_DARK,
            ColorMode::Light => Self::RESTING_LIGHT,
        }
    }

    /// `#rrggbb` for `role`.
    pub fn hex(&self, role: Role) -> String {
        hex(self.role(role))
    }

    /// The full role map (`role name -> #rrggbb`) used by the cached
    /// `dark_json` / `light_json` columns.
    pub fn hex_map(&self) -> BTreeMap<&'static str, String> {
        self.iter()
            .map(|(role, color)| (role.name(), hex(color)))
            .collect()
    }

    /// Restores a palette from a complete `role name -> #rrggbb` map (the
    /// inverse of [`Palette::hex_map`]). Returns `None` when a role is missing
    /// or malformed, so a corrupt cache entry falls back to a regenerated
    /// scheme instead of a half-baked palette.
    pub fn from_hex_map(map: &BTreeMap<String, String>) -> Option<Self> {
        let mut palette = Self::RESTING_DARK;
        for role in Role::ALL {
            let color = map.get(role.name()).and_then(|value| parse_hex(value))?;
            palette.set(role, color);
        }
        Some(palette)
    }

    /// The palette as 32 CSS custom-property declarations, one per line.
    pub fn css_variables(&self) -> String {
        let mut css = String::new();
        for (role, color) in self.iter() {
            css.push_str("  ");
            css.push_str(role.css_token());
            css.push_str(": ");
            css.push_str(&hex(color));
            css.push_str(";\n");
        }
        css
    }

    /// Component-wise sRGB interpolation between two palettes (`t` clamped to
    /// `0..=1`); the palette crossfade primitive.
    pub fn lerp(from: Self, to: Self, t: f32) -> Self {
        let mut next = from;
        for role in Role::ALL {
            next.set(
                role,
                crate::anim::lerp_rgb(from.role(role), to.role(role), t),
            );
        }
        next
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::RESTING_DARK
    }
}

impl Index<Role> for Palette {
    type Output = Rgb;

    fn index(&self, role: Role) -> &Self::Output {
        &self.roles[role.index()]
    }
}

/// Formats an sRGB color as lowercase `#rrggbb`.
pub fn hex(color: Rgb) -> String {
    let Rgb { red, green, blue } = color;
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// Parses a `#rrggbb` / `rrggbb` seed color.
pub fn parse_hex(value: &str) -> Option<Rgb> {
    let trimmed = value.trim();
    let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let red = u8::from_str_radix(digits.get(0..2)?, 16).ok()?;
    let green = u8::from_str_radix(digits.get(2..4)?, 16).ok()?;
    let blue = u8::from_str_radix(digits.get(4..6)?, 16).ok()?;
    Some(Rgb::new(red, green, blue))
}

/// Packs a color as opaque ARGB (`0xff_rr_gg_bb`), the database seed format.
pub fn argb(color: Rgb) -> u32 {
    color.as_argb_u32()
}

/// Unpacks an opaque ARGB seed into sRGB.
pub fn from_argb(argb: u32) -> Rgb {
    Rgb::new(
        ((argb >> 16) & 0xff) as u8,
        ((argb >> 8) & 0xff) as u8,
        (argb & 0xff) as u8,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn thirty_two_roles_are_distinct_and_self_describing() {
        assert_eq!(ROLE_COUNT, 32);
        assert_eq!(Role::ALL.len(), ROLE_COUNT);

        let mut names = BTreeSet::new();
        let mut tokens = BTreeSet::new();
        for (index, role) in Role::ALL.into_iter().enumerate() {
            assert_eq!(role.index(), index);
            assert_eq!(Role::from_index(index), Some(role));
            assert!(
                names.insert(role.name()),
                "duplicate role name: {}",
                role.name()
            );
            assert!(tokens.insert(role.css_token()), "duplicate token");
            assert_eq!(
                role.css_token(),
                format!("--md-sys-color-{}", role.name().replace('_', "-"))
            );
            assert_eq!(Role::from_name(role.name()), Some(role));
        }
        assert_eq!(names.len(), ROLE_COUNT);
        assert_eq!(tokens.len(), ROLE_COUNT);
        assert_eq!(Role::from_index(ROLE_COUNT), None);
        assert_eq!(Role::from_name("not_a_role"), None);
    }

    #[test]
    fn resting_palettes_match_the_design_table() {
        let dark = Palette::RESTING_DARK;
        assert_eq!(dark.hex(Role::Background), "#141218");
        assert_eq!(dark.hex(Role::Surface), "#141218");
        assert_eq!(dark.hex(Role::SurfaceContainerLowest), "#0f0d13");
        assert_eq!(dark.hex(Role::SurfaceContainerHigh), "#2b2930");
        assert_eq!(dark.hex(Role::OnSurface), "#e6e0e9");
        assert_eq!(dark.hex(Role::Primary), "#d0bcff");
        assert_eq!(dark.hex(Role::Outline), "#938f99");
        assert_eq!(dark.hex(Role::ErrorContainer), "#8c1d18");

        let light = Palette::RESTING_LIGHT;
        assert_eq!(light.hex(Role::Background), "#faf8f5");
        assert_eq!(light.hex(Role::Surface), "#faf8f5");
        assert_eq!(light.hex(Role::SurfaceContainerLow), "#f4f1ec");
        assert_eq!(light.hex(Role::SurfaceContainerHighest), "#e2ddd4");
        assert_eq!(light.hex(Role::OnSurface), "#1c1b1f");
        assert_eq!(light.hex(Role::Primary), "#6750a4");
        assert_eq!(light.hex(Role::Outline), "#79747e");
        assert_eq!(light.hex(Role::Error), "#b3261e");

        assert_eq!(Palette::resting(ColorMode::Dark), dark);
        assert_eq!(Palette::resting(ColorMode::Light), light);
        assert_eq!(Palette::default(), dark);
        assert_ne!(dark.hex(Role::Background), light.hex(Role::Background));
    }

    #[test]
    fn resting_maps_contain_every_role_once_in_both_modes() {
        for mode in ColorMode::ALL {
            let palette = Palette::resting(mode);
            let map = palette.hex_map();
            assert_eq!(map.len(), ROLE_COUNT, "{} map size", mode.name());

            let names: BTreeSet<&str> = map.keys().copied().collect();
            assert_eq!(names.len(), ROLE_COUNT);
            for role in Role::ALL {
                assert!(map.contains_key(role.name()));
                let value = map.get(role.name()).unwrap();
                assert_eq!(value.len(), 7);
                assert!(value.starts_with('#'));
                assert!(value[1..].bytes().all(|byte| byte.is_ascii_hexdigit()));
            }
        }

        assert_ne!(
            Palette::RESTING_DARK.hex_map(),
            Palette::RESTING_LIGHT.hex_map()
        );
    }

    #[test]
    fn css_variables_cover_all_roles() {
        let css = Palette::RESTING_DARK.css_variables();
        assert_eq!(css.matches("--md-sys-color-").count(), ROLE_COUNT);
        assert_eq!(css.lines().count(), ROLE_COUNT);
        assert!(css.contains("--md-sys-color-on-surface-variant: #cac4d0;"));
        assert!(css.contains("--md-sys-color-primary: #d0bcff;"));
    }

    #[test]
    fn palette_lerp_endpoints_are_exact() {
        let dark = Palette::RESTING_DARK;
        let light = Palette::RESTING_LIGHT;
        assert_eq!(Palette::lerp(dark, light, 0.0), dark);
        assert_eq!(Palette::lerp(dark, light, 1.0), light);
        assert_eq!(Palette::lerp(dark, light, 2.0), light);
        assert_eq!(Palette::lerp(dark, light, -1.0), dark);

        let middle = Palette::lerp(dark, light, 0.5);
        assert_ne!(middle, dark);
        assert_ne!(middle, light);
        for role in Role::ALL {
            assert_eq!(
                middle.role(role),
                crate::anim::lerp_rgb(dark.role(role), light.role(role), 0.5)
            );
        }
    }

    #[test]
    fn hex_maps_round_trip_through_owned_strings() {
        for mode in ColorMode::ALL {
            let palette = Palette::resting(mode);
            let owned: BTreeMap<String, String> = palette
                .hex_map()
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect();
            assert_eq!(Palette::from_hex_map(&owned), Some(palette));

            let mut missing = owned.clone();
            missing.remove(Role::Primary.name());
            assert_eq!(Palette::from_hex_map(&missing), None);

            let mut malformed = owned;
            malformed.insert(Role::Error.name().to_string(), "not-a-color".to_string());
            assert_eq!(Palette::from_hex_map(&malformed), None);
        }
    }

    #[test]
    fn hex_and_argb_round_trip() {
        let color = Rgb::new(0x67, 0x50, 0xa4);
        assert_eq!(hex(color), "#6750a4");
        assert_eq!(parse_hex("#6750a4"), Some(color));
        assert_eq!(parse_hex("6750a4"), Some(color));
        assert_eq!(parse_hex("  #6750A4  "), Some(color));
        assert_eq!(parse_hex("#6750a"), None);
        assert_eq!(parse_hex("#6750a4ff"), None);
        assert_eq!(parse_hex("nothex"), None);
        assert_eq!(parse_hex(""), None);

        assert_eq!(argb(color), 0xff67_50a4);
        assert_eq!(from_argb(0xff67_50a4), color);
        assert_eq!(from_argb(0x0067_50a4), color);
    }
}
