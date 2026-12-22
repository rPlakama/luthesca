# Luthesca Web Client

Zero-bundler HTML/CSS/ES-module Material 3 Expressive web client embedded directly into `luthesca-server` at compile time (`LUTHESCA_WEB_DIR` + `LUTHESCA_WASM_PKG_DIR`).

## Structure

- `index.html`: Single-page app shell (inline SVG sprite, app shell, search overlay, account menu; a single ES-module entry `js/app.js`).
- `css/`:
  - Tokens & shell: `tokens.css` (one shared Resting Light palette block served by `data-theme="light"` or the resolved auto hint `data-appearance="light"`), `layout.css`, `components.css`, `shell.css`, `surfaces.css`, `views.css`, `views_extra.css`.
  - Readers: `reader.css`, `reader_paged.css`, `reader_manga.css`, `reader_edge_pull.css` (stretchy M3 chapter transition).
  - AO3 & API docs: `ao3.css` (search scope chips, AO3 cards, admin external controls), `ao3_hub.css` (hub/work/session/translation/reader overlay), `ao3_filters.css`, `ao3_session.css`, `ao3_reader.css`, `api_docs.css`.
- `js/`:
  - Core: `app.js`, `router.js`, `routes/index.js`, `shell.js` (nav dests, account menu, scan HUD, rAF-coalesced resize breakpoints), `components.js` (M3 menus/dialogs/snackbars/progress; theme helpers live in `views/theme.js` and are re-exported), `scan_hud.js`, `tooltip.js`.
  - API & Cache: `api.js` (transport, CSRF, typed errors, SSE, beacons), `api_catalog.js` (works/series/search/progress/likes), `api_ao3.js`, `api_admin.js`, `api_keys.js`, `api_normalize.js`, `text_cache.js` (IndexedDB).
  - Readers: `reader_manga*.js`, `worker.js`, `worker_ring.js` (OffscreenCanvas `< 150 MiB` LRU ring), `reader_novel*.js` (native DOM CSS Multi-Column pagination via `reader_novel_canvas.js` / `reader_novel_measure.js`, continuous scroll, per-page column-track transform), `reader_pdf.js`, `reader_jump.js`, `reader_edge_pull.js`.
  - Views (`js/views/`): `home.js`, `library.js`, `series.js` (+ `work_detail_hero.js` for the hero/like/translate actions), `series_detail.js`, `series_index.js`, `search.js`, `reader.js`, `history.js`, `likes.js`, `collections.js`, `shelf.js`, `ao3*.js`, `translations.js`, `settings.js`, `settings_api.js`, `api_docs.js`, `admin*.js`, `auth.js`, `theme.js`, `css_tokens.js`, `version.js`.
  - Version: `views/version.js` resolves the server-reported version (SSE `hello` / diagnostics) with a `0.1.6` fallback instead of a hardcoded `0.1.0`.

## Rendering & modularity notes

- Novel pagination is **CSS Multi-Column** (`reader_novel_canvas.js` + `reader_novel_measure.js`): page geometry is measured once per resize/typography change, then page turns translate the column track; text selection, CJK/BiDi, images, tables, footnotes and highlights stay native DOM. The old WASM Canvas2D renderer is retired (WASM still supplies geometry/theme/virtual-grid helpers).
- Files stay `< 800 LOC` (`scripts/check-modularity.sh`). Large view/API modules are split into cohesive companions (`api_catalog.js`, `api_ao3.js`, `work_detail_hero.js`, `views/theme.js`, `ao3_hub.css`) and re-exported so call sites keep importing `api.js` / `components.js`.
- `index.html` keeps a single render-blocking `<link>` per stylesheet layer (no CSS `@import` waterfall, no inline handlers/styles — strict CSP). Route-scoped CSS is small and same-origin; all links are needed for the first route paint and visual audit, so no lazy stylesheet loader is used.

## Verification

- **JS syntax:** `for f in client/web/js/*.js client/web/js/routes/*.js client/web/js/views/*.js; do node --check "$f"; done`
- **WASM build & `< 350 KiB` gzipped gate:** `nix develop -c bash scripts/build-wasm.sh && bash scripts/check-wasm-size.sh`
- **Modularity gate (`< 800 LOC`/file):** `bash scripts/check-modularity.sh`
- **Headless Chromium visual audit:** `nix develop -c node scripts/visual-audit.mjs`

All user-facing features and Material 3 tokens must remain in near 1:1 parity with [`../mobile/`](../mobile/README.md). Web-side parity surfaces include Likes (`/likes` + heart toggle on work detail) and local work/chapter translation (hero Translate action, reader Original/Translated actions, `/translations` preferences + active job + audit).
