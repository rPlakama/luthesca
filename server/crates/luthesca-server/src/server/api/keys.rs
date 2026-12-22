//! Personal API-key management and the client introspection endpoint.

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::sqlite::SqliteRow;

use super::runtime::{ApiPolicy, load_policy};
use super::scopes::{self, ScopeDef};
use crate::crypto;
use crate::db::is_unique_violation;
use crate::server::auth::{self, Authenticated};
use crate::server::services::{decode, decode_opt, now_ms};
use crate::server::{ApiError, AppState};

const MAX_KEY_NAME_CHARS: usize = 80;
const MAX_KEYS_LISTED: i64 = 200;
const DAY_MS: i64 = 86_400_000;

/// The personal API-key and client routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/api-keys", get(list_keys).post(create_key))
        .route("/api/v1/api-keys/{id}", delete(revoke_key))
        .route("/api/v1/api-keys/{id}/rotate", post(rotate_key))
        .route("/api/v1/client/me", get(client_me))
}

/// One key row shown to its owner (never includes the token or its hash).
#[derive(Debug, Clone, Serialize)]
pub struct UserKeyView {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub revoked_at: Option<i64>,
    pub active: bool,
}

fn key_view_from_row(row: &SqliteRow, now: i64) -> Result<UserKeyView, ApiError> {
    let scopes_json: String = decode(row, "scopes_json")?;
    let scopes: Vec<String> = serde_json::from_str(&scopes_json).map_err(|error| {
        tracing::error!(%error, "api key scopes_json is not valid JSON");
        ApiError::Internal
    })?;
    let revoked_at: Option<i64> = decode_opt(row, "revoked_at")?;
    let expires_at: Option<i64> = decode_opt(row, "expires_at")?;
    Ok(UserKeyView {
        id: decode(row, "id")?,
        name: decode(row, "name")?,
        prefix: decode(row, "prefix")?,
        scopes,
        created_at: decode(row, "created_at")?,
        last_used_at: decode_opt(row, "last_used_at")?,
        expires_at,
        revoked_at,
        active: revoked_at.is_none() && expires_at.is_none_or(|expiry| expiry > now),
    })
}

fn parse_scopes(raw: &str) -> Result<Vec<String>, ApiError> {
    serde_json::from_str(raw).map_err(|error| {
        tracing::error!(%error, "api key scopes_json is not valid JSON");
        ApiError::Internal
    })
}

fn validate_key_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_KEY_NAME_CHARS {
        return Err(ApiError::BadRequest(
            "key name must be 1-80 characters long",
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "key name must not contain control characters",
        ));
    }
    Ok(name.to_owned())
}

fn resolve_expiry(
    policy: &ApiPolicy,
    requested_days: Option<i64>,
    now: i64,
) -> Result<Option<i64>, ApiError> {
    let days = match requested_days {
        Some(0) => return Ok(None),
        Some(value) if (1..=3650).contains(&value) => value,
        Some(_) => {
            return Err(ApiError::BadRequest(
                "expires_in_days must be between 0 and 3650",
            ));
        }
        None => policy.default_expiry_days,
    };
    if days <= 0 {
        Ok(None)
    } else {
        Ok(Some(now.saturating_add(days.saturating_mul(DAY_MS))))
    }
}

#[derive(Debug, Serialize)]
struct ApiKeysResponse {
    keys: Vec<UserKeyView>,
    can_create: bool,
    policy: ApiPolicy,
    scopes: &'static [ScopeDef],
}

