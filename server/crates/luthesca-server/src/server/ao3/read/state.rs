//! Cached AO3 work progress/user-state loaders used by `GET /api/v1/ao3/works/{id}`.
//!
//! Split out of `read.rs` to keep every file below the 800-LOC modularity cap.

use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Default, Serialize)]
pub(super) struct WorkUserState {
    kudosed: bool,
    subscribed: bool,
    marked_for_later: bool,
    bookmark_id: Option<i64>,
    bookmark: Option<Value>,
}

pub(super) async fn load_work_progress(
    pool: &sqlx::SqlitePool,
    account_id: i64,
    work_id: &str,
) -> Option<luthesca_ao3::ReadingProgress> {
    let row: Option<(i64, i64, i64, f64, i64)> = match sqlx::query_as(
        "SELECT chapter_idx, block_idx, char_offset, pct, updated_at \
         FROM ao3_progress WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    {
        Ok(row) => row,
        Err(error) => {
            tracing::warn!(%error, account_id, work_id, "failed to load AO3 work progress");
            None
        }
    };

    row.map(|(chapter_idx, block_idx, char_offset, pct, updated_at)| {
        luthesca_ao3::ReadingProgress {
            account_id,
            work_id: work_id.to_owned(),
            chapter_idx,
            block_idx,
            char_offset,
            pct,
            updated_at,
        }
    })
}

pub(super) async fn load_work_user_state(
    pool: &sqlx::SqlitePool,
    account_id: i64,
    work_id: &str,
) -> WorkUserState {
    let kudosed: bool = match sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM ao3_kudos_sent WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    {
        Ok(row) => row.is_some(),
        Err(error) => {
            tracing::warn!(%error, account_id, work_id, "failed to load AO3 kudos state");
            false
        }
    };

    let subscribed: bool = match sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM ao3_subscriptions WHERE account_id = ? AND target_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    {
        Ok(row) => row.is_some(),
        Err(error) => {
            tracing::warn!(%error, account_id, work_id, "failed to load AO3 subscription state");
            false
        }
    };

    let marked_for_later: bool = match sqlx::query_scalar::<_, i64>(
        "SELECT marked_for_later FROM ao3_reading_flags WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    {
        Ok(row) => row.is_some_and(|value| value != 0),
        Err(error) => {
            tracing::warn!(%error, account_id, work_id, "failed to load AO3 reading flag");
            false
        }
    };

    let bm_row: Option<(Option<i64>, String, String, i64, i64)> = match sqlx::query_as(
        "SELECT bookmark_id, notes, tags, is_private, is_rec \
         FROM ao3_bookmarks_local WHERE account_id = ? AND work_id = ?",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_optional(pool)
    .await
    {
        Ok(row) => row,
        Err(error) => {
            tracing::warn!(%error, account_id, work_id, "failed to load AO3 bookmark state");
            None
        }
    };

    let (bookmark_id, bookmark) = match bm_row {
        Some((bm_id, notes, tags, is_private, is_rec)) => (
            bm_id,
            Some(json!({
                "id": bm_id,
                "notes": notes,
                "tags": tags,
                "private": is_private != 0,
                "rec": is_rec != 0,
            })),
        ),
        None => (None, None),
    };

    WorkUserState {
        kudosed,
        subscribed,
        marked_for_later,
        bookmark_id,
        bookmark,
    }
}
