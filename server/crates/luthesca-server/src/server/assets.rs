//! Embedded static assets: the zero-bundler web shell + WASM package (T4.1).
//!
//! §A.1.7 ships Luthesca as a **single self-contained executable**: this module
//! embeds the pure HTML/CSS/ES-module client from `client/web/` and the
//! `wasm-bindgen` package from `server/crates/luthesca-wasm/pkg/` at compile time.
//! `build.rs` stages both trees into `$OUT_DIR/assets/` (`web/` at the URL
//! root, the WASM package under `wasm/`) and this module wraps the resulting
//! [`include_dir`] tree with:
//!
//! - SHA-256 **ETags** (quoted content hashes) and `If-None-Match` → `304`;
//! - `Cache-Control: … immutable` for content-hashed URLs (`?v=<sha256>`),
//!   `no-cache` for HTML (the shell must revalidate) and a short TTL otherwise;
//! - lazy **zstd/gzip** variants negotiated from `Accept-Encoding`
//!   (`Vary: Accept-Encoding`, per-coding ETags);
//! - strict path-traversal rejection;
//! - graceful behaviour while `web/`/`pkg/` are still being built
//!   (`validate()` reports the missing required files).
//!
//! # Mount API (for T2.2's router assembly)
//!
//! ```ignore
//! use luthesca_server::server::assets;
//!
//! // Merge the asset routes (GET/HEAD "/" + the SPA-aware catch-all). Static
//! // routes registered on other routers win over the `/{*path}` catch-all.
//! let app = axum::Router::new().merge(api::router()).merge(assets::router());
//! // Alternative: `Router::new().fallback(assets::serve_spa)` when no catch-all
//! // is merged; `assets::files_router()` is the catch-all route without `/`.
//!
//! // Startup diagnostics: after `scripts/build-wasm.sh`, call
//! assets::validate()?; // Err lists index.html / wasm/* files that are absent
//! ```
//!
//! URL mapping: `/` → `index.html`, `/css/tokens.css` → `web/css/tokens.css`,
//! `/wasm/luthesca_wasm.js` (also `/pkg/…`) → the wasm-bindgen package.
//! Static routes registered elsewhere win over the `/{*path}` catch-all, and
//! `serve_asset(uri, headers)` is exported for use as a plain fallback handler.

use std::collections::HashMap;
use std::fmt;
use std::io::Write;
use std::sync::OnceLock;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use axum::routing::get;
use bytes::Bytes;
use include_dir::{Dir, include_dir};

use super::services::if_none_match_matches;
use crate::crypto::sha256_hex;

/// Files the running client cannot work without (§A.1.7).
pub const REQUIRED_ASSETS: [&str; 3] = [
    "index.html",
    "wasm/luthesca_wasm.js",
    "wasm/luthesca_wasm_bg.wasm",
];

const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";
const CACHE_REVALIDATE: &str = "no-cache";
const CACHE_SHORT: &str = "public, max-age=300";

/// The staged asset tree produced by `build.rs` (always present, possibly
/// incomplete while the frontend is still being written).
static EMBEDDED: Dir<'static> = include_dir!("$OUT_DIR/assets");
static STORE: OnceLock<Assets> = OnceLock::new();

/// One embedded file with its content hash and lazily built compressed forms.
pub struct Asset {
    path: String,
    bytes: &'static [u8],
    mime: String,
    mime_header: Option<HeaderValue>,
    sha256: String,
    etag_identity: String,
    etag_gzip: String,
    etag_zstd: String,
    etag_identity_header: Option<HeaderValue>,
    etag_gzip_header: Option<HeaderValue>,
    etag_zstd_header: Option<HeaderValue>,
    gzip: OnceLock<Bytes>,
    zstd: OnceLock<Bytes>,
}

