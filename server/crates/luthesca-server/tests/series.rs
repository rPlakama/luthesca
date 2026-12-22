//! W2-SERIES catalog browse suite: `GET /api/v1/series` and
//! `GET /api/v1/series/{id}`.
//!
//! Covers the acceptance surface requested by task-44: projection extraction
//! (nullable series author/summary/cover), visible-only counts and covers,
//! keyset paging for both pages, the `series_order` NULLS LAST + title work
//! ordering, and strict per-account ACL visibility (a hidden series is `404`,
//! never `403`).

mod common;

use axum::http::StatusCode;
use common::*;
use serde_json::Value;

/// Inserts a series row with author/summary (NULL cover) for fixture setup.
async fn insert_series(app: &TestApp, id: &str, library_id: &str, title: &str, sort_title: &str) {
    sqlx::query(
        "INSERT INTO series (id, library_id, title, sort_title, author, summary, cover_id, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, 7)",
    )
    .bind(id)
    .bind(library_id)
    .bind(title)
    .bind(sort_title)
    .bind(format!("Author of {title}"))
    .bind(format!("Summary of {title}."))
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert fixture series");
}

/// Inserts a series row whose nullable metadata columns are NULL.
async fn insert_bare_series(app: &TestApp, id: &str, library_id: &str, title: &str, sort: &str) {
    sqlx::query(
        "INSERT INTO series (id, library_id, title, sort_title, author, summary, cover_id, \
         updated_at) VALUES (?1, ?2, ?3, ?4, NULL, NULL, NULL, 0)",
    )
    .bind(id)
    .bind(library_id)
    .bind(title)
    .bind(sort)
    .execute(&app.state.databases.library_write)
    .await
    .expect("insert bare fixture series");
}

/// Links a work to a series with an optional position and cover.
async fn link_work(
    app: &TestApp,
    work_id: &str,
    series_id: &str,
    order: Option<f64>,
    cover_id: Option<&str>,
) {
    sqlx::query(
        "UPDATE works SET series_id = ?1, series_order = ?2, \
         cover_id = COALESCE(?3, cover_id) WHERE id = ?4",
    )
    .bind(series_id)
    .bind(order)
    .bind(cover_id)
    .bind(work_id)
    .execute(&app.state.databases.library_write)
    .await
    .expect("link fixture work to series");
}

/// One work linked into a fixture series; the media type follows `format`.
struct SeriesWork<'a> {
    id: &'a str,
    library_id: &'a str,
    title: &'a str,
    format: &'a str,
    series_id: &'a str,
    order: Option<f64>,
    cover_id: Option<&'a str>,
}

/// Maps the fixture formats below to their media type.
fn media_type_for_format(format: &str) -> &'static str {
    match format {
        "cbz" | "cbr" | "img_dir" => "manga",
        "epub" | "fb2" => "novel",
        _ => "book",
    }
}

/// `insert_work` + `link_work` in one call.
async fn insert_series_work(app: &TestApp, work: &SeriesWork<'_>) {
    let media_type = media_type_for_format(work.format);
    let sort_title = work.title.to_lowercase();
    insert_work(
        app,
        &FixtureWork {
            id: work.id,
            library_id: work.library_id,
            title: work.title,
            sort_title: &sort_title,
            media_type,
            format: work.format,
            pipeline: if work.format == "epub" {
                "text"
            } else {
                "pages"
            },
            cover_id: work.cover_id,
            ..Default::default()
        },
    )
    .await;
    link_work(app, work.id, work.series_id, work.order, work.cover_id).await;
}

fn ids(items: &Value) -> Vec<String> {
    items
        .as_array()
        .expect("items array")
        .iter()
        .map(|item| item["id"].as_str().expect("id").to_owned())
        .collect()
}

