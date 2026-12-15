//! Reader write actions against AO3 and audit log helpers.
//!
//! Only reader interactions are supported (kudos, subscribe/unsubscribe,
//! mark_for_later/mark_as_read, bookmark create/update/delete, comment
//! create/reply/update/delete). Author work/chapter publishing is out of scope.
//!
//! Never auto-retries writes; only the session layer's single CSRF refresh on
//! `302 /auth_error` is allowed.

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::client::Response;
use crate::consts;
use crate::error::{Ao3Error, Result};
use crate::parser::lists::{BookmarkEditFields, validate_bookmark_fields};
use crate::parser::parse::{SpaceMode, percent_encode};
use crate::session::{AccountSession, is_json_auth_error};
use crate::time::now_secs;

pub const SUB_WORK: &str = "Work";
pub const SUB_USER: &str = "User";
pub const SUB_SERIES: &str = "Series";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeOutcome {
    pub item_id: Option<i64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KudosOutcome {
    pub already: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentOutcome {
    pub comment_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub account_id: i64,
    pub action: String,
    pub target_id: String,
    pub status: String,
    pub detail: String,
    pub created_at: i64,
}

fn deserialize_opt_i64<'de, D>(deserializer: D) -> std::result::Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val: Option<serde_json::Value> = Option::deserialize(deserializer)?;
    Ok(match val {
        Some(serde_json::Value::Number(n)) => n.as_i64(),
        Some(serde_json::Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    })
}

#[derive(Deserialize, Default)]
struct SuccessEnvelope {
    #[serde(default, deserialize_with = "deserialize_opt_i64")]
    item_id: Option<i64>,
    #[serde(default)]
    item_success_message: Option<String>,
}

#[derive(Deserialize, Default)]
struct ErrorMessageEnvelope {
    #[serde(default)]
    error_message: Option<String>,
}

#[derive(Deserialize, Default)]
struct ErrorsEnvelope {
    #[serde(default)]
    errors: Vec<String>,
}

pub fn normalize_sub_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "work" | "works" => Some(SUB_WORK),
        "user" | "author" | "authors" => Some(SUB_USER),
        "series" => Some(SUB_SERIES),
        _ => None,
    }
}

/// Records an audit row in `ao3_audit_log`. Never pass cookies, passwords, or
/// comment bodies in `detail`.
pub async fn record_audit(
    pool: &SqlitePool,
    account_id: i64,
    action: &str,
    target_id: &str,
    status: &str,
    detail: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO ao3_audit_log (account_id, action, target_id, status, detail, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(account_id)
    .bind(action)
    .bind(target_id)
    .bind(status)
    .bind(detail)
    .bind(now_secs())
    .execute(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("insert ao3_audit_log: {e}")))?;
    Ok(())
}

pub async fn list_audit_log(
    pool: &SqlitePool,
    account_id: i64,
    limit: i64,
) -> Result<Vec<AuditEntry>> {
    let rows: Vec<(i64, i64, String, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, account_id, action, target_id, status, detail, created_at \
         FROM ao3_audit_log WHERE account_id = ? ORDER BY id DESC LIMIT ?",
    )
    .bind(account_id)
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("list ao3_audit_log: {e}")))?;

    Ok(rows
        .into_iter()
        .map(
            |(id, account_id, action, target_id, status, detail, created_at)| AuditEntry {
                id,
                account_id,
                action,
                target_id,
                status,
                detail,
                created_at,
            },
        )
        .collect())
}

/// `POST /kudos.js`
pub async fn kudos(session: &mut AccountSession, work_id: &str) -> Result<KudosOutcome> {
    let work_id = work_id.trim();
    if work_id.is_empty() {
        return Err(Ao3Error::Validation("kudos target is empty".into()));
    }
    let response = session
        .post_write(
            "/kudos.js",
            &[
                ("kudo[commentable_id]", work_id),
                ("kudo[commentable_type]", SUB_WORK),
            ],
        )
        .await?;
    match response.status {
        200 | 201 => Ok(KudosOutcome {
            already: false,
            message: None,
        }),
        302 | 303
            if !response.location_contains("/users/login")
                && !response.location_contains("/auth_error")
                && !response.location_contains("/lost_cookie") =>
        {
            Ok(KudosOutcome {
                already: false,
                message: None,
            })
        }
        422 if is_json_auth_error(&response) => Err(Ao3Error::CsrfExpired),
        422 => {
            let parsed: ErrorMessageEnvelope =
                serde_json::from_str(&response.body).unwrap_or_default();
            let message = parsed.error_message.unwrap_or_else(|| {
                if response.body.contains("already left kudos") {
                    "You have already left kudos here.".to_string()
                } else {
                    "AO3 rejected the kudos".to_string()
                }
            });
            if message.contains("already left kudos") {
                Ok(KudosOutcome {
                    already: true,
                    message: Some(message),
                })
            } else {
                Err(Ao3Error::Validation(message))
            }
        }
        _ => Err(classified_error(&response, "kudos")),
    }
}

