//! Password login, token refresh, and pre-login CSRF/redirect handling.

use crate::client::{Response, redirect_target};
use crate::consts;
use crate::crypto::SecretString;
use crate::diag::sanitize_redirect_target;
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::parser::parse::{csrf_token_from_html, flash_message};
use crate::time::now_secs;

use super::csrf;
use super::{AccountSession, SessionState, SessionTokenRefreshResult};

/// Maximum same-origin redirects followed while loading `/users/login`.
const MAX_LOGIN_REDIRECTS: usize = 5;

impl AccountSession {
    pub async fn login_password(
        &mut self,
        username: &str,
        password: SecretString,
    ) -> Result<SessionState> {
        let username = username.trim();
        if username.is_empty() {
            return Err(Ao3Error::Validation("AO3 username is empty".into()));
        }
        if password.is_empty() {
            return Err(Ao3Error::Validation("AO3 password is empty".into()));
        }
        self.authenticate_password(username, &password, true).await
    }

    /// Obtains a fresh AO3 session cookie + CSRF token (trying Devise `remember_user_token`
    /// first to avoid login rate limits, falling back to stored credentials, or refreshing
    /// the CSRF token via `/token_dispenser.json` for cookie-imported sessions).
    pub async fn refresh_token(&mut self) -> Result<SessionTokenRefreshResult> {
        if !self.ao3_username.is_empty()
            && self.client.jar().has_remember_token()
            && self.try_remember_me_recovery().await?
        {
            return Ok(SessionTokenRefreshResult {
                ok: true,
                refreshed_session: true,
                ao3_username: Some(self.ao3_username.clone()),
                state: self.state,
                message: format!(
                    "Refreshed AO3 session via remember token for {}",
                    self.ao3_username
                ),
                verified_at: self.verified_at,
            });
        }

        if let Some(password) = self.stored_password.clone() {
            let login = self
                .ao3_login
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| self.ao3_username.clone());
            if login.is_empty() {
                return Err(Ao3Error::LoggedOut);
            }
            self.authenticate_password(&login, &password, false).await?;
            let _ = self.fetch_csrf().await;
            return Ok(SessionTokenRefreshResult {
                ok: true,
                refreshed_session: true,
                ao3_username: (!self.ao3_username.is_empty()).then(|| self.ao3_username.clone()),
                state: self.state,
                message: format!("Obtained a new AO3 session token for {}", self.ao3_username),
                verified_at: self.verified_at,
            });
        }

        if self.ao3_username.is_empty() || !self.client.jar().is_complete() {
            return Err(Ao3Error::LoggedOut);
        }

