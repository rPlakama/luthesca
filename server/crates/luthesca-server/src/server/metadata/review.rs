//! Admin endpoints for reviewing and cherry-picking metadata matches that
//! fell below `auto_match_threshold` (`state = 'needs_review'`).

use std::sync::Arc;

use axum::extract::{Extension, Path, Query, State};
use axum::response::Json;
use luthesca_metadata::{MetadataCandidate, TargetKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Row;

use crate::server::auth::Admin;
use crate::server::services::{Services, now_ms};
use crate::server::{ApiError, AppState};

#[derive(Debug, Serialize)]
pub(super) struct ReviewItemView {
    target_kind: String,
    target_id: String,
    library_id: String,
    library_name: String,
    media_type: String,
    title: String,
    author: Option<String>,
    cover_url: Option<String>,
    local_work_count: i64,
    candidate_count: usize,
    top_confidence: Option<f64>,
    updated_at: i64,
}

#[derive(Debug, Serialize)]
pub(super) struct ReviewListResponse {
    min_threshold: f64,
    items: Vec<ReviewItemView>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct ReviewCandidatesQuery {
    min_confidence: Option<f64>,
}

#[derive(Debug, Serialize)]
pub(super) struct ReviewCandidatesResponse {
    target_kind: String,
    target_id: String,
    min_threshold: f64,
    total_cached: usize,
    candidates: Vec<MetadataCandidate>,
}

#[derive(Debug, Default, Deserialize)]
pub(super) struct DismissBody {
    #[serde(default)]
    lock: bool,
}

/// `GET /api/v1/admin/metadata/review`
pub(super) async fn list_review_items(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
) -> Result<Json<ReviewListResponse>, ApiError> {
    let cfg = services.metadata.config_view().await;
    let min_threshold = cfg.review_min_threshold;

    let rows = sqlx::query(
        "SELECT j.target_kind, j.target_id, j.library_id, j.candidates_json, j.updated_at, \
                lr.name AS library_name, lr.media_type, \
                CASE WHEN j.target_kind = 'series' THEN s.title ELSE w.title END AS title, \
                CASE WHEN j.target_kind = 'series' THEN s.author ELSE w.author END AS author, \
                CASE WHEN j.target_kind = 'series' THEN s.cover_id ELSE NULL END AS series_cover_id, \
                CASE WHEN j.target_kind = 'series' \
                     THEN (SELECT sw.id FROM works sw WHERE sw.series_id = s.id AND sw.cover_id IS NOT NULL ORDER BY sw.id ASC LIMIT 1) \
                     ELSE (CASE WHEN w.cover_id IS NOT NULL THEN w.id ELSE NULL END) END AS cover_work_id, \
                CASE WHEN j.target_kind = 'series' \
                     THEN (SELECT COUNT(*) FROM works sw WHERE sw.series_id = s.id) \
                     ELSE 1 END AS local_work_count \
         FROM metadata_match_jobs j \
         JOIN library_roots lr ON lr.id = j.library_id \
         LEFT JOIN series s ON j.target_kind = 'series' AND s.id = j.target_id \
         LEFT JOIN works w ON j.target_kind = 'work' AND w.id = j.target_id \
         WHERE j.state = 'needs_review' \
           AND ((j.target_kind = 'series' AND s.id IS NOT NULL) \
             OR (j.target_kind = 'work' AND w.id IS NOT NULL)) \
         ORDER BY j.updated_at DESC, j.id ASC",
    )
    .fetch_all(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("list metadata review items", e))?;

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let raw_json: Option<String> = row.try_get("candidates_json").ok().flatten();
        let candidates = parse_and_filter_candidates(raw_json.as_deref(), min_threshold).0;
        let top_confidence = candidates.first().map(|c| c.confidence);
        let series_cover_id: Option<String> = row.try_get("series_cover_id").ok().flatten();
        let cover_work_id: Option<String> = row.try_get("cover_work_id").ok().flatten();
        let target_kind: String = row
            .try_get("target_kind")
            .map_err(|e| ApiError::database("decode target_kind", e))?;
        let target_id: String = row
            .try_get("target_id")
            .map_err(|e| ApiError::database("decode target_id", e))?;
        let cover_url = if target_kind == "series" {
            crate::server::catalog::series::resolved_series_cover_url(
                &target_id,
                series_cover_id.as_deref(),
                cover_work_id.as_deref(),
            )
        } else {
            cover_work_id.map(|id| format!("/api/v1/works/{id}/cover?size=thumb"))
        };
        items.push(ReviewItemView {
            target_kind,
            target_id,
            library_id: row
                .try_get("library_id")
                .map_err(|e| ApiError::database("decode library_id", e))?,
            library_name: row
                .try_get("library_name")
                .map_err(|e| ApiError::database("decode library_name", e))?,
            media_type: row
                .try_get("media_type")
                .map_err(|e| ApiError::database("decode media_type", e))?,
            title: row
                .try_get("title")
                .map_err(|e| ApiError::database("decode title", e))?,
            author: row.try_get("author").ok().flatten(),
            cover_url,
            local_work_count: row.try_get("local_work_count").unwrap_or(1),
            candidate_count: candidates.len(),
            top_confidence,
            updated_at: row.try_get("updated_at").unwrap_or(0),
        });
    }

    Ok(Json(ReviewListResponse {
        min_threshold,
        items,
    }))
}

/// `GET /api/v1/admin/metadata/review/{target_kind}/{target_id}`
pub(super) async fn get_review_candidates(
    State(state): State<AppState>,
    Extension(services): Extension<Arc<Services>>,
    Admin(_admin): Admin,
    Path((target_kind_raw, target_id)): Path<(String, String)>,
    Query(query): Query<ReviewCandidatesQuery>,
) -> Result<Json<ReviewCandidatesResponse>, ApiError> {
    let kind = parse_target_kind(&target_kind_raw)?;
    let cfg = services.metadata.config_view().await;
    let min_threshold = match query.min_confidence {
        Some(v) if v.is_finite() => v.clamp(0.0, 1.0),
        Some(_) => return Err(ApiError::BadRequest("invalid min_confidence")),
        None => cfg.review_min_threshold,
    };

    let row = sqlx::query(
        "SELECT candidates_json FROM metadata_match_jobs \
         WHERE target_kind = ?1 AND target_id = ?2",
    )
    .bind(kind.as_str())
    .bind(&target_id)
    .fetch_optional(&state.databases.library_read)
    .await
    .map_err(|e| ApiError::database("load review candidates", e))?;

    let raw_json = row.and_then(|r| {
        r.try_get::<Option<String>, _>("candidates_json")
            .ok()
            .flatten()
    });
    let (candidates, total_cached) =
        parse_and_filter_candidates(raw_json.as_deref(), min_threshold);

    Ok(Json(ReviewCandidatesResponse {
        target_kind: kind.as_str().to_owned(),
        target_id,
        min_threshold,
        total_cached,
        candidates,
    }))
}

/// `POST /api/v1/admin/metadata/review/{target_kind}/{target_id}/dismiss`
pub(super) async fn dismiss_review_item(
    State(state): State<AppState>,
    Admin(_admin): Admin,
    Path((target_kind_raw, target_id)): Path<(String, String)>,
    Json(body): Json<DismissBody>,
) -> Result<Json<Value>, ApiError> {
    let kind = parse_target_kind(&target_kind_raw)?;
    let now = now_ms();
    let mut tx = state
        .databases
        .library_write
        .begin()
        .await
        .map_err(|e| ApiError::database("begin dismiss review tx", e))?;

    sqlx::query(
        "UPDATE metadata_match_jobs \
         SET state = 'done', candidates_json = NULL, updated_at = ?1 \
         WHERE target_kind = ?2 AND target_id = ?3",
    )
    .bind(now)
    .bind(kind.as_str())
    .bind(&target_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| ApiError::database("dismiss review job", e))?;

    let next_status = if body.lock { "locked" } else { "not_found" };
    let target_sql = match kind {
        TargetKind::Series => {
            "UPDATE series SET match_status = ?1, \
             metadata_locked = CASE WHEN ?2 THEN 1 ELSE metadata_locked END, \
             updated_at = ?3 WHERE id = ?4"
        }
        TargetKind::Work => {
            "UPDATE works SET match_status = ?1, \
             metadata_locked = CASE WHEN ?2 THEN 1 ELSE metadata_locked END, \
             updated_at = ?3 WHERE id = ?4"
        }
    };
    sqlx::query(target_sql)
        .bind(next_status)
        .bind(body.lock)
        .bind(now)
        .bind(&target_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| ApiError::database("update dismissed target", e))?;

    tx.commit()
        .await
        .map_err(|e| ApiError::database("commit dismiss review tx", e))?;
    state.databases.bump_write_epoch();
    Ok(Json(json!({ "ok": true, "match_status": next_status })))
}

fn parse_target_kind(raw: &str) -> Result<TargetKind, ApiError> {
    match raw {
        "series" => Ok(TargetKind::Series),
        "work" => Ok(TargetKind::Work),
        _ => Err(ApiError::BadRequest(
            "target_kind must be 'series' or 'work'",
        )),
    }
}

fn parse_and_filter_candidates(
    raw_json: Option<&str>,
    min_threshold: f64,
) -> (Vec<MetadataCandidate>, usize) {
    let mut parsed: Vec<MetadataCandidate> = raw_json
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let total = parsed.len();
    parsed.retain(|c| c.confidence.is_finite() && c.confidence >= min_threshold);
    parsed.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    (parsed, total)
}
