//! Translation preferences and job control facade on `Ao3Service`.

use tokio::sync::broadcast;

use crate::error::{Ao3Error, Result};
use crate::translate::engine::TranslationEngine;
use crate::translate::jobs::{
    TranslationProgress, WorkTranslation, load_cached_chapter_translation,
    load_cached_work_translation, translate_work_metadata,
};
use crate::translate::prefs::{
    TranslationPrefsUpdate, TranslationPrefsView, load_prefs_view, resolve_prefs, save_prefs,
};
use crate::translate::prompt::WorkMetadataContext;

use super::Ao3Service;

impl Ao3Service {
    pub async fn get_translation_prefs(&self, account_id: i64) -> Result<TranslationPrefsView> {
        load_prefs_view(self.db.pool(), account_id).await
    }

    pub async fn save_translation_prefs(
        &self,
        account_id: i64,
        update: &TranslationPrefsUpdate,
    ) -> Result<TranslationPrefsView> {
        let cfg = self.config();
        save_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            update,
            cfg.translation_allow_remote,
        )
        .await
    }

    /// Starts a cancellable background translation job for one cached chapter.
    pub async fn start_translation(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_idx: usize,
    ) -> Result<TranslationProgress> {
        let cfg = self.ensure_enabled()?;
        if !cfg.translation_enabled {
            return Err(Ao3Error::TranslationDisabled);
        }
        let work = self.get_work(Some(account_id), work_id, false).await?;
        let chapter = work
            .chapters
            .iter()
            .find(|c| c.index == chapter_idx)
            .ok_or_else(|| {
                Ao3Error::NotFound(format!("chapter {chapter_idx} of work {work_id}"))
            })?;

        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;

        let work_meta = WorkMetadataContext {
            title: work.title.clone(),
            fandoms: work.fandoms.clone(),
            characters: work.characters.clone(),
            relationships: work.relationships.clone(),
        };

        self.translation.start_chapter_job(
            self.db.pool().clone(),
            account_id,
            work.ao3_id.clone(),
            i64::try_from(chapter_idx).unwrap_or(1),
            chapter.body_html.clone(),
            work.language.clone(),
            Some(work_meta),
            prefs,
            cfg.translation_allow_remote,
        )
    }

    /// Loads cached translated HTML for a chapter using `account_id`'s current prefs.
    pub async fn get_cached_translation(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_idx: usize,
    ) -> Result<Option<String>> {
        let cfg = self.config();
        let chapter = self
            .get_chapter(Some(account_id), work_id, chapter_idx)
            .await?;
        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;
        load_cached_chapter_translation(
            self.db.pool(),
            work_id,
            i64::try_from(chapter_idx).unwrap_or(1),
            &chapter.body_html,
            prefs.target.bcp47,
            &prefs.engine_key(),
        )
        .await
    }

    /// Loads cached work metadata translation (title + summary) and translated
    /// chapter indices for `account_id`'s current prefs.
    pub async fn get_cached_work_translation(
        &self,
        account_id: i64,
        work_id: &str,
        title: &str,
        summary_html: Option<&str>,
    ) -> Result<Option<WorkTranslation>> {
        let cfg = self.config();
        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;
        load_cached_work_translation(
            self.db.pool(),
            work_id,
            title,
            summary_html,
            prefs.target.bcp47,
            &prefs.engine_key(),
        )
        .await
    }

    /// Translates work metadata (title + summary/description) immediately and
    /// optionally starts a background translation job for `chapter_idx` (defaults
    /// to chapter 1).
    pub async fn translate_work(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_idx: Option<usize>,
    ) -> Result<(WorkTranslation, Option<TranslationProgress>)> {
        let cfg = self.ensure_enabled()?;
        if !cfg.translation_enabled {
            return Err(Ao3Error::TranslationDisabled);
        }
        let work = self.get_work(Some(account_id), work_id, false).await?;
        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;
        let engine = TranslationEngine::from_prefs(&prefs, cfg.translation_allow_remote)?;

        let work_meta = WorkMetadataContext {
            title: work.title.clone(),
            fandoms: work.fandoms.clone(),
            characters: work.characters.clone(),
            relationships: work.relationships.clone(),
        };

        let (translated_title, translated_summary) = translate_work_metadata(
            self.db.pool(),
            &engine,
            &prefs,
            &work.ao3_id,
            &work.title,
            work.summary.as_deref(),
            work.language.as_deref(),
            Some(&work_meta),
        )
        .await?;

        let target_chapter = chapter_idx.unwrap_or(1).max(1);
        let progress = if let Some(chapter) = work
            .chapters
            .iter()
            .find(|c| c.index == target_chapter)
            .or_else(|| work.chapters.first())
        {
            Some(self.translation.start_chapter_job(
                self.db.pool().clone(),
                account_id,
                work.ao3_id.clone(),
                i64::try_from(chapter.index).unwrap_or(1),
                chapter.body_html.clone(),
                work.language.clone(),
                Some(work_meta),
                prefs.clone(),
                cfg.translation_allow_remote,
            )?)
        } else {
            None
        };

        let cached = load_cached_work_translation(
            self.db.pool(),
            &work.ao3_id,
            &work.title,
            work.summary.as_deref(),
            prefs.target.bcp47,
            &prefs.engine_key(),
        )
        .await?
        .unwrap_or(WorkTranslation {
            target_lang: prefs.target.bcp47.to_string(),
            title: translated_title,
            summary_html: translated_summary,
            translated_chapters: Vec::new(),
        });

        Ok((cached, progress))
    }

    /// Loads cached translated HTML and target language for an arbitrary
    /// `(cache_work_id, chapter_idx)` (used by both AO3 and local library works).
    pub async fn get_cached_raw_chapter_translation(
        &self,
        account_id: i64,
        cache_work_id: &str,
        chapter_idx: usize,
        body_html: &str,
    ) -> Result<Option<(String, String)>> {
        let cfg = self.config();
        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;
        let html = load_cached_chapter_translation(
            self.db.pool(),
            cache_work_id,
            i64::try_from(chapter_idx).unwrap_or(1),
            body_html,
            prefs.target.bcp47,
            &prefs.engine_key(),
        )
        .await?;
        Ok(html.map(|h| (h, prefs.target.bcp47.to_string())))
    }

    /// Starts a cancellable background translation job for an arbitrary chapter
    /// HTML payload (used by local library works).
    #[allow(clippy::too_many_arguments, reason = "explicit raw chapter inputs")]
    pub async fn start_raw_chapter_translation(
        &self,
        account_id: i64,
        cache_work_id: &str,
        title: &str,
        language: Option<&str>,
        chapter_idx: usize,
        body_html: String,
    ) -> Result<TranslationProgress> {
        let cfg = self.config();
        if !cfg.translation_enabled {
            return Err(Ao3Error::TranslationDisabled);
        }
        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;
        let work_meta = WorkMetadataContext {
            title: title.to_string(),
            fandoms: Vec::new(),
            characters: Vec::new(),
            relationships: Vec::new(),
        };
        self.translation.start_chapter_job(
            self.db.pool().clone(),
            account_id,
            cache_work_id.to_string(),
            i64::try_from(chapter_idx).unwrap_or(1),
            body_html,
            language.map(str::to_string),
            Some(work_meta),
            prefs,
            cfg.translation_allow_remote,
        )
    }

    /// Translates metadata (title + summary) and optionally starts a chapter
    /// translation job for an arbitrary local or external work.
    #[allow(clippy::too_many_arguments, reason = "explicit raw work inputs")]
    pub async fn translate_raw_work(
        &self,
        account_id: i64,
        cache_work_id: &str,
        title: &str,
        summary_html: Option<&str>,
        language: Option<&str>,
        chapter_idx: Option<usize>,
        chapter_html: Option<String>,
    ) -> Result<(WorkTranslation, Option<TranslationProgress>)> {
        let cfg = self.config();
        if !cfg.translation_enabled {
            return Err(Ao3Error::TranslationDisabled);
        }
        let prefs = resolve_prefs(
            self.db.pool(),
            self.cipher.as_ref(),
            account_id,
            cfg.default_translation.as_ref(),
        )
        .await?;
        let engine = TranslationEngine::from_prefs(&prefs, cfg.translation_allow_remote)?;
        let work_meta = WorkMetadataContext {
            title: title.to_string(),
            fandoms: Vec::new(),
            characters: Vec::new(),
            relationships: Vec::new(),
        };

        let (translated_title, translated_summary) = translate_work_metadata(
            self.db.pool(),
            &engine,
            &prefs,
            cache_work_id,
            title,
            summary_html,
            language,
            Some(&work_meta),
        )
        .await?;

        let progress = if let Some(html) = chapter_html {
            let idx = chapter_idx.unwrap_or(1).max(1);
            Some(self.translation.start_chapter_job(
                self.db.pool().clone(),
                account_id,
                cache_work_id.to_string(),
                i64::try_from(idx).unwrap_or(1),
                html,
                language.map(str::to_string),
                Some(work_meta),
                prefs.clone(),
                cfg.translation_allow_remote,
            )?)
        } else {
            None
        };

        let cached = load_cached_work_translation(
            self.db.pool(),
            cache_work_id,
            title,
            summary_html,
            prefs.target.bcp47,
            &prefs.engine_key(),
        )
        .await?
        .unwrap_or(WorkTranslation {
            target_lang: prefs.target.bcp47.to_string(),
            title: translated_title,
            summary_html: translated_summary,
            translated_chapters: Vec::new(),
        });

        Ok((cached, progress))
    }

    pub fn cancel_translation(&self, account_id: i64) -> bool {
        self.translation.cancel(account_id)
    }

    pub fn translation_status(&self, account_id: i64) -> Option<TranslationProgress> {
        self.translation.status(account_id)
    }

    pub fn subscribe_translation_progress(&self) -> broadcast::Receiver<TranslationProgress> {
        self.translation.subscribe()
    }
}
