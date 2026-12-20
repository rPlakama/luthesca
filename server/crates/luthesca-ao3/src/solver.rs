//! Optional, loopback-guarded FlareSolverr client for Cloudflare 403/503
//! challenge pages on reads/searches ONLY.
//!
//! Never used for AO3 writes. Cookies returned by the browser (`cf_clearance`,
//! `__cf_bm`) are wrapped in [`SecretString`] so `Debug` prints `[redacted]`.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{Ao3Config, is_loopback_host, split_host_port};
use crate::consts;
use crate::crypto::SecretString;
use crate::diag::redact_message;
use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

/// FlareSolverr escapes HTML inside JSON, so the wire body can be several times
/// `MAX_BODY_BYTES`.
const MAX_SOLVER_WIRE_BYTES: usize = consts::MAX_BODY_BYTES * 4;

/// Named browser session reused across requests when the FlareSolverr server
/// advertises session support. Keeping one browser alive between the GET and
/// POST of a login (and across ordinary reads) preserves Cloudflare clearance
/// and CSRF/session cookies coherently instead of solving from scratch.
const FLARESOLVERR_SESSION_ID: &str = "luthesca-ao3";

/// Operating mode for optional FlareSolverr fallback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolverMode {
    #[default]
    Off,
    Auto,
    On,
}

impl SolverMode {
    pub fn parse_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "on" | "enabled" | "true" => Self::On,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Auto => "auto",
            Self::On => "on",
        }
    }

    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

/// Result of a FlareSolverr liveness probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolverStatus {
    pub mode: SolverMode,
    pub reachable: bool,
    pub version: Option<String>,
    pub checked_at: i64,
}

/// Diagnostics snapshot for FlareSolverr cooldown, budget, and reachability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolverDiagnostics {
    pub mode: SolverMode,
    pub configured_url: String,
    pub allow_remote: bool,
    pub reachable: bool,
    pub version: Option<String>,
    pub solves_last_hour: usize,
    pub hourly_budget: usize,
    pub cooldown_remaining_secs: u64,
    pub last_error: Option<String>,
}

/// One cookie returned by FlareSolverr. `Debug` never prints the value.
pub struct SolverCookie {
    pub name: String,
    pub value: SecretString,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub expires: Option<f64>,
    pub http_only: bool,
    pub secure: bool,
}

impl fmt::Debug for SolverCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SolverCookie")
            .field("name", &self.name)
            .field("value", &"[redacted]")
            .field("domain", &self.domain)
            .field("path", &self.path)
            .field("expires", &self.expires)
            .field("http_only", &self.http_only)
            .field("secure", &self.secure)
            .finish()
    }
}

/// Result of a successful FlareSolverr read solve.
pub struct SolveOutcome {
    pub status: u16,
    pub html: String,
    pub cookies: Vec<SolverCookie>,
    pub user_agent: String,
    pub solution_url: String,
    pub latency_ms: u64,
}

impl fmt::Debug for SolveOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SolveOutcome")
            .field("status", &self.status)
            .field("html_len", &self.html.len())
            .field("cookie_count", &self.cookies.len())
            .field("user_agent", &self.user_agent)
            .field("solution_url", &self.solution_url)
            .field("latency_ms", &self.latency_ms)
            .finish()
    }
}

/// Validates a FlareSolverr origin URL and enforces the loopback guard unless
/// `allow_remote` is explicitly enabled.
pub fn validate_solver_url(raw: &str, allow_remote: bool) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or_else(|| {
            Ao3Error::Config(format!(
                "flaresolverr_url must start with http:// or https://: {trimmed:?}"
            ))
        })?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err(Ao3Error::Config("flaresolverr_url has empty host".into()));
    }
    if authority.contains('@') {
        return Err(Ao3Error::Config(
            "flaresolverr_url must not contain embedded credentials".into(),
        ));
    }
    let (host, _port) = split_host_port("flaresolverr_url", authority)?;
    if host.trim().is_empty() {
        return Err(Ao3Error::Config("flaresolverr_url has empty host".into()));
    }
    if !allow_remote && !is_loopback_host(host) {
        return Err(Ao3Error::SsrfBlocked(format!(
            "FlareSolverr host {host:?} is not loopback (set flaresolverr_allow_remote=true to override)"
        )));
    }
    Ok(trimmed.to_string())
}

