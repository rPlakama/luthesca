//! Cancellable single-job-per-account translation runner with progress events
//! and SQLite block caching (`ao3_translation_cache`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::broadcast;

use crate::consts;
use crate::crypto::sha256_hex;
use crate::error::{Ao3Error, Result};
use crate::parser::html::sanitize_userstuff_html;
use crate::time::now_secs;

use super::engine::{BatchRequest, TranslationEngine};
use super::html;
use super::prefs::ResolvedTranslationPrefs;
use super::presets::EngineFamily;
use super::prompt::{self, WorkMetadataContext};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationJobState {
    Running,
    Done,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationProgress {
    pub account_id: i64,
    pub work_id: String,
    pub chapter_idx: i64,
    pub target_lang: String,
    pub state: TranslationJobState,
    pub done_blocks: usize,
    pub total_blocks: usize,
    pub error: Option<String>,
    pub updated_at: i64,
}

/// Cached translation summary for an AO3 work (title, description/summary,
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

struct ActiveJob {
    cancel: Arc<AtomicBool>,
    progress: TranslationProgress,
}

/// Manages at most one active translation job per `account_id`.
pub struct TranslationRunner {
    jobs: Arc<Mutex<HashMap<i64, ActiveJob>>>,
    tx: broadcast::Sender<TranslationProgress>,
}

impl Default for TranslationRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl TranslationRunner {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(128);
        Self {
            jobs: Arc::new(Mutex::new(HashMap::new())),
            tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TranslationProgress> {
        self.tx.subscribe()
    }

    pub fn status(&self, account_id: i64) -> Option<TranslationProgress> {
        self.jobs
            .lock()
            .get(&account_id)
            .map(|j| j.progress.clone())
    }

    pub fn cancel(&self, account_id: i64) -> bool {
        let mut jobs = self.jobs.lock();
        if let Some(job) = jobs.get_mut(&account_id) {
            job.cancel.store(true, Ordering::SeqCst);
            if job.progress.state == TranslationJobState::Running {
                job.progress.state = TranslationJobState::Cancelled;
                job.progress.updated_at = now_secs();
                let _ = self.tx.send(job.progress.clone());
            }
            return true;
        }
        false
    }

    /// Starts a background translation job for `(account_id, work_id, chapter_idx)`.
    /// Cancels any existing job for `account_id`.
    #[allow(clippy::too_many_arguments, reason = "explicit job inputs")]
    pub fn start_chapter_job(
        &self,
        pool: SqlitePool,
        account_id: i64,
        work_id: String,
        chapter_idx: i64,
        source_html: String,
        source_lang_hint: Option<String>,
        work_meta: Option<WorkMetadataContext>,
        prefs: ResolvedTranslationPrefs,
        allow_remote: bool,
    ) -> Result<TranslationProgress> {
        if source_html.chars().count() > consts::TRANSLATION_MAX_CHAPTER_CHARS {
            return Err(Ao3Error::Validation(format!(
                "chapter exceeds maximum translation size ({} chars)",
                consts::TRANSLATION_MAX_CHAPTER_CHARS
            )));
        }
        let engine = TranslationEngine::from_prefs(&prefs, allow_remote)?;
        let raw_blocks = html::blocks(&source_html);
        let total_blocks = raw_blocks.len();

        let cancel = Arc::new(AtomicBool::new(false));
        let initial = TranslationProgress {
            account_id,
            work_id: work_id.clone(),
            chapter_idx,
            target_lang: prefs.target.bcp47.to_string(),
            state: TranslationJobState::Running,
            done_blocks: 0,
            total_blocks,
            error: None,
            updated_at: now_secs(),
        };

        {
            let mut jobs = self.jobs.lock();
            if let Some(prev) = jobs.get(&account_id) {
                prev.cancel.store(true, Ordering::SeqCst);
            }
            jobs.insert(
                account_id,
                ActiveJob {
                    cancel: Arc::clone(&cancel),
                    progress: initial.clone(),
                },
            );
        }
        let _ = self.tx.send(initial.clone());

        let jobs_ref = Arc::clone(&self.jobs);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let outcome = run_chapter_translation(
                &pool,
                &engine,
                &prefs,
                &work_id,
                chapter_idx,
                &raw_blocks,
                source_lang_hint.as_deref(),
                work_meta.as_ref(),
                &cancel,
                |done| {
                    let mut map = jobs_ref.lock();
                    if let Some(job) = map.get_mut(&account_id) {
                        job.progress.done_blocks = done;
                        job.progress.updated_at = now_secs();
                        let _ = tx.send(job.progress.clone());
                    }
                },
            )
            .await;

            let mut map = jobs_ref.lock();
            if let Some(job) = map.get_mut(&account_id) {
                match outcome {
                    Ok(()) => {
                        job.progress.state = TranslationJobState::Done;
                        job.progress.done_blocks = job.progress.total_blocks;
                    }
                    Err(Ao3Error::TranslationCancelled) => {
                        job.progress.state = TranslationJobState::Cancelled;
                    }
                    Err(err) => {
                        job.progress.state = TranslationJobState::Failed;
                        job.progress.error = Some(err.to_string());
                    }
                }
                job.progress.updated_at = now_secs();
                let _ = tx.send(job.progress.clone());
            }
        });

        Ok(initial)
    }
}

