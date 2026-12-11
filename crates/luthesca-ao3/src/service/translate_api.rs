//! Translation preferences and job control facade on `Ao3Service`.

use tokio::sync::broadcast;

use crate::error::{Ao3Error, Result};
use crate::translate::jobs::{TranslationProgress, load_cached_chapter_translation};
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
