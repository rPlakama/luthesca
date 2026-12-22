//! Account collections and ordered collection items (`GET/POST/PATCH/DELETE
//! /api/v1/collections`).
//!
//! Split out of [`super`] to keep the user-state handlers inside the 800-LOC
//! ceiling. Every statement is scoped by `auth.account_id`; item writes first
//! verify the referenced works through the catalog ACL, so a collection can
//! never expose another library's content (threat T5).

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::AssertSqlSafe;

use crate::db::is_unique_violation;
use crate::server::auth::Authenticated;
use crate::server::catalog::{
    ensure_works_readable, push_library_acl, push_placeholders, readable_library_ids,
};
use crate::server::services::{Services, decode, decode_opt, now_ms};
use crate::server::{ApiError, AppState};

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
    source_kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    ao3_work_id: Option<String>,
    work_id: String,
    position: i64,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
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
         ((SELECT COUNT(*) FROM collection_items ci JOIN works w ON w.id = ci.work_id \
           WHERE ci.collection_id = c.id AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(
        ") + (SELECT COUNT(*) FROM collection_ao3_items ca WHERE ca.collection_id = c.id)) \
         AS item_count FROM collections c WHERE c.account_id = ? \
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
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(id): Path<String>,
) -> Result<Json<CollectionDetailResponse>, ApiError> {
    let allowed = readable_library_ids(&state, &session.account).await?;
    let mut sql = String::from(
        "SELECT c.id, c.name, c.description, c.created_at, c.updated_at, \
         ((SELECT COUNT(*) FROM collection_items ci JOIN works w ON w.id = ci.work_id \
           WHERE ci.collection_id = c.id AND ",
    );
    push_library_acl(&mut sql, &allowed);
    sql.push_str(
        ") + (SELECT COUNT(*) FROM collection_ao3_items ca WHERE ca.collection_id = c.id)) \
         AS item_count FROM collections c WHERE c.id = ? AND c.account_id = ?",
    );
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
        "SELECT ci.work_id, ci.position, w.title, w.author, w.media_type, w.format, w.cover_id \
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
            source_kind: "local",
            ao3_work_id: None,
            cover_url: crate::server::catalog::cover_url(&work_id, cover_id.as_deref()),
            work_id,
            position: decode(&row, "position")?,
            title: decode(&row, "title")?,
            author: decode_opt(&row, "author")?,
            media_type: decode(&row, "media_type")?,
            format: decode(&row, "format")?,
            cover_id,
        });
    }

    let ao3_rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT ao3_work_id, position FROM collection_ao3_items \
         WHERE collection_id = ?1 ORDER BY position ASC, added_at ASC LIMIT ?2",
    )
    .bind(&id)
    .bind(COLLECTION_ITEM_PAGE)
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("load collection ao3 items", error))?;

    if !ao3_rows.is_empty() {
        let ao3_svc = if services.ao3.features().await.ao3_enabled {
            services.ao3.service().await.ok()
        } else {
            None
        };
        let ao3_ids: Vec<String> = ao3_rows.iter().map(|(id, _)| id.clone()).collect();
        let ao3_meta = lookup_ao3_meta_batch(ao3_svc.as_deref(), &ao3_ids).await;
        for (ao3_work_id, position) in ao3_rows {
            let (title, author) = ao3_meta
                .get(&ao3_work_id)
                .cloned()
                .unwrap_or_else(|| (format!("AO3 #{ao3_work_id}"), None));
            items.push(CollectionItemView {
                source_kind: "ao3instance",
                ao3_work_id: Some(ao3_work_id.clone()),
                work_id: format!("ao3:{ao3_work_id}"),
                position,
                title,
                author,
                media_type: "novel".to_owned(),
                format: "html".to_owned(),
                cover_id: None,
                cover_url: None,
            });
        }
        items.sort_by_key(|item| item.position);
    }

    Ok(Json(CollectionDetailResponse { collection, items }))
}

