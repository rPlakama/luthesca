//! HTTP boundary for the AO3 upstream.
//!
//! Responsibilities: build the URL, attach the cookie jar, never follow
//! redirects (`Policy::none()`), enforce streaming `MAX_BODY_BYTES`, apply
//! `min_spacing_ms` spacing, and emit redacted error diagnostics.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, RETRY_AFTER, SET_COOKIE};
use reqwest::{Method, RequestBuilder, Url};

use crate::consts;
use crate::crypto::SecretString;
use crate::diag::{HttpDirection, HttpErrorEvent, sanitize_path};
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::parser::parse::{SpaceMode, percent_encode};
use crate::time::now_secs;

const ACCEPT_VALUE: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8";
const ACCEPT_LANGUAGE_VALUE: &str = "en-US,en;q=0.9";
const ACCEPT_XHR_VALUE: &str = "application/json, text/javascript, */*; q=0.01";
const FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded; charset=UTF-8";

fn is_xhr_path(path: &str) -> bool {
    let bare = path.split(['?', '#']).next().unwrap_or(path);
    bare.ends_with(".json") || bare.ends_with(".js")
}

/// Reduced AO3 HTTP response. `Debug` never prints `body` or `set_cookies`.
pub struct Response {
    pub status: u16,
    pub location: Option<String>,
    pub retry_after: Option<u64>,
    pub body: String,
    pub(crate) set_cookies: Vec<String>,
    pub jar_changed: bool,
    pub method: String,
    pub path: String,
    pub latency_ms: u64,
    pub server_header: Option<String>,
    pub cf_ray: Option<String>,
    pub content_type: Option<String>,
}

impl Response {
    pub fn is_redirect(&self) -> bool {
        (300..400).contains(&self.status)
    }

    pub fn location_contains(&self, needle: &str) -> bool {
        self.location
            .as_deref()
            .is_some_and(|location| location.contains(needle))
    }
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("location", &self.location)
            .field("retry_after", &self.retry_after)
            .field("body_len", &self.body.len())
            .field("set_cookie_count", &self.set_cookies.len())
            .field("jar_changed", &self.jar_changed)
            .field("method", &self.method)
            .field("path", &self.path)
            .field("latency_ms", &self.latency_ms)
            .finish()
    }
}

/// Callback receiving redacted upstream HTTP error events.
pub type ErrorSink = Arc<dyn Fn(HttpErrorEvent) + Send + Sync>;

/// Cloudflare clearance captured by FlareSolverr (UA + cookie travel together).
struct Clearance {
    user_agent: String,
    cookie_header: SecretString,
    expires_at: i64,
}

/// Direct HTTP client for AO3 requests.
pub struct Ao3Client {
    http: reqwest::Client,
    base_url: String,
    jar: Jar,
    spacing: Duration,
    last_request: Option<Instant>,
    cooldown_until: Option<Instant>,
    sink: Option<ErrorSink>,
    user_agent: String,
    solver_user_agent: Option<String>,
    clearance: Option<Clearance>,
}

