//! Browser-boundary middleware for the T2.2 auth surface (S6, threats T6/T8).
//!
//! This module implements the pieces that must see the raw HTTP request before
//! a handler runs:
//!
//! * [`guard_mutations`] — the CSRF/Origin guard for every state-changing
//!   route. It enforces the `ao3instance` reference behaviour
//!   (`references/ao3instance/src/server/mod.rs`, S6):
//!   - a present `Sec-Fetch-Site` header must be `same-origin` or `none`;
//!   - a present `Origin` header must match either the configured
//!     `server.base_url` origin or the request `Host` authority;
//!   - when the request carries a valid session cookie, the per-session CSRF
//!     token must equal (constant-time) the secret stored AES-256-GCM-encrypted
//!     in the session row. The token travels in the `X-Luthesca-CSRF` header,
//!     or — only for `navigator.sendBeacon`/form progress writes, which cannot
//!     set custom headers — in the `?csrf_token=<hex>` query parameter. The
//!     query fallback is accepted exclusively on the progress endpoints
//!     (`/api/v1/progress/{work_id}` and `/api/v1/ao3/works/{id}/progress`), so
//!     no other mutation can carry its CSRF token in a URL.
//!   - `POST /api/v1/auth/login` is exempt from the cookie-bearing CSRF check
//!     (it still passes the Origin / `Sec-Fetch-Site` guard): a browser may
//!     legitimately sign in while holding a still-valid session cookie from an
//!     older tab or another account, and that tab has no CSRF token for it.
//!
//!   Requests without browser fetch metadata are non-browser clients (the
//!   reference allows them) but still cannot mutate another account's session:
//!   a cookie-bearing request always needs the CSRF token. Rejections are
//!   [`ApiError::CrossOriginBlocked`]/[`ApiError::CsrfRejected`], never a
//!   silent pass.
//! * [`LoginRateLimiter`] — the per-IP *and* per-username sliding-window
//!   limiter honouring `security.login_rate_limit_per_min` (threat T8).
//! * Session cookie helpers (`HttpOnly; SameSite=Lax; Secure`, S6) and the
//!   [`ClientIp`] extractor (peer address, or `X-Forwarded-For` only when
//!   `server.trust_proxy` is enabled).
//!
//! No secret is ever logged here: rejections log at most the stable reason.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::auth;
use super::rate_limit::{RATE_WINDOW, SlidingWindowLimiter};
use super::{ApiError, AppState, CSRF_HEADER, SESSION_COOKIE, api};
use crate::config::CookieSecure;
use crate::crypto::constant_time_eq;

/// Upper bound on distinct limiter keys. An attacker spraying random usernames
/// must not grow the map without bound; the per-IP bucket still throttles.
const MAX_RATE_BUCKETS: usize = 10_000;

/// Longest accepted `X-Forwarded-For` token before it is discarded.
const MAX_FORWARDED_LEN: usize = 64;

/// `Sec-Fetch-Site` values a legitimate same-origin UI request can carry.
const ALLOWED_FETCH_SITES: [&str; 2] = ["same-origin", "none"];

