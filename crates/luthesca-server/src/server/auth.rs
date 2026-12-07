//! Multi-account sessions, one-time `/setup` bootstrap, login/logout/me, RBAC
//! and self-service sign-up (InitialIMPL §3.2, §A.1.5) in `super::registration`.
//!
//! * `GET /api/v1/setup` exposes `needs_setup` / `registration_enabled`;
//!   `POST /api/v1/setup` creates the first administrator exactly once with
//!   an atomic `INSERT … SELECT … WHERE NOT EXISTS (SELECT 1 FROM accounts)`,
//!   so racing bootstraps cannot both win (`410 setup_locked`). Passwords are
//!   scrypt-hashed and never logged, echoed or stored.
//! * `POST /api/v1/auth/login` verifies the hash, applies the per-IP +
//!   per-username limiter, runs a dummy verify for unknown usernames (timing
//!   guard, T8), rotates the session and returns the session cookie plus the
//!   per-session CSRF token; `POST /api/v1/auth/logout` revokes that session.
//! * `GET /api/v1/auth/me` returns the public profile, role, prefs and granted
//!   libraries — never a password hash, token or ciphertext.
//!
//! Session tokens are 256-bit CSPRNG values; SQLite stores only
//! `HMAC-SHA256(pepper, token)` and the encrypted CSRF secret (T3/T6); the
//! [`Authenticated`]/[`Admin`] extractors are the RBAC surface (T5).

use axum::Router;
use axum::extract::{FromRequestParts, Json, OptionalFromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use super::middleware::ClientIp;
use super::{ApiError, AppState, middleware};
use crate::crypto::{self, AAD_SESSION_CSRF, SecretKey, SecretString};
use crate::db::Databases;

/// Precomputed valid `scrypt` hash for the timing-guard path. It is not a
/// credential (it is only ever compared against, never accepted) and exists so
/// an unknown username costs the same KDF work as a real verification.
const DUMMY_PASSWORD_HASH: &str = "$osl-scrypt$ln=15,r=8,p=1$9f2c1e7a4b6d8035a1c3e5f7092b4d68\
$3a5c7e9b1d2f405162738495a6b7c8d9e0f1a2b3c4d5e6f708192a3b4c5d6e7f";

const MAX_USERNAME_CHARS: usize = 64;
const MAX_DISPLAY_NAME_CHARS: usize = 100;
const MIN_PASSWORD_CHARS: usize = 8;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_USER_AGENT_CHARS: usize = 256;

/// `last_seen_at` is refreshed at most once a minute to keep read-heavy
/// sessions from turning every request into a WAL write.
const LAST_SEEN_REFRESH_SECS: i64 = 60;

const SELECT_SESSION: &str = "SELECT s.token_hash, s.csrf_secret_enc, s.last_seen_at, \
     s.expires_at, a.id, a.username, a.display_name, a.role, a.is_active, a.prefs_json \
     FROM sessions s JOIN accounts a ON a.id = s.account_id WHERE s.token_hash = ?1";

const SELECT_ACCOUNT_BY_USERNAME: &str = "SELECT id, username, display_name, password_hash, \
     role, is_active, prefs_json FROM accounts WHERE username = ?1";

const INSERT_SESSION: &str = "INSERT INTO sessions \
     (token_hash, account_id, csrf_secret_enc, user_agent, created_at, last_seen_at, expires_at) \
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";

/// Atomic in SQLite: concurrent bootstrap attempts serialize on the writer lock.
const INSERT_FIRST_ACCOUNT: &str = "INSERT INTO accounts \
     (id, username, display_name, password_hash, role, is_active, prefs_json, \
      created_at, updated_at) \
     SELECT ?1, ?2, ?3, ?4, 'admin', 1, '{}', ?5, ?6 \
     WHERE NOT EXISTS (SELECT 1 FROM accounts)";

/// The account role from `accounts.role`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Full access, bypasses the library ACL.
    Admin,
    /// Scoped to `account_library_access` grants.
    User,
}

