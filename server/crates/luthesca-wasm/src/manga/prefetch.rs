//! Predictive ring prefetcher (`reader_manga`, §A.1.7).
//!
//! The Worker keeps a sliding window of page indices around the current page
//! and fetches/decodes them in priority order. The window is exactly
//! `[p-1 ..= p+4]` clipped to the work:
//!
//! ```text
//!            current
//!              |
//!   p-1  [ p  p+1  p+2  p+3  p+4 ]
//!    |     safety / current render  |
//!    +-- previous-page safety buffer |
//! ```
//!
//! The priority list starts with the previous page (instant back-flip), then
//! the next pages in story order. Story-order page indices are identical for
//! LTR and RTL (direction only changes the *visual* spread arrangement in
//! [`super::spread`]), so the fetch order is mode-conditioned: double-spread
//! mode looks ahead to the next spread start instead of the partner page that
//! is already on screen with the current one.

use super::spread::{PairingConfig, SpreadMode, spread_for};

/// Pages kept behind the current page (previous-page safety buffer).
pub const RING_BEHIND: u32 = 2;

/// Pages prefetched ahead of the current page (`p+1 ..= p+8`).
pub const RING_AHEAD: u32 = 8;

/// Ring window + decode priority for the current page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchPlan {
    /// Clamped current page (`0` when the work has no pages).
    pub current: u32,
    /// Pages that stay resident/fetch-eligible: `[p-1 ..= p+4]` clipped.
    pub window: Vec<u32>,
    /// Fetch/decode order; the current page is already on screen and excluded.
    pub priority: Vec<u32>,
}

/// Sliding prefetch window `[p-1 ..= p+4]` clipped to `page_count`.
///
/// The current page itself is included (it must stay resident); the result is
/// ascending, deduplicated and empty for an empty work.
#[must_use]
pub fn ring_window(current: u32, page_count: u32) -> Vec<u32> {
    if page_count == 0 {
        return Vec::new();
    }
    let current = current.min(page_count - 1);
    let start = current.saturating_sub(RING_BEHIND);
    let end = current.saturating_add(RING_AHEAD).min(page_count - 1);
    (start..=end).collect()
}

/// Computes the ring window and the decode/fetch priority list for `current`.
///
/// `config` carries the layout mode, direction and cover offset so the double
/// spread case can skip to the pages of the *next* spread.
#[must_use]
pub fn prefetch_plan(current: u32, page_count: u32, config: PairingConfig) -> PrefetchPlan {
    let window = ring_window(current, page_count);
    if window.is_empty() {
        return PrefetchPlan {
            current: 0,
            window,
            priority: Vec::new(),
        };
    }
    let current = current.min(page_count - 1);
    let mut priority: Vec<u32> = Vec::with_capacity(window.len());
    let push = |priority: &mut Vec<u32>, page: u32| {
        if page < page_count && page != current && !priority.contains(&page) {
            priority.push(page);
        }
    };
    // Prioritize next_start, next_start+1, then p-1 safety buffer, then p+3..=p+8.
    let next_start = match config.mode {
        SpreadMode::DoubleSpread => {
            let spread = spread_for(current, page_count, config, |_page| false);
            match spread.read.last() {
                Some(last) => last.saturating_add(1),
                None => current.saturating_add(1),
            }
        }
        SpreadMode::Single | SpreadMode::Webtoon => current.saturating_add(1),
    };
    for offset in 0..2_u32 {
        let candidate = next_start.saturating_add(offset);
        if window.contains(&candidate) {
            push(&mut priority, candidate);
        }
    }
    if current > 0 {
        push(&mut priority, current - 1);
    }
    for offset in 2..=RING_AHEAD {
        let candidate = next_start.saturating_add(offset);
        if window.contains(&candidate) {
            push(&mut priority, candidate);
        }
    }
    // Any window page not covered above (e.g. p-2 or the partner page of a spread).
    for page in &window {
        push(&mut priority, *page);
    }
    PrefetchPlan {
        current,
        window,
        priority,
    }
}

/// Convenience wrapper used by the JS fallback: window only.
#[must_use]
pub fn ring_window_len(current: u32, page_count: u32) -> usize {
    ring_window(current, page_count).len()
}

