//! Per-process HTTP services shared by the T3.6 route modules.
//!
//! [`AppState`](super::AppState) owns the immutable dependencies T2.2 needs
//! (config, SQLite pools, keys, limiter). The catalog/media/admin/SSE routes
//! also need an *integration* layer that T2.2 does not know about:
//!
//! * [`Registry`] — the concrete `FormatAdapter`s (`cbz`, `pdf`, `epub`, …)
//!   registered once from configuration; media routes resolve a persisted
//!   `works.format` through it.
//! * [`CoverStore`] — the content-addressed cover cache directories
//!   (`storage.covers_dir` + `covers_dir/thumbs`).
//! * [`CatalogHandle`] — the in-memory `nucleo` snapshot for hybrid search,
//!   loaded lazily from SQLite and swapped after every scan.
//! * [`EventBus`] — the `/api/v1/events` SSE broadcast channel.
//! * [`ScanState`] — the single-flight background-scan slot.
//! * the optional [`FsyncBatcherHandle`] — only `/admin/diagnostics` reads it.
//!
//! [`Services::new`] is synchronous and best-effort by construction: it runs
//! inside [`super::build_router`], which cannot fail. A missing `fd`/DjVu
//! toolchain or an unwritable cache directory disables exactly the affected
//! feature (logged once) instead of taking the whole server down; routes that
//! need a disabled service answer with a typed `ApiError` rather than panicking.
//!
//! The 800-LOC modularity ceiling keeps route handlers next to their SQL; this
//! module only holds the shared objects and small helpers.

use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;
use serde::Serialize;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use super::ApiError;
use super::ao3::Ao3Runtime;
use super::events::EventBus;
use super::metadata::MetadataRuntime;
use crate::config::Config;
use crate::crypto::sha256_hex;
use crate::db::Databases;
use crate::formats::Registry;
use crate::formats::mupdf::MupdfAdapter;
use crate::fsync_batcher::{FsyncBatcherHandle, FsyncMetricsSnapshot};
use crate::scanner::covers::CoverStore;
use crate::search::{self, CatalogHandle, FuzzyCatalog};

/// Directory (under `storage.cache_dir`) for the archive hot-unpack cache.
const UNPACK_CACHE_DIR: &str = "unpacked";

/// Directory (under `storage.covers_dir`) for 320 px cover thumbnails.
const COVER_THUMB_DIR: &str = "thumbs";

/// The background-scan slot state (single-flight, one scan at a time).
#[derive(Debug, Clone, Default)]
pub struct ScanState {
    inner: Arc<Mutex<ScanSlot>>,
}

#[derive(Debug, Default)]
struct ScanSlot {
    running: bool,
    scan_id: Option<String>,
    library_id: Option<String>,
    started_at: Option<i64>,
    last: Option<ScanReport>,
}

/// Metrics of the most recent (or currently running) background scan.
///
/// Serialized by `GET /api/v1/admin/diagnostics` and announced through SSE, so
/// every field is a plain stable scalar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ScanReport {
    /// UUIDv7 of this scan run.
    pub scan_id: String,
    /// Library filter, or `null` for an all-libraries scan.
    pub library_id: Option<String>,
    /// Unix milliseconds when the scan started.
    pub started_at: i64,
    /// Unix milliseconds when the scan finished (`0` while running).
    pub finished_at: i64,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
    /// Files produced by `fd`.
    pub discovered: u64,
    /// Files that needed extraction (changed/new).
    pub changed: u64,
    /// Files skipped by the stat gate.
    pub unchanged: u64,
    /// Changed files written/updated in the catalog.
    pub updated: u64,
    /// Catalogued works pruned because their file disappeared.
    pub pruned: u64,
    /// Discovered files classified as non-media.
    pub non_media: u64,
    /// Changed loose raster images discovered but deliberately not catalogued
    /// (`FileClassification::RasterImage`; the `img_dir` grouping stage does not
    /// exist yet). They are never persisted, so every warm scan re-classifies
    /// them — this counter makes that skip visible. Diagnostic only: `non_media`
    /// keeps its existing acceptance semantics (raster skips are not counted
    /// there).
    pub raster_images: u64,
    /// Recoverable per-file errors during extraction.
    pub errors: u64,
    /// Roots protected by the empty-root abort guard.
    pub aborted_roots: u64,
    /// Fatal failure summary, when the scan failed.
    pub error: Option<String>,
}

