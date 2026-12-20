//! Multi-account AO3 session state machine and persistence.
//!
//! Each Luthesca `account_id` has its own encrypted row in `ao3_sessions` with
//! AAD `luthesca/ao3-session/{account_id}` for cookies and
//! `luthesca/ao3-credentials/{account_id}` for optional stored login credentials.

mod csrf;
mod handoff;

use std::fmt;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::client::{Ao3Client, ErrorSink, Response, redirect_target};
use crate::config::Ao3Config;
use crate::consts;
use crate::crypto::{SecretCipher, SecretString, credentials_aad};
use crate::diag::sanitize_redirect_target;
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::parser::parse::{
    SpaceMode, csrf_token_from_html, flash_message, logged_in_account_from_html, percent_decode,
    percent_encode,
};
use crate::parser::pseuds::{self, Pseud};
use crate::time::now_secs;

pub(crate) use csrf::is_json_auth_error;

/// Maximum same-origin redirects followed while loading `/users/login`.
const MAX_LOGIN_REDIRECTS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionState {
    Imported,
    Active,
    LoggedOut,
    SessionIncomplete,
    Blocked,
}

impl SessionState {
    pub fn is_usable(self) -> bool {
        matches!(self, Self::Active)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Imported => "imported",
            Self::Active => "active",
            Self::LoggedOut => "logged-out",
            Self::SessionIncomplete => "session-incomplete",
            Self::Blocked => "blocked",
        }
    }

    pub fn parse_str(raw: &str) -> Self {
        match raw.trim() {
            "active" => Self::Active,
            "imported" => Self::Imported,
            "session-incomplete" => Self::SessionIncomplete,
            "blocked" => Self::Blocked,
            _ => Self::LoggedOut,
        }
    }
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Public session status returned to the API/UI (never contains cookies or tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStatus {
    pub account_id: i64,
    pub ao3_username: Option<String>,
    pub state: SessionState,
    pub pseuds: Vec<Pseud>,
    pub updated_at: Option<i64>,
    pub verified_at: Option<i64>,
    #[serde(default)]
    pub has_stored_credentials: bool,
}

/// Live connectivity check result for `POST /api/v1/ao3/session/ping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPingResult {
    pub ok: bool,
    pub ao3_username: Option<String>,
    pub state: SessionState,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub message: String,
    pub verified_at: Option<i64>,
}

/// Token / session refresh result for `POST /api/v1/ao3/session/token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTokenRefreshResult {
    pub ok: bool,
    pub refreshed_session: bool,
    pub ao3_username: Option<String>,
    pub state: SessionState,
    pub message: String,
    pub verified_at: Option<i64>,
}

/// Live in-memory AO3 session for one Luthesca `account_id`.
pub struct AccountSession {
    account_id: i64,
    pub(super) ao3_username: String,
    ao3_login: Option<String>,
    stored_password: Option<SecretString>,
    pub(super) state: SessionState,
    pub(super) csrf: Option<SecretString>,
    pseuds: Vec<Pseud>,
    verified_at: Option<i64>,
    pub(super) client: Ao3Client,
    /// Exact WebView User-Agent captured with a handoff session, if any.
    pub(super) captured_user_agent: Option<String>,
}

impl AccountSession {
    pub fn new(account_id: i64, config: &Ao3Config, sink: Option<ErrorSink>) -> Result<Self> {
        let mut client = Ao3Client::new(
            &config.normalized_base_url(),
            consts::USER_AGENT,
            config.min_spacing(),
        )?;
        if let Some(sink) = sink {
            client.set_error_sink(sink);
        }
        Ok(Self {
            account_id,
            ao3_username: String::new(),
            ao3_login: None,
            stored_password: None,
            state: SessionState::LoggedOut,
            csrf: None,
            pseuds: Vec::new(),
            verified_at: None,
            client,
            captured_user_agent: None,
        })
    }