impl Ao3Client {
    pub fn new(base_url: &str, user_agent: &str, spacing: Duration) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(consts::CONNECT_TIMEOUT)
            .timeout(consts::REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Ao3Error::Http(format!("build http client: {e}")))?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            jar: Jar::new(),
            spacing,
            last_request: None,
            cooldown_until: None,
            sink: None,
            user_agent: user_agent.to_string(),
            solver_user_agent: None,
            clearance: None,
        })
    }

    pub fn set_clearance(&mut self, user_agent: &str, cookie_header: &str, expires_at: i64) {
        let trimmed = user_agent.trim();
        if !trimmed.is_empty() {
            self.solver_user_agent = Some(trimmed.to_string());
        }
        self.clearance = Some(Clearance {
            user_agent: trimmed.to_string(),
            cookie_header: SecretString::new(cookie_header.to_string()),
            expires_at,
        });
    }

    pub fn set_solver_user_agent(&mut self, user_agent: &str) {
        let trimmed = user_agent.trim();
        if !trimmed.is_empty() {
            self.solver_user_agent = Some(trimmed.to_string());
        }
    }

    /// Clears a previously captured solver/WebView User-Agent hint.
    pub fn clear_solver_user_agent(&mut self) {
        self.solver_user_agent = None;
    }

    /// Drops the browser-bound clearance (keeping the solver User-Agent hint
    /// separately) so a stale `cf_clearance` is never replayed after failure.
    pub fn clear_clearance(&mut self) {
        self.clearance = None;
    }

    pub fn clearance_snapshot(&self) -> Option<(String, String, i64)> {
        self.clearance
            .as_ref()
            .filter(|c| c.expires_at > now_secs())
            .map(|c| {
                (
                    c.user_agent.clone(),
                    c.cookie_header.expose().to_string(),
                    c.expires_at,
                )
            })
    }

    pub fn has_active_clearance(&self) -> bool {
        self.clearance
            .as_ref()
            .is_some_and(|c| c.expires_at > now_secs())
    }

    pub fn effective_user_agent(&self) -> &str {
        match &self.clearance {
            Some(c) if c.expires_at > now_secs() && !c.user_agent.is_empty() => &c.user_agent,
            _ => self
                .solver_user_agent
                .as_deref()
                .unwrap_or(&self.user_agent),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn set_base_url(&mut self, base_url: &str) {
        self.base_url = base_url.trim_end_matches('/').to_string();
    }

    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }

    pub fn set_user_agent(&mut self, user_agent: &str) {
        self.user_agent = user_agent.to_string();
    }

    pub fn set_spacing(&mut self, spacing: Duration) {
        self.spacing = spacing;
    }

    pub fn jar(&self) -> &Jar {
        &self.jar
    }

    pub fn jar_mut(&mut self) -> &mut Jar {
        &mut self.jar
    }

    pub fn set_jar(&mut self, jar: Jar) {
        self.jar = jar;
    }

    pub fn set_error_sink(&mut self, sink: ErrorSink) {
        self.sink = Some(sink);
    }

    fn report(&self, event: HttpErrorEvent) {
        if let Some(sink) = &self.sink {
            sink(event);
        }
    }

    pub async fn get(&mut self, path: &str) -> Result<Response> {
        self.get_inner(path, None).await
    }

    pub async fn get_with_timeout(&mut self, path: &str, timeout: Duration) -> Result<Response> {
        self.get_inner(path, Some(timeout)).await
    }

    async fn get_inner(&mut self, path: &str, timeout: Option<Duration>) -> Result<Response> {
        let mut current = path.to_string();
        for hop in 0..=consts::MAX_MIRROR_REDIRECTS {
            let mut request = self.request(Method::GET, &current);
            if let Some(t) = timeout {
                request = request.timeout(t);
            }
            let resp = self.send(request, Method::GET, &current).await?;
            if hop < consts::MAX_MIRROR_REDIRECTS
                && matches!(resp.status, 301 | 302 | 303 | 307 | 308)
                && let Some(location) = resp.location.as_deref()
                && let Some((Some(upgraded_base), next_path)) =
                    redirect_target(location, &self.base_url)
            {
                self.set_base_url(&upgraded_base);
                current = next_path;
                continue;
            }
            return Ok(resp);
        }
        Err(Ao3Error::UpstreamChanged(
            "upstream exceeded mirror redirect limit".into(),
        ))
    }

    pub async fn post_form(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        self.send_form(Method::POST, path, fields).await
    }

    pub async fn patch_form(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        self.send_form(Method::PATCH, path, fields).await
    }

    pub async fn put_form(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Response> {
        self.send_form(Method::PUT, path, fields).await
    }

    pub async fn delete_with_csrf(&mut self, path: &str, token: &str) -> Result<Response> {
        let mut current = path.to_string();
        for hop in 0..=2 {
            let body = form_urlencode(&[("authenticity_token", token)]);
            let origin = self.base_url.clone();
            let referer = format!("{origin}/");
            let mut request = self
                .request(Method::DELETE, &current)
                .header("origin", &origin)
                .header("referer", &referer)
                .header("x-csrf-token", token)
                .header(CONTENT_TYPE, FORM_CONTENT_TYPE);
            if is_xhr_path(&current) {
                request = request
                    .header(ACCEPT, ACCEPT_XHR_VALUE)
                    .header("x-requested-with", "XMLHttpRequest");
            }
            let request = request.body(body);
            let resp = self.send(request, Method::DELETE, &current).await?;
            if hop < 2
                && matches!(resp.status, 307 | 308)
                && let Some(location) = resp.location.as_deref()
                && let Some((Some(upgraded_base), next_path)) =
                    redirect_target(location, &self.base_url)
            {
                self.set_base_url(&upgraded_base);
                current = next_path;
                continue;
            }
            return Ok(resp);
        }
        Err(Ao3Error::UpstreamChanged(
            "DELETE exceeded mirror redirect limit".into(),
        ))
    }

    async fn send_form(
        &mut self,
        method: Method,
        path: &str,
        fields: &[(&str, &str)],
    ) -> Result<Response> {
        let mut current = path.to_string();
        for hop in 0..=2 {
            let body = form_urlencode(fields);
            let origin = self.base_url.clone();
            let referer = if let Some((_, work_id)) = fields.iter().find(|(k, _)| {
                *k == "kudo[commentable_id]" || *k == "subscription[subscribable_id]"
            }) {
                format!("{origin}/works/{work_id}")
            } else {
                format!("{origin}/")
            };
            let mut request = self
                .request(method.clone(), &current)
                .header(CONTENT_TYPE, FORM_CONTENT_TYPE)
                .header("origin", &origin)
                .header("referer", &referer);
            if is_xhr_path(&current) {
                request = request
                    .header(ACCEPT, ACCEPT_XHR_VALUE)
                    .header("x-requested-with", "XMLHttpRequest");
            }
            if let Some((_, token)) = fields.iter().find(|(k, _)| *k == "authenticity_token") {
                request = request.header("x-csrf-token", *token);
            }
            let request = request.body(body);
            let resp = self.send(request, method.clone(), &current).await?;
            if hop < 2
                && matches!(resp.status, 307 | 308)
                && let Some(location) = resp.location.as_deref()
                && let Some((Some(upgraded_base), next_path)) =
                    redirect_target(location, &self.base_url)
            {
                self.set_base_url(&upgraded_base);
                current = next_path;
                continue;
            }
            return Ok(resp);
        }
        Err(Ao3Error::UpstreamChanged(
            "form request exceeded mirror redirect limit".into(),
        ))
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let url = format!("{}{}", self.base_url, path);
        let is_xhr = is_xhr_path(path);
        let mut request = self
            .http
            .request(method.clone(), url)
            .header(
                ACCEPT,
                if is_xhr {
                    ACCEPT_XHR_VALUE
                } else {
                    ACCEPT_VALUE
                },
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, ACCEPT_LANGUAGE_VALUE)
            .header(reqwest::header::USER_AGENT, self.effective_user_agent());
        if method == Method::GET {
            let referer = format!("{}/", self.base_url);
            request = request.header(reqwest::header::REFERER, referer);
            if is_xhr {
                request = request
                    .header("sec-fetch-dest", "empty")
                    .header("sec-fetch-mode", "cors")
                    .header("sec-fetch-site", "same-origin");
            } else {
                request = request
                    .header("upgrade-insecure-requests", "1")
                    .header("sec-fetch-dest", "document")
                    .header("sec-fetch-mode", "navigate")
                    .header("sec-fetch-site", "same-origin")
                    .header("sec-fetch-user", "?1");
            }
        }
        let active_clearance = self
            .clearance
            .as_ref()
            .filter(|c| c.expires_at > now_secs())
            .map(|c| c.cookie_header.expose())
            .filter(|s| !s.is_empty());
        let cookie = match (active_clearance, self.jar.cookie_header()) {
            (Some(cf), Some(jar)) => Some(format!("{jar}; {cf}")),
            (Some(cf), None) => Some(cf.to_string()),
            (None, jar) => jar,
        };
        if let Some(cookie) = cookie {
            request = request.header(COOKIE, cookie);
        }
        request
    }

    async fn send(
        &mut self,
        request: RequestBuilder,
        method: Method,
        path: &str,
    ) -> Result<Response> {
        if let Some(until) = self.cooldown_until {
            let now = Instant::now();
            if now < until {
                let remaining = until.duration_since(now).as_secs().max(1);
                return Err(Ao3Error::RateLimited {
                    retry_after: Some(remaining),
                });
            }
            self.cooldown_until = None;
        }
        let started = Instant::now();
        self.throttle().await;
        self.last_request = Some(Instant::now());

        let mut response = match request.send().await {
            Ok(response) => response,
            Err(error) => {
                self.report(
                    HttpErrorEvent::new(
                        HttpDirection::Upstream,
                        method.as_str(),
                        path,
                        "network",
                        format!("request failed ({}): {error}", transport_detail(&error)),
                    )
                    .with_latency(elapsed_ms(started)),
                );
                return Err(Ao3Error::Http(format!("request failed: {error}")));
            }
        };

        let status = response.status().as_u16();
        let location = header_string(&response, LOCATION.as_str());
        let retry_after = header_string(&response, RETRY_AFTER.as_str())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let server_header = header_string(&response, "server");
        let cf_ray = header_string(&response, "cf-ray");
        let content_type = header_string(&response, "content-type");
        let set_cookies: Vec<String> = response
            .headers()
            .get_all(SET_COOKIE.as_str())
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(str::to_string)
            .collect();

        if let Some(length) =
            header_string(&response, "content-length").and_then(|v| v.trim().parse::<usize>().ok())
            && length > consts::MAX_BODY_BYTES
        {
            self.report(
                HttpErrorEvent::new(
                    HttpDirection::Upstream,
                    method.as_str(),
                    path,
                    "body_cap_exceeded",
                    format!(
                        "announced body {length} exceeds {} cap",
                        consts::MAX_BODY_BYTES
                    ),
                )
                .with_status(status)
                .with_latency(elapsed_ms(started))
                .with_headers(server_header.clone(), cf_ray.clone(), content_type.clone())
                .with_location(location.as_deref()),
            );
            return Err(Ao3Error::UpstreamChanged(format!(
                "announced body {length} exceeds {} cap",
                consts::MAX_BODY_BYTES
            )));
        }

        let before = self.jar.cookie_header();
        self.jar.apply_all(set_cookies.iter().map(String::as_str));
        let jar_changed = before != self.jar.cookie_header();

        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > consts::MAX_BODY_BYTES {
                        self.report(
                            HttpErrorEvent::new(
                                HttpDirection::Upstream,
                                method.as_str(),
                                path,
                                "body_cap_exceeded",
                                format!(
                                    "body exceeds {} cap while streaming",
                                    consts::MAX_BODY_BYTES
                                ),
                            )
                            .with_status(status)
                            .with_latency(elapsed_ms(started))
                            .with_headers(
                                server_header.clone(),
                                cf_ray.clone(),
                                content_type.clone(),
                            ),
                        );
                        return Err(Ao3Error::UpstreamChanged(format!(
                            "body exceeds {} cap while streaming",
                            consts::MAX_BODY_BYTES
                        )));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(error) => {
                    self.report(
                        HttpErrorEvent::new(
                            HttpDirection::Upstream,
                            method.as_str(),
                            path,
                            "network",
                            format!("read body ({}): {error}", transport_detail(&error)),
                        )
                        .with_status(status)
                        .with_latency(elapsed_ms(started))
                        .with_headers(
                            server_header.clone(),
                            cf_ray.clone(),
                            content_type.clone(),
                        ),
                    );
                    return Err(Ao3Error::Http(format!("read body: {error}")));
                }
            }
        }

        let body = String::from_utf8_lossy(&bytes).into_owned();
        let latency_ms = elapsed_ms(started);

        if self.clearance.is_some()
            && crate::solver::is_cloudflare_challenge(
                status,
                &body,
                server_header.as_deref(),
                cf_ray.as_deref(),
            )
        {
            self.clearance = None;
        }

        if status == 429 {
            let cooldown_secs = retry_after
                .unwrap_or(5)
                .clamp(1, consts::MAX_RETRY_AFTER_COOLDOWN_SECS);
            self.cooldown_until = Some(Instant::now() + Duration::from_secs(cooldown_secs));
        }

        if status >= 400 {
            let mut event = HttpErrorEvent::new(
                HttpDirection::Upstream,
                method.as_str(),
                path,
                classify_status(status),
                format!("upstream answered HTTP {status}"),
            )
            .with_status(status)
            .with_latency(latency_ms)
            .with_headers(server_header.clone(), cf_ray.clone(), content_type.clone())
            .with_location(location.as_deref());
            if let Some(ra) = retry_after {
                event = event.with_retry_after(ra);
            }
            self.report(event);
        }

        if let Some(kind) = redirect_kind(location.as_deref()) {
            self.report(
                HttpErrorEvent::new(
                    HttpDirection::Upstream,
                    method.as_str(),
                    path,
                    kind,
                    format!("upstream redirected HTTP {status}"),
                )
                .with_status(status)
                .with_latency(latency_ms)
                .with_headers(server_header.clone(), cf_ray.clone(), content_type.clone())
                .with_location(location.as_deref()),
            );
        }

        Ok(Response {
            status,
            location,
            retry_after,
            body,
            set_cookies,
            jar_changed,
            method: method.as_str().to_string(),
            path: sanitize_path(path),
            latency_ms,
            server_header,
            cf_ray,
            content_type,
        })
    }

    async fn throttle(&self) {
        if self.spacing.is_zero() {
            return;
        }
        if let Some(last) = self.last_request {
            let elapsed = last.elapsed();
            if elapsed < self.spacing {
                tokio::time::sleep(self.spacing - elapsed).await;
            }
        }
    }
}

