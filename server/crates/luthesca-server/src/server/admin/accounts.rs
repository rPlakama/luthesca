//! Admin account management: list, create and patch accounts plus their
//! `account_library_access` grants (split out of [`super`] to keep `admin.rs`
//! under the 800-LOC modularity ceiling).

use std::collections::{HashMap, HashSet};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, patch};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;

use crate::db::is_unique_violation;
use crate::server::auth::{
    Admin, Role, validate_display_name, validate_password_policy, validate_username,
};
use crate::server::catalog::push_placeholders;
use crate::server::services::{decode, now_ms};
use crate::server::{ApiError, AppState};

/// The admin account routes.
pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/admin/accounts",
            get(list_accounts).post(create_account),
        )
        .route("/api/v1/admin/accounts/{id}", patch(update_account))
}

// ---------------------------------------------------------------------------
// Account management
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct AccountsResponse {
    accounts: Vec<AdminAccountView>,
}

#[derive(Debug, Serialize)]
struct AdminAccountView {
    id: String,
    username: String,
    display_name: String,
    role: String,
    is_active: bool,
    prefs: Value,
    created_at: i64,
    updated_at: i64,
    libraries: Vec<GrantView>,
}

#[derive(Debug, Serialize)]
struct GrantView {
    library_id: String,
    can_read: bool,
}

#[derive(Debug, Deserialize)]
struct AccountCreate {
    username: String,
    #[serde(default)]
    display_name: Option<String>,
    password: String,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    libraries: Option<Vec<GrantInput>>,
}

#[derive(Debug, Deserialize)]
struct AccountPatch {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    is_active: Option<bool>,
    /// Full replacement grant list when present.
    #[serde(default)]
    libraries: Option<Vec<GrantInput>>,
}

#[derive(Debug, Clone, Deserialize)]
struct GrantInput {
    library_id: String,
    #[serde(default)]
    can_read: Option<bool>,
}

/// `GET /api/v1/admin/accounts`.
async fn list_accounts(
    State(state): State<AppState>,
    Admin(_admin): Admin,
) -> Result<Json<AccountsResponse>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, username, display_name, role, is_active, prefs_json, created_at, updated_at \
         FROM accounts ORDER BY created_at ASC, username COLLATE NOCASE",
    )
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("list accounts", error))?;
    // Batch the per-account grant lookup instead of one query per account.
    let ids: Vec<String> = rows
        .iter()
        .map(|row| decode(row, "id"))
        .collect::<Result<_, _>>()?;
    let mut grants_by_account: HashMap<String, Vec<GrantView>> = HashMap::new();
    for chunk in ids.chunks(crate::db::IN_BATCH) {
        let mut sql = String::from(
            "SELECT account_id, library_id, can_read FROM account_library_access \
             WHERE account_id IN (",
        );
        push_placeholders(&mut sql, chunk.len());
        sql.push_str(") ORDER BY account_id, library_id");
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for id in chunk {
            query = query.bind(id);
        }
        let grant_rows = query
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("list account grants", error))?;
        for grant in grant_rows {
            let account_id: String = decode(&grant, "account_id")?;
            grants_by_account
                .entry(account_id)
                .or_default()
                .push(GrantView {
                    library_id: decode(&grant, "library_id")?,
                    can_read: decode::<i64>(&grant, "can_read")? != 0,
                });
        }
    }
    let mut accounts = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = decode(&row, "id")?;
        let libraries = grants_by_account.remove(&id).unwrap_or_default();
        accounts.push(account_view_from_row(&row, libraries)?);
    }
    Ok(Json(AccountsResponse { accounts }))
}

/// Builds one admin account view from a row plus its already-loaded grants.
fn account_view_from_row(
    row: &sqlx::sqlite::SqliteRow,
    libraries: Vec<GrantView>,
) -> Result<AdminAccountView, ApiError> {
    let prefs_json: String = decode(row, "prefs_json")?;
    Ok(AdminAccountView {
        id: decode(row, "id")?,
        username: decode(row, "username")?,
        display_name: decode(row, "display_name")?,
        role: decode(row, "role")?,
        is_active: decode::<i64>(row, "is_active")? != 0,
        prefs: serde_json::from_str(&prefs_json).unwrap_or(Value::Object(serde_json::Map::new())),
        created_at: decode(row, "created_at")?,
        updated_at: decode(row, "updated_at")?,
        libraries,
    })
}