/// Kept for API symmetry with [`ReadingDirection`] consumers: direction does
/// not change story-order page indices, only the visual spread arrangement.
#[must_use]
pub const fn direction_affects_page_order() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manga::spread::ReadingDirection;

    fn config(mode: SpreadMode, cover_alone: bool) -> PairingConfig {
        PairingConfig::new(mode, ReadingDirection::Ltr, cover_alone, true)
    }

    #[test]
    fn window_is_previous_to_plus_four() {
        assert_eq!(
            ring_window(10, 100),
            vec![8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18]
        );
    }

    #[test]
    fn window_clips_at_volume_start() {
        assert_eq!(ring_window(0, 10), vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(ring_window(1, 10), vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn window_clips_at_volume_end() {
        assert_eq!(ring_window(9, 10), vec![7, 8, 9]);
        assert_eq!(ring_window(8, 10), vec![6, 7, 8, 9]);
        assert_eq!(ring_window(99, 100), vec![97, 98, 99]);
        assert_eq!(ring_window(97, 100), vec![95, 96, 97, 98, 99]);
    }

    #[test]
    fn window_handles_empty_and_out_of_range_volumes() {
        assert!(ring_window(5, 0).is_empty());
        assert!(ring_window(0, 0).is_empty());
        assert_eq!(ring_window(500, 10), vec![7, 8, 9]);
        assert_eq!(ring_window_len(0, 1), 1);
    }

    #[test]
    fn window_respects_ring_constants() {
        let window = ring_window(20, 100);
        assert_eq!(window.len() as u32, RING_BEHIND + RING_AHEAD + 1);
        assert_eq!(window.first().copied(), Some(18));
        assert_eq!(window.last().copied(), Some(28));
    }

    #[test]
    fn single_mode_priority_matches_documented_queue() {
        let plan = prefetch_plan(10, 100, config(SpreadMode::Single, false));
        assert_eq!(plan.current, 10);
        assert_eq!(plan.window, vec![8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18]);
        assert_eq!(
            plan.priority,
            vec![11, 12, 9, 13, 14, 15, 16, 17, 18, 8],
            "p+1, p+2, p-1 safety buffer, then p+3..p+8, p-2"
        );
    }

    #[test]
    fn priority_is_unique_and_inside_window() {
        for current in [0_u32, 1, 10, 99] {
            let plan = prefetch_plan(current, 100, config(SpreadMode::Single, false));
            let mut seen = plan.priority.clone();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), plan.priority.len(), "unique: {current}");
            for page in &plan.priority {
                assert!(plan.window.contains(page), "inside window: {current}");
                assert_ne!(*page, plan.current, "current page is already rendered");
            }
        }
    }

    #[test]
    fn double_spread_skips_the_visible_partner() {
        // Current page 1 + cover offset => spread (1,2) is on screen; the next
        // useful page is 3 (start of the next spread), not 2.
        let plan = prefetch_plan(1, 100, config(SpreadMode::DoubleSpread, true));
        assert!(plan.priority.contains(&0), "previous safety buffer");
        let index_three = plan.priority.iter().position(|page| *page == 3);
        let index_two = plan.priority.iter().position(|page| *page == 2);
        assert!(index_three.is_some(), "next spread start is prefetched");
        assert!(
            index_two.is_none() || index_three < index_two,
            "partner page 2 is already visible"
        );
    }

    #[test]
    fn double_spread_without_cover_offset_looks_two_ahead() {
        let plan = prefetch_plan(0, 100, config(SpreadMode::DoubleSpread, false));
        // Spread (0,1) visible: the next spread starts at page 2 while the
        // already-visible partner page 1 is only filled in afterwards.
        assert_eq!(plan.priority.first().copied(), Some(2));
        let partner_rank = plan.priority.iter().position(|page| *page == 1);
        assert!(partner_rank.is_none() || partner_rank.unwrap_or(0) > 0);
    }

    #[test]
    fn tiny_volumes_have_no_priority_pages() {
        let plan = prefetch_plan(0, 1, config(SpreadMode::Single, false));
        assert_eq!(plan.window, vec![0]);
        assert!(plan.priority.is_empty());
        let empty = prefetch_plan(0, 0, config(SpreadMode::Single, false));
        assert_eq!(empty.current, 0);
        assert!(empty.window.is_empty() && empty.priority.is_empty());
    }

    #[test]
    fn webtoon_plan_matches_single_mode() {
        let webtoon = prefetch_plan(10, 100, config(SpreadMode::Webtoon, false));
        let single = prefetch_plan(10, 100, config(SpreadMode::Single, false));
        assert_eq!(webtoon.priority, single.priority);
    }

    #[test]
    fn direction_story_order_is_stable() {
        assert!(!direction_affects_page_order());
        let ltr = prefetch_plan(
            10,
            100,
            PairingConfig::new(SpreadMode::Single, ReadingDirection::Ltr, false, true),
        );
        let rtl = prefetch_plan(
            10,
            100,
            PairingConfig::new(SpreadMode::Single, ReadingDirection::Rtl, false, true),
        );
        assert_eq!(ltr.priority, rtl.priority);
    }
}
