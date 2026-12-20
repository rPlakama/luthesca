//! Warm-night color LUT (`reader_manga`, §A.1.7 "e-ink/warm-night LUT").
//!
//! Night mode is a *color grading* pass, not a CSS opacity hack: a per-channel
//! 256-entry lookup table dims the paper and shifts it warm (less blue) so PDF
//! pages, manga scans and white backgrounds stop glaring in the dark. The table
//! is strictly **monotonic non-decreasing**, which keeps gradients smooth and
//! avoids banding inversions, and it is cheap to apply in WASM over the decoded
//! RGBA tile (`apply_rgba` touches RGB only, alpha is preserved).
//!
//! `strength == 0` produces the exact identity table, so the Worker can always
//! call `apply_rgba` without branching on the user preference.

/// Number of entries per channel (8-bit luma).
pub const LUT_SIZE: usize = 256;

fn finite_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() { value } else { fallback }
}

/// One identity 256-entry channel table.
#[must_use]
const fn identity_channel() -> [u8; LUT_SIZE] {
    let mut table = [0_u8; LUT_SIZE];
    let mut index = 0;
    while index < LUT_SIZE {
        table[index] = index as u8;
        index += 1;
    }
    table
}

/// Per-channel 8-bit color grading tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelLut {
    /// Red channel table.
    pub r: [u8; LUT_SIZE],
    /// Green channel table.
    pub g: [u8; LUT_SIZE],
    /// Blue channel table.
    pub b: [u8; LUT_SIZE],
}

impl Default for ChannelLut {
    fn default() -> Self {
        Self {
            r: identity_channel(),
            g: identity_channel(),
            b: identity_channel(),
        }
    }
}

impl ChannelLut {
    /// `true` when every channel is the identity table.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }
}

/// Warm-night grading LUT consumed by the Worker's `NightLut` binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NightLut {
    channels: ChannelLut,
}

impl NightLut {
    /// Builds the identity LUT (night mode off).
    #[must_use]
    pub fn identity() -> Self {
        Self::default()
    }

    /// Builds a warm-night LUT.
    ///
    /// - `strength` in `[0, 1]`: `0` = identity, `1` = fully dimmed/warm page.
    /// - `warmth` in `[-1, 1]`: `0` = neutral dim, positive shifts warm
    ///   (red preserved, blue dimmed), negative shifts cold.
    ///
    /// Non-finite inputs fall back to `strength = 0` (identity), so hostile JS
    /// values can never corrupt the LUT.
    #[must_use]
    pub fn new(strength: f64, warmth: f64) -> Self {
        let strength = finite_or(strength, 0.0).clamp(0.0, 1.0);
        if strength <= f64::EPSILON {
            return Self::default();
        }
        let warmth = finite_or(warmth, 0.0).clamp(-1.0, 1.0);
        // Gamma > 1 darkens midtones (comfortable at night); warmth lowers the
        // red gamma (keeps warm tones) and raises the blue gamma (dims blue).
        let base = 1.0 + 0.30 * strength;
        let gamma_r = (base - 0.10 * warmth * strength).clamp(0.2, 3.0);
        let gamma_g = base.clamp(0.2, 3.0);
        let gamma_b = (base + 0.18 * warmth * strength).clamp(0.2, 3.0);
        Self {
            channels: ChannelLut {
                r: graded_table(gamma_r),
                g: graded_table(gamma_g),
                b: graded_table(gamma_b),
            },
        }
    }

    /// Per-channel tables.
    #[must_use]
    pub const fn channels(&self) -> &ChannelLut {
        &self.channels
    }

    /// Red table.
    #[must_use]
    pub const fn red(&self) -> &[u8; LUT_SIZE] {
        &self.channels.r
    }

    /// Green table.
    #[must_use]
    pub const fn green(&self) -> &[u8; LUT_SIZE] {
        &self.channels.g
    }

    /// Blue table.
    #[must_use]
    pub const fn blue(&self) -> &[u8; LUT_SIZE] {
        &self.channels.b
    }

    /// `true` when the LUT is the identity (night mode effectively off).
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.channels.is_identity()
    }

    /// Returns a graded copy of an RGBA buffer (RGB graded, alpha kept).
    ///
    /// The wasm-bindgen surface can only pass slices by value reliably, so the
    /// Worker calls this with the `ImageData` bytes and writes the result back.
    #[must_use]
    pub fn graded_rgba(&self, rgba: &[u8]) -> Vec<u8> {
        let mut out = rgba.to_vec();
        self.apply_rgba(&mut out);
        out
    }

    /// Applies the LUT in place to an RGBA byte buffer (RGB graded, alpha kept).
    ///
    /// Trailing bytes that do not form a full RGBA pixel are left untouched.
    /// Returns the number of pixels graded.
    pub fn apply_rgba(&self, rgba: &mut [u8]) -> usize {
        if self.is_identity() {
            return rgba.len() / 4;
        }
        let (pixels, _remainder) = rgba.as_chunks_mut::<4>();
        for pixel in pixels.iter_mut() {
            pixel[0] = self.channels.r[usize::from(pixel[0])];
            pixel[1] = self.channels.g[usize::from(pixel[1])];
            pixel[2] = self.channels.b[usize::from(pixel[2])];
        }
        pixels.len()
    }
}

