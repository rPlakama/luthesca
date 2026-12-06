//! Margin auto-crop detection for manga/PDF scans (`reader_manga`, §A.1.7).
//!
//! Scanned manga and PDF raster tiles are usually surrounded by a wide blank
//! margin, which wastes screen space and makes fit-to-page render the artwork
//! much smaller than available. The Worker downsamples each decoded page to a
//! small luma grid (≈96 px on the long edge), then calls this pure detector.
//!
//! The detector trims **uniform blank edges only**: a row/column is blank when
//! every sampled pixel is at or above `threshold` luma (light paper). It never
//! crops inside the artwork, returns zero insets for all-blank pages (nothing to
//! show) and clamps every inset so the result can never produce an empty source
//! rect.

/// Luma value at/above which a pixel counts as blank paper.
pub const DEFAULT_CROP_THRESHOLD: u8 = 235;

/// Blank margin kept after cropping, in source pixels (breathing room).
pub const DEFAULT_CROP_PADDING: u32 = 4;

/// Trimmed border in source pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CropInsets {
    /// Blank rows trimmed from the top.
    pub top: u32,
    /// Blank columns trimmed from the right.
    pub right: u32,
    /// Blank rows trimmed from the bottom.
    pub bottom: u32,
    /// Blank columns trimmed from the left.
    pub left: u32,
}

impl CropInsets {
    /// `true` when nothing is trimmed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.top == 0 && self.right == 0 && self.bottom == 0 && self.left == 0
    }

    /// Total horizontal trim.
    #[must_use]
    pub const fn total_width(&self) -> u32 {
        self.left.saturating_add(self.right)
    }

    /// Total vertical trim.
    #[must_use]
    pub const fn total_height(&self) -> u32 {
        self.top.saturating_add(self.bottom)
    }
}

/// Pixel rectangle of the retained artwork.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CropRect {
    /// Left edge in source pixels.
    pub x: u32,
    /// Top edge in source pixels.
    pub y: u32,
    /// Retained width in source pixels.
    pub width: u32,
    /// Retained height in source pixels.
    pub height: u32,
}

