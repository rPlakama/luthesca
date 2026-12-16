//! Read-only & session AO3 endpoints (`/api/v1/ao3/*`).

use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Extension, Json, Path, Query, RawQuery};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use luthesca_ao3::{LiveListKind, LiveListPayload, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{map_ao3_error, parse_ao3_search_query, parse_cached_works_query};
use crate::server::auth::Authenticated;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/ao3/session",
            get(get_session).delete(logout_session),
        )
        .route("/api/v1/ao3/session/cookies", post(import_cookies))
        .route("/api/v1/ao3/session/login", post(login_password))
        .route("/api/v1/ao3/session/logout", post(logout_session))
        .route("/api/v1/ao3/session/ping", post(ping_session))
        .route("/api/v1/ao3/session/token", post(refresh_token))
        .route("/api/v1/ao3/cached", get(list_cached))
        .route("/api/v1/ao3/continue", get(continue_reading))
        .route("/api/v1/ao3/search", get(live_search))
        .route("/api/v1/ao3/tags/{tag}/works", get(tag_works))
        .route("/api/v1/ao3/tags", get(search_tags))
        .route("/api/v1/ao3/fandoms", get(list_fandoms))
        .route("/api/v1/ao3/autocomplete", get(autocomplete))
        .route("/api/v1/ao3/lists/{kind}", get(live_list))
        .route("/api/v1/ao3/works/{id}", get(get_work))
        .route("/api/v1/ao3/works/{id}/chapters/{idx}", get(get_chapter))
        .route(
            "/api/v1/ao3/works/{id}/progress",
            put(save_progress).post(save_progress),
        )
        .route("/api/v1/ao3/images/{hash}", get(get_image))
        .route("/api/v1/ao3/works/{id}/comments", get(get_comments))
}

