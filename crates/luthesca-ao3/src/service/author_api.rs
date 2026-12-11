//! Author reads/writes, home modules, and public skins facade on `Ao3Service`.
//!
//! Every author write enforces `writes_enabled`, active AO3 session,
//! `WriteGovernor`, single-attempt semantics, and append-only `ao3_audit_log`
//! (never storing body text or secrets).

use crate::error::{Ao3Error, Result};
use crate::governor::WriteAction;
use crate::parser::chapters::{
    ChapterEditPrefill, ChapterInput, ManageChaptersPage, parse_chapter_edit_form,
    parse_manage_chapters, validate_chapter_input,
};
use crate::parser::compose::{
    WorkDraftInput, WorkEditPrefill, WorkFormOptions, parse_edit_work_form, parse_new_work_form,
    validate_work_edit, validate_work_input,
};
use crate::parser::home::{HomeModules, parse_home};
use crate::parser::html::sanitize_userstuff_html;
use crate::parser::skins::{LiveSkin, parse_skin_css, parse_skin_list};
use crate::writes::record_audit;
use crate::writes_author::{self, ChapterSave, PostMode, PostedWork, SavedChapter};

use super::{Ao3Service, status_to_error};

impl Ao3Service {
    /// Fetches authenticated AO3 home modules (favorite tags, news, readings,
    /// unread inbox) via `GET /`.
    pub async fn home_modules(&self, account_id: i64) -> Result<HomeModules> {
        let _cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let resp = sess.client_mut().get("/").await?;
        sess.sync_csrf_from_response(&resp);
        if resp.status != 200 {
            return Err(status_to_error(&resp, "home modules"));
        }
        let mut modules = parse_home(&resp.body);
        for post in &mut modules.news {
            post.summary_html = sanitize_userstuff_html(&post.summary_html);
        }
        for msg in &mut modules.inbox {
            msg.content_html = sanitize_userstuff_html(&msg.content_html);
        }
        for reading in &mut modules.readings {
            if let Some(summary) = reading.work.summary_html.take() {
                reading.work.summary_html = Some(sanitize_userstuff_html(&summary));
            }
        }
        Ok(modules)
    }

