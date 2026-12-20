//! Per-account work likes (`GET /api/v1/likes`, `GET/PUT/DELETE
//! /api/v1/works/{work_id}/like`).
//!
//! Likes are private account state: every query binds `account_id` and every
//! work mutation first passes [`load_work`] so a user cannot like or read a
//! work from a library they are not permitted to access (threat T5).

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::response::Json;
use axum::routing::get;
use serde::{Deserialize, Serialize};
use sqlx::AssertSqlSafe;

use crate::server::auth::Authenticated;
use crate::server::catalog::{
    WorkSummary, build_summaries, list_select, load_work, push_placeholders, readable_library_ids,
};
use crate::server::services::{decode, now_ms};
use crate::server::{ApiError, AppState};

/// Default and hard ceiling for one likes listing.
const LIKES_DEFAULT_LIMIT: i64 = 200;
const LIKES_MAX_LIMIT: i64 = 500;

/// The work-like routes.
pub fn router() -> Router<AppState> {
    Router::new().route("/api/v1/likes", get(list_likes)).route(
        "/api/v1/works/{work_id}/like",
        get(get_like)
            .put(put_like)
            .post(put_like)
            .delete(delete_like),
    )
}

#[derive(Debug, Serialize)]
struct LikeStateResponse {
    liked: bool,
    liked_at: Option<i64>,
}

#[derive(Debug, Serialize)]
struct LikesResponse {
    items: Vec<WorkSummary>,
}

#[derive(Debug, Default, Deserialize)]
struct LikesQuery {
    limit: Option<i64>,
}

/// `GET /api/v1/likes`: liked works still readable by the calling account.
async fn list_likes(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Query(query): Query<LikesQuery>,
) -> Result<Json<LikesResponse>, ApiError> {
    let allowed = readable_library_ids(&state, &session.account).await?;
    if allowed.is_empty() {
        return Ok(Json(LikesResponse { items: Vec::new() }));
    }
    let limit = query
        .limit
        .unwrap_or(LIKES_DEFAULT_LIMIT)
        .clamp(1, LIKES_MAX_LIMIT);
    let mut sql = list_select();
    sql.push_str(" WHERE w.library_id IN (");
    push_placeholders(&mut sql, allowed.len());
    sql.push_str(
        ") AND EXISTS (SELECT 1 FROM work_likes wl WHERE wl.work_id = w.id \
         AND wl.account_id = ?) ORDER BY (SELECT wl.created_at FROM work_likes wl \
         WHERE wl.work_id = w.id AND wl.account_id = ?) DESC, w.id DESC LIMIT ?",
    );
    let mut statement = sqlx::query(AssertSqlSafe(sql)).bind(&session.account.id);
    for library_id in &allowed {
        statement = statement.bind(library_id);
    }
    let rows = statement
        .bind(&session.account.id)
        .bind(&session.account.id)
        .bind(limit)
        .fetch_all(&state.databases.library_read)
        .await
        .map_err(|error| ApiError::database("list liked works", error))?;
    let items = build_summaries(&state, rows).await?;
    Ok(Json(LikesResponse { items }))
}

/// `GET /api/v1/works/{work_id}/like`: whether the calling account likes the work.
async fn get_like(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<LikeStateResponse>, ApiError> {
    load_work(&state, &session.account, &work_id).await?;
    let row =
        sqlx::query("SELECT created_at FROM work_likes WHERE account_id = ?1 AND work_id = ?2")
            .bind(&session.account.id)
            .bind(&work_id)
            .fetch_optional(&state.databases.library_read)
            .await
            .map_err(|error| ApiError::database("load work like", error))?;
    let liked_at = match row {
        Some(row) => Some(decode::<i64>(&row, "created_at")?),
        None => None,
    };
    Ok(Json(LikeStateResponse {
        liked: liked_at.is_some(),
        liked_at,
    }))
}

/// `PUT|POST /api/v1/works/{work_id}/like`: idempotently like a work.
async fn put_like(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<LikeStateResponse>, ApiError> {
    load_work(&state, &session.account, &work_id).await?;
    let now = now_ms();
    sqlx::query(
        "INSERT OR IGNORE INTO work_likes (account_id, work_id, created_at) \
         VALUES (?1, ?2, ?3)",
    )
    .bind(&session.account.id)
    .bind(&work_id)
    .bind(now)
    .execute(&state.databases.library_write)
    .await
    .map_err(|error| ApiError::database("like work", error))?;
    state.databases.bump_write_epoch();
    let liked_at: Option<i64> = sqlx::query_scalar(
        "SELECT created_at FROM work_likes WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(&session.account.id)
    .bind(&work_id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|error| ApiError::database("reload work like", error))?;
    Ok(Json(LikeStateResponse {
        liked: liked_at.is_some(),
        liked_at,
    }))
}

/// `DELETE /api/v1/works/{work_id}/like`: remove a like (idempotent).
async fn delete_like(
    State(state): State<AppState>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<LikeStateResponse>, ApiError> {
    load_work(&state, &session.account, &work_id).await?;
    let result = sqlx::query("DELETE FROM work_likes WHERE account_id = ?1 AND work_id = ?2")
        .bind(&session.account.id)
        .bind(&work_id)
        .execute(&state.databases.library_write)
        .await
        .map_err(|error| ApiError::database("unlike work", error))?;
    if result.rows_affected() > 0 {
        state.databases.bump_write_epoch();
    }
    Ok(Json(LikeStateResponse {
        liked: false,
        liked_at: None,
    }))
}