/// `POST /users/:login/subscriptions.json`
pub async fn subscribe(
    session: &mut AccountSession,
    login: &str,
    kind: &str,
    target_id: &str,
) -> Result<SubscribeOutcome> {
    if !matches!(kind, SUB_WORK | SUB_USER | SUB_SERIES) {
        return Err(Ao3Error::Validation(format!(
            "cannot subscribe to {kind}: AO3 supports Work, User, and Series"
        )));
    }
    let target_id = target_id.trim();
    if target_id.is_empty() {
        return Err(Ao3Error::Validation("subscription target is empty".into()));
    }
    let path = format!(
        "/users/{}/subscriptions.json",
        percent_encode(login, SpaceMode::Percent20)
    );
    let response = session
        .post_write(
            &path,
            &[
                ("subscription[subscribable_id]", target_id),
                ("subscription[subscribable_type]", kind),
            ],
        )
        .await?;
    match response.status {
        200 | 201 => {
            let parsed: SuccessEnvelope = serde_json::from_str(&response.body).map_err(|_| {
                Ao3Error::UpstreamChanged("subscription success envelope is not JSON".into())
            })?;
            Ok(SubscribeOutcome {
                item_id: parsed.item_id,
                message: parsed.item_success_message,
            })
        }
        302 | 303
            if !response.location_contains("/users/login")
                && !response.location_contains("/auth_error")
                && !response.location_contains("/lost_cookie") =>
        {
            Ok(SubscribeOutcome {
                item_id: None,
                message: None,
            })
        }
        422 if is_json_auth_error(&response) => Err(Ao3Error::CsrfExpired),
        422 => {
            let parsed: ErrorsEnvelope = serde_json::from_str(&response.body).unwrap_or_default();
            let msg = if parsed.errors.is_empty() {
                "AO3 rejected the subscription".to_string()
            } else {
                parsed.errors.join("; ")
            };
            Err(Ao3Error::Validation(msg))
        }
        _ => Err(classified_error(&response, "subscribe")),
    }
}

/// `DELETE /users/:login/subscriptions/:id.json`
pub async fn unsubscribe(
    session: &mut AccountSession,
    login: &str,
    subscription_id: i64,
) -> Result<Option<String>> {
    let path = format!(
        "/users/{}/subscriptions/{subscription_id}.json",
        percent_encode(login, SpaceMode::Percent20)
    );
    let response = session.delete_write(&path).await?;
    match response.status {
        200 | 204 => {
            let parsed: SuccessEnvelope = serde_json::from_str(&response.body).unwrap_or_default();
            Ok(parsed.item_success_message)
        }
        404 => Err(Ao3Error::Validation(
            "AO3 no longer has that subscription (already removed)".into(),
        )),
        422 if is_json_auth_error(&response) => Err(Ao3Error::CsrfExpired),
        422 => {
            let parsed: ErrorsEnvelope = serde_json::from_str(&response.body).unwrap_or_default();
            Err(Ao3Error::Validation(if parsed.errors.is_empty() {
                "AO3 rejected the unsubscribe".to_string()
            } else {
                parsed.errors.join("; ")
            }))
        }
        _ => Err(classified_error(&response, "unsubscribe")),
    }
}

/// `PATCH /works/:id/mark_for_later` or `/mark_as_read`
pub async fn set_reading_flag(
    session: &mut AccountSession,
    work_id: &str,
    for_later: bool,
) -> Result<()> {
    let work_id = work_id.trim();
    if work_id.is_empty() {
        return Err(Ao3Error::Validation("reading-flag target is empty".into()));
    }
    let action = if for_later {
        "mark_for_later"
    } else {
        "mark_as_read"
    };
    let path = format!("/works/{work_id}/{action}");
    let response = session.patch_write(&path, &[]).await?;
    match response.status {
        200 | 302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(())
        }
        404 => Err(Ao3Error::Validation("work not found upstream".into())),
        _ => Err(classified_error(&response, action)),
    }
}

