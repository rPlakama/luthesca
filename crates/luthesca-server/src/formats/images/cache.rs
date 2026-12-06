//! Byte-accounted LRU of rendered page tiles (shared 256 MiB MuPDF/DjVu cache).

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;

/// Default budget of one rendered-page tile cache (MuPDF/DjVu 256 MiB).
pub const TILE_CACHE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// One cached raster tile (bytes + dimensions + MIME).
#[derive(Debug, Clone)]
pub struct Tile {
    /// Encoded tile bytes, shared between cache hits.
    pub bytes: Arc<Vec<u8>>,
    /// MIME of [`Self::bytes`].
    pub mime: &'static str,
    /// Encoded pixel width.
    pub width: u32,
    /// Encoded pixel height.
    pub height: u32,
}

#[derive(Debug, Default)]
struct TileCacheInner {
    total_bytes: u64,
    tick: u64,
    tiles: HashMap<String, (Tile, u64)>,
}

/// Byte-accounted LRU of rendered page tiles (shared by MuPDF and DjVu).
///
/// The cache is keyed by an opaque caller key that must include every render
/// parameter (document version, page index, target MIME/scale). Eviction is
/// least-recently-used on `get`/`insert`; the newest insertion is never
/// evicted so a single oversized page cannot thrash the cache to empty.
#[derive(Debug)]
pub struct TileCache {
    budget_bytes: u64,
    inner: Mutex<TileCacheInner>,
}

impl TileCache {
    /// Create a cache with an explicit byte budget.
    #[must_use]
    pub fn new(budget_bytes: u64) -> Self {
        Self {
            budget_bytes,
            inner: Mutex::new(TileCacheInner::default()),
        }
    }

    /// Create a cache with the blueprint 256 MiB tile budget.
    #[must_use]
    pub fn with_default_budget() -> Self {
        Self::new(TILE_CACHE_BUDGET_BYTES)
    }

    /// Look up a tile, promoting it to most-recently-used.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Tile> {
        let mut inner = self.inner.lock();
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        let (tile, slot) = inner.tiles.get_mut(key)?;
        *slot = tick;
        Some(tile.clone())
    }

    /// Insert a tile, evicting least-recently-used entries over budget.
    pub fn insert(&self, key: String, tile: Tile) {
        let bytes = u64::try_from(tile.bytes.len()).unwrap_or(u64::MAX);
        let mut inner = self.inner.lock();
        inner.tick = inner.tick.wrapping_add(1);
        let tick = inner.tick;
        if let Some((old, _)) = inner.tiles.remove(&key) {
            inner.total_bytes = inner
                .total_bytes
                .saturating_sub(u64::try_from(old.bytes.len()).unwrap_or(u64::MAX));
        }
        inner.total_bytes = inner.total_bytes.saturating_add(bytes);
        inner.tiles.insert(key.clone(), (tile, tick));
        while inner.total_bytes > self.budget_bytes && inner.tiles.len() > 1 {
            let Some(victim) = inner
                .tiles
                .iter()
                .filter(|(candidate, _)| *candidate != &key)
                .min_by_key(|(_, (_, used))| *used)
                .map(|(candidate, _)| candidate.clone())
            else {
                break;
            };
            if let Some((evicted, _)) = inner.tiles.remove(&victim) {
                inner.total_bytes = inner
                    .total_bytes
                    .saturating_sub(u64::try_from(evicted.bytes.len()).unwrap_or(u64::MAX));
            }
        }
    }

    /// Bytes currently resident.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        self.inner.lock().total_bytes
    }

    /// Number of resident tiles.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.lock().tiles.len()
    }

    /// Whether the cache holds no tiles.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
