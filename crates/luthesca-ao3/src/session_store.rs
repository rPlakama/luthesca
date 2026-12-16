//! Persistent, thread-safe AO3 session state captured from the on-device WebView.
//!
//! The store keeps the exact WebView `User-Agent` (cryptographically bound to
//! Cloudflare `cf_clearance`) alongside every cookie's metadata, including the
//! `HttpOnly` flag that `document.cookie` cannot expose. Payloads are encrypted
//! at rest with an account-bound AAD before touching SQLite.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::crypto::{SecretCipher, session_store_aad, wipe_string};
use crate::db::Ao3Db;
use crate::error::{Ao3Error, Result};
use crate::jar::Jar;
use crate::time::{format_rfc3339, now_secs};

fn default_cookie_path() -> String {
    "/".to_string()
}

fn current_timestamp() -> String {
    format_rfc3339(now_secs())
}

fn deserialize_expires<'de, D>(deserializer: D) -> std::result::Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumberOrString {
        Signed(i64),
        Float(f64),
        Text(String),
    }

    let parsed = Option::<NumberOrString>::deserialize(deserializer)?;
    let positive = |value: i64| (value > 0).then_some(value);
    Ok(match parsed {
        None => None,
        Some(NumberOrString::Signed(value)) => positive(value),
        Some(NumberOrString::Float(value)) => value
            .is_finite()
            .then(|| positive(value.trunc() as i64))
            .flatten(),
        Some(NumberOrString::Text(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if let Ok(value) = trimmed.parse::<i64>() {
                positive(value)
            } else {
                trimmed
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite())
                    .and_then(|value| positive(value.trunc() as i64))
            }
        }
    })
}

/// One cookie captured from the native WebView cookie store.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCookie {
    pub name: String,
    pub value: String,
    #[serde(default, alias = "host")]
    pub domain: String,
    #[serde(default = "default_cookie_path")]
    pub path: String,
    #[serde(
        default,
        alias = "expirationDate",
        alias = "expiration_date",
        deserialize_with = "deserialize_expires"
    )]
    pub expires: Option<i64>,
    #[serde(
        default,
        alias = "httpOnly",
        alias = "isHttpOnly",
        alias = "is_http_only"
    )]
    pub http_only: bool,
    #[serde(default, alias = "isSecure", alias = "is_secure")]
    pub secure: bool,
}

impl SessionCookie {
    /// Creates a cookie with `/` path and no expiry/security flags.
    pub fn new(
        name: impl Into<String>,
        value: impl Into<String>,
        domain: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
            path: default_cookie_path(),
            expires: None,
            http_only: false,
            secure: false,
        }
    }

    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }

    #[must_use]
    pub fn with_expires(mut self, expires: Option<i64>) -> Self {
        self.expires = expires;
        self
    }

    #[must_use]
    pub fn with_http_only(mut self, http_only: bool) -> Self {
        self.http_only = http_only;
        self
    }

    #[must_use]
    pub fn with_secure(mut self, secure: bool) -> Self {
        self.secure = secure;
        self
    }

    /// True when `expires` is set and not in the future.
    pub fn is_expired(&self, now_unix: i64) -> bool {
        self.expires.is_some_and(|expiry| expiry <= now_unix)
    }

    /// RFC 6265-style host/path/secure matching for building a `Cookie` header.
    pub fn matches(&self, host: &str, path: &str, is_secure: bool) -> bool {
        if self.secure && !is_secure {
            return false;
        }
        if self.is_expired(now_secs()) {
            return false;
        }
        let host = host.trim().trim_matches('.').to_ascii_lowercase();
        let domain = self
            .domain
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let host_matches =
            domain.is_empty() || host == domain || host.ends_with(&format!(".{domain}"));
        if !host_matches {
            return false;
        }
        let cookie_path = if self.path.is_empty() {
            "/"
        } else {
            self.path.as_str()
        };
        if cookie_path == "/" {
            return true;
        }
        let request_path = path.split(['?', '#']).next().unwrap_or(path);
        request_path == cookie_path
            || request_path
                .strip_prefix(cookie_path)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    /// Parses a WebView cookie-dump JSON array, `{"cookies": [...]}`, or one cookie object.
    pub fn parse_json_list(raw: &str) -> Result<Vec<Self>> {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|err| Ao3Error::Validation(format!("invalid cookie JSON: {err}")))?;
        let list = if let Some(array) = value.as_array() {
            array.clone()
        } else if let Some(array) = value.get("cookies").and_then(serde_json::Value::as_array) {
            array.clone()
        } else if value.is_object() {
            vec![value]
        } else {
            return Err(Ao3Error::Validation(
                "cookie JSON must be an array, a cookie object, or an object with a \"cookies\" array"
                    .into(),
            ));
        };
        serde_json::from_value(serde_json::Value::Array(list))
            .map_err(|err| Ao3Error::Validation(format!("invalid cookie entries: {err}")))
    }
}

