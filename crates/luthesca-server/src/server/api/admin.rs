//! Admin API policy and all-account key oversight.

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::response::Json;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::sqlite::SqliteRow;

use super::runtime::{PolicyPatch, apply_policy_patch, load_policy, save_policy};
use super::scopes;
use crate::server::auth::Admin;
use crate::server::services::{decode, decode_opt, now_ms};
use crate::server::{ApiError, AppState};

const MAX_ADMIN_KEYS: i64 = 500;

/// Admin API policy/oversight routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/api/settings",
            get(get_settings).patch(patch_settings),
        )
        .route("/api/v1/admin/api/keys", get(list_all_keys))
        .route(
            "/api/v1/admin/api/keys/{id}",
            post(revoke_any_key).delete(revoke_any_key),
        )
}

#[derive(Debug, Serialize)]
struct AdminKeyView {
    id: String,
    name: String,
    prefix: String,
    scopes: Vec<String>,
    created_at: i64,
    last_used_at: Option<i64>,
    expires_at: Option<i64>,
    revoked_at: Option<i64>,
    active: bool,
    account_id: String,
    username: String,
    display_name: String,
    role: String,
}

#[derive(Debug, Serialize)]
struct ApiStats {
    total: i64,
    active: i64,
    revoked: i64,
    expired: i64,
    accounts: i64,
}

fn key_from_row(row: &SqliteRow, now: i64) -> Result<AdminKeyView, ApiError> {
    let scopes_json: String = decode(row, "scopes_json")?;
    let scopes: Vec<String> = serde_json::from_str(&scopes_json).map_err(|error| {
        tracing::error!(%error, "api key scopes_json is not valid JSON");
        ApiError::Internal
    })?;
    let revoked_at: Option<i64> = decode_opt(row, "revoked_at")?;
    let expires_at: Option<i64> = decode_opt(row, "expires_at")?;
    Ok(AdminKeyView {
        id: decode(row, "id")?,
        name: decode(row, "name")?,
        prefix: decode(row, "prefix")?,
        scopes,
        created_at: decode(row, "created_at")?,
        last_used_at: decode_opt(row, "last_used_at")?,
        expires_at,
        revoked_at,
        active: revoked_at.is_none() && expires_at.is_none_or(|expiry| expiry > now),
        account_id: decode(row, "account_id")?,
        username: decode(row, "username")?,
        display_name: decode(row, "display_name")?,
        role: decode(row, "role")?,
    })
}

async fn stats(state: &AppState, now: i64) -> Result<ApiStats, ApiError> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS total, \
         COALESCE(SUM(CASE WHEN revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1) \
          THEN 1 ELSE 0 END), 0) AS active, \
         COALESCE(SUM(CASE WHEN revoked_at IS NOT NULL THEN 1 ELSE 0 END), 0) AS revoked, \
         COALESCE(SUM(CASE WHEN revoked_at IS NULL AND expires_at IS NOT NULL \
          AND expires_at <= ?1 THEN 1 ELSE 0 END), 0) AS expired, \
         COUNT(DISTINCT account_id) AS accounts FROM api_keys",
    )
    .bind(now)
    .fetch_one(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load api key stats", error))?;
    Ok(ApiStats {
        total: decode(&row, "total")?,
        active: decode(&row, "active")?,
        revoked: decode(&row, "revoked")?,
        expired: decode(&row, "expired")?,
        accounts: decode(&row, "accounts")?,
    })
}

/// `GET /api/v1/admin/api/settings`: current policy, scope catalogue and stats.
async fn get_settings(
    State(state): State<AppState>,
    Admin(_admin): Admin,
) -> Result<Json<Value>, ApiError> {
    let policy = load_policy(&state).await?;
    let stats = stats(&state, now_ms()).await?;
    Ok(Json(json!({
        "policy": policy,
        "scopes": scopes::ALL,
        "stats": stats,
    })))
}

/// `PATCH /api/v1/admin/api/settings`: update the singleton API policy.
async fn patch_settings(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Json(request): Json<PolicyPatch>,
) -> Result<Json<Value>, ApiError> {
    let current = load_policy(&state).await?;
    let next = apply_policy_patch(&current, request)?;
    let saved = save_policy(&state, &next).await?;
    let stats = stats(&state, now_ms()).await?;
    Ok(Json(json!({
        "policy": saved,
        "scopes": scopes::ALL,
        "stats": stats,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct KeysQuery {
    account_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct AdminKeysResponse {
    keys: Vec<AdminKeyView>,
}

/// `GET /api/v1/admin/api/keys`: all accounts' keys (never secrets or hashes).
async fn list_all_keys(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Query(query): Query<KeysQuery>,
) -> Result<Json<AdminKeysResponse>, ApiError> {
    let now = now_ms();
    let account_id = query
        .account_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    let (sql, bind_account) = if account_id.is_some() {
        (
            "SELECT k.id, k.name, k.prefix, k.scopes_json, k.created_at, k.last_used_at, \
             k.expires_at, k.revoked_at, a.id AS account_id, a.username, a.display_name, a.role \
             FROM api_keys k JOIN accounts a ON a.id = k.account_id \
             WHERE k.account_id = ?1 ORDER BY k.created_at DESC, k.id DESC LIMIT ?2",
            true,
        )
    } else {
        (
            "SELECT k.id, k.name, k.prefix, k.scopes_json, k.created_at, k.last_used_at, \
             k.expires_at, k.revoked_at, a.id AS account_id, a.username, a.display_name, a.role \
             FROM api_keys k JOIN accounts a ON a.id = k.account_id \
             ORDER BY k.created_at DESC, k.id DESC LIMIT ?1",
            false,
        )
    };
    let mut statement = sqlx::query(sql);
    if bind_account {
        statement = statement.bind(account_id.as_deref().unwrap_or_default());
        statement = statement.bind(MAX_ADMIN_KEYS);
    } else {
        statement = statement.bind(MAX_ADMIN_KEYS);
    }
    let rows = statement
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list all api keys", error))?;
    let mut keys = Vec::with_capacity(rows.len());
    for row in &rows {
        keys.push(key_from_row(row, now)?);
    }
    Ok(Json(AdminKeysResponse { keys }))
}

/// `POST|DELETE /api/v1/admin/api/keys/{id}`: revoke any account's key.
async fn revoke_any_key(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let result =
        sqlx::query("UPDATE api_keys SET revoked_at = COALESCE(revoked_at, ?1) WHERE id = ?2")
            .bind(now_ms())
            .bind(&id)
            .execute(&state.databases.library_write)
            .await
            .map_err(|error| ApiError::database("revoke api key as admin", error))?;
    if result.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(Json(json!({ "ok": true })))
}
