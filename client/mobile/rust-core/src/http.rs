use std::sync::RwLock;
use std::time::Duration;

use reqwest::header::{HeaderMap, AUTHORIZATION, ETAG, IF_NONE_MATCH, RETRY_AFTER};
use reqwest::{Client, StatusCode};
use thiserror::Error;

use crate::cache::{now_unix_secs, CacheDb, CacheError, CacheScope};
use crate::fingerprint::account_fingerprint;

/// Upper bound for one `429 Retry-After` backoff inside the native client. A bounded
/// single retry keeps interactive reads snappy while still smoothing over bursts.
const MAX_RETRY_WAIT_SECS: u64 = 10;
/// Default retry delay when a `429` response has no usable `Retry-After` header.
const DEFAULT_RETRY_WAIT_SECS: u64 = 2;

#[derive(Debug, Error)]
pub enum HttpError {
    #[error("not configured: missing server URL")]
    NotConfigured,
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("http status {status}")]
    Status {
        status: u16,
        body: String,
        retry_after_secs: Option<u64>,
    },
    #[error("cache error: {0}")]
    Cache(#[from] CacheError),
}

/// Result of a cached JSON fetch, including enough status to let the JNI layer
/// distinguish fresh content, offline-stale content, and hard HTTP failures.
#[derive(Debug, Clone)]
pub struct FetchOutcome {
    pub body: String,
    pub etag: Option<String>,
    /// HTTP status of the network exchange (`0` when the network was unreachable and a
    /// stale cached body was served; `200` for fresh cache / `304` revalidation hits).
    pub http_status: u16,
    /// True when `body` came from a stale cache entry (offline fallback or a 5xx/429
    /// response with a cached copy available).
    pub is_stale: bool,
}

#[derive(Default, Clone)]
struct AuthConfig {
    base_url: String,
    api_key: String,
    account_fingerprint: String,
}

impl AuthConfig {
    fn scope(&self) -> CacheScope {
        CacheScope {
            server_origin: self.base_url.clone(),
            account_fingerprint: self.account_fingerprint.clone(),
        }
    }
}

pub struct NativeHttpClient {
    client: Client,
    auth: RwLock<AuthConfig>,
}

impl NativeHttpClient {
    pub fn new() -> Result<Self, HttpError> {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(8)
            .gzip(true)
            .brotli(true)
            .user_agent("LuthescaMobile/0.2 (Android; Rust)")
            .build()?;
        Ok(Self {
            client,
            auth: RwLock::new(AuthConfig::default()),
        })
    }

    pub fn update_auth(&self, base_url: &str, api_key: &str) {
        if let Ok(mut cfg) = self.auth.write() {
            let trimmed_key = api_key.trim();
            cfg.base_url = base_url.trim().trim_end_matches('/').to_string();
            cfg.api_key = trimmed_key.to_string();
            cfg.account_fingerprint = account_fingerprint(trimmed_key);
        }
    }

    pub fn base_url(&self) -> String {
        self.auth
            .read()
            .map(|g| g.base_url.clone())
            .unwrap_or_default()
    }

    /// Current `(server_origin, account_fingerprint)` partition used to scope cache rows.
    pub fn cache_scope(&self) -> CacheScope {
        self.auth
            .read()
            .map(|g| g.scope())
            .unwrap_or_else(|_| CacheScope {
                server_origin: String::new(),
                account_fingerprint: "anonymous".to_string(),
            })
    }

