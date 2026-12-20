//! Author write actions against AO3: work creation/publishing/editing/deletion
//! and chapter creation/updating.
//!
//! Never auto-retries writes; only the session layer's single CSRF refresh on
//! `302 /auth_error` is allowed.

use scraper::Html;
use serde::{Deserialize, Serialize};

use crate::client::Response;
use crate::error::{Ao3Error, Result};
use crate::parser::chapters::{ChapterInput, chapter_id_from_path, validate_chapter_input};
use crate::parser::compose::{
    WorkDraftInput, WorkEditPrefill, validate_work_edit, validate_work_input,
};
use crate::parser::html::{collapse_text, parse_selector};
use crate::session::AccountSession;

/// How AO3 should persist a composed work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostMode {
    /// Publish now (`post_button`): the work becomes public.
    Publish,
    /// Save as an unposted draft (`save_button`).
    Draft,
}

/// Result of one work create request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostedWork {
    pub work_id: Option<String>,
    pub draft: bool,
}

/// How a chapter submission should be saved on AO3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChapterSave {
    /// New chapter, posted immediately (`post_without_preview_button`).
    Post,
    /// New chapter, saved as an unposted chapter draft (`save_button`).
    Draft,
    /// Existing chapter (`update_button`).
    Update,
}

/// Result of one chapter submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedChapter {
    pub chapter_id: Option<String>,
    pub draft: bool,
}

/// `POST /works` — creates one work (and its first chapter) through AO3's
/// posting form.
pub async fn post_work(
    session: &mut AccountSession,
    work: &WorkDraftInput,
    mode: PostMode,
) -> Result<PostedWork> {
    let errs = validate_work_input(work);
    if !errs.is_empty() {
        return Err(Ao3Error::Validation(errs.join(" ")));
    }
    let mut fields: Vec<(&str, String)> = vec![
        ("utf8", "\u{2713}".to_string()),
        ("work[title]", work.title.trim().to_string()),
        ("work[rating_string]", work.rating.trim().to_string()),
        ("work[fandom_string]", work.fandom.trim().to_string()),
        ("work[language_id]", work.language_id.trim().to_string()),
        ("work[chapter_attributes][content]", work.content.clone()),
    ];
    for warning in work.warnings.iter().filter(|w| !w.trim().is_empty()) {
        fields.push(("work[archive_warning_strings][]", warning.clone()));
    }
    for category in work.categories.iter().filter(|c| !c.trim().is_empty()) {
        fields.push(("work[category_strings][]", category.clone()));
    }
    for (key, value) in [
        ("work[relationship_string]", &work.relationships),
        ("work[character_string]", &work.characters),
        ("work[freeform_string]", &work.additional_tags),
        ("work[summary]", &work.summary),
        ("work[notes]", &work.notes),
        ("work[collection_names]", &work.collections),
        ("work[recipients]", &work.recipients),
        ("work[chapter_attributes][title]", &work.chapter_title),
        ("work[author_attributes][ids][]", &work.pseud_id),
    ] {
        if !value.trim().is_empty() {
            fields.push((key, value.clone()));
        }
    }
    match mode {
        PostMode::Publish => fields.push(("post_button", "Post".to_string())),
        PostMode::Draft => fields.push(("save_button", "Save as Draft".to_string())),
    }

    let encoded: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let response = session.post_write("/works", &encoded).await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            let location = response.location;
            let Some(work_id) = work_id_from_location(location.as_deref()) else {
                return Err(Ao3Error::UpstreamChanged(format!(
                    "work create redirected to {location:?}"
                )));
            };
            let draft = mode == PostMode::Draft
                || location
                    .as_deref()
                    .is_some_and(|target| target.contains("/preview"));
            Ok(PostedWork {
                work_id: Some(work_id),
                draft,
            })
        }
        200 | 422 => Err(classify_work_failure(&response.body)),
        _ => Err(classified_error(&response, "work create")),
    }
}

