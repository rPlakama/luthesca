# Luthesca & Mobile Application — Elaborated Agent Audit Remediation & Implementation Plan

> **Audience:** Autonomous engineering agents and contributors executing parallel or sequential remediation waves across the Luthesca monorepo (`server/`, `client/web/`, `client/mobile/`, `flake.nix`).
>
> **Engineering Contract:** Every task in this plan MUST follow [`AGENTS.md`](../AGENTS.md):
> - **Performance-first:** Never block Tokio or Android Main Thread; zero N+1 SQLite queries; WASM gzip `< 350 KiB`; fixed-page Web ring `< 150 MiB`; Compose `@Immutable`/`@Stable` + `ImmutableList`.
> - **Linux-only & Nix-first:** Reproducible `nix develop` / `nix build` verification; no host-tool assumptions.
> - **Material Design 3 / M3 Expressive:** Semantic color roles, dynamic HCT cover palettes, solid tonal hierarchy (no glass/blur/arbitrary hex), `>= 48dp` touch targets, reduced-motion fallbacks.
> - **Web ↔ Mobile 1:1 Parity:** Keep APIs, features, and UX aligned across both clients.
> - **Strict `/inherit` Hygiene:** Search before writing; call/extend existing helpers rather than duplicating; keep all source files `< 800 LOC`; zero `unwrap_used`/`todo`/`unimplemented`/`dbg_macro`; `#[expect(..., reason = "...")]` instead of `#[allow]`.

---

## Execution Map & Parallel Agent Tracks

```mermaid
flowchart TD
    W0["Wave 0: Critical Security & Data Integrity (P0)"]
    W1["Wave 1: Core Stability, Reader Correctness & Performance (P1)"]
    W2["Wave 2: M3 Expressive, A11y, Modularity (<800 LOC) & /inherit Cleanup (P2)"]
    W3["Wave 3: Web <-> Mobile 1:1 Parity & Release Hardening (P3)"]
    UIX["Dedicated Feature Track: Stretchy Material You 3 Chapter Transition (Mobile + Web)"]

    W0 --> W1
    W1 --> W2
    W2 --> W3
    UIX -. "Respects <800 LOC & /inherit; lands cleanly alongside Wave 1" .-> W2
```

| Track Tag | Workspace Scope | Can Run In Parallel With |
| :--- | :--- | :--- |
| `[SERVER]` | `server/crates/*`, `server/migrations_*` | `[WEB]`, `[MOBILE]` (except API contract changes) |
| `[WEB]` | `client/web/*` | `[SERVER]`, `[MOBILE]` |
| `[MOBILE]` | `client/mobile/app/*`, `client/mobile/rust-core/*` | `[SERVER]`, `[WEB]` |
| `[CROSS]` | `flake.nix`, `scripts/*`, `docs/*`, parity contracts | Coordinates after track milestones |

---

## Dedicated Feature Track: Stretchy Material You 3 Chapter Transition (Mobile + Web)

> **Status:** Implemented across Mobile and Web (pending build/test & visual verification in a host/CI environment where Gradle/Cargo/Playwright can execute).
> **Applies to:** Book / Novel (Local), AO3, and Manga / Fixed-Page (LTR, RTL, Vertical, Webtoon, default PDF) across **both Android Mobile and Web**.

### Locked UX Specification
1. **Visual Anatomy:** Android Material 3 predictive-back-inspired stretchy edge arrow. Invisible in `0..0.12` deadzone → phases in from the screen edge (`alpha 0→1`) as a stretchy rounded teardrop/pill elongating along the pull axis (`surfaceContainerHigh` / `onSurface`) → past `~0.50` pull expands to reveal a compact label (`Ch. N` or short next/prev volume title) → at `>= 1.0` commit threshold snaps with M3 Expressive spring + single crisp haptic tick to **`primaryContainer` / `onPrimaryContainer`** (disarms with hysteresis `< 0.85` to prevent flicker).
2. **Boundary State (No Next/Prev):** Pulling past Ch. 1 (no previous) or final chapter of final volume (no next) displays a muted, higher-resistance, non-armable short-pull pill (`surfaceContainer` / `onSurfaceVariant`) with subtle `Start` / `Finished` cue so the reader knows they hit the real boundary.
3. **Static UI Removal:** Remove Mobile Manga's static `WorkTransition` cards (`MangaModels.kt:buildViewerItems`, `PagerViewer.kt`, `WebtoonViewer.kt`) AND remove Novel Scroll's static bottom chapter buttons (`NovelScrollBody` on Mobile, `.novel-chapter-nav` on Web). Non-gesture accessibility remains via floating HUD arrows, TOC, keyboard shortcuts (`[`/`]`, arrows, volume keys), and ARIA/TalkBack announcements.
4. **Seamless Multi-Volume Chaining:** Novel/Book readers (Mobile + Web) fetch `/api/v1/works/{id}/neighbors` and chain seamlessly across sibling volumes when pulling past the final chapter (forward) or first chapter (backward). AO3 stays intra-work.
5. **Input Semantics:**
   - Touch/pointer drag drives the stretchy arrow 1:1 on both Mobile and Web.
   - Desktop Web mouse wheel / trackpad accumulates pull at boundaries (with brief edge-arrival dwell guard against inertial scrolling + idle spring-back decay).
   - Tap-zones, keyboard shortcuts, volume keys, and HUD buttons still jump immediately.