impl Role {
    /// Database/JSON spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::User => "user",
        }
    }

    /// Whether this role bypasses per-library ACL lookups.
    #[must_use]
    pub fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "admin" => Some(Self::Admin),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Public account profile. Holds no secret material.
#[derive(Debug, Clone)]
pub struct Account {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: Role,
    pub prefs: serde_json::Value,
}

/// Serializes the public profile only. Kept explicit (rather than derived) so a
/// future secret field cannot silently join the JSON document (threat T7).
impl Serialize for Account {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut state = serializer.serialize_struct("Account", 5)?;
        state.serialize_field("id", &self.id)?;
        state.serialize_field("username", &self.username)?;
        state.serialize_field("display_name", &self.display_name)?;
        state.serialize_field("role", self.role.as_str())?;
        state.serialize_field("prefs", &self.prefs)?;
        state.end()
    }
}

/// One resolved browser session plus its account.
#[derive(Clone)]
pub struct SessionContext {
    pub account: Account,
    pub token_hash: String,
    pub expires_at: i64,
    /// AES-256-GCM ciphertext of the per-session CSRF secret.
    csrf_secret_enc: String,
}

impl SessionContext {
    /// Decrypts the per-session CSRF secret for constant-time comparison with
    /// the `X-Luthesca-CSRF` request header.
    ///
    /// # Errors
    ///
    /// Fails (`500`) when the stored ciphertext no longer authenticates.
    pub fn csrf_secret(&self, key: &SecretKey) -> Result<SecretString, ApiError> {
        key.decrypt(AAD_SESSION_CSRF, &self.csrf_secret_enc)
            .map_err(|error| ApiError::crypto("decrypt session csrf secret", error))
    }
}

/// The `/health`, `/api/v1/setup` and `/api/v1/auth/*` routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/setup", get(setup_status).post(setup_create))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
}

// ---------------------------------------------------------------------------
// Request/response DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupRequest {
    username: String,
    display_name: Option<String>,
    password: String,
}

#[derive(Debug, Serialize)]
struct SetupStatusResponse {
    needs_setup: bool,
    registration_enabled: bool,
}

#[derive(Debug, Serialize)]
struct SetupResponse {
    account: Account,
}

#[derive(Debug, Serialize)]
struct LoginResponse {
    account: Account,
    /// Session-bound CSRF token the client echoes in `X-Luthesca-CSRF`.
    csrf_token: String,
}

#[derive(Debug, Serialize)]
struct MeResponse {
    account: Account,
    libraries: Vec<LibraryView>,
    /// Session-bound CSRF token the client echoes in `X-Luthesca-CSRF`.
    csrf_token: String,
}

#[derive(Debug, Serialize)]
struct LibraryView {
    id: String,
    name: String,
    media_type: String,
}

#[derive(Debug, Serialize)]
struct OkResponse {
    ok: bool,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// `GET /api/v1/setup`: bootstrap availability plus registration usability.
async fn setup_status(
    State(state): State<AppState>,
) -> Result<Json<SetupStatusResponse>, ApiError> {
    let setup_needed = needs_setup(&state).await?;
    let registration_enabled = state.config.security.allow_registration && !setup_needed;
    Ok(Json(SetupStatusResponse {
        needs_setup: setup_needed,
        registration_enabled,
    }))
}

/// `POST /api/v1/setup`: create the first administrator exactly once.
async fn setup_create(
    State(state): State<AppState>,
    Json(request): Json<SetupRequest>,
) -> Result<Response, ApiError> {
    let SetupRequest {
        username,
        display_name,
        password,
    } = request;
    let username = validate_username(&username)?;
    let display_name = validate_display_name(display_name.as_deref(), &username)?;
    let password = SecretString::new(password);
    validate_password_policy(password.expose())?;

    if !needs_setup(&state).await? {
        return Err(ApiError::SetupLocked);
    }

    let password_hash = state
        .password_hasher
        .hash_password(password.expose())
        .await
        .map_err(|error| ApiError::crypto("hash administrator password", error))?;
    let account_id = Uuid::now_v7().to_string();
    let now = super::services::now_ms();
    let inserted = sqlx::query(INSERT_FIRST_ACCOUNT)
        .bind(&account_id)
        .bind(&username)
        .bind(&display_name)
        .bind(&password_hash)
        .bind(now)
        .bind(now)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("create first administrator", error))?;
    if inserted.rows_affected() == 0 {
        return Err(ApiError::SetupLocked);
    }
    state.databases.bump_write_epoch();
    tracing::info!(account_id = %account_id, "first administrator created; setup is now locked");