/// Returns true when an HTTP response looks like a Cloudflare edge challenge
/// page eligible for read-only FlareSolverr fallback.
pub fn is_cloudflare_challenge(
    status: u16,
    body: &str,
    server_header: Option<&str>,
    cf_ray: Option<&str>,
) -> bool {
    if !matches!(status, 403 | 503) {
        return false;
    }
    if cf_ray.is_some() {
        return true;
    }
    if server_header.is_some_and(|s| s.to_ascii_lowercase().contains("cloudflare")) {
        return true;
    }
    body.contains("Just a moment...")
        || body.contains("cf-browser-verification")
        || body.contains("challenge-platform")
        || body.contains("Checking your browser")
}

/// Extracts raw JSON from either a direct JSON response or Chromium's
/// HTML-wrapped `<pre>{...}</pre>` document returned by FlareSolverr.
pub fn extract_json_body(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return trimmed.to_string();
    }
    let doc = scraper::Html::parse_document(body);
    let Ok(selector) = scraper::Selector::parse("pre") else {
        return trimmed.to_string();
    };
    doc.select(&selector)
        .next()
        .map(|node| node.text().collect::<String>().trim().to_string())
        .unwrap_or_else(|| trimmed.to_string())
}

/// Loopback-guarded FlareSolverr HTTP client (read-only: `request.get` only).
pub struct Solver {
    http: reqwest::Client,
    endpoint: String,
    probe_timeout: Duration,
    max_timeout_ms: u64,
    mode: SolverMode,
    sessions_probed: AtomicBool,
    sessions_supported: AtomicBool,
    session_ready: AtomicBool,
    session_lock: tokio::sync::Mutex<()>,
}

impl Solver {
    pub fn from_config(config: &Ao3Config) -> Result<Self> {
        let mode = SolverMode::parse_str(&config.flaresolverr_mode);
        Self::new(
            &config.flaresolverr_url,
            config.flaresolverr_allow_remote,
            mode,
        )
    }

    pub fn new(url: &str, allow_remote: bool, mode: SolverMode) -> Result<Self> {
        let origin = validate_solver_url(url, allow_remote)?;
        let http = reqwest::Client::builder()
            .timeout(consts::FLARESOLVERR_SOLVE_TIMEOUT)
            .no_proxy()
            .build()
            .map_err(|e| Ao3Error::Http(format!("build solver client: {e}")))?;
        Ok(Self {
            http,
            endpoint: format!("{origin}/v1"),
            probe_timeout: consts::FLARESOLVERR_PROBE_TIMEOUT,
            max_timeout_ms: consts::FLARESOLVERR_MAX_TIMEOUT_MS,
            mode,
            sessions_probed: AtomicBool::new(false),
            sessions_supported: AtomicBool::new(false),
            session_ready: AtomicBool::new(false),
            session_lock: tokio::sync::Mutex::new(()),
        })
    }

    pub fn mode(&self) -> SolverMode {
        self.mode
    }

    /// Liveness + version probe. Never fatal and never touches AO3.
    pub async fn probe(&self) -> SolverStatus {
        let mut status = SolverStatus {
            mode: self.mode,
            reachable: false,
            version: None,
            checked_at: now_secs(),
        };
        if !self.mode.is_enabled() {
            return status;
        }
        let Some(api) = self.fetch_sessions_list().await else {
            return status;
        };
        if api.status.as_deref() == Some("error") {
            return status;
        }
        self.apply_sessions(&api);
        status.reachable = true;
        status.version = api.version;
        status.checked_at = now_secs();
        status
    }

    async fn fetch_sessions_list(&self) -> Option<ApiResponse> {
        let response = self
            .http
            .post(&self.endpoint)
            .timeout(self.probe_timeout)
            .json(&json!({"cmd": "sessions.list"}))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = response.text().await.ok()?;
        serde_json::from_str::<ApiResponse>(&body).ok()
    }

    fn apply_sessions(&self, api: &ApiResponse) {
        self.sessions_probed.store(true, Ordering::Relaxed);
        match api.sessions.as_ref() {
            Some(sessions) => {
                self.sessions_supported.store(true, Ordering::Relaxed);
                let exists = sessions.iter().any(|s| s == FLARESOLVERR_SESSION_ID);
                self.session_ready.store(exists, Ordering::Relaxed);
            }
            None => {
                self.sessions_supported.store(false, Ordering::Relaxed);
                self.session_ready.store(false, Ordering::Relaxed);
            }
        }
    }