/// Middleware: reject forged/cross-site state-changing requests (S6, T6).
///
/// Installed by [`super::build_router`] on the whole API route tree. Safe
/// methods (`GET`/`HEAD`/`OPTIONS`) pass through; everything else must pass the
/// fetch-metadata checks and, if it bears a valid session, prove possession of
/// the session's CSRF token. On success the loaded session is placed in the
/// request extensions so the [`auth::Authenticated`] extractor does not repeat
/// the lookup for mutating handlers.
pub async fn guard_mutations(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    // Bearer API-key requests are explicitly non-browser credentials: no
    // cookie/CSRF or Origin checks apply, but the key is authenticated and
    // scope-checked before any handler can run.
    if request.headers().contains_key(header::AUTHORIZATION) {
        if session_token_from_headers(request.headers()).is_some() {
            return ApiError::BadRequest(
                "send either a bearer token or a session cookie, not both",
            )
            .into_response();
        }
        let token = match api::runtime::bearer_token(request.headers()) {
            Ok(token) => token,
            Err(error) => return error.into_response(),
        };
        let client_ip = client_ip_from(
            &state,
            request.headers(),
            request.extensions().get::<ConnectInfo<SocketAddr>>(),
        );
        match api::runtime::authenticate_bearer(
            &state,
            &token,
            &client_ip,
            request.method(),
            request.uri().path(),
        )
        .await
        {
            Ok(session) => {
                request.extensions_mut().insert(session);
                return next.run(request).await;
            }
            Err(error) => return error.into_response(),
        }
    }

    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return next.run(request).await;
    }

    if let Some(site) = request.headers().get("sec-fetch-site") {
        let site = match site.to_str() {
            Ok(site) => site.trim(),
            Err(_) => return ApiError::CrossOriginBlocked.into_response(),
        };
        if !ALLOWED_FETCH_SITES
            .iter()
            .any(|allowed| site.eq_ignore_ascii_case(allowed))
        {
            trace_rejection("sec-fetch-site", site);
            return ApiError::CrossOriginBlocked.into_response();
        }
    }

    if request.headers().contains_key(header::ORIGIN)
        && !request_origin_allowed(
            request.headers(),
            &state.config.server.base_url,
            state.config.server.trust_proxy,
        )
    {
        trace_rejection("origin", origin_for_log(request.headers()));
        return ApiError::CrossOriginBlocked.into_response();
    }

    if let Some(token) = session_token_from_headers(request.headers()) {
        let token = token.to_owned();
        match auth::load_session(&state, &token).await {
            Ok(Some(session)) => {
                if !path_skips_session_csrf(request.uri().path()) {
                    match session.csrf_secret(&state.key) {
                        Ok(expected) => {
                            let provided = csrf_token_from_request(
                                request.headers(),
                                request.uri().query(),
                                request.uri().path(),
                            );
                            if !constant_time_eq(provided.as_bytes(), expected.expose().as_bytes())
                            {
                                trace_rejection("csrf", "mismatch");
                                return ApiError::CsrfRejected.into_response();
                            }
                        }
                        Err(error) => return error.into_response(),
                    }
                }
                request.extensions_mut().insert(session);
            }
            // Unknown/expired session: let the handler return the generic 401.
            Ok(None) => {}
            Err(error) => return error.into_response(),
        }
    }

    next.run(request).await
}

/// Logs a rejection without any credential material (the origin value is part
/// of the request URL and never a secret).
fn trace_rejection(reason: &'static str, detail: &str) {
    tracing::debug!(reason, detail, "state-changing request rejected");
}

fn origin_for_log(headers: &HeaderMap) -> &str {
    headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or("<non-utf8>")
}

/// Whether the `Origin` header (when present) names this deployment.
fn request_origin_allowed(headers: &HeaderMap, base_url: &str, trust_proxy: bool) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    origin_allowed(
        origin.trim(),
        host,
        base_url,
        trusted_forwarded_proto(headers, trust_proxy),
    )
}

/// The browser-facing scheme reported by a trusted reverse proxy, if any.
///
/// `X-Forwarded-Proto` is ignored unless `server.trust_proxy` is enabled; a
/// direct client could otherwise spoof it.
pub(crate) fn trusted_forwarded_proto(
    headers: &HeaderMap,
    trust_proxy: bool,
) -> Option<&'static str> {
    if trust_proxy
        && let Some(proto) = headers
            .get("x-forwarded-proto")
            .and_then(|value| value.to_str().ok())
    {
        let proto = proto.split(',').next().unwrap_or("").trim();
        if proto.eq_ignore_ascii_case("https") {
            return Some("https");
        }
        if proto.eq_ignore_ascii_case("http") {
            return Some("http");
        }
    }
    None
}

