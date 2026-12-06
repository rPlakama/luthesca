//! Adapter registry: format-id / extension / magic-prefix lookup.
//!
//! Re-exported from [`crate::formats`].

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use parking_lot::RwLock;

use super::traits::FormatAdapter;
use super::types::format_spec;
// ---------------------------------------------------------------------------
// Adapter registry.
// ---------------------------------------------------------------------------

/// Maps format ids / file extensions / magic prefixes to registered adapters.
///
/// Registration happens once at startup (the integration layer builds the
/// registry from the concrete adapters) before it is shared as
/// `Arc<Registry>`; the `RwLock`s allow late registration in tests without
/// giving up `Send + Sync`. Lookups apply in precedence order: exact format id,
/// then extension, then magic prefix (longest match wins).
/// A registered adapter handle.
type Adapter = Arc<dyn FormatAdapter>;

/// One `magic prefix -> adapter` registration.
type MagicEntry = (Vec<u8>, Adapter);

#[derive(Default)]
pub struct Registry {
    by_format: RwLock<HashMap<&'static str, Adapter>>,
    by_extension: RwLock<HashMap<String, Adapter>>,
    magic: RwLock<Vec<MagicEntry>>,
}

impl Registry {
    /// Create an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an adapter: its format id is recorded and every extension of
    /// the matching [`FORMAT_MATRIX`] row is mapped to it.
    ///
    /// Returns `true` when at least one extension was mapped (formats detected
    /// by content, e.g. `epub_fxl`/`img_dir`, legitimately map none).
    ///
    /// Stage 3 wiring registers the leaf adapters once at startup, e.g.:
    ///
    /// ```text
    /// let epub: Arc<dyn FormatAdapter> = Arc::new(EpubAdapter::default());
    /// registry.register(epub.clone());
    /// registry.register_alias("epub_fxl", epub);   // fixed-layout routing
    /// registry.register(Arc::new(HtmlAdapter));    // extensions from FORMAT_MATRIX
    /// ```
    ///
    /// [`Registry`] deliberately has no `default_registry()` constructor: T3.2
    /// stays independent of the concrete adapter modules, so the server/wiring
    /// layer owns the single registration point (`get_by_format_id` must resolve
    /// every persisted `works.format`, including content-detected `epub_fxl`).
    pub fn register(&self, adapter: Arc<dyn FormatAdapter>) -> bool {
        let format_id = adapter.format_id();
        self.by_format
            .write()
            .insert(format_id, Arc::clone(&adapter));
        let Some(spec) = format_spec(format_id) else {
            return false;
        };
        let mut extensions = self.by_extension.write();
        for extension in spec.extensions {
            extensions.insert((*extension).to_owned(), Arc::clone(&adapter));
        }
        !spec.extensions.is_empty()
    }

    /// Register an adapter under an additional format id (`epub_fxl` for the
    /// EPUB adapter, aliases in future formats).
    pub fn register_alias(&self, format_id: &'static str, adapter: Arc<dyn FormatAdapter>) {
        self.by_format.write().insert(format_id, adapter);
    }

    /// Map one extra extension (no leading dot, case-insensitive) to an adapter.
    pub fn register_extension(&self, extension: &str, adapter: Arc<dyn FormatAdapter>) {
        let extension = normalize_extension(extension);
        if !extension.is_empty() {
            self.by_extension.write().insert(extension, adapter);
        }
    }

    /// Map a magic prefix to an adapter. Empty prefixes are ignored so a bad
    /// registration can never become a match-all rule.
    pub fn register_magic(&self, magic: &[u8], adapter: Arc<dyn FormatAdapter>) {
        if !magic.is_empty() {
            self.magic.write().push((magic.to_vec(), adapter));
        }
    }

    /// Adapter for a canonical format id.
    #[must_use]
    pub fn get_by_format_id(&self, format_id: &str) -> Option<Arc<dyn FormatAdapter>> {
        self.by_format.read().get(format_id).map(Arc::clone)
    }

    /// Adapter for an extension (`"cbz"` or `".CBZ"`).
    #[must_use]
    pub fn get_by_extension(&self, extension: &str) -> Option<Arc<dyn FormatAdapter>> {
        self.by_extension
            .read()
            .get(&normalize_extension(extension))
            .map(Arc::clone)
    }

    /// Adapter for a path, from its extension. Non-UTF-8 extensions match no
    /// adapter here; such paths are normally classified by format id instead.
    #[must_use]
    pub fn get_by_path(&self, path: &Path) -> Option<Arc<dyn FormatAdapter>> {
        path.extension()
            .and_then(|extension| extension.to_str())
            .and_then(|extension| self.get_by_extension(extension))
    }

    /// Adapter whose registered magic prefix is the longest match for `prefix`.
    #[must_use]
    pub fn get_by_magic(&self, prefix: &[u8]) -> Option<Arc<dyn FormatAdapter>> {
        self.magic
            .read()
            .iter()
            .filter(|(magic, _)| prefix.starts_with(magic))
            .max_by_key(|(magic, _)| magic.len())
            .map(|(_, adapter)| Arc::clone(adapter))
    }

    /// Number of format ids registered.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_format.read().len()
    }

    /// Whether no adapter is registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_format.read().is_empty()
    }

    /// Registered format ids, sorted (stable output for diagnostics/tests).
    #[must_use]
    pub fn format_ids(&self) -> Vec<&'static str> {
        let mut ids: Vec<&'static str> = self.by_format.read().keys().copied().collect();
        ids.sort_unstable();
        ids
    }
}

/// Normalize a user-provided extension (`".CBZ"` -> `"cbz"`).
fn normalize_extension(extension: &str) -> String {
    extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
}