impl ScanState {
    /// Snapshot of the slot for diagnostics/admin responses.
    #[must_use]
    pub fn snapshot(&self) -> ScanSnapshot {
        let slot = self.inner.lock();
        ScanSnapshot {
            running: slot.running,
            scan_id: slot.scan_id.clone(),
            library_id: slot.library_id.clone(),
            started_at: slot.started_at,
            last: slot.last.clone(),
        }
    }

    /// Claims the single scan slot; returns the scan id to use.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Conflict`] when a scan is already running.
    pub fn try_start(&self, library_id: Option<&str>) -> Result<String, ApiError> {
        let mut slot = self.inner.lock();
        if slot.running {
            return Err(ApiError::Conflict);
        }
        let scan_id = uuid::Uuid::now_v7().to_string();
        slot.running = true;
        slot.scan_id = Some(scan_id.clone());
        slot.library_id = library_id.map(str::to_owned);
        slot.started_at = Some(now_ms());
        Ok(scan_id)
    }

    /// Records the finished report and releases the slot.
    pub fn finish(&self, report: ScanReport) {
        let mut slot = self.inner.lock();
        slot.running = false;
        slot.last = Some(report);
    }

    /// Releases the slot after a failure that produced no report.
    pub fn abort(&self) {
        self.inner.lock().running = false;
    }
}

/// Immutable snapshot of the scan slot for `GET /admin/diagnostics`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ScanSnapshot {
    /// Whether a scan is currently running.
    pub running: bool,
    /// Scan id of the running scan.
    pub scan_id: Option<String>,
    /// Library filter of the running scan.
    pub library_id: Option<String>,
    /// Unix milliseconds when the running scan started.
    pub started_at: Option<i64>,
    /// Report of the last finished scan.
    pub last: Option<ScanReport>,
}

/// The integration services every T3.6 handler receives through
/// `axum::Extension<Arc<Services>>`.
pub struct Services {
    /// SSE broadcast fan-out for `/api/v1/events`.
    pub events: EventBus,
    /// Format adapters registered once at router construction.
    pub formats: Arc<Registry>,
    /// Concrete MuPDF adapter for `/works/{id}/pages/{idx}/text` selectable
    /// text boxes (the registry only stores trait objects; the concrete handle
    /// is needed for `page_text_boxes`). `None` when the MuPDF worker could not
    /// start.
    pub mupdf: Option<Arc<MupdfAdapter>>,
    /// Cover cache directories (`None` when `storage.covers_dir` is unwritable).
    pub covers: Option<CoverStore>,
    /// In-memory fuzzy search snapshot; lazily loaded, swapped after scans.
    pub catalog: Arc<CatalogHandle>,
    /// Background-scan single-flight slot.
    pub scan: ScanState,
    /// Lazy AO3 integration runtime (never opens `ao3.db` when disabled).
    pub ao3: Arc<Ao3Runtime>,
    /// Lazy metadata matching runtime (never makes outbound calls when disabled).
    pub metadata: Arc<MetadataRuntime>,
    /// Serialized checkpointer handle, when `main` supplies one.
    fsync: Mutex<Option<Arc<FsyncBatcherHandle>>>,
    /// Lazily-initialised search catalog flag.
    catalog_ready: tokio::sync::OnceCell<()>,
    /// Process start (diagnostics uptime).
    started: Instant,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Services")
            .field("formats", &self.formats.format_ids())
            .field("mupdf", &self.mupdf.is_some())
            .field("covers", &self.covers.is_some())
            .field("scan", &self.scan.snapshot())
            .finish_non_exhaustive()
    }
}

impl Services {
    /// Builds the integration services from the resolved configuration.
    ///
    /// Never fails: a broken adapter registration or cache directory only
    /// disables that feature and is logged.
    #[must_use]
    pub fn new(state: &super::AppState) -> Arc<Self> {
        let (formats, mupdf) = build_registry(&state.config);
        let covers = open_cover_store(&state.config);
        let events = EventBus::default();
        let catalog = Arc::new(CatalogHandle::default());
        let ao3 = Arc::new(Ao3Runtime::new(
            state.databases.clone(),
            Arc::clone(&state.key),
            events.clone(),
        ));
        let metadata = Arc::new(MetadataRuntime::new(
            Arc::clone(&state.config),
            state.databases.clone(),
            Arc::clone(&state.key),
            events.clone(),
            covers.clone(),
            Arc::clone(&catalog),
        ));
        Arc::new(Self {
            events,
            formats,
            mupdf,
            covers,
            catalog,
            scan: ScanState::default(),
            ao3,
            metadata,
            fsync: Mutex::new(None),
            catalog_ready: tokio::sync::OnceCell::new(),
            started: Instant::now(),
        })
    }

