//! T3.6 catalog/search integration suite.
//!
//! Drives the real router through `tower::ServiceExt` against temporary
//! databases: keyset pagination, filters, strict per-account ACL isolation and
//! hybrid/FTS/nucleo search selection.

mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::json;

#[tokio::test]
async fn works_keyset_pagination_is_complete_and_stable() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    let titles = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf",
    ];
    for (index, title) in titles.iter().enumerate() {
        let id = format!("work-{index}");
        insert_work(
            &app,
            &FixtureWork {
                id: &id,
                title,
                sort_title: title,
                added_at: i64::try_from(index).expect("index"),
                ..Default::default()
            },
        )
        .await;
    }

    // Walk every page through `next_cursor`; no item may repeat or go missing.
    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let path = match &cursor {
            Some(cursor) => format!("/api/v1/works?limit=3&cursor={cursor}"),
            None => "/api/v1/works?limit=3".to_owned(),
        };
        let response = call(&app, get(&path, Some(&admin.cookie))).await;
        assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
        let body = response.json();
        for item in body["items"].as_array().expect("items array") {
            seen.push(item["id"].as_str().expect("id").to_owned());
        }
        assert!(
            body["items"].as_array().expect("items").len() <= 3,
            "limit respected"
        );
        cursor = body["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        seen,
        (0..7)
            .map(|index| format!("work-{index}"))
            .collect::<Vec<_>>(),
        "title order is stable and complete"
    );

    // Sort by added_at descending is a different keyset order.
    let first_page = call(
        &app,
        get("/api/v1/works?sort=added&limit=7", Some(&admin.cookie)),
    )
    .await;
    let added_ids: Vec<String> = first_page.json()["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["id"].as_str().expect("id").to_owned())
        .collect();
    assert_eq!(
        added_ids,
        (0..7)
            .rev()
            .map(|index| format!("work-{index}"))
            .collect::<Vec<_>>()
    );

    // A cursor minted for one sort cannot be replayed against another.
    let title_page = call(
        &app,
        get("/api/v1/works?sort=title&limit=2", Some(&admin.cookie)),
    )
    .await;
    let title_cursor = title_page.json()["next_cursor"]
        .as_str()
        .expect("cursor")
        .to_owned();
    let mismatched = call(
        &app,
        get(
            &format!("/api/v1/works?sort=added&cursor={title_cursor}"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(mismatched.status, StatusCode::BAD_REQUEST);
    assert_eq!(mismatched.error_code(), "invalid_request");

    let garbage = call(
        &app,
        get("/api/v1/works?cursor=not-a-cursor", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(garbage.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        call(&app, get("/api/v1/works?sort=author", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn works_filters_apply() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_library(&app, "lib-b", "B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-novel",
            title: "Novel One",
            sort_title: "novel one",
            media_type: "novel",
            library_id: "lib-a",
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-manga",
            title: "Manga One",
            sort_title: "manga one",
            media_type: "manga",
            library_id: "lib-a",
            page_count: 4,
            chapter_count: 0,
            format: "cbz",
            pipeline: "pages",
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-other",
            title: "Other",
            sort_title: "other",
            library_id: "lib-b",
            ..Default::default()
        },
    )
    .await;
    insert_tag(&app, "w-novel", "fantasy").await;

    let by_media = call(
        &app,
        get("/api/v1/works?media_type=novel", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(by_media.status, StatusCode::OK);
    assert_eq!(
        by_media.json()["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["id"].as_str().expect("id").to_owned())
            .collect::<Vec<_>>(),
        vec!["w-novel"]
    );

    let by_tag = call(&app, get("/api/v1/works?tag=fantasy", Some(&admin.cookie))).await;
    assert_eq!(
        by_tag.json()["items"].as_array().expect("items").len(),
        1,
        "tag filter matches"
    );

    let by_library = call(
        &app,
        get("/api/v1/works?library_id=lib-b", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(
        by_library.json()["items"][0]["id"].as_str(),
        Some("w-other")
    );

    // Status is derived from the calling account's progress.
    insert_progress(&app, &admin.account_id, "w-novel", 0.4, 0).await;
    let reading = call(
        &app,
        get("/api/v1/works?status=reading", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(reading.json()["items"][0]["id"].as_str(), Some("w-novel"));
    let completed = call(
        &app,
        get("/api/v1/works?status=completed", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(
        completed.json()["items"].as_array().expect("items").len(),
        0
    );

    assert_eq!(
        call(
            &app,
            get("/api/v1/works?media_type=comic", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&app, get("/api/v1/works?status=lost", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
}

// ---------------------------------------------------------------------------
// ACL isolation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn catalog_media_and_search_are_acl_scoped_across_accounts() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    insert_library(&app, "lib-b", "Library B", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-a",
            title: "Frieren A",
            sort_title: "frieren a",
            library_id: "lib-a",
            cover_id: Some("cover-a"),
            ..Default::default()
        },
    )
    .await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-b",
            title: "Frieren B",
            sort_title: "frieren b",
            library_id: "lib-b",
            cover_id: Some("cover-b"),
            ..Default::default()
        },
    )
    .await;
    insert_search_row(&app, "w-a", "lib-a", "Frieren A", "Author", "fantasy").await;
    insert_search_row(&app, "w-b", "lib-b", "Frieren B", "Author", "fantasy").await;
    insert_cover_row(
        &app,
        "cover-a",
        None,
        "thumb-a.webp",
        "hash-a",
        "image/webp",
    )
    .await;
    insert_cover_row(
        &app,
        "cover-b",
        None,
        "thumb-b.webp",
        "hash-b",
        "image/webp",
    )
    .await;
    write_cover_file(&app, true, "thumb-a.webp", b"thumb-a-bytes");
    write_cover_file(&app, true, "thumb-b.webp", b"thumb-b-bytes");

    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;

    // Libraries are ACL-filtered.
    let admin_libraries = call(&app, get("/api/v1/libraries", Some(&admin.cookie))).await;
    assert_eq!(
        admin_libraries.json()["libraries"]
            .as_array()
            .expect("libraries")
            .len(),
        2
    );
    let alice_libraries = call(&app, get("/api/v1/libraries", Some(&alice.cookie))).await;
    let alice_libraries_json = alice_libraries.json();
    let alice_ids: Vec<&str> = alice_libraries_json["libraries"]
        .as_array()
        .expect("libraries")
        .iter()
        .map(|library| library["id"].as_str().expect("id"))
        .collect();
    assert_eq!(alice_ids, vec!["lib-a"]);

    // Works list only shows granted libraries.
    let alice_works = call(&app, get("/api/v1/works", Some(&alice.cookie))).await;
    assert_eq!(
        alice_works.json()["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["id"].as_str().expect("id"))
            .collect::<Vec<_>>(),
        vec!["w-a"]
    );

    // A foreign library filter is rejected, not silently ignored.
    let forbidden_library = call(
        &app,
        get("/api/v1/works?library_id=lib-b", Some(&alice.cookie)),
    )
    .await;
    assert_eq!(forbidden_library.status, StatusCode::FORBIDDEN);
    assert_eq!(forbidden_library.error_code(), "forbidden");

    // Work detail, cover, pages and chapters all enforce the same scope.
    assert_eq!(
        call(&app, get("/api/v1/works/w-b", Some(&alice.cookie)))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/w-b/cover?size=thumb", Some(&alice.cookie))
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, get("/api/v1/works/w-b/pages/0", Some(&alice.cookie)))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/w-b/chapters/1", Some(&alice.cookie))
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&app, get("/api/v1/works/w-a", Some(&alice.cookie)))
            .await
            .status,
        StatusCode::OK
    );

    // Unknown works are 404 for everyone; unauthenticated reads are 401.
    assert_eq!(
        call(&app, get("/api/v1/works/nope", Some(&alice.cookie)))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&app, get("/api/v1/works", None)).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&app, get("/api/v1/libraries", None)).await.status,
        StatusCode::UNAUTHORIZED
    );

    // Search hits are filtered through the same ACL.
    let alice_search = call(
        &app,
        get("/api/v1/search?q=frieren&engine=fts", Some(&alice.cookie)),
    )
    .await;
    assert_eq!(alice_search.status, StatusCode::OK);
    let alice_hits = alice_search.json();
    assert_eq!(
        alice_hits["hits"]
            .as_array()
            .expect("hits")
            .iter()
            .map(|hit| hit["work_id"].as_str().expect("work_id"))
            .collect::<Vec<_>>(),
        vec!["w-a"]
    );
    let admin_search = call(
        &app,
        get("/api/v1/search?q=frieren&engine=fts", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(
        admin_search.json()["hits"].as_array().expect("hits").len(),
        2
    );

    // Review A5: ACL filtering happens after ranking, so a scoped account must
    // still fill `limit=1` even when the top-ranked hit is in a foreign
    // library (over-fetch + truncate).
    let limited = call(
        &app,
        get(
            "/api/v1/search?q=frieren&engine=fts&limit=1",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(limited.status, StatusCode::OK);
    let limited_hits = limited.json();
    let limited_hits = limited_hits["hits"].as_array().expect("hits");
    assert_eq!(
        limited_hits.len(),
        1,
        "scoped search fills the requested page"
    );
    assert_eq!(limited_hits[0]["work_id"], "w-a");
}

// ---------------------------------------------------------------------------
// Cover media route
// ---------------------------------------------------------------------------

#[tokio::test]
async fn work_detail_returns_metadata_chapters_palette_and_progress() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-detail",
            title: "The Detail",
            sort_title: "detail",
            cover_id: Some("cover-1"),
            chapter_count: 2,
            page_count: 0,
            ..Default::default()
        },
    )
    .await;
    insert_tag(&app, "w-detail", "adventure").await;
    insert_cover_row(
        &app,
        "cover-1",
        Some("cover-hash.png"),
        "thumb-hash.webp",
        "hash-1",
        "image/png",
    )
    .await;
    sqlx::query(
        "INSERT INTO cover_color (cover_id, cover_hash, scheme, seed, colorfulness, dark_json, \
         light_json, generator, role_hash, generated_at) \
         VALUES ('cover-1', 'hash-1', 'tonal_spot', 123, 0.5, ?1, ?2, 'gen', 'rh', 0)",
    )
    .bind(r##"{"primary":"#111111","background":"#141218"}"##)
    .bind(r##"{"primary":"#222222","background":"#faf8f5"}"##)
    .execute(&app.state.databases.media)
    .await
    .expect("insert palette");
    insert_progress(&app, &admin.account_id, "w-detail", 0.42, 0).await;

    let response = call(&app, get("/api/v1/works/w-detail", Some(&admin.cookie))).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let work = &response.json()["work"];
    assert_eq!(work["id"], "w-detail");
    assert_eq!(work["title"], "The Detail");
    assert_eq!(work["format"], "txt");
    assert_eq!(work["render_pipeline"], "text");
    assert_eq!(work["tags"], json!(["adventure"]));
    assert_eq!(work["chapters"].as_array().expect("chapters").len(), 2);
    assert_eq!(work["palette"]["seed"], 123);
    assert_eq!(work["palette"]["dark"]["primary"], "#111111");
    assert_eq!(work["palette"]["light"]["primary"], "#222222");
    assert_eq!(work["cover"]["id"], "cover-1");
    assert_eq!(work["progress"]["pct"], json!(0.42));
    assert_eq!(
        work["cover_url"].as_str(),
        Some("/api/v1/works/w-detail/cover?size=thumb&v=cover-1")
    );

    // Another account has no progress on this work.
    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    let alice_detail = call(&app, get("/api/v1/works/w-detail", Some(&alice.cookie))).await;
    assert_eq!(alice_detail.json()["work"]["progress"], json!(null));
}

// ---------------------------------------------------------------------------
// Progress (sendBeacon)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn search_selects_engines_and_filters_acl() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-a",
            title: "Frieren A",
            sort_title: "frieren a",
            library_id: "lib-a",
            ..Default::default()
        },
    )
    .await;
    insert_search_row(&app, "w-a", "lib-a", "Frieren A", "Author", "fantasy").await;

    for engine in ["hybrid", "fts", "nucleo"] {
        let response = call(
            &app,
            get(
                &format!("/api/v1/search?q=frieren&engine={engine}"),
                Some(&admin.cookie),
            ),
        )
        .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "{engine}: {:?}",
            response.body
        );
        assert_eq!(
            response.json()["hits"]
                .as_array()
                .expect("hits")
                .iter()
                .map(|hit| hit["work_id"].as_str().expect("work_id"))
                .collect::<Vec<_>>(),
            vec!["w-a"],
            "engine {engine} finds the work"
        );
    }
    let fts = call(
        &app,
        get("/api/v1/search?q=frieren&engine=fts", Some(&admin.cookie)),
    )
    .await
    .json();
    assert_eq!(fts["fts_used"], true);
    assert_eq!(fts["nucleo_used"], false);
    let nucleo = call(
        &app,
        get(
            "/api/v1/search?q=frieren&engine=nucleo",
            Some(&admin.cookie),
        ),
    )
    .await
    .json();
    assert_eq!(nucleo["nucleo_used"], true);

    let empty = call(
        &app,
        get("/api/v1/search?q=%20&engine=hybrid", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.json()["hits"].as_array().expect("hits").is_empty());

    let limited = call(
        &app,
        get("/api/v1/search?q=frieren&limit=1", Some(&admin.cookie)),
    )
    .await;
    assert!(limited.json()["hits"].as_array().expect("hits").len() <= 1);
}

async fn insert_progress(app: &TestApp, account_id: &str, work_id: &str, pct: f64, completed: i64) {
    sqlx::query(
        "INSERT OR REPLACE INTO reading_progress \
         (account_id, work_id, chapter_idx, page_idx, block_idx, char_offset, pct, completed, \
          updated_at) VALUES (?1, ?2, 1, 0, 0, 0, ?3, ?4, 1)",
    )
    .bind(account_id)
    .bind(work_id)
    .bind(pct)
    .bind(completed)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture progress");
}
