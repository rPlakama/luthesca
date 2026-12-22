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
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)?;
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs);
    }
    parse_http_date_secs(raw)
}

/// Converts an RFC 9110 HTTP-date `Retry-After` value into a delay in seconds.
fn parse_http_date_secs(raw: &str) -> Option<u64> {
    let target = parse_http_date(raw)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(target.saturating_sub(now))
}

/// Parses the three RFC 9110 HTTP-date forms into Unix seconds:
/// IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`), obsolete RFC 850
/// (`Sunday, 06-Nov-94 08:49:37 GMT`), and asctime (`Sun Nov  6 08:49:37 1994`).
fn parse_http_date(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    if let Some((weekday, rest)) = raw.split_once(',') {
        if weekday.is_empty() || !weekday.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        let parts: Vec<&str> = rest.split_whitespace().collect();
        match parts.as_slice() {
            [day, month, year, time, zone] if zone.eq_ignore_ascii_case("GMT") => {
                return unix_from_parts(
                    day.parse::<u32>().ok()?,
                    month_from_abbrev(month)?,
                    year.parse::<i32>().ok()?,
                    time,
                );
            }
            [date, time, zone] if zone.eq_ignore_ascii_case("GMT") => {
                let mut pieces = date.split('-');
                let day = pieces.next()?.parse::<u32>().ok()?;
                let month = month_from_abbrev(pieces.next()?)?;
                let short_year = pieces.next()?.parse::<u32>().ok()?;
                if pieces.next().is_some() {
                    return None;
                }
                // RFC 9110: two-digit years more than 50 years in the future
                // are interpreted as the past century.
                let year = if short_year >= 70 {
                    1900 + i32::try_from(short_year).ok()?
                } else {
                    2000 + i32::try_from(short_year).ok()?
                };
                return unix_from_parts(day, month, year, time);
            }
            _ => return None,
        }
    }
    let parts: Vec<&str> = raw.split_whitespace().collect();
    let [weekday, month, day, time, year] = parts.as_slice() else {
        return None;
    };
    if weekday.is_empty() || !weekday.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    unix_from_parts(
        day.parse::<u32>().ok()?,
        month_from_abbrev(month)?,
        year.parse::<i32>().ok()?,
        time,
    )
}

fn month_from_abbrev(raw: &str) -> Option<u32> {
    match raw.to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn unix_from_parts(day: u32, month: u32, year: i32, time: &str) -> Option<u64> {
    let mut hms = time.split(':');
    let hour = hms.next()?.parse::<u32>().ok()?;
    let minute = hms.next()?.parse::<u32>().ok()?;
    let second = hms.next()?.parse::<u32>().ok()?;
    if hms.next().is_some() || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(i64::from(year), month, day);
    let secs = days.checked_mul(86_400)?
        + i64::from(hour) * 3_600
        + i64::from(minute) * 60
        + i64::from(second.min(59));
    u64::try_from(secs).ok()
}

/// Days since 1970-01-01 for a proleptic Gregorian civil date.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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

    #[test]
    fn parses_all_three_http_date_retry_after_forms() {
        // 1994-11-06T08:49:37Z
        let expected = 784_111_777;
        for raw in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            assert_eq!(parse_http_date(raw), Some(expected), "{raw}");
        }
        assert_eq!(
            parse_http_date_secs("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(0),
            "past deadlines clamp to zero seconds"
        );
        for invalid in [
            "not a date",
            "Sun, 99 Nov 1994 08:49:37 GMT",
            "Sun, 06 Foo 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 25:00:00 GMT",
            "Sun, 06 Nov 1994 08:49:37 UTC",
            "Sun, 06 Nov 1994",
            "",
        ] {
            assert_eq!(parse_http_date(invalid), None, "{invalid}");
        }
        // The delay-seconds form still wins when numeric.
        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, HeaderValue::from_static("45"));
        assert_eq!(parse_retry_after_secs(&headers), Some(45));
    }

    #[tokio::test]
    async fn retry_after_http_date_parks_provider_until_the_deadline() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("unix epoch")
            .as_secs();
        let target = now + 120;
        let header = format_http_date(target);
        let gov = RateGovernor::new();
        gov.acquire(ProviderId::Anilist, false)
            .await
            .expect("first acquire");
        let mut headers = HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            HeaderValue::from_str(&header).expect("header value"),
        );
        gov.observe_response(ProviderId::Anilist, 429, &headers);
        assert!(gov.is_parked(ProviderId::Anilist));
        let diag = gov.diagnostics();
        let anilist = diag
            .iter()
            .find(|entry| entry.provider == ProviderId::Anilist)
            .expect("anilist diag");
        assert!(
            (100..=120).contains(&anilist.parked_remaining_secs),
            "parked for {}s",
            anilist.parked_remaining_secs
        );
        assert!(
            anilist
                .last_error
                .as_deref()
                .is_some_and(|message| message.contains("HTTP 429")),
            "{:?}",
            anilist.last_error
        );
    }

    /// Formats a Unix timestamp as an IMF-fixdate (test helper for future dates).
    fn format_http_date(unix: u64) -> String {
        let days = (unix / 86_400) as i64;
        let rem = unix % 86_400;
        let (year, month, day) = civil_from_days(days);
        let months = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let month_name = months
            .get(usize::try_from(month.saturating_sub(1)).unwrap_or(0))
            .copied()
            .unwrap_or("Jan");
        format!(
            "Sun, {day:02} {month_name} {year:04} {:02}:{:02}:{:02} GMT",
            rem / 3_600,
            (rem % 3_600) / 60,
            rem % 60
        )
    }

    fn civil_from_days(days: i64) -> (i64, u32, u32) {
        let z = days + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let year = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        (
            if month <= 2 { year + 1 } else { year },
            u32::try_from(month).unwrap_or(1),
            u32::try_from(day).unwrap_or(1),
        )
    }
}