/// `PUT /works/:id/post_draft` — publishes one unposted draft.
pub async fn publish_draft(session: &mut AccountSession, work_id: &str) -> Result<()> {
    let work_id = require_numeric_id(work_id, "work_id")?;
    let path = format!("/works/{work_id}/post_draft");
    let response = session.put_write(&path, &[]).await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            publish_draft_result(work_id, response.location.as_deref())
        }
        200 | 422 => Err(classify_work_failure(&response.body)),
        _ => Err(classified_error(&response, "publish draft")),
    }
}

/// `DELETE /works/:id` — deletes one work (posted or draft).
pub async fn delete_work(session: &mut AccountSession, work_id: &str) -> Result<()> {
    let work_id = require_numeric_id(work_id, "work_id")?;
    let path = format!("/works/{work_id}");
    let response = session.delete_write(&path).await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            delete_work_result(response.location.as_deref())
        }
        200 | 422 => Err(classify_work_failure(&response.body)),
        _ => Err(classified_error(&response, "work delete")),
    }
}

/// `PATCH /works/:id` — updates one work's metadata/tags (not chapter text).
pub async fn update_work(
    session: &mut AccountSession,
    work_id: &str,
    fields: &WorkEditPrefill,
) -> Result<()> {
    let work_id = require_numeric_id(work_id, "work_id")?;
    let errs = validate_work_edit(fields);
    if !errs.is_empty() {
        return Err(Ao3Error::Validation(errs.join(" ")));
    }
    let form = build_update_work_fields(fields);
    let encoded: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let path = format!("/works/{work_id}");
    let response = session.patch_write(&path, &encoded).await?;
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            update_work_result(work_id, response.location.as_deref())
        }
        200 | 422 => Err(classify_work_failure(&response.body)),
        _ => Err(classified_error(&response, "work update")),
    }
}

/// `POST /works/:id/chapters` — creates a new chapter (published or draft).
pub async fn save_chapter(
    session: &mut AccountSession,
    work_id: &str,
    fields: &ChapterInput,
    mode: ChapterSave,
) -> Result<SavedChapter> {
    let work_id = require_numeric_id(work_id, "work_id")?;
    let mode = match mode {
        ChapterSave::Update => ChapterSave::Post,
        other => other,
    };
    send_chapter_write(session, work_id, None, fields, mode).await
}

/// `PATCH /works/:id/chapters/:cid` — updates an existing chapter.
pub async fn update_chapter(
    session: &mut AccountSession,
    work_id: &str,
    chapter_id: &str,
    fields: &ChapterInput,
) -> Result<SavedChapter> {
    let work_id = require_numeric_id(work_id, "work_id")?;
    let chapter_id = require_numeric_id(chapter_id, "chapter_id")?;
    send_chapter_write(
        session,
        work_id,
        Some(chapter_id),
        fields,
        ChapterSave::Update,
    )
    .await
}

