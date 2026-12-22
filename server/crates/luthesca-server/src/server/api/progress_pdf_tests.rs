//! Regression tests for PDF reflow progress/annotations (W1-S4/W3-M1).
//!
//! PDFs persist `chapter_count = 0` with `render_pipeline = pages`; clients read
//! them either as fixed pages or as synthetic reflow chapters of 15 pages each.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::security_tests::{authed_request, make_account, send, test_app};
use crate::server::AppState;

async fn insert_pdf_work(state: &AppState, work_id: &str, page_count: i64) {
    sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES ('lib-pdf', 'PDFs', 'book', '[]', 1, 0)",
    )
    .execute(&state.databases.library_write)
    .await
    .expect("insert PDF library root");
    sqlx::query(
        "INSERT INTO works (id, library_id, media_type, format, render_pipeline, title, \
         sort_title, fs_path, fs_inode, fs_size, fs_mtime_ns, page_count, chapter_count, \
         added_at, updated_at) \
         VALUES (?1, 'lib-pdf', 'book', 'pdf', 'pages', ?1, ?1, ?2, 1, 1, 1, ?3, 0, 1, 1)",
    )
    .bind(work_id)
    .bind(format!("/fixtures/{work_id}.pdf"))
    .bind(page_count)
    .execute(&state.databases.library_write)
    .await
    .expect("insert PDF work");
}

fn assert_close(actual: &Value, expected: f64) {
    let value = actual.as_f64().expect("numeric field");
    assert!(
        (value - expected).abs() < 1e-9,
        "expected {expected}, got {value}"
    );
}

#[tokio::test]
async fn pdf_reflow_progress_accepts_chapters_and_uses_uniform_text_totals() {
    let app = test_app().await;
    insert_pdf_work(&app.state, "pdf-1", 45).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    // 45 pages → 3 synthetic reflow chapters; chapter 2 at 50% is halfway
    // through the work under the uniform text model: (2 - 1 + 0.5) / 3 = 0.5.
    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/pdf-1",
            &admin,
            Some(json!({ "chapter_idx": 2, "block_idx": 3, "pct": 0.5 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["progress"]["chapter_idx"], json!(2));
    assert_close(&body["progress"]["pct"], 0.5);
    assert_close(&body["progress"]["total_pct"], 0.5);
    assert_eq!(body["progress"]["completed"], json!(false));

    // Beyond ceil(45 / 15) = 3 chapters is still rejected.
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/pdf-1",
            &admin,
            Some(json!({ "chapter_idx": 4, "block_idx": 1, "pct": 0.1 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    // Final reflow chapter at 100% completes the work: (3 - 1 + 1.0) / 3 = 1.0.
    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/pdf-1",
            &admin,
            Some(json!({ "chapter_idx": 3, "block_idx": 2, "pct": 1.0 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_close(&body["progress"]["total_pct"], 1.0);
    assert_eq!(body["progress"]["completed"], json!(true));
    assert!(
        body["progress"]["finished_at"].as_i64().unwrap_or(0) > 0,
        "finished_at must be stamped on completion: {text}"
    );
}

#[tokio::test]
async fn pdf_pages_mode_progress_stays_pages_mode() {
    let app = test_app().await;
    insert_pdf_work(&app.state, "pdf-2", 45).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    // A plain page write (no chapter/block anchor) keeps the fixed-page model.
    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/pdf-2",
            &admin,
            Some(json!({ "page_idx": 4, "pct": 0.4 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body["progress"]["chapter_idx"], json!(1));
    assert_close(&body["progress"]["total_pct"], 0.4);
    assert_eq!(body["progress"]["completed"], json!(false));

    // Pages end-of-book threshold still applies in pages mode.
    let (status, body, text) = send(
        &app.router,
        authed_request(
            Method::PUT,
            "/api/v1/progress/pdf-2",
            &admin,
            Some(json!({ "page_idx": 44, "pct": 0.999 })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_close(&body["progress"]["total_pct"], 0.999);
    assert_eq!(body["progress"]["completed"], json!(true));
}

#[tokio::test]
async fn pdf_reflow_annotations_and_bookmarks_accept_synthetic_chapters() {
    let app = test_app().await;
    insert_pdf_work(&app.state, "pdf-3", 45).await;
    let admin = make_account(&app.state, "acc-admin", "admin", "admin").await;

    let annotation = json!({
        "chapter_idx": 3,
        "start_block": 0,
        "start_offset": 0,
        "end_block": 1,
        "end_offset": 2,
        "selected_text": "reflow text",
    });
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/pdf-3/annotations",
            &admin,
            Some(annotation.clone()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");

    let mut out_of_range = annotation;
    out_of_range["chapter_idx"] = json!(4);
    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/pdf-3/annotations",
            &admin,
            Some(out_of_range),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");

    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/pdf-3/bookmarks",
            &admin,
            Some(json!({
                "chapter_idx": 2,
                "block_idx": 4,
                "char_offset": 7,
                "label": "chapter two",
            })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{text}");

    let (status, _body, text) = send(
        &app.router,
        authed_request(
            Method::POST,
            "/api/v1/works/pdf-3/bookmarks",
            &admin,
            Some(json!({ "chapter_idx": 4, "label": "past the end" })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
}