    /// Attaches the T1.2 checkpointer handle used by `/admin/diagnostics`.
    pub fn set_fsync(&self, handle: Arc<FsyncBatcherHandle>) {
        *self.fsync.lock() = Some(handle);
    }

    /// Current checkpointer metrics, when `main` wired the batcher in.
    #[must_use]
    pub fn fsync_metrics(&self) -> Option<FsyncMetricsSnapshot> {
        self.fsync.lock().as_ref().map(|handle| handle.metrics())
    }

    /// Seconds since the router was built (diagnostics).
    #[must_use]
    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// The current `nucleo` catalog snapshot, loading it from SQLite on first
    /// use.
    ///
    /// Returns `None` when the catalog cannot be read; hybrid search then falls
    /// back to FTS5 instead of failing the request.
    pub async fn catalog_snapshot(
        &self,
        databases: &Databases,
        budget_mib: u64,
    ) -> Option<Arc<FuzzyCatalog>> {
        let budget = search::budget_bytes(budget_mib);
        let loaded = self
            .catalog_ready
            .get_or_try_init(|| async {
                let catalog = search::build_catalog(&databases.library_read, budget)
                    .await
                    .map_err(|error| {
                        tracing::error!(%error, "failed to load the in-memory search catalog");
                    })?;
                self.catalog.swap(catalog);
                Ok::<(), ()>(())
            })
            .await;
        loaded.ok().map(|()| self.catalog.snapshot())
    }

    /// Swaps a freshly rebuilt catalog into the search snapshot.
    pub fn install_catalog(&self, catalog: FuzzyCatalog) {
        self.catalog.swap(catalog);
        let _ = self.catalog_ready.set(());
    }

    /// Rebuilds the in-memory `nucleo` catalog from SQLite and swaps it in.
    pub async fn refresh_catalog(&self, databases: &Databases, budget_mib: u64) {
        let budget = search::budget_bytes(budget_mib);
        match search::build_catalog(&databases.library_read, budget).await {
            Ok(catalog) => self.install_catalog(catalog),
            Err(error) => {
                tracing::warn!(%error, "failed to refresh in-memory search catalog");
            }
        }
    }
}

/// Registers every concrete format adapter (best-effort per adapter group).
///
/// Returns the registry plus the concrete [`MupdfAdapter`] handle: the PDF/XPS
/// selectable-text-box route needs the concrete type (the media route registry
/// stores `dyn FormatAdapter` trait objects only).
fn build_registry(config: &Config) -> (Arc<Registry>, Option<Arc<MupdfAdapter>>) {
    use crate::formats::images::TileCache;
    use crate::formats::{
        FormatAdapter, archives, djvu, epub::EpubAdapter, fb2::Fb2Adapter, images,
        markup::HtmlAdapter, markup::MarkdownAdapter, mobi::Azw3Adapter, mobi::MobiAdapter,
        office::DocxAdapter, office::OdtAdapter, plain::PlainTextAdapter, rtf::RtfAdapter,
    };

    let registry = Registry::new();
    let unpack_root = config.storage.cache_dir.join(UNPACK_CACHE_DIR);
    if let Err(error) = archives::register_archive_adapters(&registry, &unpack_root) {
        tracing::warn!(%error, "comic archive adapters disabled");
    }
    if let Err(error) = images::register_image_dir_adapter(&registry) {
        tracing::warn!(%error, "img_dir adapter disabled");
    }
    // One shared 256 MiB tile cache for MuPDF + DjVu (they serve the same
    // reader page sizes); registering each with its own default would reserve
    // up to 2x the blueprint budget (review A1).
    let tiles = Arc::new(TileCache::with_default_budget());
    let mupdf = match MupdfAdapter::with_tile_cache(Arc::clone(&tiles)) {
        Ok(adapter) => {
            let adapter = Arc::new(adapter);
            let trait_object: Arc<dyn FormatAdapter> =
                Arc::clone(&adapter) as Arc<dyn FormatAdapter>;
            registry.register(Arc::clone(&trait_object));
            registry.register_alias("xps", Arc::clone(&trait_object));
            registry.register_extension("xps", Arc::clone(&trait_object));
            registry.register_extension("oxps", trait_object);
            Some(adapter)
        }
        Err(error) => {
            tracing::warn!(%error, "MuPDF adapters disabled");
            None
        }
    };
    if let Err(error) = djvu::register_djvu_adapter_with_cache(&registry, tiles) {
        tracing::warn!(%error, "DjVu adapter disabled");
    }

    let epub: Arc<dyn crate::formats::FormatAdapter> = Arc::new(EpubAdapter::default());
    registry.register(Arc::clone(&epub));
    // Fixed-layout EPUB is content-detected by the same adapter but persisted
    // under its own `works.format` id.
    registry.register_alias("epub_fxl", epub);
    registry.register(Arc::new(Fb2Adapter));
    registry.register(Arc::new(MobiAdapter));
    registry.register(Arc::new(Azw3Adapter));
    registry.register(Arc::new(HtmlAdapter));
    registry.register(Arc::new(MarkdownAdapter));
    registry.register(Arc::new(PlainTextAdapter));
    registry.register(Arc::new(DocxAdapter));
    registry.register(Arc::new(OdtAdapter));
    registry.register(Arc::new(RtfAdapter));
    (Arc::new(registry), mupdf)
}