impl Asset {
    /// URL-relative path (`css/tokens.css`, `wasm/luthesca_wasm_bg.wasm`, …).
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Raw file contents.
    #[must_use]
    pub fn bytes(&self) -> &'static [u8] {
        self.bytes
    }

    /// Content-Type served for this file.
    #[must_use]
    pub fn mime(&self) -> &str {
        &self.mime
    }

    /// Lowercase hex SHA-256 of the raw contents (the ETag body).
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Quoted strong ETag for the identity representation.
    #[must_use]
    pub fn etag(&self) -> String {
        self.etag_identity.clone()
    }

    fn etag_for(&self, encoding: Encoding) -> &str {
        match encoding {
            Encoding::Identity => &self.etag_identity,
            Encoding::Gzip => &self.etag_gzip,
            Encoding::Zstd => &self.etag_zstd,
        }
    }

    fn etag_header_for(&self, encoding: Encoding) -> Option<&HeaderValue> {
        match encoding {
            Encoding::Identity => self.etag_identity_header.as_ref(),
            Encoding::Gzip => self.etag_gzip_header.as_ref(),
            Encoding::Zstd => self.etag_zstd_header.as_ref(),
        }
    }

    fn is_html(&self) -> bool {
        self.mime.starts_with("text/html")
    }

    fn is_compressible(&self) -> bool {
        let base = self.mime.split(';').next().unwrap_or(&self.mime).trim();
        base.starts_with("text/")
            || matches!(
                base,
                "application/json"
                    | "application/javascript"
                    | "application/manifest+json"
                    | "application/wasm"
                    | "application/xml"
                    | "application/xhtml+xml"
                    | "image/svg+xml"
            )
    }

    fn compression_cache(&self, encoding: Encoding) -> Option<&OnceLock<Bytes>> {
        match encoding {
            Encoding::Gzip => Some(&self.gzip),
            Encoding::Zstd => Some(&self.zstd),
            Encoding::Identity => None,
        }
    }

    /// Returns the compressed representation, computing it on the blocking pool
    /// on first use so zstd/gzip of large assets never runs on a Tokio worker.
    async fn compressed_async(&self, encoding: Encoding) -> Option<Bytes> {
        if !self.is_compressible() {
            return None;
        }
        let cache = self.compression_cache(encoding)?;
        if let Some(data) = cache.get() {
            return (!data.is_empty()).then(|| data.clone());
        }
        let bytes = self.bytes;
        let computed = tokio::task::spawn_blocking(move || match encoding {
            Encoding::Gzip => gzip_bytes(bytes),
            Encoding::Zstd => zstd_bytes(bytes),
            Encoding::Identity => Bytes::new(),
        })
        .await
        .unwrap_or_default();
        let data = cache.get_or_init(|| computed);
        (!data.is_empty()).then(|| data.clone())
    }

    /// Synchronous compression used only by the unit-test response helpers.
    #[cfg(test)]
    fn compressed(&self, encoding: Encoding) -> Option<Bytes> {
        if !self.is_compressible() {
            return None;
        }
        let cache = self.compression_cache(encoding)?;
        let data = cache.get_or_init(|| match encoding {
            Encoding::Gzip => gzip_bytes(self.bytes),
            Encoding::Zstd => zstd_bytes(self.bytes),
            Encoding::Identity => Bytes::new(),
        });
        (!data.is_empty()).then(|| data.clone())
    }
}

impl fmt::Debug for Asset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Asset")
            .field("path", &self.path)
            .field("mime", &self.mime)
            .field("sha256", &self.sha256)
            .finish_non_exhaustive()
    }
}

/// The whole embedded asset store.
#[derive(Debug, Default)]
pub struct Assets {
    entries: Vec<Asset>,
    aliases: HashMap<String, usize>,
}

