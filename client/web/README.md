# Luthesca Web Client

Zero-bundler HTML/CSS/ES-module Material 3 Expressive web client embedded directly into `luthesca-server` at compile time (`LUTHESCA_WEB_DIR` + `LUTHESCA_WASM_PKG_DIR`).

## Structure

- `index.html`: Single-page app shell.
- `css/`: Material 3 design tokens (`tokens.css`), adaptive shell (`shell.css`), surfaces & components (`surfaces.css`, `components.css`), views (`views.css`, `views_extra.css`), readers (`reader.css`, `reader_manga.css`, `reader_paged.css`), AO3 (`ao3*.css`), and API docs (`api_docs.css`).
- `js/`:
  - Core: `app.js`, `router.js`, `routes/index.js`, `shell.js`, `components.js`, `scan_hud.js`, `tooltip.js`
  - API & Cache: `api.js`, `api_admin.js`, `api_keys.js`, `api_normalize.js`, `text_cache.js` (IndexedDB)
  - Readers: `reader_manga*.js`, `worker.js`, `worker_ring.js` (OffscreenCanvas `< 150 MiB` LRU ring), `reader_novel*.js` (WASM Canvas2D `< 1 ms` turns), `reader_pdf.js`, `reader_jump.js`
  - Views (`js/views/`): `home.js`, `library.js`, `series.js`, `series_detail.js`, `series_index.js`, `search.js`, `reader.js`, `history.js`, `collections.js`, `shelf.js`, `ao3*.js`, `translations.js`, `settings.js`, `settings_api.js`, `api_docs.js`, `admin*.js`, `auth.js`

## Verification

- **WASM build & `< 350 KiB` gzipped gate:** `nix develop -c bash scripts/build-wasm.sh && bash scripts/check-wasm-size.sh`
- **Modularity gate (`< 800 LOC`/file):** `bash scripts/check-modularity.sh`
- **Headless Chromium visual audit:** `nix develop -c node scripts/visual-audit.mjs`

All user-facing features and Material 3 tokens must remain in near 1:1 parity with [`../mobile/`](../mobile/README.md).
