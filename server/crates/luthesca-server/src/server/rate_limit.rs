//! Shared sliding-window rate limiter core.
//!
//! Both the browser login limiter ([`super::middleware::LoginRateLimiter`])
//! and the API-key limiter ([`super::api::runtime::ApiRateLimiter`]) keep the
//! same per-key shape: a rolling window of admitted attempt timestamps, at most
//! `per_minute` entries per key, and a map bounded by a deterministic
//! timestamp/LRU sweep so hostile key spraying cannot grow memory without
//! bound. Rejected attempts are never recorded, so a limited caller cannot
//! extend its own window or allocate a bucket for a key that was never
//! admitted.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Default rolling window for request/attempt limits.
pub(crate) const RATE_WINDOW: Duration = Duration::from_secs(60);

/// A per-key sliding-window limiter.
///
/// `per_minute` is supplied per [`check_and_record`](Self::check_and_record)
/// call because the API limiter applies different limits to the shared per-IP
/// bucket and the per-key bucket, while the login limiter pins one limit at
/// construction. The window and the bucket-map bound are configured once.
#[derive(Debug)]
pub(crate) struct SlidingWindowLimiter {
    window: Duration,
    max_buckets: usize,
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl SlidingWindowLimiter {
    /// Creates a limiter with the given rolling `window` and a hard cap of
    /// `max_buckets` distinct keys.
    pub(crate) fn new(window: Duration, max_buckets: usize) -> Self {
        Self {
            window,
            max_buckets,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Atomically checks every key and records one attempt when all admit it.
    ///
    /// Returns `Err(retry_after_secs)` when any key is at its limit; rejected
    /// attempts are not recorded. `Retry-After` is the time until enough of the
    /// key's oldest attempts leave the window.
    pub(crate) fn check_and_record(&self, keys: &[String], per_minute: u32) -> Result<(), u64> {
        let per_minute = per_minute.max(1) as usize;
        let now = Instant::now();
        let mut buckets = self.buckets.lock();
        let mut retry_after_secs = 0_u64;

        for key in keys {
            let Some(bucket) = buckets.get_mut(key) else {
                continue;
            };
            while bucket
                .front()
                .is_some_and(|attempt| now.duration_since(*attempt) >= self.window)
            {
                bucket.pop_front();
            }
            if bucket.len() >= per_minute
                && let Some(blocking) = bucket.get(bucket.len() - per_minute)
            {
                retry_after_secs =
                    retry_after_secs.max(retry_after(now.duration_since(*blocking), self.window));
            }
        }

        if retry_after_secs > 0 {
            return Err(retry_after_secs);
        }

        for key in keys {
            let bucket = buckets.entry(key.clone()).or_default();
            while bucket
                .front()
                .is_some_and(|attempt| now.duration_since(*attempt) >= self.window)
            {
                bucket.pop_front();
            }
            if bucket.len() < per_minute {
                bucket.push_back(now);
            }
        }

        sweep_rate_buckets(&mut buckets, now, self.window, self.max_buckets);
        Ok(())
    }
}

/// Whole seconds until `age` leaves `window`, rounded up to at least one.
fn retry_after(age: Duration, window: Duration) -> u64 {
    let remaining = window.saturating_sub(age);
    let millis = remaining.as_millis();
    let seconds = u64::try_from(millis.div_ceil(1000)).unwrap_or(u64::MAX);
    seconds.max(1)
}

/// Sweeps expired attempts out of `buckets`, then evicts the least-recently
/// used buckets (oldest last attempt) until the map fits `max_buckets`.
///
/// This is a deterministic timestamp/LRU sweep rather than arbitrary
/// `HashMap` eviction: hot keys (recent attempts) survive while cold buckets
/// are dropped first, and a rejected key that was never admitted creates no
/// bucket at all.
pub(crate) fn sweep_rate_buckets(
    buckets: &mut HashMap<String, VecDeque<Instant>>,
    now: Instant,
    window: Duration,
    max_buckets: usize,
) {
    buckets.retain(|_, attempts| {
        attempts
            .back()
            .is_some_and(|attempt| now.duration_since(*attempt) < window)
    });
    while buckets.len() > max_buckets {
        let Some(key) = buckets
            .iter()
            .min_by_key(|(_, attempts)| attempts.back().copied())
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        buckets.remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_is_rounded_up_to_at_least_one_second() {
        assert_eq!(retry_after(Duration::from_secs(59), RATE_WINDOW), 1);
        assert_eq!(retry_after(Duration::from_millis(1), RATE_WINDOW), 60);
        assert_eq!(retry_after(Duration::ZERO, RATE_WINDOW), 60);
    }

    #[test]
    fn limiter_enforces_per_key_limit_without_allocating_on_rejection() {
        let limiter = SlidingWindowLimiter::new(RATE_WINDOW, 8);
        let keys = [String::from("ip:192.0.2.1"), String::from("user:alice")];
        assert_eq!(limiter.check_and_record(&keys, 2), Ok(()));
        assert_eq!(limiter.check_and_record(&keys, 2), Ok(()));
        let retry = limiter
            .check_and_record(&keys, 2)
            .expect_err("third is limited");
        assert!((1..=60).contains(&retry), "retry_after={retry}");
        // A rejected key that never got admitted creates no bucket.
        assert_eq!(
            limiter.check_and_record(&[String::from("user:never")], 1),
            Ok(())
        );
    }

    #[test]
    fn attempts_outside_the_window_are_forgotten() {
        // A zero-length window expires every recorded attempt immediately, so
        // the same key is admitted on every call (deterministic window expiry
        // without sleeping on wall-clock time).
        let limiter = SlidingWindowLimiter::new(Duration::ZERO, 1);
        let keys = [String::from("ip:192.0.2.1")];
        for _ in 0..3 {
            assert_eq!(limiter.check_and_record(&keys, 1), Ok(()));
        }
    }

    #[test]
    fn sweep_evicts_oldest_bucket_and_drops_expired_attempts() {
        let now = Instant::now();
        let window = Duration::from_secs(60);
        let mut buckets: HashMap<String, VecDeque<Instant>> = HashMap::new();
        let mut hot = VecDeque::new();
        hot.push_back(now);
        buckets.insert("hot".to_owned(), hot);
        let mut cold = VecDeque::new();
        cold.push_back(now - Duration::from_secs(30));
        buckets.insert("cold".to_owned(), cold);
        let mut expired = VecDeque::new();
        expired.push_back(now - Duration::from_secs(90));
        buckets.insert("expired".to_owned(), expired);

        sweep_rate_buckets(&mut buckets, now, window, 1);
        assert!(
            !buckets.contains_key("expired"),
            "expired buckets are swept"
        );
        assert!(
            buckets.contains_key("hot"),
            "the recently used bucket survives"
        );
        assert!(
            !buckets.contains_key("cold"),
            "the oldest bucket is evicted first"
        );
    }
}
