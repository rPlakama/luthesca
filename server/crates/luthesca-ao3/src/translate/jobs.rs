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

use super::audit::record_translation_audit;
use super::engine::{BatchRequest, TranslationEngine};
use super::html;
use super::prefs::ResolvedTranslationPrefs;
use super::presets::EngineFamily;
use super::prompt::{self, WorkMetadataContext};
use super::work_meta::save_cache_entry;
pub use super::work_meta::{
    WorkTranslation, load_cached_work_translation, translate_work_metadata,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationJobState {
    Running,
    Done,
    Cancelled,
    Failed,
}

/// Requested scope for a work translation background task.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslateScope {
    #[default]
    FirstChapter,
    FullWork,
    Remaining,
    RetranslateAll,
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

struct ActiveJob {
    cancel: Arc<AtomicBool>,
    abort_handle: Option<tokio::task::AbortHandle>,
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
            if let Some(handle) = job.abort_handle.take() {
                handle.abort();
            }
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
    /// Optionally translates work metadata (`work_meta_source: Some((title, summary))`)
    /// first inside the same background task so HTTP requests never block.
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
        self.spawn_job(
            pool,
            account_id,
            work_id,
            None,
            vec![(chapter_idx, source_html)],
            source_lang_hint,
            work_meta,
            prefs,
            allow_remote,
            false,
        )
    }

    /// Starts a non-blocking background job that translates work metadata
    /// (title + summary) and one or more chapters in sequence.
    #[allow(clippy::too_many_arguments, reason = "explicit work job inputs")]
    pub fn start_work_job(
        &self,
        pool: SqlitePool,
        account_id: i64,
        work_id: String,
        title: String,
        summary_html: Option<String>,
        chapters: Vec<(i64, String)>,
        source_lang_hint: Option<String>,
        work_meta: Option<WorkMetadataContext>,
        prefs: ResolvedTranslationPrefs,
        allow_remote: bool,
        force: bool,
    ) -> Result<TranslationProgress> {
        self.spawn_job(
            pool,
            account_id,
            work_id,
            Some((title, summary_html)),
            chapters,
            source_lang_hint,
            work_meta,
            prefs,
            allow_remote,
            force,
        )
    }

    #[allow(clippy::too_many_arguments, reason = "unified background job runner")]
    fn spawn_job(
        &self,
        pool: SqlitePool,
        account_id: i64,
        work_id: String,
        meta_to_translate: Option<(String, Option<String>)>,
        chapters: Vec<(i64, String)>,
        source_lang_hint: Option<String>,
        work_meta: Option<WorkMetadataContext>,
        prefs: ResolvedTranslationPrefs,
        allow_remote: bool,
        force: bool,
    ) -> Result<TranslationProgress> {
        let mut chapter_blocks: Vec<(i64, Vec<String>)> = Vec::with_capacity(chapters.len());
        let mut total_blocks = 0usize;
        for (ch_idx, ch_html) in chapters {
            if ch_html.chars().count() > consts::TRANSLATION_MAX_CHAPTER_CHARS {
                return Err(Ao3Error::Validation(format!(
                    "chapter {ch_idx} exceeds maximum translation size ({} chars)",
                    consts::TRANSLATION_MAX_CHAPTER_CHARS
                )));
            }
            let blocks = html::blocks(&ch_html);
            total_blocks += blocks.len();
            chapter_blocks.push((ch_idx, blocks));
        }

        let engine = TranslationEngine::from_prefs(&prefs, allow_remote)?;
        let first_chapter_idx = chapter_blocks.first().map(|(idx, _)| *idx).unwrap_or(1);
        let chapter_count = chapter_blocks.len();
        let action_name = if meta_to_translate.is_some() {
            "translate_work"
        } else {
            "translate_chapter"
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let initial = TranslationProgress {
            account_id,
            work_id: work_id.clone(),
            chapter_idx: first_chapter_idx,
            target_lang: prefs.target.bcp47.to_string(),
            state: TranslationJobState::Running,
            done_blocks: 0,
            total_blocks,
            error: None,
            updated_at: now_secs(),
        };

        {
            let mut jobs = self.jobs.lock();
            if let Some(prev) = jobs.get_mut(&account_id) {
                prev.cancel.store(true, Ordering::SeqCst);
                if let Some(handle) = prev.abort_handle.take() {
                    handle.abort();
                }
            }
            jobs.insert(
                account_id,
                ActiveJob {
                    cancel: Arc::clone(&cancel),
                    abort_handle: None,
                    progress: initial.clone(),
                },
            );
        }
        let _ = self.tx.send(initial.clone());

        let jobs_ref = Arc::clone(&self.jobs);
        let tx = self.tx.clone();
        let cancel_for_store = Arc::clone(&cancel);
        let join = tokio::spawn(async move {
            let outcome: Result<()> = async {
                if let Some((ref title, ref summary)) = meta_to_translate {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(Ao3Error::TranslationCancelled);
                    }
                    translate_work_metadata(
                        &pool,
                        &engine,
                        &prefs,
                        &work_id,
                        title,
                        summary.as_deref(),
                        source_lang_hint.as_deref(),
                        work_meta.as_ref(),
                        force,
                    )
                    .await?;
                }
                let mut completed_before = 0usize;
                for (ch_idx, raw_blocks) in &chapter_blocks {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(Ao3Error::TranslationCancelled);
                    }
                    {
                        let mut map = jobs_ref.lock();
                        if let Some(job) = map.get_mut(&account_id) {
                            job.progress.chapter_idx = *ch_idx;
                            job.progress.updated_at = now_secs();
                            let _ = tx.send(job.progress.clone());
                        }
                    }
                    if !raw_blocks.is_empty() {
                        run_chapter_translation(
                            &pool,
                            &engine,
                            &prefs,
                            &work_id,
                            *ch_idx,
                            raw_blocks,
                            source_lang_hint.as_deref(),
                            work_meta.as_ref(),
                            force,
                            &cancel,
                            |done| {
                                let mut map = jobs_ref.lock();
                                if let Some(job) = map.get_mut(&account_id) {
                                    job.progress.chapter_idx = *ch_idx;
                                    job.progress.done_blocks = completed_before + done;
                                    job.progress.updated_at = now_secs();
                                    let _ = tx.send(job.progress.clone());
                                }
                            },
                        )
                        .await?;
                        completed_before += raw_blocks.len();
                    }
                }
                Ok(())
            }
            .await;

            let scope_summary = if chapter_count > 1 {
                format!("{chapter_count} chapters")
            } else {
                format!("Ch. {first_chapter_idx}")
            };
            let (audit_status, audit_detail) = match &outcome {
                Ok(()) => (
                    "done",
                    format!(
                        "{} · {} ({} blocks)",
                        prefs.target.bcp47, scope_summary, total_blocks
                    ),
                ),
                Err(Ao3Error::TranslationCancelled) => (
                    "cancelled",
                    format!("{} · {} cancelled", prefs.target.bcp47, scope_summary),
                ),
                Err(err) => ("failed", err.to_string()),
            };
            record_translation_audit(
                &pool,
                account_id,
                action_name,
                &work_id,
                audit_status,
                &audit_detail,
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
        {
            let mut map = self.jobs.lock();
            if let Some(job) = map.get_mut(&account_id)
                && Arc::ptr_eq(&job.cancel, &cancel_for_store)
            {
                if job.cancel.load(Ordering::SeqCst) {
                    join.abort();
                } else {
                    job.abort_handle = Some(join.abort_handle());
                }
            }
        }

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
    force: bool,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(usize),
{
    let engine_key = prefs.engine_key();
    let target_lang = prefs.target.bcp47;
    let nonce: String = format!("{:08x}", rand::rng().random::<u32>());

    // Load already-cached block hashes unless force-retranslating.
    let existing: std::collections::HashSet<String> = if force {
        std::collections::HashSet::new()
    } else {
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
        existing_rows.into_iter().map(|(h,)| h).collect()
    };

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

pub(super) async fn retry_single_block(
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