async fn lookup_ao3_meta_batch(
    svc: Option<&luthesca_ao3::Ao3Service>,
    work_ids: &[String],
) -> HashMap<String, (String, Option<String>)> {
    let mut out = HashMap::with_capacity(work_ids.len());
    let Some(svc) = svc else {
        return out;
    };
    for chunk in work_ids.chunks(crate::db::IN_BATCH) {
        let mut placeholders = String::new();
        push_placeholders(&mut placeholders, chunk.len());
        let sql = format!(
            "SELECT work_id, title, authors_json FROM ao3_works WHERE work_id IN ({placeholders})"
        );
        let mut q = sqlx::query_as::<_, (String, String, String)>(AssertSqlSafe(sql));
        for wid in chunk {
            q = q.bind(wid);
        }
        if let Ok(rows) = q.fetch_all(svc.db().pool()).await {
            for (wid, title, authors_json) in rows {
                let authors: Vec<String> = serde_json::from_str(&authors_json).unwrap_or_default();
                let author = if authors.is_empty() {
                    None
                } else {
                    Some(authors.join(", "))
                };
                out.insert(wid, (title, author));
            }
        }
    }
    out
}

/// `PATCH /api/v1/collections/{id}`: rename, re-describe and/or reorder items.
async fn update_collection(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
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

    // Validate the ordered item list — including catalog ACL readability — before
    // the single write transaction starts, so a rejected request never holds
    // the writer lock and FK/ACL races cannot interleave with the delete+insert.
    let mut replace_items = false;
    let mut local_items: Vec<(i64, String)> = Vec::new();
    let mut ao3_items: Vec<(i64, String)> = Vec::new();
    if let Some(items) = request.items {
        replace_items = true;
        let ordered = dedupe_work_ids(items);
        for (position, raw) in ordered.into_iter().enumerate() {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            if let Some(ao3_id) = raw.strip_prefix("ao3:") {
                let ao3_id = ao3_id.trim();
                if ao3_id.is_empty() || !ao3_id.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(ApiError::BadRequest("invalid AO3 work id in collection"));
                }
                ao3_items.push((position, ao3_id.to_owned()));
            } else {
                local_items.push((position, raw));
            }
        }
        let local_only: Vec<String> = local_items.iter().map(|(_, id)| id.clone()).collect();
        if !local_only.is_empty() {
            ensure_works_readable(&state, &session.account, &local_only).await?;
        }
    }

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
    if replace_items {
        sqlx::query("DELETE FROM collection_items WHERE collection_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("clear collection items", error))?;
        sqlx::query("DELETE FROM collection_ao3_items WHERE collection_id = ?1")
            .bind(&id)
            .execute(&mut *transaction)
            .await
            .map_err(|error| ApiError::database("clear collection ao3 items", error))?;
        for chunk in local_items.chunks(crate::db::INSERT_BATCH) {
            let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "INSERT INTO collection_items (collection_id, work_id, position, added_at) ",
            );
            query.push_values(chunk, |mut values, item| {
                values
                    .push_bind(&id)
                    .push_bind(item.1.as_str())
                    .push_bind(item.0)
                    .push_bind(now);
            });
            query
                .build()
                .execute(&mut *transaction)
                .await
                .map_err(|error| ApiError::database("insert collection item", error))?;
        }
        for chunk in ao3_items.chunks(crate::db::INSERT_BATCH) {
            let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
                "INSERT INTO collection_ao3_items \
                 (collection_id, ao3_work_id, position, added_at) ",
            );
            query.push_values(chunk, |mut values, item| {
                values
                    .push_bind(&id)
                    .push_bind(item.1.as_str())
                    .push_bind(item.0)
                    .push_bind(now);
            });
            query
                .build()
                .execute(&mut *transaction)
                .await
                .map_err(|error| ApiError::database("insert collection ao3 item", error))?;
        }
    }
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::database("commit collection update", error))?;
    state.databases.bump_write_epoch();
    collection_detail(
        State(state),
        Extension(services),
        Authenticated(session),
        Path(id),
    )
    .await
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