impl fmt::Debug for SessionCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCookie")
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

/// Complete AO3 session state handed off from the WebView to the HTTP engine.
///
/// Serialization matches the wire/persistence schema exactly:
/// `user_agent`, `cookies`, `csrf_token`, `is_authenticated`, `updated_at`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSession {
    #[serde(default)]
    pub user_agent: String,
    #[serde(default)]
    pub cookies: Vec<SessionCookie>,
    #[serde(default)]
    pub csrf_token: Option<String>,
    #[serde(default)]
    pub is_authenticated: bool,
    #[serde(default = "current_timestamp")]
    pub updated_at: String,
}

impl StoredSession {
    pub fn new(user_agent: impl Into<String>) -> Self {
        Self {
            user_agent: user_agent.into(),
            cookies: Vec::new(),
            csrf_token: None,
            is_authenticated: false,
            updated_at: current_timestamp(),
        }
    }

    #[must_use]
    pub fn with_cookies(mut self, cookies: Vec<SessionCookie>) -> Self {
        self.cookies = cookies;
        self
    }

    #[must_use]
    pub fn with_csrf_token(mut self, token: impl Into<String>) -> Self {
        self.csrf_token = Some(token.into());
        self
    }

    #[must_use]
    pub fn with_authenticated(mut self, is_authenticated: bool) -> Self {
        self.is_authenticated = is_authenticated;
        self
    }

    /// Refreshes `updated_at` to the current UTC ISO-8601 timestamp.
    pub fn touch(&mut self) {
        self.updated_at = current_timestamp();
    }

    /// Finds the first non-expired cookie by name.
    pub fn cookie(&self, name: &str) -> Option<&SessionCookie> {
        let now = now_secs();
        self.cookies
            .iter()
            .find(|cookie| cookie.name == name && !cookie.is_expired(now))
    }

    /// Replaces any cookie with the same name/domain/path, then appends it.
    pub fn set_cookie(&mut self, cookie: SessionCookie) {
        self.cookies.retain(|existing| {
            !(existing.name == cookie.name
                && existing.domain.eq_ignore_ascii_case(&cookie.domain)
                && existing.path == cookie.path)
        });
        self.cookies.push(cookie);
        self.touch();
    }

    pub fn remove_cookie(&mut self, name: &str) -> bool {
        let before = self.cookies.len();
        self.cookies.retain(|cookie| cookie.name != name);
        let changed = self.cookies.len() != before;
        if changed {
            self.touch();
        }
        changed
    }

    pub fn active_cookies(&self) -> Vec<&SessionCookie> {
        let now = now_secs();
        self.cookies
            .iter()
            .filter(|cookie| !cookie.value.is_empty() && !cookie.is_expired(now))
            .collect()
    }

    /// Builds a `Cookie` header from all active cookies (ordered as stored).
    pub fn cookie_header(&self) -> Option<String> {
        join_cookie_header(self.active_cookies().into_iter())
    }

    /// Builds a host/path/secure-filtered `Cookie` header.
    pub fn cookie_header_for(&self, host: &str, path: &str, is_secure: bool) -> Option<String> {
        let now = now_secs();
        join_cookie_header(self.cookies.iter().filter(|cookie| {
            !cookie.value.is_empty()
                && !cookie.is_expired(now)
                && cookie.matches(host, path, is_secure)
        }))
    }

