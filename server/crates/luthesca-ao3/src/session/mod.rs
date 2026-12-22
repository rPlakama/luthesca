//! Multi-account AO3 session state machine and persistence.
//!
//! Each Luthesca `account_id` has its own encrypted row in `ao3_sessions` with
//! AAD `luthesca/ao3-session/{account_id}` for cookies and
//! `luthesca/ao3-credentials/{account_id}` for optional stored login credentials.

mod csrf;
mod handoff;
mod lifecycle;
mod login;

use std::fmt;

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::client::{Ao3Client, ErrorSink};
use crate::config::Ao3Config;
use crate::consts;
use crate::crypto::{SecretCipher, SecretString, credentials_aad};
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::parser::pseuds::Pseud;
use crate::time::now_secs;

pub(crate) use csrf::is_json_auth_error;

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
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