/// Opens (and creates) the cover cache directories.
fn open_cover_store(config: &Config) -> Option<CoverStore> {
    let source = config.storage.covers_dir.clone();
    let thumb = source.join(COVER_THUMB_DIR);
    match CoverStore::new(source, thumb) {
        Ok(store) => Some(store),
        Err(error) => {
            tracing::warn!(%error, "cover cache disabled: cover directory is not writable");
            None
        }
    }
}

/// Upserts the `scanner.libraries` section of `env.yaml` into `library_roots`.
///
/// The HTTP scan trigger (`POST /api/v1/admin/scan`) and every catalog query
/// read `library_roots`, so `main` must call this once after opening the
/// databases (before serving) for a fresh install to see its configured roots.
/// Existing ids are updated in place so grants/progress survive a config edit;
/// `enabled` is forced back to 1 because configuration is the source of truth.
///
/// # Errors
///
/// Fails when a library row cannot be serialized or written; startup should
/// abort in that case (the catalog would otherwise be unreachable).
pub async fn sync_configured_libraries(state: &super::AppState) -> anyhow::Result<()> {
    use anyhow::Context;

    use crate::config::MediaType;

    for library in &state.config.scanner.libraries {
        let paths_json = serde_json::to_string(&library.paths)
            .context("failed to serialize scanner.libraries[].paths")?;
        let media_type = match library.media_type {
            MediaType::Manga => "manga",
            MediaType::Novel => "novel",
            MediaType::Book => "book",
        };
        sqlx::query(
            "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, created_at) \
             VALUES (?1, ?2, ?3, ?4, 1, ?5) \
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, \
             media_type = excluded.media_type, paths_json = excluded.paths_json, enabled = 1",
        )
        .bind(&library.id)
        .bind(&library.name)
        .bind(media_type)
        .bind(&paths_json)
        .bind(now_ms())
        .execute(&state.databases.library_write)
        .await
        .with_context(|| format!("failed to seed library root {:?}", library.id))?;
    }
    state.databases.bump_write_epoch();
    Ok(())
}

/// Unix milliseconds, clamped at zero.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// Derives the `works.sort_title` key from a display title.
///
/// Case-folds and strips a leading article so `The Hobbit` sorts under `h`
/// (matching the reference catalog ordering); adapters that supply an explicit
/// sort key keep it.
#[must_use]
pub fn sort_title(title: &str) -> String {
    let trimmed = title.trim();
    let lowercase = trimmed.to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = lowercase.strip_prefix(article) {
            return rest.trim_start().to_owned();
        }
    }
    lowercase
}