/// Loads grants for one account and builds its admin view.
async fn account_view(
    state: &AppState,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<AdminAccountView, ApiError> {
    let id: String = decode(row, "id")?;
    let grants = sqlx::query(
        "SELECT library_id, can_read FROM account_library_access \
         WHERE account_id = ?1 ORDER BY library_id",
    )
    .bind(&id)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load account grants", error))?;
    let mut libraries = Vec::with_capacity(grants.len());
    for grant in grants {
        libraries.push(GrantView {
            library_id: decode(&grant, "library_id")?,
            can_read: decode::<i64>(&grant, "can_read")? != 0,
        });
    }
    account_view_from_row(row, libraries)
}

/// `POST /api/v1/admin/accounts`.
async fn create_account(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Json(request): Json<AccountCreate>,
) -> Result<Response, ApiError> {
    let username = validate_username(&request.username)?;
    let display_name = validate_display_name(request.display_name.as_deref(), &username)?;
    validate_password_policy(&request.password)?;
    let role = parse_role(request.role.as_deref().unwrap_or("user"))?;
    let grants = request.libraries.unwrap_or_default();
    let grants = normalize_grants(&state, grants).await?;
    let password_hash = state
        .password_hasher
        .hash_password(&request.password)
        .await
        .map_err(|error| ApiError::crypto("hash account password", error))?;
    let id = uuid::Uuid::now_v7().to_string();
    let now = now_ms();

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin account creation", error))?;
    let inserted = sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, '{}', ?6, ?7)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&display_name)
    .bind(&password_hash)
    .bind(role.as_str())
    .bind(now)
    .bind(now)
    .execute(&mut *transaction)
    .await;
    match inserted {
        Ok(_) => {}
        Err(error) if is_unique_violation(&error) => return Err(ApiError::Conflict),
        Err(error) => return Err(ApiError::database("create account", error)),
    }
    for grant in &grants {
        sqlx::query(
            "INSERT INTO account_library_access (account_id, library_id, can_read) \
             VALUES (?1, ?2, ?3)",
        )
        .bind(&id)
        .bind(&grant.library_id)
        .bind(i64::from(grant.can_read))
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("grant library access", error))?;
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit account creation", error))?;
    state.databases.bump_write_epoch();

    let row = sqlx::query(
        "SELECT id, username, display_name, role, is_active, prefs_json, created_at, updated_at \
         FROM accounts WHERE id = ?1",
    )
    .bind(&id)
    .fetch_one(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("reload created account", error))?;
    let view = account_view(&state, &row).await?;
    Ok((StatusCode::CREATED, Json(json!({ "account": view }))).into_response())
}

