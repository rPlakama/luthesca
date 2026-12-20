//! AO3 home modules, public skins, and author work/chapter management endpoints.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Extension, Json, Path, Query};
use axum::routing::{get, patch, post};
use luthesca_ao3::{ChapterInput, ChapterSave, PostMode, WorkDraftInput, WorkEditPrefill};
use serde::Deserialize;
use serde_json::{Value, json};

use super::map_ao3_error;
use crate::server::auth::Authenticated;
use crate::server::services::Services;
use crate::server::{ApiError, AppState};

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ao3/home", get(get_home))
        .route("/api/v1/ao3/skins", get(list_skins))
        .route("/api/v1/ao3/skins/{id}/css", get(get_skin_css))
        .route("/api/v1/ao3/compose/new", get(new_work_form))
        .route("/api/v1/ao3/works", post(create_work))
        .route("/api/v1/ao3/works/{id}/edit", get(edit_work_form))
        .route(
            "/api/v1/ao3/works/{id}",
            patch(update_work).delete(delete_work),
        )
        .route("/api/v1/ao3/works/{id}/publish", post(publish_draft))
        .route(
            "/api/v1/ao3/works/{id}/chapters/manage",
            get(manage_chapters),
        )
        .route("/api/v1/ao3/works/{id}/chapters", post(save_chapter))
        .route(
            "/api/v1/ao3/works/{id}/chapters/{idx}/edit",
            get(chapter_edit_form),
        )
        .route(
            "/api/v1/ao3/works/{id}/chapters/{idx}",
            patch(update_chapter),
        )
}

