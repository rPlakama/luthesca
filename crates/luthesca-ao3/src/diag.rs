//! Structured, redacted HTTP failure diagnostics and SQLite ring buffer.
//!
//! Cookies, CSRF tokens, passwords, and response bodies never enter this module.

use std::fmt;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::consts::HTTP_ERROR_LOG_RETENTION;
use crate::error::{Ao3Error, Result};
use crate::solver::SolverDiagnostics;
use crate::time::{format_rfc3339, now_secs};

/// Combined AO3 diagnostics snapshot (recent HTTP errors + FlareSolverr status/budget).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ao3Diagnostics {
    pub recent_errors: Vec<HttpErrorEvent>,
    pub solver: SolverDiagnostics,
}

const MAX_PATH_CHARS: usize = 200;
const MAX_MESSAGE_CHARS: usize = 300;
const MAX_QUERY_VALUE_CHARS: usize = 48;
const SAFE_QUERY_KEYS: [&str; 3] = ["view_full_work", "chapter", "page"];
const SECRET_KEYS: [&str; 8] = [
    "_otwarchive_session",
    "user_credentials",
    "authenticity_token",
    "password",
    "cookie",
    "set-cookie",
    "cf_clearance",
    "__cf_bm",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpDirection {
    Upstream,
    Inbound,
}

impl HttpDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upstream => "upstream",
            Self::Inbound => "inbound",
        }
    }
}

impl fmt::Display for HttpDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One redacted HTTP diagnostic event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpErrorEvent {
    pub direction: HttpDirection,
    pub method: String,
    pub path: String,
    pub status: Option<u16>,
    pub error_kind: String,
    pub message: String,
    pub latency_ms: Option<u64>,
    pub retry_after: Option<u64>,
    pub location_path: Option<String>,
    pub server_header: Option<String>,
    pub cf_ray: Option<String>,
    pub content_type: Option<String>,
    pub created_at: i64,
}

impl HttpErrorEvent {
    pub fn new(
        direction: HttpDirection,
        method: impl Into<String>,
        path: impl Into<String>,
        error_kind: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        let path: String = path.into();
        let message: String = message.into();
        Self {
            direction,
            method: method.into(),
            path: sanitize_path(&path),
            status: None,
            error_kind: error_kind.into(),
            message: redact_message(&message),
            latency_ms: None,
            retry_after: None,
            location_path: None,
            server_header: None,
            cf_ray: None,
            content_type: None,
            created_at: now_secs(),
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_latency(mut self, latency_ms: u64) -> Self {
        self.latency_ms = Some(latency_ms);
        self
    }

    pub fn with_retry_after(mut self, seconds: u64) -> Self {
        self.retry_after = Some(seconds);
        self
    }

    pub fn with_location(mut self, location: Option<&str>) -> Self {
        self.location_path = sanitize_location(location);
        self
    }

    pub fn with_headers(
        mut self,
        server: Option<String>,
        cf_ray: Option<String>,
        content_type: Option<String>,
    ) -> Self {
        self.server_header = server.map(|v| safe_header(&v));
        self.cf_ray = cf_ray.map(|v| safe_header(&v));
        self.content_type = content_type.map(|v| safe_header(&v));
        self
    }
}

/// Persists an `HttpErrorEvent` to `ao3_http_errors` and prunes the ring to
/// `HTTP_ERROR_LOG_RETENTION` rows.
pub async fn record_http_error(pool: &SqlitePool, event: &HttpErrorEvent) -> Result<()> {
    sqlx::query(
        "INSERT INTO ao3_http_errors \
         (direction, method, path, status, error_kind, message, latency_ms, retry_after, \
          location_path, server_header, cf_ray, content_type, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(event.direction.as_str())
    .bind(&event.method)
    .bind(&event.path)
    .bind(event.status.map(i64::from))
    .bind(&event.error_kind)
    .bind(&event.message)
    .bind(event.latency_ms.and_then(|v| i64::try_from(v).ok()))
    .bind(event.retry_after.and_then(|v| i64::try_from(v).ok()))
    .bind(&event.location_path)
    .bind(&event.server_header)
    .bind(&event.cf_ray)
    .bind(&event.content_type)
    .bind(event.created_at)
    .execute(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("insert ao3_http_errors: {e}")))?;

    sqlx::query(
        "DELETE FROM ao3_http_errors \
         WHERE id NOT IN (SELECT id FROM ao3_http_errors ORDER BY id DESC LIMIT ?)",
    )
    .bind(HTTP_ERROR_LOG_RETENTION)
    .execute(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("prune ao3_http_errors: {e}")))?;
    Ok(())
}

/// Fetches the most recent `limit` rows from `ao3_http_errors`.
pub async fn list_http_errors(pool: &SqlitePool, limit: i64) -> Result<Vec<HttpErrorEvent>> {
    #[allow(
        clippy::type_complexity,
        reason = "SQLite tuple projection for diagnostics"
    )]
    let rows: Vec<(
        String,
        String,
        String,
        Option<i64>,
        String,
        String,
        Option<i64>,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
    )> = sqlx::query_as(
        "SELECT direction, method, path, status, error_kind, message, latency_ms, retry_after, \
                location_path, server_header, cf_ray, content_type, created_at \
         FROM ao3_http_errors ORDER BY id DESC LIMIT ?",
    )
    .bind(limit.clamp(1, HTTP_ERROR_LOG_RETENTION))
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("list ao3_http_errors: {e}")))?;

    Ok(rows
        .into_iter()
        .map(
            |(
                direction,
                method,
                path,
                status,
                error_kind,
                message,
                latency_ms,
                retry_after,
                location_path,
                server_header,
                cf_ray,
                content_type,
                created_at,
            )| HttpErrorEvent {
                direction: if direction == "inbound" {
                    HttpDirection::Inbound
                } else {
                    HttpDirection::Upstream
                },
                method,
                path,
                status: status.and_then(|s| u16::try_from(s).ok()),
                error_kind,
                message,
                latency_ms: latency_ms.and_then(|v| u64::try_from(v).ok()),
                retry_after: retry_after.and_then(|v| u64::try_from(v).ok()),
                location_path,
                server_header,
                cf_ray,
                content_type,
                created_at,
            },
        )
        .collect())
}