    pub fn account_id(&self) -> i64 {
        self.account_id
    }

    pub fn ao3_username(&self) -> &str {
        &self.ao3_username
    }

    pub fn state(&self) -> SessionState {
        self.state
    }

    pub fn pseuds(&self) -> &[Pseud] {
        &self.pseuds
    }

    pub fn default_pseud(&self) -> Option<&Pseud> {
        self.pseuds.first()
    }

    pub fn client(&self) -> &Ao3Client {
        &self.client
    }

    pub fn client_mut(&mut self) -> &mut Ao3Client {
        &mut self.client
    }

    pub fn csrf_token(&self) -> Result<&str> {
        self.csrf
            .as_ref()
            .map(SecretString::expose)
            .ok_or(Ao3Error::CsrfMissing)
    }

    pub fn has_stored_credentials(&self) -> bool {
        self.stored_password.as_ref().is_some_and(|p| !p.is_empty())
    }

    /// True when this session can recover automatically from an expired
    /// `_otwarchive_session` cookie (via Devise `remember_user_token` or stored credentials).
    pub fn can_auto_refresh(&self) -> bool {
        self.has_stored_credentials()
            || (!self.ao3_username.is_empty() && self.client.jar().has_remember_token())
    }

    pub fn status(&self) -> SessionStatus {
        SessionStatus {
            account_id: self.account_id,
            ao3_username: (!self.ao3_username.is_empty()).then(|| self.ao3_username.clone()),
            state: self.state,
            pseuds: self.pseuds.clone(),
            updated_at: Some(now_secs()),
            verified_at: self.verified_at,
            has_stored_credentials: self.has_stored_credentials(),
        }
    }