/// Loads cached translated HTML for a chapter by reassembling its blocks.
/// Returns `Ok(Some(html))` only if every visible block is cached.
pub async fn load_cached_chapter_translation(
    pool: &SqlitePool,
    work_id: &str,
    chapter_idx: i64,
    source_html: &str,
    target_lang: &str,
    engine_key: &str,
) -> Result<Option<String>> {
    let raw_blocks = html::blocks(source_html);
    if raw_blocks.is_empty() {
        return Ok(None);
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT block_hash, translated_html FROM ao3_translation_cache \
         WHERE work_id = ? AND chapter_idx = ? AND target_lang = ? AND engine_key = ?",
    )
    .bind(work_id)
    .bind(chapter_idx)
    .bind(target_lang)
    .bind(engine_key)
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("load translation cache: {e}")))?;

    let cached: HashMap<String, String> = rows.into_iter().collect();
    let mut out = String::with_capacity(source_html.len());
    let mut any_translated = false;
    for block in &raw_blocks {
        if !html::has_visible_text(block) {
            out.push_str(block);
            continue;
        }
        let hash = sha256_hex(block.as_bytes());
        let Some(translated) = cached.get(&hash) else {
            return Ok(None);
        };
        out.push_str(translated);
        any_translated = true;
    }
    Ok(any_translated.then_some(out))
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
) -> Result<(Option<String>, Option<String>)> {
    let engine_key = prefs.engine_key();
    let target_lang = prefs.target.bcp47;
    let nonce: String = format!("{:08x}", rand::rng().random::<u32>());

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
    let mut cached: HashMap<String, String> = existing_rows.into_iter().collect();

    // 1. Translate work title (plain text) if not already cached.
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

    // 2. Translate work description / summary HTML blocks if present.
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

async fn save_cache_entry(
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

#[allow(
    clippy::too_many_arguments,
    reason = "explicit translation runner arguments"
)]
async fn run_chapter_translation<F>(
    pool: &SqlitePool,
    engine: &TranslationEngine,
    prefs: &ResolvedTranslationPrefs,
    work_id: &str,
    chapter_idx: i64,
    raw_blocks: &[String],
    source_lang_hint: Option<&str>,
    work_meta: Option<&WorkMetadataContext>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(usize),
{
    let engine_key = prefs.engine_key();
    let target_lang = prefs.target.bcp47;
    let nonce: String = format!("{:08x}", rand::rng().random::<u32>());

    // Load already-cached block hashes so we skip work already done.
    let existing_rows: Vec<(String,)> = sqlx::query_as(
        "SELECT block_hash FROM ao3_translation_cache \
         WHERE work_id = ? AND chapter_idx = ? AND target_lang = ? AND engine_key = ?",
    )
    .bind(work_id)
    .bind(chapter_idx)
    .bind(target_lang)
    .bind(&engine_key)
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("query translation cache: {e}")))?;
    let existing: std::collections::HashSet<String> =
        existing_rows.into_iter().map(|(h,)| h).collect();

    let mut todo_indices = Vec::new();
    let mut done_count = 0usize;
    for (idx, block) in raw_blocks.iter().enumerate() {
        if !html::has_visible_text(block) {
            done_count += 1;
            continue;
        }
        let hash = sha256_hex(block.as_bytes());
        if existing.contains(&hash) {
            done_count += 1;
        } else {
            todo_indices.push(idx);
        }
    }
    on_progress(done_count);

    let todo_blocks: Vec<String> = todo_indices
        .iter()
        .map(|&i| raw_blocks[i].clone())
        .collect();
    let groups = match engine.family() {
        EngineFamily::Local => prompt::single_batches(todo_blocks.len()),
        EngineFamily::Inference => {
            prompt::batches(&todo_blocks, engine.family().default_chunk_chars())
        }
    };

    for group in groups {
        if cancel.load(Ordering::SeqCst) {
            return Err(Ao3Error::TranslationCancelled);
        }
        let batch_blocks: Vec<String> = group.iter().map(|&pos| todo_blocks[pos].clone()).collect();
        let first_global_idx = todo_indices[group[0]];
        let prev_context = first_global_idx
            .checked_sub(1)
            .and_then(|prev_idx| prompt::tail_context_sentences(&raw_blocks[prev_idx]));

        let req = BatchRequest {
            source_hint: source_lang_hint,
            target: prefs.target,
            blocks: &batch_blocks,
            nonce: &nonce,
            prev_context: prev_context.as_deref(),
            work_meta,
            glossary: &prefs.glossary,
            strict: false,
        };

        let batch_results = match engine.translate_batch(&req).await {
            Ok(out) => Some(out),
            Err(Ao3Error::TranslationRefused(msg)) => {
                return Err(Ao3Error::TranslationRefused(msg));
            }
            Err(Ao3Error::TranslationMalformed(_)) => None,
            Err(err) => return Err(err),
        };

        for (local_i, &todo_pos) in group.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Err(Ao3Error::TranslationCancelled);
            }
            let src = &todo_blocks[todo_pos];
            let candidate = batch_results.as_ref().and_then(|v| v.get(local_i)).cloned();
            let accepted = match candidate {
                Some(ref out) if html::accept_translation(src, out).is_ok() => {
                    sanitize_userstuff_html(out)
                }
                _ => {
                    let prev_ctx = todo_indices[todo_pos]
                        .checked_sub(1)
                        .and_then(|p| prompt::tail_context_sentences(&raw_blocks[p]));
                    retry_single_block(
                        engine,
                        prefs,
                        src,
                        source_lang_hint,
                        &nonce,
                        prev_ctx.as_deref(),
                        work_meta,
                    )
                    .await?
                }
            };

            let hash = sha256_hex(src.as_bytes());
            save_cache_entry(
                pool,
                work_id,
                chapter_idx,
                target_lang,
                &engine_key,
                &hash,
                &accepted,
            )
            .await?;

            done_count += 1;
            on_progress(done_count);
        }
    }
    Ok(())
}

