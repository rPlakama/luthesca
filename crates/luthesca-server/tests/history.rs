//! Reading history integration suite (`GET/DELETE /api/v1/history`,
//! `DELETE /api/v1/history/{work_id}` and automatic recording on progress writes).

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;

#[tokio::test]
async fn history_records_coalesces_orders_and_deduplicates() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    for (id, title) in [("w-a", "Alpha"), ("w-b", "Beta")] {
        insert_work(
            &app,
            &FixtureWork {
                id,
                title,
                ..Default::default()
            },
        )
        .await;
    }

    // Initially empty.
    let empty = call(&app, get("/api/v1/history", Some(&admin.cookie))).await;
    assert_eq!(empty.status, StatusCode::OK, "{:?}", empty.body);
    assert_eq!(empty.json()["history"], json!([]));

    // Multiple rapid progress updates on w-a coalesce into one read_history row.
    for (ch, pct) in [(1, 0.1), (1, 0.2), (2, 0.4)] {
        let put = call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-a",
                &admin.cookie,
                &admin.csrf,
                &json!({"chapter_idx": ch, "page_idx": 3, "pct": pct}),
            ),
        )
        .await;
        assert_eq!(put.status, StatusCode::OK, "{:?}", put.body);
    }
    let rows_after_a: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM read_history")
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("count read_history");
    assert_eq!(rows_after_a, 1, "consecutive updates on one work coalesce");

    // Sleep slightly so timestamps strictly advance, then open w-b, then return to w-a.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-b",
                &admin.cookie,
                &admin.csrf,
                &json!({"chapter_idx": 1, "pct": 0.5}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );

    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-a",
                &admin.cookie,
                &admin.csrf,
                &json!({"chapter_idx": 3, "page_idx": 7, "pct": 0.6}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );

    // GET /api/v1/history deduplicates per work and orders newest-opened first: w-a then w-b.
    let list = call(&app, get("/api/v1/history", Some(&admin.cookie))).await;
    assert_eq!(list.status, StatusCode::OK, "{:?}", list.body);
    let body = list.json();
    let entries = body["history"].as_array().expect("history array");
    assert_eq!(entries.len(), 2, "{body}");
    assert_eq!(entries[0]["work_id"], "w-a");
    assert_eq!(entries[0]["chapter_idx"], 3);
    assert_eq!(entries[0]["page_idx"], 7);
    assert_eq!(entries[0]["work"]["title"], "Alpha");
    assert_eq!(entries[0]["work"]["progress"]["chapter_idx"], 3);
    assert_eq!(entries[1]["work_id"], "w-b");
    assert_eq!(entries[1]["work"]["title"], "Beta");

    // ?limit=1 truncates cleanly.
    let limited = call(&app, get("/api/v1/history?limit=1", Some(&admin.cookie))).await;
    assert_eq!(limited.status, StatusCode::OK);
    assert_eq!(
        limited.json()["history"].as_array().expect("array").len(),
        1
    );
}