pub fn format_line(event: &HttpErrorEvent) -> String {
    let status = event
        .status
        .map_or_else(|| "none".to_string(), |s| s.to_string());
    let mut line = format!(
        "{} level=ERROR component=ao3_http direction={} method={} path={:?} status={status} kind={}",
        format_rfc3339(event.created_at),
        event.direction.as_str(),
        event.method,
        event.path,
        event.error_kind,
    );
    if let Some(latency_ms) = event.latency_ms {
        line.push_str(&format!(" latency_ms={latency_ms}"));
    }
    if let Some(retry_after) = event.retry_after {
        line.push_str(&format!(" retry_after={retry_after}"));
    }
    if let Some(location_path) = &event.location_path {
        line.push_str(&format!(" location_path={location_path:?}"));
    }
    line.push_str(&format!(" msg={:?}", event.message));
    line
}

pub fn sanitize_path(raw: &str) -> String {
    let without_origin = strip_origin(raw);
    let (path, query) = match without_origin.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (without_origin, None),
    };
    let path = clean_path(path, MAX_PATH_CHARS);
    let mut out = if path.is_empty() {
        "/".to_string()
    } else {
        path
    };
    let kept = keep_safe_query(query);
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept);
    }
    out
}

pub fn sanitize_location(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let without_origin = strip_origin(raw);
    let path = without_origin.split(['?', '#']).next().unwrap_or_default();
    let cleaned = clean_path(path, MAX_PATH_CHARS);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Sanitizes a redirect `Location` for error diagnostics, preserving the target
/// host (without credentials) and path while stripping query strings, fragments,
/// and control characters.
pub fn sanitize_redirect_target(raw: &str) -> String {
    let cleaned_raw: String = raw.trim().chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned_raw.trim();
    if trimmed.is_empty() {
        return "/".to_string();
    }
    if let Some(after_slashes) = trimmed
        .strip_prefix("//")
        .or_else(|| trimmed.strip_prefix("/\\"))
        .or_else(|| trimmed.strip_prefix("\\\\"))
        .or_else(|| trimmed.strip_prefix("\\/"))
    {
        let (authority, tail) = split_authority_tail(after_slashes);
        let host = strip_userinfo(authority);
        let path = clean_redirect_path(tail);
        return truncate_chars(&format!("//{host}{path}"), MAX_PATH_CHARS);
    }
    if let Some(idx) = trimmed.find("://") {
        let scheme = &trimmed[..idx];
        let looks_like_scheme = !scheme.is_empty()
            && scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
        if looks_like_scheme {
            let after_scheme = &trimmed[idx + 3..];
            let (authority, tail) = split_authority_tail(after_scheme);
            let host = strip_userinfo(authority);
            let path = clean_redirect_path(tail);
            return truncate_chars(
                &format!("{}://{host}{path}", scheme.to_ascii_lowercase()),
                MAX_PATH_CHARS,
            );
        }
    }
    let path = trimmed.split(['?', '#']).next().unwrap_or_default();
    let cleaned = clean_path(path, MAX_PATH_CHARS);
    if cleaned.is_empty() {
        "/".to_string()
    } else {
        cleaned
    }
}

fn split_authority_tail(rest: &str) -> (&str, &str) {
    match rest.find(['/', '\\', '?', '#']) {
        Some(pos) => (&rest[..pos], &rest[pos..]),
        None => (rest, ""),
    }
}

fn strip_userinfo(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

fn clean_redirect_path(tail: &str) -> String {
    let path = tail.split(['?', '#']).next().unwrap_or("");
    if path.is_empty() {
        "/".to_string()
    } else {
        path.replace('\\', "/")
    }
}

pub fn redact_message(message: &str) -> String {
    let mut text = String::with_capacity(message.len());
    for ch in message.chars() {
        if ch.is_control() {
            text.push(' ');
        } else {
            text.push(ch);
        }
    }
    for key in SECRET_KEYS {
        text = redact_key(&text, key);
    }
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&collapsed, MAX_MESSAGE_CHARS)
}

fn strip_origin(raw: &str) -> &str {
    let Some(idx) = raw.find("://") else {
        return raw;
    };
    let scheme = &raw[..idx];
    let looks_like_scheme = !scheme.is_empty()
        && scheme
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
    if !looks_like_scheme {
        return raw;
    }
    let rest = &raw[idx + 3..];
    rest.find('/').map_or("/", |path| &rest[path..])
}

fn clean_path(raw: &str, max_chars: usize) -> String {
    let filtered: String = raw.chars().filter(|ch| !ch.is_control()).collect();
    truncate_chars(&filtered, max_chars)
}

fn keep_safe_query(query: Option<&str>) -> String {
    let Some(query) = query else {
        return String::new();
    };
    let mut kept = Vec::new();
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if !SAFE_QUERY_KEYS.contains(&key) {
            continue;
        }
        kept.push(format!(
            "{}={}",
            clean_path(key, 32),
            clean_path(value, MAX_QUERY_VALUE_CHARS)
        ));
    }
    kept.join("&")
}

