//! Session validation, ping classification, solver login, pseuds, and logout.

use std::time::Instant;

use crate::client::{Response, redirect_target};
use crate::consts;
use crate::crypto::SecretString;
use crate::diag::sanitize_redirect_target;
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::parser::parse::{
    SpaceMode, csrf_token_from_html, flash_message, logged_in_account_from_html, percent_decode,
    percent_encode,
};
use crate::parser::pseuds::{self, Pseud};
use crate::time::now_secs;

use super::{AccountSession, SessionPingResult, SessionState};

impl AccountSession {
    pub async fn ensure_active(&mut self) -> Result<SessionState> {
        if self.state == SessionState::Active
            && self.csrf.is_some()
            && self.client.jar().is_complete()
        {
            return Ok(SessionState::Active);
        }
        if !self.ao3_username.is_empty() && self.client.jar().is_complete() {
            match self.finish_validation().await {
                Ok(SessionState::Active) => return Ok(SessionState::Active),
                Ok(SessionState::LoggedOut | SessionState::SessionIncomplete)
                | Err(Ao3Error::LoggedOut | Ao3Error::SessionIncomplete)
                    if self.can_auto_refresh() =>
                {
                    let _ = self.refresh_token().await?;
                    return Ok(self.state);
                }
                other => return other,
            }
        }
        if self.can_auto_refresh() {
            let _ = self.refresh_token().await?;
            return Ok(self.state);
        }
        Ok(self.state)
    }

    /// Actively pings AO3 to verify that the stored account session is reachable
    /// and authenticated, without wiping stored cookies on transient failures.
    pub async fn ping(&mut self) -> SessionPingResult {
        let started = Instant::now();
        if self.ao3_username.is_empty() || !self.client.jar().is_complete() {
            return SessionPingResult {
                ok: false,
                ao3_username: (!self.ao3_username.is_empty()).then(|| self.ao3_username.clone()),
                state: self.state,
                status_code: None,
                latency_ms: 0,
                message: "No AO3 account cookies configured. Import cookies or sign in first."
                    .into(),
                verified_at: self.verified_at,
            };
        }

        let path = format!(
            "/users/{}/subscriptions",
            percent_encode(&self.ao3_username, SpaceMode::Percent20)
        );
        let response = match self.client.get(&path).await {
            Ok(resp) => resp,
            Err(err) => {
                let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                return SessionPingResult {
                    ok: false,
                    ao3_username: Some(self.ao3_username.clone()),
                    state: self.state,
                    status_code: None,
                    latency_ms,
                    message: format!("Could not reach AO3: {err}"),
                    verified_at: self.verified_at,
                };
            }
        };
        let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if response.jar_changed {
            self.csrf = None;
        }
        let result = self.classify_ping_response(&response, latency_ms);
        if result.ok {
            let _ = self.ensure_pseuds().await;
        }
        result
    }

    /// Classifies a `GET /users/{username}/subscriptions` response (from either
    /// FlareSolverr or direct HTTP) into a [`SessionPingResult`].
    pub fn classify_ping_response(
        &mut self,
        response: &Response,
        latency_ms: u64,
    ) -> SessionPingResult {
        match response.status {
            200 => {
                if let Some(token) = csrf_token_from_html(&response.body) {
                    self.csrf = Some(SecretString::new(token));
                }
                self.state = SessionState::Active;
                self.verified_at = Some(now_secs());
                SessionPingResult {
                    ok: true,
                    ao3_username: Some(self.ao3_username.clone()),
                    state: self.state,
                    status_code: Some(200),
                    latency_ms,
                    message: format!("Connected to AO3 as {}", self.ao3_username),
                    verified_at: self.verified_at,
                }
            }
            302 | 303 => {
                let msg = if response.location_contains("/lost_cookie") {
                    "AO3 reported missing session cookies (/lost_cookie). Re-import cookies if needed."
                } else if response.location_contains("/users/login") {
                    "AO3 redirected to login — stored cookies were not accepted. Re-import cookies if needed."
                } else {
                    "AO3 returned an unexpected redirect while checking the account."
                };
                SessionPingResult {
                    ok: false,
                    ao3_username: Some(self.ao3_username.clone()),
                    state: self.state,
                    status_code: Some(response.status),
                    latency_ms,
                    message: msg.into(),
                    verified_at: self.verified_at,
                }
            }
            429 => SessionPingResult {
                ok: false,
                ao3_username: Some(self.ao3_username.clone()),
                state: self.state,
                status_code: Some(429),
                latency_ms,
                message: "AO3 rate limited the check (HTTP 429). Try again shortly.".into(),
                verified_at: self.verified_at,
            },
            403 | 503 => SessionPingResult {
                ok: false,
                ao3_username: Some(self.ao3_username.clone()),
                state: self.state,
                status_code: Some(response.status),
                latency_ms,
                message: format!(
                    "AO3 edge/Cloudflare blocked the check (HTTP {}).",
                    response.status
                ),
                verified_at: self.verified_at,
            },
            status => SessionPingResult {
                ok: false,
                ao3_username: Some(self.ao3_username.clone()),
                state: self.state,
                status_code: Some(status),
                latency_ms,
                message: format!("AO3 returned HTTP {status} during account check."),
                verified_at: self.verified_at,
            },
        }
    }

