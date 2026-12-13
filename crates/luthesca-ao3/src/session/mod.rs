//! Multi-account AO3 session state machine and persistence.
//!
//! Each Luthesca `account_id` has its own encrypted row in `ao3_sessions` with
//! AAD `luthesca/ao3-session/{account_id}`. Passwords are never persisted.

mod csrf;

use std::fmt;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::client::{Ao3Client, ErrorSink, Response};
use crate::config::Ao3Config;
use crate::consts;
use crate::crypto::{SecretCipher, SecretString};
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::parser::parse::{
    SpaceMode, csrf_token_from_html, flash_message, logged_in_account_from_html, percent_decode,
    percent_encode,
};
use crate::parser::pseuds::{self, Pseud};
use crate::time::now_secs;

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

/// Live in-memory AO3 session for one Luthesca `account_id`.
pub struct AccountSession {
    account_id: i64,
    pub(super) ao3_username: String,
    pub(super) state: SessionState,
    pub(super) csrf: Option<SecretString>,
    pseuds: Vec<Pseud>,
    verified_at: Option<i64>,
    pub(super) client: Ao3Client,
}

impl AccountSession {
    pub fn new(account_id: i64, config: &Ao3Config, sink: Option<ErrorSink>) -> Result<Self> {
        let mut client = Ao3Client::new(
            &config.normalized_base_url(),
            &config.user_agent,
            config.min_spacing(),
        )?;
        if let Some(sink) = sink {
            client.set_error_sink(sink);
        }
        Ok(Self {
            account_id,
            ao3_username: String::new(),
            state: SessionState::LoggedOut,
            csrf: None,
            pseuds: Vec::new(),
            verified_at: None,
            client,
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

    pub fn status(&self) -> SessionStatus {
        SessionStatus {
            account_id: self.account_id,
            ao3_username: (!self.ao3_username.is_empty()).then(|| self.ao3_username.clone()),
            state: self.state,
            pseuds: self.pseuds.clone(),
            updated_at: Some(now_secs()),
            verified_at: self.verified_at,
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
        let row: Option<(String, String, String, String, Option<i64>)> = sqlx::query_as(
            "SELECT ao3_username, cookie_jar_enc, pseuds_json, state, verified_at \
             FROM ao3_sessions WHERE account_id = ?",
        )
        .bind(account_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_sessions: {e}")))?;

        let Some((username, jar_enc, pseuds_json, _state, verified_at)) = row else {
            return Ok(session);
        };
        let jar = Jar::decrypt_for(cipher, account_id, &jar_enc)?;
        if !jar.is_complete() {
            session.state = SessionState::SessionIncomplete;
            return Ok(session);
        }
        session.ao3_username = username;
        session.client.set_jar(jar);
        session.pseuds = serde_json::from_str(&pseuds_json).unwrap_or_default();
        session.verified_at = verified_at;
        session.state = SessionState::Imported;
        Ok(session)
    }

    /// Persists the encrypted cookie jar and metadata for this `account_id`.
    pub async fn save_to_db(&self, pool: &SqlitePool, cipher: &dyn SecretCipher) -> Result<()> {
        if self.ao3_username.is_empty() || self.client.jar().is_empty() {
            sqlx::query("DELETE FROM ao3_sessions WHERE account_id = ?")
                .bind(self.account_id)
                .execute(pool)
                .await
                .map_err(|e| Ao3Error::Db(format!("delete ao3_sessions: {e}")))?;
            return Ok(());
        }
        let jar_enc = self.client.jar().encrypt_for(cipher, self.account_id)?;
        let pseuds_json = serde_json::to_string(&self.pseuds).unwrap_or_else(|_| "[]".into());
        sqlx::query(
            "INSERT INTO ao3_sessions \
             (account_id, ao3_username, cookie_jar_enc, pseuds_json, state, updated_at, verified_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(account_id) DO UPDATE SET \
               ao3_username = excluded.ao3_username, \
               cookie_jar_enc = excluded.cookie_jar_enc, \
               pseuds_json = excluded.pseuds_json, \
               state = excluded.state, \
               updated_at = excluded.updated_at, \
               verified_at = excluded.verified_at",
        )
        .bind(self.account_id)
        .bind(&self.ao3_username)
        .bind(&jar_enc)
        .bind(&pseuds_json)
        .bind(self.state.as_str())
        .bind(now_secs())
        .bind(self.verified_at)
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
        if !jar.is_complete() {
            self.client.set_jar(Jar::new());
            self.state = SessionState::SessionIncomplete;
            return Ok(self.state);
        }

        let (username, discovered_csrf) = match username_hint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(u) => (u.to_string(), None),
            None => self.discover_username_from_jar(&jar).await?,
        };
        self.ao3_username = username;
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
        self.wipe();
        self.ao3_username = username.to_string();

        let login_page = match self.client.get(consts::LOGIN_PATH).await {
            Ok(page) => page,
            Err(err) => {
                self.wipe();
                return Err(err);
            }
        };
        match login_page.status {
            200 => {}
            429 => {
                self.wipe();
                return Err(Ao3Error::RateLimited {
                    retry_after: login_page.retry_after,
                });
            }
            403 | 503 => {
                self.wipe();
                self.state = SessionState::Blocked;
                return Err(Ao3Error::BlockedByEdge {
                    status: login_page.status,
                });
            }
            status => {
                self.wipe();
                return Err(Ao3Error::UpstreamChanged(format!(
                    "login page returned HTTP {status}"
                )));
            }
        }
        let Some(token) = csrf_token_from_html(&login_page.body) else {
            self.wipe();
            return Err(Ao3Error::CsrfMissing);
        };

        let response = match self
            .client
            .post_form(
                consts::LOGIN_PATH,
                &[
                    ("user[login]", username),
                    ("user[password]", password.expose()),
                    ("user[remember_me]", "1"),
                    ("authenticity_token", &token),
                ],
            )
            .await
        {
            Ok(resp) => resp,
            Err(err) => {
                self.wipe();
                return Err(err);
            }
        };
        drop(password);

        match response.status {
            200 => {
                let message = flash_message(&response.body)
                    .unwrap_or_else(|| "login rejected by upstream".to_string());
                self.wipe();
                Err(Ao3Error::LoginRejected(message))
            }
            302 | 303 => self.classify_login_redirect(&response).await,
            429 => {
                self.wipe();
                Err(Ao3Error::RateLimited {
                    retry_after: response.retry_after,
                })
            }
            403 | 503 => {
                self.wipe();
                self.state = SessionState::Blocked;
                Err(Ao3Error::BlockedByEdge {
                    status: response.status,
                })
            }
            status => {
                self.wipe();
                Err(Ao3Error::UpstreamChanged(format!(
                    "login returned HTTP {status}"
                )))
            }
        }
    }

    pub async fn ensure_active(&mut self) -> Result<SessionState> {
        if self.state == SessionState::Active && self.csrf.is_some() {
            return Ok(SessionState::Active);
        }
        if !self.ao3_username.is_empty() && self.client.jar().is_complete() {
            return self.finish_validation().await;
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

        match response.status {
            200 => {
                if let Some(token) = csrf_token_from_html(&response.body) {
                    self.csrf = Some(SecretString::new(token));
                }
                self.state = SessionState::Active;
                self.verified_at = Some(now_secs());
                let _ = self.ensure_pseuds().await;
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

    pub fn logout_local(&mut self) {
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
        let Some(path) = redirect_path(location, self.client.base_url()) else {
            self.wipe();
            return Err(Ao3Error::UpstreamChanged(format!(
                "login redirected off-origin to {location:?}"
            )));
        };
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        match segments.as_slice() {
            ["auth_error"] => {
                self.wipe();
                Err(Ao3Error::CsrfExpired)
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
                self.state = SessionState::Active;
                self.verified_at = Some(now_secs());
                Ok(SessionState::Active)
            }
            _ => {
                self.wipe();
                Err(Ao3Error::UpstreamChanged(format!(
                    "login redirected to {location:?}"
                )))
            }
        }
    }

    fn wipe(&mut self) {
        self.ao3_username.clear();
        self.client.set_jar(Jar::new());
        self.csrf = None;
        self.pseuds.clear();
        self.verified_at = None;
        self.state = SessionState::LoggedOut;
    }
}

fn redirect_path(location: &str, base: &str) -> Option<String> {
    if location.starts_with("//") {
        return None;
    }
    let rest = if let Some(rest) = location.strip_prefix(base) {
        rest
    } else if location.starts_with('/') {
        location
    } else {
        return None;
    };
    let path = rest.split(['?', '#']).next().unwrap_or(rest);
    (!path.is_empty()).then(|| path.to_string())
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
}