async fn send_chapter_write(
    session: &mut AccountSession,
    work_id: &str,
    chapter_id: Option<&str>,
    fields: &ChapterInput,
    mode: ChapterSave,
) -> Result<SavedChapter> {
    let errs = validate_chapter_input(fields);
    if !errs.is_empty() {
        return Err(Ao3Error::Validation(errs.join(" ")));
    }
    let updating = chapter_id.is_some();
    let mut form: Vec<(&str, String)> = vec![
        ("utf8", "\u{2713}".to_string()),
        ("chapter[content]", fields.content.clone()),
    ];
    let mut push = |name: &'static str, value: &str| {
        if !value.trim().is_empty() || (updating && name != "chapter[position]") {
            form.push((name, value.to_string()));
        }
    };
    push("chapter[title]", fields.title.trim());
    push("chapter[position]", fields.position.trim());
    push("chapter[wip_length]", fields.wip_length.trim());
    push("chapter[summary]", fields.summary.trim());
    push("chapter[notes]", fields.notes.trim());
    push("chapter[endnotes]", fields.endnotes.trim());

    let path = match chapter_id {
        Some(cid) => format!("/works/{work_id}/chapters/{cid}"),
        None => format!("/works/{work_id}/chapters"),
    };
    form.push((
        match mode {
            ChapterSave::Post => "post_without_preview_button",
            ChapterSave::Draft => "save_button",
            ChapterSave::Update => "update_button",
        },
        match mode {
            ChapterSave::Post => "Post",
            ChapterSave::Draft => "Save as Draft",
            ChapterSave::Update => "Update",
        }
        .to_string(),
    ));
    let encoded: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let response = match mode {
        ChapterSave::Update => session.patch_write(&path, &encoded).await?,
        ChapterSave::Post | ChapterSave::Draft => session.post_write(&path, &encoded).await?,
    };
    match response.status {
        302 | 303 => {
            check_redirect_errors(&response)?;
            classify_chapter_redirect(response.location.as_deref(), mode, chapter_id)
        }
        200 | 422 => Err(classify_work_failure(&response.body)),
        _ => Err(classified_error(&response, "chapter save")),
    }
}

fn build_update_work_fields(fields: &WorkEditPrefill) -> Vec<(&'static str, String)> {
    let mut form: Vec<(&'static str, String)> = vec![
        ("utf8", "\u{2713}".to_string()),
        ("work[title]", fields.title.trim().to_string()),
        ("work[rating_string]", fields.rating.trim().to_string()),
        ("work[fandom_string]", fields.fandom.trim().to_string()),
        ("work[language_id]", fields.language_id.trim().to_string()),
        ("work[summary]", fields.summary.trim().to_string()),
        ("work[notes]", fields.notes.trim().to_string()),
        ("work[endnotes]", fields.endnotes.trim().to_string()),
        (
            "work[collection_names]",
            fields.collections.trim().to_string(),
        ),
        ("work[recipients]", fields.recipients.trim().to_string()),
    ];
    for warning in &fields.warnings {
        form.push(("work[archive_warning_strings][]", warning.clone()));
    }
    if fields.categories.is_empty() {
        form.push(("work[category_strings][]", String::new()));
    } else {
        for category in &fields.categories {
            form.push(("work[category_strings][]", category.clone()));
        }
    }
    for (name, value) in [
        ("work[relationship_string]", fields.relationships.as_str()),
        ("work[character_string]", fields.characters.as_str()),
        ("work[freeform_string]", fields.additional_tags.as_str()),
    ] {
        form.push((name, value.trim().to_string()));
    }
    form
}

fn require_numeric_id<'a>(raw: &'a str, label: &str) -> Result<&'a str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Ao3Error::Validation(format!("invalid AO3 {label}")));
    }
    Ok(trimmed)
}

fn check_redirect_errors(response: &Response) -> Result<()> {
    if response.location_contains("/users/login") {
        return Err(Ao3Error::LoggedOut);
    }
    if response.location_contains("/auth_error") {
        return Err(Ao3Error::CsrfExpired);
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
        429 => Ao3Error::RateLimited {
            retry_after: response.retry_after,
        },
        403 | 503 => Ao3Error::BlockedByEdge {
            status: response.status,
        },
        status => Ao3Error::UpstreamChanged(format!("{action} returned HTTP {status}")),
    }
}

fn publish_draft_result(work_id: &str, location: Option<&str>) -> Result<()> {
    let location = location.unwrap_or_default();
    if location.contains("/edit") {
        return Err(Ao3Error::Validation(
            "AO3 could not publish this draft — it may already be posted or invalid".to_string(),
        ));
    }
    if work_id_from_location(Some(location)).as_deref() == Some(work_id.trim())
        || location.contains("/works/")
    {
        return Ok(());
    }
    Err(Ao3Error::UpstreamChanged(format!(
        "publish draft redirected to {location:?}"
    )))
}