    /// Fetches JSON from `path` using the systematic SQLite cache with TTL + ETag
    /// `If-None-Match` revalidation (`304 Not Modified`), a bounded `429 Retry-After`
    /// retry, and stale-cache fallback for unreachable networks or transient 5xx/429
    /// responses. Authentication failures (`401`/`403`) and `404` never serve stale data.
    pub async fn fetch_cached_json(
        &self,
        db: &CacheDb,
        path: &str,
        category: &str,
        ttl_secs: i64,
        force_refresh: bool,
    ) -> Result<FetchOutcome, HttpError> {
        let cfg = self.auth.read().map(|g| g.clone()).unwrap_or_default();
        if cfg.base_url.is_empty() {
            return Err(HttpError::NotConfigured);
        }

        let normalized_path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        // Account-scoped cache key: `origin|account_fingerprint|path`.
        let cache_key = format!(
            "{}|{}|{}",
            cfg.base_url, cfg.account_fingerprint, normalized_path
        );
        let cached = db.get_http(&cache_key)?;
        let now = now_unix_secs();

        if !force_refresh {
            if let Some(ref entry) = cached {
                if entry.is_fresh(now) {
                    return Ok(FetchOutcome {
                        body: entry.body.clone(),
                        etag: entry.etag.clone(),
                        http_status: 200,
                        is_stale: false,
                    });
                }
            }
        }

        let url = format!("{}{}", cfg.base_url, normalized_path);
        let mut attempt: u32 = 0;
        loop {
            let mut req = self.client.get(&url);
            if !cfg.api_key.is_empty() {
                req = req.header(AUTHORIZATION, format!("Bearer {}", cfg.api_key));
            }
            if let Some(ref etag) = cached.as_ref().and_then(|e| e.etag.clone()) {
                req = req.header(IF_NONE_MATCH, etag);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status == StatusCode::TOO_MANY_REQUESTS && attempt == 0 {
                        let retry_after = resp
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|value| value.to_str().ok())
                            .and_then(|raw| parse_retry_after(raw, now_unix_secs()));
                        // Drain/close the body before sleeping so the connection is reusable.
                        let _ = resp.bytes().await;
                        let wait_secs = retry_after
                            .unwrap_or(DEFAULT_RETRY_WAIT_SECS)
                            .min(MAX_RETRY_WAIT_SECS);
                        if wait_secs > 0 {
                            tokio::time::sleep(Duration::from_secs(wait_secs)).await;
                        }
                        attempt += 1;
                        continue;
                    }

                    if status == StatusCode::NOT_MODIFIED {
                        if let Some(entry) = cached {
                            let _ = db.touch_http(&cache_key, ttl_secs);
                            return Ok(FetchOutcome {
                                body: entry.body,
                                etag: entry.etag,
                                http_status: 200,
                                is_stale: false,
                            });
                        }
                    }

                    let retry_after_secs = if status == StatusCode::TOO_MANY_REQUESTS {
                        resp.headers()
                            .get(RETRY_AFTER)
                            .and_then(|value| value.to_str().ok())
                            .and_then(|raw| parse_retry_after(raw, now_unix_secs()))
                    } else {
                        None
                    };
                    let etag = resp
                        .headers()
                        .get(ETAG)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let body = resp.text().await?;
                    if !status.is_success() {
                        // Transient 5xx/429 may serve a stale cached copy; permanent
                        // statuses (401/403/404/…) must never mask the failure.
                        let transient =
                            status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS;
                        if transient {
                            if let Some(entry) = cached {
                                return Ok(FetchOutcome {
                                    body: entry.body,
                                    etag: entry.etag,
                                    http_status: status.as_u16(),
                                    is_stale: true,
                                });
                            }
                        }
                        return Err(HttpError::Status {
                            status: status.as_u16(),
                            body,
                            retry_after_secs,
                        });
                    }
                    let _ = db.put_http(&cache_key, category, &body, etag.as_deref(), ttl_secs);
                    return Ok(FetchOutcome {
                        body,
                        etag,
                        http_status: status.as_u16(),
                        is_stale: false,
                    });
                }
                Err(net_err) => {
                    // Offline graceful fallback: serve stale cache if available
                    if let Some(entry) = cached {
                        return Ok(FetchOutcome {
                            body: entry.body,
                            etag: entry.etag,
                            http_status: 0,
                            is_stale: true,
                        });
                    }
                    return Err(HttpError::Network(net_err));
                }
            }
        }
    }
}

/// Parses an HTTP `Retry-After` value into a bounded delay in seconds.
///
/// Supports both RFC 9110 forms: delta-seconds (`Retry-After: 5`) and HTTP-date
/// (`Retry-After: Sun, 06 Nov 1994 08:49:37 GMT`, plus the obsolete RFC 850 and
/// asctime forms). Returns `None` when the value cannot be parsed.
#[must_use]
pub fn parse_retry_after(raw: &str, now_unix_secs: i64) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<i64>() {
        return Some(secs.max(0) as u64);
    }
    let target = parse_http_date(trimmed)?;
    Some((target - now_unix_secs).max(0) as u64)
}

