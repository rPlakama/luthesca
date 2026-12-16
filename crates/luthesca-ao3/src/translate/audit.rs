//! Translation job audit trail backed by `ao3_audit_log`.
//!
//! Records completed, cancelled, and failed translation background tasks for
//! both AO3 works and local library works (`local:<work_id>`) so users can
//! inspect translation errors and history inside the Translations view.

use sqlx::SqlitePool;

use crate::error::{Ao3Error, Result};
use crate::time::now_secs;
use crate::writes::AuditEntry;

/// Persists a translation job outcome into `ao3_audit_log` (best-effort; never
/// panics or aborts a running task).
pub async fn record_translation_audit(
    pool: &SqlitePool,
    account_id: i64,
    action: &str,
    work_id: &str,
    status: &str,
    detail: &str,
) {
    let trimmed_detail: String = detail.chars().take(500).collect();
    let _ = sqlx::query(
        "INSERT INTO ao3_audit_log (account_id, action, target_id, status, detail, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(account_id)
    .bind(action)
    .bind(work_id)
    .bind(status)
    .bind(&trimmed_detail)
    .bind(now_secs())
    .execute(pool)
    .await;
}

/// Lists recent translation audit entries for `account_id` (newest first).
pub async fn list_translation_audit(
    pool: &SqlitePool,
    account_id: i64,
    limit: i64,
) -> Result<Vec<AuditEntry>> {
    let clamped = limit.clamp(1, 200);
    #[allow(clippy::type_complexity, reason = "SQLite audit row projection")]
    let rows: Vec<(i64, i64, String, String, String, String, i64)> = sqlx::query_as(
        "SELECT id, account_id, action, target_id, status, detail, created_at \
         FROM ao3_audit_log \
         WHERE account_id = ? AND action LIKE 'translate%' \
         ORDER BY created_at DESC, id DESC \
         LIMIT ?",
    )
    .bind(account_id)
    .bind(clamped)
    .fetch_all(pool)
    .await
    .map_err(|e| Ao3Error::Db(format!("list translation audit: {e}")))?;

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