    /// Applies a FlareSolverr `POST /users/login` response (where the browser
    /// already followed redirects) to this account session.
    pub fn apply_solver_login(
        &mut self,
        login: &str,
        password: SecretString,
        response: &Response,
        solution_url: &str,
    ) -> Result<SessionState> {
        let mut jar = Jar::new();
        for cookie in &response.set_cookies {
            let name = cookie.split('=').next().unwrap_or_default().trim();
            if matches!(
                name,
                consts::SESSION_COOKIE | consts::CREDENTIALS_COOKIE | consts::REMEMBER_COOKIE
            ) {
                jar.apply(cookie);
            }
        }
        if solution_url.contains("/auth_error") {
            return Err(Ao3Error::CsrfExpired);
        }
        if solution_url.contains("/change_password") {
            return Err(Ao3Error::PasswordChangeRequired);
        }
        if solution_url.contains("/lost_cookie") {
            return Err(Ao3Error::SessionIncomplete);
        }
        if solution_url.contains("/users/login") || !jar.is_complete() {
            let message = flash_message(&response.body)
                .unwrap_or_else(|| "login rejected by upstream".to_string());
            return Err(Ao3Error::LoginRejected(message));
        }

        let detected_user = logged_in_account_from_html(&response.body)
            .or_else(|| {
                let path = solution_url
                    .split_once("://")
                    .and_then(|(_, rest)| rest.split_once('/'))
                    .map(|(_, p)| format!("/{p}"))
                    .unwrap_or_else(|| solution_url.to_string());
                let bare = path.split(['?', '#']).next().unwrap_or(&path);
                let segs: Vec<&str> = bare.split('/').filter(|s| !s.is_empty()).collect();
                match segs.as_slice() {
                    ["users", u] if *u != "login" => percent_decode(u),
                    _ => None,
                }
            })
            .unwrap_or_else(|| login.trim().to_string());

        self.ao3_username = detected_user;
        self.ao3_login = Some(login.trim().to_string());
        self.stored_password = Some(password);
        self.client.set_jar(jar);
        self.csrf = csrf_token_from_html(&response.body).map(SecretString::new);
        self.clear_captured_user_agent();
        self.sync_user_agent();
        self.state = SessionState::Active;
        self.verified_at = Some(now_secs());
        Ok(SessionState::Active)
    }