    /// Restores a persisted session row from SQLite without touching the network.
    pub async fn load_from_db(
        account_id: i64,
        pool: &SqlitePool,
        cipher: &dyn SecretCipher,
        config: &Ao3Config,
        sink: Option<ErrorSink>,
    ) -> Result<Self> {
        let mut session = Self::new(account_id, config, sink)?;
        #[allow(
            clippy::type_complexity,
            reason = "SQLite tuple projection for ao3_sessions"
        )]
        let row: Option<(
            String,
            String,
            String,
            String,
            Option<i64>,
            Option<String>,
            Option<String>,
        )> = sqlx::query_as(
            "SELECT ao3_username, cookie_jar_enc, pseuds_json, state, verified_at, \
                    ao3_login, password_enc \
             FROM ao3_sessions WHERE account_id = ?",
        )
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_sessions: {e}")))?;

        let Some((username, jar_enc, pseuds_json, _state, verified_at, ao3_login, password_enc)) =
            row
        else {
            return Ok(session);
        };
        session.ao3_login = ao3_login.filter(|s| !s.trim().is_empty());
        if let Some(enc) = password_enc.as_deref().filter(|s| !s.is_empty()) {
            match cipher.decrypt(&credentials_aad(account_id), enc) {
                Ok(plain) if !plain.is_empty() => {
                    session.stored_password = Some(SecretString::new(plain));
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        account_id,
                        error = %err,
                        "failed to decrypt stored AO3 credentials"
                    );
                }
            }
        }
        let jar = Jar::decrypt_for(cipher, account_id, &jar_enc)?;
        session.ao3_username = username;
        session.sync_user_agent();
        session.pseuds = serde_json::from_str(&pseuds_json).unwrap_or_default();
        session.verified_at = verified_at;
        if !jar.is_complete() {
            if jar.has_remember_token() {
                session.client.set_jar(jar);
            }
            session.state = SessionState::SessionIncomplete;
            return Ok(session);
        }
        session.client.set_jar(jar);
        session.state = SessionState::Imported;
        Ok(session)
    }

    /// Persists the encrypted cookie jar, optional encrypted credentials, and metadata for this `account_id`.
    pub async fn save_to_db(&self, pool: &SqlitePool, cipher: &dyn SecretCipher) -> Result<()> {
        if self.ao3_username.is_empty()
            || (self.client.jar().is_empty() && !self.has_stored_credentials())
        {
            sqlx::query("DELETE FROM ao3_sessions WHERE account_id = ?")
                .bind(self.account_id)
                .execute(pool)
                .await
                .map_err(|e| Ao3Error::Db(format!("delete ao3_sessions: {e}")))?;
            return Ok(());
        }
        let jar_enc = self.client.jar().encrypt_for(cipher, self.account_id)?;
        let pseuds_json = serde_json::to_string(&self.pseuds).unwrap_or_else(|_| "[]".into());
        let password_enc = match self.stored_password.as_ref().filter(|p| !p.is_empty()) {
            Some(pass) => Some(cipher.encrypt(&credentials_aad(self.account_id), pass.expose())?),
            None => None,
        };
        let ao3_login = self
            .ao3_login
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.has_stored_credentials()
                    .then_some(self.ao3_username.as_str())
            });
        sqlx::query(
            "INSERT INTO ao3_sessions \
             (account_id, ao3_username, cookie_jar_enc, pseuds_json, state, updated_at, verified_at, ao3_login, password_enc) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(account_id) DO UPDATE SET \
               ao3_username = excluded.ao3_username, \
               cookie_jar_enc = excluded.cookie_jar_enc, \
               pseuds_json = excluded.pseuds_json, \
               state = excluded.state, \
               updated_at = excluded.updated_at, \
               verified_at = excluded.verified_at, \
               ao3_login = excluded.ao3_login, \
               password_enc = excluded.password_enc",
        )
        .bind(self.account_id)
        .bind(&self.ao3_username)
        .bind(&jar_enc)
        .bind(&pseuds_json)
        .bind(self.state.as_str())
        .bind(now_secs())
        .bind(self.verified_at)
        .bind(ao3_login)
        .bind(&password_enc)
        .execute(pool)
        .await
        .map_err(|e| Ao3Error::Db(format!("upsert ao3_sessions: {e}")))?;
        Ok(())
    }

    pub async fn import_jar(
        &mut self,
        username_hint: Option<&str>,
        jar: Jar,
    ) -> Result<SessionState> {
        self.csrf = None;
        self.pseuds.clear();
        self.ao3_login = None;
        self.stored_password = None;
        self.clear_captured_user_agent();
        if !jar.is_complete() {
            self.client.set_jar(Jar::new());
            self.state = SessionState::SessionIncomplete;
            return Ok(self.state);
        }

        let (username, discovered_csrf) =
            match username_hint.map(str::trim).filter(|s| !s.is_empty()) {
                Some(u) => (u.to_string(), None),
                None => self.discover_username_from_jar(&jar).await?,
            };
        self.ao3_username = username;
        self.sync_user_agent();
        self.client.set_jar(jar);
        if let Some(token) = discovered_csrf {
            self.csrf = Some(SecretString::new(token));
            self.verified_at = Some(now_secs());
        }
        // Save immediately without firing extra validation bursts that trigger AO3 429s;
        // users can verify connectivity anytime via Ping Account.
        self.state = SessionState::Active;
        Ok(self.state)
    }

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

    fn apply_login_redirect(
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

    async fn discover_username_from_jar(&mut self, jar: &Jar) -> Result<(String, Option<String>)> {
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

    async fn probe(&mut self) -> Result<SessionState> {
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

    async fn classify_login_redirect(&mut self, response: &Response) -> Result<SessionState> {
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

    fn sync_user_agent(&mut self) {
        if let Some(ua) = self.captured_user_agent.clone() {
            self.client.set_user_agent(&ua);
            self.client.set_solver_user_agent(&ua);
        } else {
            self.client
                .set_user_agent(&consts::account_user_agent(&self.ao3_username));
        }
    }

    fn wipe(&mut self) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::PlaintextTestCipher;
    use crate::db::Ao3Db;

    #[tokio::test]
    async fn multi_account_sessions_are_isolated_in_sqlite() {
        let db = Ao3Db::open_in_memory().await.unwrap();
        let cipher = PlaintextTestCipher;
        let cfg = Ao3Config::default();

        let mut s1 = AccountSession::new(1, &cfg, None).unwrap();
        s1.ao3_username = "alice".into();
        let mut jar1 = Jar::new();
        jar1.apply("_otwarchive_session=alice-sess; Path=/");
        jar1.apply("user_credentials=1; Path=/");
        s1.client.set_jar(jar1);
        s1.state = SessionState::Active;
        s1.save_to_db(db.pool(), &cipher).await.unwrap();

        let mut s2 = AccountSession::new(2, &cfg, None).unwrap();
        s2.ao3_username = "bob".into();
        let mut jar2 = Jar::new();
        jar2.apply("_otwarchive_session=bob-sess; Path=/");
        jar2.apply("user_credentials=1; Path=/");
        s2.client.set_jar(jar2);
        s2.state = SessionState::Active;
        s2.save_to_db(db.pool(), &cipher).await.unwrap();

        let loaded1 = AccountSession::load_from_db(1, db.pool(), &cipher, &cfg, None)
            .await
            .unwrap();
        assert_eq!(loaded1.ao3_username(), "alice");
        assert_eq!(
            loaded1.client().jar().get("_otwarchive_session"),
            Some("alice-sess")
        );
        assert_eq!(loaded1.state(), SessionState::Imported);

        let loaded2 = AccountSession::load_from_db(2, db.pool(), &cipher, &cfg, None)
            .await
            .unwrap();
        assert_eq!(loaded2.ao3_username(), "bob");
        assert_eq!(
            loaded2.client().jar().get("_otwarchive_session"),
            Some("bob-sess")
        );

        let loaded3 = AccountSession::load_from_db(3, db.pool(), &cipher, &cfg, None)
            .await
            .unwrap();
        assert_eq!(loaded3.state(), SessionState::LoggedOut);
    }

    #[test]
    fn redirect_target_handles_same_origin_and_https_upgrade() {
        assert_eq!(
            redirect_target("/users/login?foo=1#bar", "https://archiveofourown.org"),
            Some((None, "/users/login?foo=1".into()))
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org/users/login",
                "https://archiveofourown.org"
            ),
            Some((None, "/users/login".into()))
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org/users/login",
                "http://archiveofourown.org"
            ),
            Some((
                Some("https://archiveofourown.org".into()),
                "/users/login".into()
            ))
        );
        assert_eq!(
            redirect_target("//evil.example/users/login", "https://archiveofourown.org"),
            None
        );
        assert_eq!(
            redirect_target(
                "https://evil.example/users/login",
                "https://archiveofourown.org"
            ),
            None
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org.evil.example/users/login",
                "https://archiveofourown.org"
            ),
            None
        );
    }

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
    async fn login_follows_http_307_and_persists_encrypted_credentials_for_token_refresh() {
        let login_html =
            r#"<html><head><meta name="csrf-token" content="tok-1"></head><body></body></html>"#;
        let token_json_pre = r#"{"token":"tok-2"}"#;
        let token_json = r#"{"token":"csrf-fresh-99"}"#;

        let base_url = spawn_mock_http(vec![
            // 0. GET /token_dispenser.json -> 404 forces HTML fallback to /users/login
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 1. Initial GET /users/login -> HTTP 307 redirect with cookie
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login?step=2\r\nSet-Cookie: __cf_bm=edge1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 2. Followed GET /users/login?step=2 -> 200 login form
            format!("HTTP/1.1 200 OK\r\nSet-Cookie: _otwarchive_session=pre1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", login_html.len(), login_html),
            // 3. POST /users/login -> 307 redirect to /users/login
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 4. Re-POST /users/login -> 302 /users/alice with session cookies
            "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=sess-v1; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 5. refresh_token() -> GET /token_dispenser.json (200 fast path)
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_json_pre.len(), token_json_pre),
            // 6. refresh_token() -> POST /users/login (302 /users/alice with new session cookie)
            "HTTP/1.1 302 Found\r\nLocation: /users/alice\r\nSet-Cookie: _otwarchive_session=sess-v2; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            // 7. refresh_token() -> GET /token_dispenser.json (200)
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", token_json.len(), token_json),
            // 8. Transient failure on subsequent refresh_token() -> 429 preserves existing session
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 5\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ])
        .await;

        let db = Ao3Db::open_in_memory().await.unwrap();
        let cipher = PlaintextTestCipher;
        let cfg = Ao3Config {
            base_url,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };

        let mut sess = AccountSession::new(42, &cfg, None).unwrap();
        let state = sess
            .login_password("alice@example.com", SecretString::new("s3cr3t"))
            .await
            .unwrap();
        assert_eq!(state, SessionState::Active);
        assert_eq!(sess.ao3_username(), "alice");
        assert_eq!(
            sess.client().user_agent(),
            format!("Luthesca-ao3/{}/alice", env!("CARGO_PKG_VERSION"))
        );
        assert!(sess.has_stored_credentials());
        assert_eq!(
            sess.client().jar().get("_otwarchive_session"),
            Some("sess-v1")
        );
        sess.save_to_db(db.pool(), &cipher).await.unwrap();

        // Reload from SQLite and verify stored credentials survive restart.
        let mut reloaded = AccountSession::load_from_db(42, db.pool(), &cipher, &cfg, None)
            .await
            .unwrap();
        assert_eq!(reloaded.ao3_username(), "alice");
        assert_eq!(
            reloaded.client().user_agent(),
            format!("Luthesca-ao3/{}/alice", env!("CARGO_PKG_VERSION"))
        );
        assert!(reloaded.has_stored_credentials());

        // "Get new token" re-authenticates and rotates session cookie + CSRF token.
        let refreshed = reloaded.refresh_token().await.unwrap();
        assert!(refreshed.ok);
        assert!(refreshed.refreshed_session);
        assert_eq!(
            reloaded.client().jar().get("_otwarchive_session"),
            Some("sess-v2")
        );
        assert_eq!(reloaded.csrf_token().unwrap(), "csrf-fresh-99");

        // Transient 429 on refresh must NOT wipe stored credentials or active cookies.
        let err = reloaded.refresh_token().await.unwrap_err();
        assert!(matches!(err, Ao3Error::RateLimited { .. }));
        assert!(reloaded.has_stored_credentials());
        assert_eq!(
            reloaded.client().jar().get("_otwarchive_session"),
            Some("sess-v2")
        );

        // Logout wipes both cookies and stored credentials from SQLite.
        reloaded.logout_local();
        reloaded.save_to_db(db.pool(), &cipher).await.unwrap();
        let after_logout = AccountSession::load_from_db(42, db.pool(), &cipher, &cfg, None)
            .await
            .unwrap();
        assert_eq!(after_logout.state(), SessionState::LoggedOut);
        assert_eq!(
            after_logout.client().user_agent(),
            format!("Luthesca-ao3/{}", env!("CARGO_PKG_VERSION"))
        );
        assert!(!after_logout.has_stored_credentials());
    }

    #[test]
    fn redirect_target_allows_official_ao3_mirrors_ports_case_and_protocol_relative() {
        // Official AO3 mirror redirects update base_url to canonical target origin.
        for mirror in [
            "https://archiveofourown.gay",
            "https://ao3.org",
            "https://www.archiveofourown.org",
            "https://archiveofourown.com",
            "https://archiveofourown.net",
            "https://archive.transformativeworks.org",
        ] {
            assert_eq!(
                redirect_target("https://archiveofourown.org/users/login", mirror),
                Some((
                    Some("https://archiveofourown.org".into()),
                    "/users/login".into()
                )),
                "expected mirror {mirror} to redirect to archiveofourown.org"
            );
        }

        // Case-insensitive scheme/host and explicit default ports (:443 / :80).
        assert_eq!(
            redirect_target(
                "HTTPS://ArchiveOfOurOwn.ORG:443/users/login",
                "https://archiveofourown.org"
            ),
            Some((None, "/users/login".into()))
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org:443/users/login",
                "http://archiveofourown.org:80"
            ),
            Some((
                Some("https://archiveofourown.org".into()),
                "/users/login".into()
            ))
        );
        assert_eq!(
            redirect_target(
                "HTTPS://ARCHIVEOFOUROWN.ORG:443/users/login?foo=1#frag",
                "https://ArchiveOfOurOwn.GAY:443"
            ),
            Some((
                Some("https://archiveofourown.org".into()),
                "/users/login?foo=1".into()
            ))
        );

        // Protocol-relative same-origin and official-AO3 mirror redirects.
        assert_eq!(
            redirect_target(
                "//archiveofourown.org/users/login",
                "https://archiveofourown.org"
            ),
            Some((None, "/users/login".into()))
        );
        assert_eq!(
            redirect_target(
                "//archiveofourown.org/users/login",
                "https://archiveofourown.gay"
            ),
            Some((
                Some("https://archiveofourown.org".into()),
                "/users/login".into()
            ))
        );

        // Strict rejections: third-party hosts, spoofing, credentials, downgrade, non-official base.
        assert_eq!(
            redirect_target(
                "https://evil.example/users/login",
                "https://archiveofourown.gay"
            ),
            None
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org@evil.example/users/login",
                "https://archiveofourown.org"
            ),
            None
        );
        assert_eq!(
            redirect_target(
                "https://user:pass@archiveofourown.org/users/login",
                "https://archiveofourown.org"
            ),
            None
        );
        assert_eq!(
            redirect_target("/\\evil.example/users/login", "https://archiveofourown.org"),
            None
        );
        assert_eq!(
            redirect_target(
                "/\\archiveofourown.org/users/login",
                "https://archiveofourown.org"
            ),
            None
        );
        assert_eq!(redirect_target("éééé", "https://archiveofourown.org"), None);
        assert_eq!(
            redirect_target(
                "http://archiveofourown.org/users/login",
                "https://archiveofourown.gay"
            ),
            None
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org:8443/users/login",
                "https://archiveofourown.gay"
            ),
            None
        );
        assert_eq!(
            redirect_target(
                "https://archiveofourown.org/users/login",
                "http://127.0.0.1:8080"
            ),
            None
        );
    }

    #[test]
    fn apply_login_redirect_updates_base_url_for_official_mirrors_and_sanitizes_rejections() {
        // https://archiveofourown.gay -> 307 -> https://archiveofourown.org/users/login
        let gay_cfg = Ao3Config {
            base_url: "https://archiveofourown.gay".into(),
            ..Ao3Config::default()
        };
        let mut gay_sess = AccountSession::new(1, &gay_cfg, None).unwrap();
        let next = gay_sess
            .apply_login_redirect(
                307,
                Some("https://archiveofourown.org/users/login"),
                "login page",
            )
            .unwrap();
        assert_eq!(next, "/users/login");
        assert_eq!(gay_sess.client().base_url(), "https://archiveofourown.org");

        // https://ao3.org -> 301 -> https://archiveofourown.org/users/login
        let ao3_cfg = Ao3Config {
            base_url: "https://ao3.org".into(),
            ..Ao3Config::default()
        };
        let mut ao3_sess = AccountSession::new(2, &ao3_cfg, None).unwrap();
        let next = ao3_sess
            .apply_login_redirect(
                301,
                Some("https://archiveofourown.org/users/login"),
                "login page",
            )
            .unwrap();
        assert_eq!(next, "/users/login");
        assert_eq!(ao3_sess.client().base_url(), "https://archiveofourown.org");

        // Off-origin rejection includes sanitized host + path without query or credentials.
        let err = ao3_sess
            .apply_login_redirect(
                307,
                Some("https://user:secret@evil.example/steal?token=abc#frag"),
                "login page",
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
        assert!(msg.contains("https://evil.example/steal"), "got: {msg}");
        assert!(!msg.contains("secret"), "leaked credentials: {msg}");
        assert!(!msg.contains("token=abc"), "leaked query: {msg}");
    }

    #[tokio::test]
    async fn post_login_form_reports_explicit_307_errors_and_classify_handles_lost_cookie() {
        let token_json = r#"{"token":"tok-1"}"#;
        let token_ok = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            token_json.len(),
            token_json
        );

        // 1. POST 307 redirecting off-origin returns explicit off-origin UpstreamChanged.
        let base_off_origin = spawn_mock_http(vec![
            token_ok.clone(),
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: https://user:pw@evil.example/phish?sid=99\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ])
        .await;
        let cfg = Ao3Config {
            base_url: base_off_origin,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };
        let mut sess = AccountSession::new(10, &cfg, None).unwrap();
        let err = sess
            .login_password("alice", SecretString::new("s3cr3t"))
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
        assert!(
            msg.contains("login POST redirected off-origin")
                && msg.contains("https://evil.example/phish"),
            "unexpected error: {msg}"
        );
        assert!(!msg.contains("pw") && !msg.contains("sid=99"));

        // 2. POST 307 exceeding redirect limit returns explicit redirect-limit UpstreamChanged.
        let base_loop = spawn_mock_http(vec![
            token_ok.clone(),
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: /users/login\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ])
        .await;
        let cfg = Ao3Config {
            base_url: base_loop,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };
        let mut sess = AccountSession::new(11, &cfg, None).unwrap();
        let err = sess
            .login_password("alice", SecretString::new("s3cr3t"))
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
        assert!(
            msg.contains("login POST exceeded redirect limit"),
            "unexpected error: {msg}"
        );

        // 3. POST 307 without Location header returns explicit UpstreamChanged.
        let base_no_loc = spawn_mock_http(vec![
            token_ok.clone(),
            "HTTP/1.1 307 Temporary Redirect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .into(),
        ])
        .await;
        let cfg = Ao3Config {
            base_url: base_no_loc,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };
        let mut sess = AccountSession::new(12, &cfg, None).unwrap();
        let err = sess
            .login_password("alice", SecretString::new("s3cr3t"))
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, Ao3Error::UpstreamChanged(_)));
        assert!(
            msg.contains("without Location header"),
            "unexpected error: {msg}"
        );

        // 4. classify_login_redirect handles /lost_cookie as SessionIncomplete.
        let base_lost_cookie = spawn_mock_http(vec![
            token_ok,
            "HTTP/1.1 302 Found\r\nLocation: /lost_cookie\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ])
        .await;
        let cfg = Ao3Config {
            base_url: base_lost_cookie,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };
        let mut sess = AccountSession::new(13, &cfg, None).unwrap();
        let err = sess
            .login_password("alice", SecretString::new("s3cr3t"))
            .await
            .unwrap_err();
        assert!(matches!(err, Ao3Error::SessionIncomplete), "got: {err:?}");
    }

    #[tokio::test]
    async fn remember_user_token_recovers_session_and_json_422_retries_csrf() {
        let subs_html = r#"<html><head><meta name="csrf-token" content="csrf-from-remember"></head><body></body></html>"#;
        let auth_err_json = r#"{"errors":{"auth_error":"Your current session has expired"}}"#;
        let fresh_tok = r#"{"token":"csrf-retried"}"#;
        let kudos_ok = r#"{"ok":true}"#;

        let base_url = spawn_mock_http(vec![
            // 1. remember_user_token recovery via GET /users/alice/subscriptions -> re-mints session
            format!(
                "HTTP/1.1 200 OK\r\nSet-Cookie: _otwarchive_session=reminted-1; Path=/\r\nSet-Cookie: user_credentials=1; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                subs_html.len(),
                subs_html
            ),
            // 2. Write POST /kudos.js -> AO3 JSON 422 auth_error
            format!(
                "HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                auth_err_json.len(),
                auth_err_json
            ),
            // 3. Auto-CSRF refresh via GET /token_dispenser.json
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                fresh_tok.len(),
                fresh_tok
            ),
            // 4. Retried POST /kudos.js -> 201 Created
            format!(
                "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                kudos_ok.len(),
                kudos_ok
            ),
            // 5. HTTP 429 with Retry-After arms cooldown so next call fails fast without hitting network
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 10\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        ])
        .await;

        let cfg = Ao3Config {
            base_url,
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };
        let mut sess = AccountSession::new(50, &cfg, None).unwrap();
        sess.ao3_username = "alice".into();
        let mut jar = Jar::new();
        jar.apply("remember_user_token=rem-secret; Path=/");
        sess.client.set_jar(jar);

        // Recover expired _otwarchive_session using remember_user_token (no password needed).
        let refreshed = sess.refresh_token().await.unwrap();
        assert!(refreshed.ok);
        assert!(refreshed.refreshed_session);
        assert_eq!(
            sess.client().jar().get("_otwarchive_session"),
            Some("reminted-1")
        );
        assert_eq!(sess.csrf_token().unwrap(), "csrf-from-remember");

        // JSON 422 auth_error triggers automatic CSRF refresh + single retry.
        let write_resp = sess
            .post_write("/kudos.js", &[("kudo[commentable_id]", "123")])
            .await
            .unwrap();
        assert_eq!(write_resp.status, 201);
        assert_eq!(sess.csrf_token().unwrap(), "csrf-retried");

        // First 429 arms cooldown; second request fails fast with RateLimited without network I/O.
        let r429 = sess.client_mut().get("/").await.unwrap();
        assert_eq!(r429.status, 429);
        let fast_fail = sess.client_mut().get("/").await.unwrap_err();
        assert!(matches!(
            fast_fail,
            Ao3Error::RateLimited {
                retry_after: Some(s)
            } if s >= 1
        ));
    }

    #[tokio::test]
    async fn logout_remote_best_effort_hits_ao3_only_for_password_sessions() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                hits_bg.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let resp = "HTTP/1.1 302 Found\r\nLocation: /\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        });
        let cfg = Ao3Config {
            base_url: format!("http://{addr}"),
            min_spacing_ms: 0,
            ..Ao3Config::default()
        };

        // Cookie-imported session (no stored credentials) -> local-only logout (0 remote hits).
        let mut imported = AccountSession::new(60, &cfg, None).unwrap();
        imported.ao3_username = "alice".into();
        let mut jar = Jar::new();
        jar.apply("_otwarchive_session=s1; Path=/");
        jar.apply("user_credentials=1; Path=/");
        imported.client.set_jar(jar.clone());
        imported.csrf = Some(SecretString::new("tok"));
        imported.logout_remote_best_effort().await;
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        assert_eq!(imported.state(), SessionState::LoggedOut);

        // Password-logged-in session -> sends DELETE /users/logout then wipes locally.
        let mut pw_sess = AccountSession::new(61, &cfg, None).unwrap();
        pw_sess.ao3_username = "alice".into();
        pw_sess.stored_password = Some(SecretString::new("s3cr3t"));
        pw_sess.client.set_jar(jar);
        pw_sess.csrf = Some(SecretString::new("tok"));
        pw_sess.logout_remote_best_effort().await;
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(pw_sess.state(), SessionState::LoggedOut);
        assert!(!pw_sess.has_stored_credentials());
    }
}