    /// Converts the persisted state into the crate's runtime cookie jar.
    pub fn to_jar(&self) -> Jar {
        let mut jar = Jar::new();
        let now = now_secs();
        for cookie in self.active_cookies() {
            let mut header = format!("{}={}", cookie.name, cookie.value);
            if !cookie.path.is_empty() {
                header.push_str(&format!("; Path={}", cookie.path));
            }
            if !cookie.domain.is_empty() {
                header.push_str(&format!("; Domain={}", cookie.domain));
            }
            if let Some(expires) = cookie.expires {
                let max_age = expires.saturating_sub(now).max(0);
                header.push_str(&format!("; Max-Age={max_age}"));
            }
            if cookie.http_only {
                header.push_str("; HttpOnly");
            }
            if cookie.secure {
                header.push_str("; Secure");
            }
            jar.apply(&header);
        }
        jar
    }

    /// Builds persisted state from a runtime jar, preserving captured metadata.
    pub fn from_jar(
        user_agent: impl Into<String>,
        jar: &Jar,
        default_domain: &str,
        default_secure: bool,
        csrf_token: Option<String>,
        is_authenticated: bool,
    ) -> Self {
        let now = now_secs();
        let cookies = jar
            .entries()
            .filter(|(_, cookie)| !cookie.value.is_empty() && !cookie.is_expired(now))
            .map(|(name, cookie)| SessionCookie {
                name: name.to_string(),
                value: cookie.value.clone(),
                domain: cookie
                    .domain
                    .clone()
                    .unwrap_or_else(|| default_domain.to_string()),
                path: cookie.path.clone().unwrap_or_else(default_cookie_path),
                expires: cookie.expires_unix,
                http_only: cookie.http_only,
                secure: cookie.secure || default_secure,
            })
            .collect();
        Self {
            user_agent: user_agent.into(),
            cookies,
            csrf_token,
            is_authenticated,
            updated_at: current_timestamp(),
        }
    }
}