    let account = Account {
        id: account_id,
        username,
        display_name,
        role: Role::Admin,
        prefs: serde_json::json!({}),
    };
    Ok((StatusCode::CREATED, Json(SetupResponse { account })).into_response())
}

/// `POST /api/v1/auth/login`: `scrypt` verify → rotated session + CSRF token.
async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(request): Json<LoginRequest>,
) -> Result<Response, ApiError> {
    let LoginRequest { username, password } = request;
    let password = SecretString::new(password);
    let username = validate_username(&username)?;
    validate_login_password(password.expose())?;

    let keys = [
        format!("ip:{ip}"),
        format!("user:{}", username.to_lowercase()),
    ];
    if let Err(retry_after_secs) = state.login_limiter.check_and_record(&keys) {
        return Err(ApiError::TooManyRequests { retry_after_secs });
    }

    let row = sqlx::query(SELECT_ACCOUNT_BY_USERNAME)
        .bind(&username)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load account for login", error))?;
    let Some(row) = row else {
        verify_dummy_password(&state, password.expose()).await;
        tracing::debug!("login rejected");
        return Err(ApiError::Unauthorized);
    };
    let account = account_from_row(&row)?;
    let password_hash: String = decode(&row, "password_hash")?;
    let is_active: i64 = decode(&row, "is_active")?;
    let verified = state
        .password_hasher
        .verify_password(password.expose(), &password_hash)
        .await
        .map_err(|error| ApiError::crypto("verify account password", error))?;
    if !verified || is_active == 0 {
        tracing::debug!("login rejected");
        return Err(ApiError::Unauthorized);
    }

    let session = create_session(&state, &account.id, user_agent(&headers)).await?;
    let max_age = u64::try_from(session.expires_at.saturating_sub(now_unix()))
        .unwrap_or(1)
        .max(1);
    let cookie = middleware::session_cookie(&state, &headers, session.token.expose(), max_age)?;
    let body = LoginResponse {
        account,
        csrf_token: session.csrf_token.expose().to_owned(),
    };
    let mut response = (StatusCode::OK, Json(body)).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

/// `POST /api/v1/auth/logout`: revoke the session row and clear the cookie.
async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    session: Option<Authenticated>,
) -> Result<Response, ApiError> {
    if let Some(Authenticated(session)) = session {
        match revoke_session(&state, &session.token_hash).await {
            Ok(()) => {
                state.databases.bump_write_epoch();
            }
            Err(error) => {
                // The cookie is cleared anyway; the row then expires on its own.
                tracing::error!(error = %error, "logout could not revoke the session row");
            }
        }
    }
    let cookie = middleware::clear_session_cookie(&state, &headers)?;
    let mut response = Json(OkResponse { ok: true }).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    Ok(response)
}