#[derive(Debug, Deserialize)]
struct ImportCookiesBody {
    #[serde(alias = "cookie_text")]
    cookies: String,
    #[serde(default)]
    username_hint: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginPasswordBody {
    username: String,
    password: String,
}

async fn get_session(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let status = svc
        .session_status(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 session status", e))?;
    Ok(Json(json!({ "session": status })))
}

async fn import_cookies(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Json(body): Json<ImportCookiesBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let status = svc
        .import_cookies(aid, body.username_hint.as_deref(), &body.cookies)
        .await
        .map_err(|e| match &e {
            luthesca_ao3::Ao3Error::Validation(msg) if msg.contains("could not detect AO3") => {
                ApiError::BadRequest(
                    "Could not auto-detect your AO3 username (AO3 blocked or rate-limited the check) — enter your AO3 username above and try again",
                )
            }
            luthesca_ao3::Ao3Error::Validation(msg)
                if msg.contains("missing _otwarchive_session") =>
            {
                ApiError::BadRequest(
                    "Cookie import is missing _otwarchive_session or user_credentials for archiveofourown.org",
                )
            }
            luthesca_ao3::Ao3Error::Validation(msg)
                if msg.contains("no archiveofourown.org cookies") =>
            {
                ApiError::BadRequest(
                    "No AO3 cookies found — export cookies while on archiveofourown.org (not Luthesca)",
                )
            }
            _ => map_ao3_error("ao3 import cookies", e),
        })?;
    Ok(Json(json!({ "session": status })))
}

async fn login_password(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Json(body): Json<LoginPasswordBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let secret = SecretString::new(body.password);
    let status = svc
        .login_password(aid, &body.username, secret)
        .await
        .map_err(|e| map_ao3_error("ao3 password login", e))?;
    Ok(Json(json!({ "session": status })))
}

async fn logout_session(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let status = svc
        .logout(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 logout", e))?;
    Ok(Json(json!({ "session": status })))
}

async fn ping_session(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let (ping, status) = svc
        .ping_session(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 session ping", e))?;
    Ok(Json(json!({ "ping": ping, "session": status })))
}

async fn refresh_token(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let (token, status) = svc
        .refresh_token(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 refresh token", e))?;
    Ok(Json(json!({ "token": token, "session": status })))
}

async fn list_cached(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let (filter, include_facets) = parse_cached_works_query(raw.as_deref());
    let (works, total) = svc
        .list_cached_works_filtered(Some(aid), &filter)
        .await
        .map_err(|e| map_ao3_error("ao3 list cached", e))?;
    let page = filter.page.max(1);
    let limit = filter.limit.clamp(1, 200);
    let has_next = (page as usize).saturating_mul(limit as usize) < total;
    if include_facets {
        let facets = svc
            .cached_library_facets(Some(aid))
            .await
            .map_err(|e| map_ao3_error("ao3 cached facets", e))?;
        Ok(Json(json!({
            "works": works,
            "total": total,
            "page": page,
            "has_next": has_next,
            "facets": facets,
        })))
    } else {
        Ok(Json(json!({
            "works": works,
            "total": total,
            "page": page,
            "has_next": has_next,
        })))
    }
}

#[derive(Debug, Default, Deserialize)]
struct ContinueQuery {
    limit: Option<i64>,
}

async fn continue_reading(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(query): Query<ContinueQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let limit = query.limit.unwrap_or(12).clamp(1, 100);
    let items = svc
        .continue_reading(aid, limit)
        .await
        .map_err(|e| map_ao3_error("ao3 continue reading", e))?;
    Ok(Json(json!({ "items": items })))
}

fn is_refresh(raw: Option<&str>) -> bool {
    matches!(raw, Some("1" | "true" | "yes"))
}

async fn live_search(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let parsed = parse_ao3_search_query(raw.as_deref());

    let (canonical_tag, res) = match parsed.tag.as_deref() {
        Some(tag) => {
            let tw = svc
                .tag_works(
                    Some(aid),
                    tag,
                    &parsed.query,
                    parsed.words_from.as_deref(),
                    parsed.words_to.as_deref(),
                    parsed.page,
                    parsed.refresh,
                )
                .await
                .map_err(|e| map_ao3_error("ao3 tag works", e))?;
            (tw.canonical_tag, tw.results)
        }
        None => {
            let r = svc
                .live_search(Some(aid), &parsed.query, parsed.page, parsed.refresh)
                .await
                .map_err(|e| map_ao3_error("ao3 live search", e))?;
            (None, r)
        }
    };
    let has_next = res.works.len() >= 20 && (parsed.page as usize) * 20 < res.total;
    Ok(Json(json!({
        "canonical_tag": canonical_tag,
        "summary": res.summary,
        "total": res.total,
        "works": res.works,
        "facets": res.facets,
        "page": parsed.page,
        "has_next": has_next,
    })))
}

async fn tag_works(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(tag_raw): Path<String>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let tag = tag_raw.trim();
    if tag.is_empty() {
        return Err(ApiError::BadRequest("tag must not be empty"));
    }
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let parsed = parse_ao3_search_query(raw.as_deref());
    let tw = svc
        .tag_works(
            Some(aid),
            tag,
            &parsed.query,
            parsed.words_from.as_deref(),
            parsed.words_to.as_deref(),
            parsed.page,
            parsed.refresh,
        )
        .await
        .map_err(|e| map_ao3_error("ao3 tag works", e))?;
    let has_next = tw.results.works.len() >= 20 && (parsed.page as usize) * 20 < tw.results.total;
    Ok(Json(json!({
        "tag": tag,
        "canonical_tag": tw.canonical_tag,
        "summary": tw.results.summary,
        "total": tw.results.total,
        "works": tw.results.works,
        "facets": tw.results.facets,
        "page": parsed.page,
        "has_next": has_next,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct TagSearchParams {
    q: Option<String>,
    name: Option<String>,
    #[serde(rename = "type")]
    tag_type: Option<String>,
    page: Option<i64>,
}

async fn search_tags(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(params): Query<TagSearchParams>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let term = params.q.or(params.name).unwrap_or_default();
    let res = svc
        .tag_search(
            Some(aid),
            &term,
            params.tag_type.as_deref(),
            params.page.unwrap_or(1).max(1),
        )
        .await
        .map_err(|e| map_ao3_error("ao3 tag search", e))?;
    Ok(Json(json!({
        "total": res.total,
        "total_pages": res.total_pages,
        "tags": res.hits,
        "hits": res.hits,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct FandomsParams {
    medium: Option<String>,
}

async fn list_fandoms(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(params): Query<FandomsParams>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    if let Some(medium) = params
        .medium
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let res = svc
            .medium_fandoms(Some(aid), medium)
            .await
            .map_err(|e| map_ao3_error("ao3 medium fandoms", e))?;
        let flat: Vec<_> = res
            .groups
            .iter()
            .flat_map(|(_, fandoms)| fandoms.iter().cloned())
            .collect();
        Ok(Json(json!({
            "title": res.title,
            "fandoms": flat,
            "groups": res.groups,
        })))
    } else {
        let media = svc
            .media_index(Some(aid))
            .await
            .map_err(|e| map_ao3_error("ao3 media index", e))?;
        Ok(Json(json!({ "media": media })))
    }
}

#[derive(Debug, Deserialize)]
struct AutocompleteParams {
    #[serde(default = "default_ac_kind")]
    kind: String,
    #[serde(default)]
    term: String,
}

fn default_ac_kind() -> String {
    "tag".to_owned()
}

async fn autocomplete(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(params): Query<AutocompleteParams>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let items = svc
        .autocomplete(Some(aid), &params.kind, &params.term)
        .await
        .map_err(|e| map_ao3_error("ao3 autocomplete", e))?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Default, Deserialize)]
struct ListParams {
    page: Option<i64>,
    refresh: Option<String>,
}

async fn live_list(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(kind_raw): Path<String>,
    Query(params): Query<ListParams>,
) -> Result<Json<Value>, ApiError> {
    let kind = match kind_raw.trim().to_ascii_lowercase().as_str() {
        "bookmarks" => LiveListKind::Bookmarks,
        "subscriptions" => LiveListKind::Subscriptions,
        "history" => LiveListKind::History,
        "marked-for-later" | "marked_for_later" => LiveListKind::MarkedForLater,
        "my_works" | "my-works" => LiveListKind::MyWorks,
        "my_drafts" | "my-drafts" => LiveListKind::MyDrafts,
        _ => return Err(ApiError::BadRequest("unknown AO3 list kind")),
    };
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let page = params.page.unwrap_or(1).max(1);
    let payload = svc
        .live_list(aid, kind, page, is_refresh(params.refresh.as_deref()))
        .await
        .map_err(|e| map_ao3_error("ao3 live list", e))?;

    let body = match payload {
        LiveListPayload::Bookmarks(p) => {
            let works: Vec<Value> = p
                .items
                .iter()
                .filter_map(|bm| bm.work.as_ref().and_then(|w| serde_json::to_value(w).ok()))
                .collect();
            json!({
                "kind": "bookmarks",
                "page": page,
                "total": p.total,
                "total_pages": p.total_pages,
                "has_next": page < p.total_pages,
                "items": p.items,
                "works": works,
            })
        }
        LiveListPayload::Subscriptions(p) => {
            let works: Vec<Value> = p
                .items
                .iter()
                .map(|sub| {
                    json!({
                        "ao3_id": sub.target_id,
                        "title": sub.title,
                        "authors": sub.authors,
                        "subscription_id": sub.subscription_id,
                        "kind": sub.kind,
                    })
                })
                .collect();
            json!({
                "kind": "subscriptions",
                "page": page,
                "total_pages": p.total_pages,
                "has_next": page < p.total_pages,
                "items": p.items,
                "works": works,
            })
        }
        LiveListPayload::Readings(p) => {
            let works: Vec<Value> = p
                .items
                .iter()
                .filter_map(|r| r.work.as_ref().and_then(|w| serde_json::to_value(w).ok()))
                .collect();
            json!({
                "kind": kind_raw,
                "page": page,
                "total_pages": p.total_pages,
                "has_next": page < p.total_pages,
                "items": p.items,
                "works": works,
            })
        }
        LiveListPayload::MyWorks(p) => {
            let works: Vec<Value> = p
                .items
                .iter()
                .filter_map(|item| serde_json::to_value(&item.work).ok())
                .collect();
            json!({
                "kind": match kind {
                    LiveListKind::MyDrafts => "my_drafts",
                    _ => "my_works",
                },
                "page": page,
                "total_pages": p.total_pages,
                "has_next": page < p.total_pages,
                "items": p.items,
                "works": works,
            })
        }
    };
    Ok(Json(body))
}

#[derive(Debug, Default, Deserialize)]
struct WorkQuery {
    refresh: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct WorkUserState {
    kudosed: bool,
    subscribed: bool,
    marked_for_later: bool,
    bookmark_id: Option<i64>,
    bookmark: Option<Value>,
}

async fn get_work(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Query(query): Query<WorkQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let work = svc
        .get_work(Some(aid), &work_id, is_refresh(query.refresh.as_deref()))
        .await
        .map_err(|e| map_ao3_error("ao3 get work", e))?;

    let pool = svc.db().pool();
    let progress = load_work_progress(pool, aid, &work.ao3_id).await;
    let user_state = load_work_user_state(pool, aid, &work.ao3_id).await;
    let translation = svc
        .get_cached_work_translation(aid, &work.ao3_id, &work.title, work.summary.as_deref())
        .await
        .ok()
        .flatten();

    Ok(Json(json!({
        "work": work,
        "progress": progress,
        "user_state": user_state,
        "translation": translation,
    })))
}

async fn load_work_progress(
    pool: &sqlx::SqlitePool,
    account_id: i64,
    work_id: &str,
) -> Option<luthesca_ao3::ReadingProgress> {
    let row: Option<(i64, i64, i64, f64, i64)> = sqlx::query_as(
        "SELECT chapter_idx, block_idx, char_offset, pct, updated_at \
         FROM ao3_progress WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    row.map(|(chapter_idx, block_idx, char_offset, pct, updated_at)| {
        luthesca_ao3::ReadingProgress {
            account_id,
            work_id: work_id.to_owned(),
            chapter_idx,
            block_idx,
            char_offset,
            pct,
            updated_at,
        }
    })
}

async fn load_work_user_state(
    pool: &sqlx::SqlitePool,
    account_id: i64,
    work_id: &str,
) -> WorkUserState {
    let kudosed: bool = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM ao3_kudos_sent WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some();

    let subscribed: bool = sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM ao3_subscriptions WHERE account_id = ? AND target_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some();

    let marked_for_later: bool = sqlx::query_scalar::<_, i64>(
        "SELECT marked_for_later FROM ao3_reading_flags WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .is_some_and(|v| v != 0);

    let bm_row: Option<(Option<i64>, String, String, i64, i64)> = sqlx::query_as(
        "SELECT bookmark_id, notes, tags, is_private, is_rec \
         FROM ao3_bookmarks_local WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let (bookmark_id, bookmark) = match bm_row {
        Some((bm_id, notes, tags, is_private, is_rec)) => (
            bm_id,
            Some(json!({
                "id": bm_id,
                "notes": notes,
                "tags": tags,
                "private": is_private != 0,
                "rec": is_rec != 0,
            })),
        ),
        None => (None, None),
    };

    WorkUserState {
        kudosed,
        subscribed,
        marked_for_later,
        bookmark_id,
        bookmark,
    }
}

async fn get_chapter(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path((work_id, idx)): Path<(String, usize)>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let chapter = svc
        .get_chapter(Some(aid), &work_id, idx)
        .await
        .map_err(|e| map_ao3_error("ao3 get chapter", e))?;

    let translation = match svc.get_cached_translation(aid, &work_id, idx).await {
        Ok(Some(body_html)) => {
            let target_lang = svc
                .get_translation_prefs(aid)
                .await
                .map(|p| p.target_lang)
                .unwrap_or_else(|_| "en".to_owned());
            Some(json!({
                "body_html": body_html,
                "target_lang": target_lang,
                "status": "completed",
            }))
        }
        _ => None,
    };

    Ok(Json(json!({
        "chapter": chapter,
        "translation": translation,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct ProgressBody {
    #[serde(default = "default_chapter_idx")]
    chapter_idx: i64,
    #[serde(default)]
    block_idx: i64,
    #[serde(default)]
    char_offset: i64,
    #[serde(default)]
    pct: f64,
}

fn default_chapter_idx() -> i64 {
    1
}

async fn save_progress(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let parsed: ProgressBody = serde_json::from_slice(&body)
        .map_err(|_| ApiError::BadRequest("progress body must be valid JSON"))?;
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let progress = svc
        .save_progress(
            aid,
            &work_id,
            parsed.chapter_idx,
            parsed.block_idx,
            parsed.char_offset,
            parsed.pct,
        )
        .await
        .map_err(|e| map_ao3_error("ao3 save progress", e))?;
    Ok(Json(json!({ "ok": true, "progress": progress })))
}

async fn get_image(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(_session): Authenticated,
    Path(hash): Path<String>,
) -> Result<Response, ApiError> {
    let svc = services.ao3.service().await?;
    let image = svc
        .get_image(&hash)
        .await
        .map_err(|e| map_ao3_error("ao3 get image", e))?
        .ok_or(ApiError::NotFound)?;

    let mut resp = (StatusCode::OK, image.bytes).into_response();
    if let Ok(ct) = HeaderValue::from_str(&image.mime) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=604800"),
    );
    resp.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(resp)
}

#[derive(Debug, Default, Deserialize)]
struct CommentsQuery {
    chapter_idx: Option<i64>,
    refresh: Option<String>,
}

async fn get_comments(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Query(query): Query<CommentsQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let chapter_idx = query.chapter_idx.unwrap_or(1).max(1);
    let parsed = svc
        .get_comments(
            Some(aid),
            &work_id,
            chapter_idx,
            is_refresh(query.refresh.as_deref()),
        )
        .await
        .map_err(|e| map_ao3_error("ao3 get comments", e))?;
    Ok(Json(json!({
        "comments": parsed.comments,
        "total": parsed.total,
        "has_more": parsed.has_more,
    })))
}