    /// Destroys the named browser session (if any) so the next request starts
    /// with a fresh cookie jar. Used on login, cookie import, and logout so a
    /// stale AO3 session in the browser cannot poison the next identity.
    pub async fn reset_session(&self) {
        if !self.mode.is_enabled() {
            return;
        }
        let _guard = self.session_lock.lock().await;
        self.ensure_probed_unlocked().await;
        if !self.sessions_supported.load(Ordering::Relaxed) {
            return;
        }
        if !self.session_ready.swap(false, Ordering::Relaxed) {
            return;
        }
        let _ = self
            .http
            .post(&self.endpoint)
            .timeout(self.probe_timeout)
            .json(&json!({
                "cmd": "sessions.destroy",
                "session": FLARESOLVERR_SESSION_ID,
            }))
            .send()
            .await;
    }

    async fn ensure_probed_unlocked(&self) {
        if self.sessions_probed.load(Ordering::Relaxed) {
            return;
        }
        if let Some(api) = self.fetch_sessions_list().await {
            if api.status.as_deref() == Some("error") {
                return;
            }
            self.apply_sessions(&api);
        }
    }

    async fn ensure_session(&self) -> Option<&'static str> {
        let _guard = self.session_lock.lock().await;
        self.ensure_probed_unlocked().await;
        if !self.sessions_supported.load(Ordering::Relaxed) {
            return None;
        }
        if self.session_ready.load(Ordering::Relaxed) {
            return Some(FLARESOLVERR_SESSION_ID);
        }
        let response = self
            .http
            .post(&self.endpoint)
            .timeout(consts::FLARESOLVERR_SOLVE_TIMEOUT)
            .json(&json!({
                "cmd": "sessions.create",
                "session": FLARESOLVERR_SESSION_ID,
            }))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = response.text().await.ok()?;
        let api: ApiResponse = serde_json::from_str(&body).ok()?;
        if api.status.as_deref() == Some("error") {
            return None;
        }
        self.session_ready.store(true, Ordering::Relaxed);
        Some(FLARESOLVERR_SESSION_ID)
    }

    /// Solves one `GET` via FlareSolverr.
    pub async fn solve_get(&self, url: &str, cookies: &[(String, String)]) -> Result<SolveOutcome> {
        self.solve_request("request.get", url, None, cookies).await
    }

    /// Solves one form `POST` (`application/x-www-form-urlencoded`) via FlareSolverr.
    pub async fn solve_post(
        &self,
        url: &str,
        post_data: &str,
        cookies: &[(String, String)],
    ) -> Result<SolveOutcome> {
        self.solve_request("request.post", url, Some(post_data), cookies)
            .await
    }

    async fn solve_request(
        &self,
        cmd: &str,
        url: &str,
        post_data: Option<&str>,
        cookies: &[(String, String)],
    ) -> Result<SolveOutcome> {
        if !self.mode.is_enabled() {
            return Err(Ao3Error::Config("FlareSolverr is disabled".into()));
        }
        let mut payload = json!({
            "cmd": cmd,
            "url": url,
            "maxTimeout": self.max_timeout_ms,
            "disableMedia": true,
            "returnScreenshot": false,
        });
        if let Some(data) = post_data {
            payload["postData"] = serde_json::Value::String(data.to_string());
        }
        if !cookies.is_empty() {
            // Omit `domain` so Selenium's `add_cookie()` scopes cookies to the
            // post-redirect host (e.g. `ao3.org` → `archiveofourown.org`) instead
            // of throwing `invalid cookie domain: Cookie 'domain' mismatch`.
            // Also skip transient Cloudflare bot-management cookies that the
            // FlareSolverr browser owns itself.
            let wire: Vec<serde_json::Value> = cookies
                .iter()
                .filter(|(name, _)| !matches!(name.as_str(), "_cfuvid" | "__cf_bm"))
                .map(|(name, value)| json!({"name": name, "value": value}))
                .collect();
            if !wire.is_empty() {
                payload["cookies"] = serde_json::Value::Array(wire);
            }
        }
        self.execute_with_session(payload).await
    }

    async fn execute_with_session(&self, mut payload: serde_json::Value) -> Result<SolveOutcome> {
        let had_session = if let Some(session_id) = self.ensure_session().await {
            payload["session"] = serde_json::Value::String(session_id.to_string());
            true
        } else {
            false
        };
        match self.execute(&payload).await {
            Ok(outcome) => Ok(outcome),
            Err(err) if had_session && is_session_error(&err) => {
                // FlareSolverr restarted or evicted the browser session;
                // recreate it once and replay the same single request.
                self.session_ready.store(false, Ordering::Relaxed);
                if let Some(session_id) = self.ensure_session().await {
                    payload["session"] = serde_json::Value::String(session_id.to_string());
                } else if let Some(map) = payload.as_object_mut() {
                    map.remove("session");
                }
                self.execute(&payload).await
            }
            Err(err) => Err(err),
        }
    }

    async fn execute(&self, payload: &serde_json::Value) -> Result<SolveOutcome> {
        let started = Instant::now();
        let mut response = self
            .http
            .post(&self.endpoint)
            .json(payload)
            .send()
            .await
            .map_err(|err| {
                Ao3Error::Http(format!("solver request failed: {}", transport_detail(&err)))
            })?;
        let http_status = response.status();
        if !http_status.is_success() {
            let mut err_bytes = Vec::new();
            while let Ok(Some(chunk)) = response.chunk().await {
                let take = (8 * 1024usize).saturating_sub(err_bytes.len());
                if take == 0 {
                    break;
                }
                err_bytes.extend_from_slice(&chunk[..chunk.len().min(take)]);
            }
            let detail = serde_json::from_slice::<ApiResponse>(&err_bytes)
                .ok()
                .and_then(|api| api.message)
                .map(|m| m.trim().chars().take(240).collect::<String>())
                .filter(|m| !m.is_empty());
            return Err(Ao3Error::Http(match detail {
                Some(msg) => format!("solver answered HTTP {}: {msg}", http_status.as_u16()),
                None => format!("solver answered HTTP {}", http_status.as_u16()),
            }));
        }

        let mut bytes = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if bytes.len() + chunk.len() > MAX_SOLVER_WIRE_BYTES {
                        return Err(Ao3Error::UpstreamChanged(
                            "solver response exceeded wire body cap".into(),
                        ));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(err) => {
                    return Err(Ao3Error::Http(format!(
                        "solver read failed: {}",
                        transport_detail(&err)
                    )));
                }
            }
        }

        let api: ApiResponse = serde_json::from_slice(&bytes)
            .map_err(|_| Ao3Error::UpstreamChanged("solver returned malformed JSON".into()))?;
        if api.status.as_deref() == Some("error") {
            let msg = redact_message(&api.message.unwrap_or_default());
            return Err(Ao3Error::Http(format!("solver error: {msg}")));
        }
        let solution = api
            .solution
            .ok_or_else(|| Ao3Error::UpstreamChanged("solver returned no solution".into()))?;
        let html = solution.response.unwrap_or_default();
        if html.len() > consts::MAX_BODY_BYTES {
            return Err(Ao3Error::UpstreamChanged(
                "solver HTML exceeded body cap".into(),
            ));
        }
        let solution_url = solution.url.unwrap_or_default();
        if solution_url.starts_with("chrome-error://") {
            return Err(Ao3Error::Http(
                "solver browser could not reach upstream".into(),
            ));
        }

        Ok(SolveOutcome {
            status: solution.status.unwrap_or(200),
            html,
            cookies: solution
                .cookies
                .unwrap_or_default()
                .into_iter()
                .map(Into::into)
                .collect(),
            user_agent: solution.user_agent.unwrap_or_default(),
            solution_url,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }
}

