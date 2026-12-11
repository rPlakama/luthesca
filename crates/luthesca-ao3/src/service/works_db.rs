//! SQLite persistence helpers for cached AO3 works and chapters.

use crate::error::{Ao3Error, Result};
use crate::parser::html::strip_html_to_text;
use crate::parser::work::{Chapter, WorkPage};
use crate::time::now_secs;

use super::Ao3Service;

#[derive(sqlx::FromRow)]
struct WorkRow {
    title: String,
    authors_json: String,
    summary_html: Option<String>,
    fandoms_json: String,
    relationships_json: String,
    characters_json: String,
    additional_tags_json: String,
    warnings_json: String,
    categories_json: String,
    rating: Option<String>,
    language: Option<String>,
    published_at: Option<String>,
    complete: Option<i64>,
    word_count: Option<i64>,
    kudos: Option<i64>,
    comment_count: Option<i64>,
    hits: Option<i64>,
    bookmarks: Option<i64>,
    chapter_count: i64,
    comment_form_present: i64,
    restricted: i64,
}

impl Ao3Service {
    pub(crate) async fn load_cached_work(&self, work_id: &str) -> Result<Option<WorkPage>> {
        let row: Option<WorkRow> = sqlx::query_as(
            "SELECT title, authors_json, summary_html, fandoms_json, relationships_json, \
                    characters_json, additional_tags_json, warnings_json, categories_json, \
                    rating, language, published_at, complete, word_count, kudos, comment_count, \
                    hits, bookmarks, chapter_count, comment_form_present, restricted \
             FROM ao3_works WHERE work_id = ?",
        )
        .bind(work_id)
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_works: {e}")))?;

        let Some(row) = row else {
            return Ok(None);
        };

        #[allow(clippy::type_complexity, reason = "SQLite tuple for ao3_chapters")]
        let ch_rows: Vec<(
            i64,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
        )> = sqlx::query_as(
            "SELECT chapter_idx, ao3_chapter_id, title, summary_html, notes_before_html, \
                    body_html, notes_after_html \
             FROM ao3_chapters WHERE work_id = ? ORDER BY chapter_idx ASC",
        )
        .bind(work_id)
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("load ao3_chapters: {e}")))?;

        let chapters = ch_rows
            .into_iter()
            .map(
                |(
                    idx,
                    ao3_id,
                    title,
                    summary_html,
                    notes_before_html,
                    body_html,
                    notes_after_html,
                )| {
                    Chapter {
                        index: usize::try_from(idx).unwrap_or(1),
                        title,
                        ao3_id,
                        summary_html,
                        notes_before_html,
                        body_html,
                        notes_after_html,
                    }
                },
            )
            .collect();

        Ok(Some(WorkPage {
            ao3_id: work_id.to_string(),
            title: row.title,
            authors: serde_json::from_str(&row.authors_json).unwrap_or_default(),
            summary: row.summary_html,
            fandoms: serde_json::from_str(&row.fandoms_json).unwrap_or_default(),
            relationships: serde_json::from_str(&row.relationships_json).unwrap_or_default(),
            characters: serde_json::from_str(&row.characters_json).unwrap_or_default(),
            additional_tags: serde_json::from_str(&row.additional_tags_json).unwrap_or_default(),
            warnings: serde_json::from_str(&row.warnings_json).unwrap_or_default(),
            categories: serde_json::from_str(&row.categories_json).unwrap_or_default(),
            rating: row.rating,
            language: row.language,
            published_at: row.published_at,
            complete: row.complete.map(|c| c != 0),
            word_count: row.word_count.and_then(|v| u64::try_from(v).ok()),
            kudos: row.kudos.and_then(|v| u64::try_from(v).ok()),
            comment_count: row.comment_count.and_then(|v| u64::try_from(v).ok()),
            hits: row.hits.and_then(|v| u64::try_from(v).ok()),
            bookmarks: row.bookmarks.and_then(|v| u64::try_from(v).ok()),
            chapter_count: usize::try_from(row.chapter_count).unwrap_or(1),
            chapters,
            comment_form_present: row.comment_form_present != 0,
            restricted: row.restricted != 0,
        }))
    }

    pub(crate) async fn save_work_to_db(&self, work: &WorkPage) -> Result<()> {
        let now = now_secs();
        sqlx::query(
            "INSERT OR REPLACE INTO ao3_works \
             (work_id, title, authors_json, summary_html, fandoms_json, relationships_json, \
              characters_json, additional_tags_json, warnings_json, categories_json, rating, \
              language, published_at, complete, word_count, kudos, comment_count, hits, \
              bookmarks, chapter_count, comment_form_present, restricted, fetched_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&work.ao3_id)
        .bind(&work.title)
        .bind(serde_json::to_string(&work.authors).unwrap_or_else(|_| "[]".into()))
        .bind(&work.summary)
        .bind(serde_json::to_string(&work.fandoms).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.relationships).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.characters).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.additional_tags).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.warnings).unwrap_or_else(|_| "[]".into()))
        .bind(serde_json::to_string(&work.categories).unwrap_or_else(|_| "[]".into()))
        .bind(&work.rating)
        .bind(&work.language)
        .bind(&work.published_at)
        .bind(work.complete.map(i64::from))
        .bind(work.word_count.and_then(|v| i64::try_from(v).ok()))
        .bind(work.kudos.and_then(|v| i64::try_from(v).ok()))
        .bind(work.comment_count.and_then(|v| i64::try_from(v).ok()))
        .bind(work.hits.and_then(|v| i64::try_from(v).ok()))
        .bind(work.bookmarks.and_then(|v| i64::try_from(v).ok()))
        .bind(i64::try_from(work.chapter_count).unwrap_or(1))
        .bind(i64::from(work.comment_form_present))
        .bind(i64::from(work.restricted))
        .bind(now)
        .execute(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("save ao3_works: {e}")))?;

        for ch in &work.chapters {
            let wc = strip_html_to_text(&ch.body_html).split_whitespace().count() as i64;
            sqlx::query(
                "INSERT OR REPLACE INTO ao3_chapters \
                 (work_id, chapter_idx, ao3_chapter_id, title, summary_html, notes_before_html, \
                  body_html, notes_after_html, word_count, fetched_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&work.ao3_id)
            .bind(i64::try_from(ch.index).unwrap_or(1))
            .bind(&ch.ao3_id)
            .bind(&ch.title)
            .bind(&ch.summary_html)
            .bind(&ch.notes_before_html)
            .bind(&ch.body_html)
            .bind(&ch.notes_after_html)
            .bind(wc)
            .bind(now)
            .execute(self.db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("save ao3_chapters: {e}")))?;
        }

        let summary_text = work
            .summary
            .as_deref()
            .map(strip_html_to_text)
            .unwrap_or_default();
        self.db
            .sync_work_fts(
                &work.ao3_id,
                &work.title,
                &work.authors.join(" "),
                &summary_text,
                &work.fandoms.join(" "),
                &work.relationships.join(" "),
                &work.characters.join(" "),
                &work.additional_tags.join(" "),
            )
            .await?;
        Ok(())
    }
}
