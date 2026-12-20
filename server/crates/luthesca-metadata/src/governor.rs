//! Per-provider respectful rate-limiting governor.
//!
//! Enforces conservative pacing below every provider's published ceiling,
//! adapts proactively to `X-RateLimit-Remaining` / `X-RateLimit-Reset` headers,
//! and parks only the affected provider on `429`/`503` using `Retry-After` or
//! exponential backoff with jitter.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use rand::Rng;
use reqwest::header::HeaderMap;
use serde::Serialize;

use crate::error::{MetadataError, Result};
use crate::types::ProviderId;

/// Static conservative pacing limits for one provider.
#[derive(Debug, Clone, Copy)]
pub struct ProviderRateSpec {
    /// Minimum spacing between consecutive requests to this provider.
    pub min_spacing: Duration,
    /// Maximum requests allowed in any rolling 60-second window.
    pub max_per_min: usize,
    /// Base backoff duration when a 429/503 lacks a `Retry-After` header.
    pub base_backoff: Duration,
    /// Ceiling for exponential backoff.
    pub max_backoff: Duration,
}

impl ProviderRateSpec {
    /// Conservative built-in defaults well below each provider's published limit.
    #[must_use]
    pub const fn for_provider(id: ProviderId) -> Self {
        match id {
            // AniList nominal 90/min, frequently degraded to 30/min -> stay at 25/min.
            ProviderId::Anilist => Self {
                min_spacing: Duration::from_millis(2_400),
                max_per_min: 25,
                base_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(300),
            },
            // MangaDex global 5 req/s -> stay at ~3 req/s, 120/min.
            ProviderId::Mangadex => Self {
                min_spacing: Duration::from_millis(350),
                max_per_min: 120,
                base_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(300),
            },
            // MangaUpdates ~2 req/s -> stay at ~1.4 req/s, 60/min.
            ProviderId::Mangaupdates => Self {
                min_spacing: Duration::from_millis(700),
                max_per_min: 60,
                base_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(300),
            },
            // RanobeDB soft guideline <= 60/min -> stay at 45/min.
            ProviderId::Ranobedb => Self {
                min_spacing: Duration::from_millis(1_350),
                max_per_min: 45,
                base_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(300),
            },
            // Open Library ~3 req/s with identified UA -> stay at 2 req/s, 90/min.
            ProviderId::Openlibrary => Self {
                min_spacing: Duration::from_millis(500),
                max_per_min: 90,
                base_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(300),
            },
            // Hardcover 60 req/min burst 10 -> stay at 50/min, 1.2s spacing.
            ProviderId::Hardcover => Self {
                min_spacing: Duration::from_millis(1_200),
                max_per_min: 50,
                base_backoff: Duration::from_secs(30),
                max_backoff: Duration::from_secs(300),
            },
        }
    }
}

#[derive(Debug, Default)]
struct ProviderSlot {
    last_request: Option<Instant>,
    recent_window: VecDeque<Instant>,
    parked_until: Option<Instant>,
    consecutive_429s: u32,
    last_remaining: Option<u32>,
    last_error: Option<String>,
}

/// Live diagnostics for one provider exposed in the Admin HUD.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderGovernorDiag {
    pub provider: ProviderId,
    /// `"idle" | "pacing" | "parked"`
    pub state: &'static str,
    pub requests_last_min: usize,
    pub max_per_min: usize,
    pub min_spacing_ms: u64,
    pub parked_remaining_secs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_remaining: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Shared per-provider rate-limiting governor.
#[derive(Debug, Default)]
pub struct RateGovernor {
    slots: Mutex<HashMap<ProviderId, ProviderSlot>>,
}

