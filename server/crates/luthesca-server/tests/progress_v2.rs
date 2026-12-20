//! Reading-progress v2 integration suite for the EPUB/text reader remediation
//! (`docs/epub-reader-analysis/03-synthesis.md`, P2 "durable model").
//!
//! Covers the server-side contract that the shared UI depends on:
//! * `total_pct` is computed from chapter word weights (text) or passed through
//!   (pages), never trusted from the client;
//! * `completed`/`finished_at` are sticky and end-of-book is inferred;
//! * a stale client `updated_at` cannot overwrite a newer stored row;
//! * identical payloads are deduplicated (no write, canonical row returned);
//! * history is session-coalesced and its `pct` is the work-level total;
//! * the `0003_reading_progress_v2.sql` migration adds the columns and backfills
//!   `total_pct` for legacy rows.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};
use sqlx::sqlite::SqlitePool;
use sqlx::{AssertSqlSafe, Row};

const INIT_SQL: &str = include_str!("../../../migrations_library/0001_init.sql");
const V2_SQL: &str = include_str!("../../../migrations_library/0003_reading_progress_v2.sql");

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Unix ms, mirroring the reader's `updated_at: Date.now()`.
fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch");
    i64::try_from(elapsed.as_millis()).expect("timestamp fits i64")
}

fn json_f64(value: &Value) -> f64 {
    value.as_f64().expect("numeric JSON value")
}

fn assert_close(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{context}: expected {expected}, got {actual}"
    );
}

