//! Material 3 motion tokens and the `PaletteMotion` crossfade.
//!
//! Ported from MUSIKA's `ui/anim.rs` + `ui/palette.rs` (§B.1.1 / §B.1.2):
//! the 160 ms `--md-sys-motion-standard` curve, the sRGB component-wise color
//! interpolation used by the legacy `ColorAnim` and the [`PaletteMotion`]
//! state machine that crossfades the whole 32-role palette when moving between
//! works.
//!
//! The motion state takes a caller-supplied monotonic clock in **seconds**
//! instead of reading `std::time::Instant`. `Instant::now()` is not available
//! at runtime on `wasm32-unknown-unknown` without a JS shim, while the client
//! already owns `performance.now()`; keeping the clock outside makes the
//! animation logic identical (and testable) on the server and in the browser.

use material_colors::color::Rgb;

use crate::palette::Palette;

/// `--md-sys-motion-quick`: hover state layers, chip toggles (§B.1.2).
pub const QUICK_MS: f32 = 120.0;
/// `--md-sys-motion-standard`: the `PaletteMotion` crossfade (§B.1.2).
pub const STANDARD_MS: f32 = 160.0;
/// `--md-sys-motion-emphasized`: bottom/side sheet slides (§B.1.2).
pub const EMPHASIZED_MS: f32 = 240.0;

/// The easing curves shipped by the design system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Curve {
    /// Straight linear interpolation.
    Linear,
    /// M3 standard: `cubic-bezier(0.2, 0.0, 0.0, 1.0)` (hover, crossfades).
    #[default]
    Standard,
    /// M3 emphasized: `cubic-bezier(0.05, 0.7, 0.1, 1.0)` (sheet slides).
    Emphasized,
}

impl Curve {
    /// Stable curve name (for examples / debugging).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Standard => "standard",
            Self::Emphasized => "emphasized",
        }
    }

    /// Samples the easing curve at `t` (clamped to `0..=1`).
    pub fn sample(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::Standard => cubic_bezier(0.2, 0.0, 0.0, 1.0, t),
            Self::Emphasized => cubic_bezier(0.05, 0.7, 0.1, 1.0, t),
        }
    }
}

/// Port of MUSIKA/legacy-UI `cubic()`: solves the CSS `cubic-bezier(x1, y1,
/// x2, y2)` easing for the given `x` with 18 bisection steps.
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let curve = |u: f32, a: f32, b: f32| {
        let inverse = 1.0 - u;
        3.0 * inverse * inverse * u * a + 3.0 * inverse * u * u * b + u * u * u
    };
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..18 {
        let middle = (low + high) * 0.5;
        if curve(middle, x1, x2) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    curve((low + high) * 0.5, y1, y2)
}

/// Component-wise sRGB interpolation (the legacy `ColorAnim` look): each
/// channel is rounded to the nearest 8-bit value, so `t = 0`/`t = 1` return the
/// endpoints exactly.
pub fn lerp_rgb(from: Rgb, to: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb::new(
        lerp_channel(from.red, to.red, t),
        lerp_channel(from.green, to.green, t),
        lerp_channel(from.blue, to.blue, t),
    )
}

fn lerp_channel(from: u8, to: u8, t: f32) -> u8 {
    let from = f32::from(from);
    let to = f32::from(to);
    (from + (to - from) * t).round().clamp(0.0, 255.0) as u8
}

/// Animated palette crossfade (§B.1.1: *"smooth 160 ms `PaletteMotion`
/// crossfade"*).
///
/// Semantics ported from MUSIKA's `PaletteMotion`:
/// - the **first** target snaps without animating, so opening a work never
///   fades from the resting palette;
/// - a later target change animates from the value painted at that instant
///   (retargeting mid-flight never jumps);
/// - `prefers-reduced-motion` is expressed by the caller (via
///   [`PaletteMotion::set_reduce_motion`] or a `false` `animate` flag), which
///   snaps every update.
///
/// The clock is a caller-supplied monotonic time in **seconds**; it is only
/// read through parameters, which keeps the type `wasm32`-safe and makes the
/// tests deterministic.
#[derive(Debug, Clone)]
pub struct PaletteMotion {
    from: Palette,
    to: Palette,
    started: f64,
    duration: f64,
    active: bool,
    animated_once: bool,
    reduce_motion: bool,
    curve: Curve,
}

impl PaletteMotion {
    /// Creates a settled motion state showing `initial`.
    pub fn new(initial: Palette) -> Self {
        Self {
            from: initial,
            to: initial,
            started: 0.0,
            duration: 0.0,
            active: false,
            animated_once: false,
            reduce_motion: false,
            curve: Curve::Standard,
        }
    }