fn graded_table(gamma: f64) -> [u8; LUT_SIZE] {
    let mut table = [0_u8; LUT_SIZE];
    for (index, slot) in table.iter_mut().enumerate() {
        let linear = index as f64 / 255.0;
        let graded = 255.0 * linear.powf(gamma);
        // `graded` is monotonic in `index`; round-to-nearest keeps that
        // monotonicity (a non-decreasing input cannot round to a smaller value).
        *slot = graded.round().clamp(0.0, 255.0) as u8;
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_is_monotonic(table: &[u8; LUT_SIZE]) -> bool {
        table.windows(2).all(|pair| pair[0] <= pair[1])
    }

    #[test]
    fn zero_strength_is_identity() {
        let lut = NightLut::new(0.0, 1.0);
        assert!(lut.is_identity());
        assert_eq!(lut.red(), &identity_channel());
        let mut pixels = vec![10_u8, 20, 30, 255, 200, 100, 50, 128];
        let before = pixels.clone();
        assert_eq!(lut.apply_rgba(&mut pixels), 2);
        assert_eq!(pixels, before);
    }

    #[test]
    fn identity_lut_leaves_buffer_untouched() {
        let lut = NightLut::identity();
        let mut pixels = vec![1_u8, 2, 3, 4];
        lut.apply_rgba(&mut pixels);
        assert_eq!(pixels, vec![1, 2, 3, 4]);
    }

    #[test]
    fn night_lut_is_monotonic_for_every_channel() {
        for &(strength, warmth) in &[
            (0.25_f64, 0.0_f64),
            (0.5, 0.5),
            (0.75, -0.4),
            (1.0, 1.0),
            (1.0, -1.0),
        ] {
            let lut = NightLut::new(strength, warmth);
            assert!(table_is_monotonic(lut.red()), "red {strength}/{warmth}");
            assert!(table_is_monotonic(lut.green()), "green {strength}/{warmth}");
            assert!(table_is_monotonic(lut.blue()), "blue {strength}/{warmth}");
            assert_eq!(lut.red()[0], 0);
            assert_eq!(lut.red()[255], 255);
            assert_eq!(lut.blue()[255], 255);
        }
    }

    #[test]
    fn warm_night_dims_and_shifts_towards_red() {
        let lut = NightLut::new(1.0, 1.0);
        let mid = LUT_SIZE / 2;
        assert!(
            lut.red()[mid] < mid as u8,
            "paper is dimmed for night reading"
        );
        assert!(
            lut.red()[mid] > lut.blue()[mid],
            "warm night keeps more red than blue"
        );
        let neutral = NightLut::new(1.0, 0.0);
        assert_eq!(neutral.red(), neutral.green());
        assert_eq!(neutral.green(), neutral.blue());
    }

    #[test]
    fn cold_shift_inverts_the_warmth() {
        let warm = NightLut::new(0.8, 1.0);
        let cold = NightLut::new(0.8, -1.0);
        let mid = LUT_SIZE / 2;
        assert!(warm.blue()[mid] < cold.blue()[mid]);
        assert!(cold.red()[mid] < warm.red()[mid]);
    }

    #[test]
    fn apply_preserves_alpha_and_counts_pixels() {
        let lut = NightLut::new(0.6, 0.3);
        let mut pixels = vec![128_u8, 128, 128, 255, 0, 0, 0, 7, 200, 100, 50, 1];
        let graded = lut.apply_rgba(&mut pixels);
        assert_eq!(graded, 3);
        assert_eq!(pixels[3], 255);
        assert_eq!(pixels[7], 7);
        assert_eq!(pixels[11], 1);
        assert!(pixels[0] < 128);
    }

    #[test]
    fn hostile_inputs_fall_back_to_identity() {
        assert!(NightLut::new(f64::NAN, 1.0).is_identity());
        assert!(NightLut::new(0.0, f64::INFINITY).is_identity());
        let clamped = NightLut::new(99.0, 99.0);
        assert!(!clamped.is_identity());
        let mut pixels = vec![128_u8; 4];
        assert_eq!(NightLut::new(-1.0, 0.0).apply_rgba(&mut pixels), 1);
        assert_eq!(pixels, vec![128; 4]);
    }

    #[test]
    fn trailing_partial_pixel_is_untouched() {
        let lut = NightLut::new(0.5, 0.0);
        let mut pixels = vec![128_u8, 128, 128, 255, 77];
        assert_eq!(lut.apply_rgba(&mut pixels), 1);
        assert_eq!(pixels[4], 77);
    }
}