/// Inserts a text work whose chapters carry explicit word counts (the weight
/// unit of the whole-work formula).
async fn text_work_with_words(app: &TestApp, work_id: &str, words: &[i64]) {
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

/// Inserts a pages-pipeline work (`pct` is already whole-work progression).
async fn pages_work(app: &TestApp, work_id: &str, page_count: i64) {
    insert_work(
        app,
        &FixtureWork {
            id: work_id,
            title: work_id,
            pipeline: "pages",
            format: "cbz",
            media_type: "manga",
            page_count,
            chapter_count: 0,
            ..Default::default()
        },
    )
    .await;
}

async fn put_progress(
    app: &TestApp,
    session: &Session,
    work_id: &str,
    body: &Value,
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

/// Stored progress row: `(chapter_idx, pct, total_pct, completed, finished_at, updated_at)`.
async fn history_rows(app: &TestApp, account_id: &str, work_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM read_history WHERE account_id = ?1 AND work_id = ?2")
        .bind(account_id)
        .bind(work_id)
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("read_history count")
}

async fn stored_progress(
    app: &TestApp,
    account_id: &str,
    work_id: &str,
) -> (i64, f64, f64, i64, i64, i64) {
    sqlx::query_as::<_, (i64, f64, f64, i64, i64, i64)>(
        "SELECT chapter_idx, pct, total_pct, completed, finished_at, updated_at \
         FROM reading_progress WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_one(&app.state.databases.library_read)
    .await
    .expect("stored reading_progress row")
}

// ---------------------------------------------------------------------------
// total_pct
// ---------------------------------------------------------------------------

#[tokio::test]
async fn total_pct_is_word_weighted_for_text_and_passes_through_for_pages() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    text_work_with_words(&app, "w-text", &[100, 300, 600]).await;

    // Chapter 2 at 50%: (100 + 0.5 × 300) / 1000 = 0.25 of the whole work.
    let put = put_progress(
        &app,
        &admin,
        "w-text",
        &json!({"chapter_idx": 2, "pct": 0.5}),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    let body = put.json();
    assert_close(
        json_f64(&body["progress"]["pct"]),
        0.5,
        "chapter pct preserved",
    );
    assert_close(
        json_f64(&body["progress"]["total_pct"]),
        0.25,
        "weighted total",
    );

    // A client-supplied total is not trusted (there is no such request field),
    // and the server always recomputes from the persisted chapter weights.
    let detail = call(&app, get("/api/v1/works/w-text", Some(&admin.cookie))).await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_close(
        json_f64(&detail.json()["work"]["progress"]["total_pct"]),
        0.25,
        "detail total",
    );

    // The catalog list exposes the same work-level field.
    let list = call(&app, get("/api/v1/works", Some(&admin.cookie))).await;
    let list_body = list.json();
    let item = list_body["items"]
        .as_array()
        .expect("works array")
        .iter()
        .find(|item| item["id"] == "w-text")
        .expect("w-text in catalog");
    assert_close(json_f64(&item["progress"]["pct"]), 0.5, "list chapter pct");
    assert_close(
        json_f64(&item["progress"]["total_pct"]),
        0.25,
        "list total pct",
    );

    // Pages pipeline: `pct` already is whole-work progression.
    pages_work(&app, "w-pages", 100).await;
    let pages = put_progress(
        &app,
        &admin,
        "w-pages",
        &json!({"page_idx": 42, "pct": 0.42}),
    )
    .await;
    assert_eq!(pages.status, StatusCode::OK, "{:?}", pages.body);
    assert_close(
        json_f64(&pages.json()["progress"]["total_pct"]),
        0.42,
        "pages total",
    );
    let stored = stored_progress(&app, &admin.account_id, "w-pages").await;
    assert_close(stored.2, 0.42, "pages stored total");

    // The last text chapter at 100% is 1.0 of the work.
    let last = put_progress(
        &app,
        &admin,
        "w-text",
        &json!({"chapter_idx": 3, "pct": 1.0}),
    )
    .await;
    assert_eq!(last.status, StatusCode::OK, "{:?}", last.body);
    assert_close(
        json_f64(&last.json()["progress"]["total_pct"]),
        1.0,
        "book end",
    );
}

// ---------------------------------------------------------------------------
// completion
// ---------------------------------------------------------------------------

#[tokio::test]
async fn completion_is_sticky_and_finished_at_is_stamped_once() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    text_work_with_words(&app, "w-done", &[10, 10, 10]).await;

    // Explicit "mark complete".
    let marked = put_progress(
        &app,
        &admin,
        "w-done",
        &json!({"chapter_idx": 1, "pct": 0.1, "completed": true}),
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK, "{:?}", marked.body);
    let marked = marked.json();
    assert_eq!(marked["progress"]["completed"], true);
    let finished_at = marked["progress"]["finished_at"]
        .as_i64()
        .expect("finished_at number");
    assert!(finished_at > 0, "first completion stamps finished_at");

    // Re-opening at the top of the book must not clear completion (re-reading
    // keeps the original stamp).
    let reopen = put_progress(
        &app,
        &admin,
        "w-done",
        &json!({"chapter_idx": 1, "pct": 0.0, "completed": false}),
    )
    .await;
    assert_eq!(reopen.status, StatusCode::OK, "{:?}", reopen.body);
    assert_eq!(
        reopen.json()["progress"]["completed"],
        true,
        "completion is never auto-cleared"
    );
    assert_eq!(
        reopen.json()["progress"]["finished_at"],
        finished_at,
        "finished_at is stamped once"
    );

    let detail = call(&app, get("/api/v1/works/w-done", Some(&admin.cookie))).await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(detail.json()["work"]["progress"]["completed"], true);
    assert_eq!(
        detail.json()["work"]["progress"]["finished_at"],
        finished_at
    );
    let stored = stored_progress(&app, &admin.account_id, "w-done").await;
    assert_eq!(stored.3, 1, "completed persisted");
    assert_eq!(stored.4, finished_at, "finished_at persisted");

    // End-of-book inference: the last readable chapter at 100% completes the
    // work even without an explicit flag.
    text_work_with_words(&app, "w-end", &[10, 10, 10]).await;
    let end = put_progress(
        &app,
        &admin,
        "w-end",
        &json!({"chapter_idx": 3, "pct": 1.0}),
    )
    .await;
    assert_eq!(end.status, StatusCode::OK, "{:?}", end.body);
    assert_eq!(end.json()["progress"]["total_pct"], json!(1.0));
    assert_eq!(end.json()["progress"]["completed"], true);
    assert!(
        end.json()["progress"]["finished_at"]
            .as_i64()
            .is_some_and(|value| value > 0),
        "inferred completion stamps finished_at"
    );

    let end_detail = call(&app, get("/api/v1/works/w-end", Some(&admin.cookie))).await;
    assert_eq!(end_detail.status, StatusCode::OK);
    assert_eq!(
        end_detail.json()["work"]["progress"]["completed"],
        true,
        "GET exposes inferred completion"
    );
    assert!(
        end_detail.json()["work"]["progress"]["finished_at"]
            .as_i64()
            .is_some_and(|value| value > 0),
        "GET exposes the inferred finished_at"
    );

    // A mid-book position is not complete even at a high total.
    text_work_with_words(&app, "w-mid", &[10, 10, 10]).await;
    let mid = put_progress(
        &app,
        &admin,
        "w-mid",
        &json!({"chapter_idx": 3, "pct": 0.9}),
    )
    .await;
    assert_eq!(mid.status, StatusCode::OK, "{:?}", mid.body);
    assert_eq!(mid.json()["progress"]["completed"], false);
    assert_eq!(mid.json()["progress"]["finished_at"], 0);

    // Pages pipeline: only >= 0.999 is the end of the book.
    pages_work(&app, "w-page-done", 100).await;
    let page_open = put_progress(
        &app,
        &admin,
        "w-page-done",
        &json!({"page_idx": 98, "pct": 0.998}),
    )
    .await;
    assert_eq!(page_open.json()["progress"]["completed"], false);
    let page_end = put_progress(
        &app,
        &admin,
        "w-page-done",
        &json!({"page_idx": 99, "pct": 1.0}),
    )
    .await;
    assert_eq!(page_end.json()["progress"]["completed"], true);
}

// ---------------------------------------------------------------------------
// stale-write guard
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stale_client_updated_at_cannot_overwrite_a_newer_row() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    text_work_with_words(&app, "w-stale", &[10, 10, 10]).await;

    let first = put_progress(
        &app,
        &admin,
        "w-stale",
        &json!({"chapter_idx": 2, "pct": 0.5, "updated_at": now_ms()}),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let stored_updated_at = first.json()["progress"]["updated_at"]
        .as_i64()
        .expect("server updated_at");
    let before = stored_progress(&app, &admin.account_id, "w-stale").await;

    // 120 s behind the server stamp: outside the 60 s tolerance → ignored.
    let stale = put_progress(
        &app,
        &admin,
        "w-stale",
        &json!({
            "chapter_idx": 3,
            "pct": 0.9,
            "updated_at": stored_updated_at - 120_000,
        }),
    )
    .await;
    assert_eq!(stale.status, StatusCode::OK, "{:?}", stale.body);
    let stale_body = stale.json();
    assert_eq!(
        stale_body["progress"]["chapter_idx"], 2,
        "canonical row returned"
    );
    assert_eq!(stale_body["progress"]["pct"], json!(0.5));
    assert_eq!(
        stale_body["progress"]["updated_at"], stored_updated_at,
        "canonical updated_at returned"
    );
    assert_eq!(
        stored_progress(&app, &admin.account_id, "w-stale").await,
        before,
        "stale write must not modify progress"
    );
    assert_eq!(
        history_rows(&app, &admin.account_id, "w-stale").await,
        1,
        "stale write must not add history"
    );

    // 30 s behind is inside the tolerance: the write is accepted.
    let accepted = put_progress(
        &app,
        &admin,
        "w-stale",
        &json!({
            "chapter_idx": 3,
            "pct": 0.5,
            "updated_at": stored_updated_at - 30_000,
        }),
    )
    .await;
    assert_eq!(accepted.status, StatusCode::OK, "{:?}", accepted.body);
    assert_eq!(accepted.json()["progress"]["chapter_idx"], 3);
    let after = stored_progress(&app, &admin.account_id, "w-stale").await;
    assert_eq!(after.0, 3, "within-tolerance write applied");
}

// ---------------------------------------------------------------------------
// dedupe
// ---------------------------------------------------------------------------

#[tokio::test]
async fn identical_progress_payload_is_deduplicated() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    text_work_with_words(&app, "w-dup", &[10, 10, 10]).await;

    let payload = json!({
        "chapter_idx": 2,
        "page_idx": 3,
        "block_idx": 4,
        "char_offset": 7,
        "pct": 0.5,
    });
    let first = put_progress(&app, &admin, "w-dup", &payload).await;
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let first_updated_at = first.json()["progress"]["updated_at"]
        .as_i64()
        .expect("updated_at");
    let first_total = json_f64(&first.json()["progress"]["total_pct"]);
    let opened_before: i64 = sqlx::query_scalar(
        "SELECT opened_at FROM read_history WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(&admin.account_id)
    .bind("w-dup")
    .fetch_one(&app.state.databases.library_read)
    .await
    .expect("history opened_at");

    // A tick in the same millisecond would make the assertion vacuous.
    tokio::time::sleep(Duration::from_millis(25)).await;
    let second = put_progress(&app, &admin, "w-dup", &payload).await;
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    assert_eq!(
        second.json()["progress"]["updated_at"],
        first_updated_at,
        "dedupe returns the canonical (unstamped) row"
    );
    let stored = stored_progress(&app, &admin.account_id, "w-dup").await;
    assert_eq!(stored.5, first_updated_at, "stored updated_at unchanged");
    assert_close(stored.2, first_total, "stored total_pct unchanged");
    let opened_after: i64 = sqlx::query_scalar(
        "SELECT opened_at FROM read_history WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(&admin.account_id)
    .bind("w-dup")
    .fetch_one(&app.state.databases.library_read)
    .await
    .expect("history opened_at");
    assert_eq!(
        opened_after, opened_before,
        "dedupe skips the history write too"
    );

    // Control: a real content change is not deduplicated.
    tokio::time::sleep(Duration::from_millis(25)).await;
    let changed = put_progress(
        &app,
        &admin,
        "w-dup",
        &json!({
            "chapter_idx": 2,
            "page_idx": 3,
            "block_idx": 4,
            "char_offset": 7,
            "pct": 0.5,
            "completed": true,
        }),
    )
    .await;
    assert_eq!(changed.status, StatusCode::OK, "{:?}", changed.body);
    assert_ne!(
        changed.json()["progress"]["updated_at"],
        first_updated_at,
        "a real change advances updated_at"
    );
}

// ---------------------------------------------------------------------------
// migration
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct ColumnInfo {
    name: String,
    not_null: i64,
    default: Option<String>,
}

async fn table_columns(pool: &SqlitePool, table: &str) -> Vec<ColumnInfo> {
    let rows = sqlx::query(AssertSqlSafe(format!("PRAGMA table_info({table})")))
        .fetch_all(pool)
        .await
        .expect("table_info");
    rows.iter()
        .map(|row| ColumnInfo {
            name: row.try_get("name").expect("column name"),
            not_null: row.try_get("notnull").expect("column notnull"),
            default: row.try_get("dflt_value").expect("column default"),
        })
        .collect()
}

/// Legacy-schema (0001 only) in-memory database.
async fn legacy_pool() -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite");
    sqlx::raw_sql(INIT_SQL)
        .execute(&pool)
        .await
        .expect("0001 schema");
    pool
}

async fn legacy_text_work(pool: &SqlitePool, work_id: &str, chapter_count: i64) {
    sqlx::query(
        "INSERT INTO works (id, library_id, media_type, format, render_pipeline, title, \
         sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, page_count, chapter_count, \
         added_at, updated_at) \
         VALUES (?1, 'lib-legacy', 'book', 'epub', 'text', ?1, ?1, ?2, 1, 1, 1, 0, ?3, 0, 0)",
    )
    .bind(work_id)
    .bind(format!("/legacy/{work_id}.epub"))
    .bind(chapter_count)
    .execute(pool)
    .await
    .expect("legacy text work");
}

async fn legacy_pages_work(pool: &SqlitePool, work_id: &str) {
    sqlx::query(
        "INSERT INTO works (id, library_id, media_type, format, render_pipeline, title, \
         sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, page_count, chapter_count, \
         added_at, updated_at) \
         VALUES (?1, 'lib-legacy', 'manga', 'cbz', 'pages', ?1, ?1, ?2, 1, 1, 1, 10, 0, 0, 0)",
    )
    .bind(work_id)
    .bind(format!("/legacy/{work_id}.cbz"))
    .execute(pool)
    .await
    .expect("legacy pages work");
}

async fn legacy_chapter(pool: &SqlitePool, work_id: &str, idx: i64, word_count: i64) {
    sqlx::query(
        "INSERT INTO chapters (id, work_id, idx, title, href, page_count, word_count) \
         VALUES (?1, ?2, ?3, ?3, '', 0, ?4)",
    )
    .bind(format!("{work_id}-ch-{idx}"))
    .bind(work_id)
    .bind(idx)
    .bind(word_count)
    .execute(pool)
    .await
    .expect("legacy chapter");
}

async fn legacy_progress(
    pool: &SqlitePool,
    account_id: &str,
    work_id: &str,
    chapter_idx: i64,
    pct: f64,
) {
    sqlx::query(
        "INSERT INTO reading_progress (account_id, work_id, chapter_idx, page_idx, block_idx, \
         char_offset, pct, completed, updated_at) VALUES (?1, ?2, ?3, 0, 0, 0, ?4, 0, 1000)",
    )
    .bind(account_id)
    .bind(work_id)
    .bind(chapter_idx)
    .bind(pct)
    .execute(pool)
    .await
    .expect("legacy reading progress");
}

async fn stored_total_pct(pool: &SqlitePool, account_id: &str, work_id: &str) -> f64 {
    sqlx::query_scalar(
        "SELECT total_pct FROM reading_progress WHERE account_id = ?1 AND work_id = ?2",
    )
    .bind(account_id)
    .bind(work_id)
    .fetch_one(pool)
    .await
    .expect("backfilled total_pct")
}

#[tokio::test]
async fn reading_progress_v2_columns_exist_in_the_live_schema() {
    let app = TestApp::new().await;
    let columns = table_columns(&app.state.databases.library_read, "reading_progress").await;
    for (name, default) in [("total_pct", "0.0"), ("finished_at", "0")] {
        let column = columns
            .iter()
            .find(|column| column.name == name)
            .unwrap_or_else(|| panic!("reading_progress.{name} column missing: {columns:?}"));
        assert_eq!(column.not_null, 1, "{name} must be NOT NULL");
        assert_eq!(
            column.default.as_deref(),
            Some(default),
            "{name} must default to {default}"
        );
    }
}

#[tokio::test]
async fn migration_0003_backfills_total_pct_for_legacy_rows() {
    let pool = legacy_pool().await;
    sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES ('lib-legacy', 'Legacy', 'book', '[]', 1, 0)",
    )
    .execute(&pool)
    .await
    .expect("legacy library root");
    sqlx::query(
        "INSERT INTO accounts (id, username, display_name, password_hash, role, is_active, \
         prefs_json, created_at, updated_at) \
         VALUES ('acc-legacy', 'legacy', 'Legacy', 'hash', 'user', 1, '{}', 0, 0)",
    )
    .execute(&pool)
    .await
    .expect("legacy account");

    // Text work with uneven weights: (100, 300, 600).
    legacy_text_work(&pool, "w-uneven", 3).await;
    for (idx, words) in [(1, 100), (2, 300), (3, 600)] {
        legacy_chapter(&pool, "w-uneven", idx, words).await;
    }
    legacy_progress(&pool, "acc-legacy", "w-uneven", 2, 0.5).await;
    // Text work without usable word weights (pre-extraction rows).
    legacy_text_work(&pool, "w-noweights", 4).await;
    legacy_progress(&pool, "acc-legacy", "w-noweights", 2, 0.5).await;
    // Pages work: pct is already the whole-work fraction.
    legacy_pages_work(&pool, "w-pages").await;
    legacy_progress(&pool, "acc-legacy", "w-pages", 1, 0.42).await;

    sqlx::raw_sql(V2_SQL)
        .execute(&pool)
        .await
        .expect("0003 migration backfill");

    assert_close(
        stored_total_pct(&pool, "acc-legacy", "w-uneven").await,
        // (100 + 0.5 × 300) / 1000
        0.25,
        "weighted text backfill",
    );
    assert_close(
        stored_total_pct(&pool, "acc-legacy", "w-noweights").await,
        // (chapter_idx - 1 + pct) / chapter_count = (2 - 1 + 0.5) / 4
        0.375,
        "uniform fallback backfill",
    );
    assert_close(
        stored_total_pct(&pool, "acc-legacy", "w-pages").await,
        0.42,
        "pages pass-through backfill",
    );

    // `finished_at` starts unset for migrated rows.
    let finished_at: i64 =
        sqlx::query_scalar("SELECT finished_at FROM reading_progress WHERE work_id = 'w-uneven'")
            .fetch_one(&pool)
            .await
            .expect("finished_at column");
    assert_eq!(finished_at, 0);

    // The migration is applicable to a database where 0001 already ran and is
    // additive (the v1 columns keep their values).
    let pct: f64 =
        sqlx::query_scalar("SELECT pct FROM reading_progress WHERE work_id = 'w-uneven'")
            .fetch_one(&pool)
            .await
            .expect("v1 pct preserved");
    assert_close(pct, 0.5, "v1 pct preserved");
}
