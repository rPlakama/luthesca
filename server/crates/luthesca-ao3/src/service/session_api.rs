//! Account session lifecycle endpoints: cookie import, login, logout, ping, and token refresh.

use crate::config::Ao3Config;
use crate::cookie_file::parse_cookie_file;
use crate::crypto::SecretString;
use crate::error::{Ao3Error, Result};
use crate::session::{SessionPingResult, SessionStatus, SessionTokenRefreshResult};
use crate::solver::SolverMode;

use super::Ao3Service;

impl Ao3Service {
    /// Imports cookies (Netscape `cookies.txt`, Cookie-Editor JSON, or raw `Cookie:` header),
    /// resolves the AO3 username (using FlareSolverr when enabled if not supplied),
    /// and persists encrypted for `account_id`.
    pub async fn import_cookies(
        &self,
        account_id: i64,
        username_hint: Option<&str>,
        cookie_text: &str,
    ) -> Result<SessionStatus> {
        let cfg = self.ensure_enabled()?;
        let imported = parse_cookie_file(cookie_text)?;
        self.reset_solver_session(&cfg).await;
        let mut resolved_hint = username_hint
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if resolved_hint.is_none()
            && SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled()
            && let Some(resp) = self
                .try_solve_get_with_cookies(
                    Some(account_id),
                    "/",
                    &imported.jar.active_pairs(),
                    &cfg,
                    false,
                )
                .await
            && resp.status == 200
        {
            resolved_hint = crate::parser::parse::logged_in_account_from_html(&resp.body);
        }

        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        let _state = sess
            .import_jar(resolved_hint.as_deref(), imported.jar)
            .await?;
        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
            .await?;
        self.clear_handoff_store(account_id).await?;
        Ok(sess.status())
    }

    /// Logs in with AO3 username + password and stores the encrypted AO3
    /// session + credentials for this Luthesca `account_id`.
    ///
    /// When FlareSolverr is enabled, runs login through FlareSolverr first so
    /// Cloudflare challenges are solved transparently.
    pub async fn login_password(
        &self,
        account_id: i64,
        username: &str,
        password: SecretString,
    ) -> Result<SessionStatus> {
        let cfg = self.ensure_enabled()?;
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Err(Ao3Error::Validation("AO3 username is empty".into()));
        }
        if password.is_empty() {
            return Err(Ao3Error::Validation("AO3 password is empty".into()));
        }

        let sess_arc = self.get_or_load_session(account_id).await?;
        if SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled()
            && let Some(status) = self
                .try_login_via_solver(account_id, trimmed, password.clone(), &cfg)
                .await?
        {
            return Ok(status);
        }