/// `PATCH /api/v1/admin/accounts/{id}`.
async fn update_account(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Path(id): Path<String>,
    Json(request): Json<AccountPatch>,
) -> Result<Json<Value>, ApiError> {
    // Slow/validation work happens before the transaction; the account row is
    // re-read **inside** it so the last-admin guard cannot race a concurrent
    // demotion/deactivation (review A3 TOCTOU).
    let display_name: Option<String> = request
        .display_name
        .as_deref()
        .map(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(ApiError::BadRequest(
                    "display_name must be 1-100 characters long",
                ));
            }
            validate_display_name(Some(trimmed), trimmed)
        })
        .transpose()?;
    let grants = match request.libraries {
        Some(grants) => Some(normalize_grants(&state, grants).await?),
        None => None,
    };
    let password_hash = match request.password.as_deref() {
        Some(password) => {
            validate_password_policy(password)?;
            Some(
                state
                    .password_hasher
                    .hash_password(password)
                    .await
                    .map_err(|error| ApiError::crypto("hash account password", error))?,
            )
        }
        None => None,
    };

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin account update", error))?;
    let row = sqlx::query("SELECT id, role, is_active FROM accounts WHERE id = ?1")
        .bind(&id)
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("load account for update", error))?
        .ok_or(ApiError::NotFound)?;
    let current_role: String = decode(&row, "role")?;
    let was_active = decode::<i64>(&row, "is_active")? != 0;
    let role = match request.role.as_deref() {
        Some(raw) => parse_role(raw)?,
        None => parse_role(&current_role)?,
    };
    let is_active = request.is_active.unwrap_or(was_active);
    if current_role == "admin" && (!is_active || !role.is_admin()) {
        let other_admins: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM accounts WHERE role = 'admin' AND is_active = 1 AND id <> ?1",
        )
        .bind(&id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|error| ApiError::database("count remaining administrators", error))?;
        if other_admins == 0 {
            return Err(ApiError::Conflict);
        }
    }
    let password_reset = password_hash.is_some();
    let updated = sqlx::query(
        "UPDATE accounts SET display_name = COALESCE(?1, display_name), \
         password_hash = COALESCE(?2, password_hash), role = ?3, is_active = ?4, updated_at = ?5 \
         WHERE id = ?6",
    )
    .bind(display_name)
    .bind(password_hash)
    .bind(role.as_str())
    .bind(i64::from(is_active))
    .bind(now_ms())
    .bind(&id)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::database("update account", error))?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    if password_reset || !is_active {
        sqlx::query("DELETE FROM sessions WHERE account_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("revoke account sessions", error))?;
    }
    if let Some(grants) = grants {
        sqlx::query("DELETE FROM account_library_access WHERE account_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("clear account grants", error))?;
        for grant in &grants {
            sqlx::query(
                "INSERT INTO account_library_access (account_id, library_id, can_read) \
                 VALUES (?1, ?2, ?3)",
            )
            .bind(&id)
            .bind(&grant.library_id)
            .bind(i64::from(grant.can_read))
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("grant library access", error))?;
        }
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit account update", error))?;
    state.databases.bump_write_epoch();

    let row = sqlx::query(
        "SELECT id, username, display_name, role, is_active, prefs_json, created_at, updated_at \
         FROM accounts WHERE id = ?1",
    )
    .bind(&id)
    .fetch_one(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("reload updated account", error))?;
    let view = account_view(&state, &row).await?;
    Ok(Json(json!({ "account": view })))
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------

fn parse_role(raw: &str) -> Result<Role, ApiError> {
    match raw.trim() {
        "admin" => Ok(Role::Admin),
        "user" => Ok(Role::User),
        _ => Err(ApiError::BadRequest("role must be admin or user")),
    }
}

/// Validates grant library ids and de-duplicates them.
async fn normalize_grants(
    state: &AppState,
    grants: Vec<GrantInput>,
) -> Result<Vec<GrantView>, ApiError> {
    let mut seen = HashSet::with_capacity(grants.len());
    let mut unique = Vec::with_capacity(grants.len());
    for grant in grants {
        if !seen.insert(grant.library_id.clone()) {
            continue;
        }
        unique.push(grant);
    }
    // One batched existence check instead of one query per grant.
    let mut known: HashSet<String> = HashSet::with_capacity(unique.len());
    for chunk in unique.chunks(crate::db::IN_BATCH) {
        let mut sql = String::from("SELECT id FROM library_roots WHERE id IN (");
        push_placeholders(&mut sql, chunk.len());
        sql.push(')');
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for grant in chunk {
            query = query.bind(&grant.library_id);
        }
        let rows = query
            .fetch_all(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("verify grant library", error))?;
        for row in &rows {
            known.insert(decode(row, "id")?);
        }
    }
    let mut normalized = Vec::with_capacity(unique.len());
    for grant in unique {
        if !known.contains(&grant.library_id) {
            return Err(ApiError::BadRequest("unknown library_id in grant list"));
        }
        normalized.push(GrantView {
            library_id: grant.library_id,
            can_read: grant.can_read.unwrap_or(true),
        });
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_rejects_unsafe_account_input() {
        assert_eq!(validate_username("  alice ").expect("username"), "alice");
        assert!(validate_username("").is_err());
        assert!(validate_username("a b").is_err());
        assert!(validate_username(&"a".repeat(65)).is_err());
        assert!(validate_password_policy("short").is_err());
        assert!(validate_password_policy("long enough").is_ok());
        assert!(validate_display_name(Some("x\ny"), "fallback").is_err());
        assert_eq!(
            validate_display_name(Some("  Ada Lovelace "), "fallback").expect("display"),
            "Ada Lovelace"
        );
    }

    #[test]
    fn roles_parse_strictly() {
        assert_eq!(parse_role("admin").expect("admin"), Role::Admin);
        assert_eq!(parse_role("user").expect("user"), Role::User);
        assert!(parse_role("superuser").is_err());
        assert!(!Role::User.is_admin());
    }
}