fn redact_key(text: &str, key: &str) -> String {
    let delimiter = |ch: char| {
        matches!(
            ch,
            '&' | ';' | ',' | ' ' | '\t' | '\n' | '\r' | '"' | '\'' | '<' | '>'
        )
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(key) {
        out.push_str(&rest[..pos]);
        let after_key = rest[pos + key.len()..].trim_start_matches(['"', '\'', ' ']);
        if let Some(after_eq) = after_key.strip_prefix('=') {
            out.push_str("[redacted]");
            let value = after_eq.trim_start_matches(['"', '\'', ' ']);
            rest = &value[value.find(delimiter).unwrap_or(value.len())..];
        } else {
            out.push_str(key);
            rest = after_key;
        }
    }
    out.push_str(rest);
    out
}

fn safe_header(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect();
    cleaned.trim().to_string()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_and_sanitizes_paths() {
        assert_eq!(
            sanitize_path(
                "https://archiveofourown.org/works/12?view_full_work=true&authenticity_token=abc"
            ),
            "/works/12?view_full_work=true"
        );
        let cleaned = redact_message("failed _otwarchive_session=secret123; password=hunter2");
        assert!(!cleaned.contains("secret123"));
        assert!(!cleaned.contains("hunter2"));
        assert!(cleaned.contains("[redacted]"));
        assert_eq!(
            sanitize_redirect_target("https://user:pass@evil.example/users/login?secret=1#top"),
            "https://evil.example/users/login"
        );
        assert_eq!(
            sanitize_redirect_target("//user:pass@evil.example/users/login?secret=1"),
            "//evil.example/users/login"
        );
        assert_eq!(
            sanitize_redirect_target("https://archiveofourown.org@evil.example/login"),
            "https://evil.example/login"
        );
        assert_eq!(
            sanitize_redirect_target("https://evil.example"),
            "https://evil.example/"
        );
        assert_eq!(
            sanitize_redirect_target("/users/login?secret=1"),
            "/users/login"
        );
        assert_eq!(
            sanitize_redirect_target("/\\user:secret@evil.example/steal?token=1"),
            "//evil.example/steal"
        );
        assert_eq!(
            sanitize_redirect_target("https://user:secret@evil.example\\steal?token=1"),
            "https://evil.example/steal"
        );
        assert_eq!(
            sanitize_redirect_target("https://evil.example\\path@secret?foo=1"),
            "https://evil.example/path@secret"
        );
    }
}