    /// Creates a state that snaps instead of animating, as requested by
    /// `@media (prefers-reduced-motion: reduce)` (§B.1.2).
    pub fn with_reduce_motion(initial: Palette, reduce_motion: bool) -> Self {
        let mut motion = Self::new(initial);
        motion.reduce_motion = reduce_motion;
        motion
    }

    /// Toggles reduced-motion snapping at runtime (settings live reload).
    pub fn set_reduce_motion(&mut self, reduce_motion: bool) {
        self.reduce_motion = reduce_motion;
    }

    /// Selects the easing curve (standard by default).
    pub fn set_curve(&mut self, curve: Curve) {
        self.curve = curve;
    }

    /// The palette the motion is heading to (the last requested target).
    pub fn target(&self) -> Palette {
        self.to
    }

    /// Whether a crossfade is in flight at `now` (monotonic seconds).
    pub fn is_animating(&self, now: f64) -> bool {
        self.active && !self.settled(now)
    }

    /// Requests `next` at time `now` (monotonic seconds). `animate = false`
    /// snaps; the first target after construction always snaps.
    pub fn set(&mut self, next: Palette, now: f64, animate: bool) {
        let animate = animate && self.animated_once && !self.reduce_motion;
        self.animated_once = true;

        if !animate || next == self.to {
            self.from = next;
            self.to = next;
            self.started = now;
            self.duration = 0.0;
            self.active = false;
            return;
        }

        self.from = self.value(now);
        self.to = next;
        self.started = now;
        self.duration = f64::from(STANDARD_MS) / 1000.0;
        self.active = true;
    }

    /// Snaps to `next` at `now`, stopping any in-flight crossfade.
    pub fn snap(&mut self, next: Palette, now: f64) {
        self.from = next;
        self.to = next;
        self.started = now;
        self.duration = 0.0;
        self.active = false;
        self.animated_once = true;
    }

    /// Returns to the resting dark palette (§B.1.1) without animating.
    pub fn reset(&mut self, now: f64) {
        self.snap(Palette::RESTING_DARK, now);
    }

    /// The palette painted at `now` (monotonic seconds).
    pub fn value(&self, now: f64) -> Palette {
        if !self.active || self.duration <= 0.0 {
            return self.to;
        }
        // Compare against the end instant instead of `now - start`, which can
        // round one ulp below `duration` for large monotonic clocks.
        if !now.is_finite() || now >= self.started + self.duration {
            return self.to;
        }

        let progress = ((now - self.started) / self.duration) as f32;
        if !progress.is_finite() || progress >= 1.0 {
            return self.to;
        }

        Palette::lerp(self.from, self.to, self.curve.sample(progress.max(0.0)))
    }

