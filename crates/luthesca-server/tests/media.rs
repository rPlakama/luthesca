//! T3.6 media integration suite (`/cover`, `/pages/{idx}`, `/chapters/{idx}`).
//!
//! Verifies ETag/`304` revalidation, `Content-Type` negotiation, `Range`/`416`
//! semantics, cache-control policies, sanitized chapter HTML and the
//! traversal-safe cover cache path handling.

mod common;

use axum::http::{StatusCode, header};
use common::*;

#[tokio::test]
async fn cover_serving_has_etag_304_content_type_and_traversal_rejection() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    insert_library(&app, "lib-a", "A", &[]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "w-cover",
            cover_id: Some("cover-1"),
            ..Default::default()
        },
    )
    .await;
    let png = tiny_png();
    write_cover_file(&app, false, "cover-hash.png", &png);
    write_cover_file(&app, true, "thumb-hash.webp", b"thumb-webp-bytes");
    insert_cover_row(
        &app,
        "cover-1",
        Some("cover-hash.png"),
        "thumb-hash.webp",
        "hash-1",
        "image/png",
    )
    .await;

    // Thumbnail: stored WebP served as-is with a strong content-hash ETag.
    let thumb = call(
        &app,
        get(
            "/api/v1/works/w-cover/cover?size=thumb",
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(thumb.status, StatusCode::OK);
    assert_eq!(thumb.header(header::CONTENT_TYPE), Some("image/webp"));
    assert_eq!(thumb.body, b"thumb-webp-bytes");
    let etag = thumb.header(header::ETAG).expect("etag");
    assert!(
        etag.contains("hash-1"),
        "etag is derived from the content hash"
    );
    assert!(
        thumb
            .header(header::CACHE_CONTROL)
            .expect("cache-control")
            .contains("private"),
        "ACL-scoped responses must not be public"
    );

    // Conditional GET revalidates to 304 without a body.
    let not_modified = call(
        &app,
        get_with(
            "/api/v1/works/w-cover/cover?size=thumb",
            Some(&admin.cookie),
            &[(header::IF_NONE_MATCH, etag)],
        ),
    )
    .await;
    assert_eq!(not_modified.status, StatusCode::NOT_MODIFIED);
    assert!(not_modified.body.is_empty());
    assert_eq!(not_modified.header(header::ETAG), Some(etag));

    // Full size serves the stored original with its recorded MIME type.
    let full = call(
        &app,
        get("/api/v1/works/w-cover/cover?size=full", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(full.status, StatusCode::OK);
    assert_eq!(full.header(header::CONTENT_TYPE), Some("image/png"));
    assert_eq!(full.body, png);
    assert!(full.header(header::ACCEPT_RANGES).is_some());

    // Size validation and unauthenticated access.
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/w-cover/cover?size=huge", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&app, get("/api/v1/works/w-cover/cover", None))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );

    // A poisoned cache filename must never escape the cover directory.
    sqlx::query("UPDATE covers SET file_thumb = ?1 WHERE id = 'cover-1'")
        .bind("../../etc/passwd")
        .execute(&app.state.databases.media)
        .await
        .expect("poison cover row");
    assert_eq!(
        call(
            &app,
            get(
                "/api/v1/works/w-cover/cover?size=thumb",
                Some(&admin.cookie)
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // A work without a cover row is a 404, not a 500.
    insert_work(
        &app,
        &FixtureWork {
            id: "w-bare",
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        call(&app, get("/api/v1/works/w-bare/cover", Some(&admin.cookie)))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

// ---------------------------------------------------------------------------
// Page media route
// ---------------------------------------------------------------------------

#[tokio::test]
async fn page_serving_negotiates_accept_etag_and_ranges() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let directory = write_image_dir(app.path());
    insert_library(&app, "lib-manga", "Manga", std::slice::from_ref(&directory)).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "manga-1",
            library_id: "lib-manga",
            title: "Manga",
            sort_title: "manga",
            media_type: "manga",
            format: "img_dir",
            pipeline: "pages",
            fs_path: directory.to_str().expect("utf-8 path"),
            page_count: 2,
            chapter_count: 0,
            ..Default::default()
        },
    )
    .await;

    let png_page = call(
        &app,
        get_with(
            "/api/v1/works/manga-1/pages/0",
            Some(&admin.cookie),
            &[(header::ACCEPT, "image/png")],
        ),
    )
    .await;
    assert_eq!(png_page.status, StatusCode::OK, "{:?}", png_page.body);
    assert_eq!(png_page.header(header::CONTENT_TYPE), Some("image/png"));
    assert_eq!(png_page.header_str("x-page-count"), Some("2"));
    let etag = png_page.header(header::ETAG).expect("etag").to_owned();
    assert!(etag.starts_with('"'), "strong quoted ETag");
    assert!(
        png_page
            .header(header::CACHE_CONTROL)
            .expect("cache-control")
            .contains("immutable"),
        "page responses are immutable per the blueprint"
    );

    let not_modified = call(
        &app,
        get_with(
            "/api/v1/works/manga-1/pages/0",
            Some(&admin.cookie),
            &[
                (header::ACCEPT, "image/png"),
                (header::IF_NONE_MATCH, etag.as_str()),
            ],
        ),
    )
    .await;
    assert_eq!(not_modified.status, StatusCode::NOT_MODIFIED);
    assert!(not_modified.body.is_empty());

    // Accept negotiation picks WebP when the client only accepts WebP.
    let webp_page = call(
        &app,
        get_with(
            "/api/v1/works/manga-1/pages/1",
            Some(&admin.cookie),
            &[(header::ACCEPT, "image/webp")],
        ),
    )
    .await;
    assert_eq!(webp_page.status, StatusCode::OK);
    assert_eq!(webp_page.header(header::CONTENT_TYPE), Some("image/webp"));
    assert_ne!(
        webp_page.header(header::ETAG),
        Some(etag.as_str()),
        "a transcoded representation has its own ETag"
    );

    // Single byte ranges: 206 with Content-Range, and 416 past the end.
    let partial = call(
        &app,
        get_with(
            "/api/v1/works/manga-1/pages/0",
            Some(&admin.cookie),
            &[(header::RANGE, "bytes=0-3")],
        ),
    )
    .await;
    assert_eq!(partial.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(partial.body.len(), 4);
    assert!(
        partial
            .header(header::CONTENT_RANGE)
            .expect("content-range")
            .starts_with("bytes 0-3/")
    );
    let unsatisfiable = call(
        &app,
        get_with(
            "/api/v1/works/manga-1/pages/0",
            Some(&admin.cookie),
            &[(header::RANGE, "bytes=9999999-")],
        ),
    )
    .await;
    assert_eq!(
        unsatisfiable.status,
        StatusCode::RANGE_NOT_SATISFIABLE,
        "start past the end is 416"
    );
    assert!(
        unsatisfiable
            .header(header::CONTENT_RANGE)
            .expect("content-range")
            .starts_with("bytes */")
    );

    // Index validation and wrong-pipeline rejection.
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/manga-1/pages/9", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/manga-1/pages/abc", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/manga-1/chapters/1", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
}

// ---------------------------------------------------------------------------
// Chapter media route
// ---------------------------------------------------------------------------

#[tokio::test]
async fn chapter_serving_sanitizes_html_and_supports_304() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let book = write_text_book(app.path(), "novel.txt");
    insert_library(&app, "lib-novel", "Novels", &[app.path().to_path_buf()]).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "novel-1",
            library_id: "lib-novel",
            title: "Fixture Book",
            sort_title: "fixture book",
            media_type: "novel",
            format: "txt",
            pipeline: "text",
            fs_path: book.to_str().expect("utf-8 path"),
            page_count: 0,
            chapter_count: 2,
            ..Default::default()
        },
    )
    .await;

    let chapter = call(
        &app,
        get("/api/v1/works/novel-1/chapters/2", Some(&admin.cookie)),
    )
    .await;
    assert_eq!(chapter.status, StatusCode::OK, "{:?}", chapter.body);
    let body = chapter.json();
    let chapter = &body["chapter"];
    assert_eq!(chapter["chapter_idx"], 2);
    let html = chapter["html"].as_str().expect("chapter html");
    assert!(
        !html.contains("<script"),
        "adapter output must be sanitized: {html}"
    );
    assert!(html.contains("Second chapter body"));
    assert!(
        chapter["blocks"].as_array().is_some(),
        "deterministic block refs are returned"
    );
    let etag = chapter_etag(chapter);
    let not_modified = call(
        &app,
        get_with(
            "/api/v1/works/novel-1/chapters/2",
            Some(&admin.cookie),
            &[(header::IF_NONE_MATCH, etag.as_str())],
        ),
    )
    .await;
    assert_eq!(not_modified.status, StatusCode::NOT_MODIFIED);
    assert!(not_modified.body.is_empty());
    assert!(
        not_modified
            .header(header::CACHE_CONTROL)
            .expect("cache-control")
            .contains("no-cache"),
        "client text cache must revalidate chapters"
    );

    assert_eq!(
        call(
            &app,
            get("/api/v1/works/novel-1/chapters/0", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/novel-1/chapters/99", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/novel-1/pages/0", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
}

fn chapter_etag(chapter: &serde_json::Value) -> String {
    // The ETag is opaque; read it from a fresh response instead of recomputing.
    format!("\"chapter-{}\"", {
        // The route returns the same ETag for identical content; tests only
        // need the value, so recompute the SHA-256 over the same material.
        use sha2::Digest;
        let mut material = Vec::new();
        material.extend_from_slice(chapter["title"].as_str().unwrap_or_default().as_bytes());
        material.extend_from_slice(b"\x00");
        material.extend_from_slice(chapter["html"].as_str().unwrap_or_default().as_bytes());
        let digest = sha2::Sha256::digest(&material);
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write;
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    })
}

// ---------------------------------------------------------------------------
// Page text boxes (MuPDF selectable text) and max_edge render hint
// ---------------------------------------------------------------------------

/// Inserts a one-page PDF work and returns its work id.
async fn insert_pdf_work(app: &TestApp) -> String {
    let pdf = write_pdf_document(app.path(), "book.pdf");
    insert_library(
        app,
        "lib-pdf",
        "PDF",
        std::slice::from_ref(&app.path().to_path_buf()),
    )
    .await;
    insert_work(
        app,
        &FixtureWork {
            id: "pdf-1",
            library_id: "lib-pdf",
            title: "PDF Book",
            sort_title: "pdf book",
            media_type: "book",
            format: "pdf",
            pipeline: "pages",
            fs_path: pdf.to_str().expect("utf-8 path"),
            page_count: 1,
            chapter_count: 0,
            ..Default::default()
        },
    )
    .await;
    "pdf-1".to_owned()
}

#[tokio::test]
async fn page_text_boxes_serves_pdf_json_with_acl_etag_and_bounds() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let work_id = insert_pdf_work(&app).await;

    let text = call(
        &app,
        get(
            &format!("/api/v1/works/{work_id}/pages/0/text"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(text.status, StatusCode::OK, "{:?}", text.body);
    assert_eq!(text.header(header::CONTENT_TYPE), Some("application/json"));
    let boxes = text.json();
    assert_eq!(boxes["page_idx"], 0);
    assert!(
        boxes["page_width"].as_f64().unwrap_or(0.0) > 100.0,
        "PDF point bounds are reported: {boxes}"
    );
    assert!(
        boxes["page_height"].as_f64().unwrap_or(0.0) > 50.0,
        "{boxes}"
    );
    let words = boxes["boxes"].as_array().expect("boxes array");
    assert!(!words.is_empty(), "selectable text is extracted: {boxes}");
    let joined = words
        .iter()
        .filter_map(|word| word["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(joined.contains("Hello"), "extracted words: {joined}");
    for word in words {
        for field in ["text", "x", "y", "w", "h"] {
            assert!(word.get(field).is_some(), "box field {field}: {word}");
        }
    }
    let etag = text.header(header::ETAG).expect("etag").to_owned();
    assert!(
        text.header(header::CACHE_CONTROL)
            .expect("cache-control")
            .contains("no-cache")
    );
    let not_modified = call(
        &app,
        get_with(
            &format!("/api/v1/works/{work_id}/pages/0/text"),
            Some(&admin.cookie),
            &[(header::IF_NONE_MATCH, etag.as_str())],
        ),
    )
    .await;
    assert_eq!(not_modified.status, StatusCode::NOT_MODIFIED);
    assert!(not_modified.body.is_empty());

    // Bounds and ACL behave exactly like `/pages/{idx}`.
    assert_eq!(
        call(
            &app,
            get(
                &format!("/api/v1/works/{work_id}/pages/1/text"),
                Some(&admin.cookie)
            )
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/nope/pages/0/text", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    let alice = fixture_user(&app, "alice", "password123", &[]).await;
    assert_eq!(
        call(
            &app,
            get(
                &format!("/api/v1/works/{work_id}/pages/0/text"),
                Some(&alice.cookie)
            )
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &app,
            get(&format!("/api/v1/works/{work_id}/pages/0/text"), None)
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );

    // Non-MuPDF formats have no selectable text layer (400, not 404/500).
    let directory = write_image_dir(app.path());
    insert_library(&app, "lib-img", "Images", std::slice::from_ref(&directory)).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "img-1",
            library_id: "lib-img",
            title: "Images",
            sort_title: "images",
            media_type: "manga",
            format: "img_dir",
            pipeline: "pages",
            fs_path: directory.to_str().expect("utf-8 path"),
            page_count: 2,
            chapter_count: 0,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/img-1/pages/0/text", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    insert_work(
        &app,
        &FixtureWork {
            id: "txt-1",
            library_id: "lib-img",
            title: "Text",
            sort_title: "text",
            format: "txt",
            pipeline: "text",
            chapter_count: 1,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        call(
            &app,
            get("/api/v1/works/txt-1/pages/0/text", Some(&admin.cookie))
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
}

/// Renders page 0 with an optional query string and returns its pixel width.
async fn rendered_page_width(app: &TestApp, work_id: &str, cookie: &str, query: &str) -> u32 {
    let path = format!("/api/v1/works/{work_id}/pages/0{query}");
    let response = call(app, get(&path, Some(cookie))).await;
    assert_eq!(response.status, StatusCode::OK, "{:?}", response.body);
    response
        .header_str("x-page-width")
        .expect("x-page-width")
        .parse::<u32>()
        .expect("numeric width")
}

#[tokio::test]
async fn page_max_edge_is_validated_clamped_and_forwarded() {
    let app = TestApp::new().await;
    let admin = bootstrap_admin(&app).await;
    let work_id = insert_pdf_work(&app).await;

    let at_256 = rendered_page_width(&app, &work_id, &admin.cookie, "?max_edge=256").await;
    let at_100 = rendered_page_width(&app, &work_id, &admin.cookie, "?max_edge=100").await;
    let at_2400 = rendered_page_width(&app, &work_id, &admin.cookie, "?max_edge=2400").await;
    let at_huge = rendered_page_width(&app, &work_id, &admin.cookie, "?max_edge=999999").await;
    let default = rendered_page_width(&app, &work_id, &admin.cookie, "").await;
    assert_eq!(at_100, at_256, "lower bound clamps to 256 px");
    assert_eq!(at_huge, at_2400, "upper bound clamps to 2400 px");
    assert_eq!(default, at_2400, "default caps clamp to the render target");
    assert!(
        at_2400 > at_256,
        "max_edge reaches the adapter (256px page = {at_256}, 2400px page = {at_2400})"
    );

    // Non-numeric hints are a typed 400, blank hints use the default.
    let invalid = call(
        &app,
        get(
            &format!("/api/v1/works/{work_id}/pages/0?max_edge=abc"),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(invalid.error_code(), "invalid_request");
    let blank = call(
        &app,
        get(
            &format!("/api/v1/works/{work_id}/pages/0?max_edge="),
            Some(&admin.cookie),
        ),
    )
    .await;
    assert_eq!(blank.status, StatusCode::OK);

    // Fixed-page non-PDF adapters accept the hint without error.
    let directory = write_image_dir(app.path());
    insert_library(&app, "lib-img", "Images", std::slice::from_ref(&directory)).await;
    insert_work(
        &app,
        &FixtureWork {
            id: "img-1",
            library_id: "lib-img",
            title: "Images",
            sort_title: "images",
            media_type: "manga",
            format: "img_dir",
            pipeline: "pages",
            fs_path: directory.to_str().expect("utf-8 path"),
            page_count: 2,
            chapter_count: 0,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        call(
            &app,
            get(
                "/api/v1/works/img-1/pages/0?max_edge=512",
                Some(&admin.cookie)
            )
        )
        .await
        .status,
        StatusCode::OK
    );
}