/// SHA-256 content hash used for strong ETags and cover ids.
#[must_use]
pub fn content_hash(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

/// Whether a database-provided cache filename is a single safe path component.
///
/// The cover cache is content-addressed, so a well-formed name never contains a
/// separator, a parent segment or a NUL. Anything else is rejected before the
/// path is joined (`../` traversal, absolute paths, symlink prefixes).
#[must_use]
pub fn is_safe_cache_file(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
}

/// Decodes one column, logging the failure without any row contents.
pub(crate) fn decode<'r, T>(row: &'r SqliteRow, column: &'static str) -> Result<T, ApiError>
where
    T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    row.try_get(column).map_err(|error| {
        tracing::error!(column, %error, "failed to decode database row");
        ApiError::Internal
    })
}

/// Decodes an optional column; an absent SQL value is `None`.
pub(crate) fn decode_opt<'r, T>(
    row: &'r SqliteRow,
    column: &'static str,
) -> Result<Option<T>, ApiError>
where
    T: sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite>,
{
    row.try_get(column).map_err(|error| {
        tracing::error!(column, %error, "failed to decode database row");
        ApiError::Internal
    })
}

/// Parses a `works.format` / `render_pipeline` pair into the media enum.
pub(crate) fn parse_pipeline(raw: &str) -> Result<crate::formats::RenderPipeline, ApiError> {
    match raw {
        "pages" => Ok(crate::formats::RenderPipeline::Pages),
        "text" => Ok(crate::formats::RenderPipeline::Text),
        other => {
            tracing::error!(
                pipeline = other,
                "work row carries an unknown render_pipeline"
            );
            Err(ApiError::Internal)
        }
    }
}

/// Evaluates an `If-None-Match` header string against `etag` (weak comparison
/// and `*` wildcard, case-insensitive over quoted token body).
#[must_use]
pub(crate) fn if_none_match_str(raw: &str, etag: &str) -> bool {
    let target = etag.trim_matches('"');
    raw.split(',').any(|candidate| {
        let candidate = candidate.trim();
        if candidate == "*" {
            return true;
        }
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        candidate.trim_matches('"').eq_ignore_ascii_case(target)
    })
}

/// Whether the request `If-None-Match` header matches `etag`.
#[must_use]
pub(crate) fn if_none_match_matches(headers: &axum::http::HeaderMap, etag: &str) -> bool {
    headers
        .get(axum::http::header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|raw| if_none_match_str(raw, etag))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_titles_drop_leading_articles() {
        assert_eq!(sort_title("The Hobbit"), "hobbit");
        assert_eq!(sort_title("A Wizard of Earthsea"), "wizard of earthsea");
        assert_eq!(sort_title("Frieren"), "frieren");
        assert_eq!(sort_title("  The   "), "the");
    }

    #[test]
    fn cache_filenames_reject_traversal() {
        assert!(is_safe_cache_file("cover-abc.webp"));
        assert!(is_safe_cache_file("thumb-abc.jpg"));
        assert!(!is_safe_cache_file("../etc/passwd"));
        assert!(!is_safe_cache_file("dir/cover.webp"));
        assert!(!is_safe_cache_file("/etc/passwd"));
        assert!(!is_safe_cache_file(".hidden"));
        assert!(!is_safe_cache_file(""));
        assert!(!is_safe_cache_file("a\0b"));
    }

    #[test]
    fn scan_slot_is_single_flight() {
        let slot = ScanState::default();
        let scan_id = slot.try_start(Some("lib")).expect("first scan starts");
        assert!(slot.try_start(None).is_err(), "second scan is rejected");
        let snapshot = slot.snapshot();
        assert!(snapshot.running);
        assert_eq!(snapshot.scan_id.as_deref(), Some(scan_id.as_str()));
        slot.finish(ScanReport {
            scan_id: scan_id.clone(),
            ..ScanReport::default()
        });
        let snapshot = slot.snapshot();
        assert!(!snapshot.running);
        assert_eq!(snapshot.last.expect("report").scan_id, scan_id);
        slot.abort();
        assert!(!slot.snapshot().running);
    }

    #[test]
    fn if_none_match_handles_weak_wildcard_and_case() {
        assert!(if_none_match_str("\"abc-123\"", "\"abc-123\""));
        assert!(if_none_match_str("W/\"ABC-123\"", "\"abc-123\""));
        assert!(if_none_match_str("\"other\", W/\"abc-123\"", "\"abc-123\""));
        assert!(if_none_match_str("*", "\"abc-123\""));
        assert!(!if_none_match_str("\"other\"", "\"abc-123\""));
        assert!(!if_none_match_str("", "\"abc-123\""));
    }
}