/// `GET /api/v1/auth/me`: profile, role, prefs, permitted libraries and the
/// session CSRF token. No password, token hash or ciphertext is ever included.
async fn me(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<MeResponse>, ApiError> {
    let libraries = libraries_for_account(&state, &session.account).await?;
    let csrf_token = session.csrf_secret(&state.key)?;
    Ok(Json(MeResponse {
        account: session.account,
        libraries,
        csrf_token: csrf_token.expose().to_owned(),
    }))
}

// ---------------------------------------------------------------------------
// Extractors (RBAC surface for later segments)
// ---------------------------------------------------------------------------

/// Extractor: the account and session behind a valid session cookie.
///
/// The mutating-request guard already resolved (and touched) the session, so
/// for guarded routes this reads the extension instead of hitting SQLite again.
#[derive(Clone)]
pub struct Authenticated(pub SessionContext);

impl FromRequestParts<AppState> for Authenticated {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(session) = parts.extensions.get::<SessionContext>() {
            return Ok(Self(session.clone()));
        }
        let Some(token) = middleware::session_token_from_headers(&parts.headers) else {
            return Err(ApiError::Unauthorized);
        };
        let token = token.to_owned();
        load_session(state, &token)
            .await?
            .map(Self)
            .ok_or(ApiError::Unauthorized)
    }
}

impl OptionalFromRequestParts<AppState> for Authenticated {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, Self::Rejection> {
        match <Self as FromRequestParts<AppState>>::from_request_parts(parts, state).await {
            Ok(authenticated) => Ok(Some(authenticated)),
            Err(ApiError::Unauthorized) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// Extractor: an authenticated account whose role is `admin`.
///
/// Returns the generic `401` when unauthenticated and `403` when authenticated
/// without the role, so admin route existence is not leaked to signed-out
/// clients.
#[derive(Clone)]
pub struct Admin(pub Authenticated);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let authenticated =
            <Authenticated as FromRequestParts<AppState>>::from_request_parts(parts, state).await?;
        if authenticated.0.account.role.is_admin() {
            Ok(Self(authenticated))
        } else {
            Err(ApiError::Forbidden)
        }
    }
}

// ---------------------------------------------------------------------------
// Session store
// ---------------------------------------------------------------------------

/// Resolves a raw cookie token to its session, or `None` for unknown, expired
/// or deactivated sessions. Expired rows are deleted lazily; `last_seen_at` is
/// refreshed at most once per [`LAST_SEEN_REFRESH_SECS`].
pub async fn load_session(
    state: &AppState,
    raw_token: &str,
) -> Result<Option<SessionContext>, ApiError> {
    if !middleware::is_session_token(raw_token) {
        return Ok(None);
    }
    let token_hash = state
        .session_pepper
        .hash_token(raw_token)
        .map_err(|error| ApiError::crypto("hash session token", error))?;
    let row = sqlx::query(SELECT_SESSION)
        .bind(&token_hash)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load session", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let account = account_from_row(&row)?;
    let csrf_secret_enc: String = decode(&row, "csrf_secret_enc")?;
    let last_seen_at: i64 = decode(&row, "last_seen_at")?;
    let expires_at: i64 = decode(&row, "expires_at")?;
    let is_active: i64 = decode(&row, "is_active")?;
    let now = now_unix();
    if is_active == 0 || expires_at <= now {
        if let Err(error) = revoke_session(state, &token_hash).await {
            tracing::warn!(error = %error, "failed to delete an expired session row");
        }
        return Ok(None);
    }
    if now.saturating_sub(last_seen_at) >= LAST_SEEN_REFRESH_SECS {
        sqlx::query("UPDATE sessions SET last_seen_at = ?1 WHERE token_hash = ?2")
            .bind(now)
            .bind(&token_hash)
            .execute(&state.databases.library_write)
            .await
            .map_err(|error| ApiError::database("touch session last_seen", error))?;
        state.databases.bump_write_epoch();
    }
    Ok(Some(SessionContext {
        account,
        token_hash,
        expires_at,
        csrf_secret_enc,
    }))
}

/// Deletes one session row (logout/expiry).
async fn revoke_session(state: &AppState, token_hash: &str) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?1")
        .bind(token_hash)
        .execute(&state.databases.library_write)
        .await
        .map(|_| ())
        .map_err(|error| ApiError::database("revoke session", error))
}