/// `GET /api/v1/api-keys`: the signed-in account's personal keys and policy UI metadata.
async fn list_keys(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<ApiKeysResponse>, ApiError> {
    session.require_browser_session()?;
    let policy = load_policy(&state).await?;
    let now = now_ms();
    let rows = sqlx::query(
        "SELECT id, name, prefix, scopes_json, created_at, last_used_at, expires_at, revoked_at \
         FROM api_keys WHERE account_id = ?1 ORDER BY created_at DESC, id DESC LIMIT ?2",
    )
    .bind(&session.account.id)
    .bind(MAX_KEYS_LISTED)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("list api keys", error))?;
    let mut keys = Vec::with_capacity(rows.len());
    for row in &rows {
        keys.push(key_view_from_row(row, now)?);
    }
    Ok(Json(ApiKeysResponse {
        keys,
        can_create: policy.allows_creation(session.account.role.is_admin()),
        policy,
        scopes: scopes::ALL,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateKeyRequest {
    name: String,
    scopes: Vec<String>,
    #[serde(default)]
    expires_in_days: Option<i64>,
}

/// `POST /api/v1/api-keys`: creates a key and returns its plaintext exactly once.
async fn create_key(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Json(request): Json<CreateKeyRequest>,
) -> Result<Response, ApiError> {
    session.require_browser_session()?;
    let policy = load_policy(&state).await?;
    if !policy.allows_creation(session.account.role.is_admin()) {
        return Err(ApiError::ApiKeysDisabled);
    }
    let name = validate_key_name(&request.name)?;
    let scopes = scopes::validate_scopes(&request.scopes, session.account.role.is_admin())?;
    let now = now_ms();
    let expires_at = resolve_expiry(&policy, request.expires_in_days, now)?;
    let scopes_json = serde_json::to_string(&scopes)
        .map_err(|_| ApiError::BadRequest("scopes must be serializable"))?;
    let id = uuid::Uuid::now_v7().to_string();

    // Count + insert share one write transaction so concurrent creates cannot
    // both pass the per-account cap.
    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin api key creation", error))?;
    let active_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM api_keys WHERE account_id = ?1 AND revoked_at IS NULL \
         AND (expires_at IS NULL OR expires_at > ?2)",
    )
    .bind(&session.account.id)
    .bind(now)
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| ApiError::database("count active api keys", error))?;
    if active_count >= policy.max_keys_per_account {
        return Err(ApiError::Conflict);
    }

    let generated = loop {
        let generated = crypto::generate_api_key()
            .map_err(|error| ApiError::crypto("generate api key", error))?;
        let token_hash = state
            .api_key_pepper
            .hash_token(generated.token.expose())
            .map_err(|error| ApiError::crypto("hash api key", error))?;
        let result = sqlx::query(
            "INSERT INTO api_keys (id, account_id, name, prefix, token_hash, scopes_json, \
             created_at, last_used_at, expires_at, revoked_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, NULL)",
        )
        .bind(&id)
        .bind(&session.account.id)
        .bind(&name)
        .bind(&generated.prefix)
        .bind(&token_hash)
        .bind(&scopes_json)
        .bind(now)
        .bind(expires_at)
        .execute(&mut *transaction)
        .await;
        match result {
            Ok(_) => break generated,
            Err(error) if is_unique_violation(&error) => continue,
            Err(error) => return Err(ApiError::database("create api key", error)),
        }
    };
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit api key creation", error))?;
    state.databases.bump_write_epoch();

    let view = UserKeyView {
        id,
        name,
        prefix: generated.prefix.clone(),
        scopes,
        created_at: now,
        last_used_at: None,
        expires_at,
        revoked_at: None,
        active: true,
    };
    Ok((
        StatusCode::CREATED,
        Json(json!({ "key": view, "token": generated.token.expose() })),
    )
        .into_response())
}

/// `DELETE /api/v1/api-keys/{id}`: revokes one of the account's keys.
async fn revoke_key(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    session.require_browser_session()?;
    let now = now_ms();
    let result = sqlx::query(
        "UPDATE api_keys SET revoked_at = COALESCE(revoked_at, ?1) \
         WHERE id = ?2 AND account_id = ?3",
    )
    .bind(now)
    .bind(&id)
    .bind(&session.account.id)
    .execute(&state.databases.library_write)
    .await
    .map_err(|error| ApiError::database("revoke api key", error))?;
    if result.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(Json(json!({ "ok": true })))
}

/// `POST /api/v1/api-keys/{id}/rotate`: replaces the secret in place.
async fn rotate_key(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    session.require_browser_session()?;
    let policy = load_policy(&state).await?;
    if !policy.allows_creation(session.account.role.is_admin()) {
        return Err(ApiError::ApiKeysDisabled);
    }
    let row = sqlx::query(
        "SELECT name, scopes_json, expires_at, revoked_at FROM api_keys \
         WHERE id = ?1 AND account_id = ?2",
    )
    .bind(&id)
    .bind(&session.account.id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load api key for rotation", error))?
    .ok_or(ApiError::NotFound)?;
    let revoked_at: Option<i64> = decode_opt(&row, "revoked_at")?;
    if revoked_at.is_some() {
        return Err(ApiError::Conflict);
    }
    let name: String = decode(&row, "name")?;
    let scopes_json: String = decode(&row, "scopes_json")?;
    let stored_scopes = parse_scopes(&scopes_json)?;
    let scopes = scopes::validate_scopes(&stored_scopes, session.account.role.is_admin())?;
    let now = now_ms();
    let old_expiry: Option<i64> = decode_opt(&row, "expires_at")?;
    let expires_at = match old_expiry {
        Some(expiry) if expiry > now => Some(expiry),
        Some(_) => resolve_expiry(&policy, Some(policy.default_expiry_days), now)?,
        None => None,
    };

    let generated = loop {
        let generated = crypto::generate_api_key()
            .map_err(|error| ApiError::crypto("generate api key", error))?;
        let token_hash = state
            .api_key_pepper
            .hash_token(generated.token.expose())
            .map_err(|error| ApiError::crypto("hash api key", error))?;
        let result = sqlx::query(
            "UPDATE api_keys SET prefix = ?1, token_hash = ?2, scopes_json = ?3, \
             created_at = ?4, last_used_at = NULL, expires_at = ?5 \
             WHERE id = ?6 AND account_id = ?7 AND revoked_at IS NULL",
        )
        .bind(&generated.prefix)
        .bind(&token_hash)
        .bind(serde_json::to_string(&scopes).unwrap_or_else(|_| "[]".to_owned()))
        .bind(now)
        .bind(expires_at)
        .bind(&id)
        .bind(&session.account.id)
        .execute(&state.databases.library_write)
        .await;
        match result {
            Ok(done) if done.rows_affected() == 0 => return Err(ApiError::Conflict),
            Ok(_) => break generated,
            Err(error) if is_unique_violation(&error) => continue,
            Err(error) => return Err(ApiError::database("rotate api key", error)),
        }
    };
    state.databases.bump_write_epoch();

    let view = UserKeyView {
        id,
        name,
        prefix: generated.prefix.clone(),
        scopes,
        created_at: now,
        last_used_at: None,
        expires_at,
        revoked_at: None,
        active: true,
    };
    Ok(Json(
        json!({ "key": view, "token": generated.token.expose() }),
    ))
}

/// `GET /api/v1/client/me`: client introspection for a Bearer key (or session).
async fn client_me(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let policy = load_policy(&state).await?;
    let libraries = auth::libraries_for_account(&state, &session.account).await?;
    let (auth, rate_limit) = if let Some(key) = &session.api_key {
        (
            json!({
                "type": "api_key",
                "key": {
                    "id": key.id,
                    "name": key.name,
                    "prefix": key.prefix,
                    "scopes": key.scopes,
                },
                "scopes": key.scopes,
            }),
            json!({ "requests_per_minute": policy.max_requests_per_minute }),
        )
    } else {
        (
            json!({ "type": "session", "key": null, "scopes": [] }),
            Value::Null,
        )
    };
    Ok(Json(json!({
        "account": session.account,
        "auth": auth,
        "libraries": libraries,
        "rate_limit": rate_limit,
        "version": env!("CARGO_PKG_VERSION"),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_and_expiry_are_validated() {
        assert_eq!(validate_key_name("  Reader ").expect("name"), "Reader");
        assert!(validate_key_name("").is_err());
        assert!(validate_key_name("bad\nname").is_err());
        let policy = ApiPolicy::default();
        let now = 1_000_000;
        assert_eq!(resolve_expiry(&policy, Some(0), now).expect("never"), None);
        assert_eq!(
            resolve_expiry(&policy, Some(1), now).expect("one day"),
            Some(now + DAY_MS)
        );
        assert!(resolve_expiry(&policy, Some(5000), now).is_err());
    }
}
