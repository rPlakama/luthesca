//! Strict decoded-bitmap memory accounting (`< 150 MiB`, §A.1.7).
//!
//! The Worker owns `ImageBitmap` objects, but the *decision* of which page to
//! `bitmap.close()` is made here: every decoded bitmap is registered with its
//! `(width * height * 4)` footprint, and [`BitmapBudget`] keeps the total under
//! [`BITMAP_CEILING_BYTES`] by evicting least-recently-used pages while
//! protecting the active ring window `[p-1 ..= p+4]` and the page on screen.
//!
//! Two behaviours matter for mobile Safari/Chrome:
//!
//! 1. **Never exceed the ceiling.** Insertion first registers the bitmap, then
//!    evicts until `used <= ceiling`.
//! 2. **Reject uncacheable tiles.** A single bitmap larger than the ceiling is
//!    refused (`InsertOutcome::accepted == false`) — the Worker renders it
//!    transiently and closes it immediately instead of poisoning the cache.
//!
//! Timestamps are monotonic ticks (not wall time), which makes the LRU order
//! deterministic and trivial to unit-test.

/// Bytes per decoded RGBA pixel (`ImageBitmap` is always 4-byte RGBA).
pub const BYTES_PER_PIXEL: u64 = 4;

/// `< 150 MiB` decoded-bitmap ceiling from §A.1.7.
pub const BITMAP_CEILING_BYTES: u64 = 150 * 1024 * 1024;

/// Decoded RGBA footprint of one `width × height` bitmap.
#[must_use]
pub const fn decoded_bytes(width: u32, height: u32) -> u64 {
    (width as u64) * (height as u64) * BYTES_PER_PIXEL
}

/// One resident bitmap tracked by the budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BitmapRecord {
    /// 0-based page index (`works.page_count` space).
    pub page: u32,
    /// Decoded RGBA footprint in bytes.
    pub bytes: u64,
    /// Monotonic tick of the last insert/touch.
    pub last_used: u64,
}

/// Result of registering one decoded bitmap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertOutcome {
    /// `false` when the bitmap alone exceeds the ceiling (close it now).
    pub accepted: bool,
    /// Pages whose `bitmap.close()` the Worker must call, in eviction order.
    pub evicted: Vec<u32>,
    /// `true` when the page was already resident and only refreshed.
    pub replaced: bool,
}

/// LRU decoded-bitmap budget with ring-window protection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitmapBudget {
    ceiling: u64,
    used: u64,
    clock: u64,
    records: Vec<BitmapRecord>,
}

impl Default for BitmapBudget {
    fn default() -> Self {
        Self::new(BITMAP_CEILING_BYTES)
    }
}

impl BitmapBudget {
    /// Creates an empty budget with an explicit byte ceiling.
    ///
    /// `ceiling == 0` is clamped to `1` so the first insertion always has a
    /// deterministic outcome instead of looping.
    #[must_use]
    pub const fn new(ceiling: u64) -> Self {
        Self {
            ceiling: if ceiling == 0 { 1 } else { ceiling },
            used: 0,
            clock: 0,
            records: Vec::new(),
        }
    }

    /// Active ceiling in bytes.
    #[must_use]
    pub const fn ceiling(&self) -> u64 {
        self.ceiling
    }

    /// Bytes currently accounted to resident bitmaps.
    #[must_use]
    pub const fn used(&self) -> u64 {
        self.used
    }

    /// Number of resident pages.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// `true` when no bitmap is resident.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Resident pages in insertion order.
    #[must_use]
    pub fn resident(&self) -> Vec<u32> {
        self.records.iter().map(|record| record.page).collect()
    }

    /// `true` when the page is resident.
    #[must_use]
    pub fn contains(&self, page: u32) -> bool {
        self.records.iter().any(|record| record.page == page)
    }

    /// Changes the ceiling (call [`BitmapBudget::evict_until_fit`] afterwards
    /// to trim resident bitmaps; zero is clamped to one byte).
    pub fn set_ceiling(&mut self, ceiling: u64) {
        self.ceiling = if ceiling == 0 { 1 } else { ceiling };
    }

    /// Marks a resident page as most-recently-used.
    pub fn touch(&mut self, page: u32) {
        self.clock = self.clock.saturating_add(1);
        let now = self.clock;
        if let Some(record) = self.records.iter_mut().find(|record| record.page == page) {
            record.last_used = now;
        }
    }

