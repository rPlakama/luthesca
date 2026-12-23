//! Global search scoping and cached-AO3 facet/autocomplete route tests.

use super::*;

#[tokio::test]
async fn global_search_respects_series_works_and_ao3_scopes() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // Enable AO3
    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    // Seed local library, series, work, and FTS5 entry
    app.execute(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
         VALUES ('lib-1', 'Novels', 'novel', '[\"/tmp/novels\"]', 1, 0)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO series (id, library_id, title, sort_title, author, updated_at) \
         VALUES ('ser-1', 'lib-1', 'Starlight Chronicles', 'starlight chronicles', 'AuthorS', 0)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO works \
         (id, library_id, series_id, series_order, media_type, format, render_pipeline, \
          title, sort_title, author, fs_path, fs_inode, fs_size, fs_mtime_ns, \
          page_count, chapter_count, added_at, updated_at) \
         VALUES ('wrk-1', 'lib-1', 'ser-1', 1.0, 'novel', 'epub', 'text', \
                 'Starlight Volume 1', 'starlight volume 1', 'AuthorW', \
                 '/tmp/novels/starlight1.epub', 1, 100, 0, 0, 1, 0, 0)",
        &[],
    )
    .await;
    app.execute(
        "INSERT INTO work_search (work_id, library_id, media_type, title, author, series_title, tags_text) \
         VALUES ('wrk-1', 'lib-1', 'novel', 'Starlight Volume 1', 'AuthorW', 'Starlight Chronicles', '')",
        &[],
    )
    .await;

    // Seed cached AO3 work + FTS5 row
    let svc = app.services.ao3.service().await.expect("ao3 service");
    let pool = svc.db().pool();
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, rating, language, word_count, \
          chapter_count, restricted, summary_html, fetched_at) \
         VALUES ('77701', 'Starlight Fanfic', '[\"AuthorF\"]', '[\"Original\"]', \
                 'Teen And Up Audiences', 'English', 9000, 2, 0, '<p>Stars</p>', 1700000000)",
    )
    .execute(pool)
    .await
    .expect("seed ao3 work");
    svc.db()
        .sync_work_fts(
            "77701",
            "Starlight Fanfic",
            "AuthorF",
            "Stars",
            "Original",
            "",
            "",
            "",
        )
        .await
        .expect("seed ao3 fts");

    // scope=series -> only series hits
    let s_series = call(
        &app,
        get(
            "/api/v1/search?q=Starlight&scope=series",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(s_series.status, StatusCode::OK);
    let hits = s_series.json()["hits"].as_array().expect("hits").clone();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["kind"], json!("series"));
    assert_eq!(hits[0]["series_id"], json!("ser-1"));
    assert_eq!(hits[0]["work_count"], json!(1));

    // scope=works -> only local work hits
    let s_works = call(
        &app,
        get(
            "/api/v1/search?q=Starlight&scope=works",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(s_works.status, StatusCode::OK);
    let hits = s_works.json()["hits"].as_array().expect("hits").clone();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["kind"], json!("work"));
    assert_eq!(hits[0]["work_id"], json!("wrk-1"));

    // scope=ao3 -> only cached AO3 hits
    let s_ao3 = call(
        &app,
        get("/api/v1/search?q=Starlight&scope=ao3", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(s_ao3.status, StatusCode::OK);
    let hits = s_ao3.json()["hits"].as_array().expect("hits").clone();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["kind"], json!("ao3"));
    assert_eq!(hits[0]["ao3_work_id"], json!("77701"));
    assert_eq!(hits[0]["title"], json!("Starlight Fanfic"));
}

#[tokio::test]
async fn ao3_cached_multi_facet_filtering_and_facets_isolation() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let alice = fixture_user(&app, "alice_cache", "correct horse battery staple", &[]).await;
    let bob = fixture_user(&app, "bob_cache", "correct horse battery staple", &[]).await;

    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    let svc = app.services.ao3.service().await.expect("ao3 service");
    let pool = svc.db().pool();

    // Seed 3 cached works: 2 public, 1 restricted (visible only to Alice).
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, additional_tags_json, rating, language, \
          published_at, complete, word_count, chapter_count, restricted, fetched_at) \
         VALUES \
         ('80001', 'Alpha Dawn', '[\"WriterOne\"]', '[\"Space Opera\"]', '[\"Fluff\",\"Slow Burn\"]', \
          'General Audiences', 'English', '2025-01-10', 1, 5000, 2, 0, 1700000100), \
         ('80002', 'Beta Dusk', '[\"WriterTwo\"]', '[\"Space Opera\"]', '[\"Angst\",\"Fluff\"]', \
          'Teen And Up Audiences', 'Portuguese', '2025-02-20', 0, 15000, 4, 0, 1700000200), \
         ('80003', 'Gamma Vault', '[\"WriterOne\"]', '[\"Noir\"]', '[\"Secret Tag\"]', \
          'Mature', 'English', '2025-03-05', 1, 9000, 1, 1, 1700000300)",
    )
    .execute(pool)
    .await
    .expect("seed ao3_works");

    let alice_aid = app.services.ao3.ao3_account_id(&alice.account_id);
    sqlx::query(
        "INSERT INTO ao3_restricted_access (account_id, work_id, verified_at) VALUES (?, '80003', 1700000301)",
    )
    .bind(alice_aid)
    .execute(pool)
    .await
    .expect("grant alice restricted access");

    // Alice requests include_facets=1 -> sees all 3 works and Noir fandom facet.
    let alice_all = call(
        &app,
        get(
            "/api/v1/ao3/cached?include_facets=1&sort=words",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(alice_all.status, StatusCode::OK);
    let alice_json = alice_all.json();
    assert_eq!(alice_json["total"], json!(3));
    assert_eq!(alice_json["page"], json!(1));
    assert_eq!(alice_json["has_next"], json!(false));
    let alice_ids: Vec<&str> = alice_json["works"]
        .as_array()
        .expect("works")
        .iter()
        .filter_map(|w| w["work_id"].as_str())
        .collect();
    assert_eq!(alice_ids, vec!["80002", "80003", "80001"]);
    let alice_fandoms: Vec<&str> = alice_json["facets"]["fandoms"]
        .as_array()
        .expect("fandoms")
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert!(alice_fandoms.contains(&"Space Opera"));
    assert!(alice_fandoms.contains(&"Noir"));

    // Bob requests include_facets=1 -> restricted work 80003 and its Noir facet are hidden.
    let bob_all = call(
        &app,
        get("/api/v1/ao3/cached?include_facets=1", Some(&bob.cookie)),
    )
    .await;
    assert_eq!(bob_all.status, StatusCode::OK);
    let bob_json = bob_all.json();
    assert_eq!(bob_json["total"], json!(2));
    let bob_fandoms: Vec<&str> = bob_json["facets"]["fandoms"]
        .as_array()
        .expect("fandoms")
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert_eq!(bob_fandoms, vec!["Space Opera"]);

    // Multi-facet filter: fandom + tag + complete + pagination.
    let filtered = call(
        &app,
        get(
            "/api/v1/ao3/cached?fandom=Space%20Opera&tag=Fluff&complete=true&limit=1&page=1",
            Some(&alice.cookie),
        ),
    )
    .await;
    assert_eq!(filtered.status, StatusCode::OK);
    let f_json = filtered.json();
    assert_eq!(f_json["total"], json!(1));
    assert_eq!(f_json["has_next"], json!(false));
    assert_eq!(f_json["works"][0]["work_id"], json!("80001"));
    assert!(f_json.get("facets").is_none());
}

#[tokio::test]
async fn ao3_tag_works_route_wiring_and_repeated_query_params() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    // When AO3 is disabled, /api/v1/ao3/tags/{tag}/works returns 503 ao3_disabled
    // (and repeated include_tag params do NOT trigger a 400 Query deserialization error).
    let disabled_resp = call(
        &app,
        get(
            "/api/v1/ao3/tags/Slow%20Burn/works?include_tag=Fluff&include_tag=Angst&exclude_tag=MCD&sort=kudos&page=2",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(disabled_resp.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(disabled_resp.error_code(), "ao3_disabled");

    // Same for /api/v1/ao3/search with repeated include_tag & exclude_tag params.
    let search_disabled = call(
        &app,
        get(
            "/api/v1/ao3/search?q=coffee&include_tag=Fluff&include_tag=Humor&exclude_tag=Angst&words_from=1000&words_to=5000",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(search_disabled.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(search_disabled.error_code(), "ao3_disabled");

    // Enable AO3 and verify whitespace-only tag path returns 400 Bad Request.
    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    let blank_tag = call(
        &app,
        get("/api/v1/ao3/tags/%20%20/works", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(blank_tag.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ao3_autocomplete_falls_back_to_local_cache_when_upstream_unreachable() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true, "base_url": "http://127.0.0.1:1" }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    let svc = app.services.ao3.service().await.expect("ao3 service");
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, rating, language, word_count, \
          chapter_count, restricted, fetched_at) \
         VALUES ('91001', 'Brass Ferry', '[\"AuthorC\"]', '[\"Clockwork Chronicles\"]', \
                 'General Audiences', 'English', 2400, 1, 0, 1700000500)",
    )
    .execute(svc.db().pool())
    .await
    .expect("seed ao3_works");

    let ac = call(
        &app,
        get(
            "/api/v1/ao3/autocomplete?kind=fandom&term=Clockwork",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(ac.status, StatusCode::OK);
    let items = ac.json()["items"].as_array().expect("items").clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["name"], json!("Clockwork Chronicles"));
    assert_eq!(ac.json()["source"], json!("known"));
}

#[tokio::test]
async fn ao3_known_tags_route_serves_stored_tags_and_avoids_upstream_fetches() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;

    let enable = call(
        &app,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin.cookie,
            &admin.csrf,
            &json!({ "enabled": true, "base_url": "http://127.0.0.1:1" }),
        ),
    )
    .await;
    assert_eq!(enable.status, StatusCode::OK);

    let svc = app.services.ao3.service().await.expect("ao3 service");
    // Seed a public work and a restricted work before known-tags backfill runs.
    sqlx::query(
        "INSERT INTO ao3_works \
         (work_id, title, authors_json, fandoms_json, additional_tags_json, rating, language, \
          word_count, chapter_count, restricted, fetched_at) \
         VALUES \
         ('92001', 'Skyline Express', '[\"AuthorP\"]', '[\"Arcane Punk\"]', '[\"Slow Burn\",\"Found Family\"]', \
          'General Audiences', 'English', 3200, 1, 0, 1700000600), \
         ('92002', 'Locked Vault', '[\"AuthorS\"]', '[\"Secret Fandom\"]', '[\"Secret Tag\"]', \
          'Mature', 'English', 4000, 1, 1, 1700000601)",
    )
    .execute(svc.db().pool())
    .await
    .expect("seed works");

    // GET /api/v1/ao3/known-tags returns backfilled public tags and excludes restricted tags.
    let known = call(
        &app,
        get("/api/v1/ao3/known-tags?q=Slow", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(known.status, StatusCode::OK);
    let kjson = known.json();
    assert_eq!(kjson["total"], json!(1));
    assert_eq!(kjson["tags"][0]["name"], json!("Slow Burn"));
    assert_eq!(kjson["tags"][0]["kind"], json!("freeform"));
    assert_eq!(kjson["counts"]["fandom"], json!(1));
    assert_eq!(kjson["counts"]["freeform"], json!(2));

    let secret = call(
        &app,
        get("/api/v1/ao3/known-tags?q=Secret", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(secret.status, StatusCode::OK);
    assert_eq!(secret.json()["total"], json!(0));

    // GET /api/v1/ao3/tags serves matching known tags locally even though base_url is unreachable.
    let tag_search = call(&app, get("/api/v1/ao3/tags?q=Found", Some(&admin.cookie))).await;
    assert_eq!(tag_search.status, StatusCode::OK);
    let ts_json = tag_search.json();
    assert_eq!(ts_json["source"], json!("known"));
    assert_eq!(ts_json["tags"][0]["name"], json!("Found Family"));

    // Admin can export the standalone shareable `ao3_known_tags.db` snapshot and
    // another Luthesca instance can import & merge it cleanly.
    let user = fixture_user(&app, "nonadmin_tags", "correct horse battery staple", &[]).await;
    let denied = call(
        &app,
        get(
            "/api/v1/admin/external/ao3/known-tags/export",
            Some(&user.cookie),
        ),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);

    let exported = call(
        &app,
        get(
            "/api/v1/admin/external/ao3/known-tags/export",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(exported.status, StatusCode::OK);
    assert!(exported.body.starts_with(b"SQLite format 3\0"));

    // Import into a fresh second server instance.
    let app2 = TestApp::new().await;
    let admin2 = bootstrap_admin(&app2).await;
    let enable2 = call(
        &app2,
        authed_json(
            Method::PATCH,
            "/api/v1/admin/external/ao3",
            &admin2.cookie,
            &admin2.csrf,
            &json!({ "enabled": true, "base_url": "http://127.0.0.1:1" }),
        ),
    )
    .await;
    assert_eq!(enable2.status, StatusCode::OK);

    let import_req = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/api/v1/admin/external/ao3/known-tags/import")
        .header(axum::http::header::COOKIE, &admin2.cookie)
        .header("x-luthesca-csrf", &admin2.csrf)
        .header(axum::http::header::CONTENT_TYPE, "application/vnd.sqlite3")
        .body(axum::body::Body::from(exported.body))
        .expect("import req");
    let imported = call(&app2, import_req).await;
    assert_eq!(imported.status, StatusCode::OK);
    assert!(imported.json()["imported"].as_u64().unwrap_or(0) >= 3);

    let known2 = call(
        &app2,
        get("/api/v1/ao3/known-tags?q=Arcane", Some(&admin2.cookie)),
    )
    .await;
    assert_eq!(known2.status, StatusCode::OK);
    assert_eq!(known2.json()["tags"][0]["name"], json!("Arcane Punk"));
}