async fn retry_single_block(
    engine: &TranslationEngine,
    prefs: &ResolvedTranslationPrefs,
    source_html: &str,
    source_lang_hint: Option<&str>,
    nonce: &str,
    prev_context: Option<&str>,
    work_meta: Option<&WorkMetadataContext>,
) -> Result<String> {
    let single = vec![source_html.to_string()];
    for attempt in 0..consts::TRANSLATION_SEGMENT_MAX_TRIES {
        let strict = attempt > 0;
        let req = BatchRequest {
            source_hint: source_lang_hint,
            target: prefs.target,
            blocks: &single,
            nonce,
            prev_context,
            work_meta,
            glossary: &prefs.glossary,
            strict,
        };
        match engine.translate_batch(&req).await {
            Ok(mut res) if !res.is_empty() => {
                let candidate = res.remove(0);
                if html::accept_translation(source_html, &candidate).is_ok() {
                    return Ok(sanitize_userstuff_html(&candidate));
                }
                if attempt + 1 == consts::TRANSLATION_SEGMENT_MAX_TRIES {
                    // Final fallback: wrap plain translated text safely.
                    let plain = html::text_of(&candidate);
                    if !plain.trim().is_empty() {
                        return Ok(sanitize_userstuff_html(&html::plain_fallback(
                            source_html,
                            &plain,
                        )));
                    }
                }
            }
            Err(Ao3Error::TranslationRefused(msg)) => {
                return Err(Ao3Error::TranslationRefused(msg));
            }
            Err(err) if attempt + 1 == consts::TRANSLATION_SEGMENT_MAX_TRIES => return Err(err),
            _ => {}
        }
    }
    Err(Ao3Error::TranslationMalformed(
        "block failed validation after retries".into(),
    ))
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
        let target_lang = "pt-BR";
        let engine_key = "nllb:default";

        // Empty cache returns None.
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

        // Seed title + summary blocks (chapter_idx = 0) and chapter 1 block.
        save_cache_entry(
            pool,
            work_id,
            WORK_META_CHAPTER_IDX,
            target_lang,
            engine_key,
            &title_cache_hash(title),
            "Pesadelo cheio do rosto dos irmãos!!",
        )
        .await
        .expect("save title");

        for block in html::blocks(summary) {
            let hash = sha256_hex(block.as_bytes());
            let translated = block
                .replace("First line", "Primeira linha")
                .replace("Second line", "Segunda linha");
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
            "<p>Cap 1</p>",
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
            Some("Pesadelo cheio do rosto dos irmãos!!")
        );
        assert_eq!(
            loaded.summary_html.as_deref(),
            Some("<p>Primeira linha</p><p>Segunda linha</p>")
        );
        assert_eq!(loaded.translated_chapters, vec![1]);
    }
}