/// Parses an RFC 9110 HTTP-date into Unix seconds (UTC).
#[must_use]
pub fn parse_http_date(raw: &str) -> Option<i64> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    // IMF-fixdate: `Sun, 06 Nov 1994 08:49:37 GMT`
    if tokens.len() == 6 && tokens[5].eq_ignore_ascii_case("GMT") {
        let day = tokens[1].parse::<u32>().ok()?;
        let month = month_number(tokens[2])?;
        let year = tokens[3].parse::<i64>().ok()?;
        let (hour, minute, second) = parse_clock(tokens[4])?;
        return Some(civil_to_unix(year, month, day, hour, minute, second));
    }
    // asctime: `Sun Nov  6 08:49:37 1994`
    if tokens.len() == 5 && tokens[0].ends_with(|c: char| c.is_ascii_alphabetic()) {
        let month = month_number(tokens[1])?;
        let day = tokens[2].parse::<u32>().ok()?;
        let (hour, minute, second) = parse_clock(tokens[3])?;
        let year = tokens[4].parse::<i64>().ok()?;
        return Some(civil_to_unix(year, month, day, hour, minute, second));
    }
    // RFC 850: `Sunday, 06-Nov-94 08:49:37 GMT`
    if tokens.len() == 4 && tokens[3].eq_ignore_ascii_case("GMT") {
        let date_parts: Vec<&str> = tokens[1].split('-').collect();
        if date_parts.len() == 3 {
            let day = date_parts[0].parse::<u32>().ok()?;
            let month = month_number(date_parts[1])?;
            let raw_year = date_parts[2].parse::<i64>().ok()?;
            let year = if raw_year < 100 {
                if raw_year < 70 {
                    2000 + raw_year
                } else {
                    1900 + raw_year
                }
            } else {
                raw_year
            };
            let (hour, minute, second) = parse_clock(tokens[2])?;
            return Some(civil_to_unix(year, month, day, hour, minute, second));
        }
    }
    None
}

fn parse_clock(raw: &str) -> Option<(i64, i64, i64)> {
    let mut parts = raw.split(':');
    let hour = parts.next()?.parse::<i64>().ok()?;
    let minute = parts.next()?.parse::<i64>().ok()?;
    let second = parts.next()?.parse::<i64>().ok()?;
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some((hour, minute, second))
}

fn month_number(raw: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    MONTHS
        .iter()
        .position(|month| month.eq_ignore_ascii_case(raw))
        .map(|idx| idx as u32 + 1)
}

/// Converts a UTC civil date/time into Unix seconds (Howard Hinnant's days-from-civil).
fn civil_to_unix(year: i64, month: u32, day: u32, hour: i64, minute: i64, second: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + hour * 3_600 + minute * 60 + second
}

/// Extracts a `Retry-After` delay from response headers.
#[must_use]
pub fn retry_after_from_headers(headers: &HeaderMap, now_unix_secs: i64) -> Option<u64> {
    headers
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| parse_retry_after(raw, now_unix_secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_delta_seconds_retry_after() {
        assert_eq!(parse_retry_after("5", 100), Some(5));
        assert_eq!(parse_retry_after(" 0 ", 100), Some(0));
        assert_eq!(parse_retry_after("-3", 100), Some(0));
        assert_eq!(parse_retry_after("", 100), None);
        assert_eq!(parse_retry_after("soon", 100), None);
    }

    #[test]
    fn parses_imf_fixdate_retry_after() {
        // Sun, 06 Nov 1994 08:49:37 GMT == 784111777
        assert_eq!(
            parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777)
        );
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_770),
            Some(7)
        );
        // Date in the past clamps to zero rather than underflowing.
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_800),
            Some(0)
        );
    }

    #[test]
    fn parses_obsolete_http_date_forms() {
        assert_eq!(
            parse_http_date("Sun Nov  6 08:49:37 1994"),
            Some(784_111_777)
        );
        assert_eq!(
            parse_http_date("Sunday, 06-Nov-94 08:49:37 GMT"),
            Some(784_111_777)
        );
        assert_eq!(parse_http_date("not a date"), None);
    }
}