    /// Lists public AO3 site skins from `GET /skins`.
    pub async fn skin_list(&self, account_id: Option<i64>, page: i64) -> Result<Vec<LiveSkin>> {
        let _cfg = self.ensure_enabled()?;
        let path = if page > 1 {
            format!("/skins?page={page}")
        } else {
            "/skins".to_string()
        };
        let resp = self.fetch_get(account_id, &path).await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "skin list"));
        }
        Ok(parse_skin_list(&resp.body))
    }

    /// Fetches the raw CSS for one public AO3 site skin from `GET /skins/:id`.
    pub async fn skin_css(&self, account_id: Option<i64>, skin_id: &str) -> Result<String> {
        let _cfg = self.ensure_enabled()?;
        let skin_id = require_numeric_id(skin_id, "skin_id")?;
        let path = format!("/skins/{skin_id}");
        let resp = self.fetch_get(account_id, &path).await?;
        if resp.status != 200 {
            return Err(status_to_error(&resp, "skin css"));
        }
        parse_skin_css(&resp.body)
            .ok_or_else(|| Ao3Error::NotFound(format!("skin {skin_id} has no CSS block")))
    }

    /// Fetches live form options for creating a new work (`GET /works/new`).
    pub async fn new_work_form(&self, account_id: i64) -> Result<WorkFormOptions> {
        let _cfg = self.ensure_enabled()?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let resp = sess.client_mut().get("/works/new").await?;
        sess.sync_csrf_from_response(&resp);
        if resp.status != 200 {
            return Err(status_to_error(&resp, "new work form"));
        }
        let mut opts = parse_new_work_form(&resp.body)?;
        if opts.pseuds.iter().any(|p| p.label.starts_with("Pseud #"))
            && let Ok(known) = sess.ensure_pseuds().await
        {
            for choice in &mut opts.pseuds {
                if let Some(found) = known.iter().find(|p| p.id.to_string() == choice.value) {
                    choice.label = found.name.clone();
                }
            }
        }
        Ok(opts)
    }

    /// Posts a new work (published or saved as draft) via `POST /works`.
    pub async fn post_work(
        &self,
        account_id: i64,
        input: &WorkDraftInput,
        mode: PostMode,
    ) -> Result<PostedWork> {
        self.ensure_writes_enabled()?;
        let errs = validate_work_input(input);
        if !errs.is_empty() {
            return Err(Ao3Error::Validation(errs.join(" ")));
        }
        self.governor.begin_action(WriteAction::PostWork).await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let mode_label = match mode {
            PostMode::Publish => "publish",
            PostMode::Draft => "draft",
        };
        record_audit(
            self.db.pool(),
            account_id,
            "post_work",
            "new",
            "attempt",
            mode_label,
        )
        .await?;
        let res = writes_author::post_work(&mut sess, input, mode).await;
        match &res {
            Ok(posted) => {
                let target = posted.work_id.as_deref().unwrap_or("new");
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "post_work",
                    target,
                    "ok",
                    mode_label,
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after_action(WriteAction::PostWork, *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "post_work",
                    "new",
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    /// Fetches prefilled metadata for editing an existing work (`GET /works/:id/edit`).
    pub async fn edit_work_form(&self, account_id: i64, work_id: &str) -> Result<WorkEditPrefill> {
        let _cfg = self.ensure_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let path = format!("/works/{work_id}/edit");
        let resp = sess.client_mut().get(&path).await?;
        sess.sync_csrf_from_response(&resp);
        if resp.status != 200 {
            return Err(status_to_error(&resp, "edit work form"));
        }
        parse_edit_work_form(&resp.body)
    }

    /// Updates an existing work's metadata via `PATCH /works/:id`.
    pub async fn update_work(
        &self,
        account_id: i64,
        work_id: &str,
        fields: &WorkEditPrefill,
    ) -> Result<()> {
        self.ensure_writes_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        let errs = validate_work_edit(fields);
        if !errs.is_empty() {
            return Err(Ao3Error::Validation(errs.join(" ")));
        }
        self.governor.begin_action(WriteAction::EditWork).await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        record_audit(
            self.db.pool(),
            account_id,
            "edit_work",
            work_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes_author::update_work(&mut sess, work_id, fields).await;
        match &res {
            Ok(()) => {
                let _ =
                    record_audit(self.db.pool(), account_id, "edit_work", work_id, "ok", "").await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after_action(WriteAction::EditWork, *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "edit_work",
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    /// Publishes an unposted draft via `PUT /works/:id/post_draft`.
    pub async fn publish_draft(&self, account_id: i64, work_id: &str) -> Result<()> {
        self.ensure_writes_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        self.governor.begin_action(WriteAction::PostWork).await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        record_audit(
            self.db.pool(),
            account_id,
            "publish_draft",
            work_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes_author::publish_draft(&mut sess, work_id).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "publish_draft",
                    work_id,
                    "ok",
                    "",
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after_action(WriteAction::PostWork, *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "publish_draft",
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    /// Deletes a work (posted or draft) via `DELETE /works/:id`.
    pub async fn delete_work(&self, account_id: i64, work_id: &str) -> Result<()> {
        self.ensure_writes_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        self.governor.begin_action(WriteAction::DeleteWork).await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        record_audit(
            self.db.pool(),
            account_id,
            "delete_work",
            work_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes_author::delete_work(&mut sess, work_id).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(self.db.pool(), account_id, "delete_work", work_id, "ok", "")
                    .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after_action(WriteAction::DeleteWork, *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "delete_work",
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    /// Fetches the chapter index for managing chapters (`GET /works/:id/navigate`).
    pub async fn manage_chapters(
        &self,
        account_id: i64,
        work_id: &str,
    ) -> Result<ManageChaptersPage> {
        let _cfg = self.ensure_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let path = format!("/works/{work_id}/navigate");
        let resp = sess.client_mut().get(&path).await?;
        sess.sync_csrf_from_response(&resp);
        if resp.status != 200 {
            return Err(status_to_error(&resp, "manage chapters"));
        }
        parse_manage_chapters(&resp.body)
    }

    /// Fetches prefilled fields for editing a chapter (`GET /works/:id/chapters/:cid/edit`).
    pub async fn chapter_edit_form(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_id: &str,
    ) -> Result<ChapterEditPrefill> {
        let _cfg = self.ensure_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        let chapter_id = require_numeric_id(chapter_id, "chapter_id")?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let path = format!("/works/{work_id}/chapters/{chapter_id}/edit");
        let resp = sess.client_mut().get(&path).await?;
        sess.sync_csrf_from_response(&resp);
        if resp.status != 200 {
            return Err(status_to_error(&resp, "chapter edit form"));
        }
        parse_chapter_edit_form(&resp.body)
    }

    /// Adds a new chapter to a work via `POST /works/:id/chapters`.
    pub async fn save_chapter(
        &self,
        account_id: i64,
        work_id: &str,
        input: &ChapterInput,
        mode: ChapterSave,
    ) -> Result<SavedChapter> {
        self.ensure_writes_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        let errs = validate_chapter_input(input);
        if !errs.is_empty() {
            return Err(Ao3Error::Validation(errs.join(" ")));
        }
        self.governor.begin_action(WriteAction::SaveChapter).await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let mode_label = match mode {
            ChapterSave::Draft => "draft",
            ChapterSave::Post | ChapterSave::Update => "post",
        };
        record_audit(
            self.db.pool(),
            account_id,
            "save_chapter",
            work_id,
            "attempt",
            mode_label,
        )
        .await?;
        let res = writes_author::save_chapter(&mut sess, work_id, input, mode).await;
        match &res {
            Ok(saved) => {
                let detail = saved
                    .chapter_id
                    .as_deref()
                    .map(|cid| format!("chapter_id={cid}"))
                    .unwrap_or_default();
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "save_chapter",
                    work_id,
                    "ok",
                    &detail,
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after_action(WriteAction::SaveChapter, *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "save_chapter",
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    /// Updates an existing chapter via `PATCH /works/:id/chapters/:cid`.
    pub async fn update_chapter(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_id: &str,
        input: &ChapterInput,
    ) -> Result<SavedChapter> {
        self.ensure_writes_enabled()?;
        let work_id = require_numeric_id(work_id, "work_id")?;
        let chapter_id = require_numeric_id(chapter_id, "chapter_id")?;
        let errs = validate_chapter_input(input);
        if !errs.is_empty() {
            return Err(Ao3Error::Validation(errs.join(" ")));
        }
        self.governor.begin_action(WriteAction::SaveChapter).await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let target = format!("{work_id}/{chapter_id}");
        record_audit(
            self.db.pool(),
            account_id,
            "update_chapter",
            &target,
            "attempt",
            "",
        )
        .await?;
        let res = writes_author::update_chapter(&mut sess, work_id, chapter_id, input).await;
        match &res {
            Ok(_) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "update_chapter",
                    &target,
                    "ok",
                    "",
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after_action(WriteAction::SaveChapter, *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "update_chapter",
                    &target,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }
}

fn require_numeric_id<'a>(raw: &'a str, label: &str) -> Result<&'a str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Ao3Error::Validation(format!("invalid AO3 {label}")));
    }
    Ok(trimmed)
}