#[tokio::test]
async fn history_respects_account_isolation_acl_revocation_and_delete() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_library(&app, "lib-b", "B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-a",
            library_id: "lib-a",
            title: "Public Work",
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-b",
            library_id: "lib-b",
            title: "Secret Work",
            ..Default::default()
        },
    )
    .await;

    let alice = fixture_user(&app, "alice", "password123", &["lib-a", "lib-b"]).await;
    let bob = fixture_user(&app, "bob", "password123", &["lib-a"]).await;

    for work_id in ["w-a", "w-b"] {
        assert_eq!(
            call(
                &app,
                authed_json(
                    Method::PUT,
                    &format!("/api/v1/progress/{work_id}"),
                    &alice.cookie,
                    &alice.csrf,
                    &json!({"chapter_idx": 1, "pct": 0.25}),
                ),
            )
            .await
            .status,
            StatusCode::OK
        );
    }

    // Bob sees none of Alice's history and cannot delete it.
    let bob_list = call(&app, get("/api/v1/history", Some(&bob.cookie))).await;
    assert_eq!(bob_list.status, StatusCode::OK);
    assert_eq!(bob_list.json()["history"], json!([]));
    assert_eq!(
        call(
            &app,
            authed_empty(
                Method::DELETE,
                "/api/v1/history/w-a",
                &bob.cookie,
                &bob.csrf
            ),
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // Revoking lib-b from Alice immediately hides w-b from GET /api/v1/history.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PATCH,
                &format!("/api/v1/admin/accounts/{}", alice.account_id),
                &admin.cookie,
                &admin.csrf,
                &json!({"libraries": [{"library_id": "lib-a"}]}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );
    let after_revoke = call(&app, get("/api/v1/history", Some(&alice.cookie))).await;
    assert_eq!(after_revoke.status, StatusCode::OK);
    let after_revoke_json = after_revoke.json();
    let visible: Vec<&str> = after_revoke_json["history"]
        .as_array()
        .expect("history")
        .iter()
        .map(|entry| entry["work_id"].as_str().expect("work_id"))
        .collect();
    assert_eq!(visible, vec!["w-a"]);

    // DELETE /api/v1/history/w-a removes w-a from history but keeps reading_progress intact.
    let del_one = call(
        &app,
        authed_empty(
            Method::DELETE,
            "/api/v1/history/w-a",
            &alice.cookie,
            &alice.csrf,
        ),
    )
    .await;
    assert_eq!(del_one.status, StatusCode::OK, "{:?}", del_one.body);
    let after_del = call(&app, get("/api/v1/history", Some(&alice.cookie))).await;
    assert_eq!(after_del.json()["history"], json!([]));

    let work_detail = call(&app, get("/api/v1/works/w-a", Some(&alice.cookie))).await;
    assert_eq!(work_detail.status, StatusCode::OK);
    assert_eq!(work_detail.json()["work"]["progress"]["pct"], 0.25);

    // Re-add progress and clear all history with DELETE /api/v1/history.
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-a",
                &alice.cookie,
                &alice.csrf,
                &json!({"chapter_idx": 2, "pct": 0.5}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );
    let cleared = call(
        &app,
        authed_empty(
            Method::DELETE,
            "/api/v1/history",
            &alice.cookie,
            &alice.csrf,
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK, "{:?}", cleared.body);
    assert_eq!(
        call(&app, get("/api/v1/history", Some(&alice.cookie)))
            .await
            .json()["history"],
        json!([])
    );
}

// ---------------------------------------------------------------------------
// Session semantics & the honest history bar (reading-progress v2)
// ---------------------------------------------------------------------------

/// Unix ms, mirroring the reader's `updated_at: Date.now()`.
fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch");
    i64::try_from(elapsed.as_millis()).expect("timestamp fits i64")
}

fn assert_close(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() < 1e-9,
        "{context}: expected {expected}, got {actual}"
    );
}

/// Inserts a text work whose chapters carry explicit word counts (the weight
/// unit of the server-side whole-work progression).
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

async fn put_progress(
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

async fn history_rows(app: &TestApp, account_id: &str, work_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM read_history WHERE account_id = ?1 AND work_id = ?2")
        .bind(account_id)
        .bind(work_id)
        .fetch_one(&app.state.databases.library_read)
        .await
        .expect("read_history count")
}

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

#[tokio::test]
async fn continue_reading_advances_completed_series_chapters_and_drops_finished_ones() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;

    // Manga series with 3 chapters (pages pipeline).
    sqlx::query(
        "INSERT INTO series (id, library_id, title, sort_title, updated_at) \
         VALUES ('s-manga', 'lib-a', 'Centuria', 'centuria', 1)",
    )
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert manga series");

    for (idx, (id, title)) in [
        ("m-1", "Chapter 001"),
        ("m-2", "Chapter 002"),
        ("m-3", "Chapter 003"),
    ]
    .into_iter()
    .enumerate()
    {
        insert_work(
            &app,
            &FixtureWork {
                id,
                title,
                sort_title: &title.to_lowercase(),
                media_type: "manga",
                format: "cbz",
                pipeline: "pages",
                page_count: 20,
                ..Default::default()
            },
        )
        .await;
        sqlx::query("UPDATE works SET series_id = 's-manga', series_order = ?1 WHERE id = ?2")
            .bind((idx + 1) as f64)
            .bind(id)
            .execute(&app.state.databases.library_write)
            .await
            .expect("link manga chapter");
    }

    // Novel in-progress + standalone completed work.
    insert_work(
        &app,
        &FixtureWork {
            id: "n-vol35",
            title: "Re:Zero Vol 35",
            media_type: "novel",
            format: "epub",
            pipeline: "text",
            chapter_count: 30,
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-done",
            title: "Finished Oneshot",
            media_type: "novel",
            format: "epub",
            pipeline: "text",
            chapter_count: 1,
            ..Default::default()
        },
    )
    .await;

    // 1. Read novel mid-way (not completed).
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/n-vol35",
                &admin.cookie,
                &admin.csrf,
                &json!({"chapter_idx": 23, "pct": 0.5}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );

    // 2. Finish standalone oneshot (should be dropped from continue reading).
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/w-done",
                &admin.cookie,
                &admin.csrf,
                &json!({"chapter_idx": 1, "pct": 1.0, "completed": true}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );

    // 3. Finish Chapter 001 of Centuria (should advance to Chapter 002 in Resume!).
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/m-1",
                &admin.cookie,
                &admin.csrf,
                &json!({"page_idx": 19, "pct": 1.0, "completed": true}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );

    let res = call(&app, get("/api/v1/history/continue", Some(&admin.cookie))).await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.body);
    let works = res.json()["works"].as_array().expect("works array").clone();
    let ids: Vec<&str> = works
        .iter()
        .map(|w| w["id"].as_str().expect("id"))
        .collect();
    assert_eq!(
        ids,
        vec!["m-2", "n-vol35"],
        "completed Ch.1 advances to Ch.2, in-progress novel stays, completed standalone drops"
    );

    // 4. Finish Chapter 002 and Chapter 003 → Centuria is completely finished and drops.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(
        call(
            &app,
            authed_json(
                Method::PUT,
                "/api/v1/progress/m-3",
                &admin.cookie,
                &admin.csrf,
                &json!({"page_idx": 19, "pct": 1.0, "completed": true}),
            ),
        )
        .await
        .status,
        StatusCode::OK
    );

    let after_finish = call(&app, get("/api/v1/history/continue", Some(&admin.cookie))).await;
    assert_eq!(after_finish.status, StatusCode::OK);
    let after_finish_body = after_finish.json();
    let ids_after: Vec<&str> = after_finish_body["works"]
        .as_array()
        .expect("works array")
        .iter()
        .map(|w| w["id"].as_str().expect("id"))
        .collect();
    assert_eq!(
        ids_after,
        vec!["n-vol35"],
        "finishing the last chapter drops the series from Resume"
    );
}