/// Tracks FlareSolverr rolling hourly budget, hard cooldowns, and last status.
pub struct SolverGate {
    solves: VecDeque<Instant>,
    failure_until: Option<Instant>,
    hourly_budget: usize,
    min_cooldown: Duration,
    failure_cooldown: Duration,
    last_status: Option<SolverStatus>,
    last_error: Option<String>,
}

impl Default for SolverGate {
    fn default() -> Self {
        Self {
            solves: VecDeque::new(),
            failure_until: None,
            hourly_budget: consts::FLARESOLVERR_HOURLY_BUDGET,
            min_cooldown: consts::FLARESOLVERR_MIN_COOLDOWN,
            failure_cooldown: consts::FLARESOLVERR_FAILURE_COOLDOWN,
            last_status: None,
            last_error: None,
        }
    }
}

impl SolverGate {
    pub fn check_and_reserve(&mut self) -> Result<()> {
        self.reserve(false)
    }

    /// Reserves the immediate follow-up request of one browser interaction
    /// (for example the login POST reusing the login GET's browser session):
    /// the failure cooldown and hourly budget still apply, but the minimum
    /// spacing between independent solves does not block the pair.
    pub fn check_and_reserve_followup(&mut self) -> Result<()> {
        self.reserve(true)
    }

    fn reserve(&mut self, follow_up: bool) -> Result<()> {
        let now = Instant::now();
        self.prune(now);
        if let Some(until) = self.failure_until
            && now < until
        {
            let wait = until.duration_since(now).as_secs().saturating_add(1);
            return Err(Ao3Error::RateLimited {
                retry_after: Some(wait),
            });
        }
        if !follow_up && let Some(last) = self.solves.back().copied() {
            let ready_at = last + self.min_cooldown;
            if now < ready_at {
                let wait = ready_at.duration_since(now).as_secs().saturating_add(1);
                return Err(Ao3Error::RateLimited {
                    retry_after: Some(wait),
                });
            }
        }
        if self.solves.len() >= self.hourly_budget {
            let wait = self
                .solves
                .front()
                .map(|oldest| {
                    3_600u64
                        .saturating_sub(now.duration_since(*oldest).as_secs())
                        .max(1)
                })
                .unwrap_or(60);
            return Err(Ao3Error::RateLimited {
                retry_after: Some(wait),
            });
        }
        self.solves.push_back(now);
        Ok(())
    }

