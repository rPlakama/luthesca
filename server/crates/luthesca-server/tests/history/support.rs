//! Shared fixtures and helpers for the reading-history suites.

use super::*;

// ---------------------------------------------------------------------------
// Session semantics & the honest history bar (reading-progress v2)
// ---------------------------------------------------------------------------

/// Unix ms, mirroring the reader's `updated_at: Date.now()`.
pub(super) fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch");
    i64::try_from(elapsed.as_millis()).expect("timestamp fits i64")
}

pub(super) fn assert_close(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{context}: expected {expected}, got {actual}"
    );
}

/// Inserts a text work whose chapters carry explicit word counts (the weight
/// unit of the server-side whole-work progression).
pub(super) async fn text_work_with_words(app: &TestApp, work_id: &str, words: &[i64]) {
    insert_work(
        app,
        &FixtureWork {
            id: work_id,
            title: work_id,
            chapter_count: i64::try_from(words.len()).expect("chapter count"),
            ..Default::default()
        },
    )
    .await;
    for (index, word_count) in words.iter().enumerate() {
        let idx = i64::try_from(index + 1).expect("chapter idx");
        sqlx::query("UPDATE chapters SET word_count = ?1 WHERE work_id = ?2 AND idx = ?3")
            .bind(word_count)
            .bind(work_id)
            .bind(idx)
            .execute(&app.state.databases.library_write)
            .await
            .expect("set fixture chapter word count");
    }
}

pub(super) async fn put_progress(
    app: &TestApp,
    session: &Session,
    work_id: &str,
    body: &serde_json::Value,
) -> TestResponse {
    call(
        app,
        authed_json(
            Method::PUT,
            &format!("/api/v1/progress/{work_id}"),
            &session.cookie,
            &session.csrf,
            body,
        ),
    )
    .await
}

pub(super) async fn history_rows(app: &TestApp, account_id: &str, work_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM read_history WHERE account_id = ?1 AND work_id = ?2")
        .bind(account_id)
        .bind(work_id)
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("read_history count")
}
