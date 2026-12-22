//! Unit tests for the embedded asset store (T4.1 gate: ETag/304, traversal,
//! content-type mapping, compression negotiation, SPA fallback).
//!
//! Split from `assets.rs` to keep both files under the 800-LOC ceiling.

use super::*;

use axum::body::to_bytes;
use axum::http::HeaderName;

const INDEX: &[u8] = b"<!doctype html><html><body>Luthesca shell</body></html>";
const CSS: &[u8] = b":root{--md-sys-color-primary:#d0bcff;--md-sys-color-background:#141218}";
const JS: &[u8] = b"export const boot = () => 'luthesca';";
const WASM: &[u8] = b"\0asm\x01\0\0\0fixture-wasm-bytes";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfixture-image-bytes";

fn fixture() -> Assets {
    Assets::build(vec![
        ("index.html".to_owned(), INDEX),
        ("css/tokens.css".to_owned(), CSS),
        ("js/app.js".to_owned(), JS),
        ("img/logo.png".to_owned(), PNG),
        ("data/blob.bin".to_owned(), WASM),
        (
            "wasm/luthesca_wasm.js".to_owned(),
            b"export function initSync() {}",
        ),
        ("wasm/luthesca_wasm_bg.wasm".to_owned(), WASM),
        ("wasm/manifest.json".to_owned(), b"{}"),
    ])
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    headers
}

fn get(store: &Assets, target: &str, pairs: &[(&str, &str)]) -> Response {
    respond(store, &target.parse::<Uri>().unwrap(), &headers(pairs))
}

