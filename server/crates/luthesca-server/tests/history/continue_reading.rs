//! Continue-reading series advancement and library scoping tests.

use super::support::put_progress;
use super::*;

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
