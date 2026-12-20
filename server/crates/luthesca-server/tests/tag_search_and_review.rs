//! Integration tests for `@tag` / `!@tag` search syntax and the admin
//! metadata review queue + threshold configuration.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{Value, json};

async fn insert_series(app: &TestApp, id: &str, library_id: &str, title: &str) {
    sqlx::query(
        "INSERT INTO series (id, library_id, title, sort_title, updated_at) \
         VALUES (?1, ?2, ?3, ?4, 1)",
    )
    .bind(id)
    .bind(library_id)
    .bind(title)
    .bind(title.to_lowercase())
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert series");
}

async fn insert_series_tag(app: &TestApp, series_id: &str, tag: &str) {
    sqlx::query("INSERT OR IGNORE INTO tags (kind, name) VALUES ('genre', ?1)")
        .bind(tag)
        .execute(&app.state.databases.library_write)
        .await
        .expect("insert tag");
    let tag_id: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE kind = 'genre' AND name = ?1")
        .bind(tag)
        .fetch_one(&app.state.databases.library_write)
        .await
        .expect("fetch tag id");
    sqlx::query("INSERT OR IGNORE INTO series_tags (series_id, tag_id) VALUES (?1, ?2)")
        .bind(series_id)
        .bind(tag_id)
        .execute(&app.state.databases.library_write)
        .await
        .expect("insert series_tag");
}

fn hit_titles(body: &Value) -> Vec<String> {
    body["hits"]
        .as_array()
        .expect("hits array")
        .iter()
        .map(|h| {
            format!(
                "{}:{}",
                h["kind"].as_str().unwrap_or(""),
                h["title"].as_str().unwrap_or("")
            )
        })
        .collect()
}

#[tokio::test]
async fn search_supports_include_exclude_and_quoted_tags() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-1", "Manga", &[]).await;
    grant_library(&app, &admin.account_id, "lib-1").await;

    insert_series(&app, "s-bugle", "lib-1", "The Bugle Call: Song of War").await;
    insert_series_tag(&app, "s-bugle", "War").await;
    insert_series_tag(&app, "s-bugle", "Fantasy").await;

    insert_series(&app, "s-dark", "lib-1", "Dark Trench").await;
    insert_series_tag(&app, "s-dark", "War").await;
    insert_series_tag(&app, "s-dark", "Horror").await;

    insert_series(&app, "s-slice", "lib-1", "Quiet Bakery").await;
    insert_series_tag(&app, "s-slice", "Slice of Life").await;

    // @War matches both War series.
    let res = call(
        &app,
        get("/api/v1/search?q=%40War&scope=series", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let titles = hit_titles(&res.json());
    assert!(titles.contains(&"series:The Bugle Call: Song of War".to_owned()));
    assert!(titles.contains(&"series:Dark Trench".to_owned()));
    assert!(!titles.contains(&"series:Quiet Bakery".to_owned()));

    // @War !@Horror excludes Dark Trench.
    let res = call(
        &app,
        get(
            "/api/v1/search?q=%40War%20!%40Horror&scope=series",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let titles = hit_titles(&res.json());
    assert_eq!(titles, vec!["series:The Bugle Call: Song of War"]);

    // Multiple include tags use AND.
    let res = call(
        &app,
        get(
            "/api/v1/search?q=%40War%20%40Fantasy&scope=series",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        hit_titles(&res.json()),
        vec!["series:The Bugle Call: Song of War"]
    );

    // Quoted multi-word tag.
    let res = call(
        &app,
        get(
            "/api/v1/search?q=%40%22Slice%20of%20Life%22&scope=series",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(hit_titles(&res.json()), vec!["series:Quiet Bakery"]);
}

#[tokio::test]
async fn metadata_review_lists_filters_by_threshold_and_dismisses() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-1", "Manga", &[]).await;
    insert_series(&app, "s-1", "lib-1", "Bugle Call").await;

    let candidates = json!([
        {
            "provider": "anilist",
            "external_id": "1",
            "title": "Exact Match",
            "release_year": 2022,
            "chapter_count": 45,
            "confidence": 0.92
        },
        {
            "provider": "mangadex",
            "external_id": "2",
            "title": "Mid Match",
            "release_year": 2021,
            "chapter_count": 12,
            "confidence": 0.45
        },
        {
            "provider": "anilist",
            "external_id": "3",
            "title": "Too Low",
            "release_year": 2010,
            "chapter_count": 5,
            "confidence": 0.30
        }
    ]);
    sqlx::query(
        "INSERT INTO metadata_match_jobs \
         (id, target_kind, target_id, library_id, state, candidates_json, created_at, updated_at) \
         VALUES ('j-1', 'series', 's-1', 'lib-1', 'needs_review', ?1, 100, 200)",
    )
    .bind(candidates.to_string())
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert review job");

    // Default minimum threshold is 0.40 -> 2 candidates (0.92, 0.45).
    let res = call(
        &app,
        get("/api/v1/admin/metadata/review", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let body = res.json();
    assert_eq!(body["min_threshold"], json!(0.4));
    assert_eq!(body["items"].as_array().expect("items").len(), 1);
    assert_eq!(body["items"][0]["candidate_count"], json!(2));

    let res = call(
        &app,
        get(
            "/api/v1/admin/metadata/review/series/s-1",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    let detail = res.json();
    let list = detail["candidates"].as_array().expect("candidates");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["title"], json!("Exact Match"));
    assert_eq!(list[0]["chapter_count"], json!(45));
    assert_eq!(list[1]["title"], json!("Mid Match"));

    // Raise review_min_threshold to 0.50 -> only 1 candidate remains.
    let res = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/metadata",
            &admin.cookie,
            &admin.csrf,
            &json!({ "review_min_threshold": 0.50 }),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);

    let res = call(
        &app,
        get(
            "/api/v1/admin/metadata/review/series/s-1",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["candidates"].as_array().expect("cands").len(), 1);

    // Dismiss with lock clears it from the review queue.
    let res = call(
        &app,
        authed_json(
            Method::POST,
            "/api/v1/admin/metadata/review/series/s-1/dismiss",
            &admin.cookie,
            &admin.csrf,
            &json!({ "lock": true }),
        ),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);

    let res = call(
        &app,
        get("/api/v1/admin/metadata/review", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.json()["items"].as_array().expect("items").len(), 0);
}
