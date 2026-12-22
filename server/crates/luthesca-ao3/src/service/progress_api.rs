//! AO3 reading progress persistence and continue-reading listing.

use crate::error::{Ao3Error, Result};
use crate::time::now_secs;

use super::{Ao3Service, ContinueReadingItem, ReadingProgress};

impl Ao3Service {
    /// Saves reading progress for `(account_id, work_id)`.
    pub async fn save_progress(
        &self,
        account_id: i64,
        work_id: &str,
        chapter_idx: i64,
        block_idx: i64,
        char_offset: i64,
        pct: f64,
    ) -> Result<ReadingProgress> {
        let updated_at = now_secs();
        let clamped_pct = pct.clamp(0.0, 100.0);
        sqlx::query(
            "INSERT OR REPLACE INTO ao3_progress \
             (account_id, work_id, chapter_idx, block_idx, char_offset, pct, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(account_id)
        .bind(work_id)
        .bind(chapter_idx.max(1))
        .bind(block_idx.max(0))
        .bind(char_offset.max(0))
        .bind(clamped_pct)
        .bind(updated_at)
        .execute(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("save ao3_progress: {e}")))?;

        Ok(ReadingProgress {
            account_id,
            work_id: work_id.to_string(),
            chapter_idx: chapter_idx.max(1),
            block_idx: block_idx.max(0),
            char_offset: char_offset.max(0),
            pct: clamped_pct,
            updated_at,
        })
    }

    /// Returns recently read works for `account_id`.
    pub async fn continue_reading(
        &self,
        account_id: i64,
        limit: i64,
    ) -> Result<Vec<ContinueReadingItem>> {
        #[allow(
            clippy::type_complexity,
            reason = "SQLite join tuple for continue_reading"
        )]
        let rows: Vec<(String, i64, i64, i64, f64, i64, String, String, i64)> = sqlx::query_as(
            "SELECT p.work_id, p.chapter_idx, p.block_idx, p.char_offset, p.pct, p.updated_at, \
                    w.title, w.authors_json, w.chapter_count \
             FROM ao3_progress p \
             JOIN ao3_works w ON w.work_id = p.work_id \
             WHERE p.account_id = ? \
             ORDER BY p.updated_at DESC LIMIT ?",
        )
        .bind(account_id)
        .bind(limit.clamp(1, 100))
        .fetch_all(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("continue_reading: {e}")))?;

        Ok(rows
            .into_iter()
            .map(
                |(
                    work_id,
                    chapter_idx,
                    block_idx,
                    char_offset,
                    pct,
                    updated_at,
                    title,
                    authors_json,
                    chapter_count,
                )| ContinueReadingItem {
                    progress: ReadingProgress {
                        account_id,
                        work_id,
                        chapter_idx,
                        block_idx,
                        char_offset,
                        pct,
                        updated_at,
                    },
                    title,
                    authors: serde_json::from_str(&authors_json).unwrap_or_default(),
                    chapter_count: usize::try_from(chapter_count).unwrap_or(1),
                },
            )
            .collect())
    }

    pub(super) async fn verify_restricted_access(
        &self,
        account_id: Option<i64>,
        work_id: &str,
    ) -> Result<()> {
        let Some(aid) = account_id else {
            return Err(Ao3Error::RestrictedWork);
        };
        let verified: Option<i64> = sqlx::query_scalar(
            "SELECT verified_at FROM ao3_restricted_access WHERE account_id = ? AND work_id = ?",
        )
        .bind(aid)
        .bind(work_id)
        .fetch_optional(self.db.pool())
        .await
        .map_err(|e| Ao3Error::Db(format!("check restricted_access: {e}")))?;
        if verified.is_some() {
            return Ok(());
        }
        let sess_arc = self.get_or_load_session(aid).await?;
        let mut sess = sess_arc.lock().await;
        if sess.ensure_active().await?.is_usable() {
            Ok(())
        } else {
            Err(Ao3Error::RestrictedWork)
        }
    }
}