impl CropRect {
    /// `true` when the rect has no area.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

fn row_is_blank(luma: &[u8], width: usize, row: usize, threshold: u8) -> bool {
    let start = row.saturating_mul(width);
    luma.get(start..start.saturating_add(width))
        .is_some_and(|slice| slice.iter().all(|value| *value >= threshold))
}

fn column_is_blank(luma: &[u8], width: usize, height: usize, column: usize, threshold: u8) -> bool {
    (0..height).all(|row| {
        let index = row.saturating_mul(width).saturating_add(column);
        luma.get(index).is_some_and(|value| *value >= threshold)
    })
}

/// Detects uniform blank margins around the artwork.
///
/// `luma` is a row-major 8-bit grayscale buffer of exactly `width * height`
/// bytes (shorter buffers are rejected with zero insets). `threshold` is the
/// paper-luma cutoff; `padding` keeps that many blank source pixels uncropped.
#[must_use]
pub fn detect_crop(
    luma: &[u8],
    width: u32,
    height: u32,
    threshold: u8,
    padding: u32,
) -> CropInsets {
    let (Ok(width_usize), Ok(height_usize)) = (usize::try_from(width), usize::try_from(height))
    else {
        return CropInsets::default();
    };
    if width_usize == 0
        || height_usize == 0
        || luma.len() < width_usize.saturating_mul(height_usize)
    {
        return CropInsets::default();
    }
    let mut top = 0_usize;
    while top < height_usize && row_is_blank(luma, width_usize, top, threshold) {
        top += 1;
    }
    if top == height_usize {
        // Fully blank page: no artwork, nothing to crop to.
        return CropInsets::default();
    }
    let mut bottom = height_usize;
    while bottom > top && row_is_blank(luma, width_usize, bottom - 1, threshold) {
        bottom -= 1;
    }
    let mut left = 0_usize;
    while left < width_usize && column_is_blank(luma, width_usize, height_usize, left, threshold) {
        left += 1;
    }
    let mut right = width_usize;
    while right > left && column_is_blank(luma, width_usize, height_usize, right - 1, threshold) {
        right -= 1;
    }
    let padding = usize::try_from(padding).unwrap_or(0);
    let trim_top = top.saturating_sub(padding);
    let trim_bottom = (height_usize - bottom).saturating_sub(padding);
    let trim_left = left.saturating_sub(padding);
    let trim_right = (width_usize - right).saturating_sub(padding);
    // Never crop more than half the page on a single axis: a stray dark speck
    // in the corner must not shrink the artwork to nothing.
    let max_vertical = height_usize / 2;
    let max_horizontal = width_usize / 2;
    CropInsets {
        top: u32::try_from(trim_top.min(max_vertical)).unwrap_or(0),
        bottom: u32::try_from(trim_bottom.min(max_vertical)).unwrap_or(0),
        left: u32::try_from(trim_left.min(max_horizontal)).unwrap_or(0),
        right: u32::try_from(trim_right.min(max_horizontal)).unwrap_or(0),
    }
}

/// Convenience wrapper: the retained artwork rect, or `None` for blank pages.
#[must_use]
pub fn detect_crop_rect(
    luma: &[u8],
    width: u32,
    height: u32,
    threshold: u8,
    padding: u32,
) -> Option<CropRect> {
    let insets = detect_crop(luma, width, height, threshold, padding);
    if insets.is_empty() {
        return None;
    }
    let rect = render_rect(width, height, insets);
    if rect.is_empty() { None } else { Some(rect) }
}

/// Applies insets to a bitmap size, returning the source rect for `drawImage`.
#[must_use]
pub fn render_rect(width: u32, height: u32, insets: CropInsets) -> CropRect {
    if width == 0 || height == 0 {
        return CropRect::default();
    }
    let horizontal = insets.total_width().min(width.saturating_sub(1));
    let vertical = insets.total_height().min(height.saturating_sub(1));
    // Give the leftover pixel to the bottom/right when clamping.
    let left = insets.left.min(horizontal);
    let top = insets.top.min(vertical);
    CropRect {
        x: left,
        y: top,
        width: width - horizontal,
        height: height - vertical,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(width: u32, height: u32, background: u8) -> Vec<u8> {
        vec![background; (width * height) as usize]
    }

    fn paint_rect(luma: &mut [u8], width: u32, x0: u32, y0: u32, x1: u32, y1: u32, value: u8) {
        for y in y0..y1 {
            for x in x0..x1 {
                luma[(y * width + x) as usize] = value;
            }
        }
    }

    #[test]
    fn crops_white_margins_to_the_artwork() {
        let mut luma = page(100, 100, 250);
        paint_rect(&mut luma, 100, 20, 30, 80, 70, 10);
        let insets = detect_crop(&luma, 100, 100, DEFAULT_CROP_THRESHOLD, 0);
        assert_eq!(
            insets,
            CropInsets {
                top: 30,
                right: 20,
                bottom: 30,
                left: 20
            }
        );
        let rect = render_rect(100, 100, insets);
        assert_eq!(
            rect,
            CropRect {
                x: 20,
                y: 30,
                width: 60,
                height: 40
            }
        );
    }

    #[test]
    fn keeps_requested_breathing_padding() {
        let mut luma = page(100, 100, 250);
        paint_rect(&mut luma, 100, 20, 30, 80, 70, 10);
        let insets = detect_crop(&luma, 100, 100, DEFAULT_CROP_THRESHOLD, 4);
        assert_eq!(
            insets,
            CropInsets {
                top: 26,
                right: 16,
                bottom: 26,
                left: 16
            }
        );
    }

    #[test]
    fn fully_blank_page_is_not_cropped_to_nothing() {
        let luma = page(64, 64, 255);
        assert!(detect_crop(&luma, 64, 64, DEFAULT_CROP_THRESHOLD, 0).is_empty());
        assert!(detect_crop_rect(&luma, 64, 64, DEFAULT_CROP_THRESHOLD, 0).is_none());
    }

    #[test]
    fn fully_dark_page_keeps_full_rect() {
        let luma = page(64, 64, 5);
        let insets = detect_crop(&luma, 64, 64, DEFAULT_CROP_THRESHOLD, 0);
        assert!(insets.is_empty());
        let rect = render_rect(64, 64, insets);
        assert_eq!(
            rect,
            CropRect {
                x: 0,
                y: 0,
                width: 64,
                height: 64
            }
        );
    }

    #[test]
    fn crops_vertical_margins_only() {
        let mut luma = page(80, 120, 240);
        paint_rect(&mut luma, 80, 0, 40, 80, 60, 20);
        let insets = detect_crop(&luma, 80, 120, DEFAULT_CROP_THRESHOLD, 0);
        assert_eq!(insets.top, 40);
        assert_eq!(insets.bottom, 60);
        assert_eq!(insets.left, 0);
        assert_eq!(insets.right, 0);
    }

    #[test]
    fn short_buffers_are_rejected() {
        let luma = vec![0_u8; 10];
        assert!(detect_crop(&luma, 100, 100, 235, 0).is_empty());
        assert!(detect_crop(&luma, 0, 100, 235, 0).is_empty());
        assert!(detect_crop(&luma, 100, 0, 235, 0).is_empty());
    }

    #[test]
    fn stray_corner_speck_cannot_shrink_artwork_below_half() {
        let mut luma = page(100, 100, 255);
        luma[0] = 0;
        let insets = detect_crop(&luma, 100, 100, DEFAULT_CROP_THRESHOLD, 0);
        assert!(insets.top <= 50 && insets.left <= 50, "half-page clamp");
        let rect = render_rect(100, 100, insets);
        assert!(rect.width > 0 && rect.height > 0);
    }

    #[test]
    fn render_rect_never_returns_an_empty_source() {
        for insets in [
            CropInsets {
                top: 0,
                right: 0,
                bottom: 0,
                left: 0,
            },
            CropInsets {
                top: 60,
                right: 60,
                bottom: 60,
                left: 60,
            },
            CropInsets {
                top: 1,
                right: 999,
                bottom: 1,
                left: 999,
            },
        ] {
            let rect = render_rect(64, 48, insets);
            assert!(rect.width >= 1 && rect.height >= 1, "rect: {rect:?}");
            assert!(u64::from(rect.x) + u64::from(rect.width) <= 64);
            assert!(u64::from(rect.y) + u64::from(rect.height) <= 48);
        }
    }

    #[test]
    fn inset_helpers_add_up() {
        let insets = CropInsets {
            top: 3,
            right: 4,
            bottom: 5,
            left: 6,
        };
        assert_eq!(insets.total_width(), 10);
        assert_eq!(insets.total_height(), 8);
        assert!(!insets.is_empty());
        assert!(CropInsets::default().is_empty());
        assert!(CropRect::default().is_empty());
    }
}