/// Compares one `Origin` against the configured public origin and `Host`.
///
/// Scheme handling:
/// * when a trusted proxy reports `X-Forwarded-Proto`, the origin scheme must
///   match it;
/// * when the origin authority matches `server.base_url`, the origin scheme
///   must match the configured base-URL scheme (an `http` page can never
///   satisfy an `https` deployment for the same public authority, or vice
///   versa);
/// * when only the request `Host` matches (LAN IP or reverse-proxy hostname
///   while `base_url` names another authority, e.g. the loopback default), the
///   same-authority match is accepted so valid self-hosted deployments are not
///   locked out by a scheme the operator never configured for that host.
fn origin_allowed(
    origin: &str,
    host: Option<&str>,
    base_url: &str,
    forwarded_proto: Option<&str>,
) -> bool {
    if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
        return false;
    }
    let Some((scheme, authority)) = split_origin(origin) else {
        return false;
    };
    let base = split_origin(base_url);
    let base_match = base
        .is_some_and(|(_, base_authority)| authority_matches_authority(authority, base_authority));
    let host_match = host.is_some_and(|host| authority_matches_host(authority, host));
    if !base_match && !host_match {
        return false;
    }
    if let Some(proto) = forwarded_proto {
        return scheme.eq_ignore_ascii_case(proto);
    }
    if base_match {
        return base.is_none_or(|(base_scheme, _)| scheme.eq_ignore_ascii_case(base_scheme));
    }
    true
}

/// Whether a mutating path skips the cookie-bearing per-session CSRF check
/// while still passing the Origin / `Sec-Fetch-Site` guard.
fn path_skips_session_csrf(path: &str) -> bool {
    path == "/api/v1/auth/login"
}

/// Splits an absolute `http(s)://authority[/path]` value.
fn split_origin(value: &str) -> Option<(&'static str, &str)> {
    let (scheme, rest) = if let Some(rest) = value.strip_prefix("https://") {
        ("https", rest)
    } else {
        ("http", value.strip_prefix("http://")?)
    };
    let authority = rest.split('/').next()?.trim();
    (!authority.is_empty()).then_some((scheme, authority))
}

/// Case-insensitive authority equality with default-port normalization.
fn authority_matches_authority(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
        || strip_default_port(left).eq_ignore_ascii_case(strip_default_port(right))
}

/// Matches an `Origin` authority against a request `Host` header value.
fn authority_matches_host(authority: &str, host: &str) -> bool {
    let host = host.trim();
    authority_matches_authority(authority, host)
}

/// Drops a redundant `:80`/`:443` so `https://example.test:443` matches
/// `Host: example.test` and vice versa.
fn strip_default_port(authority: &str) -> &str {
    authority
        .strip_suffix(":443")
        .or_else(|| authority.strip_suffix(":80"))
        .unwrap_or(authority)
}

/// Extracts the raw session token from the request `Cookie` headers.
///
/// Only a well-formed 256-bit hex token is accepted; anything else is treated
/// as no session at all (never echoed back or logged).
#[must_use]
pub fn session_token_from_headers(headers: &HeaderMap) -> Option<&str> {
    for value in headers.get_all(header::COOKIE) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if name.trim() != SESSION_COOKIE {
                continue;
            }
            let token = value.trim();
            // Scan every `luthesca_session` cookie (there may be several
            // path-scoped copies): skip malformed values and keep looking.
            if is_session_token(token) {
                return Some(token);
            }
        }
    }
    None
}

/// Shape check for a session token: exactly 256 bits, hex-encoded.
#[must_use]
pub fn is_session_token(token: &str) -> bool {
    token.len() == crate::crypto::TOKEN_LEN * 2
        && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// The CSRF token supplied by the client: `X-Luthesca-CSRF` first, then — only
/// on the beacon/form progress endpoints — the `?csrf_token=<hex>` query
/// parameter.
///
/// Only a well-formed 256-bit hex value is considered; anything else is treated
/// as absent so hostile input can never steer the constant-time comparison.
#[must_use]
pub fn csrf_token_from_request<'a>(
    headers: &'a HeaderMap,
    query: Option<&'a str>,
    path: &str,
) -> &'a str {
    if let Some(token) = headers
        .get(CSRF_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|token| is_session_token(token))
    {
        return token;
    }
    if !query_csrf_allowed(path) {
        return "";
    }
    let Some(query) = query else {
        return "";
    };
    for pair in query.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if name == "csrf_token" && is_session_token(value) {
            return value;
        }
    }
    ""
}