impl RateGovernor {
    /// Creates a fresh governor with no parked providers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires permission to send one request to `provider`.
    ///
    /// * If the provider is currently parked (from a recent `429`/`503`), returns
    ///   [`MetadataError::RateLimited`] immediately when `wait_if_parked` is `false`,
    ///   so interactive searches fail fast and background workers can switch providers.
    /// * Otherwise sleeps politely for the minimum spacing / rolling-window slot.
    pub async fn acquire(&self, provider: ProviderId, wait_if_parked: bool) -> Result<()> {
        let spec = ProviderRateSpec::for_provider(provider);
        loop {
            let sleep_for = {
                let mut slots = self.slots.lock();
                let slot = slots.entry(provider).or_default();
                let now = Instant::now();
                prune_window(&mut slot.recent_window, now);

                if let Some(until) = slot.parked_until {
                    if now < until {
                        let remaining = until.duration_since(now);
                        if !wait_if_parked {
                            return Err(MetadataError::RateLimited {
                                provider: provider.as_str(),
                                retry_after_secs: remaining.as_secs().max(1),
                            });
                        }
                        Some(remaining)
                    } else {
                        slot.parked_until = None;
                        None
                    }
                } else {
                    None
                }
                .or_else(|| {
                    if slot.recent_window.len() >= spec.max_per_min {
                        let oldest = slot.recent_window.front().copied().unwrap_or(now);
                        let release = oldest + Duration::from_secs(60);
                        if release > now {
                            return Some(release.duration_since(now));
                        }
                    }
                    if let Some(last) = slot.last_request {
                        let next_ok = last + spec.min_spacing;
                        if next_ok > now {
                            return Some(next_ok.duration_since(now));
                        }
                    }
                    slot.last_request = Some(now);
                    slot.recent_window.push_back(now);
                    None
                })
            };

            match sleep_for {
                Some(delay) => tokio::time::sleep(delay).await,
                None => return Ok(()),
            }
        }
    }

    /// Updates dynamic rate-limit state after receiving a response from `provider`.
    pub fn observe_response(&self, provider: ProviderId, status: u16, headers: &HeaderMap) {
        let spec = ProviderRateSpec::for_provider(provider);
        let mut slots = self.slots.lock();
        let slot = slots.entry(provider).or_default();
        let now = Instant::now();

        let remaining = parse_u32_header(headers, "x-ratelimit-remaining");
        let reset_secs = parse_reset_delay_secs(headers);
        if remaining.is_some() {
            slot.last_remaining = remaining;
        }

        if status == 429 || status == 503 {
            slot.consecutive_429s = slot.consecutive_429s.saturating_add(1);
            let retry_after = parse_retry_after_secs(headers).or(reset_secs);
            let delay = match retry_after {
                Some(secs) => Duration::from_secs(secs.clamp(1, 600)),
                None => {
                    let shift = slot.consecutive_429s.saturating_sub(1).min(4);
                    let exp = spec.base_backoff.saturating_mul(1u32 << shift);
                    let capped = exp.min(spec.max_backoff);
                    let jitter_ms = rand::rng().random_range(0..=1_500);
                    capped + Duration::from_millis(jitter_ms)
                }
            };
            slot.parked_until = Some(now + delay);
            slot.last_error = Some(format!(
                "HTTP {status}; parked for {}s",
                delay.as_secs().max(1)
            ));
            tracing::warn!(
                provider = provider.as_str(),
                status,
                parked_secs = delay.as_secs(),
                "metadata provider rate-limited; parking provider"
            );
            return;
        }

        if (200..400).contains(&status) {
            slot.consecutive_429s = 0;
            slot.last_error = None;
            // Proactively pause before hitting 0 remaining (e.g. AniList degraded 30/min).
            if let Some(rem) = remaining
                && rem <= 2
            {
                let pause = Duration::from_secs(reset_secs.unwrap_or(10).clamp(2, 120));
                slot.parked_until = Some(now + pause);
                tracing::debug!(
                    provider = provider.as_str(),
                    remaining = rem,
                    pause_secs = pause.as_secs(),
                    "proactively pacing provider near rate-limit ceiling"
                );
            }
        }
    }