        self.ensure_solver_clearance(account_id).await;
        let status = {
            let mut sess = sess_arc.lock().await;
            let _state = sess.login_password(trimmed, password).await?;
            sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                .await?;
            self.clear_handoff_store(account_id).await?;
            sess.status()
        };
        self.reset_solver_session(&cfg).await;
        Ok(status)
    }

    async fn try_login_via_solver(
        &self,
        account_id: i64,
        login: &str,
        password: SecretString,
        cfg: &Ao3Config,
    ) -> Result<Option<SessionStatus>> {
        for attempt in 0..2 {
            // Start each attempt from a clean browser session so stale AO3
            // cookies cannot conflict with the freshly parsed form CSRF token.
            self.reset_solver_session(cfg).await;
            let Some(page) = self
                .try_solve_get_with_cookies(None, crate::consts::LOGIN_PATH, &[], cfg, attempt > 0)
                .await
            else {
                return Ok(None);
            };
            if page.status == 429 {
                return Err(Ao3Error::RateLimited {
                    retry_after: page.retry_after,
                });
            }
            if page.status != 200 {
                return Ok(None);
            }
            let Some(csrf) = crate::parser::parse::csrf_token_from_html(&page.body) else {
                return Ok(None);
            };
            let pre_cookies: Vec<(String, String)> = page
                .set_cookies
                .iter()
                .filter_map(|line| {
                    let first = line.split(';').next()?.trim();
                    let (k, v) = first.split_once('=')?;
                    Some((k.trim().to_string(), v.trim().to_string()))
                })
                .collect();
            let form_body = crate::client::form_urlencode(&[
                ("user[login]", login),
                ("user[password]", password.expose()),
                ("user[remember_me]", "1"),
                ("authenticity_token", &csrf),
            ]);
            let Some((post_resp, solution_url)) = self
                .try_solve_post_with_cookies(
                    None,
                    crate::consts::LOGIN_PATH,
                    &form_body,
                    &pre_cookies,
                    cfg,
                    true,
                )
                .await
            else {
                return Ok(None);
            };
            if post_resp.status == 429 {
                return Err(Ao3Error::RateLimited {
                    retry_after: post_resp.retry_after,
                });
            }

            let applied = {
                let sess_arc = self.get_or_load_session(account_id).await?;
                let mut sess = sess_arc.lock().await;
                match sess.apply_solver_login(login, password.clone(), &post_resp, &solution_url) {
                    Ok(_) => {
                        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                            .await?;
                        self.clear_handoff_store(account_id).await?;
                        Ok(Some(sess.status()))
                    }
                    Err(err) => Err(err),
                }
            };
            match applied {
                Ok(status) => return Ok(status),
                Err(Ao3Error::CsrfExpired) if attempt == 0 => {
                    tracing::info!(
                        account_id,
                        "AO3 FlareSolverr login CSRF mismatch; retrying with a fresh browser session"
                    );
                    continue;
                }
                Err(Ao3Error::CsrfExpired) => return Ok(None),
                Err(err) => return Err(err),
            }
        }
        Ok(None)
    }

    /// Wipes local AO3 session and stored credentials for `account_id`
    /// (sending a best-effort `DELETE /users/logout` to AO3 for password-logged-in sessions).
    pub async fn logout(&self, account_id: i64) -> Result<SessionStatus> {
        let cfg = self.config();
        let status = {
            let sess_arc = self.get_or_load_session(account_id).await?;
            let mut sess = sess_arc.lock().await;
            sess.logout_remote_best_effort().await;
            sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                .await?;
            self.clear_handoff_store(account_id).await?;
            sess.status()
        };
        self.reset_solver_session(&cfg).await;
        Ok(status)
    }

    /// Actively pings AO3 to check whether the stored account session is connected.
    /// Routes through FlareSolverr first whenever FlareSolverr is enabled.
    pub async fn ping_session(
        &self,
        account_id: i64,
    ) -> Result<(SessionPingResult, SessionStatus)> {
        let cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;

        let handoff_active = sess_arc.lock().await.uses_captured_user_agent();
        if !handoff_active && SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            let username_opt = {
                let sess = sess_arc.lock().await;
                if sess.ao3_username().is_empty()
                    || (!sess.client().jar().is_complete()
                        && !sess.client().jar().has_remember_token())
                {
                    None
                } else {
                    Some(sess.ao3_username().to_string())
                }
            };
            if let Some(username) = username_opt {
                let path = format!(
                    "/users/{}/subscriptions",
                    crate::parser::parse::percent_encode(
                        &username,
                        crate::parser::parse::SpaceMode::Percent20,
                    )
                );
                if let Some(resp) = self.try_solve_get(Some(account_id), &path, &cfg).await {
                    let mut sess = sess_arc.lock().await;
                    let ping = sess.classify_ping_response(&resp, resp.latency_ms);
                    if ping.ok {
                        let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
                        let _ = self.sync_handoff_store(account_id, &sess).await;
                    }
                    let status = sess.status();
                    return Ok((ping, status));
                }
            }
        }

        let mut sess = sess_arc.lock().await;
        let ping = sess.ping().await;
        if ping.ok {
            let _ = sess.save_to_db(self.db.pool(), self.cipher.as_ref()).await;
            let _ = self.sync_handoff_store(account_id, &sess).await;
        }
        let status = sess.status();
        Ok((ping, status))
    }

    /// Refreshes the AO3 session token (using FlareSolverr first when enabled,
    /// re-minting via `remember_user_token` or stored credentials, or fetching a
    /// fresh CSRF token for cookie-imported sessions).
    pub async fn refresh_token(
        &self,
        account_id: i64,
    ) -> Result<(SessionTokenRefreshResult, SessionStatus)> {
        let cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;

        let handoff_active = sess_arc.lock().await.uses_captured_user_agent();
        if !handoff_active && SolverMode::parse_str(&cfg.flaresolverr_mode).is_enabled() {
            let (username, has_remember, stored_creds) = {
                let sess = sess_arc.lock().await;
                (
                    sess.ao3_username().to_string(),
                    sess.client().jar().has_remember_token(),
                    sess.stored_login_credentials(),
                )
            };

            if !username.is_empty() {
                let path = if has_remember {
                    format!(
                        "/users/{}/subscriptions",
                        crate::parser::parse::percent_encode(
                            &username,
                            crate::parser::parse::SpaceMode::Percent20,
                        )
                    )
                } else {
                    crate::consts::TOKEN_PATH.to_string()
                };
                if let Some(resp) = self.try_solve_get(Some(account_id), &path, &cfg).await {
                    if resp.status == 200 {
                        let token = if path == crate::consts::TOKEN_PATH {
                            let raw_json = crate::solver::extract_json_body(&resp.body);
                            serde_json::from_str::<serde_json::Value>(&raw_json)
                                .ok()
                                .and_then(|v| v.get("token")?.as_str().map(str::to_string))
                        } else {
                            crate::parser::parse::csrf_token_from_html(&resp.body)
                        };
                        let mut sess = sess_arc.lock().await;
                        sess.mark_token_refreshed(token);
                        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
                            .await?;
                        self.sync_handoff_store(account_id, &sess).await?;
                        let status = sess.status();
                        let res = SessionTokenRefreshResult {
                            ok: true,
                            refreshed_session: has_remember,
                            ao3_username: Some(username.clone()),
                            state: status.state,
                            message: if has_remember {
                                format!("Refreshed AO3 session via remember token for {username}")
                            } else {
                                format!("Refreshed AO3 CSRF token for {username}")
                            },
                            verified_at: status.verified_at,
                        };
                        return Ok((res, status));
                    } else if let Some((login, pw)) = stored_creds
                        && let Some(status) = self
                            .try_login_via_solver(account_id, &login, pw, &cfg)
                            .await?
                    {
                        let res = SessionTokenRefreshResult {
                            ok: true,
                            refreshed_session: true,
                            ao3_username: status.ao3_username.clone(),
                            state: status.state,
                            message: format!(
                                "Obtained a new AO3 session token for {}",
                                status.ao3_username.as_deref().unwrap_or(&login)
                            ),
                            verified_at: status.verified_at,
                        };
                        return Ok((res, status));
                    }
                }
            }
        }

        self.ensure_solver_clearance(account_id).await;
        let mut sess = sess_arc.lock().await;
        let result = sess.refresh_token().await?;
        sess.save_to_db(self.db.pool(), self.cipher.as_ref())
            .await?;
        self.sync_handoff_store(account_id, &sess).await?;
        let status = sess.status();
        Ok((result, status))
    }
}
