//! Reader write facade on `Ao3Service`: enforces `writes_enabled`, active
//! session, `WriteGovernor`, ownership/no-replies guards, local receipt tables,
//! and pre/post `ao3_audit_log` entries.

use serde::{Deserialize, Serialize};

use crate::error::{Ao3Error, Result};
use crate::parser::lists::BookmarkEditFields;
use crate::time::now_secs;
use crate::writes::{
    self, AuditEntry, CommentOutcome, KudosOutcome, SubscribeOutcome, list_audit_log,
    normalize_sub_kind, record_audit,
};

use super::Ao3Service;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BookmarkCreateRequest {
    pub work_id: String,
    pub pseud_id: Option<i64>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub rec: bool,
}

/// Optional guard metadata passed by caller when editing a comment so we can
/// fail closed before hitting AO3 if the comment is not owned or has replies.
#[derive(Debug, Clone, Default)]
pub struct CommentEditGuard {
    pub comment_author_login: Option<String>,
    pub has_replies: bool,
}

impl Ao3Service {
    pub(crate) fn ensure_writes_enabled(&self) -> Result<()> {
        let cfg = self.ensure_enabled()?;
        if !cfg.writes_enabled {
            return Err(Ao3Error::WritesDisabled);
        }
        Ok(())
    }

    pub async fn audit_log(&self, account_id: i64, limit: i64) -> Result<Vec<AuditEntry>> {
        list_audit_log(self.db.pool(), account_id, limit).await
    }

