//! Double-page spread pairing (`reader_manga`, §A.1.7).
//!
//! Decides which page indices are shown together for the three reader modes:
//!
//! - **Single** — one page at a time.
//! - **Double-Spread** — two consecutive pages side by side, with a togglable
//!   **cover-page offset** (the cover is shown alone, then `(1,2)`, `(3,4)`, …)
//!   and **RTL/LTR ordering** (which page anchors the left/right side).
//! - **Webtoon** — continuous vertical strip: always one page per step.
//!
//! Natural aspect ratios are inspected (`width > height * 1.15`): a
//! double-page scan is shown alone instead of being squeezed next to its
//! nominal partner, so `[p]` and `[p+1]` become two consecutive solo spreads.
//! That keeps the pairing parity stable for a manga volume that mixes normal
//! and fold-out pages.

/// A page wider than `height * 1.15` is treated as a double-page scan
/// (§A.1.7 "Inspects natural aspect ratios").
pub const WIDE_ASPECT_RATIO: f64 = 1.15;

/// Reader page layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpreadMode {
    /// One page fills the stage.
    #[default]
    Single,
    /// Two pages side by side (subject to cover offset / wide-page rules).
    DoubleSpread,
    /// Continuous vertical strip (one page per step).
    Webtoon,
}

impl SpreadMode {
    /// Stable discriminants shared with JS (`0 = single`, `1 = double`, `2 = webtoon`).
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::DoubleSpread,
            2 => Self::Webtoon,
            _ => Self::Single,
        }
    }

    /// JS-facing discriminant.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Single => 0,
            Self::DoubleSpread => 1,
            Self::Webtoon => 2,
        }
    }

    /// Pages advanced by one user "next page" action.
    #[must_use]
    pub const fn forward_step(self) -> u32 {
        match self {
            Self::DoubleSpread => 2,
            Self::Single | Self::Webtoon => 1,
        }
    }
}

/// Reading direction (manga is usually RTL, western comics/PDF LTR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReadingDirection {
    /// Left-to-right page order.
    #[default]
    Ltr,
    /// Right-to-left page order.
    Rtl,
    /// Vertical webtoon scrolling.
    Webtoon,
}

impl ReadingDirection {
    /// Stable discriminants shared with JS (`0 = ltr`, `1 = rtl`, `2 = webtoon`).
    #[must_use]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Rtl,
            2 => Self::Webtoon,
            _ => Self::Ltr,
        }
    }

    /// JS-facing discriminant.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Ltr => 0,
            Self::Rtl => 1,
            Self::Webtoon => 2,
        }
    }

    /// `true` for right-to-left manga ordering.
    #[must_use]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }
}

/// Pairing configuration used by [`spread_for`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairingConfig {
    /// Page layout mode.
    pub mode: SpreadMode,
    /// Reading direction.
    pub direction: ReadingDirection,
    /// Show page 0 (the cover) alone and pair the rest `(1,2)`, `(3,4)`, …
    pub cover_alone: bool,
    /// Collapse spreads that contain a wide (double-page scan) page.
    pub wide_auto_single: bool,
}

impl Default for PairingConfig {
    fn default() -> Self {
        Self {
            mode: SpreadMode::Single,
            direction: ReadingDirection::Ltr,
            cover_alone: false,
            wide_auto_single: true,
        }
    }
}

impl PairingConfig {
    /// Builds a configuration (all knobs are plain values, no validation
    /// needed: unknown modes fall back to `Single` via the `u8` constructors).
    #[must_use]
    pub const fn new(
        mode: SpreadMode,
        direction: ReadingDirection,
        cover_alone: bool,
        wide_auto_single: bool,
    ) -> Self {
        Self {
            mode,
            direction,
            cover_alone,
            wide_auto_single,
        }
    }
}

/// The pages of one visible spread plus their visual side anchors.
///
/// [`Spread::read`] is always in **reading order** (first page read, then
/// second). [`Spread::visual_left`] / [`Spread::visual_right`] map those pages
/// onto the stage for LTR/RTL; a solo page is anchored on the reading-start
/// side (left for LTR, right for RTL) so cover pages land where a book cover
/// would.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Spread {
    /// Page indices in reading order (0, 1 or 2 entries).
    pub read: Vec<u32>,
    /// Page index painted on the left half of the stage, if any.
    pub visual_left: Option<u32>,
    /// Page index painted on the right half of the stage, if any.
    pub visual_right: Option<u32>,
}

impl Spread {
    /// `true` when two pages are shown together.
    #[must_use]
    pub fn is_pair(&self) -> bool {
        self.read.len() == 2
    }