impl Assets {
    fn build(entries: Vec<(String, &'static [u8])>) -> Self {
        let mut store = Self::default();
        for (path, bytes) in entries {
            let position = store.entries.len();
            let mime = mime_for_path(&path);
            let mime_header = HeaderValue::from_str(&mime).ok();
            let sha256 = sha256_hex(bytes);
            let etag_identity = format!("\"{sha256}\"");
            let etag_gzip = format!("\"{sha256}{}\"", Encoding::Gzip.suffix());
            let etag_zstd = format!("\"{sha256}{}\"", Encoding::Zstd.suffix());
            let etag_identity_header = HeaderValue::from_str(&etag_identity).ok();
            let etag_gzip_header = HeaderValue::from_str(&etag_gzip).ok();
            let etag_zstd_header = HeaderValue::from_str(&etag_zstd).ok();
            store.entries.push(Asset {
                path: path.clone(),
                bytes,
                mime,
                mime_header,
                sha256,
                etag_identity,
                etag_gzip,
                etag_zstd,
                etag_identity_header,
                etag_gzip_header,
                etag_zstd_header,
                gzip: OnceLock::new(),
                zstd: OnceLock::new(),
            });
            store.aliases.insert(path.clone(), position);
            if let Some(rest) = path.strip_prefix("wasm/") {
                store.aliases.insert(format!("pkg/{rest}"), position);
            }
        }
        store
    }

    fn from_dir(dir: &'static Dir<'static>) -> Self {
        let mut entries = Vec::new();
        collect_files(dir, &mut entries);
        Self::build(entries)
    }

    /// Number of embedded files.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing was embedded at all (frontend not built yet).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up a normalized path (also accepts the `/pkg/…` WASM alias).
    #[must_use]
    pub fn resolve(&self, path: &str) -> Option<&Asset> {
        self.aliases
            .get(path)
            .and_then(|position| self.entries.get(*position))
    }

    /// Every embedded path, in deterministic order.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.path.as_str())
    }

    /// Required assets that are not embedded yet.
    #[must_use]
    pub fn missing_required(&self) -> Vec<&'static str> {
        REQUIRED_ASSETS
            .into_iter()
            .filter(|required| self.resolve(required).is_none())
            .collect()
    }

    /// Fails when the client bundle is incomplete (call at server startup).
    ///
    /// # Errors
    ///
    /// Returns [`MissingAssets`] listing every required file that is absent.
    pub fn validate(&self) -> Result<(), MissingAssets> {
        let missing = self.missing_required();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(MissingAssets { missing })
        }
    }
}

/// The global embedded store (initialized on first request/validation).
#[must_use]
pub fn assets() -> &'static Assets {
    STORE.get_or_init(|| Assets::from_dir(&EMBEDDED))
}

/// Fails when the embedded web client is incomplete.
///
/// # Errors
///
/// Returns [`MissingAssets`] listing the required files that are absent (run
/// `scripts/build-wasm.sh` to produce the WASM package, T4.3 for `index.html`).
pub fn validate() -> Result<(), MissingAssets> {
    assets().validate()
}

/// Required embedded files that are missing from the current build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingAssets {
    /// Required URL paths that are not embedded.
    pub missing: Vec<&'static str>,
}

impl fmt::Display for MissingAssets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "embedded client is incomplete, missing: {}",
            self.missing.join(", ")
        )
    }
}

impl std::error::Error for MissingAssets {}

/// The embedded `pkg/manifest.json` produced by `scripts/build-wasm.sh`.
#[must_use]
pub fn wasm_manifest() -> Option<&'static str> {
    let asset = assets().resolve("wasm/manifest.json")?;
    std::str::from_utf8(asset.bytes()).ok()
}

/// Asset routes for GET/HEAD: `/` plus a `/{*path}` file catch-all.
///
/// Mount with `.merge(assets::router())`; any more specific route registered on
/// the same router wins over the catch-all. Use [`serve_spa`] as the router's
/// fallback to serve `index.html` for client-side routes.
pub fn router<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    files_router().route("/", get(serve_index))
}

/// File catch-all only (`/{*path}`), without the `/` shell route.
///
/// Merge this when another module owns `/` (e.g. T2.2 serving its own
/// `index.html` handler); the two routers must not both register `/`.
pub fn files_router<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    Router::new().route("/{*path}", get(serve_spa))
}

/// Fallback handler: serves embedded files, or `index.html` for extension-less
/// client-side routes (`/library`, `/series/42`, …).
pub async fn serve_spa(uri: Uri, headers: HeaderMap) -> Response {
    respond_spa_async(assets(), &uri, &headers).await
}

/// Resolution outcome for one request path: an embedded asset or an error.
enum Resolved<'a> {
    Asset(&'a Asset),
    Response(Response),
}

