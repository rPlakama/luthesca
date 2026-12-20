//! FlareSolverr-first read transport with direct-HTTP fallback (matching AO3Instance).
//!
//! When FlareSolverr is enabled on the server, read `GET`s go through local
//! FlareSolverr first (serialized via `solver_lock`, carrying the signed-in
//! user's AO3 session cookies when present) and capture `cf_clearance` +
//! matched browser `User-Agent` so direct writes and fallbacks ride on the
//! clearance. If FlareSolverr is off or unreachable, reads fall back to the
//! direct `Ao3Client`.

use std::sync::Arc;

use crate::client::Response;
use crate::config::Ao3Config;
use crate::diag::sanitize_path;
use crate::error::Result;
use crate::session::SessionState;
use crate::solver::{Solver, SolverMode};
use crate::time::now_secs;

use super::Ao3Service;
use super::mirrors::RequestLane;

/// Clearance lifetime (30 minutes) matching Cloudflare's typical `cf_clearance` window.
const CLEARANCE_TTL_SECS: i64 = 30 * 60;

/// Cached [`Solver`] bound to one FlareSolverr config + AO3 mirror origin, so
/// its named browser session state survives across requests on the same mirror
/// and resets automatically when the admin switches AO3 mirrors.
pub(super) struct CachedSolver {
    url: String,
    allow_remote: bool,
    mode: SolverMode,
    base_url: String,
    solver: Arc<Solver>,
}

impl Ao3Service {
    pub(super) fn solver_client(&self, cfg: &Ao3Config) -> Result<(Arc<Solver>, bool)> {
        let url = cfg
            .flaresolverr_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        let allow_remote = cfg.flaresolverr_allow_remote;
        let mode = SolverMode::parse_str(&cfg.flaresolverr_mode);
        let base_url = cfg.normalized_base_url();
        let mut mirror_changed = false;
        {
            let cache = self.solver_cache.lock();
            if let Some(cached) = cache.as_ref() {
                if cached.url == url
                    && cached.allow_remote == allow_remote
                    && cached.mode == mode
                    && cached.base_url == base_url
                {
                    return Ok((Arc::clone(&cached.solver), false));
                }
                mirror_changed = cached.base_url != base_url;
            }
        }
        let solver = Arc::new(Solver::from_config(cfg)?);
        *self.solver_cache.lock() = Some(CachedSolver {
            url,
            allow_remote,
            mode,
            base_url,
            solver: Arc::clone(&solver),
        });
        Ok((solver, mirror_changed))
    }