/// `POST /works/:work_id/bookmarks`
pub async fn bookmark(
    session: &mut AccountSession,
    work_id: &str,
    pseud_id: i64,
    notes: &str,
    tags: &str,
    private: bool,
    rec: bool,
) -> Result<Option<i64>> {
    let work_id = work_id.trim();
    if work_id.is_empty() {
        return Err(Ao3Error::Validation("bookmark target is empty".into()));
    }
    let fields = BookmarkEditFields {
        notes: notes.to_string(),
        tags: tags.to_string(),
        collections: String::new(),
        private,
        rec,
        bookmarkable_title: String::new(),
        work_id: Some(work_id.to_string()),
    };
    let errs = validate_bookmark_fields(&fields);
    if !errs.is_empty() {
        return Err(Ao3Error::Validation(errs.join(" ")));
    }
    let path = format!("/works/{work_id}/bookmarks");
    let pseud = pseud_id.to_string();
    let priv_s = if private { "1" } else { "0" };
    let rec_s = if rec { "1" } else { "0" };
    let response = session
        .post_write(
            &path,
            &[
                ("bookmark[pseud_id]", pseud.as_str()),
                ("bookmark[bookmarker_notes]", notes),
                ("bookmark[tag_string]", tags),
                ("bookmark[private]", priv_s),
                ("bookmark[rec]", rec_s),
            ],
        )
        .await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(bookmark_id_from_location(response.location.as_deref()))
        }
        200 => Err(Ao3Error::Validation(
            "AO3 rejected the bookmark (validation or duplicate)".into(),
        )),
        _ => Err(classified_error(&response, "bookmark")),
    }
}

/// `PATCH /bookmarks/:id`
pub async fn update_bookmark(
    session: &mut AccountSession,
    bookmark_id: i64,
    fields: &BookmarkEditFields,
) -> Result<()> {
    let errs = validate_bookmark_fields(fields);
    if !errs.is_empty() {
        return Err(Ao3Error::Validation(errs.join(" ")));
    }
    let path = format!("/bookmarks/{bookmark_id}");
    let priv_s = if fields.private { "1" } else { "0" };
    let rec_s = if fields.rec { "1" } else { "0" };
    let response = session
        .patch_write(
            &path,
            &[
                ("bookmark[bookmarker_notes]", fields.notes.as_str()),
                ("bookmark[tag_string]", fields.tags.as_str()),
                ("bookmark[collection_names]", fields.collections.as_str()),
                ("bookmark[private]", priv_s),
                ("bookmark[rec]", rec_s),
            ],
        )
        .await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(())
        }
        200 | 422 => Err(Ao3Error::Validation(
            "AO3 rejected the bookmark update".into(),
        )),
        _ => Err(classified_error(&response, "bookmark_edit")),
    }
}

/// `DELETE /bookmarks/:id`
pub async fn delete_bookmark(session: &mut AccountSession, bookmark_id: i64) -> Result<()> {
    let path = format!("/bookmarks/{bookmark_id}");
    let response = session.delete_write(&path).await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(())
        }
        404 => Err(Ao3Error::Validation("bookmark not found upstream".into())),
        _ => Err(classified_error(&response, "bookmark_delete")),
    }
}

/// `POST /works/:work_id/comments`
pub async fn post_comment(
    session: &mut AccountSession,
    work_id: &str,
    pseud_id: i64,
    content: &str,
) -> Result<CommentOutcome> {
    let content = validate_comment_text(content)?;
    let path = format!("/works/{}/comments", work_id.trim());
    let pseud = pseud_id.to_string();
    let response = session
        .post_write(
            &path,
            &[
                ("comment[pseud_id]", pseud.as_str()),
                ("comment[comment_content]", content),
            ],
        )
        .await?;
    classify_comment_write(response, "comment")
}

/// `POST /comments/:parent_comment_id/comments`
pub async fn post_comment_reply(
    session: &mut AccountSession,
    parent_comment_id: &str,
    pseud_id: i64,
    content: &str,
) -> Result<CommentOutcome> {
    let content = validate_comment_text(content)?;
    let path = format!("/comments/{}/comments", parent_comment_id.trim());
    let pseud = pseud_id.to_string();
    let response = session
        .post_write(
            &path,
            &[
                ("comment[pseud_id]", pseud.as_str()),
                ("comment[comment_content]", content),
            ],
        )
        .await?;
    classify_comment_write(response, "comment_reply")
}