/// Whether the `?csrf_token=` query fallback applies to `path`: strictly the
/// beacon/form progress writes (local and AO3), never other mutations.
fn query_csrf_allowed(path: &str) -> bool {
    if let Some(work_id) = path.strip_prefix("/api/v1/progress/") {
        return !work_id.is_empty() && !work_id.contains('/');
    }
    path.strip_prefix("/api/v1/ao3/works/")
        .and_then(|rest| rest.strip_suffix("/progress"))
        .is_some_and(|work_id| !work_id.is_empty() && !work_id.contains('/'))
}

/// Builds the `Set-Cookie` header for a freshly minted session (S6).
///
/// # Errors
///
/// Returns [`ApiError::Internal`] if the marshalled header value is not valid
/// (unreachable with a hex token, but never panics on the request path).
pub fn session_cookie(
    state: &AppState,
    headers: &HeaderMap,
    token: &str,
    max_age_secs: u64,
) -> Result<HeaderValue, ApiError> {
    let mut value =
        format!("{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}");
    if cookie_secure(state, headers) {
        value.push_str("; Secure");
    }
    HeaderValue::from_str(&value).map_err(|error| {
        tracing::error!(error = %error, "failed to build the session cookie");
        ApiError::Internal
    })
}

/// Builds the `Set-Cookie` header that clears the session cookie on logout.
///
/// # Errors
///
/// Same as [`session_cookie`].
pub fn clear_session_cookie(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<HeaderValue, ApiError> {
    let mut value = format!(
        "{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; \
         Expires=Thu, 01 Jan 1970 00:00:00 GMT"
    );
    if cookie_secure(state, headers) {
        value.push_str("; Secure");
    }
    HeaderValue::from_str(&value).map_err(|error| {
        tracing::error!(error = %error, "failed to build the session cookie");
        ApiError::Internal
    })
}

/// `Secure` flag decision from `server.cookie_secure`.
///
/// `auto` is secure for an `https://` public origin, or for a reverse proxy
/// that forwards `X-Forwarded-Proto: https` while `server.trust_proxy` is on.
#[must_use]
pub fn cookie_secure(state: &AppState, headers: &HeaderMap) -> bool {
    match state.config.server.cookie_secure {
        CookieSecure::True => true,
        CookieSecure::False => false,
        CookieSecure::Auto => {
            state.config.server.base_url.starts_with("https://")
                || (state.config.server.trust_proxy
                    && headers
                        .get("x-forwarded-proto")
                        .and_then(|value| value.to_str().ok())
                        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https")))
        }
    }
}

/// The client address used as the per-IP login-rate-limit key.
///
/// Uses `X-Forwarded-For` only when `server.trust_proxy` is enabled, otherwise
/// the peer address injected by `into_make_service_with_connect_info`. Falls
/// back to `"unknown"` when neither is available (unit-test routers), so the
/// limiter still applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIp(pub String);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(client_ip(parts, state)))
    }
}

fn client_ip(parts: &Parts, state: &AppState) -> String {
    client_ip_from(
        state,
        &parts.headers,
        parts.extensions.get::<ConnectInfo<SocketAddr>>(),
    )
}

fn client_ip_from(
    state: &AppState,
    headers: &HeaderMap,
    connect: Option<&ConnectInfo<SocketAddr>>,
) -> String {
    if state.config.server.trust_proxy
        && let Some(forwarded) = headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
    {
        let first = forwarded.split(',').next().unwrap_or("").trim();
        return normalize_forwarded_ip(first);
    }
    if let Some(connect) = connect {
        return connect.0.ip().to_string();
    }
    "unknown".to_owned()
}

/// Accepts only plausible IP-literal characters, bounded in length, so a
/// hostile `X-Forwarded-For` cannot inject huge or structured limiter keys.
fn normalize_forwarded_ip(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_FORWARDED_LEN {
        return "unknown".to_owned();
    }
    // Strict `IpAddr` parse: normalizes IPv6 spelling/case and rejects
    // hostnames, ports, malformed octets or control characters.
    match value.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.to_string(),
        Err(_) => "unknown".to_owned(),
    }
}