    /// Registers a decoded bitmap and evicts LRU pages until the ceiling holds.
    ///
    /// `protected` lists ring-window pages that must survive (the active
    /// `[p-1 ..= p+4]` window); `keep` is the page currently on screen and is
    /// never evicted — if the protected window itself cannot fit, the new
    /// prefetched page is dropped first.
    pub fn insert(&mut self, page: u32, bytes: u64, protected: &[u32], keep: u32) -> InsertOutcome {
        if bytes > self.ceiling {
            return InsertOutcome {
                accepted: false,
                evicted: Vec::new(),
                replaced: false,
            };
        }
        self.clock = self.clock.saturating_add(1);
        let now = self.clock;
        let replaced =
            if let Some(record) = self.records.iter_mut().find(|record| record.page == page) {
                self.used = self.used.saturating_sub(record.bytes).saturating_add(bytes);
                record.bytes = bytes;
                record.last_used = now;
                true
            } else {
                self.records.push(BitmapRecord {
                    page,
                    bytes,
                    last_used: now,
                });
                self.used = self.used.saturating_add(bytes);
                false
            };
        let evicted = self.evict_until_fit(protected, keep);
        InsertOutcome {
            accepted: true,
            evicted,
            replaced,
        }
    }

    /// Evicts pages until `used <= ceiling`, returning their page indices in
    /// LRU order (oldest first) so the Worker can call `bitmap.close()`.
    ///
    /// Candidate ordering: unprotected pages first (oldest `last_used`), then
    /// protected pages, always sparing `keep` while another candidate exists.
    pub fn evict_until_fit(&mut self, protected: &[u32], keep: u32) -> Vec<u32> {
        if self.used <= self.ceiling {
            return Vec::new();
        }
        let mut candidates: Vec<BitmapRecord> = self
            .records
            .iter()
            .copied()
            .filter(|record| record.page != keep)
            .collect();
        candidates.sort_by_key(|record| {
            let protected_rank = u8::from(protected.contains(&record.page));
            (protected_rank, record.last_used)
        });
        let mut evicted = Vec::new();
        for candidate in candidates {
            if self.used <= self.ceiling {
                break;
            }
            if let Some(index) = self
                .records
                .iter()
                .position(|record| record.page == candidate.page)
            {
                let record = self.records.remove(index);
                self.used = self.used.saturating_sub(record.bytes);
                evicted.push(record.page);
            }
        }
        evicted
    }

    /// Evicts every page outside the protected ring window (used when seeking:
    /// the old window's pages are closed even if the ceiling has room, so a
    /// long volume never accumulates a second window).
    pub fn evict_outside(&mut self, protected: &[u32]) -> Vec<u32> {
        let mut evicted = Vec::new();
        self.records.retain(|record| {
            if protected.contains(&record.page) {
                true
            } else {
                self.used = self.used.saturating_sub(record.bytes);
                evicted.push(record.page);
                false
            }
        });
        evicted
    }

    /// Removes one page (e.g. the Worker decoded a page that went stale).
    pub fn remove(&mut self, page: u32) -> bool {
        if let Some(index) = self.records.iter().position(|record| record.page == page) {
            let record = self.records.remove(index);
            self.used = self.used.saturating_sub(record.bytes);
            true
        } else {
            false
        }
    }