6. **Landing Anchor:** Pulling **backward** via the stretchy arrow lands at the **END** (last page / bottom) of the previous chapter/volume; pulling **forward** lands at the **START** (page 0 / top). Explicit TOC/HUD chapter jumps continue landing at the start.
7. **Always Enabled + Reduced Motion:** No Reader Settings toggle clutter; OS `prefers-reduced-motion` / Android animator scale switches to a clean in-place crossfade pill (still honoring threshold commit and haptics).

### Implementation Subtasks & `/inherit` Architecture

- [x] **FEAT-01 `[MOBILE]` Shared Stretchy Edge-Pull Engine (`feature/reader/shared/`)**
  - **Create:**
    - `client/mobile/app/src/main/java/dev/luthesca/mobile/feature/reader/shared/ChapterEdgePullState.kt` — Pure-Kotlin `@Stable` state machine (`IDLE`, `PULLING`, `ARMED`, `COMMITTING`, `CANCELLING`), 4-edge mapping (`START`, `END`, `TOP`, `BOTTOM`), rubber-band transfer function, hysteresis disarm (`0.85`), and muted boundary cap. Zero Android dependencies for fast JVM unit tests.
    - `client/mobile/app/src/main/java/dev/luthesca/mobile/feature/reader/shared/StretchyChapterEdgeOverlay.kt` — Single Compose M3 Expressive visual overlay inheriting `MaterialTheme.colorScheme` (cover-derived HCT), `MaterialTheme.motionScheme` (`MotionScheme.expressive()`), `LocalHapticFeedback`, and reduced-motion check.
    - `client/mobile/app/src/main/java/dev/luthesca/mobile/feature/reader/shared/ChapterEdgeNestedScroll.kt` — Shared `NestedScrollConnection` adapter for Compose `HorizontalPager` and `LazyColumn` (suppresses competing platform stretch overscroll at active edges; handles short chapters where `!canScrollForward && !canScrollBackward`).
  - **Unit Tests:** `ChapterEdgePullStateTest.kt` verifying threshold arming, hysteresis disarm, muted boundary resistance, RTL edge inversion, and commit/cancel transitions.

- [x] **FEAT-02 `[MOBILE]` Wire Novel / Book / AO3 Reader + Seamless Multi-Volume Chaining**
  - **Files:** `feature/reader/novel/NovelReaderScreen.kt`, `ui/navigation/LuthescaNavHost.kt`
  - **Changes:**
    - Fetch `repository.neighbors(workId)` for local works (`source == "local"`) to expose `prevWork` / `nextWork` when on first/last readable chapter.
    - Skip blank (`wordCount == 0`) chapters consistently with Web's `chapterNavigation`.
    - Support `initialPosition = "start" | "end"` (and route query param `?pos=end` for neighbor work navigation) so backward edge-pull lands at the last page / bottom of the previous chapter or previous volume.
    - Attach `ChapterEdgeNestedScroll` + `StretchyChapterEdgeOverlay` to both `NovelPaginatedBody` (`START`/`END`) and `NovelScrollBody` (`TOP`/`BOTTOM`).
    - Remove the static `Previous chapter` / `Next chapter` footer buttons from `NovelScrollBody` (lines 921–935).