fn header(response: &Response, name: header::HeaderName) -> &str {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

#[test]
fn asset_routers_build_without_route_conflicts() {
    let _files: Router<()> = files_router();
    let _combined: Router<()> = router();
}

#[tokio::test]
async fn spa_fallback_serves_the_shell_for_client_routes() {
    let store = fixture();
    let shell = respond_spa(
        &store,
        &"/library/42".parse::<Uri>().unwrap(),
        &headers(&[]),
    );
    assert_eq!(shell.status(), StatusCode::OK);
    assert_eq!(
        header(&shell, header::CONTENT_TYPE),
        "text/html; charset=utf-8"
    );
    assert_eq!(header(&shell, header::CACHE_CONTROL), CACHE_REVALIDATE);
    let body = to_bytes(shell.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..], INDEX);

    let asset = respond_spa(
        &store,
        &"/css/tokens.css".parse::<Uri>().unwrap(),
        &headers(&[]),
    );
    assert_eq!(
        header(&asset, header::CONTENT_TYPE),
        "text/css; charset=utf-8"
    );

    let missing = respond_spa(&store, &"/nope.js".parse::<Uri>().unwrap(), &headers(&[]));
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    let hostile = respond_spa(
        &store,
        &"/../etc/passwd".parse::<Uri>().unwrap(),
        &headers(&[]),
    );
    assert_eq!(hostile.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn content_types_and_etag_hashes() {
    let store = fixture();
    for (target, expected) in [
        ("/index.html", "text/html; charset=utf-8"),
        ("/css/tokens.css", "text/css; charset=utf-8"),
        ("/js/app.js", "text/javascript; charset=utf-8"),
        ("/wasm/luthesca_wasm_bg.wasm", "application/wasm"),
        ("/wasm/manifest.json", "application/json"),
        ("/img/logo.png", "image/png"),
        ("/data/blob.bin", "application/octet-stream"),
    ] {
        let response = get(&store, target, &[]);
        assert_eq!(response.status(), StatusCode::OK, "{target}");
        assert_eq!(
            header(&response, header::CONTENT_TYPE),
            expected,
            "{target}"
        );
    }
    let response = get(&store, "/css/tokens.css", &[]);
    let etag = header(&response, header::ETAG);
    assert_eq!(etag, format!("\"{}\"", sha256_hex(CSS)));
    assert_eq!(header(&response, header::CACHE_CONTROL), CACHE_SHORT);
    assert_eq!(
        get(&store, "/missing.css", &[]).status(),
        StatusCode::NOT_FOUND
    );
}

#[test]
fn if_none_match_returns_304() {
    let store = fixture();
    let etag = header(&get(&store, "/css/tokens.css", &[]), header::ETAG).to_owned();
    for candidate in [
        etag.clone(),
        format!("W/{etag}"),
        format!("\"nope\", {etag}"),
        "*".into(),
    ] {
        let response = get(
            &store,
            "/css/tokens.css",
            &[("if-none-match", candidate.as_str())],
        );
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(header(&response, header::ETAG), etag);
        assert_eq!(header(&response, header::CACHE_CONTROL), CACHE_SHORT);
    }
    let response = get(&store, "/css/tokens.css", &[("if-none-match", "\"beef\"")]);
    assert_eq!(response.status(), StatusCode::OK);
}

#[test]
fn cache_control_policy() {
    let store = fixture();
    let sha = sha256_hex(CSS);
    let hashed = format!("/css/tokens.css?v={}", &sha[..16]);
    assert_eq!(
        header(&get(&store, &hashed, &[]), header::CACHE_CONTROL),
        CACHE_IMMUTABLE
    );
    for bad in [
        "/css/tokens.css",
        "/css/tokens.css?v=deadbeef",
        "/css/tokens.css?v=xyz",
    ] {
        assert_eq!(
            header(&get(&store, bad, &[]), header::CACHE_CONTROL),
            CACHE_SHORT,
            "{bad}"
        );
    }
    assert_eq!(
        header(&get(&store, "/index.html", &[]), header::CACHE_CONTROL),
        CACHE_REVALIDATE
    );
}

#[test]
fn traversal_and_encoded_paths_are_rejected() {
    let store = fixture();
    for target in [
        "/../etc/passwd",
        "/css/../../etc/passwd",
        "/%2e%2e/%2e%2e/etc/passwd",
        "/css//tokens.css",
        "/css/./tokens.css",
        "/css/tokens.css/",
    ] {
        assert_eq!(
            get(&store, target, &[]).status(),
            StatusCode::BAD_REQUEST,
            "{target}"
        );
    }
    assert_eq!(
        normalize_url_path("/css/tokens.css"),
        Some("css/tokens.css")
    );
    for hostile in ["//etc/passwd", "/../etc/passwd", "/a\\b", "/a%20b"] {
        assert_eq!(normalize_url_path(hostile), None, "{hostile}");
    }
}

#[tokio::test]
async fn compression_round_trips_and_varies_etag() {
    let store = fixture();
    let identity = get(&store, "/css/tokens.css", &[]);
    let identity_etag = header(&identity, header::ETAG).to_owned();
    let gzip = get(&store, "/css/tokens.css", &[("accept-encoding", "gzip")]);
    assert_eq!(header(&gzip, header::CONTENT_ENCODING), "gzip");
    assert_eq!(header(&gzip, header::VARY), "Accept-Encoding");
    assert_ne!(header(&gzip, header::ETAG), identity_etag);
    let body = to_bytes(gzip.into_body(), usize::MAX).await.unwrap();
    let mut decoded = Vec::new();
    std::io::Read::read_to_end(
        &mut flate2::read::GzDecoder::new(body.as_ref()),
        &mut decoded,
    )
    .unwrap();
    assert_eq!(decoded, CSS);

    let zstd = get(&store, "/js/app.js", &[("accept-encoding", "gzip, zstd")]);
    assert_eq!(header(&zstd, header::CONTENT_ENCODING), "zstd");
    let body = to_bytes(zstd.into_body(), usize::MAX).await.unwrap();
    assert_eq!(zstd::stream::decode_all(body.as_ref()).unwrap(), JS);
}

#[test]
fn encoding_negotiation_honors_q_values_and_binary_assets() {
    let store = fixture();
    let gzip = get(
        &store,
        "/css/tokens.css",
        &[("accept-encoding", "zstd;q=0.1, gzip;q=0.9")],
    );
    assert_eq!(header(&gzip, header::CONTENT_ENCODING), "gzip");
    let identity_preferred = get(
        &store,
        "/css/tokens.css",
        &[("accept-encoding", "gzip;q=0.5, identity;q=0.9")],
    );
    assert!(
        identity_preferred
            .headers()
            .get(header::CONTENT_ENCODING)
            .is_none()
    );
    let unsupported = get(&store, "/css/tokens.css", &[("accept-encoding", "br")]);
    assert!(
        unsupported
            .headers()
            .get(header::CONTENT_ENCODING)
            .is_none()
    );
    assert_eq!(
        get(
            &store,
            "/css/tokens.css",
            &[("accept-encoding", "gzip;q=0, identity;q=0")]
        )
        .status(),
        StatusCode::NOT_ACCEPTABLE
    );
    let png = get(
        &store,
        "/img/logo.png",
        &[("accept-encoding", "gzip, zstd")],
    );
    assert_eq!(png.status(), StatusCode::OK);
    assert!(png.headers().get(header::CONTENT_ENCODING).is_none());
}

#[test]
fn wasm_package_aliases_are_served() {
    let store = fixture();
    for target in ["/wasm/luthesca_wasm_bg.wasm", "/pkg/luthesca_wasm_bg.wasm"] {
        let response = get(&store, target, &[]);
        assert_eq!(response.status(), StatusCode::OK, "{target}");
        assert_eq!(header(&response, header::CONTENT_TYPE), "application/wasm");
    }
    assert!(store.resolve("wasm/manifest.json").is_some());
}

#[test]
fn missing_required_assets_are_reported() {
    let empty = Assets::build(Vec::new());
    assert!(empty.is_empty());
    assert_eq!(empty.missing_required(), REQUIRED_ASSETS.to_vec());
    assert_eq!(
        empty.validate(),
        Err(MissingAssets {
            missing: REQUIRED_ASSETS.to_vec()
        })
    );
    assert_eq!(fixture().validate(), Ok(()));
    assert_eq!(
        Assets::build(vec![("index.html".to_owned(), INDEX)]).validate(),
        Err(MissingAssets {
            missing: vec!["wasm/luthesca_wasm.js", "wasm/luthesca_wasm_bg.wasm"]
        })
    );
}

#[tokio::test]
async fn spa_shell_fallback_and_embedded_store() {
    let store = fixture();
    let sha = sha256_hex(INDEX);
    assert_eq!(
        header(&get(&store, "/index.html", &[]), header::ETAG),
        format!("\"{sha}\"")
    );
    let shell = store.resolve("index.html").unwrap();
    let response = respond_asset(shell, &"/library/42".parse::<Uri>().unwrap(), &headers(&[]));
    assert_eq!(header(&response, header::CACHE_CONTROL), CACHE_REVALIDATE);
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(&body[..], INDEX);

    // The real embedded tree (web/ + wasm pkg) must be servable end to end.
    let embedded = assets();
    if embedded.is_empty() {
        return;
    }
    for path in embedded.paths().collect::<Vec<_>>() {
        let asset = embedded.resolve(path).unwrap();
        assert_eq!(asset.sha256().len(), 64, "{path}");
        assert!(!asset.mime().is_empty(), "{path}");
        assert!(normalize_url_path(&format!("/{path}")).is_some(), "{path}");
        let response = respond(
            embedded,
            &format!("/{path}").parse::<Uri>().unwrap(),
            &HeaderMap::new(),
        );
        assert_eq!(response.status(), StatusCode::OK, "{path}");
    }
    assert!(wasm_manifest().is_none_or(|json| json.starts_with('{')));
}

#[tokio::test]
async fn html_shell_and_spa_fallback_send_hardening_headers() {
    let store = fixture();
    for target in ["/", "/index.html", "/library/42", "/series/7"] {
        let response = respond_spa(&store, &target.parse::<Uri>().unwrap(), &HeaderMap::new());
        assert_eq!(response.status(), StatusCode::OK, "{target}");
        assert_eq!(
            header(&response, header::CONTENT_SECURITY_POLICY),
            "frame-ancestors 'none'",
            "{target}"
        );
        assert_eq!(
            header(&response, header::X_FRAME_OPTIONS),
            "DENY",
            "{target}"
        );
        assert_eq!(
            header(&response, header::REFERRER_POLICY),
            "same-origin",
            "{target}"
        );
        assert_eq!(
            header(&response, header::X_CONTENT_TYPE_OPTIONS),
            "nosniff",
            "{target}"
        );
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&body[..], INDEX, "{target}");
    }

    // The async production path emits the same headers.
    let async_shell = respond_spa_async(
        &store,
        &"/library/42".parse::<Uri>().unwrap(),
        &HeaderMap::new(),
    )
    .await;
    assert_eq!(
        header(&async_shell, header::CONTENT_SECURITY_POLICY),
        "frame-ancestors 'none'"
    );
    assert_eq!(header(&async_shell, header::X_FRAME_OPTIONS), "DENY");
    assert_eq!(header(&async_shell, header::REFERRER_POLICY), "same-origin");

    // Non-HTML assets keep nosniff but are not framed as documents.
    let css = get(&store, "/css/tokens.css", &[]);
    assert_eq!(header(&css, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert!(css.headers().get(header::CONTENT_SECURITY_POLICY).is_none());
    assert!(css.headers().get(header::X_FRAME_OPTIONS).is_none());

    // 304 shell revalidation keeps the hardening headers too.
    let etag = header(&get(&store, "/", &[]), header::ETAG).to_owned();
    let response = get(&store, "/", &[("if-none-match", etag.as_str())]);
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        header(&response, header::CONTENT_SECURITY_POLICY),
        "frame-ancestors 'none'"
    );
    assert_eq!(header(&response, header::X_FRAME_OPTIONS), "DENY");
    assert_eq!(header(&response, header::REFERRER_POLICY), "same-origin");
    assert_eq!(header(&response, header::X_CONTENT_TYPE_OPTIONS), "nosniff");
}