    /// Returns the page indices in LRU order without mutating the budget
    /// (diagnostics / prefetch accounting shown in the reader HUD).
    #[must_use]
    pub fn lru_pages(&self) -> Vec<u32> {
        let mut records = self.records.clone();
        records.sort_by_key(|record| record.last_used);
        records.into_iter().map(|record| record.page).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_budget_reports_zero_usage() {
        let budget = BitmapBudget::new(1024);
        assert_eq!(budget.used(), 0);
        assert!(budget.is_empty());
        assert_eq!(budget.ceiling(), 1024);
        assert_eq!(budget.resident(), Vec::<u32>::new());
    }

    #[test]
    fn inserts_under_ceiling_never_evict() {
        let mut budget = BitmapBudget::new(1_000);
        for page in 0..3 {
            let outcome = budget.insert(page, 300, &[], page);
            assert!(outcome.accepted);
            assert!(outcome.evicted.is_empty(), "page {page}");
        }
        assert_eq!(budget.used(), 900);
        assert_eq!(budget.resident(), vec![0, 1, 2]);
    }

    #[test]
    fn eviction_order_is_least_recently_used_first() {
        let mut budget = BitmapBudget::new(1_000);
        budget.insert(0, 300, &[], 0);
        budget.insert(1, 300, &[], 1);
        budget.insert(2, 300, &[], 2);
        budget.touch(0);
        let outcome = budget.insert(3, 300, &[], 3);
        assert!(outcome.accepted);
        assert_eq!(
            outcome.evicted,
            vec![1],
            "page 1 is the oldest untouched entry"
        );
        assert_eq!(budget.used(), 900);
        assert!(!budget.contains(1));
        assert!(budget.contains(0) && budget.contains(2) && budget.contains(3));
    }

    #[test]
    fn protected_ring_window_survives_eviction() {
        let mut budget = BitmapBudget::new(1_000);
        for page in 0..3 {
            budget.insert(page, 300, &[], page);
        }
        // Pages 0..=2 form the active window; a fresh prefetched page that does
        // not fit is dropped instead of the window.
        let outcome = budget.insert(3, 300, &[0, 1, 2], 2);
        assert!(outcome.accepted);
        assert_eq!(outcome.evicted, vec![3]);
        assert_eq!(budget.used(), 900);
        assert_eq!(budget.resident(), vec![0, 1, 2]);
    }

    #[test]
    fn current_page_is_never_evicted() {
        let mut budget = BitmapBudget::new(600);
        budget.insert(5, 300, &[5], 5);
        budget.insert(6, 300, &[6], 6);
        // Over budget: the protected page 5 stays, page 6 was just decoded but
        // is not protected; the keep page is 5 so page 6 is the victim.
        let outcome = budget.insert(7, 300, &[5], 5);
        assert!(outcome.accepted);
        assert_eq!(outcome.evicted, vec![6]);
        assert!(budget.contains(5) && budget.contains(7));
        assert_eq!(budget.used(), 600);
    }

    #[test]
    fn oversized_bitmap_is_rejected() {
        let mut budget = BitmapBudget::new(1_000);
        let outcome = budget.insert(0, 4_000, &[], 0);
        assert!(!outcome.accepted);
        assert!(outcome.evicted.is_empty());
        assert_eq!(budget.used(), 0);
        assert!(budget.is_empty());
    }

    #[test]
    fn zero_ceiling_is_clamped_to_one_byte() {
        let budget = BitmapBudget::new(0);
        assert_eq!(budget.ceiling(), 1);
    }

    #[test]
    fn replacing_a_page_updates_accounting() {
        let mut budget = BitmapBudget::new(1_000);
        budget.insert(4, 300, &[], 4);
        let outcome = budget.insert(4, 500, &[], 4);
        assert!(outcome.replaced);
        assert_eq!(budget.used(), 500);
        assert_eq!(budget.len(), 1);
    }

    #[test]
    fn evict_outside_closes_the_old_window() {
        let mut budget = BitmapBudget::new(100_000);
        for page in 0..6 {
            budget.insert(page, 1_000, &[], page);
        }
        let evicted = budget.evict_outside(&[4, 5]);
        assert_eq!(evicted, vec![0, 1, 2, 3]);
        assert_eq!(budget.resident(), vec![4, 5]);
        assert_eq!(budget.used(), 2_000);
    }

    #[test]
    fn realistic_volume_stays_under_ceiling() {
        // 1500×2200 scan: 13.2 MB decoded; the 150 MiB ceiling holds 11 pages.
        let page_bytes = decoded_bytes(1500, 2200);
        assert_eq!(BITMAP_CEILING_BYTES / page_bytes, 11);
        let mut budget = BitmapBudget::default();
        let mut peak = 0_u64;
        for page in 0..40_u32 {
            let window: Vec<u32> = (page.saturating_sub(1)..=page + 4)
                .filter(|candidate| *candidate < 40)
                .collect();
            budget.insert(page, page_bytes, &window, page);
            budget.evict_outside(&window);
            peak = peak.max(budget.used());
            assert!(budget.used() <= BITMAP_CEILING_BYTES);
        }
        assert!(peak <= BITMAP_CEILING_BYTES);
        assert!(budget.len() <= 6, "only the ring window stays resident");
    }

    #[test]
    fn lru_pages_reports_oldest_first() {
        let mut budget = BitmapBudget::new(10_000);
        budget.insert(9, 10, &[], 9);
        budget.insert(2, 10, &[], 2);
        budget.insert(7, 10, &[], 7);
        assert_eq!(budget.lru_pages(), vec![9, 2, 7]);
    }

    #[test]
    fn remove_frees_accounting() {
        let mut budget = BitmapBudget::new(10_000);
        budget.insert(1, 2_000, &[], 1);
        assert!(budget.remove(1));
        assert!(!budget.remove(1));
        assert_eq!(budget.used(), 0);
    }
}