#[tokio::test]
async fn series_list_projects_visible_counts_covers_formats_and_pages_by_keyset() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    insert_library(&app, "lib-b", "Library B", &[]).await;

    insert_series(
        &app,
        "s-alpha",
        "lib-a",
        "The Lantern Cycle",
        "alpha lantern",
    )
    .await;
    insert_bare_series(&app, "s-beta", "lib-a", "Beta Duology", "beta duology").await;
    insert_bare_series(&app, "s-zeta", "lib-b", "Zeta Saga", "zeta saga").await;

    // Alpha: two manga covers at orders 2 / 1.5 (the 1.5 one must win the
    // cover), plus one uncovered novel and one work in the other library.
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-a1",
            library_id: "lib-a",
            title: "Lantern One",
            format: "cbz",
            series_id: "s-alpha",
            order: Some(2.0),
            cover_id: Some("cover-a1"),
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-a2",
            library_id: "lib-a",
            title: "Lantern Two",
            format: "cbz",
            series_id: "s-alpha",
            order: Some(1.5),
            cover_id: Some("cover-a2"),
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-a3",
            library_id: "lib-a",
            title: "Lantern Three",
            format: "epub",
            series_id: "s-alpha",
            order: None,
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-b-alpha",
            library_id: "lib-b",
            title: "Lantern Abroad",
            format: "txt",
            series_id: "s-alpha",
            order: Some(3.0),
            cover_id: Some("cover-b1"),
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-beta1",
            library_id: "lib-a",
            title: "Beta One",
            format: "txt",
            series_id: "s-beta",
            order: Some(1.0),
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-b1",
            library_id: "lib-b",
            title: "Zeta One",
            format: "txt",
            series_id: "s-zeta",
            order: Some(1.0),
            cover_id: None,
        },
    )
    .await;

    // Admin sees every series, ordered by `series.sort_title`.
    let response = call(&app, get("/api/v1/series", Some(&admin.cookie))).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let body = response.json();
    let series = body["items"].as_array().expect("items");
    let listed = ids(&body["items"]);
    assert_eq!(listed, vec!["s-alpha", "s-beta", "s-zeta"]);
    assert!(body["next_cursor"].is_null(), "one page covers the fixture");

    let alpha = &series[0];
    assert_eq!(alpha["title"], "The Lantern Cycle");
    assert_eq!(alpha["library_id"], "lib-a");
    assert_eq!(alpha["author"], "Author of The Lantern Cycle");
    assert_eq!(
        alpha["work_count"], 4,
        "visible works across both libraries"
    );
    assert_eq!(
        alpha["cover_work_id"], "w-a2",
        "lowest series_order work with a cover wins"
    );
    assert_eq!(
        alpha["cover_url"],
        "/api/v1/works/w-a2/cover?size=thumb&v=cover-a2"
    );
    assert_eq!(
        alpha["media_types"],
        serde_json::json!(["book", "manga", "novel"])
    );
    assert_eq!(alpha["formats"], serde_json::json!(["cbz", "epub", "txt"]));
    assert_eq!(alpha["updated_at"], 7);
    assert!(
        alpha.get("summary").is_none(),
        "the index keeps the payload lean (no long summary)"
    );

    // A series with NULL author/summary/cover still serializes safely.
    let beta = &series[1];
    assert_eq!(beta["title"], "Beta Duology");
    assert_eq!(beta["work_count"], 1);
    assert!(beta["author"].is_null());
    assert!(beta["cover_work_id"].is_null());
    assert!(beta["cover_url"].is_null());
    assert_eq!(beta["media_types"], serde_json::json!(["book"]));
    assert_eq!(beta["formats"], serde_json::json!(["txt"]));

    // Keyset walk with limit=1: complete, stable, no repeats.
    let mut walked: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..8 {
        let path = match &cursor {
            Some(cursor) => format!("/api/v1/series?limit=1&cursor={cursor}"),
            None => "/api/v1/series?limit=1".to_owned(),
        };
        let page = call(&app, get(&path, Some(&admin.cookie))).await;
        assert_eq!(page.status, StatusCode::OK, "{:?}", page.body);
        let json = page.json();
        assert!(json["items"].as_array().expect("items").len() <= 1);
        walked.extend(ids(&json["items"]));
        cursor = json["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(walked, vec!["s-alpha", "s-beta", "s-zeta"]);

    // A series-index cursor cannot be replayed against the works list.
    let first = call(&app, get("/api/v1/series?limit=1", Some(&admin.cookie)))
        .await
        .json();
    let series_cursor = first["next_cursor"].as_str().expect("cursor").to_owned();
    let replayed = call(
        &app,
        get(
            &format!("/api/v1/works?sort=title&cursor={series_cursor}"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(replayed.status, StatusCode::BAD_REQUEST);
    assert_eq!(replayed.error_code(), "invalid_request");

    // RBAC: Alice only reads lib-a, so s-zeta disappears and s-alpha counts
    // only her visible works.
    let alice = fixture_user(&app, "alice", "password123", &["lib-a"]).await;
    let alice_body = call(&app, get("/api/v1/series", Some(&alice.cookie)))
        .await
        .json();
    assert_eq!(ids(&alice_body["items"]), vec!["s-alpha", "s-beta"]);
    let alice_alpha = &alice_body["items"].as_array().expect("items")[0];
    assert_eq!(alice_alpha["work_count"], 3);
    assert_eq!(alice_alpha["cover_work_id"], "w-a2");
    assert_eq!(
        alice_alpha["media_types"],
        serde_json::json!(["manga", "novel"])
    );

    // No grants → an empty page (not an error).
    let nobody = fixture_user(&app, "nobody", "password123", &[]).await;
    let empty = call(&app, get("/api/v1/series", Some(&nobody.cookie))).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.json()["items"], serde_json::json!([]));

    // Series browsing is auth-gated like the rest of the catalog.
    let anonymous = call(&app, get("/api/v1/series", None)).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn series_detail_orders_works_nulls_last_and_hides_invisible_series() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "Library A", &[]).await;
    insert_library(&app, "lib-b", "Library B", &[]).await;

    insert_series(&app, "s-hero", "lib-a", "The Hero Cycle", "hero cycle").await;
    insert_series(&app, "s-hidden", "lib-b", "Hidden Saga", "hidden saga").await;
    insert_series(&app, "s-empty", "lib-a", "Empty Index", "empty index").await;

    // Ordering: 1.2 ties break by sort_title; NULL series_order sorts last.
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-late",
            library_id: "lib-a",
            title: "Zulu Late",
            format: "cbz",
            series_id: "s-hero",
            order: Some(2.5),
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-unordered",
            library_id: "lib-a",
            title: "No Position",
            format: "epub",
            series_id: "s-hero",
            order: None,
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-beta",
            library_id: "lib-a",
            title: "Beta Vol",
            format: "cbz",
            series_id: "s-hero",
            order: Some(1.2),
            cover_id: Some("cover-beta"),
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-alpha",
            library_id: "lib-a",
            title: "Alpha Vol",
            format: "cbr",
            series_id: "s-hero",
            order: Some(1.2),
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-hidden",
            library_id: "lib-b",
            title: "Hidden One",
            format: "txt",
            series_id: "s-hidden",
            order: Some(1.0),
            cover_id: None,
        },
    )
    .await;

    let response = call(&app, get("/api/v1/series/s-hero", Some(&admin.cookie))).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    let body = response.json();
    let series = &body["series"];
    assert_eq!(series["id"], "s-hero");
    assert_eq!(series["title"], "The Hero Cycle");
    assert_eq!(series["author"], "Author of The Hero Cycle");
    assert_eq!(series["summary"], "Summary of The Hero Cycle.");
    assert_eq!(series["work_count"], 4);
    assert_eq!(series["cover_work_id"], "w-beta", "order 1.2 cover wins");
    assert_eq!(
        series["cover_url"],
        "/api/v1/works/w-beta/cover?size=thumb&v=cover-beta"
    );
    assert_eq!(series["media_types"], serde_json::json!(["manga", "novel"]));
    assert_eq!(series["formats"], serde_json::json!(["cbr", "cbz", "epub"]));
    assert!(body["next_cursor"].is_null());

    let works = body["works"].as_array().expect("works");
    assert_eq!(
        works
            .iter()
            .map(|work| work["id"].as_str().expect("id"))
            .collect::<Vec<_>>(),
        vec!["w-alpha", "w-beta", "w-late", "w-unordered"],
        "series_order ASC (NULLS LAST), then sort_title"
    );
    // The works reuse the catalog `WorkSummary` contract (so the UI can render
    // the same cards) including series linkage and progress fields.
    assert_eq!(works[0]["series_id"], "s-hero");
    assert_eq!(works[0]["series_title"], "The Hero Cycle");
    assert_eq!(works[0]["series_order"], serde_json::json!(1.2));
    assert!(works[3]["series_order"].is_null());
    assert!(works[0].get("chapter_count").is_some());
    assert!(works[0].get("progress").is_some());

    // Keyset page walk of the detail works list (limit=2).
    let first_page = call(
        &app,
        get("/api/v1/series/s-hero?limit=2", Some(&admin.cookie)),
    )
    .await
    .json();
    let first_ids: Vec<&str> = first_page["works"]
        .as_array()
        .expect("works")
        .iter()
        .map(|work| work["id"].as_str().expect("id"))
        .collect();
    assert_eq!(first_ids, vec!["w-alpha", "w-beta"]);
    let works_cursor = first_page["next_cursor"]
        .as_str()
        .expect("works next cursor")
        .to_owned();
    let second_page = call(
        &app,
        get(
            &format!("/api/v1/series/s-hero?limit=2&cursor={works_cursor}"),
            Some(&admin.cookie),
        ),
    )
    .await
    .json();
    let second_ids: Vec<&str> = second_page["works"]
        .as_array()
        .expect("works")
        .iter()
        .map(|work| work["id"].as_str().expect("id"))
        .collect();
    assert_eq!(second_ids, vec!["w-late", "w-unordered"]);
    assert!(second_page["next_cursor"].is_null());

    // A works-page cursor is not a series-index cursor.
    let replayed = call(
        &app,
        get(
            &format!("/api/v1/series?cursor={works_cursor}"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(replayed.status, StatusCode::BAD_REQUEST);

    // Invisible/empty/unknown series are all 404 for the detail page.
    let bob = fixture_user(&app, "bob", "password123", &["lib-b"]).await;
    for (cookie, id) in [
        (&admin.cookie, "s-nope"),
        (&admin.cookie, "s-empty"),
        (&bob.cookie, "s-hero"),
        (&bob.cookie, "s-nope"),
    ] {
        let hidden = call(&app, get(&format!("/api/v1/series/{id}"), Some(cookie))).await;
        assert_eq!(hidden.status, StatusCode::NOT_FOUND, "series {id}");
        assert_eq!(hidden.error_code(), "not_found");
    }
    // Bob *can* read his own series, with a visible-only count.
    let bob_own = call(&app, get("/api/v1/series/s-hidden", Some(&bob.cookie))).await;
    assert_eq!(bob_own.status, StatusCode::OK, "{:?}", bob_own.body);
    assert_eq!(bob_own.json()["series"]["work_count"], 1);

    // Detail is auth-gated too.
    assert_eq!(
        call(&app, get("/api/v1/series/s-hero", None)).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn series_detail_resolves_continue_work_across_pages() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_series(&app, "s-cont", "lib-a", "Centuria", "centuria").await;
    for (idx, (id, title)) in [
        ("c-1", "Chapter 001"),
        ("c-2", "Chapter 002"),
        ("c-3", "Chapter 003"),
    ]
    .into_iter()
    .enumerate()
    {
        insert_series_work(
            &app,
            &SeriesWork {
                id,
                library_id: "lib-a",
                title,
                format: "cbz",
                series_id: "s-cont",
                order: Some((idx + 1) as f64),
                cover_id: None,
            },
        )
        .await;
    }

    // No progress yet → continue_work is null (UI offers Start reading on works[0]).
    let fresh = call(
        &app,
        get("/api/v1/series/s-cont?limit=1", Some(&admin.cookie)),
    )
    .await
    .json();
    assert!(fresh["continue_work"].is_null());

    // Mark Chapter 001 complete → continue_work resolves Chapter 002 even though limit=1 only returned Chapter 001!
    let put = call(
        &app,
        authed_json(
            axum::http::Method::PUT,
            "/api/v1/progress/c-1",
            &admin.cookie,
            &admin.csrf,
            &serde_json::json!({"page_idx": 1, "pct": 1.0, "completed": true}),
        ),
    )
    .await;
    assert_eq!(put.status, StatusCode::OK);

    let after_one = call(
        &app,
        get("/api/v1/series/s-cont?limit=1", Some(&admin.cookie)),
    )
    .await
    .json();
    assert_eq!(after_one["continue_work"]["id"], "c-2");

    // Start Chapter 002 mid-way → continue_work stays on Chapter 002 (in-progress).
    let put2 = call(
        &app,
        authed_json(
            axum::http::Method::PUT,
            "/api/v1/progress/c-2",
            &admin.cookie,
            &admin.csrf,
            &serde_json::json!({"page_idx": 0, "pct": 0.4, "completed": false}),
        ),
    )
    .await;
    assert_eq!(put2.status, StatusCode::OK);
    let mid_two = call(
        &app,
        get("/api/v1/series/s-cont?limit=1", Some(&admin.cookie)),
    )
    .await
    .json();
    assert_eq!(mid_two["continue_work"]["id"], "c-2");

    // Complete Chapter 002 and Chapter 003 → no more chapters available, continue_work is null.
    for id in ["c-2", "c-3"] {
        let done = call(
            &app,
            authed_json(
                axum::http::Method::PUT,
                &format!("/api/v1/progress/{id}"),
                &admin.cookie,
                &admin.csrf,
                &serde_json::json!({"page_idx": 1, "pct": 1.0, "completed": true}),
            ),
        )
        .await;
        assert_eq!(done.status, StatusCode::OK);
    }
    let finished = call(
        &app,
        get("/api/v1/series/s-cont?limit=1", Some(&admin.cookie)),
    )
    .await
    .json();
    assert!(finished["continue_work"].is_null());
}

#[tokio::test]
async fn series_list_supports_library_media_type_and_updated_sort() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    insert_library(&app, "lib-manga", "Manga", &[]).await;
    insert_library(&app, "lib-novel", "Novels", &[]).await;
    let reader = fixture_user(&app, "reader-series", "password123", &["lib-manga"]).await;

    insert_series(&app, "s-old", "lib-manga", "Alpha Old", "alpha old").await;
    insert_series(&app, "s-new", "lib-manga", "Zeta New", "zeta new").await;
    insert_series(&app, "s-novel", "lib-novel", "Book Series", "book series").await;

    // Set deterministic updated_at timestamps to verify `sort=updated` keyset paging.
    for (id, ts) in [
        ("s-old", 1000_i64),
        ("s-new", 3000_i64),
        ("s-novel", 2000_i64),
    ] {
        sqlx::query("UPDATE series SET updated_at = ?1 WHERE id = ?2")
            .bind(ts)
            .bind(id)
            .execute(&app.state.databases.library_write)
            .await
            .expect("update series timestamp");
    }

    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-old",
            library_id: "lib-manga",
            title: "Alpha Ch 1",
            format: "cbz",
            series_id: "s-old",
            order: Some(1.0),
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-new",
            library_id: "lib-manga",
            title: "Zeta Ch 1",
            format: "cbz",
            series_id: "s-new",
            order: Some(1.0),
            cover_id: None,
        },
    )
    .await;
    insert_series_work(
        &app,
        &SeriesWork {
            id: "w-nov",
            library_id: "lib-novel",
            title: "Book Vol 1",
            format: "epub",
            series_id: "s-novel",
            order: Some(1.0),
            cover_id: None,
        },
    )
    .await;

    // `library_id` scopes results to that library.
    let manga_only = call(
        &app,
        get("/api/v1/series?library_id=lib-manga", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(manga_only.status, StatusCode::OK);
    let manga_json = manga_only.json();
    let manga_ids: Vec<&str> = manga_json["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(manga_ids, vec!["s-old", "s-new"]);

    // Unreadable `library_id` returns 403.
    let forbidden = call(
        &app,
        get("/api/v1/series?library_id=lib-novel", Some(&reader.cookie)),
    )
    .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);

    // `media_type` filters series by their works' media type.
    let novels_only = call(
        &app,
        get("/api/v1/series?media_type=novel", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(novels_only.status, StatusCode::OK);
    let novels_json = novels_only.json();
    let novel_ids: Vec<&str> = novels_json["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(novel_ids, vec!["s-novel"]);

    // `sort=updated` orders newest-first with working keyset pagination.
    let page1 = call(
        &app,
        get("/api/v1/series?sort=updated&limit=2", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(page1.status, StatusCode::OK);
    let p1 = page1.json();
    let p1_ids: Vec<&str> = p1["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(p1_ids, vec!["s-new", "s-novel"]);
    let cursor = p1["next_cursor"].as_str().expect("next cursor");

    let page2 = call(
        &app,
        get(
            &format!("/api/v1/series?sort=updated&limit=2&cursor={cursor}"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(page2.status, StatusCode::OK);
    let p2 = page2.json();
    let p2_ids: Vec<&str> = p2["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(p2_ids, vec!["s-old"]);
    assert!(p2["next_cursor"].is_null());

    // Invalid sort or media_type returns 400.
    let bad_sort = call(&app, get("/api/v1/series?sort=bogus", Some(&admin.cookie))).await;
    assert_eq!(bad_sort.status, StatusCode::BAD_REQUEST);
    let bad_media = call(
        &app,
        get("/api/v1/series?media_type=bogus", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(bad_media.status, StatusCode::BAD_REQUEST);
}