/// `PATCH /comments/:comment_id`
pub async fn update_comment(
    session: &mut AccountSession,
    comment_id: &str,
    content: &str,
) -> Result<()> {
    let content = validate_comment_text(content)?;
    let path = format!("/comments/{}", comment_id.trim());
    let response = session
        .patch_write(&path, &[("comment[comment_content]", content)])
        .await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(())
        }
        200 | 422 => Err(classify_comment_failure(&response.body)),
        _ => Err(classified_error(&response, "comment_edit")),
    }
}

/// `DELETE /comments/:comment_id`
pub async fn delete_comment(session: &mut AccountSession, comment_id: &str) -> Result<()> {
    let path = format!("/comments/{}", comment_id.trim());
    let response = session.delete_write(&path).await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(())
        }
        _ => Err(classified_error(&response, "comment_delete")),
    }
}

fn validate_comment_text(content: &str) -> Result<&str> {
    let content = content.trim();
    if content.is_empty() {
        return Err(Ao3Error::Validation("the comment is empty".into()));
    }
    if content.chars().count() > consts::COMMENT_MAX_CHARS {
        return Err(Ao3Error::Validation(format!(
            "the comment is longer than {} characters",
            consts::COMMENT_MAX_CHARS
        )));
    }
    Ok(content)
}

fn check_redirect_errors(response: &Response) -> Result<()> {
    if response.location_contains("/auth_error") {
        return Err(Ao3Error::CsrfExpired);
    }
    if response.location_contains("/users/login") {
        return Err(Ao3Error::LoggedOut);
    }
    if response.location_contains("/lost_cookie") {
        return Err(Ao3Error::SessionIncomplete);
    }
    if response.location_contains("/429") {
        return Err(Ao3Error::RateLimited { retry_after: None });
    }
    Ok(())
}

fn classified_error(response: &Response, action: &str) -> Ao3Error {
    match response.status {
        302 | 303 if response.location_contains("/users/login") => Ao3Error::LoggedOut,
        302 | 303 if response.location_contains("/auth_error") => Ao3Error::CsrfExpired,
        302 | 303 if response.location_contains("/lost_cookie") => Ao3Error::SessionIncomplete,
        429 => Ao3Error::RateLimited {
            retry_after: response.retry_after,
        },
        403 | 503 => Ao3Error::BlockedByEdge {
            status: response.status,
        },
        status => Ao3Error::UpstreamChanged(format!("{action} returned HTTP {status}")),
    }
}

fn classify_comment_write(response: Response, action: &str) -> Result<CommentOutcome> {
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            Ok(CommentOutcome {
                comment_id: comment_id_from_location(response.location.as_deref()),
            })
        }
        200 => Err(classify_comment_failure(&response.body)),
        _ => Err(classified_error(&response, action)),
    }
}

fn classify_comment_failure(body: &str) -> Ao3Error {
    if body.contains("already left this comment") {
        Ao3Error::Validation(
            "you already left this exact comment here (AO3 rejects duplicates)".into(),
        )
    } else if body.contains("looks like spam") {
        Ao3Error::SpamRejected
    } else if body.contains("can't add or edit comments on a hidden work") {
        Ao3Error::Validation("comments are closed on this work".into())
    } else if body.contains("can't add or edit comments on an unrevealed work") {
        Ao3Error::Validation("the work is in an unrevealed collection".into())
    } else if body.contains("Couldn't save comment") {
        Ao3Error::Validation("AO3 rejected the comment (validation or moderation rules)".into())
    } else {
        Ao3Error::Validation("AO3 rejected the comment".into())
    }
}

fn bookmark_id_from_location(location: Option<&str>) -> Option<i64> {
    let location = location?;
    let marker = "/bookmarks/";
    let start = location.find(marker)? + marker.len();
    let digits: String = location[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<i64>().ok()
}

fn comment_id_from_location(location: Option<&str>) -> Option<i64> {
    let location = location?;
    for marker in ["#comment_", "/comments/"] {
        if let Some(start) = location.find(marker) {
            let digits: String = location[start + marker.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            if let Ok(id) = digits.parse::<i64>() {
                return Some(id);
            }
        }
    }
    None
}
