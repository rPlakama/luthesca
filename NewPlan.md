Below is an exhaustive, production-grade technical tasklist to bring **Luthesca**'s Manga, Novel/EPUB, and PDF reader engines up to (and beyond) **Kavita** quality. Every task references exact files, symbols, schemas, and verification gates in `rplakama/luthesca`.

---

## Epic 0: Concurrency, Caching & HTTP Fast-Path Foundations (Backend Core)

### T0.1 — Implement Generic Async `Singleflight<K, V>` Deduplicator

* **Priority:** P0 | **Target:** `crates/luthesca-server/src/util/singleflight.rs` (new), `crates/luthesca-server/src/lib.rs`
* **Root Cause:** Concurrent requests for the same uncached resource (e.g., `chapter_cache::spawn_backfill`, `HotUnpackCache::ensure_unpacked`, page transcodes, or page-manifest probes) execute duplicate CPU/disk/SQLite work and race on writes.
* **Implementation Steps:**
1. Build `Singleflight<K: Eq + Hash + Clone, V: Clone>` backed by `dashmap::DashMap<K, Arc<tokio::sync::OnceCell<Result<V, SharedError>>>>` (using the `dashmap = "6"` and `tokio` deps already in `Cargo.toml`).
2. Implement `pub async fn do_work<F, Fut, E>(&self, key: K, f: F) -> Result<V, SharedError>`:
* Insert or clone the `Arc<OnceCell<...>>` for `key`.
* Use a RAII `Drop` guard so that once the leader finishes (or panics/is cancelled), the entry is removed from the map—ensuring transient errors are never permanently cached and future callers can retry.


3. Add a `try_claim(key: K) -> Option<ClaimGuard>` variant for fire-and-forget background jobs (like `chapter_cache::spawn_backfill`) where followers should immediately return without awaiting.


* **Verification & Tests:**
* Unit test spawning 32 concurrent Tokio tasks with the same key asserting `AtomicUsize` execution counter equals `1`.
* Unit test verifying that leader failure/cancellation cleans up the map entry and allows the next caller to succeed.



### T0.2 — Deduplicate `chapter_cache::spawn_backfill` & Eliminate SQLite Write Thrashing

* **Priority:** P0 | **Depends on:** T0.1 | **Target:** `crates/luthesca-server/src/server/chapter_cache.rs`
* **Root Cause:** `load_or_read()` (line 237) spawns `spawn_backfill()` on every chapter cache miss. When a client opens a book and prefetches chapters 1, 2, 3 concurrently, 3 full-book `adapter.inspect()` parses run in parallel and race on `DELETE FROM chapter_cache WHERE work_id = ?1` + bulk `INSERT OR REPLACE`.
* **Implementation Steps:**
1. Add a static or `Services`-owned `Singleflight<(String, i64, i64), ()>` keyed by `(work_id, fs_mtime_ns, fs_size)`.
2. In `spawn_backfill()`, call `try_claim((work_id, fs_mtime_ns, fs_size))`; if `None`, return immediately.
3. Hold the `ClaimGuard` inside the spawned task until `put_chapters()` commits.
4. Replace `DELETE FROM chapter_cache WHERE work_id = ?1` followed by N inserts with a single transaction that `INSERT OR REPLACE`s all chapters and then `DELETE FROM chapter_cache WHERE work_id = ?1 AND (fs_mtime_ns != ?2 OR fs_size != ?3 OR chapter_idx > ?4)` so concurrent readers never observe an empty window mid-backfill.


* **Verification & Tests:**
* Integration test firing 5 concurrent `GET /api/v1/works/{id}/chapters/{1..=5}` requests on a cold `media.db`: assert `adapter.inspect()` runs exactly once and zero `SQLITE_BUSY` errors occur.



### T0.3 — Short-Circuit `If-None-Match` (`304 Not Modified`) Before Decoding/Transcoding Pages

* **Priority:** P0 | **Target:** `crates/luthesca-server/src/server/media.rs` (`work_page`, `work_page_text`)
* **Root Cause:** `work_page()` (lines 246–266) calls `adapter.read_page()` and runs SHA-256 (`content_hash(&payload.bytes)`) *before* checking `If-None-Match`. Every conditional revalidation pays full archive decompression + image transcoding + hashing.
* **Implementation Steps:**
1. Introduce a deterministic metadata ETag helper:
```rust
fn deterministic_page_etag(
    work: &WorkAccess,
    page_idx: u32,
    accept: &AcceptCaps,
    pipeline_rev: u32,
) -> String {
    // Format: "p-{rev}-{mtime_ns}-{size}-{page_idx}-{max_edge}-{preferred_mime}"
}

```


2. Quantize `accept.max_edge` into discrete buckets (see T0.4) before computing the ETag.
3. Evaluate `if_none_match_matches(&headers, &etag)` **before** calling `adapter.read_page()`. On hit, immediately return `304 Not Modified` with `ETag`, `Cache-Control: private, max-age=31536000, immutable`, and `Vary: Accept`.
4. Apply the same early metadata ETag check to `work_page_text()` (`"t-{rev}-{mtime_ns}-{size}-{page_idx}"`).
5. Add optional `?v={fs_mtime_ns}` query param support on `/pages/{idx}` (matching `/chapters/{idx}`) so clients get strong cache-busting when a file is modified on disk.


* **Verification & Tests:**
* Unit/integration test using a spy `FormatAdapter` asserting `read_page()` call count is `0` when a matching `If-None-Match` header is sent.



### T0.4 — Server-Side `max_edge` Tier Bucketing & Raw Pass-Through Mode

* **Priority:** P0 | **Target:** `crates/luthesca-server/src/server/media.rs`, `crates/luthesca-server/src/formats/payload.rs`
* **Root Cause:** `accept_caps_with_max_edge()` accepts any arbitrary integer `256..=2400`. A 1px window resize shifts `?max_edge=1432` to `?max_edge=1433`, fragmenting browser caches and any server-side rendered page cache.
* **Implementation Steps:**
1. Define canonical edge buckets: `const EDGE_BUCKETS: &[u32] = &[640, 1080, 1440, 1920, 2400];` plus `?max_edge=raw` (sets `max_edge = u32::MAX` for crisp high-zoom viewing).
2. Snap any numeric `?max_edge=N` upward to the smallest bucket `>= N` (clamped to `2400`).
3. Update `AcceptCaps` to carry `pub raw: bool` so `render_page_bytes()` skips downscaling when `raw == true` (while still enforcing `MAX_DECODE_EDGE` / `MAX_DECODE_BYTES` safety limits).