    /// Resets the named FlareSolverr browser session (login, logout, or cookie
    /// import) so no stale AO3 identity remains in the browser.
    pub(crate) async fn reset_solver_session(&self, cfg: &Ao3Config) {
        if !SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            return;
        }
        if let Ok((solver, _)) = self.solver_client(cfg) {
            solver.reset_session().await;
        }
    }

    /// Ensures the account session has fresh Cloudflare clearance when
    /// FlareSolverr is enabled, so direct write POST/DELETEs don't get 403'd.
    pub(crate) async fn ensure_solver_clearance(&self, account_id: i64) {
        let cfg = self.config();
        if !SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            return;
        }
        let needs_clearance = match self.get_or_load_session(account_id).await {
            Ok(sess_arc) => {
                let mut sess = sess_arc.lock().await;
                if sess.uses_captured_user_agent() {
                    return;
                }
                if !sess.client().has_active_clearance()
                    && let Some((ua, cookie_hdr, expires_at)) =
                        self.anon_client.lock().await.clearance_snapshot()
                {
                    sess.client_mut()
                        .set_clearance(&ua, &cookie_hdr, expires_at);
                }
                !sess.client().has_active_clearance()
            }
            Err(_) => false,
        };
        if needs_clearance {
            let _ = self.try_solve_get(Some(account_id), "/", &cfg).await;
        }
    }

    pub(crate) async fn fetch_get(&self, account_id: Option<i64>, path: &str) -> Result<Response> {
        self.fetch_get_lane(RequestLane::Actions, account_id, path)
            .await
    }

    /// Executes an AO3 `GET` routed through the mirror assigned to `lane`.
    ///
    /// - [`RequestLane::Search`] and [`RequestLane::Work`] run anonymously on their
    ///   dedicated mirrors (with independent per-mirror spacing and cooldown-aware
    ///   failover). If a work or page triggers a restricted/login redirect and
    ///   `account_id` is present, the request automatically escalates to
    ///   [`RequestLane::Actions`] using the signed-in session.
    /// - [`RequestLane::Actions`] runs on the primary `base_url` with full session
    ///   cookies, auto-refresh, and FlareSolverr clearance.
    pub(crate) async fn fetch_get_lane(
        &self,
        lane: RequestLane,
        account_id: Option<i64>,
        path: &str,
    ) -> Result<Response> {
        if lane == RequestLane::Actions {
            return self.fetch_get_actions(account_id, path).await;
        }

        let cfg = self.config();
        let primary_origin = cfg.normalized_base_url();
        let candidates = self.mirror_pool.ordered_candidates(&cfg, lane);
        let spacing = cfg.min_spacing();
        let solver_ua = self.solver_user_agent.read().clone();

        let mut last_resp: Option<Response> = None;
        let mut last_err: Option<crate::error::Ao3Error> = None;

        for (idx, origin) in candidates.iter().enumerate() {
            let result = if origin.eq_ignore_ascii_case(&primary_origin) {
                let mut anon = self.anon_client.lock().await;
                anon.get(path).await
            } else {
                let client_arc = self.mirror_pool.client_for_origin(
                    origin,
                    spacing,
                    &self.error_sink,
                    solver_ua.as_deref(),
                )?;
                let mut client = client_arc.lock().await;
                client.get(path).await
            };

            match result {
                Ok(resp) => {
                    if account_id.is_some() && is_expired_session_redirect(&resp, path) {
                        tracing::info!(
                            lane = lane.as_str(),
                            mirror = %origin,
                            path = %sanitize_path(path),
                            "AO3 mirror returned auth/restricted redirect; escalating to signed-in actions mirror"
                        );
                        return self.fetch_get_actions(account_id, path).await;
                    }
                    if resp.status == 403 || resp.status == 429 || resp.status >= 500 {
                        self.mirror_pool.record_failure(
                            origin,
                            Some(resp.status),
                            resp.retry_after,
                            Some(&format!("HTTP {}", resp.status)),
                        );
                        tracing::warn!(
                            lane = lane.as_str(),
                            mirror = %origin,
                            status = resp.status,
                            retry_after = ?resp.retry_after,
                            path = %sanitize_path(path),
                            attempt = idx + 1,
                            total_mirrors = candidates.len(),
                            "AO3 read mirror unavailable; trying fallback mirror"
                        );
                        last_resp = Some(resp);
                        continue;
                    }
                    self.mirror_pool.record_success(origin, resp.status);
                    return Ok(resp);
                }
                Err(err) => {
                    let retry_after = match &err {
                        crate::error::Ao3Error::RateLimited { retry_after } => *retry_after,
                        _ => None,
                    };
                    let status_hint = match &err {
                        crate::error::Ao3Error::RateLimited { .. } => Some(429),
                        crate::error::Ao3Error::BlockedByEdge { status, .. } => Some(*status),
                        _ => None,
                    };
                    self.mirror_pool.record_failure(
                        origin,
                        status_hint,
                        retry_after,
                        Some(&err.to_string()),
                    );
                    tracing::warn!(
                        lane = lane.as_str(),
                        mirror = %origin,
                        error = %err,
                        path = %sanitize_path(path),
                        attempt = idx + 1,
                        total_mirrors = candidates.len(),
                        "AO3 read mirror request failed; trying fallback mirror"
                    );
                    last_err = Some(err);
                }
            }
        }

        // If every direct read mirror was blocked/errored and FlareSolverr is enabled,
        // give the primary FlareSolverr path a final chance to solve the challenge.
        if SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled()
            && let Some(solved) = self.try_solve_get(account_id, path, &cfg).await
        {
            self.mirror_pool
                .record_success(&primary_origin, solved.status);
            return Ok(solved);
        }

        if let Some(resp) = last_resp {
            return Ok(resp);
        }
        Err(last_err.unwrap_or_else(|| {
            crate::error::Ao3Error::Http("all AO3 mirrors failed without response".into())
        }))
    }

    async fn fetch_get_actions(&self, account_id: Option<i64>, path: &str) -> Result<Response> {
        let primary_origin = self.config().normalized_base_url();
        if let Some(aid) = account_id {
            let needs_pre_refresh = match self.get_or_load_session(aid).await {
                Ok(sess_arc) => {
                    let sess = sess_arc.lock().await;
                    sess.can_auto_refresh() && !sess.client().jar().is_complete()
                }
                Err(_) => false,
            };
            if needs_pre_refresh {
                let _ = self.try_auto_refresh_session(aid).await;
            }
        }

        let resp = match self.fetch_get_once(account_id, path).await {
            Ok(r) => r,
            Err(err) => {
                self.mirror_pool.record_failure(
                    &primary_origin,
                    None,
                    None,
                    Some(&err.to_string()),
                );
                return Err(err);
            }
        };
        if let Some(aid) = account_id
            && is_expired_session_redirect(&resp, path)
            && self.try_auto_refresh_session(aid).await
        {
            tracing::info!(
                account_id = aid,
                mirror = %primary_origin,
                path = %sanitize_path(path),
                "AO3 cookie expired; obtained a new token and retrying request"
            );
            let retried = self.fetch_get_once(account_id, path).await?;
            self.record_actions_health(&primary_origin, &retried);
            return Ok(retried);
        }
        self.record_actions_health(&primary_origin, &resp);
        Ok(resp)
    }

    fn record_actions_health(&self, origin: &str, resp: &Response) {
        if resp.status == 403 || resp.status == 429 || resp.status >= 500 {
            self.mirror_pool.record_failure(
                origin,
                Some(resp.status),
                resp.retry_after,
                Some(&format!("HTTP {}", resp.status)),
            );
        } else {
            self.mirror_pool.record_success(origin, resp.status);
        }
    }

    async fn try_auto_refresh_session(&self, account_id: i64) -> bool {
        let Ok(sess_arc) = self.get_or_load_session(account_id).await else {
            return false;
        };
        let can_refresh = {
            let sess = sess_arc.lock().await;
            sess.can_auto_refresh()
        };
        if !can_refresh {
            return false;
        }
        match self.refresh_token(account_id).await {
            Ok(_) => true,
            Err(err) => {
                tracing::warn!(
                    account_id,
                    error = %err,
                    "automatic AO3 token refresh failed"
                );
                false
            }
        }
    }

    async fn fetch_get_once(&self, account_id: Option<i64>, path: &str) -> Result<Response> {
        let cfg = self.config();
        let mode = SolverMode::parse_str(&cfg.flaresolverr_mode);
        if let Some(aid) = account_id
            && let Ok(sess_arc) = self.get_or_load_session(aid).await
            && sess_arc.lock().await.uses_captured_user_agent()
        {
            match self.fetch_get_direct(account_id, path).await {
                Ok(resp) if resp.status != 403 => return Ok(resp),
                Ok(resp) if !mode.is_enabled() => return Ok(resp),
                Err(err) if !mode.is_enabled() => return Err(err),
                Ok(_) | Err(_) => {
                    if let Some(solved) = self.try_solve_get(account_id, path, &cfg).await {
                        return Ok(solved);
                    }
                    return self.fetch_get_direct(account_id, path).await;
                }
            }
        }
        if !mode.is_enabled() {
            return self.fetch_get_direct(account_id, path).await;
        }

        // FlareSolverr is the primary transport whenever enabled; only fall back
        // to direct HTTP if FlareSolverr is unreachable, throttled, errors out,
        // or returns an edge challenge the direct clearance path may survive.
        if let Some(solved) = self.try_solve_get(account_id, path, &cfg).await {
            if matches!(solved.status, 403 | 503)
                && let Ok(direct) = self.fetch_get_direct(account_id, path).await
            {
                return Ok(direct);
            }
            return Ok(solved);
        }
        self.fetch_get_direct(account_id, path).await
    }

    async fn fetch_get_direct(&self, account_id: Option<i64>, path: &str) -> Result<Response> {
        if let Some(aid) = account_id {
            let sess_arc = self.get_or_load_session(aid).await?;
            let mut sess = sess_arc.lock().await;
            if sess.state() != SessionState::LoggedOut && sess.client().jar().is_complete() {
                let resp = sess.client_mut().get(path).await?;
                sess.sync_csrf_from_response(&resp);
                if resp.jar_changed {
                    let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
                    let _ = self.sync_handoff_store(aid, &sess).await;
                }
                return Ok(resp);
            }
        }
        let mut anon = self.anon_client.lock().await;
        anon.get(path).await
    }

    pub(super) async fn try_solve_get(
        &self,
        account_id: Option<i64>,
        path: &str,
        cfg: &Ao3Config,
    ) -> Option<Response> {
        let cookies: Vec<(String, String)> = if let Some(aid) = account_id
            && let Ok(sess_arc) = self.get_or_load_session(aid).await
        {
            let sess = sess_arc.lock().await;
            if sess.state() != SessionState::LoggedOut
                && (sess.client().jar().is_complete() || sess.client().jar().has_remember_token())
            {
                sess.client().jar().active_pairs()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };
        self.try_solve_get_with_cookies(account_id, path, &cookies, cfg, false)
            .await
    }

    pub(super) async fn try_solve_get_with_cookies(
        &self,
        account_id: Option<i64>,
        path: &str,
        cookies: &[(String, String)],
        cfg: &Ao3Config,
        follow_up: bool,
    ) -> Option<Response> {
        self.try_solve_request(account_id, path, None, cookies, cfg, follow_up)
            .await
            .map(|(resp, _)| resp)
    }

    pub(super) async fn try_solve_post_with_cookies(
        &self,
        account_id: Option<i64>,
        path: &str,
        post_data: &str,
        cookies: &[(String, String)],
        cfg: &Ao3Config,
        follow_up: bool,
    ) -> Option<(Response, String)> {
        self.try_solve_request(account_id, path, Some(post_data), cookies, cfg, follow_up)
            .await
    }

    async fn try_solve_request(
        &self,
        account_id: Option<i64>,
        path: &str,
        post_data: Option<&str>,
        cookies: &[(String, String)],
        cfg: &Ao3Config,
        follow_up: bool,
    ) -> Option<(Response, String)> {
        let method = if post_data.is_some() { "POST" } else { "GET" };
        let (solver, mirror_changed) = match self.solver_client(cfg) {
            Ok(s) => s,
            Err(err) => {
                let mut gate = self.solver_gate.lock().await;
                gate.record_failure(&err.to_string());
                return None;
            }
        };

        {
            let mut gate = self.solver_gate.lock().await;
            let reservation = if follow_up {
                gate.check_and_reserve_followup()
            } else {
                gate.check_and_reserve()
            };
            if reservation.is_err() {
                tracing::debug!(
                    method,
                    path = %sanitize_path(path),
                    "FlareSolverr gate throttled solve; using direct transport"
                );
                return None;
            }
        }

        let base_url = cfg.normalized_base_url();
        let host = base_host(&base_url);
        let url = format!("{base_url}{path}");
        let outcome = {
            let _single_flight = self.solver_lock.lock().await;
            if mirror_changed {
                solver.reset_session().await;
            }
            match post_data {
                Some(data) => solver.solve_post(&url, data, cookies).await,
                None => solver.solve_get(&url, cookies).await,
            }
        };

        match outcome {
            Ok(outcome) => {
                {
                    let mut gate = self.solver_gate.lock().await;
                    gate.record_success(None);
                }

                let solution_host = base_host(&outcome.solution_url);
                let accept_solution_host = !solution_host.is_empty()
                    && solution_host != host
                    && crate::consts::is_official_ao3_host(&solution_host);
                let relevant_cookies: Vec<_> = outcome
                    .cookies
                    .iter()
                    .filter(|c| {
                        cookie_domain_matches(c.domain.as_deref(), &host)
                            || (accept_solution_host
                                && cookie_domain_matches(c.domain.as_deref(), &solution_host))
                    })
                    .collect();
                let cf_pairs: Vec<String> = relevant_cookies
                    .iter()
                    .filter(|c| matches!(c.name.as_str(), "cf_clearance" | "__cf_bm" | "_cfuvid"))
                    .map(|c| format!("{}={}", c.name, c.value.expose()))
                    .collect();
                let clearance_header = cf_pairs.join("; ");
                let trimmed_ua = outcome.user_agent.trim();
                let clearance_ua = (!trimmed_ua.is_empty()).then_some(trimmed_ua);
                let expires_at = now_secs().saturating_add(CLEARANCE_TTL_SECS);
                let fresh_clearance = (!clearance_header.is_empty())
                    .then_some(clearance_ua)
                    .flatten();

                if let Some(ua) = clearance_ua {
                    *self.solver_user_agent.write() = Some(ua.to_string());
                }
                {
                    let mut anon = self.anon_client.lock().await;
                    match fresh_clearance {
                        Some(ua) => anon.set_clearance(ua, &clearance_header, expires_at),
                        None => anon.clear_clearance(),
                    }
                    if let Some(ua) = clearance_ua {
                        anon.set_solver_user_agent(ua);
                    }
                }
                let sessions: Vec<_> = {
                    let map = self.sessions.lock().await;
                    map.values().cloned().collect()
                };
                for sess_arc in sessions {
                    let mut sess = sess_arc.lock().await;
                    if sess.uses_captured_user_agent() {
                        continue;
                    }
                    match fresh_clearance {
                        Some(ua) => {
                            sess.client_mut()
                                .set_clearance(ua, &clearance_header, expires_at)
                        }
                        None => sess.client_mut().clear_clearance(),
                    }
                    if let Some(ua) = clearance_ua {
                        sess.client_mut().set_solver_user_agent(ua);
                    }
                }

                let set_cookies: Vec<String> = relevant_cookies
                    .iter()
                    .map(|c| {
                        format!(
                            "{}={}; Path={}",
                            c.name,
                            c.value.expose(),
                            c.path.as_deref().unwrap_or("/")
                        )
                    })
                    .collect();

                let solution_url = outcome.solution_url;
                let redirected_to_auth = !path.starts_with(crate::consts::LOGIN_PATH)
                    && (solution_url.contains("/users/login")
                        || solution_url.contains("/lost_cookie")
                        || solution_url.contains("/auth_error"));
                let resp = Response {
                    status: if redirected_to_auth {
                        302
                    } else {
                        outcome.status
                    },
                    location: redirected_to_auth.then(|| solution_url.clone()),
                    retry_after: None,
                    body: outcome.html,
                    set_cookies,
                    jar_changed: false,
                    method: method.to_string(),
                    path: sanitize_path(path),
                    latency_ms: outcome.latency_ms,
                    server_header: None,
                    cf_ray: None,
                    content_type: Some("text/html".to_string()),
                };

                if let Some(aid) = account_id
                    && let Ok(sess_arc) = self.get_or_load_session(aid).await
                {
                    let mut sess = sess_arc.lock().await;
                    // Sync renewed AO3 session cookies returned by FlareSolverr back into the jar.
                    if method == "GET" && sess.state() != SessionState::LoggedOut {
                        let mut jar_updated = false;
                        for c in &relevant_cookies {
                            if matches!(
                                c.name.as_str(),
                                crate::consts::SESSION_COOKIE
                                    | crate::consts::CREDENTIALS_COOKIE
                                    | crate::consts::REMEMBER_COOKIE
                            ) && sess.client_mut().jar_mut().apply(&format!(
                                "{}={}; Path={}",
                                c.name,
                                c.value.expose(),
                                c.path.as_deref().unwrap_or("/")
                            )) {
                                jar_updated = true;
                            }
                        }
                        if jar_updated {
                            let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
                            let _ = self.sync_handoff_store(aid, &sess).await;
                        }
                    }
                    sess.sync_csrf_from_response(&resp);
                }

                Some((resp, solution_url))
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    method,
                    path = %sanitize_path(path),
                    "AO3 FlareSolverr request failed; falling back to direct HTTP"
                );
                let mut gate = self.solver_gate.lock().await;
                gate.record_failure(&err.to_string());
                None
            }
        }
    }
}

fn base_host(base_url: &str) -> String {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    host.to_ascii_lowercase()
}

fn cookie_domain_matches(domain: Option<&str>, host: &str) -> bool {
    let Some(domain) = domain else {
        return true;
    };
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

fn is_expired_session_redirect(resp: &Response, requested_path: &str) -> bool {
    if requested_path.starts_with(crate::consts::LOGIN_PATH) {
        return false;
    }
    resp.is_redirect()
        && (resp.location_contains("/users/login")
            || resp.location_contains("/lost_cookie")
            || resp.location_contains("/auth_error"))
}

#[cfg(test)]
#[path = "solver_fetch_tests.rs"]
mod tests;