fn join_cookie_header<'a>(cookies: impl Iterator<Item = &'a SessionCookie>) -> Option<String> {
    let pairs: Vec<String> = cookies
        .map(|cookie| format!("{}={}", cookie.name, cookie.value))
        .collect();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

impl fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cookie_names: Vec<&str> = self.cookies.iter().map(|c| c.name.as_str()).collect();
        f.debug_struct("StoredSession")
            .field("user_agent", &self.user_agent)
            .field("cookies", &cookie_names)
            .field(
                "csrf_token",
                &self.csrf_token.as_ref().map(|_| "[redacted]"),
            )
            .field("is_authenticated", &self.is_authenticated)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

/// Thread-safe, encrypted, SQLite-backed store for per-account AO3 sessions.
#[derive(Clone)]
pub struct SessionStore {
    pool: SqlitePool,
    cipher: Arc<dyn SecretCipher>,
    write_gate: Arc<Mutex<()>>,
}

impl SessionStore {
    /// Builds a store over an existing AO3 database pool.
    pub fn from_pool(pool: SqlitePool, cipher: Arc<dyn SecretCipher>) -> Self {
        Self {
            pool,
            cipher,
            write_gate: Arc::new(Mutex::new(())),
        }
    }

    /// Builds a store over an already-migrated [`Ao3Db`].
    pub fn from_db(db: &Ao3Db, cipher: Arc<dyn SecretCipher>) -> Self {
        Self::from_pool(db.pool().clone(), cipher)
    }

    /// Opens (or creates) `db_path` and returns a session store using its pool.
    pub async fn open(db_path: &Path, cipher: Arc<dyn SecretCipher>) -> Result<Self> {
        let db = Ao3Db::open(db_path).await?;
        Ok(Self::from_db(&db, cipher))
    }

    /// Encrypts and persists `session` for `account_id`, replacing any prior row.
    pub async fn save(&self, account_id: i64, session: &StoredSession) -> Result<()> {
        let _guard = self.write_gate.lock().await;
        self.save_locked(account_id, session).await
    }

    async fn save_locked(&self, account_id: i64, session: &StoredSession) -> Result<()> {
        let mut payload = serde_json::to_string(session)
            .map_err(|err| Ao3Error::Db(format!("serialize session store: {err}")))?;
        let encrypted = match self
            .cipher
            .encrypt(&session_store_aad(account_id), &payload)
        {
            Ok(value) => value,
            Err(err) => {
                wipe_string(&mut payload);
                return Err(err);
            }
        };
        wipe_string(&mut payload);
        sqlx::query(
            "INSERT INTO ao3_session_store (account_id, state_enc, updated_at) \
             VALUES (?, ?, ?) \
             ON CONFLICT(account_id) DO UPDATE SET \
               state_enc = excluded.state_enc, \
               updated_at = excluded.updated_at",
        )
        .bind(account_id)
        .bind(encrypted)
        .bind(now_secs())
        .execute(&self.pool)
        .await
        .map_err(|err| Ao3Error::Db(format!("save session store: {err}")))?;
        Ok(())
    }

    /// Loads and decrypts the stored session for `account_id`, if any.
    pub async fn load(&self, account_id: i64) -> Result<Option<StoredSession>> {
        let row: Option<(String,)> =
            sqlx::query_as("SELECT state_enc FROM ao3_session_store WHERE account_id = ?")
                .bind(account_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|err| Ao3Error::Db(format!("load session store: {err}")))?;
        let Some((encrypted,)) = row else {
            return Ok(None);
        };
        let mut payload = self
            .cipher
            .decrypt(&session_store_aad(account_id), &encrypted)?;
        let parsed = serde_json::from_str::<StoredSession>(&payload);
        wipe_string(&mut payload);
        parsed
            .map(Some)
            .map_err(|err| Ao3Error::Db(format!("deserialize session store: {err}")))
    }

    /// Atomically loads, mutates, and saves one account's session under a write lock.
    pub async fn upsert<F>(&self, account_id: i64, mutate: F) -> Result<StoredSession>
    where
        F: FnOnce(Option<StoredSession>) -> Result<StoredSession>,
    {
        let _guard = self.write_gate.lock().await;
        let existing = self.load(account_id).await?;
        let next = mutate(existing)?;
        self.save_locked(account_id, &next).await?;
        Ok(next)
    }

    /// Deletes the stored session for `account_id`; returns whether a row existed.
    pub async fn delete(&self, account_id: i64) -> Result<bool> {
        let _guard = self.write_gate.lock().await;
        let result = sqlx::query("DELETE FROM ao3_session_store WHERE account_id = ?")
            .bind(account_id)
            .execute(&self.pool)
            .await
            .map_err(|err| Ao3Error::Db(format!("delete session store: {err}")))?;
        Ok(result.rows_affected() > 0)
    }

    /// Deletes every stored session.
    pub async fn clear(&self) -> Result<u64> {
        let _guard = self.write_gate.lock().await;
        let result = sqlx::query("DELETE FROM ao3_session_store")
            .execute(&self.pool)
            .await
            .map_err(|err| Ao3Error::Db(format!("clear session store: {err}")))?;
        Ok(result.rows_affected())
    }

    pub async fn exists(&self, account_id: i64) -> Result<bool> {
        let row: Option<(i64,)> =
            sqlx::query_as("SELECT 1 FROM ao3_session_store WHERE account_id = ?")
                .bind(account_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(|err| Ao3Error::Db(format!("check session store: {err}")))?;
        Ok(row.is_some())
    }

    pub async fn list_account_ids(&self) -> Result<Vec<i64>> {
        let rows: Vec<(i64,)> =
            sqlx::query_as("SELECT account_id FROM ao3_session_store ORDER BY account_id")
                .fetch_all(&self.pool)
                .await
                .map_err(|err| Ao3Error::Db(format!("list session store: {err}")))?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }
}

impl fmt::Debug for SessionStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionStore").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "session_store_tests.rs"]
mod tests;
