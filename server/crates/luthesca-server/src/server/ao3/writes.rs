//! Authenticated AO3 reader write endpoints + per-account audit log.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json, Path, Query};
use axum::routing::{get, patch, post};
use luthesca_ao3::{
    BookmarkCreateRequest, BookmarkEditFields, CommentEditGuard, LiveListKind, LiveListPayload,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::map_ao3_error;
use crate::server::auth::Authenticated;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ao3/works/{id}/comments", post(post_comment))
        .route(
            "/api/v1/ao3/comments/{id}",
            patch(update_comment).delete(delete_comment),
        )
        .route("/api/v1/ao3/works/{id}/kudos", post(send_kudos))
        .route(
            "/api/v1/ao3/works/{id}/subscribe",
            post(subscribe).delete(unsubscribe),
        )
        .route(
            "/api/v1/ao3/works/{id}/mark-for-later",
            post(mark_for_later).delete(mark_as_read),
        )
        .route("/api/v1/ao3/works/{id}/mark-as-read", post(mark_as_read))
        .route("/api/v1/ao3/works/{id}/bookmark", post(create_bookmark))
        .route(
            "/api/v1/ao3/bookmarks/{id}",
            patch(update_bookmark).delete(delete_bookmark),
        )
        .route("/api/v1/ao3/audit", get(list_audit))
}

#[derive(Debug, Deserialize)]
struct PostCommentBody {
    #[serde(alias = "content")]
    body: String,
    #[serde(default)]
    pseud_id: Option<i64>,
    #[serde(default, alias = "parent_comment_id")]
    parent_id: Option<String>,
}

async fn post_comment(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Json(body): Json<PostCommentBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let outcome = match body
        .parent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(parent) => svc
            .post_comment_reply(aid, parent, body.pseud_id, &body.body)
            .await
            .map_err(|e| map_ao3_error("ao3 post comment reply", e))?,
        None => svc
            .post_comment(aid, &work_id, body.pseud_id, &body.body)
            .await
            .map_err(|e| map_ao3_error("ao3 post comment", e))?,
    };
    Ok(Json(json!({ "ok": true, "outcome": outcome })))
}

#[derive(Debug, Deserialize)]
struct UpdateCommentBody {
    #[serde(alias = "content")]
    body: String,
    #[serde(default)]
    author_login: Option<String>,
    #[serde(default)]
    has_replies: bool,
}

async fn update_comment(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(comment_id): Path<String>,
    Json(body): Json<UpdateCommentBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let guard = CommentEditGuard {
        comment_author_login: body.author_login,
        has_replies: body.has_replies,
    };
    svc.update_comment(aid, &comment_id, &body.body, Some(&guard))
        .await
        .map_err(|e| map_ao3_error("ao3 update comment", e))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Default, Deserialize)]
struct DeleteCommentQuery {
    author_login: Option<String>,
}

async fn delete_comment(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(comment_id): Path<String>,
    Query(query): Query<DeleteCommentQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.delete_comment(aid, &comment_id, query.author_login.as_deref())
        .await
        .map_err(|e| map_ao3_error("ao3 delete comment", e))?;
    Ok(Json(json!({ "ok": true })))
}

async fn send_kudos(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let outcome = svc
        .kudos(aid, &work_id)
        .await
        .map_err(|e| map_ao3_error("ao3 kudos", e))?;
    Ok(Json(json!({ "ok": true, "outcome": outcome })))
}

