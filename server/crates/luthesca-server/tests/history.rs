//! Reading history integration suite (`GET/DELETE /api/v1/history`,
//! `DELETE /api/v1/history/{work_id}` and automatic recording on progress writes).

mod common;
#[path = "history/continue_reading.rs"]
mod continue_reading;
#[path = "history/session_semantics.rs"]
mod session_semantics;
#[path = "history/support.rs"]
mod support;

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
                chapter_count: 3,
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
            chapter_count: 3,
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
            chapter_count: 3,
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