* **Verification & Tests:**
* Unit tests verifying `snap_edge(1432) == 1440`, `snap_edge(1433) == 1440`, `snap_edge(3000) == 2400`, and `raw` sets `u32::MAX`.



---

## Epic 1: Manga & Comic Backend Serving Overhaul (Zero Per-Page Overhead)

### T1.1 — Pre-Index Page Dimensions & Spread Pairs in `media.db:archive_entries`

* **Priority:** P1 | **Target:** `migrations_media/0001_init.sql` (existing `archive_entries` table), `migrations_media/0003_archive_entries_meta.sql` (new), `crates/luthesca-server/src/server/page_manifest.rs` (new), `crates/luthesca-server/src/formats/archives/mod.rs`, `crates/luthesca-server/src/formats/images/mod.rs`
* **Root Cause:** Luthesca already defines `archive_entries (work_id, page_idx, chapter_idx, entry_name, width, height, byte_size)` in `media.db`, but never populates or serves it. The client has no idea which pages are wide double-page spreads until *after* fetching and decoding each bitmap, causing layout jumps and preventing virtualized Webtoon scrolling.
* **Implementation Steps:**
1. Add migration `0003_archive_entries_meta.sql` adding `fs_mtime_ns INTEGER NOT NULL DEFAULT 0`, `fs_size INTEGER NOT NULL DEFAULT 0`, `mime TEXT NOT NULL DEFAULT ''`, `is_wide INTEGER NOT NULL DEFAULT 0` to `archive_entries` (or recreate table cleanly with index on `(work_id, fs_mtime_ns, fs_size)`).
2. Implement a fast header-only dimension probe (`probe_archive_dimensions`) that reads only the minimum bytes required by `image::ImageReader::into_dimensions()` / `jxl_dimensions()` / `avif_dimensions()` (never decoding full RGBA pixel buffers).
3. Implement `compute_double_pairs(dims: &[PageDim], cover_alone: bool) -> Vec<(u32, Option<u32>)>` mirroring Kavita's `ReaderService.GetPairs` (`Kavita.Services/Reading/ReaderService.cs:728`):
* If `cover_alone`, page `0` is always solo `(0, None)`.
* Any page where `width > height` (`is_wide == true`, or `width > height * 1.15`) is solo `(p, None)` and resets pair alignment.
* Adjacent non-wide pages pair as `(p, Some(p + 1))`.


4. Expose `GET /api/v1/works/{id}/page-manifest` (guarded by `load_work` ACL, `Singleflight`-deduplicated on cold miss, cached in `media.db:archive_entries`, with strong `ETag` and `Cache-Control: private, max-age=86400`):
```json
{
  "work_id": "...",
  "page_count": 192,
  "reading_direction": "rtl",
  "pages": [
    { "idx": 0, "width": 1200, "height": 1800, "is_wide": false, "mime": "image/jpeg" }
  ],
  "double_pairs_cover_alone": [[0], [1, 2], [3], [4, 5]],
  "double_pairs_no_cover": [[0, 1], [2], [3, 4]]
}

```


5. Persist `reading_direction` (`"rtl"` | `"ltr"`) from `ComicInfo.xml` `<Manga>` (`Yes` / `YesAndRightToLeft` → `"rtl"`) in `works` (or return it in `/page-manifest` and `/works/{id}`).


* **Verification & Tests:**
* Rust unit tests for `compute_double_pairs` covering: cover-alone, wide page in the middle of a spread, consecutive wide pages, odd trailing page, single-page work.
* Benchmark: probing a 200-page CBZ takes `< 80 ms` cold and `< 1 ms` warm from SQLite.



### T1.2 — Eliminate Per-Page ZIP Central Directory Re-Parsing & Linear TAR Scans

* **Priority:** P1 | **Depends on:** T0.1 | **Target:** `crates/luthesca-server/src/formats/archives/mod.rs`, `crates/luthesca-server/src/formats/archives/unpack.rs`, `crates/luthesca-server/src/formats/archives/zip_index.rs` (new)
* **Root Cause:** `read_direct_page()` (lines 523–557) calls `File::open(path)` + `zip::ZipArchive::new(file)` on *every* CBZ page request (re-parsing the entire ZIP central directory every time), and linearly scans the entire `.cbt` TAR from byte 0 on every page.
* **Implementation Steps:**
1. **For CBZ (`.cbz`/`.zip`) — O(1) Cached Random Access:**
* During `probe()`, record for each page entry its exact `data_start: u64`, `compressed_size: u64`, `uncompressed_size: u64`, and `compression_method` (`Stored` vs `Deflated`) inside `ArchiveEntryInfo`.
* Maintain a bounded LRU of open `Arc<std::fs::File>` handles (`MAX_OPEN_ARCHIVES = 32`, keyed by `FileVersion`) using `std::os::unix::fs::FileExt::read_exact_at` (thread-safe `pread` on Linux—zero seeking, zero mutex contention across concurrent page requests!).
* On `read_direct_page()`:
* If `Stored`: `pread` directly into a `Vec<u8>` in a single syscall (`0` decompression, `0` central directory parse).
* If `Deflated`: `pread` the compressed slice and inflate via `flate2::read::DeflateDecoder` (already in `Cargo.toml`!) with `MAX_PAGE_ENTRY_BYTES` cap.




2. **For CBT (`.cbt`/`.tar`):**
* Either record `(data_offset, size)` in `ArchiveEntryInfo` during `probe()` and use `pread` (O(1) random access!), OR route `.cbt` through `HotUnpackCache`. (`pread` on recorded offsets is zero-copy and instant!)