fn resolve_asset<'a>(store: &'a Assets, uri: &Uri) -> Resolved<'a> {
    let relative = if uri.path() == "/" {
        "index.html"
    } else if let Some(relative) = normalize_url_path(uri.path()) {
        relative
    } else {
        return Resolved::Response(plain(StatusCode::BAD_REQUEST, "invalid asset path"));
    };
    match store.resolve(relative) {
        Some(asset) => Resolved::Asset(asset),
        None => Resolved::Response(plain(StatusCode::NOT_FOUND, "asset not found")),
    }
}

fn resolve_spa<'a>(store: &'a Assets, uri: &Uri) -> Resolved<'a> {
    let path = uri.path();
    if path == "/" {
        return resolve_asset(store, uri);
    }
    let candidate = if path.ends_with('/') && !path.ends_with("//") {
        path.trim_end_matches('/')
    } else {
        path
    };
    let Some(relative) = normalize_url_path(candidate) else {
        return Resolved::Response(plain(StatusCode::BAD_REQUEST, "invalid asset path"));
    };
    if !path.ends_with('/')
        && let Some(asset) = store.resolve(relative)
    {
        return Resolved::Asset(asset);
    }
    let has_extension = relative
        .rsplit('/')
        .next()
        .is_some_and(|last| last.contains('.'));
    if has_extension {
        return Resolved::Response(plain(StatusCode::NOT_FOUND, "asset not found"));
    }
    match store.resolve("index.html") {
        Some(index) => Resolved::Asset(index),
        None => Resolved::Response(plain(
            StatusCode::SERVICE_UNAVAILABLE,
            "web client is not embedded yet (run scripts/build-wasm.sh and build the web shell)",
        )),
    }
}

async fn respond_spa_async(store: &Assets, uri: &Uri, headers: &HeaderMap) -> Response {
    match resolve_spa(store, uri) {
        Resolved::Asset(asset) => respond_asset_async(asset, uri, headers).await,
        Resolved::Response(response) => response,
    }
}

#[cfg(test)]
fn respond_spa(store: &Assets, uri: &Uri, headers: &HeaderMap) -> Response {
    match resolve_spa(store, uri) {
        Resolved::Asset(asset) => respond_asset(asset, uri, headers),
        Resolved::Response(response) => response,
    }
}

/// Serves one embedded asset by request URI (fallback-handler friendly).
pub async fn serve_asset(uri: Uri, headers: HeaderMap) -> Response {
    respond_async(assets(), &uri, &headers).await
}

async fn serve_index(headers: HeaderMap) -> Response {
    respond_async(assets(), &Uri::from_static("/"), &headers).await
}

async fn respond_async(store: &Assets, uri: &Uri, headers: &HeaderMap) -> Response {
    match resolve_asset(store, uri) {
        Resolved::Asset(asset) => respond_asset_async(asset, uri, headers).await,
        Resolved::Response(response) => response,
    }
}

#[cfg(test)]
fn respond(store: &Assets, uri: &Uri, headers: &HeaderMap) -> Response {
    match resolve_asset(store, uri) {
        Resolved::Asset(asset) => respond_asset(asset, uri, headers),
        Resolved::Response(response) => response,
    }
}

/// Negotiated encoding, ETag and cache policy for one asset response.
struct AssetPlan {
    encoding: Encoding,
    cache: &'static str,
}

fn plan_asset(asset: &Asset, uri: &Uri, headers: &HeaderMap) -> Result<AssetPlan, Response> {
    let accept = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok());
    let Ok(encoding) = negotiate(accept, asset.is_compressible()) else {
        return Err(plain(
            StatusCode::NOT_ACCEPTABLE,
            "no acceptable content encoding",
        ));
    };
    let etag = asset.etag_for(encoding);
    let cache = cache_control(asset, uri);
    if if_none_match_matches(headers, etag) {
        return Err(not_modified(asset, encoding, cache));
    }
    Ok(AssetPlan { encoding, cache })
}

async fn respond_asset_async(asset: &Asset, uri: &Uri, headers: &HeaderMap) -> Response {
    match plan_asset(asset, uri, headers) {
        Err(response) => response,
        Ok(plan) => {
            let compressed = asset.compressed_async(plan.encoding).await;
            finish_asset_response(asset, &plan, compressed)
        }
    }
}