    /// Whether the crossfade has reached its target by `now`.
    pub fn settled(&self, now: f64) -> bool {
        !self.active || now >= self.started + self.duration
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::Role;

    fn duration() -> f64 {
        f64::from(STANDARD_MS) / 1000.0
    }

    fn changed_palette(primary: u8) -> Palette {
        let mut palette = Palette::RESTING_DARK;
        palette.set(Role::Primary, Rgb::new(primary, 0x40, 0x80));
        palette
    }

    #[test]
    fn curves_are_pinned_to_their_endpoints() {
        for curve in [Curve::Linear, Curve::Standard, Curve::Emphasized] {
            assert!(curve.sample(0.0).abs() < 1e-5, "{} start", curve.name());
            assert!(
                (curve.sample(1.0) - 1.0).abs() < 1e-5,
                "{} end",
                curve.name()
            );
            assert_eq!(curve.sample(-1.0), curve.sample(0.0));
            assert_eq!(curve.sample(2.0), curve.sample(1.0));
        }
        assert_eq!(Curve::Linear.sample(0.25), 0.25);
        assert!(Curve::Standard.sample(0.5) > 0.5, "standard ease-out");
        assert!(Curve::Emphasized.sample(0.5) > 0.5, "emphasized ease-out");
    }

    #[test]
    fn color_lerp_is_component_wise_srgb() {
        assert_eq!(
            lerp_rgb(Rgb::new(0, 0, 0), Rgb::new(255, 255, 255), 0.5),
            Rgb::new(128, 128, 128)
        );
        assert_eq!(
            lerp_rgb(Rgb::new(0xff, 0, 0), Rgb::new(0, 0xff, 0xff), 0.5),
            Rgb::new(128, 128, 128)
        );
        let from = Rgb::new(0x12, 0x34, 0x56);
        let to = Rgb::new(0xab, 0xcd, 0xef);
        assert_eq!(lerp_rgb(from, to, 0.0), from);
        assert_eq!(lerp_rgb(from, to, 1.0), to);
        assert_eq!(lerp_rgb(from, to, 3.0), to);
        assert_eq!(lerp_rgb(from, to, -3.0), from);
    }

    #[test]
    fn palette_motion_endpoints_are_exact() {
        let dark = Palette::RESTING_DARK;
        let light = Palette::RESTING_LIGHT;

        let mut motion = PaletteMotion::new(dark);
        assert_eq!(motion.value(0.0), dark);
        assert!(motion.settled(0.0));

        // The first target snaps: no opening crossfade.
        motion.set(light, 1.0, true);
        assert_eq!(motion.value(1.0), light);
        assert!(motion.settled(1.0));

        // Retargeting animates from the currently painted value: the start
        // endpoint is the previous target, exactly.
        motion.set(dark, 2.0, true);
        assert!(motion.is_animating(2.0));
        assert_eq!(motion.target(), dark);
        assert_eq!(motion.value(2.0), light);
        assert!(!motion.settled(2.0));

        // Halfway is neither endpoint.
        let middle = motion.value(2.0 + duration() * 0.5);
        assert_ne!(middle, dark);
        assert_ne!(middle, light);

        // The end endpoint is the target, exactly, and the motion settles.
        assert_eq!(motion.value(2.0 + duration()), dark);
        assert_eq!(motion.value(2.0 + duration() * 2.0), dark);
        assert!(motion.settled(2.0 + duration()));
        assert!(!motion.is_animating(2.0 + duration()));
    }

    #[test]
    fn palette_motion_interpolates_monotonically() {
        let from = Palette::RESTING_DARK;
        let to = Palette::RESTING_LIGHT;
        let mut motion = PaletteMotion::new(from);
        motion.set(from, 0.0, true); // establish the first (snapping) target
        motion.set(to, 1.0, true);

        let mut previous = motion.value(1.0);
        assert_eq!(previous, from);
        for step in 1..=200 {
            let now = 1.0 + duration() * f64::from(step) / 200.0;
            let current = motion.value(now);
            for role in Role::ALL {
                let start = from.role(role);
                let end = to.role(role);
                let before = previous.role(role);
                let after = current.role(role);
                if end.red >= start.red {
                    assert!(
                        after.red >= before.red,
                        "{} red went backwards",
                        role.name()
                    );
                } else {
                    assert!(after.red <= before.red, "{} red went forwards", role.name());
                }
                if end.green >= start.green {
                    assert!(after.green >= before.green, "{} green", role.name());
                } else {
                    assert!(after.green <= before.green, "{} green", role.name());
                }
                if end.blue >= start.blue {
                    assert!(after.blue >= before.blue, "{} blue", role.name());
                } else {
                    assert!(after.blue <= before.blue, "{} blue", role.name());
                }
            }
            previous = current;
        }
        assert_eq!(previous, to);
    }

    #[test]
    fn palette_motion_retargets_without_jumping() {
        let mut motion = PaletteMotion::new(Palette::RESTING_DARK);
        motion.set(changed_palette(0x10), 0.0, true);
        motion.set(Palette::RESTING_LIGHT, 1.0, true);

        let at_retarget = motion.value(1.0 + duration() * 0.25);
        let third = changed_palette(0xf0);
        motion.set(third, 1.0 + duration() * 0.25, true);
        assert_eq!(motion.value(1.0 + duration() * 0.25), at_retarget);
        assert_eq!(motion.value(1.0 + duration() * 0.25 + duration()), third);
    }

    #[test]
    fn reduced_motion_snaps_and_reset_restores_resting_dark() {
        let mut motion = PaletteMotion::with_reduce_motion(Palette::RESTING_LIGHT, true);
        motion.set(Palette::RESTING_DARK, 1.0, true);
        assert_eq!(motion.value(1.0), Palette::RESTING_DARK);
        assert!(motion.settled(1.0));

        motion.set_reduce_motion(false);
        motion.set(Palette::RESTING_LIGHT, 2.0, true);
        assert!(motion.is_animating(2.0));
        assert_ne!(motion.value(2.0 + duration() * 0.5), Palette::RESTING_LIGHT);

        motion.reset(3.0);
        assert_eq!(motion.value(3.0), Palette::RESTING_DARK);
        assert!(motion.settled(3.0));
    }

    #[test]
    fn animate_flag_false_snaps() {
        let mut motion = PaletteMotion::new(Palette::RESTING_DARK);
        motion.set(Palette::RESTING_LIGHT, 0.0, true); // first target snaps
        motion.set(Palette::RESTING_DARK, 1.0, false);
        assert_eq!(motion.value(1.0), Palette::RESTING_DARK);
        assert!(!motion.is_animating(1.0));
    }
}
