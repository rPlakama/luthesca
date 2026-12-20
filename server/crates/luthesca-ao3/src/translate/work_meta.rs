//! Work-level translation metadata (title + summary/description) cached in
//! `ao3_translation_cache` under reserved `chapter_idx = 0`.

use std::collections::HashMap;

use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

use super::engine::{BatchRequest, TranslationEngine};
use super::html;
use super::jobs::retry_single_block;
use super::prefs::ResolvedTranslationPrefs;
use super::prompt::WorkMetadataContext;

/// Cached translation summary for a work (title, description/summary,
/// and the list of 1-based chapter indices that have cached translations).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkTranslation {
    pub target_lang: String,
    pub title: Option<String>,
    pub summary_html: Option<String>,
    pub translated_chapters: Vec<i64>,
}

/// Reserved `chapter_idx` in `ao3_translation_cache` for work-level metadata
/// (title and description/summary). Chapters are 1-indexed.
const WORK_META_CHAPTER_IDX: i64 = 0;

fn title_cache_hash(title: &str) -> String {
    sha256_hex(format!("title:{title}").as_bytes())
}

/// Persists a single translated HTML block into `ao3_translation_cache`.
pub(super) async fn save_cache_entry(
    pool: &SqlitePool,
    work_id: &str,
    chapter_idx: i64,
    target_lang: &str,
    engine_key: &str,
    block_hash: &str,
    translated_html: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT OR REPLACE INTO ao3_translation_cache \
         (work_id, chapter_idx, target_lang, engine_key, block_hash, translated_html, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(work_id)
    .bind(chapter_idx)
    .bind(target_lang)
    .bind(engine_key)
    .bind(block_hash)
    .bind(translated_html)
    .bind(now_secs())
    .execute(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("save translation cache: {e}")))?;
    Ok(())
}

/// Loads cached work-level metadata translation (title + summary) and the list
/// of chapters that have cached translations for `(work_id, target_lang, engine_key)`.
pub async fn load_cached_work_translation(
    pool: &SqlitePool,
    work_id: &str,
    title: &str,
    summary_html: Option<&str>,
    target_lang: &str,
    engine_key: &str,
) -> Result<Option<WorkTranslation>> {
    let meta_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT block_hash, translated_html FROM ao3_translation_cache \
         WHERE work_id = ? AND chapter_idx = ? AND target_lang = ? AND engine_key = ?",
    )
    .bind(work_id)
    .bind(WORK_META_CHAPTER_IDX)
    .bind(target_lang)
    .bind(engine_key)
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("load work translation cache: {e}")))?;

    let cached: HashMap<String, String> = meta_rows.into_iter().collect();
    let translated_title = cached.get(&title_cache_hash(title)).cloned();

    let translated_summary = summary_html.and_then(|summary| {
        let blocks = html::blocks(summary);
        if blocks.is_empty() {
            return None;
        }
        let mut out = String::with_capacity(summary.len());
        let mut any = false;
        for block in &blocks {
            if !html::has_visible_text(block) {
                out.push_str(block);
                continue;
            }
            let hash = sha256_hex(block.as_bytes());
            let translated = cached.get(&hash)?;
            out.push_str(translated);
            any = true;
        }
        any.then_some(out)
    });

    let chapter_rows: Vec<(i64,)> = sqlx::query_as(
        "SELECT DISTINCT chapter_idx FROM ao3_translation_cache \
         WHERE work_id = ? AND chapter_idx > 0 AND target_lang = ? AND engine_key = ? \
         ORDER BY chapter_idx ASC",
    )
    .bind(work_id)
    .bind(target_lang)
    .bind(engine_key)
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("load translated chapter indices: {e}")))?;

    let translated_chapters: Vec<i64> = chapter_rows.into_iter().map(|(idx,)| idx).collect();

    if translated_title.is_none() && translated_summary.is_none() && translated_chapters.is_empty()
    {
        return Ok(None);
    }

    Ok(Some(WorkTranslation {
        target_lang: target_lang.to_string(),
        title: translated_title,
        summary_html: translated_summary,
        translated_chapters,
    }))
}