#[cfg(test)]
fn respond_asset(asset: &Asset, uri: &Uri, headers: &HeaderMap) -> Response {
    match plan_asset(asset, uri, headers) {
        Err(response) => response,
        Ok(plan) => finish_asset_response(asset, &plan, asset.compressed(plan.encoding)),
    }
}

fn finish_asset_response(asset: &Asset, plan: &AssetPlan, compressed: Option<Bytes>) -> Response {
    let (body, content_encoding) = match compressed {
        Some(data) => {
            let encoding_name = match plan.encoding {
                Encoding::Gzip => Some("gzip"),
                Encoding::Zstd => Some("zstd"),
                Encoding::Identity => None,
            };
            (Body::from(data), encoding_name)
        }
        None => (Body::from(Bytes::from_static(asset.bytes())), None),
    };
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    let out = response.headers_mut();
    if let Some(value) = asset.mime_header.as_ref() {
        out.insert(header::CONTENT_TYPE, value.clone());
    }
    if let Some(value) = asset.etag_header_for(plan.encoding) {
        out.insert(header::ETAG, value.clone());
    }
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(plan.cache));
    if let Some(name) = content_encoding {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static(name));
    }
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    super::reader_extra::set_header(out, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if asset.is_html() {
        apply_html_security_headers(out);
    }
    response
}

/// Hardening headers for the HTML shell and SPA fallback responses.
fn apply_html_security_headers(headers: &mut HeaderMap) {
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, "frame-ancestors 'none'"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::REFERRER_POLICY, "same-origin"),
    ] {
        super::reader_extra::set_header(headers, name, value);
    }
}

fn not_modified(asset: &Asset, encoding: Encoding, cache: &'static str) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NOT_MODIFIED;
    let out = response.headers_mut();
    if let Some(value) = asset.etag_header_for(encoding) {
        out.insert(header::ETAG, value.clone());
    }
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    super::reader_extra::set_header(out, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    if asset.is_html() {
        apply_html_security_headers(out);
    }
    response
}

fn plain(status: StatusCode, message: &'static str) -> Response {
    let mut response = Response::new(Body::from(message));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

fn cache_control(asset: &Asset, uri: &Uri) -> &'static str {
    if asset.is_html() {
        return CACHE_REVALIDATE;
    }
    if uri
        .query()
        .is_some_and(|query| query_matches_hash(query, &asset.sha256))
    {
        CACHE_IMMUTABLE
    } else {
        CACHE_SHORT
    }
}

/// `?v=<sha256>` (or `h=`/`hash=`) marks a content-hashed, immutable URL.
fn query_matches_hash(query: &str, sha256: &str) -> bool {
    query.split('&').any(|pair| {
        let Some((key, value)) = pair.split_once('=') else {
            return false;
        };
        if !matches!(key.trim(), "v" | "h" | "hash") {
            return false;
        }
        let value = value.trim();
        (8..=64).contains(&value.len())
            && value.bytes().all(|byte| byte.is_ascii_hexdigit())
            && sha256.starts_with(&value.to_ascii_lowercase())
    })
}

/// Validated URL-relative path, or `None` for traversal/percent/hostile input.
fn normalize_url_path(path: &str) -> Option<&str> {
    let relative = path.strip_prefix('/')?;
    if relative.is_empty() || relative.len() > 1024 {
        return None;
    }
    if relative.contains('\\') || relative.contains('%') {
        return None;
    }
    if relative.chars().any(char::is_control) {
        return None;
    }
    for segment in relative.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        let allowed = segment.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'~' | b'@' | b'+')
        });
        if !allowed {
            return None;
        }
    }
    Some(relative)
}

/// Which content coding to use for one response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Identity,
    Gzip,
    Zstd,
}

impl Encoding {
    fn suffix(self) -> &'static str {
        match self {
            Self::Identity => "",
            Self::Gzip => "-gzip",
            Self::Zstd => "-zstd",
        }
    }
}

