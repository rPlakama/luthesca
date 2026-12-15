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
                let mut sess = sess_arc.lock().await;
                if !sess.client().has_active_clearance()
                    && let Some((ua, cookie_hdr, expires_at)) =
                        self.anon_client.lock().await.clearance_snapshot()
                {
                    sess.client_mut().set_clearance(&ua, &cookie_hdr, expires_at);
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

        let resp = self.fetch_get_once(account_id, path).await?;
        if let Some(aid) = account_id
            && is_expired_session_redirect(&resp, path)
            && self.try_auto_refresh_session(aid).await
        {
            tracing::info!(
                account_id = aid,
                path = %sanitize_path(path),
                "AO3 cookie expired; obtained a new token and retrying request"
            );
            return self.fetch_get_once(account_id, path).await;
        }
        Ok(resp)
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
        if !mode.is_enabled() {
            return self.fetch_get_direct(account_id, path).await;
        }

        // FlareSolverr is the primary transport whenever enabled; only fall back
        // to direct HTTP if FlareSolverr is unreachable or errors out.
        if let Some(solved) = self.try_solve_get(account_id, path, &cfg).await {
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
        self.try_solve_get_with_cookies(account_id, path, &cookies, cfg)
            .await
    }

    pub(super) async fn try_solve_get_with_cookies(
        &self,
        account_id: Option<i64>,
        path: &str,
        cookies: &[(String, String)],
        cfg: &Ao3Config,
    ) -> Option<Response> {
        self.try_solve_request(account_id, "GET", path, None, cookies, cfg)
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
    ) -> Option<(Response, String)> {
        self.try_solve_request(account_id, "POST", path, Some(post_data), cookies, cfg)
            .await
    }

    async fn try_solve_request(
        &self,
        account_id: Option<i64>,
        method: &str,
        path: &str,
        post_data: Option<&str>,
        cookies: &[(String, String)],
        cfg: &Ao3Config,
    ) -> Option<(Response, String)> {
        let solver = match Solver::from_config(cfg) {
            Ok(s) => s,
            Err(err) => {
                let mut gate = self.solver_gate.lock().await;
                gate.record_failure(&err.to_string());
                return None;
            }
        };

        let url = format!("{}{}", cfg.normalized_base_url(), path);
        let outcome = {
            let _single_flight = self.solver_lock.lock().await;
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

                let cf_pairs: Vec<String> = outcome
                    .cookies
                    .iter()
                    .filter(|c| matches!(c.name.as_str(), "cf_clearance" | "__cf_bm" | "_cfuvid"))
                    .map(|c| format!("{}={}", c.name, c.value.expose()))
                    .collect();
                let clearance_header = cf_pairs.join("; ");
                let trimmed_ua = outcome.user_agent.trim();
                let clearance_ua = (!trimmed_ua.is_empty()).then_some(trimmed_ua);
                let expires_at = now_secs().saturating_add(CLEARANCE_TTL_SECS);

                if let Some(ua) = clearance_ua {
                    *self.solver_user_agent.write() = Some(ua.to_string());
                    if !clearance_header.is_empty() || outcome.status < 400 {
                        let mut anon = self.anon_client.lock().await;
                        anon.set_clearance(ua, &clearance_header, expires_at);
                    } else {
                        let mut anon = self.anon_client.lock().await;
                        anon.set_solver_user_agent(ua);
                    }
                    let sessions: Vec<_> = {
                        let map = self.sessions.lock().await;
                        map.values().cloned().collect()
                    };
                    for sess_arc in sessions {
                        let mut sess = sess_arc.lock().await;
                        if !clearance_header.is_empty() || outcome.status < 400 {
                            sess.client_mut()
                                .set_clearance(ua, &clearance_header, expires_at);
                        } else {
                            sess.client_mut().set_solver_user_agent(ua);
                        }
                    }
                }

                let set_cookies: Vec<String> = outcome
                    .cookies
                    .iter()
                    .map(|c| format!("{}={}; Path=/", c.name, c.value.expose()))
                    .collect();

                let solution_url = outcome.solution_url;
                let redirected_to_auth = !path.starts_with(crate::consts::LOGIN_PATH)
                    && (solution_url.contains("/users/login")
                        || solution_url.contains("/lost_cookie"));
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
                    if let Some(ua) = clearance_ua
                        && (!clearance_header.is_empty() || outcome.status < 400)
                    {
                        sess.client_mut()
                            .set_clearance(ua, &clearance_header, expires_at);
                    }
                    // Sync renewed AO3 session cookies returned by FlareSolverr back into the jar.
                    if method == "GET" && sess.state() != SessionState::LoggedOut {
                        let mut jar_updated = false;
                        for c in &outcome.cookies {
                            if matches!(
                                c.name.as_str(),
                                crate::consts::SESSION_COOKIE
                                    | crate::consts::CREDENTIALS_COOKIE
                                    | crate::consts::REMEMBER_COOKIE
                            ) && sess
                                .client_mut()
                                .jar_mut()
                                .apply(&format!("{}={}; Path=/", c.name, c.value.expose()))
                            {
                                jar_updated = true;
                            }
                        }
                        if jar_updated {
                            let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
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

fn is_expired_session_redirect(resp: &Response, requested_path: &str) -> bool {
    if requested_path.starts_with(crate::consts::LOGIN_PATH) {
        return false;
    }
    resp.is_redirect()
        && (resp.location_contains("/users/login") || resp.location_contains("/lost_cookie"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::config::Ao3Config;
    use crate::crypto::{PlaintextTestCipher, SecretString};
    use crate::db::Ao3Db;

    use super::*;

    async fn spawn_mock_http(responses: Vec<String>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for resp in responses {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn expired_cookie_auto_refreshes_token_and_retries_request() {
        let token_a = r#"{"token":"tok-a"}"#;
        let token_b = r#"{"token":"tok-b"}"#;
        let token_json = r#"{"token":"csrf-auto-2"}"#;
        let search_html = r#"<html><body><h2 class="heading">Search Results</h2></body></html>"#;

        let base_url = spawn_mock_http(vec![
            // 1-2. Initial login_password (GET /token_dispenser.json, POST /users/login)
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_a.len(), token_a),
            "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=expired-sess; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 3. User searches -> AO3 rejects expired cookie with 302 /users/login
            "HTTP/1.1 302 Found\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 4-6. Luthesca auto-refreshes token (GET /token_dispenser.json, POST /users/login, GET /token_dispenser.json)
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_b.len(), token_b),
            "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=fresh-sess; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_json.len(), token_json),
            // 7. Luthesca auto-retries the search -> 200 OK
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", search_html.len(), search_html),
        ])
        .await;

        let db = Ao3Db::open_in_memory().await.unwrap();
        let cfg = Ao3Config {
            enabled: true,
            base_url,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };
        let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher)).unwrap();

        let status = svc
            .login_password(7, "alice", SecretString::new("pw123"))
            .await
            .unwrap();
        assert_eq!(status.state, SessionState::Active);
        assert!(status.has_stored_credentials);

        // User searches -> expired cookie -> auto-refresh -> auto-retry succeeds!
        let resp = svc
            .fetch_get(Some(7), "/works/search?work_search[query]=test")
            .await
            .unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains("Search Results"));

        // Verify the refreshed session cookie was persisted to SQLite.
        let sess_arc = svc.get_or_load_session(7).await.unwrap();
        let sess = sess_arc.lock().await;
        assert_eq!(
            sess.client().jar().get("_otwarchive_session"),
            Some("fresh-sess")
        );
    }
}