    pub(crate) fn stored_login_credentials(&self) -> Option<(String, SecretString)> {
        let password = self.stored_password.clone()?;
        let login = self
            .ao3_login
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.ao3_username.clone());
        (!login.is_empty()).then_some((login, password))
    }

    pub(crate) fn mark_token_refreshed(&mut self, token: Option<String>) {
        if let Some(tok) = token {
            self.csrf = Some(SecretString::new(tok));
        }
        self.state = SessionState::Active;
        self.verified_at = Some(now_secs());
    }

    pub fn logout_local(&mut self) {
        self.wipe();
    }

    /// Sends a best-effort `DELETE /users/logout` to AO3 for password-logged-in
    /// sessions (leaving browser cookie-imported sessions untouched), then
    /// unconditionally wipes local cookies and stored credentials.
    pub async fn logout_remote_best_effort(&mut self) {
        if self.has_stored_credentials() && self.client.jar().is_complete() {
            if self.csrf.is_none() {
                let _ = self.fetch_csrf().await;
            }
            if let Ok(token) = self.csrf_token().map(str::to_string) {
                let _ = self
                    .client
                    .delete_with_csrf(consts::LOGOUT_PATH, &token)
                    .await;
            }
        }
        self.wipe();
    }

    pub async fn ensure_pseuds(&mut self) -> Result<&[Pseud]> {
        if !self.pseuds.is_empty() {
            return Ok(&self.pseuds);
        }
        let path = format!(
            "/users/{}/pseuds",
            percent_encode(&self.ao3_username, SpaceMode::Percent20)
        );
        let response = self.client.get(&path).await?;
        self.sync_csrf_from_response(&response);
        match response.status {
            200 => {
                pseuds::ensure_pseuds_page(&response.body)?;
                let mut found = pseuds::parse_pseuds(&response.body);
                if let Some(default) = pseuds::default_pseud(&response.body) {
                    found.retain(|p| p.id != default.id);
                    found.insert(0, default);
                }
                if found.is_empty() {
                    return Err(Ao3Error::Validation(
                        "AO3 did not show a pseud for this account".into(),
                    ));
                }
                self.pseuds = found;
                Ok(&self.pseuds)
            }
            302 | 303 if response.location_contains("/users/login") => Err(Ao3Error::LoggedOut),
            302 | 303 if response.location_contains("/auth_error") => Err(Ao3Error::CsrfExpired),
            429 => Err(Ao3Error::RateLimited {
                retry_after: response.retry_after,
            }),
            403 | 503 => Err(Ao3Error::BlockedByEdge {
                status: response.status,
            }),
            status => Err(Ao3Error::UpstreamChanged(format!(
                "pseuds page returned HTTP {status}"
            ))),
        }
    }

    pub(super) async fn discover_username_from_jar(
        &mut self,
        jar: &Jar,
    ) -> Result<(String, Option<String>)> {
        let saved_jar = self.client.jar().clone();
        self.client.set_jar(jar.clone());
        let result = self.client.get("/").await;
        self.client.set_jar(saved_jar);
        let response = result?;
        if response.status == 429 {
            return Err(Ao3Error::RateLimited {
                retry_after: response.retry_after,
            });
        }
        if response.status != 200 {
            return Err(Ao3Error::Validation(format!(
                "could not detect AO3 login from cookie file (HTTP {}) — provide your AO3 username to save without a live check",
                response.status
            )));
        }
        let username = logged_in_account_from_html(&response.body).ok_or_else(|| {
            Ao3Error::Validation(
                "could not detect AO3 username from cookie file — provide username explicitly"
                    .into(),
            )
        })?;
        let csrf = csrf_token_from_html(&response.body);
        Ok((username, csrf))
    }

    async fn finish_validation(&mut self) -> Result<SessionState> {
        let probed = self.probe().await?;
        if probed != SessionState::Active {
            return Ok(probed);
        }
        if self.csrf.is_some() {
            self.state = SessionState::Active;
            self.verified_at = Some(now_secs());
            return Ok(SessionState::Active);
        }
        match self.fetch_csrf().await {
            Ok(()) => {
                self.state = SessionState::Active;
                self.verified_at = Some(now_secs());
                Ok(SessionState::Active)
            }
            Err(err) => {
                // Never wipe stored cookies on transient/upstream failures; preserve
                // the saved session so the user can test with Ping Account.
                self.state = SessionState::Imported;
                self.csrf = None;
                Err(err)
            }
        }
    }

    pub(super) async fn probe(&mut self) -> Result<SessionState> {
        let path = format!(
            "/users/{}/subscriptions",
            percent_encode(&self.ao3_username, SpaceMode::Percent20)
        );
        let response = match self.client.get(&path).await {
            Ok(resp) => resp,
            Err(err) => {
                self.state = SessionState::Imported;
                self.csrf = None;
                return Err(err);
            }
        };
        if response.jar_changed {
            self.csrf = None;
        }
        let state = match response.status {
            200 => {
                if let Some(token) = csrf_token_from_html(&response.body) {
                    self.csrf = Some(SecretString::new(token));
                }
                SessionState::Active
            }
            302 | 303 => {
                if response.location_contains("/lost_cookie") {
                    SessionState::SessionIncomplete
                } else if response.location_contains("/users/login") {
                    SessionState::LoggedOut
                } else {
                    self.state = SessionState::Imported;
                    self.csrf = None;
                    return Err(Ao3Error::UpstreamChanged(format!(
                        "probe redirected to {:?}",
                        response.location
                    )));
                }
            }
            429 => {
                return Err(Ao3Error::RateLimited {
                    retry_after: response.retry_after,
                });
            }
            403 | 503 => {
                self.csrf = None;
                return Err(Ao3Error::BlockedByEdge {
                    status: response.status,
                });
            }
            status => {
                self.state = SessionState::Imported;
                self.csrf = None;
                return Err(Ao3Error::UpstreamChanged(format!(
                    "probe returned HTTP {status}"
                )));
            }
        };
        if matches!(
            state,
            SessionState::SessionIncomplete | SessionState::LoggedOut
        ) {
            // Preserve stored cookies (sessions do not auto-expire locally);
            // surface the probe outcome without wiping the jar.
            self.csrf = None;
            return Ok(state);
        }
        self.state = state;
        if self.state == SessionState::Active && self.csrf.is_none() {
            self.state = SessionState::Imported;
        }
        Ok(state)
    }

    pub(super) async fn classify_login_redirect(
        &mut self,
        response: &Response,
    ) -> Result<SessionState> {
        let Some(location) = response.location.as_deref() else {
            self.wipe();
            return Err(Ao3Error::UpstreamChanged(
                "login redirect carried no Location".into(),
            ));
        };
        let Some((upgraded_base, path_and_query)) =
            redirect_target(location, self.client.base_url())
        else {
            self.wipe();
            return Err(Ao3Error::UpstreamChanged(format!(
                "login redirected off-origin to {}",
                sanitize_redirect_target(location)
            )));
        };
        if let Some(new_base) = upgraded_base {
            self.client.set_base_url(&new_base);
        }
        let path = path_and_query
            .split(['?', '#'])
            .next()
            .unwrap_or(&path_and_query);
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        match segments.as_slice() {
            ["auth_error"] => {
                self.wipe();
                Err(Ao3Error::CsrfExpired)
            }
            ["lost_cookie"] => {
                self.wipe();
                Err(Ao3Error::SessionIncomplete)
            }
            ["users", "login"] => {
                self.wipe();
                Err(Ao3Error::LoginRejected("login rejected by upstream".into()))
            }
            ["users", _login, "change_password"] => {
                self.wipe();
                Err(Ao3Error::PasswordChangeRequired)
            }
            ["users", login] => {
                let decoded = percent_decode(login).unwrap_or_else(|| (*login).to_string());
                if decoded.is_empty() {
                    self.wipe();
                    return Err(Ao3Error::UpstreamChanged("empty login redirect".into()));
                }
                self.ao3_username = decoded;
                self.sync_user_agent();
                self.state = SessionState::Active;
                self.verified_at = Some(now_secs());
                Ok(SessionState::Active)
            }
            _ => {
                self.wipe();
                Err(Ao3Error::UpstreamChanged(format!(
                    "login redirected to {}",
                    sanitize_redirect_target(location)
                )))
            }
        }
    }

    pub(super) fn sync_user_agent(&mut self) {
        if let Some(ua) = self.captured_user_agent.clone() {
            self.client.set_user_agent(&ua);
            self.client.set_solver_user_agent(&ua);
        } else {
            self.client
                .set_user_agent(&consts::account_user_agent(&self.ao3_username));
        }
    }

    pub(super) fn wipe(&mut self) {
        self.ao3_username.clear();
        self.ao3_login = None;
        self.stored_password = None;
        self.client.set_jar(Jar::new());
        self.csrf = None;
        self.pseuds.clear();
        self.verified_at = None;
        self.state = SessionState::LoggedOut;
        self.clear_captured_user_agent();
        self.client.clear_clearance();
        self.sync_user_agent();
    }
}