/// Picks the best supported coding honoring `q=` weights (zstd > gzip > identity
/// on ties). `Err(())` means the client refused everything we can produce.
fn negotiate(accept: Option<&str>, compressible: bool) -> Result<Encoding, ()> {
    let Some(header) = accept.filter(|value| !value.trim().is_empty()) else {
        return Ok(Encoding::Identity);
    };
    let mut gzip: Option<f64> = None;
    let mut zstd: Option<f64> = None;
    let mut identity: Option<f64> = None;
    let mut wildcard: Option<f64> = None;
    for item in header.split(',') {
        let mut parts = item.split(';');
        let Some(token) = parts.next() else {
            continue;
        };
        let token = token.trim().to_ascii_lowercase();
        if token.is_empty() {
            continue;
        }
        let quality = quality(&mut parts);
        match token.as_str() {
            "gzip" | "x-gzip" => merge(&mut gzip, quality),
            "zstd" => merge(&mut zstd, quality),
            "identity" => merge(&mut identity, quality),
            "*" => merge(&mut wildcard, quality),
            _ => {}
        }
    }

    // `identity` is acceptable by default but excluded by `identity;q=0` or
    // `*;q=0`. When it is only *implicitly* acceptable it is a fallback rather
    // than a competitor, so an explicit `gzip;q=0.9` still wins (browser
    // behaviour, nginx/tower semantics).
    let identity_allowed = identity.map_or_else(|| wildcard != Some(0.0), |quality| quality > 0.0);
    let candidates = [
        (zstd.or(wildcard).unwrap_or(0.0), Encoding::Zstd),
        (gzip.or(wildcard).unwrap_or(0.0), Encoding::Gzip),
    ];
    let mut best_compression: Option<(f64, Encoding)> = None;
    for (quality, encoding) in candidates {
        if quality <= 0.0 || !quality.is_finite() {
            continue;
        }
        best_compression = match best_compression {
            Some((best_quality, _)) if best_quality >= quality => best_compression,
            _ => Some((quality, encoding)),
        };
    }

    if !compressible {
        if identity_allowed {
            return Ok(Encoding::Identity);
        }
        return best_compression.map(|(_, encoding)| encoding).ok_or(());
    }
    match best_compression {
        Some((compressed_quality, encoding)) => {
            let identity_preferred = identity.is_some_and(|quality| quality > compressed_quality);
            if identity_preferred {
                Ok(Encoding::Identity)
            } else {
                Ok(encoding)
            }
        }
        None if identity_allowed => Ok(Encoding::Identity),
        None => Err(()),
    }
}

fn merge(slot: &mut Option<f64>, quality: f64) {
    *slot = Some(slot.map_or(quality, |current| current.max(quality)));
}

fn quality<'a>(params: &mut impl Iterator<Item = &'a str>) -> f64 {
    for param in params {
        let Some((key, value)) = param.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("q") {
            return value
                .trim()
                .parse::<f64>()
                .map_or(1.0, |quality| quality.clamp(0.0, 1.0));
        }
    }
    1.0
}

fn gzip_bytes(bytes: &[u8]) -> Bytes {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    if encoder.write_all(bytes).is_err() {
        return Bytes::new();
    }
    encoder.finish().map_or_else(|_| Bytes::new(), Bytes::from)
}

fn zstd_bytes(bytes: &[u8]) -> Bytes {
    zstd::bulk::compress(bytes, 19).map_or_else(|_| Bytes::new(), Bytes::from)
}

fn mime_for_path(path: &str) -> String {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8".to_owned(),
        "css" => "text/css; charset=utf-8".to_owned(),
        "js" | "mjs" => "text/javascript; charset=utf-8".to_owned(),
        "json" | "map" => "application/json".to_owned(),
        "wasm" => "application/wasm".to_owned(),
        "svg" => "image/svg+xml".to_owned(),
        "webmanifest" => "application/manifest+json".to_owned(),
        "txt" | "md" => "text/plain; charset=utf-8".to_owned(),
        "xml" => "application/xml".to_owned(),
        "woff" => "font/woff".to_owned(),
        "woff2" => "font/woff2".to_owned(),
        _ => mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string(),
    }
}

fn collect_files(dir: &'static Dir<'static>, entries: &mut Vec<(String, &'static [u8])>) {
    for file in dir.files() {
        let path = file.path().to_string_lossy().replace('\\', "/");
        entries.push((path, file.contents()));
    }
    for child in dir.dirs() {
        collect_files(child, entries);
    }
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