async fn get_home(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let modules = svc
        .home_modules(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 home modules", e))?;
    Ok(Json(json!({
        "favorites": modules.favorites,
        "news": modules.news,
        "readings": modules.readings,
        "inbox": modules.inbox,
        "unread_inbox_count": modules.unread_inbox_count,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct SkinsQuery {
    page: Option<i64>,
}

async fn list_skins(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Query(query): Query<SkinsQuery>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let page = query.page.unwrap_or(1).max(1);
    let skins = svc
        .skin_list(Some(aid), page)
        .await
        .map_err(|e| map_ao3_error("ao3 skin list", e))?;
    Ok(Json(json!({ "skins": skins, "page": page })))
}

async fn get_skin_css(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(skin_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let css = svc
        .skin_css(Some(aid), &skin_id)
        .await
        .map_err(|e| map_ao3_error("ao3 skin css", e))?;
    Ok(Json(json!({ "id": skin_id, "css": css })))
}

async fn new_work_form(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let options = svc
        .new_work_form(aid)
        .await
        .map_err(|e| map_ao3_error("ao3 new work form", e))?;
    Ok(Json(json!({ "options": options })))
}

#[derive(Debug, Default, Deserialize)]
struct CreateWorkBody {
    #[serde(default)]
    title: String,
    #[serde(default)]
    pseud_id: String,
    #[serde(default)]
    rating: String,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    fandom: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    relationships: String,
    #[serde(default)]
    characters: String,
    #[serde(default)]
    additional_tags: String,
    #[serde(default)]
    language_id: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    collections: String,
    #[serde(default)]
    recipients: String,
    #[serde(default)]
    chapter_title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    draft: Option<bool>,
}

async fn create_work(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Json(body): Json<CreateWorkBody>,
) -> Result<Json<Value>, ApiError> {
    let mode = match body.mode.as_deref().map(str::trim) {
        Some(m) if m.eq_ignore_ascii_case("draft") => PostMode::Draft,
        Some(m) if m.eq_ignore_ascii_case("publish") || m.eq_ignore_ascii_case("post") => {
            PostMode::Publish
        }
        Some("") | None => {
            if body.draft.unwrap_or(false) {
                PostMode::Draft
            } else {
                PostMode::Publish
            }
        }
        Some(_) => return Err(ApiError::BadRequest("mode must be publish or draft")),
    };
    let input = WorkDraftInput {
        title: body.title,
        pseud_id: body.pseud_id,
        rating: body.rating,
        warnings: body.warnings,
        fandom: body.fandom,
        categories: body.categories,
        relationships: body.relationships,
        characters: body.characters,
        additional_tags: body.additional_tags,
        language_id: body.language_id,
        summary: body.summary,
        notes: body.notes,
        collections: body.collections,
        recipients: body.recipients,
        chapter_title: body.chapter_title,
        content: body.content,
    };
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let posted = svc
        .post_work(aid, &input, mode)
        .await
        .map_err(|e| map_ao3_error("ao3 post work", e))?;
    Ok(Json(json!({
        "ok": true,
        "work_id": posted.work_id,
        "draft": posted.draft,
        "posted": posted,
    })))
}

async fn edit_work_form(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let prefill = svc
        .edit_work_form(aid, &work_id)
        .await
        .map_err(|e| map_ao3_error("ao3 edit work form", e))?;
    Ok(Json(json!({ "work_id": work_id, "prefill": prefill })))
}

#[derive(Debug, Default, Deserialize)]
struct UpdateWorkBody {
    #[serde(default)]
    title: String,
    #[serde(default)]
    rating: String,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    fandom: String,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    relationships: String,
    #[serde(default)]
    characters: String,
    #[serde(default)]
    additional_tags: String,
    #[serde(default)]
    language_id: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    endnotes: String,
    #[serde(default)]
    collections: String,
    #[serde(default)]
    recipients: String,
}

async fn update_work(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Json(body): Json<UpdateWorkBody>,
) -> Result<Json<Value>, ApiError> {
    let input = WorkEditPrefill {
        title: body.title,
        rating: body.rating,
        warnings: body.warnings,
        fandom: body.fandom,
        categories: body.categories,
        relationships: body.relationships,
        characters: body.characters,
        additional_tags: body.additional_tags,
        language_id: body.language_id,
        summary: body.summary,
        notes: body.notes,
        endnotes: body.endnotes,
        collections: body.collections,
        recipients: body.recipients,
    };
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.update_work(aid, &work_id, &input)
        .await
        .map_err(|e| map_ao3_error("ao3 update work", e))?;
    Ok(Json(json!({ "ok": true, "work_id": work_id })))
}

async fn publish_draft(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.publish_draft(aid, &work_id)
        .await
        .map_err(|e| map_ao3_error("ao3 publish draft", e))?;
    Ok(Json(json!({ "ok": true, "work_id": work_id })))
}

async fn delete_work(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    svc.delete_work(aid, &work_id)
        .await
        .map_err(|e| map_ao3_error("ao3 delete work", e))?;
    Ok(Json(json!({ "ok": true, "work_id": work_id })))
}

async fn manage_chapters(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let page = svc
        .manage_chapters(aid, &work_id)
        .await
        .map_err(|e| map_ao3_error("ao3 manage chapters", e))?;
    Ok(Json(json!({
        "work_id": work_id,
        "work_title": page.work_title,
        "chapters": page.chapters,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct ChapterBody {
    #[serde(default)]
    title: String,
    #[serde(default)]
    position: String,
    #[serde(default)]
    wip_length: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    endnotes: String,
    #[serde(default)]
    content: String,
    #[serde(default, alias = "save")]
    mode: Option<String>,
    #[serde(default)]
    draft: Option<bool>,
}

impl ChapterBody {
    fn into_input(self) -> (ChapterInput, Option<String>, Option<bool>) {
        (
            ChapterInput {
                title: self.title,
                position: self.position,
                wip_length: self.wip_length,
                summary: self.summary,
                notes: self.notes,
                endnotes: self.endnotes,
                content: self.content,
            },
            self.mode,
            self.draft,
        )
    }
}

async fn save_chapter(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path(work_id): Path<String>,
    Json(body): Json<ChapterBody>,
) -> Result<Json<Value>, ApiError> {
    let (input, mode_raw, draft_flag) = body.into_input();
    let save = match mode_raw.as_deref().map(str::trim) {
        Some(m) if m.eq_ignore_ascii_case("draft") => ChapterSave::Draft,
        Some(m) if m.eq_ignore_ascii_case("post") || m.eq_ignore_ascii_case("publish") => {
            ChapterSave::Post
        }
        Some(m) if m.eq_ignore_ascii_case("update") => ChapterSave::Update,
        Some("") | None => {
            if draft_flag.unwrap_or(false) {
                ChapterSave::Draft
            } else {
                ChapterSave::Post
            }
        }
        Some(_) => return Err(ApiError::BadRequest("save mode must be post or draft")),
    };
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let saved = svc
        .save_chapter(aid, &work_id, &input, save)
        .await
        .map_err(|e| map_ao3_error("ao3 save chapter", e))?;
    Ok(Json(json!({
        "ok": true,
        "chapter_id": saved.chapter_id,
        "draft": saved.draft,
        "saved": saved,
    })))
}

async fn chapter_edit_form(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path((work_id, chapter_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let prefill = svc
        .chapter_edit_form(aid, &work_id, &chapter_id)
        .await
        .map_err(|e| map_ao3_error("ao3 chapter edit form", e))?;
    Ok(Json(json!({
        "work_id": work_id,
        "chapter_id": chapter_id,
        "prefill": prefill,
    })))
}

async fn update_chapter(
    Extension(services): Extension<Arc<Services>>,
    Authenticated(session): Authenticated,
    Path((work_id, chapter_id)): Path<(String, String)>,
    Json(body): Json<ChapterBody>,
) -> Result<Json<Value>, ApiError> {
    let (input, _, _) = body.into_input();
    let svc = services.ao3.service().await?;
    let aid = services.ao3.ao3_account_id(&session.account.id);
    let saved = svc
        .update_chapter(aid, &work_id, &chapter_id, &input)
        .await
        .map_err(|e| map_ao3_error("ao3 update chapter", e))?;
    Ok(Json(json!({
        "ok": true,
        "chapter_id": saved.chapter_id,
        "draft": saved.draft,
        "saved": saved,
    })))
}
