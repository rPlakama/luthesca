//! Account collections and ordered collection items (`GET/POST/PATCH/DELETE
//! /api/v1/collections`).
//!
//! Split out of [`super`] to keep the user-state handlers inside the 800-LOC
//! ceiling. Every statement is scoped by `auth.account_id`; item writes first
//! verify the referenced works through the catalog ACL, so a collection can
//! never expose another library's content (threat T5).

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::AssertSqlSafe;

use crate::server::auth::Authenticated;
use crate::server::catalog::{ensure_works_readable, push_placeholders, readable_library_ids};
use crate::server::services::{decode, decode_opt, now_ms};
use crate::server::{ApiError, AppState};

/// Appends the readable-library ACL predicate for the `works w` alias.
///
/// Administrators resolve to every enabled library, users to their
/// `account_library_access can_read = 1` grants (review B2b: revoking a grant
/// must hide titles/formats from collections, not just from the catalog).
fn push_library_acl(sql: &mut String, allowed: &[String]) {
    if allowed.is_empty() {
        sql.push_str("1 = 0");
        return;
    }
    sql.push_str("w.library_id IN (");
    push_placeholders(sql, allowed.len());
    sql.push(')');
}

/// Longest collection name/description.
const MAX_COLLECTION_NAME_CHARS: usize = 100;
const MAX_COLLECTION_DESCRIPTION_CHARS: usize = 2000;
/// Maximum items returned for one collection.
const COLLECTION_ITEM_PAGE: i64 = 500;

/// The collection routes.
pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/collections",
            get(list_collections).post(create_collection),
        )
        .route(
            "/api/v1/collections/{id}",
            get(collection_detail)
                .patch(update_collection)
                .delete(delete_collection),
        )
}

// ---------------------------------------------------------------------------
// Collections
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct CollectionsResponse {
    collections: Vec<CollectionView>,
}

#[derive(Debug, Serialize)]
struct CollectionView {
    id: String,
    name: String,
    description: String,
    created_at: i64,
    updated_at: i64,
    item_count: i64,
}