/// Sliding-window login limiter keyed by client IP **and** username (T8).
///
/// Each key keeps at most `per_minute` timestamps inside the rolling window;
/// an attempt is recorded only when it is admitted, so memory per key is
/// bounded and rejected floods cost no allocations. The full map is bounded by
/// [`MAX_RATE_BUCKETS`]. The rolling-window bookkeeping and deterministic
/// timestamp/LRU sweep live in the shared [`SlidingWindowLimiter`] core, also
/// used by [`super::api::runtime::ApiRateLimiter`].
#[derive(Debug)]
pub struct LoginRateLimiter {
    per_minute: usize,
    limiter: SlidingWindowLimiter,
}

impl LoginRateLimiter {
    /// Creates a limiter allowing `per_minute` attempts per key per rolling
    /// minute (at least one, so a misconfigured `0` cannot lock the instance).
    #[must_use]
    pub fn new(per_minute: u32) -> Self {
        let per_minute = per_minute.max(1);
        Self {
            per_minute: usize::try_from(per_minute).unwrap_or(usize::MAX),
            limiter: SlidingWindowLimiter::new(RATE_WINDOW, MAX_RATE_BUCKETS),
        }
    }

    /// Attempts per key and window.
    #[must_use]
    pub fn per_minute(&self) -> usize {
        self.per_minute
    }