pub(crate) struct CreatedSession {
    pub(crate) token: SecretString,
    pub(crate) csrf_token: SecretString,
    pub(crate) expires_at: i64,
}

/// Mints a fresh session for `account_id` and rotates the account's previous
/// session out ("session id regenerated on login"). Stores only the token hash
/// and the encrypted CSRF secret.
pub(crate) async fn create_session(
    state: &AppState,
    account_id: &str,
    user_agent: Option<String>,
) -> Result<CreatedSession, ApiError> {
    let now = now_unix();
    let ttl_secs = i64::from(state.config.security.session_ttl_days).saturating_mul(86_400);
    let expires_at = now.saturating_add(ttl_secs);
    let token = crypto::generate_session_token()
        .map_err(|error| ApiError::crypto("generate session token", error))?;
    let csrf_token = crypto::generate_session_token()
        .map_err(|error| ApiError::crypto("generate session csrf token", error))?;
    let token_hash = state
        .session_pepper
        .hash_token(token.expose())
        .map_err(|error| ApiError::crypto("hash session token", error))?;
    let csrf_secret_enc = state
        .key
        .encrypt(AAD_SESSION_CSRF, csrf_token.expose())
        .map_err(|error| ApiError::crypto("encrypt session csrf secret", error))?;

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin login transaction", error))?;
    sqlx::query("DELETE FROM sessions WHERE account_id = ?1")
        .bind(account_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("rotate previous sessions", error))?;
    sqlx::query(INSERT_SESSION)
        .bind(&token_hash)
        .bind(account_id)
        .bind(&csrf_secret_enc)
        .bind(user_agent)
        .bind(now)
        .bind(now)
        .bind(expires_at)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("insert session", error))?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit login transaction", error))?;
    state.databases.bump_write_epoch();
    Ok(CreatedSession {
        token,
        csrf_token,
        expires_at,
    })
}

/// Dummy `scrypt` verification for unknown usernames (timing guard only).
async fn verify_dummy_password(state: &AppState, password: &str) {
    match state
        .password_hasher
        .verify_password(password, DUMMY_PASSWORD_HASH)
        .await
    {
        Ok(_) => {}
        Err(error) => {
            tracing::error!(error = %error, "dummy scrypt verification failed");
        }
    }
}

// ---------------------------------------------------------------------------
// RBAC / read helpers
// ---------------------------------------------------------------------------

/// May `account` read library roots beyond the explicit grants?
///
/// Administrators bypass the ACL (`account_library_access`); every other role
/// needs a row with `can_read = 1` (threat T5). Callers must still check that
/// the library root itself is enabled and exists.
///
/// # Errors
///
/// Fails (`500`) if the ACL lookup cannot be executed.
pub async fn can_read_library(
    databases: &Databases,
    account: &Account,
    library_id: &str,
) -> Result<bool, ApiError> {
    if account.role.is_admin() {
        return Ok(true);
    }
    let granted: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM account_library_access \
         WHERE account_id = ?1 AND library_id = ?2 AND can_read = 1",
    )
    .bind(&account.id)
    .bind(library_id)
    .fetch_optional(&databases.library_read)
    .await
    .map_err(|error| ApiError::database("check library access", error))?;
    Ok(granted.is_some())
}