#[tokio::test]
async fn continue_reading_scopes_to_one_readable_library() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Novels", &[]).await;
    insert_library(&app, "lib-b", "Manga", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-novel",
            library_id: "lib-a",
            title: "Novel One",
            media_type: "novel",
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-manga",
            library_id: "lib-b",
            title: "Manga One",
            media_type: "manga",
            ..Default::default()
        },
    )
    .await;

    assert_eq!(
        put_progress(
            &app,
            &admin,
            "w-novel",
            &json!({"chapter_idx": 1, "pct": 0.25}),
        )
        .await
        .status,
        StatusCode::OK
    );
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(
        put_progress(
            &app,
            &admin,
            "w-manga",
            &json!({"chapter_idx": 1, "pct": 0.5}),
        )
        .await
        .status,
        StatusCode::OK
    );

    let all = call(&app, get("/api/v1/history/continue", Some(&admin.cookie))).await;
    assert_eq!(all.status, StatusCode::OK, "{:?}", all.body);
    let all_body = all.json();
    let all_ids: Vec<&str> = all_body["works"]
        .as_array()
        .expect("works array")
        .iter()
        .map(|work| work["id"].as_str().expect("id"))
        .collect();
    assert_eq!(all_ids, vec!["w-manga", "w-novel"]);

    let novels = call(
        &app,
        get(
            "/api/v1/history/continue?library_id=lib-a",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(novels.status, StatusCode::OK, "{:?}", novels.body);
    let novels_body = novels.json();
    let novel_ids: Vec<&str> = novels_body["works"]
        .as_array()
        .expect("works array")
        .iter()
        .map(|work| work["id"].as_str().expect("id"))
        .collect();
    assert_eq!(novel_ids, vec!["w-novel"]);

    let manga = call(
        &app,
        get(
            "/api/v1/history/continue?library_id=lib-b",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(manga.status, StatusCode::OK, "{:?}", manga.body);
    let manga_body = manga.json();
    let manga_ids: Vec<&str> = manga_body["works"]
        .as_array()
        .expect("works array")
        .iter()
        .map(|work| work["id"].as_str().expect("id"))
        .collect();
    assert_eq!(manga_ids, vec!["w-manga"]);

    let unknown = call(
        &app,
        get(
            "/api/v1/history/continue?library_id=lib-missing",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::FORBIDDEN);

    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    assert_eq!(
        put_progress(
            &app,
            &alice,
            "w-novel",
            &json!({"chapter_idx": 1, "pct": 0.25}),
        )
        .await
        .status,
        StatusCode::OK
    );
    let alice_own = call(
        &app,
        get(
            "/api/v1/history/continue?library_id=lib-a",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(alice_own.status, StatusCode::OK, "{:?}", alice_own.body);
    let alice_body = alice_own.json();
    let alice_ids: Vec<&str> = alice_body["works"]
        .as_array()
        .expect("works array")
        .iter()
        .map(|work| work["id"].as_str().expect("id"))
        .collect();
    assert_eq!(alice_ids, vec!["w-novel"]);

    let alice_forbidden = call(
        &app,
        get(
            "/api/v1/history/continue?library_id=lib-b",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(alice_forbidden.status, StatusCode::FORBIDDEN);
}