fn delete_work_result(location: Option<&str>) -> Result<()> {
    let location = location.unwrap_or_default();
    if location.contains("/users/") && location.contains("/works") {
        return Ok(());
    }
    Err(Ao3Error::UpstreamChanged(format!(
        "work delete redirected to {location:?}"
    )))
}

fn update_work_result(work_id: &str, location: Option<&str>) -> Result<()> {
    let location = location.unwrap_or_default();
    let expected = format!("/works/{}", work_id.trim());
    if location.contains(&expected)
        && !location.contains(&format!("{expected}/edit"))
        && !location.contains(&format!("{expected}/preview"))
    {
        return Ok(());
    }
    Err(Ao3Error::UpstreamChanged(format!(
        "work update redirected to {location:?} (permission or layout problem)"
    )))
}

fn classify_chapter_redirect(
    location: Option<&str>,
    mode: ChapterSave,
    expected_chapter_id: Option<&str>,
) -> Result<SavedChapter> {
    let location = location.unwrap_or_default();
    let chapter_id = chapter_id_from_path(location);
    if mode == ChapterSave::Update {
        let expected = expected_chapter_id.map(str::trim);
        return match (chapter_id, expected) {
            (Some(found), Some(expected)) if found == expected => Ok(SavedChapter {
                chapter_id: Some(found),
                draft: false,
            }),
            (Some(found), None) => Ok(SavedChapter {
                chapter_id: Some(found),
                draft: false,
            }),
            _ => Err(Ao3Error::UpstreamChanged(format!(
                "chapter update redirected to {location:?} (permission or not-found)"
            ))),
        };
    }
    if let Some(chapter_id) = chapter_id {
        Ok(SavedChapter {
            chapter_id: Some(chapter_id),
            draft: location.contains("/preview"),
        })
    } else {
        Err(Ao3Error::UpstreamChanged(format!(
            "chapter create redirected to {location:?}"
        )))
    }
}

fn work_id_from_location(location: Option<&str>) -> Option<String> {
    let rest = location?
        .split('/')
        .skip_while(|segment| *segment != "works")
        .nth(1)?;
    let id: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!id.is_empty()).then_some(id)
}

fn classify_work_failure(body: &str) -> Ao3Error {
    let messages = error_messages(body);
    if messages.is_empty() {
        Ao3Error::Validation("AO3 rejected the work without showing a reason".to_string())
    } else {
        Ao3Error::Validation(messages.join(" "))
    }
}

fn error_messages(html: &str) -> Vec<String> {
    let Ok(selector) = parse_selector("#error li") else {
        return Vec::new();
    };
    let document = Html::parse_document(html);
    document
        .select(&selector)
        .map(|item| collapse_text(&item))
        .filter(|message| !message.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_work_and_chapter_redirects() {
        assert_eq!(
            work_id_from_location(Some("/works/777/preview")),
            Some("777".to_string())
        );
        assert!(publish_draft_result("777", Some("/works/777")).is_ok());
        assert!(publish_draft_result("777", Some("/works/777/edit")).is_err());
        assert!(delete_work_result(Some("/users/alice/works/drafts")).is_ok());
        assert!(update_work_result("777", Some("/works/777")).is_ok());
        assert!(update_work_result("777", Some("/works/777/edit")).is_err());

        let saved = classify_chapter_redirect(
            Some("/works/777/chapters/999"),
            ChapterSave::Update,
            Some("999"),
        )
        .unwrap();
        assert_eq!(saved.chapter_id.as_deref(), Some("999"));
        assert!(!saved.draft);
    }

    #[test]
    fn extracts_validation_errors_from_error_block() {
        let html = r#"<div id="error"><ul><li>Title can't be blank</li></ul></div>"#;
        let err = classify_work_failure(html);
        assert!(matches!(err, Ao3Error::Validation(msg) if msg.contains("Title can't be blank")));
    }
}