/// Translates and caches work metadata (title and description/summary HTML)
/// under `chapter_idx = 0` in `ao3_translation_cache`.
#[allow(clippy::too_many_arguments, reason = "explicit work metadata inputs")]
pub async fn translate_work_metadata(
    pool: &SqlitePool,
    engine: &TranslationEngine,
    prefs: &ResolvedTranslationPrefs,
    work_id: &str,
    title: &str,
    summary_html: Option<&str>,
    source_lang_hint: Option<&str>,
    work_meta: Option<&WorkMetadataContext>,
    force: bool,
) -> Result<(Option<String>, Option<String>)> {
    let engine_key = prefs.engine_key();
    let target_lang = prefs.target.bcp47;
    let nonce: String = format!("{:08x}", rand::rng().random::<u32>());

    let mut cached: HashMap<String, String> = if force {
        HashMap::new()
    } else {
        let existing_rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT block_hash, translated_html FROM ao3_translation_cache \
             WHERE work_id = ? AND chapter_idx = ? AND target_lang = ? AND engine_key = ?",
        )
        .bind(work_id)
        .bind(WORK_META_CHAPTER_IDX)
        .bind(target_lang)
        .bind(&engine_key)
        .fetch_all(pool)
        .await
        .map_err(|e| Ao3Error::Db(format!("query work meta translation cache: {e}")))?;
        existing_rows.into_iter().collect()
    };

    let title_hash = title_cache_hash(title);
    let translated_title = if let Some(hit) = cached.get(&title_hash) {
        Some(hit.clone())
    } else if !title.trim().is_empty() {
        let single = vec![title.to_string()];
        let req = BatchRequest {
            source_hint: source_lang_hint,
            target: prefs.target,
            blocks: &single,
            nonce: &nonce,
            prev_context: None,
            work_meta,
            glossary: &prefs.glossary,
            strict: false,
        };
        let mut res = engine.translate_batch(&req).await?;
        let raw = res.pop().unwrap_or_default();
        let cleaned = html::text_of(&raw).trim().to_string();
        if !cleaned.is_empty() {
            save_cache_entry(
                pool,
                work_id,
                WORK_META_CHAPTER_IDX,
                target_lang,
                &engine_key,
                &title_hash,
                &cleaned,
            )
            .await?;
            cached.insert(title_hash, cleaned.clone());
            Some(cleaned)
        } else {
            None
        }
    } else {
        None
    };

    let translated_summary = if let Some(summary) = summary_html
        && !summary.trim().is_empty()
    {
        let blocks = html::blocks(summary);
        let mut out = String::with_capacity(summary.len());
        let mut any = false;
        for block in &blocks {
            if !html::has_visible_text(block) {
                out.push_str(block);
                continue;
            }
            let hash = sha256_hex(block.as_bytes());
            if let Some(hit) = cached.get(&hash) {
                out.push_str(hit);
                any = true;
                continue;
            }
            let accepted = retry_single_block(
                engine,
                prefs,
                block,
                source_lang_hint,
                &nonce,
                None,
                work_meta,
            )
            .await?;
            save_cache_entry(
                pool,
                work_id,
                WORK_META_CHAPTER_IDX,
                target_lang,
                &engine_key,
                &hash,
                &accepted,
            )
            .await?;
            cached.insert(hash, accepted.clone());
            out.push_str(&accepted);
            any = true;
        }
        any.then_some(out)
    } else {
        None
    };

    Ok((translated_title, translated_summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Ao3Db;

    #[tokio::test]
    async fn work_translation_cache_roundtrip_title_summary_and_chapters() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Ao3Db::open(&dir.path().join("ao3.db"))
            .await
            .expect("open db");
        let pool = db.pool();

        let work_id = "98031131";
        let title = "【和真昴】噩梦里全是兄弟的脸啊！！";
        let summary = "<p>First line</p><p>Second line</p>";
        let target_lang = "en";
        let engine_key = "libretranslate:default";

        let empty = load_cached_work_translation(
            pool,
            work_id,
            title,
            Some(summary),
            target_lang,
            engine_key,
        )
        .await
        .expect("load empty");
        assert!(empty.is_none());

        save_cache_entry(
            pool,
            work_id,
            WORK_META_CHAPTER_IDX,
            target_lang,
            engine_key,
            &title_cache_hash(title),
            "Nightmare full of brothers' faces!!",
        )
        .await
        .expect("save title");

        for block in html::blocks(summary) {
            let hash = sha256_hex(block.as_bytes());
            let translated = block
                .replace("First line", "Line one")
                .replace("Second line", "Line two");
            save_cache_entry(
                pool,
                work_id,
                WORK_META_CHAPTER_IDX,
                target_lang,
                engine_key,
                &hash,
                &translated,
            )
            .await
            .expect("save summary block");
        }

        save_cache_entry(
            pool,
            work_id,
            1,
            target_lang,
            engine_key,
            "ch1hash",
            "<p>Ch 1</p>",
        )
        .await
        .expect("save chapter block");

        let loaded = load_cached_work_translation(
            pool,
            work_id,
            title,
            Some(summary),
            target_lang,
            engine_key,
        )
        .await
        .expect("load cached")
        .expect("should exist");

        assert_eq!(loaded.target_lang, target_lang);
        assert_eq!(
            loaded.title.as_deref(),
            Some("Nightmare full of brothers' faces!!")
        );
        assert_eq!(
            loaded.summary_html.as_deref(),
            Some("<p>Line one</p><p>Line two</p>")
        );
        assert_eq!(loaded.translated_chapters, vec![1]);
    }
}