        self.csrf = None;
        self.fetch_csrf().await?;
        self.state = SessionState::Active;
        self.verified_at = Some(now_secs());
        Ok(SessionTokenRefreshResult {
            ok: true,
            refreshed_session: false,
            ao3_username: Some(self.ao3_username.clone()),
            state: self.state,
            message: format!("Refreshed AO3 CSRF token for {}", self.ao3_username),
            verified_at: self.verified_at,
        })
    }

    /// Attempts to re-mint `_otwarchive_session` + CSRF using AO3's 3-month
    /// Devise `remember_user_token` cookie without hitting `POST /users/login`.
    async fn try_remember_me_recovery(&mut self) -> Result<bool> {
        if self.ao3_username.is_empty() || !self.client.jar().has_remember_token() {
            return Ok(false);
        }
        match self.probe().await {
            Ok(SessionState::Active) if self.client.jar().is_complete() => {
                if self.csrf.is_none() {
                    let _ = self.fetch_csrf().await;
                }
                self.state = SessionState::Active;
                self.verified_at = Some(now_secs());
                Ok(true)
            }
            Ok(_) => Ok(false),
            Err(err @ (Ao3Error::RateLimited { .. } | Ao3Error::BlockedByEdge { .. })) => Err(err),
            Err(_) => Ok(false),
        }
    }

    async fn authenticate_password(
        &mut self,
        login: &str,
        password: &SecretString,
        wipe_on_error: bool,
    ) -> Result<SessionState> {
        let snapshot = if wipe_on_error {
            None
        } else {
            Some((
                self.ao3_username.clone(),
                self.ao3_login.clone(),
                self.stored_password.clone(),
                self.client.jar().clone(),
                self.csrf.clone(),
                self.pseuds.clone(),
                self.verified_at,
                self.state,
                self.captured_user_agent.clone(),
            ))
        };

        let restore_or_wipe = |sess: &mut Self, set_blocked: bool| {
            if let Some((u, l, p, j, c, ps, v, st, ua)) = snapshot {
                sess.ao3_username = u;
                sess.ao3_login = l;
                sess.stored_password = p;
                sess.client.set_jar(j);
                sess.csrf = c;
                sess.pseuds = ps;
                sess.verified_at = v;
                sess.state = st;
                sess.captured_user_agent = ua;
                if sess.captured_user_agent.is_none() {
                    sess.client.clear_solver_user_agent();
                }
                sess.sync_user_agent();
            } else {
                sess.wipe();
                if set_blocked {
                    sess.state = SessionState::Blocked;
                }
            }
        };

        self.ao3_username = login.to_string();
        self.clear_captured_user_agent();
        self.sync_user_agent();
        self.csrf = None;
        self.pseuds.clear();
        self.client.set_jar(Jar::new());
        self.state = SessionState::LoggedOut;

        let token = match self.fetch_pre_login_csrf().await {
            Ok(token) => token,
            Err(err) => {
                let blocked = matches!(err, Ao3Error::BlockedByEdge { .. });
                restore_or_wipe(self, blocked);
                return Err(err);
            }
        };

        let response = match self.post_login_form(login, password.expose(), &token).await {
            Ok(resp) => resp,
            Err(err) => {
                restore_or_wipe(self, false);
                return Err(err);
            }
        };

        match response.status {
            200 => {
                let message = flash_message(&response.body)
                    .unwrap_or_else(|| "login rejected by upstream".to_string());
                restore_or_wipe(self, false);
                Err(Ao3Error::LoginRejected(message))
            }
            302 | 303 => match self.classify_login_redirect(&response).await {
                Ok(state) => {
                    self.ao3_login = Some(login.to_string());
                    self.stored_password = Some(password.clone());
                    Ok(state)
                }
                Err(err) => {
                    restore_or_wipe(self, false);
                    Err(err)
                }
            },
            429 => {
                restore_or_wipe(self, false);
                Err(Ao3Error::RateLimited {
                    retry_after: response.retry_after,
                })
            }
            403 | 503 => {
                restore_or_wipe(self, true);
                Err(Ao3Error::BlockedByEdge {
                    status: response.status,
                })
            }
            status => {
                restore_or_wipe(self, false);
                Err(Ao3Error::UpstreamChanged(format!(
                    "login returned HTTP {status}"
                )))
            }
        }
    }

    /// Obtains a pre-login CSRF token + `_otwarchive_session` cookie.
    ///
    /// Prefers AO3's lightweight `GET /token_dispenser.json` (`HomeController#token_dispenser`,
    /// which works unauthenticated and avoids scraping HTML), falling back to
    /// `GET /users/login` HTML if the JSON endpoint is unavailable.
    async fn fetch_pre_login_csrf(&mut self) -> Result<String> {
        match self
            .client
            .get_with_timeout(consts::TOKEN_PATH, consts::TOKEN_TIMEOUT)
            .await
        {
            Ok(resp) => match resp.status {
                200 => {
                    if let Some(token) = csrf::parse_token_dispenser_body(&resp.body) {
                        return Ok(token);
                    }
                }
                429 => {
                    return Err(Ao3Error::RateLimited {
                        retry_after: resp.retry_after,
                    });
                }
                403 | 503 => {
                    return Err(Ao3Error::BlockedByEdge {
                        status: resp.status,
                    });
                }
                _ => {}
            },
            Err(err @ Ao3Error::RateLimited { .. }) => return Err(err),
            Err(_) => {}
        }

        let login_page = self.fetch_login_page().await?;
        csrf_token_from_html(&login_page.body).ok_or(Ao3Error::CsrfMissing)
    }

    /// Fetches `/users/login`, following bounded same-origin, `http->https`, or
    /// official AO3 mirror redirects (such as HTTP 301/307/308) while keeping any
    /// cookies set along the way.
    async fn fetch_login_page(&mut self) -> Result<Response> {
        let mut path = consts::LOGIN_PATH.to_string();
        for hop in 0..=MAX_LOGIN_REDIRECTS {
            let page = self.client.get(&path).await?;
            match page.status {
                200 => return Ok(page),
                301 | 302 | 303 | 307 | 308 => {
                    if hop == MAX_LOGIN_REDIRECTS {
                        return Err(Ao3Error::UpstreamChanged(format!(
                            "login page exceeded redirect limit (HTTP {})",
                            page.status
                        )));
                    }
                    path = self.apply_login_redirect(
                        page.status,
                        page.location.as_deref(),
                        "login page",
                    )?;
                }
                429 => {
                    return Err(Ao3Error::RateLimited {
                        retry_after: page.retry_after,
                    });
                }
                403 | 503 => {
                    return Err(Ao3Error::BlockedByEdge {
                        status: page.status,
                    });
                }
                status => {
                    return Err(Ao3Error::UpstreamChanged(format!(
                        "login page returned HTTP {status}"
                    )));
                }
            }
        }
        Err(Ao3Error::UpstreamChanged(
            "login page exceeded redirect limit".into(),
        ))
    }

    /// Submits the login form, following bounded method-preserving 307/308
    /// same-origin or official AO3 mirror redirects if upstream issues one.
    async fn post_login_form(
        &mut self,
        login: &str,
        password: &str,
        token: &str,
    ) -> Result<Response> {
        let mut path = consts::LOGIN_PATH.to_string();
        for hop in 0..=2 {
            let response = self
                .client
                .post_form(
                    &path,
                    &[
                        ("user[login]", login),
                        ("user[password]", password),
                        ("user[remember_me]", "1"),
                        ("authenticity_token", token),
                    ],
                )
                .await?;
            if matches!(response.status, 307 | 308) {
                if hop == 2 {
                    return Err(Ao3Error::UpstreamChanged(format!(
                        "login POST exceeded redirect limit (HTTP {})",
                        response.status
                    )));
                }
                path = self.apply_login_redirect(
                    response.status,
                    response.location.as_deref(),
                    "login POST",
                )?;
                continue;
            }
            return Ok(response);
        }
        Err(Ao3Error::UpstreamChanged(
            "login POST exceeded redirect limit".into(),
        ))
    }

    pub(super) fn apply_login_redirect(
        &mut self,
        status: u16,
        location: Option<&str>,
        context: &str,
    ) -> Result<String> {
        let Some(location) = location else {
            return Err(Ao3Error::UpstreamChanged(format!(
                "{context} returned HTTP {status} without Location header"
            )));
        };
        let Some((upgraded_base, next_path)) = redirect_target(location, self.client.base_url())
        else {
            return Err(Ao3Error::UpstreamChanged(format!(
                "{context} redirected off-origin (HTTP {status} -> {})",
                sanitize_redirect_target(location)
            )));
        };
        if let Some(new_base) = upgraded_base {
            self.client.set_base_url(&new_base);
        }
        Ok(next_path)
    }
}