#[derive(Debug, Deserialize)]
struct CreateCollection {
    name: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateCollection {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// Full ordered item list; when present it replaces the collection order.
    #[serde(default)]
    items: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct CollectionDetailResponse {
    collection: CollectionView,
    items: Vec<CollectionItemView>,
}

#[derive(Debug, Serialize)]
struct CollectionItemView {
    work_id: String,
    position: i64,
    title: String,
    media_type: String,
    format: String,
    cover_id: Option<String>,
    cover_url: Option<String>,
}

/// `GET /api/v1/collections`.
async fn list_collections(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
) -> Result<Json<CollectionsResponse>, ApiError> {
    let allowed = readable_library_ids(&state, &session.account).await?;
    let mut sql = String::from(
        "SELECT c.id, c.name, c.description, c.created_at, c.updated_at, \
         (SELECT COUNT(*) FROM collection_items ci JOIN works w ON w.id = ci.work_id \
          WHERE ci.collection_id = c.id AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(
        ") AS item_count FROM collections c WHERE c.account_id = ? \
                  ORDER BY c.updated_at DESC, c.id",
    );
    let mut query = sqlx::query(AssertSqlSafe(sql));
    for library_id in &allowed {
        query = query.bind(library_id);
    }
    let rows = query
        .bind(&session.account.id)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list collections", error))?;
    let mut collections = Vec::with_capacity(rows.len());
    for row in rows {
        collections.push(collection_from_row(&row)?);
    }
    Ok(Json(CollectionsResponse { collections }))
}

fn collection_from_row(row: &sqlx::sqlite::SqliteRow) -> Result<CollectionView, ApiError> {
    Ok(CollectionView {
        id: decode(row, "id")?,
        name: decode(row, "name")?,
        description: decode(row, "description")?,
        created_at: decode(row, "created_at")?,
        updated_at: decode(row, "updated_at")?,
        item_count: decode(row, "item_count")?,
    })
}

/// `POST /api/v1/collections`.
async fn create_collection(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Json(request): Json<CreateCollection>,
) -> Result<Response, ApiError> {
    let name = validate_collection_name(&request.name)?;
    let description = validate_description(request.description.as_deref())?;
    let id = uuid::Uuid::now_v7().to_string();
    let now = now_ms();
    let inserted = sqlx::query(
        "INSERT INTO collections (id, account_id, name, description, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(&id)
    .bind(&session.account.id)
    .bind(&name)
    .bind(&description)
    .bind(now)
    .bind(now)
    .execute(&state.databases.library_write)
    .await;
    match inserted {
        Ok(_) => {
            state.databases.bump_write_epoch();
            let view = CollectionView {
                id,
                name,
                description,
                created_at: now,
                updated_at: now,
                item_count: 0,
            };
            let body = serde_json::json!({ "collection": view });
            Ok((StatusCode::CREATED, Json(body)).into_response())
        }
        Err(error) if is_unique_violation(&error) => Err(ApiError::Conflict),
        Err(error) => Err(ApiError::database("create collection", error)),
    }
}

fn validate_collection_name(raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_COLLECTION_NAME_CHARS {
        return Err(ApiError::BadRequest(
            "collection name must be 1-100 characters long",
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "collection name must not contain control characters",
        ));
    }
    Ok(name.to_owned())
}

fn validate_description(raw: Option<&str>) -> Result<String, ApiError> {
    let description = raw.unwrap_or("").trim();
    if description.chars().count() > MAX_COLLECTION_DESCRIPTION_CHARS {
        return Err(ApiError::BadRequest(
            "collection description must be at most 2000 characters long",
        ));
    }
    if description.chars().any(char::is_control) {
        return Err(ApiError::BadRequest(
            "collection description must not contain control characters",
        ));
    }
    Ok(description.to_owned())
}

/// `GET /api/v1/collections/{id}`: collection + ordered, ACL-filtered items.
async fn collection_detail(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<Json<CollectionDetailResponse>, ApiError> {
    let allowed = readable_library_ids(&state, &session.account).await?;
    let mut sql = String::from(
        "SELECT c.id, c.name, c.description, c.created_at, c.updated_at, \
         (SELECT COUNT(*) FROM collection_items ci JOIN works w ON w.id = ci.work_id \
          WHERE ci.collection_id = c.id AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(") AS item_count FROM collections c WHERE c.id = ? AND c.account_id = ?");
    let mut query = sqlx::query(AssertSqlSafe(sql));
    for library_id in &allowed {
        query = query.bind(library_id);
    }
    let row = query
        .bind(&id)
        .bind(&session.account.id)
        .fetch_optional(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load collection", error))?
        .ok_or(ApiError::NotFound)?;
    let collection = collection_from_row(&row)?;
    let mut items_sql = String::from(
        "SELECT ci.work_id, ci.position, w.title, w.media_type, w.format, w.cover_id \
         FROM collection_items ci JOIN works w ON w.id = ci.work_id \
         WHERE ci.collection_id = ? AND ",
    );
    push_library_acl(&mut items_sql, &allowed);
    items_sql.push_str(" ORDER BY ci.position ASC, ci.added_at ASC LIMIT ?");
    let mut items_query = sqlx::query(AssertSqlSafe(items_sql)).bind(&id);
    for library_id in &allowed {
        items_query = items_query.bind(library_id);
    }
    let item_rows = items_query
        .bind(COLLECTION_ITEM_PAGE)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("load collection items", error))?;
    let mut items = Vec::with_capacity(item_rows.len());
    for row in item_rows {
        let work_id: String = decode(&row, "work_id")?;
        let cover_id: Option<String> = decode_opt(&row, "cover_id")?;
        items.push(CollectionItemView {
            cover_url: crate::server::catalog::cover_url(&work_id, cover_id.as_deref()),
            work_id,
            position: decode(&row, "position")?,
            title: decode(&row, "title")?,
            media_type: decode(&row, "media_type")?,
            format: decode(&row, "format")?,
            cover_id,
        });
    }
    Ok(Json(CollectionDetailResponse { collection, items }))
}

/// `PATCH /api/v1/collections/{id}`: rename, re-describe and/or reorder items.
async fn update_collection(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
    Json(request): Json<UpdateCollection>,
) -> Result<Json<CollectionDetailResponse>, ApiError> {
    let account_id = &session.account.id;
    let existing = sqlx::query(
        "SELECT id, name, description FROM collections WHERE id = ?1 AND account_id = ?2",
    )
    .bind(&id)
    .bind(account_id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load collection for update", error))?
    .ok_or(ApiError::NotFound)?;
    let current_name: String = decode(&existing, "name")?;
    let current_description: String = decode(&existing, "description")?;
    let name = match request.name.as_deref() {
        Some(raw) => validate_collection_name(raw)?,
        None => current_name,
    };
    let description = match request.description.as_deref() {
        Some(raw) => validate_description(Some(raw))?,
        None => current_description,
    };
    let now = now_ms();

    let mut transaction = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|error| ApiError::database("begin collection update", error))?;
    let updated = sqlx::query(
        "UPDATE collections SET name = ?1, description = ?2, updated_at = ?3 \
         WHERE id = ?4 AND account_id = ?5",
    )
    .bind(&name)
    .bind(&description)
    .bind(now)
    .bind(&id)
    .bind(account_id)
    .execute(&mut *transaction)
    .await;
    if let Err(error) = updated {
        if is_unique_violation(&error) {
            return Err(ApiError::Conflict);
        }
        return Err(ApiError::database("update collection", error));
    }
    if let Some(items) = request.items {
        let ordered = dedupe_work_ids(items);
        ensure_works_readable(&state, &session.account, &ordered).await?;
        sqlx::query("DELETE FROM collection_items WHERE collection_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("clear collection items", error))?;
        for (position, work_id) in ordered.iter().enumerate() {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            sqlx::query(
                "INSERT INTO collection_items (collection_id, work_id, position, added_at) \
                 VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(&id)
            .bind(work_id)
            .bind(position)
            .bind(now)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("insert collection item", error))?;
        }
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit collection update", error))?;
    state.databases.bump_write_epoch();
    collection_detail(State(state), Authenticated(session), Path(id)).await
}

/// De-duplicates a work id list while preserving order.
fn dedupe_work_ids(items: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    items
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

/// `DELETE /api/v1/collections/{id}`.
async fn delete_collection(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let deleted = sqlx::query("DELETE FROM collections WHERE id = ?1 AND account_id = ?2")
        .bind(&id)
        .bind(&session.account.id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("delete collection", error))?;
    if deleted.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    state.databases.bump_write_epoch();
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// SQLite reports UNIQUE violations with this message; map to `409 conflict`.
fn is_unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.message().contains("UNIQUE constraint failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_names_and_descriptions_are_validated() {
        assert_eq!(
            validate_collection_name("  Favourites ").expect("name"),
            "Favourites"
        );
        assert!(validate_collection_name("   ").is_err());
        assert!(validate_collection_name(&"x".repeat(MAX_COLLECTION_NAME_CHARS + 1)).is_err());
        assert!(
            validate_description(Some(&"x".repeat(MAX_COLLECTION_DESCRIPTION_CHARS + 1))).is_err()
        );
        assert!(validate_description(Some("bad\nline")).is_err());
    }

    #[test]
    fn dedupe_preserves_first_occurrence_order() {
        let items = vec![
            "b".to_owned(),
            "a".to_owned(),
            "b".to_owned(),
            "c".to_owned(),
        ];
        assert_eq!(dedupe_work_ids(items), vec!["b", "a", "c"]);
    }
}