fn header_string(response: &reqwest::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn transport_detail(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_body() {
        "body"
    } else if error.is_decode() {
        "decode"
    } else if error.is_request() {
        "request"
    } else {
        "transport"
    }
}

pub(crate) fn classify_status(status: u16) -> &'static str {
    match status {
        429 => "rate_limited",
        445 => "search_unavailable",
        403 | 503 => "blocked_by_edge",
        404 => "not_found",
        422 => "validation",
        500..=599 => "upstream_server_error",
        _ => "upstream_client_error",
    }
}

fn redirect_kind(location: Option<&str>) -> Option<&'static str> {
    let location = location?;
    if location.contains("/users/login") {
        Some("redirect_login")
    } else if location.contains("/lost_cookie") {
        Some("redirect_lost_cookie")
    } else if location.contains("/auth_error") {
        Some("redirect_auth_error")
    } else if location.contains("/timeout_error") {
        Some("redirect_timeout")
    } else {
        None
    }
}

/// Resolves a same-origin, same-host `http://` -> `https://` upgrade, or
/// official AO3 alias/mirror redirect `Location` into
/// `(optional_upgraded_base_url, path_and_query)`.
pub(crate) fn redirect_target(location: &str, base: &str) -> Option<(Option<String>, String)> {
    let location = location.trim();
    if location.is_empty() || location.chars().any(char::is_control) {
        return None;
    }
    let has_http_scheme = location
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"http://"))
        || location
            .as_bytes()
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"https://"));
    if location.starts_with("/\\") || (!location.starts_with('/') && !has_http_scheme) {
        return None;
    }

    let base_url = Url::parse(base.trim()).ok()?;
    if !matches!(base_url.scheme(), "http" | "https")
        || !base_url.username().is_empty()
        || base_url.password().is_some()
    {
        return None;
    }
    let base_host = base_url.host_str()?;

    let target = if location.starts_with('/') {
        base_url.join(location).ok()?
    } else {
        Url::parse(location).ok()?
    };
    if !matches!(target.scheme(), "http" | "https")
        || !target.username().is_empty()
        || target.password().is_some()
    {
        return None;
    }
    let target_host = target.host_str()?;

    let base_origin = base_url.origin();
    let target_origin = target.origin();
    let same_host_https_upgrade = base_url.scheme() == "http"
        && target.scheme() == "https"
        && base_host == target_host
        && base_url.port() == target.port();
    let official_ao3_mirror_redirect = consts::is_official_ao3_host(base_host)
        && consts::is_official_ao3_host(target_host)
        && !(base_url.scheme() == "https" && target.scheme() == "http")
        && base_url.port().is_none()
        && target.port().is_none();
    let upgraded_base = if target_origin == base_origin {
        None
    } else if same_host_https_upgrade || official_ao3_mirror_redirect {
        Some(target_origin.ascii_serialization())
    } else {
        return None;
    };

    let path_and_query = match target.query() {
        Some(query) => format!("{}?{query}", target.path()),
        None => target.path().to_string(),
    };
    Some((upgraded_base, path_and_query))
}

/// `application/x-www-form-urlencoded` body from ordered pairs.
pub fn form_urlencode(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                percent_encode(k, SpaceMode::Plus),
                percent_encode(v, SpaceMode::Plus)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}