    pub fn record_success(&mut self, status: Option<SolverStatus>) {
        self.failure_until = None;
        self.last_error = None;
        if let Some(s) = status {
            self.last_status = Some(s);
        }
    }

    pub fn record_failure(&mut self, error: &str) {
        self.failure_until = Some(Instant::now() + self.failure_cooldown);
        self.last_error = Some(redact_message(error));
    }

    pub fn set_status(&mut self, status: SolverStatus) {
        self.last_status = Some(status);
    }

    pub fn diagnostics(&mut self, cfg: &Ao3Config) -> SolverDiagnostics {
        let now = Instant::now();
        self.prune(now);
        let min_ready = self.solves.back().map(|last| *last + self.min_cooldown);
        let cooldown_remaining_secs = [self.failure_until, min_ready]
            .into_iter()
            .flatten()
            .filter(|until| now < *until)
            .max()
            .map(|until| until.duration_since(now).as_secs().saturating_add(1))
            .unwrap_or(0);
        SolverDiagnostics {
            mode: SolverMode::parse_str(&cfg.flaresolverr_mode),
            configured_url: cfg.flaresolverr_url.clone(),
            allow_remote: cfg.flaresolverr_allow_remote,
            reachable: self.last_status.as_ref().is_some_and(|s| s.reachable),
            version: self.last_status.as_ref().and_then(|s| s.version.clone()),
            solves_last_hour: self.solves.len(),
            hourly_budget: self.hourly_budget,
            cooldown_remaining_secs,
            last_error: self.last_error.clone(),
        }
    }

    fn prune(&mut self, now: Instant) {
        let window = Duration::from_secs(3_600);
        while let Some(front) = self.solves.front().copied() {
            if now.duration_since(front) > window {
                self.solves.pop_front();
            } else {
                break;
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct ApiResponse {
    status: Option<String>,
    message: Option<String>,
    version: Option<String>,
    sessions: Option<Vec<String>>,
    solution: Option<Solution>,
}

#[derive(Debug, Deserialize)]
struct Solution {
    url: Option<String>,
    status: Option<u16>,
    response: Option<String>,
    #[serde(rename = "userAgent")]
    user_agent: Option<String>,
    cookies: Option<Vec<RawCookie>>,
}

#[derive(Debug, Deserialize)]
struct RawCookie {
    name: String,
    value: String,
    domain: Option<String>,
    path: Option<String>,
    expires: Option<f64>,
    #[serde(default, rename = "httpOnly")]
    http_only: bool,
    #[serde(default)]
    secure: bool,
}

impl From<RawCookie> for SolverCookie {
    fn from(raw: RawCookie) -> Self {
        Self {
            name: raw.name,
            value: SecretString::new(raw.value),
            domain: raw.domain,
            path: raw.path,
            expires: raw.expires,
            http_only: raw.http_only,
            secure: raw.secure,
        }
    }
}

fn is_session_error(error: &Ao3Error) -> bool {
    match error {
        Ao3Error::Http(message) => message.to_ascii_lowercase().contains("session"),
        _ => false,
    }
}

fn transport_detail(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_body() {
        "body"
    } else {
        "transport"
    }
}

#[cfg(test)]
#[path = "solver_tests.rs"]
mod tests;