    /// Atomically admits one login attempt for every supplied key.
    ///
    /// Returns `Err(retry_after_secs)` when any key is at its limit; no attempt
    /// is recorded in that case. `Retry-After` is the time until enough of the
    /// key's oldest attempts leave the window.
    pub fn check_and_record(&self, keys: &[String]) -> Result<(), u64> {
        self.limiter
            .check_and_record(keys, u32::try_from(self.per_minute).unwrap_or(u32::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_host_matching_allows_same_origin_and_rejects_cross_origin() {
        let host = Some("127.0.0.1:8099");
        assert!(origin_allowed(
            "http://127.0.0.1:8099",
            host,
            "http://127.0.0.1:8099",
            None
        ));
        assert!(origin_allowed(
            "https://ao3.example.test",
            Some("ao3.example.test"),
            "https://ao3.example.test",
            None
        ));
        assert!(origin_allowed(
            "https://ao3.example.test:443",
            Some("ao3.example.test"),
            "https://ao3.example.test",
            None
        ));
        // Host-only matches (base_url names another authority, e.g. loopback
        // default or public HTTPS origin while reached over LAN HTTP) stay
        // valid without a trusted proxy scheme hint. This is the common
        // self-hosted deployment that must never be locked out.
        assert!(origin_allowed(
            "http://192.0.2.10:8088",
            Some("192.0.2.10:8088"),
            "https://luthesca.example.test",
            None
        ));
        assert!(origin_allowed(
            "https://luthesca.example.test",
            Some("luthesca.example.test"),
            "http://127.0.0.1:8088",
            None
        ));
        assert!(!origin_allowed(
            "https://evil.example",
            host,
            "http://127.0.0.1:8099",
            None
        ));
        assert!(!origin_allowed("null", host, "http://127.0.0.1:8099", None));
        assert!(!origin_allowed("", host, "http://127.0.0.1:8099", None));
        assert!(!origin_allowed(
            "http://127.0.0.1:8099",
            None,
            "https://luthesca.example.test",
            None
        ));
        // Configured base_url authority keeps scheme strict.
        assert!(!origin_allowed(
            "http://192.0.2.10:8088",
            Some("192.0.2.10:8088"),
            "https://192.0.2.10:8088",
            None
        ));
        assert!(!origin_allowed(
            "https://192.0.2.10:8088",
            Some("192.0.2.10:8088"),
            "http://192.0.2.10:8088",
            None
        ));
        // A trusted reverse proxy's reported scheme is authoritative.
        assert!(origin_allowed(
            "https://192.0.2.10:8088",
            Some("192.0.2.10:8088"),
            "http://127.0.0.1:8088",
            Some("https")
        ));
        assert!(!origin_allowed(
            "http://192.0.2.10:8088",
            Some("192.0.2.10:8088"),
            "http://127.0.0.1:8088",
            Some("https")
        ));
        assert!(!origin_allowed(
            "https://192.0.2.10:8088",
            Some("192.0.2.10:8088"),
            "https://192.0.2.10:8088",
            Some("http")
        ));
    }

    #[test]
    fn session_token_shape_is_strict() {
        let valid = "a".repeat(64);
        assert!(is_session_token(&valid));
        assert!(!is_session_token(&valid[..63]));
        assert!(!is_session_token(&format!("{}g", "a".repeat(63))));
        assert!(!is_session_token(""));
    }

    #[test]
    fn only_login_skips_the_cookie_csrf_check() {
        assert!(path_skips_session_csrf("/api/v1/auth/login"));
        for path in [
            "/api/v1/auth/logout",
            "/api/v1/auth/register",
            "/api/v1/setup",
            "/api/v1/prefs",
            "/api/v1/auth/login/extra",
        ] {
            assert!(!path_skips_session_csrf(path), "{path}");
        }
    }

    #[test]
    fn csrf_token_is_read_from_header_then_beacon_query() {
        let valid = "ab".repeat(32);
        let progress = "/api/v1/progress/w1";
        let mut headers = HeaderMap::new();
        headers.insert(CSRF_HEADER, HeaderValue::from_str(&valid).expect("header"));
        assert_eq!(csrf_token_from_request(&headers, None, progress), valid);
        assert_eq!(
            csrf_token_from_request(&headers, Some("a=1&csrf_token=deadbeef"), progress),
            valid,
            "the header wins"
        );

        let empty = HeaderMap::new();
        assert_eq!(csrf_token_from_request(&empty, None, progress), "");
        assert_eq!(
            csrf_token_from_request(&empty, Some(&format!("x=1&csrf_token={valid}")), progress),
            valid,
            "sendBeacon fallback"
        );
        assert_eq!(
            csrf_token_from_request(&empty, Some("csrf_token=zz"), progress),
            ""
        );
        assert_eq!(
            csrf_token_from_request(
                &HeaderMap::new(),
                Some(&format!("csrf_token={valid}")),
                "/api/v1/ao3/works/42/progress"
            ),
            valid,
            "AO3 progress beacons accept the query fallback"
        );
        for path in [
            "/api/v1/auth/logout",
            "/api/v1/prefs",
            "/api/v1/collections",
            "/api/v1/progress",
            "/api/v1/progress/w1/extra",
            "/api/v1/ao3/works/42/kudos",
        ] {
            assert_eq!(
                csrf_token_from_request(&empty, Some(&format!("csrf_token={valid}")), path),
                "",
                "query fallback must not apply to {path}"
            );
        }
    }

    #[test]
    fn rate_limiter_slides_and_bounds_memory() {
        let limiter = LoginRateLimiter::new(2);
        let keys = [String::from("ip:192.0.2.1"), String::from("user:alice")];
        assert_eq!(limiter.check_and_record(&keys), Ok(()));
        assert_eq!(limiter.check_and_record(&keys), Ok(()));
        let retry = limiter
            .check_and_record(&keys)
            .expect_err("third is limited");
        assert!((1..=60).contains(&retry), "retry_after={retry}");
        // A different username from a fresh IP is still limited by neither
        // bucket, and the rejected attempts above were not recorded.
        assert_eq!(
            limiter.check_and_record(&[String::from("ip:198.51.100.7"), String::from("user:bob")]),
            Ok(())
        );
    }

    #[test]
    fn forwarded_ip_is_sanitised() {
        assert_eq!(normalize_forwarded_ip("203.0.113.9"), "203.0.113.9");
        assert_eq!(normalize_forwarded_ip("2001:DB8::1"), "2001:db8::1");
        assert_eq!(
            normalize_forwarded_ip(&"9".repeat(MAX_FORWARDED_LEN + 1)),
            "unknown"
        );
        assert_eq!(normalize_forwarded_ip("evil\r\nkey"), "unknown");
        assert_eq!(normalize_forwarded_ip(""), "unknown");
        assert_eq!(normalize_forwarded_ip("999.1.1.1"), "unknown");
        assert_eq!(normalize_forwarded_ip("203.0.113.9:8080"), "unknown");
        assert_eq!(normalize_forwarded_ip("localhost"), "unknown");
        assert_eq!(normalize_forwarded_ip("127.0.0.1, 10.0.0.1"), "unknown");
    }
}