#[derive(Debug, Default, Deserialize)]
struct SubscribeBody {
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

async fn subscribe(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    body: Option<Json<SubscribeBody>>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let kind = req.kind.as_deref().unwrap_or("Work");
    let outcome = svc
        .subscribe(aid, kind, &work_id, req.title.as_deref())
        .await
        .map_err(|e| map_ao3_error("ao3 subscribe", e))?;
    Ok(Json(json!({ "ok": true, "outcome": outcome })))
}

#[derive(Debug, Default, Deserialize)]
struct UnsubscribeQuery {
    subscription_id: Option<i64>,
}

async fn unsubscribe(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_or_sub_id): Path<String>,
    Query(query): Query<UnsubscribeQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);

    let sub_id = if let Some(explicit) = query.subscription_id {
        explicit
    } else {
        let lookup: Option<i64> = sqlx::query_scalar(
            "SELECT subscription_id FROM ao3_subscriptions \
             WHERE account_id = ? AND target_id = ? AND subscription_id IS NOT NULL",
        )
        .bind(aid)
        .bind(&work_or_sub_id)
        .fetch_optional(svc.db().pool())
        .await
        .map_err(|e| ApiError::database("load ao3 subscription id", e))?;
        match lookup {
            Some(id) => id,
            None => {
                // If subscribed outside Luthesca, resolve the live subscription_id from AO3.
                let resolved: Option<i64> = match svc
                    .live_list(aid, LiveListKind::Subscriptions, 1, true)
                    .await
                {
                    Ok(LiveListPayload::Subscriptions(page)) => page
                        .items
                        .into_iter()
                        .find(|item| item.target_id.trim() == work_or_sub_id.trim())
                        .and_then(|item| item.subscription_id),
                    Ok(_) => None,
                    Err(error) => {
                        // A numeric path segment may already be the subscription id;
                        // otherwise surface the upstream failure instead of a
                        // misleading "invalid subscription_id" error.
                        if let Ok(id) = work_or_sub_id.trim().parse::<i64>() {
                            Some(id)
                        } else {
                            tracing::warn!(%error, work_id = %work_or_sub_id, "ao3 live subscription lookup failed");
                            return Err(map_ao3_error("ao3 live subscriptions", error));
                        }
                    }
                };
                match resolved {
                    Some(id) => id,
                    None => work_or_sub_id
                        .trim()
                        .parse::<i64>()
                        .map_err(|_| ApiError::BadRequest("invalid subscription_id"))?,
                }
            }
        }
    };

    let msg = svc
        .unsubscribe(aid, sub_id)
        .await
        .map_err(|e| map_ao3_error("ao3 unsubscribe", e))?;
    Ok(Json(json!({ "ok": true, "message": msg })))
}

async fn mark_for_later(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.set_reading_flag(aid, &work_id, true)
        .await
        .map_err(|e| map_ao3_error("ao3 mark for later", e))?;
    Ok(Json(json!({ "ok": true, "marked_for_later": true })))
}

async fn mark_as_read(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.set_reading_flag(aid, &work_id, false)
        .await
        .map_err(|e| map_ao3_error("ao3 mark as read", e))?;
    Ok(Json(json!({ "ok": true, "marked_for_later": false })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum TagsInput {
    #[default]
    Empty,
    Text(String),
    List(Vec<String>),
}

impl TagsInput {
    fn into_csv(self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Text(s) => s,
            Self::List(items) => items.join(", "),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct BookmarkBody {
    #[serde(default)]
    pseud_id: Option<i64>,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    tags: TagsInput,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    rec: bool,
    #[serde(default)]
    collections: String,
}

async fn create_bookmark(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Json(body): Json<BookmarkBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let tags = body.tags.into_csv();
    let req = BookmarkCreateRequest {
        work_id,
        pseud_id: body.pseud_id,
        notes: body.notes.clone(),
        tags: tags.clone(),
        private: body.private,
        rec: body.rec,
    };
    let bookmark_id = svc
        .bookmark(aid, &req)
        .await
        .map_err(|e| map_ao3_error("ao3 create bookmark", e))?;
    Ok(Json(json!({
        "ok": true,
        "bookmark_id": bookmark_id,
        "bookmark": {
            "id": bookmark_id,
            "notes": body.notes,
            "tags": tags,
            "private": body.private,
            "rec": body.rec,
        }
    })))
}

async fn update_bookmark(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(bookmark_id): Path<i64>,
    Json(body): Json<BookmarkBody>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let tags = body.tags.into_csv();
    let fields = BookmarkEditFields {
        notes: body.notes.clone(),
        tags: tags.clone(),
        collections: body.collections,
        private: body.private,
        rec: body.rec,
        ..BookmarkEditFields::default()
    };
    svc.update_bookmark(aid, bookmark_id, &fields)
        .await
        .map_err(|e| map_ao3_error("ao3 update bookmark", e))?;
    Ok(Json(json!({
        "ok": true,
        "bookmark_id": bookmark_id,
        "bookmark": {
            "id": bookmark_id,
            "notes": body.notes,
            "tags": tags,
            "private": body.private,
            "rec": body.rec,
        }
    })))
}

async fn delete_bookmark(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(bookmark_id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.delete_bookmark(aid, bookmark_id)
        .await
        .map_err(|e| map_ao3_error("ao3 delete bookmark", e))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Default, Deserialize)]
struct AuditQuery {
    limit: Option<i64>,
}

async fn list_audit(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let entries = svc
        .audit_log(aid, limit)
        .await
        .map_err(|e| map_ao3_error("ao3 audit log", e))?;
    Ok(Json(json!({ "entries": entries })))
}