    /// Records a transport or parse failure for diagnostics without parking.
    pub fn record_error(&self, provider: ProviderId, message: impl Into<String>) {
        let mut slots = self.slots.lock();
        let slot = slots.entry(provider).or_default();
        slot.last_error = Some(message.into());
    }

    /// Returns whether `provider` is currently parked.
    #[must_use]
    pub fn is_parked(&self, provider: ProviderId) -> bool {
        let slots = self.slots.lock();
        slots
            .get(&provider)
            .and_then(|s| s.parked_until)
            .is_some_and(|until| Instant::now() < until)
    }

    /// Snapshot of all Wave-1 providers for Admin diagnostics.
    #[must_use]
    pub fn diagnostics(&self) -> Vec<ProviderGovernorDiag> {
        let mut slots = self.slots.lock();
        let now = Instant::now();
        ProviderId::ALL
            .iter()
            .map(|&provider| {
                let spec = ProviderRateSpec::for_provider(provider);
                let slot = slots.entry(provider).or_default();
                prune_window(&mut slot.recent_window, now);
                let parked_remaining_secs = slot
                    .parked_until
                    .and_then(|u| u.checked_duration_since(now))
                    .map_or(0, |d| d.as_secs().max(1));
                let state = if parked_remaining_secs > 0 {
                    "parked"
                } else if !slot.recent_window.is_empty() {
                    "pacing"
                } else {
                    "idle"
                };
                ProviderGovernorDiag {
                    provider,
                    state,
                    requests_last_min: slot.recent_window.len(),
                    max_per_min: spec.max_per_min,
                    min_spacing_ms: u64::try_from(spec.min_spacing.as_millis()).unwrap_or(u64::MAX),
                    parked_remaining_secs,
                    last_remaining: slot.last_remaining,
                    last_error: slot.last_error.clone(),
                }
            })
            .collect()
    }
}

fn prune_window(window: &mut VecDeque<Instant>, now: Instant) {
    let cutoff = Duration::from_secs(60);
    while let Some(front) = window.front().copied() {
        if now.duration_since(front) >= cutoff {
            window.pop_front();
        } else {
            break;
        }
    }
}

fn parse_u32_header(headers: &HeaderMap, name: &str) -> Option<u32> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u32>().ok())
}

fn parse_retry_after_secs(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_reset_delay_secs(headers: &HeaderMap) -> Option<u64> {
    let raw = headers
        .get("x-ratelimit-reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())?;
    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if raw > now_epoch {
        Some(raw - now_epoch)
    } else if raw <= 3_600 {
        Some(raw)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[tokio::test]
    async fn parks_provider_on_429_and_reports_diag() {
        let gov = RateGovernor::new();
        gov.acquire(ProviderId::Anilist, false)
            .await
            .expect("first acquire");

        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("45"));
        gov.observe_response(ProviderId::Anilist, 429, &headers);

        assert!(gov.is_parked(ProviderId::Anilist));
        assert!(!gov.is_parked(ProviderId::Mangadex));

        let err = gov
            .acquire(ProviderId::Anilist, false)
            .await
            .expect_err("parked provider fails fast");
        assert!(matches!(
            err,
            MetadataError::RateLimited {
                provider: "anilist",
                ..
            }
        ));

        let diag = gov.diagnostics();
        let al = diag
            .iter()
            .find(|d| d.provider == ProviderId::Anilist)
            .expect("anilist diag");
        assert_eq!(al.state, "parked");
        assert!(al.parked_remaining_secs >= 40);
    }

    #[test]
    fn proactive_pacing_when_remaining_low() {
        let gov = RateGovernor::new();
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("1"));
        headers.insert("x-ratelimit-reset", HeaderValue::from_static("12"));
        gov.observe_response(ProviderId::Anilist, 200, &headers);
        assert!(gov.is_parked(ProviderId::Anilist));
    }
}