    /// `true` when the spread shows the given page.
    #[must_use]
    pub fn contains(&self, page: u32) -> bool {
        self.read.contains(&page)
    }

    /// First page in reading order.
    #[must_use]
    pub fn first(&self) -> Option<u32> {
        self.read.first().copied()
    }
}

/// `true` when a page's natural size is a double-page (wide) scan.
#[must_use]
pub fn page_is_wide(width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    f64::from(width) > f64::from(height) * WIDE_ASPECT_RATIO
}

fn solo(page: u32, direction: ReadingDirection) -> Spread {
    if direction.is_rtl() {
        Spread {
            read: vec![page],
            visual_left: None,
            visual_right: Some(page),
        }
    } else {
        Spread {
            read: vec![page],
            visual_left: Some(page),
            visual_right: None,
        }
    }
}

fn pair(pair_start: u32, partner: u32, direction: ReadingDirection) -> Spread {
    if direction.is_rtl() {
        Spread {
            read: vec![pair_start, partner],
            visual_left: Some(partner),
            visual_right: Some(pair_start),
        }
    } else {
        Spread {
            read: vec![pair_start, partner],
            visual_left: Some(pair_start),
            visual_right: Some(partner),
        }
    }
}

/// Computes the spread containing `page`.
///
/// `is_wide` answers "is this page a double-page scan?"; callers only need to
/// answer for the two candidate pages of the current pair (unknown pages are
/// treated as normal by the Worker). `page` and `page_count` are sanitized: an
/// out-of-range page clamps to the last page and an empty work returns an empty
/// spread.
#[must_use]
pub fn spread_for(
    page: u32,
    page_count: u32,
    config: PairingConfig,
    is_wide: impl Fn(u32) -> bool,
) -> Spread {
    if page_count == 0 {
        return Spread::default();
    }
    let page = page.min(page_count - 1);
    let direction = config.direction;
    if matches!(config.mode, SpreadMode::Single | SpreadMode::Webtoon)
        || matches!(direction, ReadingDirection::Webtoon)
    {
        return solo(page, direction);
    }
    if config.cover_alone && page == 0 {
        return solo(page, direction);
    }
    let offset = u32::from(config.cover_alone);
    if page < offset {
        return solo(page, direction);
    }
    let pair_start = offset + ((page - offset) / 2) * 2;
    let partner = pair_start + 1;
    let partner_exists = partner < page_count;
    let wide = |candidate: u32| config.wide_auto_single && is_wide(candidate);
    if !partner_exists || wide(pair_start) || wide(partner) {
        return solo(page, direction);
    }
    pair(pair_start, partner, direction)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spread(
        mode: SpreadMode,
        direction: ReadingDirection,
        cover_alone: bool,
        page: u32,
    ) -> Spread {
        spread_for(
            page,
            10,
            PairingConfig::new(mode, direction, cover_alone, true),
            |_candidate| false,
        )
    }

    #[test]
    fn wide_aspect_ratio_matches_spec() {
        assert!(page_is_wide(2000, 1400), "2000 > 1400 * 1.15");
        assert!(!page_is_wide(1000, 1000));
        assert!(!page_is_wide(1149, 1000));
        assert!(page_is_wide(1151, 1000));
        assert!(!page_is_wide(0, 0));
    }

    #[test]
    fn single_mode_shows_one_page() {
        let result = spread(SpreadMode::Single, ReadingDirection::Ltr, false, 3);
        assert_eq!(result.read, vec![3]);
        assert!(!result.is_pair());
        assert_eq!(result.visual_left, Some(3));
        assert_eq!(result.visual_right, None);
    }

    #[test]
    fn single_mode_rtl_anchors_page_on_the_right() {
        let result = spread(SpreadMode::Single, ReadingDirection::Rtl, false, 3);
        assert_eq!(result.read, vec![3]);
        assert_eq!(result.visual_right, Some(3));
        assert_eq!(result.visual_left, None);
    }

    #[test]
    fn double_spread_ltr_without_cover_offset() {
        let first = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, false, 0);
        assert_eq!(first.read, vec![0, 1]);
        assert_eq!(first.visual_left, Some(0));
        assert_eq!(first.visual_right, Some(1));
        let second = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, false, 2);
        assert_eq!(second.read, vec![2, 3]);
        let partner_view = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, false, 3);
        assert_eq!(
            partner_view.read,
            vec![2, 3],
            "same spread for the partner page"
        );
    }

    #[test]
    fn double_spread_ltr_with_cover_offset() {
        let cover = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, true, 0);
        assert_eq!(cover.read, vec![0], "cover shown alone");
        assert_eq!(cover.visual_left, Some(0));
        let first_pair = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, true, 1);
        assert_eq!(first_pair.read, vec![1, 2]);
        assert_eq!(first_pair.visual_left, Some(1));
        assert_eq!(first_pair.visual_right, Some(2));
        let second_partner = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, true, 2);
        assert_eq!(second_partner.read, vec![1, 2]);
    }

    #[test]
    fn double_spread_rtl_cover_offset_reverses_visual_order() {
        let cover = spread(SpreadMode::DoubleSpread, ReadingDirection::Rtl, true, 0);
        assert_eq!(cover.read, vec![0]);
        assert_eq!(cover.visual_right, Some(0), "RTL cover anchored right");
        let first_pair = spread(SpreadMode::DoubleSpread, ReadingDirection::Rtl, true, 1);
        assert_eq!(first_pair.read, vec![1, 2]);
        assert_eq!(first_pair.visual_right, Some(1));
        assert_eq!(first_pair.visual_left, Some(2));
        let odd_page = spread(SpreadMode::DoubleSpread, ReadingDirection::Rtl, true, 3);
        assert_eq!(odd_page.read, vec![3, 4]);
        assert_eq!(odd_page.visual_right, Some(3));
        assert_eq!(odd_page.visual_left, Some(4));
    }

    #[test]
    fn odd_page_count_clips_trailing_spread() {
        let result = spread_for(
            9,
            9,
            PairingConfig::new(SpreadMode::DoubleSpread, ReadingDirection::Ltr, false, true),
            |_| false,
        );
        assert_eq!(
            result.read,
            vec![8],
            "page 9 is the 0-based last page and unpaired"
        );
        let last_pair = spread_for(
            8,
            9,
            PairingConfig::new(SpreadMode::DoubleSpread, ReadingDirection::Ltr, false, true),
            |_| false,
        );
        assert_eq!(last_pair.read, vec![8]);
    }

    #[test]
    fn webtoon_mode_always_single() {
        let result = spread(SpreadMode::Webtoon, ReadingDirection::Webtoon, true, 4);
        assert_eq!(result.read, vec![4]);
        assert!(!result.is_pair());
    }

    #[test]
    fn wide_scan_collapses_to_solo_pages() {
        let config =
            PairingConfig::new(SpreadMode::DoubleSpread, ReadingDirection::Ltr, true, true);
        // Pages (1,2) pair normally, but page 2 is a wide fold-out.
        let first = spread_for(1, 10, config, |page| page == 2);
        assert_eq!(
            first.read,
            vec![1],
            "cannot squeeze a wide scan next to page 1"
        );
        let second = spread_for(2, 10, config, |page| page == 2);
        assert_eq!(second.read, vec![2], "the wide scan shows alone");
        let third = spread_for(3, 10, config, |page| page == 2);
        assert_eq!(
            third.read,
            vec![3, 4],
            "pairing parity resumes after the fold-out"
        );
    }

    #[test]
    fn wide_auto_single_can_be_disabled() {
        let config =
            PairingConfig::new(SpreadMode::DoubleSpread, ReadingDirection::Ltr, true, false);
        let result = spread_for(2, 10, config, |page| page == 2);
        assert_eq!(result.read, vec![1, 2]);
    }

    #[test]
    fn empty_work_and_out_of_range_pages_are_sane() {
        let empty = spread_for(5, 0, PairingConfig::default(), |_| false);
        assert!(empty.read.is_empty());
        let clamped = spread(SpreadMode::Single, ReadingDirection::Ltr, false, 99);
        assert_eq!(clamped.read, vec![9]);
    }

    #[test]
    fn spread_helpers_match_expectations() {
        let result = spread(SpreadMode::DoubleSpread, ReadingDirection::Ltr, false, 0);
        assert!(result.is_pair());
        assert!(result.contains(0) && result.contains(1));
        assert!(!result.contains(2));
        assert_eq!(result.first(), Some(0));
        assert_eq!(SpreadMode::from_u8(1), SpreadMode::DoubleSpread);
        assert_eq!(SpreadMode::from_u8(99), SpreadMode::Single);
        assert_eq!(SpreadMode::DoubleSpread.forward_step(), 2);
        assert_eq!(SpreadMode::Single.forward_step(), 1);
        assert_eq!(ReadingDirection::from_u8(1), ReadingDirection::Rtl);
        assert_eq!(ReadingDirection::Rtl.as_u8(), 1);
        assert!(ReadingDirection::Rtl.is_rtl());
    }
}