    pub async fn kudos(&self, account_id: i64, work_id: &str) -> Result<KudosOutcome> {
        self.ensure_writes_enabled()?;
        self.governor.begin("kudos").await?;
        self.ensure_solver_clearance(account_id).await;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        record_audit(self.db.pool(), account_id, "kudos", work_id, "attempt", "").await?;
        let res = writes::kudos(&mut sess, work_id).await;
        match &res {
            Ok(outcome) => {
                let status = if outcome.already { "already" } else { "ok" };
                let _ =
                    record_audit(self.db.pool(), account_id, "kudos", work_id, status, "").await;
                let _ = sqlx::query(
                    "INSERT OR REPLACE INTO ao3_kudos_sent (account_id, work_id, sent_at) \
                     VALUES (?, ?, ?)",
                )
                .bind(account_id)
                .bind(work_id)
                .bind(now_secs())
                .execute(self.db.pool())
                .await;
                if !outcome.already {
                    let _ = sqlx::query(
                        "UPDATE ao3_works SET kudos = kudos + 1 \
                         WHERE work_id = ? AND kudos IS NOT NULL",
                    )
                    .bind(work_id)
                    .execute(self.db.pool())
                    .await;
                }
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("kudos", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "kudos",
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn subscribe(
        &self,
        account_id: i64,
        kind: &str,
        target_id: &str,
        title: Option<&str>,
    ) -> Result<SubscribeOutcome> {
        self.ensure_writes_enabled()?;
        let kind = normalize_sub_kind(kind).ok_or_else(|| {
            Ao3Error::Validation(format!("unsupported subscription kind: {kind}"))
        })?;
        self.governor.begin("subscribe").await?;
        self.ensure_solver_clearance(account_id).await;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let login = sess.ao3_username().to_string();
        record_audit(
            self.db.pool(),
            account_id,
            "subscribe",
            target_id,
            "attempt",
            kind,
        )
        .await?;
        let res = writes::subscribe(&mut sess, &login, kind, target_id).await;
        match &res {
            Ok(outcome) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "subscribe",
                    target_id,
                    "ok",
                    kind,
                )
                .await;
                let _ = sqlx::query(
                    "INSERT OR REPLACE INTO ao3_subscriptions \
                     (account_id, target_kind, target_id, subscription_id, title, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(account_id)
                .bind(kind)
                .bind(target_id)
                .bind(outcome.item_id)
                .bind(title)
                .bind(now_secs())
                .execute(self.db.pool())
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("subscribe", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "subscribe",
                    target_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn unsubscribe(
        &self,
        account_id: i64,
        subscription_id: i64,
    ) -> Result<Option<String>> {
        self.ensure_writes_enabled()?;
        self.governor.begin("unsubscribe").await?;
        self.ensure_solver_clearance(account_id).await;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let login = sess.ao3_username().to_string();
        let target = subscription_id.to_string();
        record_audit(
            self.db.pool(),
            account_id,
            "unsubscribe",
            &target,
            "attempt",
            "",
        )
        .await?;
        let res = writes::unsubscribe(&mut sess, &login, subscription_id).await;
        match &res {
            Ok(_) => {
                let _ = record_audit(self.db.pool(), account_id, "unsubscribe", &target, "ok", "")
                    .await;
                let _ = sqlx::query(
                    "DELETE FROM ao3_subscriptions WHERE account_id = ? AND subscription_id = ?",
                )
                .bind(account_id)
                .bind(subscription_id)
                .execute(self.db.pool())
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("unsubscribe", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "unsubscribe",
                    &target,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn set_reading_flag(
        &self,
        account_id: i64,
        work_id: &str,
        for_later: bool,
    ) -> Result<()> {
        self.ensure_writes_enabled()?;
        self.governor.begin("reading").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let action = if for_later {
            "mark_for_later"
        } else {
            "mark_as_read"
        };
        record_audit(self.db.pool(), account_id, action, work_id, "attempt", "").await?;
        let res = writes::set_reading_flag(&mut sess, work_id, for_later).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(self.db.pool(), account_id, action, work_id, "ok", "").await;
                let _ = sqlx::query(
                    "INSERT OR REPLACE INTO ao3_reading_flags \
                     (account_id, work_id, marked_for_later, updated_at) VALUES (?, ?, ?, ?)",
                )
                .bind(account_id)
                .bind(work_id)
                .bind(i64::from(for_later))
                .bind(now_secs())
                .execute(self.db.pool())
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("reading", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    action,
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn bookmark(
        &self,
        account_id: i64,
        req: &BookmarkCreateRequest,
    ) -> Result<Option<i64>> {
        self.ensure_writes_enabled()?;
        self.governor.begin("bookmark").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let pseud_id = match req.pseud_id {
            Some(id) => id,
            None => sess
                .ensure_pseuds()
                .await?
                .first()
                .map(|p| p.id)
                .ok_or_else(|| {
                    Ao3Error::Validation("no AO3 pseud available for bookmark".into())
                })?,
        };
        record_audit(
            self.db.pool(),
            account_id,
            "bookmark",
            &req.work_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes::bookmark(
            &mut sess,
            &req.work_id,
            pseud_id,
            &req.notes,
            &req.tags,
            req.private,
            req.rec,
        )
        .await;
        match &res {
            Ok(bm_id) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "bookmark",
                    &req.work_id,
                    "ok",
                    "",
                )
                .await;
                let _ = sqlx::query(
                    "INSERT OR REPLACE INTO ao3_bookmarks_local \
                     (account_id, work_id, bookmark_id, notes, tags, is_private, is_rec, updated_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(account_id)
                .bind(&req.work_id)
                .bind(bm_id)
                .bind(&req.notes)
                .bind(&req.tags)
                .bind(i64::from(req.private))
                .bind(i64::from(req.rec))
                .bind(now_secs())
                .execute(self.db.pool())
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("bookmark", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "bookmark",
                    &req.work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn update_bookmark(
        &self,
        account_id: i64,
        bookmark_id: i64,
        fields: &BookmarkEditFields,
    ) -> Result<()> {
        self.ensure_writes_enabled()?;
        self.governor.begin("bookmark_edit").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let target = bookmark_id.to_string();
        record_audit(
            self.db.pool(),
            account_id,
            "bookmark_edit",
            &target,
            "attempt",
            "",
        )
        .await?;
        let res = writes::update_bookmark(&mut sess, bookmark_id, fields).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "bookmark_edit",
                    &target,
                    "ok",
                    "",
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("bookmark_edit", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "bookmark_edit",
                    &target,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn delete_bookmark(&self, account_id: i64, bookmark_id: i64) -> Result<()> {
        self.ensure_writes_enabled()?;
        self.governor.begin("bookmark_delete").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let target = bookmark_id.to_string();
        record_audit(
            self.db.pool(),
            account_id,
            "bookmark_delete",
            &target,
            "attempt",
            "",
        )
        .await?;
        let res = writes::delete_bookmark(&mut sess, bookmark_id).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "bookmark_delete",
                    &target,
                    "ok",
                    "",
                )
                .await;
                let _ = sqlx::query(
                    "DELETE FROM ao3_bookmarks_local WHERE account_id = ? AND bookmark_id = ?",
                )
                .bind(account_id)
                .bind(bookmark_id)
                .execute(self.db.pool())
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("bookmark_delete", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "bookmark_delete",
                    &target,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn post_comment(
        &self,
        account_id: i64,
        work_id: &str,
        pseud_id: Option<i64>,
        content: &str,
    ) -> Result<CommentOutcome> {
        self.ensure_writes_enabled()?;
        self.governor.begin("comment").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let pseud_id = match pseud_id {
            Some(id) => id,
            None => sess
                .ensure_pseuds()
                .await?
                .first()
                .map(|p| p.id)
                .ok_or_else(|| Ao3Error::Validation("no AO3 pseud available for comment".into()))?,
        };
        // Never log comment body in audit log.
        record_audit(
            self.db.pool(),
            account_id,
            "comment",
            work_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes::post_comment(&mut sess, work_id, pseud_id, content).await;
        match &res {
            Ok(outcome) => {
                let detail = outcome
                    .comment_id
                    .map(|id| format!("comment_id={id}"))
                    .unwrap_or_default();
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment",
                    work_id,
                    "ok",
                    &detail,
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("comment", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment",
                    work_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn post_comment_reply(
        &self,
        account_id: i64,
        parent_comment_id: &str,
        pseud_id: Option<i64>,
        content: &str,
    ) -> Result<CommentOutcome> {
        self.ensure_writes_enabled()?;
        self.governor.begin("comment").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        let pseud_id = match pseud_id {
            Some(id) => id,
            None => sess
                .ensure_pseuds()
                .await?
                .first()
                .map(|p| p.id)
                .ok_or_else(|| Ao3Error::Validation("no AO3 pseud available for reply".into()))?,
        };
        record_audit(
            self.db.pool(),
            account_id,
            "comment_reply",
            parent_comment_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes::post_comment_reply(&mut sess, parent_comment_id, pseud_id, content).await;
        match &res {
            Ok(outcome) => {
                let detail = outcome
                    .comment_id
                    .map(|id| format!("comment_id={id}"))
                    .unwrap_or_default();
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment_reply",
                    parent_comment_id,
                    "ok",
                    &detail,
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("comment", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment_reply",
                    parent_comment_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn update_comment(
        &self,
        account_id: i64,
        comment_id: &str,
        content: &str,
        guard: Option<&CommentEditGuard>,
    ) -> Result<()> {
        self.ensure_writes_enabled()?;
        self.governor.begin("comment_edit").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        if let Some(g) = guard {
            if g.has_replies {
                return Err(Ao3Error::Validation(
                    "AO3 does not allow editing a comment that already has replies".into(),
                ));
            }
            if let Some(author) = g.comment_author_login.as_deref()
                && !author.eq_ignore_ascii_case(sess.ao3_username())
            {
                return Err(Ao3Error::Validation(
                    "you can only edit your own comments".into(),
                ));
            }
        }
        record_audit(
            self.db.pool(),
            account_id,
            "comment_edit",
            comment_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes::update_comment(&mut sess, comment_id, content).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment_edit",
                    comment_id,
                    "ok",
                    "",
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("comment_edit", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment_edit",
                    comment_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }

    pub async fn delete_comment(
        &self,
        account_id: i64,
        comment_id: &str,
        author_login: Option<&str>,
    ) -> Result<()> {
        self.ensure_writes_enabled()?;
        self.governor.begin("comment_delete").await?;
        let sess_arc = self.get_or_load_session(account_id).await?;
        let mut sess = sess_arc.lock().await;
        if !sess.ensure_active().await?.is_usable() {
            return Err(Ao3Error::LoggedOut);
        }
        if let Some(author) = author_login
            && !author.eq_ignore_ascii_case(sess.ao3_username())
        {
            return Err(Ao3Error::Validation(
                "you can only delete your own comments".into(),
            ));
        }
        record_audit(
            self.db.pool(),
            account_id,
            "comment_delete",
            comment_id,
            "attempt",
            "",
        )
        .await?;
        let res = writes::delete_comment(&mut sess, comment_id).await;
        match &res {
            Ok(()) => {
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment_delete",
                    comment_id,
                    "ok",
                    "",
                )
                .await;
            }
            Err(err) => {
                if let Ao3Error::RateLimited { retry_after } = err {
                    self.governor
                        .record_retry_after("comment_delete", *retry_after)
                        .await;
                }
                let _ = record_audit(
                    self.db.pool(),
                    account_id,
                    "comment_delete",
                    comment_id,
                    "failed",
                    &err.to_string(),
                )
                .await;
            }
        }
        res
    }
}
