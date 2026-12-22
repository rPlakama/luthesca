//! Session-window coalescing and honest history-bar percentage tests.

use super::support::*;
use super::*;

#[tokio::test]
async fn session_writes_coalesce_then_split_after_the_window() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    text_work_with_words(&app, "w-sess", &[10, 10, 10]).await;

    // Two ticks inside the 30-minute window are one reading sitting.
    for pct in [0.1, 0.2] {
        let put = put_progress(
            &app,
            &admin,
            "w-sess",
            &json!({"chapter_idx": 1, "pct": pct}),
        )
        .await;
        assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    }
    assert_eq!(
        history_rows(&app, &admin.account_id, "w-sess").await,
        1,
        "writes inside the session window coalesce"
    );

    // Move the sitting's start beyond the 30-minute window without sleeping.
    sqlx::query("UPDATE read_history SET opened_at = ?1 WHERE account_id = ?2 AND work_id = ?3")
        .bind(now_ms() - 31 * 60 * 1000)
        .bind(&admin.account_id)
        .bind("w-sess")
        .execute(&app.state.databases.library_write)
        .await
        .expect("age the read_history row");
    let put = put_progress(
        &app,
        &admin,
        "w-sess",
        &json!({"chapter_idx": 1, "pct": 0.3}),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    assert_eq!(
        history_rows(&app, &admin.account_id, "w-sess").await,
        2,
        "a write after the window starts a new visit"
    );

    // GET /history still dedupes to the newest visit per work, and its bar is
    // the honest work-level total (chapter 1 at 0.3 of a 3×10-word book = 0.1).
    let list = call(&app, get("/api/v1/history", Some(&admin.cookie))).await;
    assert_eq!(list.status, StatusCode::OK, "{:?}", list.body);
    let entries = list.json()["history"]
        .as_array()
        .expect("history array")
        .clone();
    assert_eq!(entries.len(), 1, "one deduped row per work");
    assert_eq!(entries[0]["work_id"], "w-sess");
    assert_close(
        entries[0]["pct"].as_f64().expect("history pct"),
        0.1,
        "history bar pct",
    );
    assert_close(
        entries[0]["work"]["progress"]["pct"]
            .as_f64()
            .expect("chapter pct"),
        0.3,
        "nested chapter pct",
    );
    assert_close(
        entries[0]["work"]["progress"]["total_pct"]
            .as_f64()
            .expect("total pct"),
        0.1,
        "nested work total",
    );
}

#[tokio::test]
async fn history_pct_reports_the_work_level_total() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    text_work_with_words(&app, "w-hist", &[100, 300, 600]).await;

    // Chapter 2 at 50% = 0.25 of the whole work; the History bar must show it.
    let put = put_progress(
        &app,
        &admin,
        "w-hist",
        &json!({"chapter_idx": 2, "pct": 0.5}),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    let list = call(&app, get("/api/v1/history", Some(&admin.cookie))).await;
    let entries = list.json()["history"]
        .as_array()
        .expect("history array")
        .clone();
    assert_eq!(entries.len(), 1);
    assert_close(
        entries[0]["pct"].as_f64().expect("history pct"),
        0.25,
        "history total pct",
    );
    assert_close(
        entries[0]["work"]["progress"]["pct"]
            .as_f64()
            .expect("chapter pct"),
        0.5,
        "chapter pct kept",
    );

    // Pages works pass the page fraction straight into history.
    insert_work(
        &app,
        &FixtureWork {
            id: "w-hist-pages",
            title: "w-hist-pages",
            pipeline: "pages",
            format: "cbz",
            media_type: "manga",
            page_count: 10,
            chapter_count: 0,
            ..Default::default()
        },
    )
    .await;
    let put = put_progress(
        &app,
        &admin,
        "w-hist-pages",
        &json!({"page_idx": 4, "pct": 0.4}),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    let list = call(&app, get("/api/v1/history", Some(&admin.cookie))).await;
    let entries = list.json()["history"]
        .as_array()
        .expect("history array")
        .clone();
    let page_entry = entries
        .iter()
        .find(|entry| entry["work_id"] == "w-hist-pages")
        .expect("pages history entry");
    assert_close(
        page_entry["pct"].as_f64().expect("pages history pct"),
        0.4,
        "pages history pct",
    );
}

#[tokio::test]
async fn history_pct_falls_back_to_chapter_pct_without_a_work_total() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-raw",
            title: "Raw",
            ..Default::default()
        },
    )
    .await;
    // A row written before/without the v2 backfill: `total_pct` stays at the
    // column default, so the history bar must fall back to the chapter pct.
    sqlx::query(
        "INSERT INTO reading_progress (account_id, work_id, chapter_idx, page_idx, block_idx, \
         char_offset, pct, completed, updated_at) VALUES (?1, 'w-raw', 2, 0, 0, 0, 0.5, 0, 1000)",
    )
    .bind(&admin.account_id)
    .execute(&app.state.databases.library_write)
    .await
    .expect("legacy-progress fixture row");
    sqlx::query(
        "INSERT INTO read_history (account_id, work_id, chapter_idx, opened_at) \
         VALUES (?1, 'w-raw', 2, 1000)",
    )
    .bind(&admin.account_id)
    .execute(&app.state.databases.library_write)
    .await
    .expect("legacy-history fixture row");

    let list = call(&app, get("/api/v1/history", Some(&admin.cookie))).await;
    assert_eq!(list.status, StatusCode::OK, "{:?}", list.body);
    let entries = list.json()["history"]
        .as_array()
        .expect("history array")
        .clone();
    assert_eq!(entries.len(), 1);
    assert_close(
        entries[0]["pct"].as_f64().expect("history pct"),
        0.5,
        "chapter-pct fallback",
    );
    assert_eq!(
        entries[0]["work"]["progress"]["total_pct"],
        json!(0.0),
        "nested total stays unset"
    );
}