pub(crate) async fn needs_setup(state: &AppState) -> Result<bool, ApiError> {
    let (accounts,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM accounts")
        .fetch_one(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("count accounts", error))?;
    Ok(accounts == 0)
}

/// The enabled library roots visible to `account`: all of them for an admin,
/// only explicit `can_read` grants otherwise.
async fn libraries_for_account(
    state: &AppState,
    account: &Account,
) -> Result<Vec<LibraryView>, ApiError> {
    let rows: Vec<SqliteRow> = if account.role.is_admin() {
        sqlx::query(
            "SELECT id, name, media_type FROM library_roots \
             WHERE enabled = 1 ORDER BY name COLLATE NOCASE, id",
        )
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list libraries for admin", error))?
    } else {
        sqlx::query(
            "SELECT lr.id, lr.name, lr.media_type FROM library_roots lr \
             JOIN account_library_access a ON a.library_id = lr.id \
             WHERE a.account_id = ?1 AND a.can_read = 1 AND lr.enabled = 1 \
             ORDER BY lr.name COLLATE NOCASE, lr.id",
        )
        .bind(&account.id)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list libraries for account", error))?
    };
    let mut libraries = Vec::with_capacity(rows.len());
    for row in rows {
        libraries.push(LibraryView {
            id: decode(&row, "id")?,
            name: decode(&row, "name")?,
            media_type: decode(&row, "media_type")?,
        });
    }
    Ok(libraries)
}

// ---------------------------------------------------------------------------
// Row decoding / validation helpers
// ---------------------------------------------------------------------------

/// Decodes one column, logging the failure without any row contents.
fn decode<'r, T>(row: &'r SqliteRow, column: &'static str) -> Result<T, ApiError>
where
    T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    row.try_get(column).map_err(|error| {
        tracing::error!(column, error = %error, "failed to decode database row");
        ApiError::Internal
    })
}

fn account_from_row(row: &SqliteRow) -> Result<Account, ApiError> {
    let role_text: String = decode(row, "role")?;
    let Some(role) = Role::from_db(&role_text) else {
        tracing::error!(role = %role_text, "account row carries an unknown role");
        return Err(ApiError::Internal);
    };
    let prefs_json: String = decode(row, "prefs_json")?;
    Ok(Account {
        id: decode(row, "id")?,
        username: decode(row, "username")?,
        display_name: decode(row, "display_name")?,
        role,
        prefs: parse_prefs(&prefs_json),
    })
}

fn parse_prefs(raw: &str) -> serde_json::Value {
    serde_json::from_str(raw).unwrap_or_else(|error| {
        tracing::warn!(error = %error, "account prefs_json is not valid JSON; using defaults");
        serde_json::Value::Object(serde_json::Map::new())
    })
}

pub(crate) fn validate_username(raw: &str) -> Result<String, ApiError> {
    let username = raw.trim();
    let chars = username.chars().count();
    if chars == 0 || chars > MAX_USERNAME_CHARS {
        return Err(ApiError::BadRequest(
            "username must be 1-64 characters long",
        ));
    }
    if username
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(ApiError::BadRequest(
            "username must not contain whitespace or control characters",
        ));
    }
    Ok(username.to_owned())
}

pub(crate) fn validate_display_name(raw: Option<&str>, username: &str) -> Result<String, ApiError> {
    let Some(raw) = raw else {
        return Ok(username.to_owned());
    };
    let display_name = raw.trim();
    if display_name.is_empty() {
        return Ok(username.to_owned());
    }
    if display_name.chars().count() > MAX_DISPLAY_NAME_CHARS {
        return Err(ApiError::BadRequest(
            "display_name must be at most 100 characters long",
        ));
    }
    if display_name.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "display_name must not contain control characters",
        ));
    }
    Ok(display_name.to_owned())
}

pub(crate) fn validate_password_policy(password: &str) -> Result<(), ApiError> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(ApiError::BadRequest(
            "password must be at least 8 characters long",
        ));
    }
    validate_login_password(password)
}

fn validate_login_password(password: &str) -> Result<(), ApiError> {
    if password.is_empty() {
        return Err(ApiError::BadRequest("password must not be empty"));
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(ApiError::BadRequest(
            "password must be at most 1024 bytes long",
        ));
    }
    Ok(())
}

/// Truncated `User-Agent` for session bookkeeping; never used for decisions.
pub(crate) fn user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(MAX_USER_AGENT_CHARS).collect())
}

/// Seconds since the Unix epoch, clamped at zero.
#[must_use]
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}
