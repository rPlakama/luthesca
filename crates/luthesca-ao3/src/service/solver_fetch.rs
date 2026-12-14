//! FlareSolverr-first read transport with direct-HTTP fallback (matching AO3Instance).
//!
//! When FlareSolverr is enabled on the server, read `GET`s go through local
//! FlareSolverr first (serialized via `solver_lock`, carrying the signed-in
//! user's AO3 session cookies when present) and capture `cf_clearance` +
//! matched browser `User-Agent` so direct writes and fallbacks ride on the
//! clearance. If FlareSolverr is off or unreachable, reads fall back to the
//! direct `Ao3Client`.

use crate::client::Response;
use crate::config::Ao3Config;
use crate::diag::sanitize_path;
use crate::error::Result;
use crate::session::SessionState;
use crate::solver::{Solver, SolverMode};
use crate::time::now_secs;

use super::Ao3Service;

/// Clearance lifetime (25 minutes) matching Cloudflare's typical `cf_clearance` window.
const CLEARANCE_TTL_SECS: i64 = 25 * 60;

impl Ao3Service {
    /// Ensures the account session has fresh Cloudflare clearance when
    /// FlareSolverr is enabled, so direct write POST/DELETEs don't get 403'd.
    pub(crate) async fn ensure_solver_clearance(&self, account_id: i64) {
        let cfg = self.config();
        if !SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            return;
        }
        let needs_clearance = match self.get_or_load_session(account_id).await {
            Ok(sess_arc) => {
                let sess = sess_arc.lock().await;
                !sess.client().has_active_clearance()
            }
            Err(_) => false,
        };
        if needs_clearance {
            let _ = self.try_solve_get(Some(account_id), "/", &cfg).await;
        }
    }

    pub(crate) async fn fetch_get(&self, account_id: Option<i64>, path: &str) -> Result<Response> {
        let cfg = self.config();
        let mode = SolverMode::parse_str(&cfg.flaresolverr_mode);
        if !mode.is_enabled() {
            return self.fetch_get_direct(account_id, path).await;
        }

        // Reuse active Cloudflare clearance via direct HTTP in `auto` mode so we
        // don't launch a fresh headless browser on every single AO3 page load.
        if mode == SolverMode::Auto && self.has_active_clearance(account_id).await {
            if let Ok(resp) = self.fetch_get_direct(account_id, path).await {
                if !is_challenge_response(&resp) {
                    return Ok(resp);
                }
                tracing::info!(
                    status = resp.status,
                    path = %sanitize_path(path),
                    "AO3 direct read hit challenge; re-solving via FlareSolverr"
                );
            }
        }

        if let Some(solved) = self.try_solve_get(account_id, path, &cfg).await {
            return Ok(solved);
        }
        self.fetch_get_direct(account_id, path).await
    }

    async fn has_active_clearance(&self, account_id: Option<i64>) -> bool {
        if let Some(aid) = account_id
            && let Ok(sess_arc) = self.get_or_load_session(aid).await
        {
            let sess = sess_arc.lock().await;
            if sess.client().has_active_clearance() {
                return true;
            }
        }
        let anon = self.anon_client.lock().await;
        anon.has_active_clearance()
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
                }
                return Ok(resp);
            }
        }
        let mut anon = self.anon_client.lock().await;
        anon.get(path).await
    }

    async fn try_solve_get(
        &self,
        account_id: Option<i64>,
        path: &str,
        cfg: &Ao3Config,
    ) -> Option<Response> {
        let solver = match Solver::from_config(cfg) {
            Ok(s) => s,
            Err(err) => {
                let mut gate = self.solver_gate.lock().await;
                gate.record_failure(&err.to_string());
                return None;
            }
        };

        let cookies: Vec<(String, String)> = if let Some(aid) = account_id
            && let Ok(sess_arc) = self.get_or_load_session(aid).await
        {
            let sess = sess_arc.lock().await;
            if sess.state() != SessionState::LoggedOut && sess.client().jar().is_complete() {
                sess.client().jar().active_pairs()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        let url = format!("{}{}", cfg.normalized_base_url(), path);
        let outcome = {
            let _single_flight = self.solver_lock.lock().await;
            solver.solve_get(&url, &cookies).await
        };

        match outcome {
            Ok(outcome) => {
                {
                    let mut gate = self.solver_gate.lock().await;
                    gate.record_success(None);
                }

                let cf_pairs: Vec<String> = outcome
                    .cookies
                    .iter()
                    .filter(|c| matches!(c.name.as_str(), "cf_clearance" | "__cf_bm"))
                    .map(|c| format!("{}={}", c.name, c.value.expose()))
                    .collect();
                let clearance_header = cf_pairs.join("; ");
                let trimmed_ua = outcome.user_agent.trim();
                let clearance_ua = (!trimmed_ua.is_empty()).then_some(trimmed_ua);
                let expires_at = now_secs().saturating_add(CLEARANCE_TTL_SECS);

                if let Some(ua) = clearance_ua
                    && (!clearance_header.is_empty() || outcome.status < 400)
                {
                    let mut anon = self.anon_client.lock().await;
                    anon.set_clearance(ua, &clearance_header, expires_at);
                }

                let set_cookies: Vec<String> = outcome
                    .cookies
                    .iter()
                    .map(|c| format!("{}={}; Path=/", c.name, c.value.expose()))
                    .collect();

                let resp = Response {
                    status: outcome.status,
                    location: None,
                    retry_after: None,
                    body: outcome.html,
                    set_cookies,
                    jar_changed: false,
                    method: "GET".to_string(),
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
                    if let Some(ua) = clearance_ua
                        && (!clearance_header.is_empty() || outcome.status < 400)
                    {
                        sess.client_mut()
                            .set_clearance(ua, &clearance_header, expires_at);
                    }
                    sess.sync_csrf_from_response(&resp);
                }

                Some(resp)
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    path = %sanitize_path(path),
                    "AO3 FlareSolverr solve_get failed; falling back to direct HTTP"
                );
                let mut gate = self.solver_gate.lock().await;
                gate.record_failure(&err.to_string());
                None
            }
        }
    }
}

fn is_challenge_response(resp: &Response) -> bool {
    if matches!(resp.status, 403 | 503 | 429) {
        return true;
    }
    let body = resp.body.as_str();
    body.contains("cf-browser-verification")
        || body.contains("Just a moment...")
        || body.contains("challenge-platform")
}