3. **For CBR/CB7 (solid archives):**
* Wrap `ensure_unpacked()` in `Singleflight` so concurrent requests for pages 0–4 on a cold RAR/7z unpack the archive **once** instead of racing and aborting duplicate `.tmp-*` staging directories.
* Add an active-reader pin count (`AtomicUsize`) per cached work directory in `HotUnpackCache` (inspired by Kavita's `CleanupCacheExceptActiveChaptersAsync`) so LRU eviction never deletes a directory while a reader is actively serving pages from it.




* **Verification & Tests:**
* Unit tests verifying `Stored` and `Deflated` CBZ entries read via `pread` match `zip::ZipArchive::by_index` byte-for-byte.
* Benchmark: concurrent 5-page burst on a 300-page CBZ completes in `< 5 ms` server-side.



### T1.3 — Cache `ImageDirAdapter` Listings & Rendered/Transcoded Page Variants

* **Priority:** P1 | **Depends on:** T0.1, T0.4 | **Target:** `crates/luthesca-server/src/formats/images/mod.rs`, `crates/luthesca-server/src/formats/images/raster.rs`, `crates/luthesca-server/src/formats/images/cache.rs`, `crates/luthesca-server/src/formats/archives/mod.rs`
* **Root Cause:**
1. `ImageDirAdapter::read_image_page` (line 218) runs `fs::read_dir()` + natural sort on *every single page request*.
2. `render_page_bytes()` (`raster.rs:154`) decodes, resizes, and re-encodes to WebP on CPU on *every request* whenever `width > max_edge || height > max_edge` or MIME transcoding is needed—with **zero** caching.


* **Implementation Steps:**
1. Add `dir_cache: Arc<FileCache<Arc<ImageDir>>>` (64 entries, 8 MiB) to `ImageDirAdapter`, keyed by `FileVersion::capture(dir)`.
2. Share a bounded disk-backed + memory-backed `RenderedPageCache` (or extend `TileCache` with an optional disk spill dir under `storage.cache_dir/rendered_pages/`, default 1 GiB LRU) across `ArchiveAdapter`, `ImageDirAdapter`, `MupdfAdapter`, `DjvuAdapter`, and `EpubAdapter` (for `epub_fxl`).
3. Cache key: `(work_id, fs_mtime_ns, fs_size, page_idx, max_edge_bucket, target_mime)`.
4. Wrap `render_page_bytes()` in `Singleflight` + `RenderedPageCache`:
* Pass-through pages (already within `max_edge` and accepted MIME) skip the transcode cache and stream directly from the `pread` / OS page cache.
* Downscaled or transcoded pages (e.g., JXL/TIFF/BMP → WebP, or 3000px scan → 1440px WebP) are encoded once and cached.


5. Upgrade `formats/epub/pages.rs` (`read_fixed_layout_page`):
* Cache the `epub_fxl` spine-to-image-href map in `FileCache` (stopping per-page ZIP + OPF + HTML re-parsing!).
* Route extracted raster bytes through `render_page_bytes()` + `RenderedPageCache` so `?max_edge=` and MIME negotiation work identically to CBZ.




* **Verification & Tests:**
* Unit test: requesting a 3000×4500 PNG page twice with `?max_edge=1440` invokes the WebP encoder exactly once.
* Unit test: `ImageDirAdapter` invokes `read_dir` once across 20 sequential page reads.



---

## Epic 2: Manga & Comic Frontend Overhaul (Zero-Jank, Real Webtoon, Seamless Binging)

### T2.1 — Fix `worker.js` Generation-Discard Bug & Redesign Bitmap Cache

* **Priority:** P0 | **Target:** `web/js/worker.js`, `crates/luthesca-wasm/src/manga/prefetch.rs`, `crates/luthesca-wasm/src/manga/budget.rs`
* **Root Cause:** `decodePage(page, generation)` (lines 395 & 423) closes and discards a freshly decoded `ImageBitmap` whenever `generation !== state.generation`—throwing away in-flight prefetches that became the active page after a page flip, while `state.inFlight.has(page)` prevented re-fetching until after the discard!
* **Implementation Steps:**
1. Track a `sessionEpoch` (incremented **only** on `workId` change, `maxEdgeBucket` change, or `close`), separate from `seekSeq` (incremented on page turns).
2. In `decodePage(page, epoch, edgeBucket)`:
* Only abort/discard if `state.closed || epoch !== state.sessionEpoch || edgeBucket !== state.activeEdgeBucket`.
* If `page` is still within the active retention window (or memory budget allows), store the decoded `ImageBitmap` in `state.bitmaps` regardless of whether `state.page` moved while it was in flight.
* If `spreadPages().includes(page)`, immediately call `renderCurrent(false)` so the screen paints the instant the active page arrives.


3. Fix `seek()` eviction policy (`worker.js:629–633`):
* **Remove** the loop that blindly closes every bitmap outside `[p-1..p+4]`.
* Only evict when `ring.bytes_used() > ring.bytes_ceiling()` (150 MiB), evicting the page with the largest distance `|candidate - state.page|` (biased to keep `p-3..p-1` and `p+1..p+8` pinned).


4. Expand prefetch window to match Kavita's responsiveness: `RING_BEHIND = 2`, `RING_AHEAD = 8`, `MAX_PARALLEL_DECODES = 4` (prioritizing active spread pages first, then `p+1, p+2, p-1, p+3..p+8`).
5. Quantize `pageUrl(page)` to canonical buckets `[640, 1080, 1440, 1920, 2400]` (matching T0.4) and append `&v=${workVersion}`.


* **Verification & Tests:**
* Automated E2E test (`web/tests/reader_manga_e2e.mjs`): simulate slow network (150 ms/page), flip rapidly `0 → 1 → 2 → 3 → 2 → 1`: assert zero duplicate HTTP requests for pages `1, 2, 3`, and `0 ms` instant cache hit when flipping back `3 → 2 → 1`.



### T2.2 — Eliminate GPU-Stalling `getImageData()` in Night Mode & Margin Crop

* **Priority:** P0 | **Target:** `web/js/worker.js` (`drawGraded`, `detectCrop`), `web/js/reader_manga.js`, `web/css/reader_manga.css`
* **Root Cause:** `drawGraded()` does a full-resolution `getImageData()` → WASM `NightLut` → `putImageData()` round-trip on every frame; `detectCrop()` blocks `decodePage()` with a synchronous `getImageData()` readback before painting.
* **Implementation Steps:**
1. Replace CPU `drawGraded()` pixel loops with a GPU-accelerated CSS filter on `.manga-reader__layer` (e.g., `filter: brightness(0.82) contrast(0.95) sepia(0.18)` or configurable dark-invert filter for monochrome manga), or an optional WebGL2 1D LUT fragment shader if exact LUT warmth curves are desired.
2. Make `detectCrop()` opt-in (`crop: false` by default, persisted in user prefs) and asynchronous/non-blocking: store and paint the bitmap first, then compute crop insets in idle time and cache them by `page` without blocking initial paint.


* **Verification & Tests:**
* Frame timing probe in CDP: toggling night mode and panning at 2× zoom stays `< 2 ms` per frame (60/120fps locked).



### T2.3 — Wire Pre-Computed `/page-manifest` Dimensions & Accurate Spreads

* **Priority:** P1 | **Depends on:** T1.1 | **Target:** `web/js/reader_manga.js`, `web/js/worker.js`, `crates/luthesca-wasm/src/manga/spread.rs`
* **Root Cause:** Double-page spreads currently guess pairings before knowing `wideFlags`, causing pages to jump when a wide spread finishes decoding.
* **Implementation Steps:**
1. On `mountMangaReader()`, fetch `GET /api/v1/works/{id}/page-manifest` in parallel with `worker` boot.
2. Pass `pages` (dimensions + `is_wide`), `doublePairs`, and `readingDirection` to `worker.js` in `init` (or a `manifest` message).
3. Default `view.direction` from user per-work/series preference → else `manifest.reading_direction` (from `ComicInfo.xml`) → else library default.
4. Support all 4 Kavita spread modes:
* **Single Page**
* **Double Spread (Cover Alone)**
* **Double Spread (No Cover Offset)**
* **Double Spread (Reverse / RTL order)**


5. Add **Fit Modes** (missing in Luthesca's `fitFor` which hardcodes `contain`): `Fit Height`, `Fit Width`, `Fit Screen (Contain)`, `Original (1:1)`.


* **Verification & Tests:**
* E2E test with a fixture containing a wide spread at page 3: assert page 2 renders solo on initial seek without any post-decode layout shift.



### T2.4 — Crisp Zoom-Aware Rendering (Fix Blurry CSS Matrix Scaling)

* **Priority:** P1 | **Depends on:** T0.4, T2.1 | **Target:** `web/js/reader_manga.js`, `web/js/worker.js`
* **Root Cause:** Zooming scales the `<canvas>` DOM element via CSS `transform: matrix(...)` up to 8× without increasing the underlying bitmap resolution, resulting in blurry text/screentones.
* **Implementation Steps:**
1. Keep CSS `transform` during active pinch/wheel gestures for 120fps responsiveness.
2. Once zoom settles (150 ms debounce) and `zoom > 1.35`, request `?max_edge=raw` for the currently visible page(s) (cached in a small 2-slot `hdBitmaps` map in `worker.js`), and re-draw the visible viewport region directly onto the DPR-scaled `OffscreenCanvas` at native crispness.
3. Reset to the normal bucketed bitmap when `zoom <= 1.05` and free `hdBitmaps` on page turn.


* **Verification & Tests:**
* Visual/CDP test zooming to 3× on a 2400px+ page verifies the raw image is fetched once and rendered without upscaling artifacts.



### T2.5 — Implement Real Virtualized Webtoon Continuous Scroller

* **Priority:** P2 | **Depends on:** T1.1, T2.1 | **Target:** `web/js/reader_manga_webtoon.js` (new), `web/js/reader_manga.js`, `web/css/reader_manga.css`
* **Root Cause:** `reader_manga.js:17–19` stubs Webtoon mode as single-page fit with arrow keys.
* **Implementation Steps:**
1. Build a dedicated `WebtoonScroller` module (mirroring Kavita's `InfiniteScrollerComponent`) mounted when `mode === "webtoon"`:
* Render a vertical flex/stack container (`.manga-webtoon__strip`) with configurable max-width (`Fit Width`, `800px`, `1000px`, `100%`) and zero vertical gap (`gap: 0`, optional user padding).
* Pre-size every page slot `<div class="manga-webtoon__slot" data-page="${i}">` using `aspect-ratio: ${w} / ${h}` from `/page-manifest` so the scrollbar height is 100% accurate from frame 0 and scrolling never jumps.


2. Virtualized image mounting via `IntersectionObserver`:
* **Mount observer** (`rootMargin: "250% 0px"`): mounts `<img decoding="async" loading="eager">` with quantized `?max_edge=` URL when a slot enters the buffer; unmounts `img.src = ""` when far outside `[current - 6 .. current + 10]` to stay well under mobile RAM ceilings.
* **Active-page observer** (`threshold: [0.01, 0.25, 0.5]` + `scrollend` / 120ms debounced `scroll` fallback): updates `view.page`, scrubber, and progress queue to the page closest to the viewport reading band.
* Implement Kavita's `isLastPageInView()` check (`rect.bottom <= innerHeight + 1`) so short final panels still mark completion accurately.


3. Support smooth `scrollToPage(pageIdx)` (locking scroll-event progress updates during programmatic scroll) and tap-to-scroll (page down/up by 85% viewport height) + pull-to-load next/prev chapter at top/bottom bounds.


* **Verification & Tests:**
* E2E test with a 30-page Webtoon fixture: assert DOM never holds more than ~18 active `<img>` elements simultaneously, scroll height does not jump as images load, and scrolling to the bottom triggers `completed: true`.



### T2.6 — Seamless Adjacent Chapter / Volume Transitions & Preloading

* **Priority:** P2 | **Depends on:** T1.1, T2.1 | **Target:** `crates/luthesca-server/src/server/catalog/series.rs`, `web/js/reader_manga.js`, `web/js/views/reader.js`
* **Root Cause:** Reading a multi-chapter manga forces the user back to the series page after every chapter; there is no next/prev chapter lookup or preloading.
* **Implementation Steps:**
1. Add `GET /api/v1/works/{id}/neighbors` (or include `prev_work_id`, `next_work_id`, `prev_title`, `next_title` in `GET /api/v1/works/{id}` when the work belongs to a series, ordered by `series_order ASC, title ASC`).
2. When `view.page >= view.pageCount - 6` (and `next_work_id` exists):
* Prefetch `GET /api/v1/works/{next_work_id}/page-manifest` (which warms the server-side cache/index) and prefetch pages `0..=3` into browser HTTP cache via low-priority `fetch`.


3. At the final page (or bottom cap in Webtoon mode), display a clean inline transition prompt / pull-to-continue bar (`Next: Chapter N+1 — <Title>`), and on advance, swap `workId` in-place via `history.replaceState` without tearing down the reader shell.


* **Verification & Tests:**
* E2E test on a 2-chapter series: reaching page `N-2` triggers prefetch of chapter 2's manifest; advancing past the last page transitions smoothly into chapter 2 page 0 with progress saved for chapter 1 (`completed: true`).



---

## Epic 3: EPUB / Book Backend Overhaul (Rich Media, Scoped CSS, Footnotes, Zero Dropped Pages)

### T3.1 — Add Authenticated, Immutable EPUB Resource Endpoint

* **Priority:** P1 | **Depends on:** T0.1 | **Target:** `crates/luthesca-server/src/server/media.rs`, `crates/luthesca-server/src/formats/epub/mod.rs`, `crates/luthesca-server/src/formats/epub/zip.rs`
* **Root Cause:** Luthesca has no route to serve embedded EPUB images, fonts, or stylesheets, forcing `ammonia` to delete all relative URLs.
* **Implementation Steps:**
1. Add route: `GET /api/v1/works/{id}/resources/{*href}` (optional `?v={fs_mtime_ns}`).
2. Validate ACL via `load_work(&state, &session.account, &work_id)`.
3. Normalize and validate `href` with `safe_entry_name()` (reject `..`, NUL, leading `/`, Windows drives — threat T2).
4. Resolve against the cached `EpubSkeleton` manifest map (`href -> (zip_index, media_type)`). Reject any entry not declared in the EPUB manifest (or not an allowlisted MIME: `image/jpeg`, `image/png`, `image/webp`, `image/gif`, `image/svg+xml`, `font/woff2`, `font/woff`, `font/ttf`, `font/otf`, `application/vnd.ms-opentype`, `text/css`).
5. For `image/svg+xml`, sanitize SVG with `ammonia` or strip `<script>`, `on*=` handlers, and external `<use href="http...">` to preserve threat T1 XSS safety.
6. Stream bytes with `Content-Type`, `X-Content-Type-Options: nosniff`, deterministic `ETag`, and `Cache-Control: private, max-age=31536000, immutable` (when `?v=` matches `fs_mtime_ns`).


* **Verification & Tests:**
* Security tests: path traversal (`../../etc/passwd`), undeclared ZIP entry, XSS inside embedded SVG, cross-account ACL denial.
* Functional test: embedded JPEG, PNG, WOFF2 font served with correct MIME and `304` on `If-None-Match`.



### T3.2 — Rewrite Relative URLs, Internal Links & EPUB3 Footnotes Before Sanitization

* **Priority:** P1 | **Depends on:** T3.1 | **Target:** `crates/luthesca-server/src/formats/epub/book.rs`, `crates/luthesca-server/src/formats/epub/skeleton.rs`, `crates/luthesca-server/src/formats/markup/html.rs`, `crates/luthesca-server/src/formats/markup/mod.rs`
* **Root Cause:** `ammonia` currently uses default `UrlRelative::Deny`, stripping every `<img>` and internal `<a href>` in EPUBs.
* **Implementation Steps:**
1. Build a `spine_href_to_chapter_idx: HashMap<String, u32>` map during EPUB package parsing.
2. Add a pre-sanitization DOM rewrite pass (using `scraper` or `lol_html` streaming rewriter):
* **Images:** Rewrite `<img src="...">` and `<svg><image href/xlink:href="...">` by resolving relative to the spine item's `parent_dir(href)` → `/api/v1/works/{work_id}/resources/{resolved}?v={fs_mtime_ns}`.
* **Internal cross-chapter links:** Rewrite `<a href="ch05.xhtml#sec2">` → `<a href="#sec2" data-luthesca-chapter="5" data-luthesca-fragment="sec2">`.
* **Same-chapter links:** Rewrite `<a href="#fn1">` → `<a href="#fn1" data-luthesca-fragment="fn1">`.
* **EPUB3 Footnotes / Endnotes:** Detect `epub:type="noteref"` or `role="doc-noteref"` (and heuristic `#fn*`/`#note*` back-linked `<aside epub:type="footnote">`). Mark anchors with `data-luthesca-noteref="{target_id}"` and add `class="epub-footnote-source"` to matching `<aside>`/`<div>` targets so the client can show popovers (mirroring Kavita's `UpdateEpubNoteRef`).


3. Update `ammonia::Builder` in `formats/markup/mod.rs`:
* Use `UrlRelative::Custom(...)` (or `UrlRelative::RewriteWithBase`) allowing **only** `/api/v1/works/{work_id}/resources/...` and `#fragment` URLs, plus `http`/`https` for external links.
* Allowlist safe semantic/formatting tags & attributes: `img` (`src`, `alt`, `width`, `height`, `class`), `svg`/`image` (sanitized), `ruby`/`rt`/`rp`/`rb`/`rtc`, `table`/`thead`/`tbody`/`tfoot`/`tr`/`th`/`td`/`col`/`colgroup`/`caption`, `figure`/`figcaption`, `aside`, `section`, `hr`, `sup`, `sub`, `s`, `del`, `ins`, `mark`, `small`, `abbr`, `cite`, `q`, `dl`/`dt`/`dd`, plus `id`, `class`, `dir`, `lang`, `data-luthesca-*`.


4. Keep `chapter_cache` storage work-id-agnostic by storing a placeholder token `__LUTHESCA_RES__/` in cached HTML and substituting `/api/v1/works/{work_id}/resources/` (or keeping `work_id` in the key, which `chapter_cache` already does).


* **Verification & Tests:**
* Golden HTML tests with real EPUB 2 & EPUB 3 fixtures containing: nested `../Images/fig.png`, `<svg><image xlink:href>`, Japanese `<ruby>漢字<rt>かんじ</rt></ruby>`, internal TOC links, EPUB3 `noteref` footnotes, and hostile `<img src="javascript:alert(1)">` / `<img src="[https://tracker.evil/px.gif](https://tracker.evil/px.gif)">` (external remote images blocked by default for privacy/SSRF!).



### T3.3 — Preserve & Scope Publisher CSS Safely (`lightningcss`)

* **Priority:** P1 | **Depends on:** T3.1, T3.2 | **Target:** `crates/luthesca-server/Cargo.toml`, `crates/luthesca-server/src/formats/epub/css.rs` (new), `crates/luthesca-server/src/server/chapter_cache.rs`, `migrations_media/0004_chapter_cache_css.sql` (new)
* **Root Cause:** Stripping all CSS destroys author-intended layout: centered epigraphs, poetry indentation, scene breaks, italics defined via `.italic` classes, drop caps, tables, and embedded custom fonts.
* **Implementation Steps:**
1. Add `lightningcss` (pure Rust, blazing fast, zero-C++ dep) to `luthesca-server`.
2. For each EPUB chapter, collect `<link rel="stylesheet" href="...">` and inline `<style>` tags in document order.
3. Resolve `@import` rules recursively (depth cap = 4, only local manifest CSS entries).
4. Rewrite `url(...)` inside `@font-face` and `background-image` to `/api/v1/works/{work_id}/resources/{resolved}?v={mtime}`, dropping any external `http(s)://` or `data:` URLs (except safe small data-URI images if desired).
5. Strip hazardous/reader-breaking declarations:
* `position: fixed | sticky`, `z-index`, `overflow: hidden` on `body`/`html`, `width`/`height` in `vw`/`vh` on root, `cursor`, `@import` (already inlined).
* Optionally tag hard-coded `color` and `background-color` rules (or let client Reading Preset CSS variables override them when "Override publisher colors" is enabled—default ON, matching Kavita!).


6. Scope every selector under `.novel-prose` (mapping `html`/`body` → `.novel-prose`) and minify.
7. Store compressed `css_zstd` alongside `html_zstd` in `media.db:chapter_cache` (migration `0004_chapter_cache_css.sql`), returning `chapter.css` in `GET /api/v1/works/{id}/chapters/{idx}`.


* **Verification & Tests:**
* Unit tests verifying `body { font-family: ... }` becomes `.novel-prose { ... }`, `p.center, h2 { text-align: center }` scopes both selectors, `position: fixed` is stripped, and external `url([https://evil.com/x](https://evil.com/x))` is dropped.



### T3.4 — Stop Dropping Image-Only Spine Items & Fix `chapter_count` Mismatch

* **Priority:** P1 | **Depends on:** T3.2 | **Target:** `crates/luthesca-server/src/formats/epub/book.rs`, `crates/luthesca-server/src/formats/markup/mod.rs` (`TextBook::finalize`)
* **Root Cause:** `book.rs:166` skips any spine item with `chapter.word_count == 0`, destroying cover pages, maps, and light novel color inserts, AND causing `work.chapter_count` (`declared_chapter_count`) to exceed the actual number of serveable chapters (producing 404s on tail chapters).
* **Implementation Steps:**
1. Add `pub has_media: bool` to `TextChapter` (true if sanitized HTML contains `<img`, `<svg`, `<table`, or `<hr`).
2. Retain any chapter where `chapter.word_count > 0 || chapter.has_media` in `book.rs` and `TextBook::finalize()`.
3. Set `work.chapter_count` strictly equal to `self.chapters.len()` (remove the divergent `declared_chapter_count` hack) so `1..=work.chapter_count` is guaranteed 100% contiguous and serveable with zero 404 gaps.
4. Store `page_progression_direction` (`"ltr"` | `"rtl"` | `"default"`) from the OPF `<spine page-progression-direction="...">` attribute in `works` and expose it in `GET /api/v1/works/{id}` (for vertical Japanese light novels).


* **Verification & Tests:**
* Regression test on an EPUB with 2 image-only front-matter inserts + 5 text chapters: assert `chapter_count == 7`, chapters 1 and 2 return valid `<img>` HTML, and `GET /chapters/1..=7` all return `200 OK`.



---

## Epic 4: Novel / EPUB Frontend Overhaul (Retire Canvas2D, Native DOM Parity with Kavita)

### T4.1 — Retire WASM `<canvas>` Paginated Renderer & Unify on Native DOM CSS Multi-Column

* **Priority:** P1 | **Depends on:** T3.2, T3.3, T3.4 | **Target:** `web/js/reader_novel.js`, `web/js/reader_novel_canvas.js` (remove), `web/js/reader_novel_measure.js`, `web/js/reader_novel_source.js`, `web/css/reader_paged.css`, `crates/luthesca-wasm/src/novel/canvas_*.rs` (deprecate/remove)
* **Root Cause:** Painting EPUB text onto `<canvas>` breaks text selection, copy/paste, kerning/ligatures, CJK/BiDi, images, tables, footnotes, links, and accessibility, while duplicating the layout engine.
* **Implementation Steps:**
1. Remove `layoutWasmCanvas` / `paintWasmCanvasPage` from `measureReaderSurface()` in `reader_novel_canvas.js`; make native DOM CSS Multi-Column (`measureColumnLayout`) the **sole** paginated engine.
2. Eliminate the triple HTML parse in `reader_novel_source.js`:
* Remove redundant `reader.session.loadChapter(reader.chapterIdx, reader.html)` when `reader.chapter` is already tokenized.
* Remove the unnecessary JSON clone/re-serialize wrapper `chapterFetch` in `web/js/views/reader.js:34–54` (let `reader_novel_source.js` read `payload.chapter` directly).


3. Inject scoped chapter CSS (`chapter.css`) into a dedicated `<style id="novel-chapter-style">` tag (or mount `.novel-prose` inside an open ShadowRoot with adopted stylesheets via `new CSSStyleSheet()` for zero selector leakage).
4. Configure crisp CSS Multi-Column pagination on `.novel-prose`:
* `column-width: var(--novel-col-width)`, `column-gap: var(--novel-col-gap)`, `column-fill: auto`, `height: var(--novel-clip-height)`.
* Use integer pixel widths (`Math.floor`) to prevent 1px subpixel column drift across long chapters.
* Prevent images/tables/headings from slicing across columns (`img, svg, figure, table { break-inside: avoid; max-height: calc(var(--novel-clip-height) - 24px); max-width: 100%; object-fit: contain; }`, `h1, h2, h3 { break-after: avoid; }`).
* Translate pages cleanly via `transform: translate3d(-${pageIdx * pageStride}px, 0, 0)` with optional 180ms cubic-bezier slide animation (respecting `prefers-reduced-motion`).


5. Wait for `document.fonts.ready` + `waitForImages(prose, 1500)` before final `measureColumnLayout()` and anchor restore so embedded images never shift pagination after restore.
6. Remove `canvas_pages.rs`, `canvas_render.rs`, and `canvas_inline.rs` from `luthesca-wasm` (shrinking WASM bundle size significantly!).


* **Verification & Tests:**
* E2E tests (`web/tests/reader_novel_e2e.mjs`):
* Verify `window.getSelection()` works in Paginated mode.
* Verify embedded `<img>` renders with `naturalWidth > 0` and does not clip across column boundaries.
* Verify toggling Paginated ↔ Continuous preserves exact `(blockIdx, charOffset)` anchor with `< 1 line` drift.
* Verify `scripts/check-wasm-size.sh` passes with reduced gzipped size.





### T4.2 — Add Vertical CJK Writing Mode, RTL Support & Publisher Style Toggle

* **Priority:** P2 | **Depends on:** T3.4, T4.1 | **Target:** `web/js/reader_novel.js`, `web/js/reader_novel_measure.js`, `web/js/reader_novel_pager.js`, `web/js/reader_novel_prefs.js`, `web/css/reader_paged.css`
* **Root Cause:** No support for `writing-mode: vertical-rl` (Japanese light novels) or RTL (`dir="rtl"`) books, and no toggle to respect/override publisher styling.
* **Implementation Steps:**
1. Add `writingStyle: "horizontal" | "vertical"` and `publisherStyles: boolean` to reader preferences (`PATCH /api/v1/prefs`).
2. When `writingStyle === "vertical"`, set `writing-mode: vertical-rl` on `.novel-prose`, invert left/right tap zones & arrow keys (Left = Next, Right = Previous), and paginate along the vertical/inline axis accordingly (matching Kavita's `WritingStyle.Vertical`).
3. Auto-detect RTL from `work.page_progression_direction === "rtl"` and mirror swipe/tap/keyboard navigation.
4. Add Reading Presets + Custom Font selector (including user-uploaded or bundled serif/sans/OpenDyslexic fonts, margin width, text-align `left` vs `justify`, paragraph spacing, and hyphenation `hyphens: auto`).


* **Verification & Tests:**
* E2E test on a Japanese vertical EPUB verifying `writing-mode: vertical-rl`, `<ruby>` rendering, and Left-arrow advancing pages.



### T4.3 — Interactive Internal Links, EPUB3 Footnote Popovers & Image Lightbox

* **Priority:** P2 | **Depends on:** T3.2, T4.1 | **Target:** `web/js/reader_novel_links.js` (new), `web/js/reader_novel.js`, `web/css/reader.css`
* **Root Cause:** Clicking links or footnotes in EPUBs currently does nothing or navigates away; illustrations cannot be zoomed.
* **Implementation Steps:**
1. Delegate `click` on `.novel-prose`:
* If target matches `a[data-luthesca-noteref]`: extract the footnote HTML from `#${noterefId}` (same chapter or fetched silently from target chapter) and display it in a lightweight anchored `<dialog>` / popover card with dismiss-on-outside-click.
* If target matches `a[data-luthesca-chapter]`: push current `(chapterIdx, blockIdx, charOffset)` onto an in-memory **Back-Jump History Stack** (with a floating "Return to Ch. X" toast chip!), then jump to the target chapter + `#fragment` element.
* If target matches `img`: open a pan/zoom image lightbox overlay so light novel color illustrations and fantasy maps can be inspected at full resolution.




* **Verification & Tests:**
* E2E test clicking an EPUB3 footnote opens the popover without changing `pageIdx`; clicking an internal chapter link navigates and "Back" returns to the exact prior anchor.



### T4.4 — Text Highlights, Annotations & Personal Bookmarks (Kavita Parity)

* **Priority:** P2 | **Depends on:** T4.1 | **Target:** `migrations_library/0005_annotations_bookmarks.sql` (new), `crates/luthesca-server/src/server/user_state/annotations.rs` (new), `web/js/reader_novel_annotations.js` (new)
* **Root Cause:** Luthesca has no highlights, notes, or bookmarks—core features of Kavita's book reader.
* **Implementation Steps:**
1. Create `migrations_library/0005_annotations_bookmarks.sql`:
* `annotations (id, account_id, work_id, chapter_idx, start_block, start_offset, end_block, end_offset, selected_text, note_md, color_slot, created_at, updated_at)`
* `bookmarks (id, account_id, work_id, chapter_idx, page_idx, block_idx, char_offset, label, created_at)`


2. Add REST endpoints: `GET/POST /api/v1/works/{id}/annotations`, `PATCH/DELETE /api/v1/annotations/{id}`, and `GET/POST/DELETE /api/v1/works/{id}/bookmarks`.
3. On text selection in `.novel-prose` (using `selectionchange` / `pointerup`), show a compact floating highlight bar (5 M3 color slots + "Add Note" + "Copy").
4. Render saved highlights using the **CSS Custom Highlight API** (`CSS.highlights.set(...)` with `StaticRange`/`Range` from `rangeBetween()`—zero DOM mutation, zero break to pagination/anchors!) with a `<mark>` fallback for older browsers.
5. Add a Bookmarks & Annotations tab inside the TOC drawer for one-click jumping.


* **Verification & Tests:**
* API CRUD tests + E2E test creating a highlight, reloading the page, and verifying the highlight range restores at the exact character offsets.



---

## Epic 5: PDF Reader Overhaul (Unblock MuPDF + Client-Side Vector PDF.js)

### T5.1 — Replace Single-Thread MuPDF Bottleneck with Priority-Split Worker Pool

* **Priority:** P1 | **Target:** `crates/luthesca-server/src/formats/mupdf/mod.rs`
* **Root Cause:** One OS thread (`luthesca-mupdf`) with a single `mpsc::unbounded_channel` serializes all scanner `Inspect` calls and interactive `Render`/`TextBoxes` calls. Scanning a PDF library freezes every active PDF reader.
* **Implementation Steps:**
1. Spawn a bounded worker pool: `N_INTERACTIVE = num_cpus.clamp(2, 4)` threads dedicated to `Render` + `TextBoxes`, and `1` separate low-priority thread dedicated exclusively to scanner `Inspect` + cover extraction.
2. Replace `mpsc::unbounded_channel` with bounded channels (`mpsc::channel(64)`) to apply backpressure under load.
3. Wrap `Render` in `Singleflight` + shared `TileCache` (keyed by `(path, mtime, size, page_idx, max_edge_bucket, mime)`).
4. Add request cancellation check (`reply.is_closed()`) right before starting rasterization so abandoned requests (user rapidly scrubbing pages) are skipped immediately instead of burning CPU.


* **Verification & Tests:**
* Concurrency test: saturate `Inspect` with 20 PDFs while simultaneously timing `Render` on an active PDF—assert `Render` p99 latency stays unaffected by the scan queue.



### T5.2 — Stream Raw PDFs & Integrate Client-Side PDF.js Viewer

* **Priority:** P2 | **Target:** `crates/luthesca-server/src/server/media.rs`, `web/js/reader_pdf.js` (new), `web/js/views/reader.js`
* **Root Cause:** Server-rasterized PDFs cap at `2400px` and blur on zoom; client-side PDF.js (as used by Kavita) delivers crisp infinite vector zoom, native text selection, in-document search, clickable PDF outlines/links, and zero server CPU load.
* **Implementation Steps:**
1. Add `GET /api/v1/works/{id}/file` (ACL-checked via `load_work`, supporting full HTTP `Range` requests with `206 Partial Content`, `Accept-Ranges: bytes`, `ETag`, and `Content-Type: application/pdf`) so PDF.js can stream large PDFs incrementally via byte-range requests without downloading the whole file upfront.
2. Bundle or vendor `pdfjs-dist` (ESM build + `pdf.worker.mjs`) into `web/vendor/pdfjs/`.
3. Create `web/js/reader_pdf.js` (`mountPdfReader`) supporting:
* Single page, double spread (odd/even), and continuous vertical scroll.
* Crisp vector zoom, native PDF.js text layer, outline/TOC drawer, in-document search, dark-mode invert toggle, and debounced progress sync (`PUT /api/v1/progress/{work}`).


4. Route `work.format === "pdf"` in `web/js/views/reader.js` to `reader_pdf.js`, keeping `MupdfAdapter` + `reader_manga.js` for `.xps`/`.oxps`, `.djvu`, cover generation, and an optional "Low-memory server-rendered mode" toggle.


* **Verification & Tests:**
* E2E test opening a multi-page PDF: verify `206 Partial Content` range requests, native text selection, 400% crisp zoom, and progress save/restore across reload.



---

## Epic 6: Observability, Performance Budgets & Regression Gates

### T6.1 — Reader Telemetry & Latency Budgets in CI

* **Priority:** P1 | **Target:** `scripts/moontier-test/wave2_latency.py`, `web/tests/reader_manga_e2e.mjs`, `web/tests/reader_novel_e2e.mjs`, `crates/luthesca-server/src/server/media.rs`
* **Implementation Steps:**
1. Add `Server-Timing` headers on `/pages/{idx}`, `/chapters/{idx}`, `/page-manifest`, and `/resources/*` (e.g., `Server-Timing: cache;desc="hit", decode;dur=1.2, total;dur=2.4`) in debug/operator mode so bottlenecks are immediately visible in Chrome DevTools.
2. Enforce hard performance regression gates in CI:
* **Manga warm page flip (in ring):** `< 16 ms` (1 frame)
* **Manga server page hit (CBZ `pread` / unpacked):** p95 `< 8 ms`
* **Manga `304` revalidation:** p95 `< 2 ms`
* **Novel chapter open (warm `chapter_cache`):** p95 `< 25 ms` end-to-end including DOM mount & CSS column layout
* **Zero duplicate HTTP requests** during rapid 10-page manga scrub
* **Zero dropped image-only EPUB spine items** and **0% `404` rate** across `1..=work.chapter_count`


3. Add a memory leak soak test in Playwright/CDP: flip through 100 manga pages and 20 novel chapters, asserting JS heap and `OffscreenCanvas` / `ImageBitmap` memory stay strictly below the 150 MiB ceiling and `destroy()` releases all listeners/workers/caches cleanly.



---

### Recommended Execution Sequence

1. **Sprint 1 (Stop the Bleeding — P0):** `T0.1` → `T0.2` → `T0.3` → `T0.4` → `T2.1` → `T2.2`
2. **Sprint 2 (Manga & PDF Backend Speed — P1):** `T1.1` → `T1.2` → `T1.3` → `T2.3` → `T2.4` → `T5.1`
3. **Sprint 3 (Rich EPUB & Native DOM Novel Reader — P1):** `T3.1` → `T3.2` → `T3.3` → `T3.4` → `T4.1`
4. **Sprint 4 (Kavita Feature Parity & Polish — P2):** `T2.5` → `T2.6` → `T4.2` → `T4.3` → `T4.4` → `T5.2` → `T6.1`