- [x] **FEAT-03 `[MOBILE]` Wire Manga / Fixed-Page Reader (`PagerViewer` + `WebtoonViewer`)**
  - **Files:** `feature/reader/manga/model/MangaModels.kt`, `feature/reader/manga/MangaReaderScreen.kt`, `feature/reader/manga/viewer/pager/PagerViewer.kt`, `feature/reader/manga/viewer/webtoon/WebtoonViewer.kt`, `ui/navigation/LuthescaNavHost.kt`
  - **Changes:**
    - Remove `ViewerItem.Transition` / `WorkTransition` static cards from `buildViewerItems()` and both Viewers.
    - Add boundary overscroll callbacks (`onEdgePullDelta`, `onEdgePullRelease`, `onEdgePullCancel`) to `PagerViewer` (zoom-pan-aware: only pulls when `SubsamplingScaleImageView`/`PhotoView` cannot scroll further in that direction; respects `LTR`, `RTL`, `VERTICAL`) and `WebtoonViewer` (`WebtoonFrame` top/bottom overscroll).
    - Render `StretchyChapterEdgeOverlay` in `MangaReaderScreen` (reusing `FEAT-01`).
    - Support `?page=last` in `LuthescaNavHost.kt` + `MangaReaderViewModel` so backward edge-pull lands on the last page of `prevWork`.
    - Align Manga HUD transitions with `MaterialTheme.motionScheme` (inheriting Novel's pattern).

- [x] **FEAT-04 `[WEB]` Shared Stretchy Edge-Pull Module (`reader_edge_pull.js` + `reader_edge_pull.css`)**
  - **Create:**
    - `client/web/js/reader_edge_pull.js` — Shared state machine + identical rubber-band curve + lightweight damped spring (`requestAnimationFrame`, zero WASM bloat) + pointer drag tracker + desktop wheel/trackpad accumulator with edge-arrival dwell guard (`220ms`) and idle decay + `prefers-reduced-motion` instant fade fallback + `aria-live="polite"` announcements + DOM/SVG stretchy teardrop/pill renderer.
    - `client/web/css/reader_edge_pull.css` — Token-only M3 Expressive CSS (`--md-sys-color-surface-container-high`, `--md-sys-color-primary-container`, `--md-sys-shape-full`, `--md-sys-motion-*`, solid tonal surfaces, zero blur/glass). Link in `client/web/index.html`.
  - **Inherit:** Inline SVG icons `#i-back`, `#i-next`, `#i-chevron-left`, `#i-chevron-right` from `index.html`; `prefersReducedMotion()` pattern.

- [x] **FEAT-05 `[WEB]` Wire Web Novel (Local + AO3) & Manga (Single/Double/Webtoon + PDF Fallback)**
  - **Files:** `client/web/js/reader_novel.js`, `client/web/js/reader_novel_pager.js`, `client/web/js/reader_novel_chrome.js`, `client/web/js/views/reader.js`, `client/web/js/reader_manga.js`, `client/web/js/reader_manga_nav.js`, `client/web/js/reader_manga_webtoon.js`, `client/web/css/reader.css`
  - **Changes:**
    - **Novel (Local + AO3):** Remove static `.novel-chapter-nav` bottom buttons (`reader_novel_chrome.js:119-123`); fetch `/works/{id}/neighbors` for local novels in `views/reader.js` and pass neighbor callbacks + `?pos=end` handoff; wire `createChapterEdgePull()` into paginated (`START`/`END`) and continuous scroll (`TOP`/`BOTTOM`) modes for touch/pointer drag and desktop wheel/trackpad, honoring `hasSelection()` guard and keeping tap/keyboard immediate.
    - **Manga (Single/Double/Webtoon):** Fix `previousPage()` asymmetry (`reader_manga.js:412-416`) so navigating backward reaches `prev_work_id` (and lands on the last page via `pendingPagesHandoff.initialPage = "last"`); add `prev_work_id` prefetching alongside `maybePrefetchNextWork()`; gate drag/wheel pull on zoom edge (`camera.zoom <= 1.001` or pinned edge) and wire `createChapterEdgePull()` across LTR, RTL, and Webtoon (`TOP`/`BOTTOM`) modes while keeping `[`/`]` and tap-zones immediate.
  - **Modularity Guard:** `reader_novel.js` (800 LOC) and `reader_manga.js` (798 LOC) are at the ceiling — keep integration hooks minimal and place all pull logic inside `reader_edge_pull.js` (keeping every file strictly `< 800 LOC`).

---

## Wave 0: Critical Security & Data Integrity (P0 — Execute First)

> **Goal:** Eliminate all credential leaks, SSRF/XSS vectors, data corruption, and silent sync/cache failures. No Wave 1 work should merge ahead of Wave 0 security fixes.

### Track `[SERVER]`
- [x] **W0-S1 — Fix Redirect SSRF Bypass & Unbounded OOM Buffering in `luthesca-metadata`**
  - **Files:** `server/crates/luthesca-metadata/src/providers/mod.rs:36`, `server/crates/luthesca-metadata/src/images.rs:26-127`
  - **Root Cause:** Shared `reqwest::Client` follows up to 3 redirects without re-validating redirect target host/IP; `ALLOWED_IMAGE_HOSTS` includes `hardcover.app`; `response.bytes().await` buffers entire response before checking `MAX_COVER_BYTES`.
  - **`/inherit` Rule:** Reuse/consolidate the SSRF-safe hop validator, IP pinning, `Policy::none()`, and streaming `response.chunk()` size cap pattern from `server/crates/luthesca-ao3/src/images.rs:248-346` (and unify `sniff_image_mime` into a shared helper).
  - **Acceptance:** Unit test with local mock redirect to `127.0.0.1` fails closed; oversized chunked response without `Content-Length` aborts once exceeding `MAX_COVER_BYTES`.

- [x] **W0-S2 — Fix EPUB SVG XSS Sanitization Bypass & XML Attribute Mangling**
  - **Files:** `server/crates/luthesca-server/src/server/epub_resources.rs:37,147,155-158`
  - **Root Cause:** `is_allowed_resource_mime` strips `; charset=...` parameters while line 155 checks exact `image/svg+xml`, letting `image/svg+xml; charset=utf-8` bypass `sanitize_svg()`; `ammonia` lowercases XML attributes (`viewBox` → `viewbox`).
  - **Fix:** Normalize MIME once via `base_mime(mime)` and reuse for allowlist + dispatch; sanitize SVG via an XML-preserving sanitizer or restore canonical SVG camelCase attributes (`viewBox`, `preserveAspectRatio`, `clipPath`, `linearGradient`, `radialGradient`, `stdDeviation`, etc.) while stripping scripts/event handlers/external `href`s.
  - **Acceptance:** Regression tests for `image/svg+xml; charset=utf-8` with `<script>`/`onload` and valid SVG `viewBox` preservation.

- [x] **W0-S3 — Add Missing Security Headers & Version AO3 Session Handoff Route**
  - **Files:** `server/crates/luthesca-server/src/server/reader_extra.rs:102-199`, `server/crates/luthesca-server/src/server/metadata/mod.rs:470-487`, `server/crates/luthesca-server/src/server/assets.rs:439-453`, `server/crates/luthesca-server/src/server/ao3/handoff.rs:23`
  - **Fix:** Add `X-Content-Type-Options: nosniff` to `work_file` & `preview_image`; add HTTP `Content-Security-Policy` (`frame-ancestors 'none'`), `X-Frame-Options: DENY`, and `Referrer-Policy: same-origin` on HTML shell responses; mount AO3 handoff at `/api/v1/ao3/session/handoff` (keeping deprecated alias only if needed for existing userscript, or updating userscript in lockstep).
  - **`/inherit` Rule:** Consolidate `set_header` / `insert_header` / `set_hdr` (`media.rs:689`, `epub_resources.rs:235`, `reader_extra.rs:202`) into one shared header helper.

- [x] **W0-S4 — Add Missing `bump_write_epoch()` Calls & Fix Broken `catalog.rs` Unit Test**
  - **Files:** `server/crates/luthesca-server/src/server/user_state/annotations.rs:163-352`, `server/crates/luthesca-server/src/server/chapter_cache.rs:142-285`, `server/crates/luthesca-server/src/server/page_manifest.rs:203,453-486`, `server/crates/luthesca-server/src/server/catalog.rs:648-700`
  - **Fix:** Call `state.databases.bump_write_epoch()` after every committed write in annotations, chapter cache, and page manifest; log `save_to_db` errors instead of `let _ =`; update `catalog.rs:697-700` test assertion for `&v={cover_id}` and align `CoverView`/`series_cover_url` (`detail.rs:299`, `series.rs:683`).

### Track `[MOBILE]`
- [x] **W0-M1 — Prevent Bearer API Key Leak to Third-Party Image Hosts & Harden Secret UI**
  - **Files:** `client/mobile/app/src/main/java/dev/luthesca/mobile/core/network/LuthescaInterceptors.kt:52-65`, `di/NetworkModule.kt:105-110`, `feature/translations/TranslationsScreen.kt:405-413`, `feature/connect/ConnectScreen.kt:128-142`, `core/auth/CryptoManager.kt:21-67`, `core/auth/ServerCredentialsStore.kt:127`
  - **Fix:**
    - In `BearerAuthInterceptor`, compare `original.url` `(scheme, host, port)` strictly against `store.cachedUrl?.toHttpUrlOrNull()`; never send `Authorization` to non-matching origins (and configure `followRedirects` safely or strip auth on cross-origin redirect).
    - Mask API key field in `TranslationsScreen` (`PasswordVisualTransformation` + visibility toggle + `KeyboardType.Password`).
    - Restore prior credentials if `ConnectViewModel.connect()` fails after `setTransientAuth()`, and call `clientMe(forceRefresh = true)`.
    - Synchronize `CryptoManager.getOrCreateSecretKey()`, handle `KeyPermanentlyInvalidatedException`, and surface keystore decryption failure to UI instead of silently returning `null`.
  - **Acceptance:** Unit tests for `BearerAuthInterceptor` proving same-origin attaches header and third-party URL (including subdomain/different port) strips it.

- [x] **W0-M2 — Fix `rust-core` "Read Original", Account-Scoped Cache, Init & Error Propagation**
  - **Files:** `client/mobile/rust-core/src/lib.rs:26-308`, `rust-core/src/http.rs:65-141`, `rust-core/src/cache.rs:98-191`, `core/rust/RustBackend.kt:106-207`, `core/network/LuthescaRepository.kt:198-246`
  - **Fix:**
    - Honor `local_orig` / `ao3_orig` (or explicit `preferOriginal: Boolean` JNI parameter) so original HTML is returned when requested.
    - Check `"ok"` result before setting `RustBackend.initialized = true`.
    - Key `chapter_cache` by `(server_origin, account_fingerprint, source, work_id, chapter_idx)` and clear both `memChapterCache` and SQLite caches on `syncAuth()` server/account change.
    - Return structured status (`http_status`, `is_stale`, `body`) over JNI; do **not** fall back to Retrofit on `401`/`403`/`404`; implement `429 Retry-After` support; escape `%` and `_` in `invalidate_prefix` with `ESCAPE '\'`.
    - Delete dead `nativeGetCachedChapter` (`RustBackendBridge.kt:53-57`, `lib.rs:311-327`).

- [x] **W0-M3 — Fix Novel Offline Downloads (`toString()` Corruption & Path Traversal)**
  - **Files:** `client/mobile/app/src/main/java/dev/luthesca/mobile/core/download/WorkDownloadManager.kt:62-236`, `core/network/LuthescaRepository.kt`
  - **Fix:**
    - Serialize downloaded chapters as structured JSON (`RustParsedChapterDto` / `NovelBlock` serializer) instead of `block.toString()`, and wire offline fallback reading in `LuthescaRepository.parsedChapter()`.
    - Reuse/extend `sanitizeFileName` (`WorkDownloadManager.kt:236`) via `/inherit` (plus SHA-256 suffix for collision safety) for all `work_$workId` and page filenames; URL-encode path segments.
    - Fix `resolveBaseDir()` so `CUSTOM` SAF storage mode does not duplicate files into internal/external storage.

- [x] **W0-M4 — Fix AO3 Progress Loss, Ignored HTTP Statuses & Outbox Head-of-Line Blocking**
  - **Files:** `client/mobile/app/src/main/java/dev/luthesca/mobile/core/sync/ProgressSyncManager.kt:66-186`, `core/network/LuthescaRepository.kt:380-389`, `feature/ao3/Ao3Screens.kt:565-573`, `feature/reader/novel/NovelReaderScreen.kt:399-479`
  - **Fix:**
    - Check `if (!resp.isSuccessful) throw HttpException(resp)` in `ao3UpsertProgress` & `ao3Kudos` (inheriting `cancelActiveTranslation` pattern).
    - Extend `ProgressSyncManager` outbox with `source: "local" | "ao3"` and cancel `ao3ProgressJob` before flushing on exit.
    - In `drainOutbox()`, only `break` on transient errors (IO / 5xx / 429); drop or quarantine permanent 4xx entries so one deleted work cannot block the entire queue.
    - Release `writeMutex` across network I/O and guard outbox overwrites with `updatedAt` comparison.

### Track `[WEB]`
- [x] **W0-W1 — Fix Series Cover Palette Leak (`ctx.onCleanup` → `ctx.onDispose`), Light Mode Default & Cross-Account Timers**
  - **Files:** `client/web/js/views/series_detail.js:278-284`, `client/web/js/views/wasm-client.js:224-554`, `client/web/js/views/settings.js:224-621`, `client/web/js/app.js:323-343,687-706`, `client/web/js/reader_novel.js:191-218`, `client/web/js/api.js:770-797`
  - **Fix:**
    - Replace `ctx.onCleanup` with `ctx.onDispose` in `series_detail.js` and guard async `applyWorkPalette()` resolution with a `disposed` flag.
    - Default `applyWorkPalette` `mode` to `resolvedAppearanceMode()` instead of `"dark"`; reset `wasmModulePromise = null` on transient failure; release `bitmap` on null `getContext`; keep `palette-motion` class while `activePalettes.size > 0`.
    - Cancel `prefsTimer` / `pendingPrefsPatch` (`settings.js`) and `themePrefsTimer` (`app.js`) on sign-out, `luthesca:unauthorized`, and account switch.
    - Filter offline queue by `currentAccountId` in `flushProgressQueue()` instead of aborting all entries; dispose `disposeLinks` & `annotationsHandle` in `reader_novel.js:destroy()`; fix unreachable `navigator.sendBeacon` fallback in `api.js:770-797`.

---

## Wave 1: Core Stability, Reader Correctness & Performance (P1)

> **Goal:** Eliminate runtime blocking, memory ceiling violations, N+1 DB hot paths, multi-device bugs, and Android reader/ViewModel race conditions.

### Track `[SERVER]`
- [x] **W1-S1 — Offload Blocking Filesystem, Compression & FTS Rebuild Work Off Tokio Runtime**
  - **Files:** `server/crates/luthesca-server/src/server/assets.rs:163-168,649-651`, `admin/libraries.rs:207,268,633-700`, `admin/scan.rs:184,380`, `admin.rs:635-733`, `fsync_batcher.rs:404-704`, `metadata/mod.rs:383`
  - **Fix:** Pre-compress or `spawn_blocking` asset zstd/gzip compression; move sync `std::fs::canonicalize`/`read_dir`/`metadata` into `spawn_blocking`; move `search::rebuild_from_library` off request hot-path (async coalesced background job) and log errors.

- [x] **W1-S2 — Eliminate N+1 SQLite Queries, Full-Table Series Scan & Missing Indexes**
  - **Files:** `server/crates/luthesca-server/src/server/admin.rs:140-180,462-478`, `user_state/history.rs:401-421`, `catalog/search.rs:188-193,348-361`, `catalog/keyset.rs:29-33,264-268`, `server/migrations_library/`
  - **Fix:** Batch `list_accounts`, `normalize_grants`, and `list_continue_reading` using `crate::db::IN_BATCH` + `push_placeholders`; index series in FTS5 / in-memory `nucleo` catalog; add a new SQLite migration for `(added_at DESC, id DESC)`, `(updated_at DESC, id DESC)` on `works`/`series`, and `collection_items(work_id)`; make `series_sort_key` non-null or indexed expression.

- [x] **W1-S3 — Fix Multi-Device Sessions, Concurrency Races & Rate-Limiter DoS**
  - **Files:** `server/crates/luthesca-server/src/server/auth.rs:554-558`, `user_state.rs:107-130`, `user_state/collections.rs:405-483`, `api/runtime.rs:250-404`, `middleware.rs:196-300,402-431`, `api/keys.rs:177-318`
  - **Fix:**
    - Stop deleting all account sessions on login (`create_session`); support bounded multi-device sessions.
    - Wrap `PATCH /api/v1/prefs` read-merge-write in a single `library_write` transaction; validate readability *before* starting write tx in `update_collection` and batch item inserts.
    - Verify Bearer key hash before charging IP bucket, cache `api_settings` in memory with invalidation on update, replace random bucket eviction with bounded LRU/timestamp sweep, parse `IpAddr` strictly in `normalize_forwarded_ip`, and check scheme in `origin_allowed`.
    - Restrict `?csrf_token=` query fallback strictly to beacon/form progress endpoints; fix `session_token_from_headers` to scan all `luthesca_session` cookies; wrap `max_keys_per_account` check+insert in transaction.

- [x] **W1-S4 — Optimize `page_manifest` MuPDF Probe, `luthesca-ao3` Image Client & Validation Gaps**
  - **Files:** `server/crates/luthesca-server/src/server/page_manifest.rs:155,213-239,461-477`, `server/crates/luthesca-ao3/src/images.rs:82-93,248-268`, `server/crates/luthesca-metadata/src/governor.rs:312-317`, `server/crates/luthesca-server/src/server/user_state/progress.rs:226,441-519`, `annotations.rs:129-284`, `ao3/read.rs:49-658`, `ao3/writes.rs:198-210`, `reader_extra.rs:28-190`, `metadata/mod.rs:149-166,322-338,416-450`
  - **Fix:**
    - Probe PDF page media boxes without full pixel rasterization; batch multi-row INSERTs in `save_to_db`; replace `#[allow]` with `#[expect(..., reason = "...")]`.
    - Pool/reuse `reqwest::Client` in `luthesca-ao3/src/images.rs` and rewrite HTML `<img>` attributes with DOM/tokenizer parsing instead of raw `.replace()`.
    - Validate `chapter_idx <= chapter_count`, percent-decode form progress, cap `annotations` length/counts/bounds, zeroize `ImportCookiesBody.cookies` (`SecretString`), run `metadata::live_search` providers concurrently, check `rows_affected()` in `update_locks`, return `416` on invalid byte ranges in `work_file`, and parse HTTP-date `Retry-After` in `governor.rs`.

### Track `[WEB]`
- [x] **W1-W1 — Enforce `< 150 MiB` Worker Ring Budget & Wire/Remove Dead `NightLut`**
  - **Files:** `client/web/js/worker.js:242-382,555-558`, `client/web/js/worker_ring.js:6-7`
  - **Fix:** Account `hdBitmaps` memory against the 150 MiB total ceiling (evicting ring slots before caching HD bitmaps); flush `state.bitmaps` & re-fetch current page on `activeEdgeBucket` resize; either wire `NightLut` grading inside `drawGraded()` or remove dead allocation; align JS fallback ring window with WASM `[p-1..=p+4]`.

- [x] **W1-W2 — Fix Web View Leaks, Races, `text_cache.js` RAM Spike & Search Bugs**
  - **Files:** `client/web/js/views/search.js:50,179,355`, `views/admin.js:169,384,483-504,608-616`, `views/ao3_reader.js:393-395,521-576,770-774`, `views/home.js:212-290`, `views/reader.js:337-356`, `views/series_detail.js:451-565`, `js/text_cache.js:21-410`, `js/router.js:152-169`, `js/shell.js:595-603`
  - **Fix:**
    - Default search `scopes` to `new Set(["works", "series"])`, remove duplicate click listener, add `Home`/`End` keyboard nav.
    - Fix `admin.js` `loadSystem` 3s interval leak (attach to `tabDisposers`), preserve button SVG icon during `flush()`, place `errorBox` in `dialog__body`, pass `addDisposer` to `renderAdminApi`.
    - Fix `ao3_reader.js`: `keepalive: true` / `sendProgressBeacon` on `pagehide`, sequence-token guard on `mountEngine()`, set `prose.setAttribute("lang", work.language)`.
    - Fix `text_cache.js`: count byte stats via cursor/metadata index instead of `getAll()` loading 50 MiB into RAM; narrow `FORBIDDEN_PATH_RE` to URL paths rather than arbitrary prose text; guard `parsed.chapter !== null`.
    - Fail closed on `router.js` guard exceptions; throttle `shell.js` resize listener; bound concurrency in `series_detail.js` bulk mark read/unread; fix `home.js` retry disposer leak & rejected promise visibility.

### Track `[MOBILE]`
- [x] **W1-M1 — Fix Mobile Reader Thread-Safety, Scaling, Scroll Spam & Immersive Mode**
  - **Files:** `feature/reader/novel/NovelReaderScreen.kt:317-994,1144`, `feature/reader/manga/MangaReaderScreen.kt:246-345`, `feature/reader/manga/viewer/pager/PagerViewer.kt:130,451-453`, `feature/reader/manga/viewer/webtoon/WebtoonViewer.kt:109-117,141,595-662`
  - **Fix:**
    - Measure text on main thread (or switch to a thread-safe `StaticLayout`/`Paint` measurement helper) instead of calling Compose `TextMeasurer` on `Dispatchers.Default`.
    - Call `focusRequester.requestFocus()` and attach `onPreviewKeyEvent` to `NovelScrollBody` too so volume-key paging works in both modes.
    - Fix `chapterPct` reset-to-0 race on chapter load/exit and `NovelScrollBody` anchor overwrite race.
    - Fix `PagerViewer`/`WebtoonViewer` same-size dataset diff check (`displayedItems !== ordered` alone or content diff); set proper `minScale` for `FIT_WIDTH` & `ORIGINAL`; deduplicate `WebtoonViewer.onScrolled` (`if (pageIdx != lastReportedPage)`); fix `RGB_565` `bytesPerRow = width * 2L` + add decode-failure retry UI.
    - Match immersive system-bar hiding in `MangaReaderScreen` + update bar icon light/dark contrast for light novel presets (`Warm Paper`/`Sepia`/`Soft Sage`); remove duplicate exit flush (`DisposableEffect` vs `onCleared`); surface Snackbar errors on bookmark/translation failures; fix blockquote bar height (`IntrinsicSize.Min`).

- [x] **W1-M2 — Fix Non-Atomic DataStore, Route Encoding, Job Cancellation & Screen State Races**
  - **Files:** `core/auth/ServerCredentialsStore.kt:233-297`, `ui/navigation/LuthescaNavHost.kt:111-424`, `feature/library/LibraryScreen.kt:190-383`, `feature/more/MoreScreens.kt:108-754`, `feature/ao3/Ao3Screens.kt:140-224,732-734`, `feature/search/SearchScreen.kt:127-138`, `feature/detail/WorkDetailScreen.kt`, `feature/detail/SeriesDetailScreen.kt`, `feature/translations/TranslationsScreen.kt:204-236`
  - **Fix:**
    - Mutate `prefs` directly inside `dataStore.edit {}` (remove outer `.first()`).
    - `Uri.encode(...)` all route parameters (or migrate to type-safe Navigation Compose routes).
    - Cancel previous in-flight `Job`s across Search, AO3, Novel, Detail, and Translations ViewModels.
    - Move `Jsoup.parseBodyFragment` in `Ao3Screens.kt:732` off main thread into ViewModel (`Dispatchers.Default`).
    - Consume `initialLibraryId`, handle Paging 3 `loadState.append` loading/retry, add `PullToRefreshBox`, and reset invalid sorts on Works↔Series tab switch in `LibraryScreen`.
    - Switch `MoreScreens` & `Ao3Screens` to `collectAsStateWithLifecycle()`, add confirmation dialogs for destructive actions (`clearHistory`, `deleteCollection`, `disconnect`), surface mutation errors via Snackbar, and use `PullToRefreshBox` + ViewModel-backed non-secret drafts in `TranslationsScreen`.

---

## Wave 2: Material 3 Expressive, Accessibility, Modularity (`< 800 LOC`) & `/inherit` Refactor (P2)

> **Goal:** Bring every file under the 800-LOC gate, enforce Compose stability + M3/a11y compliance, and eliminate cross-module code duplication.

### Track `[MOBILE]`
- [x] **W2-M1 — Compose Stability, M3 Expressive Surfaces, Touch Targets (`>= 48dp`) & Insets**
  - **Files:** `ui/components/ExpressiveComponents.kt`, `feature/reader/manga/viewer/pager/PagerViewer.kt`, `feature/reader/manga/MangaReaderScreen.kt`, `feature/reader/novel/NovelReaderScreen.kt`, `feature/library/LibraryScreen.kt`, `feature/search/SearchScreen.kt`, `feature/home/HomeScreen.kt`, `res/values/themes.xml`
  - **Fix:**
    - Annotate `UiState` data classes with `@Immutable` and use `ImmutableList` (`kotlinx.collections.immutable`); replace unkeyed `chunked(2)` in `SearchScreen` with keyed `LazyVerticalGrid`; add `contentType` to lazy lists.
    - Raise `< 48dp` touch targets (`InlineErrorRow` retry, `TagChipRow`, `ThemeColorSwatchPicker`, `TranslatedReadSplitButton` dropdown half) to `>= 48dp`.
    - Fix TalkBack: add `contentDescription` + `selected` semantics on all color swatches, `Role.Button` on clickable chips/surfaces, `contentDescription = null` on cover images adjacent to visible title text.
    - Replace translucent `.copy(alpha = 0.92f..0.96f)` reader HUD bars and `#141218` hardcoded colors with solid M3 tonal `surfaceContainer*` roles; inherit `Theme.Material3.DayNight.NoActionBar` in `themes.xml`.
    - Add `navigationBarsPadding()` + `verticalScroll()` to `ModalBottomSheet`s, `imePadding()` to input dialogs/screens, `displayCutoutPadding()` to novel bottom HUD, `currentWindowAdaptiveInfo()` + readable prose max-width on tablets, and `Locale.ROOT` to all `String.format` calls.

- [x] **W2-M2 — Split Mobile Files `> 800 LOC` & Consolidate `/inherit` Duplications**
  - **Splits:**
    - `NovelReaderScreen.kt` (1,318 LOC) → `NovelReaderViewModel.kt`, `NovelReaderScreen.kt`, `NovelReaderBodies.kt`, `NovelReaderChrome.kt`
    - `MoreScreens.kt` (904 LOC) → `MoreHubScreen.kt`, `BookmarksScreen.kt`, `CollectionsScreens.kt`, `HistoryScreen.kt`, `LikesScreen.kt`, `SettingsSection.kt`
    - `LuthescaDtos.kt` (885 LOC) → `CoreDtos.kt`, `Ao3Dtos.kt`, `TranslationDtos.kt`
    - `MangaReaderScreen.kt` (876 LOC) → `MangaReaderViewModel.kt`, `MangaReaderScreen.kt`, `MangaReaderChrome.kt`
  - **`/inherit` Consolidations:**
    - Extract shared Theme & Storage Settings composables (deduping `ConnectScreen` ↔ `MoreScreens`).
    - Extract `ReaderWindowEffects` (deduping `FLAG_KEEP_SCREEN_ON` + brightness + immersive bars across Manga & Novel) and shared cover-theme wrapper (wire into `Ao3WorkDetailScreen` too).
    - Replace `SearchHitDto.resolveCoverUrl` with `resolveAbsoluteCoverUrl`; wire unused `InlineErrorRow` into `HomeScreen`/`LibraryScreen`; unify translation trigger/error flow; delete unused `WorkDetailResponse`.
    - Align `ChapterHtmlParser.kt` with `rust-core/src/parser.rs` (`<pre>`, `<table>`, `<svg><image>`, `data:`) or document exact fallback contract.

### Track `[SERVER]` & `[WEB]` & `[CROSS]`
- [x] **W2-X1 — Fix Modularity Gate Violations & Extend Gate to Kotlin / `rust-core`**
  - **Files:** `client/web/js/api.js` (807 LOC), `flake.nix` (814 LOC), `scripts/check-modularity.sh:134-138`
  - **Fix:**
    - Split `client/web/js/api.js` into `api.js` (core/fetch/beacons) + `api_ao3.js` + `api_catalog.js` (re-exported cleanly to preserve all callers).
    - Extract devShell/VM check blocks out of `flake.nix` into `server/nix/` to bring `flake.nix` `< 700 LOC`.
    - Add `*.kt` to `scripts/check-modularity.sh` (once W2-M2 lands) and wire `rust-core/` into formatting/clippy checks (upgrade to edition 2024 or document workspace policy).

- [x] **W2-X2 — Consolidate Server & Web `/inherit` Duplications & M3/CSS Polish**
  - **Server consolidations:**
    - Unify sliding-window rate limiter (`api/runtime.rs` ↔ `middleware.rs`).
    - Centralize `is_unique_violation` (4 copies → `crate::db`).
    - Unify account validators (`auth.rs` ↔ `admin.rs`, fixing `1-80` vs `100` mismatch).
    - Share `SecretString`/`wipe_*`/`sha256_hex` (`luthesca-server` ↔ `luthesca-ao3`).
    - Unify byte-range parser (`media.rs` ↔ `reader_extra.rs`) and library ACL query helper.
  - **Web consolidations & polish:**
    - Dedupe `declsToMap` (`wasm-client.js` ↔ `settings.js`), `tokens.css` duplicated light palette block, and version constant (`"0.1.0"` → server/build-injected version `0.1.6`).
    - Fix disabled `.icon-button`/`.split-button` recipe in `components.css:100,254` to match `.button[disabled]` (12% container / 38% content).
    - Fix nested `<label>` in `settings_api.js:165-174`; switch `api.js:progress.get` to `GET /api/v1/progress/{work_id}`; update `ARCHITECTURE.md`, `AGENTS.md`, `client/web/README.md` to reflect CSS Multi-Column novel layout (retiring outdated WASM Canvas2D claim).

---

## Wave 3: Web ↔ Mobile 1:1 Parity & Release Hardening (P3)

> **Goal:** Close prioritized parity gaps (`AGENTS.md §1.5`) and harden reproducible Nix release builds.

- [x] **W3-W1 `[WEB]` Close Web-Side Parity Gaps**
  - Export & build UI for `/api/v1/likes` (matching Mobile `LikesScreen`).
  - Expose local work/chapter translation API & UI on Web (matching Mobile `TranslationsScreen` & reader translate actions).
  - Review 15 render-blocking `<link rel="stylesheet">` tags in `client/web/index.html` for route/module grouping if LCP warrants it.

- [x] **W3-M1 `[MOBILE]` Close Mobile-Side Parity Gaps**
  - Add OkHttp SSE listener for `/api/v1/events` (live scan & translation progress, replacing 2s polling).
  - Add `/api/v1/prefs` server sync (theme, appearance, reader prefs) and PDF `pages` ↔ `text` view toggle.
  - Add annotations/highlights CRUD (`/works/{id}/annotations`), novel in-chapter search, chapter-level read indicators & bulk mark-up-to-chapter actions, and AO3 social/session/bookmark/comment flows.
  - Support HTTP-date `Retry-After` in `LuthescaInterceptors.kt` without blocking OkHttp dispatcher threads; wire `customBrightness` slider UI; defer `POST_NOTIFICATIONS` permission request until first download/translation.

- [x] **W3-X1 `[CROSS]` Nix Release & Toolchain Hardening**
  - **Files:** `client/mobile/package.nix`, `client/mobile/app/build.gradle.kts`, `flake.nix`, `client/mobile/app/src/main/res/xml/network_security_config.xml`
  - **Fix:**
    - Wire optional release keystore signing via env vars (keep debug fallback only for local debug builds); re-enable `lintVitalRelease` & `produceReleaseComposeMapping` in `client/mobile/package.nix`.
    - Decide & document whether `libluthesca_core.so` is cross-compiled inside Nix (NDK + Rust targets) or cleanly gated; verify `llvmPackages.lld` in `flake.nix` `devShells.default` for `scripts/build-wasm.sh`.
    - Narrow `network_security_config.xml` cleartext allowance (e.g., private LAN/user-configured hosts rather than unconditional global cleartext if feasible for self-hosted HTTP).

---

## Verification Gate Commands (Run Per Wave)

```sh
# 1. Server + WASM + Modularity + Web checks
nix develop -c scripts/check-all.sh --no-visual
nix develop -c cargo fmt --manifest-path server/Cargo.toml --all --check
nix develop -c cargo clippy --manifest-path server/Cargo.toml --all-targets -- -D warnings
nix develop -c cargo test --manifest-path server/Cargo.toml --workspace
nix develop -c bash scripts/check-wasm-size.sh
nix develop -c bash scripts/check-modularity.sh

# 2. Mobile unit tests, lint & APK builds
nix develop -c bash -c 'cd client/mobile && gradle :app:testDebugUnitTest :app:lintDebug :app:assembleDebug'

# 3. Mobile rust-core check
nix develop -c cargo clippy --manifest-path client/mobile/rust-core/Cargo.toml --all-targets -- -D warnings
nix develop -c cargo test --manifest-path client/mobile/rust-core/Cargo.toml

# 4. Reproducible Nix package builds
nix build .#server
nix build .#mobile
```
