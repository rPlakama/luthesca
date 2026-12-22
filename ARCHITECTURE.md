# Luthesca Architecture

Fast-onboarding architectural reference for the Luthesca monorepo.

---

## 1. High-Level System Architecture

Luthesca is a self-hosted, multi-account manga, novel, and book library and reader built as a **single-binary Rust server** serving both an **embedded zero-bundler Web/WASM client** and a **native Android (Jetpack Compose / Material 3) client** over a shared HTTP/JSON + SSE API.

```mermaid
flowchart LR
    subgraph Clients
        Web["Web Client (client/web + luthesca-wasm)"]
        Mobile["Android Client (client/mobile + rust-core JNI)"]
    end

    subgraph Server["luthesca-server (Axum + SQLx, Linux-only)"]
        API["HTTP/JSON + SSE API (/api/v1/*)"]
        Auth["RBAC + Cookie Sessions + Bearer API Keys"]
        Scanner["fd Incremental Scanner + Series Ordering"]
        Formats["Format Adapters (CBZ/CBR/CB7/PDF/DjVu/EPUB/FB2/MOBI/DOCX/RTF)"]
        Search["Hybrid nucleo Fuzzy + SQLite FTS5"]
        Meta["luthesca-metadata (AniList, MangaDex, MU, RanobeDB, OpenLibrary, Hardcover)"]
        AO3["luthesca-ao3 (Passive Rate-Governed Client + Translation)"]
        Theme["luthesca-theme (Material 3 HCT Palettes)"]
    end

    subgraph Storage["Local Storage (Linux)"]
        LibDB[("library.db (SQLite WAL)")]
        MediaDB[("media.db (SQLite WAL)")]
        FS["Media Libraries on Disk"]
    end

    Web <-->|"Same-origin HTTP/JSON + Cookie + SSE"| API
    Mobile <-->|"HTTPS/HTTP JSON + Cookie/Bearer + SSE"| API
    API --> Auth
    API --> Search
    API --> Formats
    API --> Meta
    API --> AO3
    API --> Theme
    Scanner --> Formats
    Scanner --> LibDB
    Scanner --> MediaDB
    Formats --> FS
    API --> LibDB
    API --> MediaDB
```

### Communication & Authentication
- **API Base:** `/api/v1/*` (full contract in [`docs/api.md`](docs/api.md)).
- **Web Client:** Served directly from the `luthesca-server` binary (`build.rs` embeds `client/web/` at `/` and `luthesca-wasm` at `/wasm/`). Authenticates with HTTP-only session cookies + CSRF protection; subscribes to `/api/v1/events` via SSE for live scan progress.
- **Mobile Client:** Connects to any user-configured Luthesca server URL. Authenticates via cookie session or Bearer API key (`Authorization: Bearer lth_...`), persisted securely via Android Keystore (`CryptoManager` + `ServerCredentialsStore`).

---

## 2. Directory Structure & Module Map

```text
.
├── AGENTS.md                   # Non-negotiable engineering rules for all agents
├── ARCHITECTURE.md             # This document
├── flake.nix                   # Nix flake: .#server, .#mobile, devShells, NixOS module
├── server/                     # Rust workspace (edition 2024, Linux-only server)
│   ├── Cargo.toml              # Workspace config & strict clippy lints
│   ├── crates/
│   │   ├── luthesca-server/    # Axum HTTP/SSE server, SQLx DBs, scanner, formats, search
│   │   ├── luthesca-wasm/      # wasm-bindgen client core (virtual grid, theme/palette, reader geometry helpers)
│   │   ├── luthesca-theme/     # WASM-safe Material 3 HCT palette & animation engine
│   │   ├── luthesca-metadata/  # External metadata providers, matcher, SSRF-safe cover fetch
│   │   └── luthesca-ao3/       # Rate-governed AO3 parser/client, encrypted sessions, NMT/LLM translate
│   ├── migrations_library/     # SQLite migrations for library.db (accounts, libraries, works, progress, keys)
│   ├── migrations_media/       # SQLite migrations for media.db (covers, palettes, archive entries, chapter cache)
│   └── nix/                    # NixOS systemd module, settings schema, source allowlist
├── client/
│   ├── web/                    # Zero-bundler HTML/CSS/ES-module Material 3 Expressive web UI
│   │   ├── css/                # tokens.css, components.css, shell.css, reader*.css, views*.css, ao3*.css (ao3_hub.css split)
│   │   ├── js/                 # api.js (+ api_catalog.js, api_ao3.js, api_admin.js), router.js, shell.js, components.js (+ views/theme.js), reader_manga*.js, reader_novel*.js, worker*.js
│   │   └── js/views/           # Screen views (home, library, series, likes, search, reader, translations, ao3, admin, settings)
│   └── mobile/                 # Native Android Jetpack Compose / Material 3 Expressive client
│       ├── package.nix         # Offline Nix derivation (gradle.fetchDeps / mitmCache)
│       ├── app/src/main/java/dev/luthesca/mobile/
│       │   ├── core/           # auth/, network/ (Retrofit/OkHttp/DTOs/Repo), rust/ (JNI), sync/
│       │   ├── di/             # Hilt DI modules
│       │   ├── feature/        # home, library, detail, search, reader (manga & novel), ao3, connect, more
│       │   └── ui/             # theme/ (M3 + material-kolor), components/, navigation/
│       └── rust-core/          # Optional native Rust JNI helper (cache, http, parser)
├── docs/                       # Operator guide, API reference, UI & Moontier audit reports
└── scripts/                    # check-all.sh, build-wasm.sh, check-modularity.sh, visual-audit.mjs
```

---

## 3. Core Data Flows

### 3.1 Library Scanning & Media Indexing
1. `scanner/` discovers files incrementally via `fd` and classifies series/chapter/volume ordering (`series_order.rs`).
2. `formats/` extracts metadata, cover art, archive entry manifests (`media.db:archive_entries`), and reflowable chapters (`media.db:chapter_cache`, sanitized with `ammonia` and zstd-compressed).
3. `luthesca-theme` computes cover-derived Material 3 HCT seed colors stored in `media.db`.
4. Database writes go through `db.rs` and `fsync_batcher.rs` (SQLite WAL with 20s batched `fsync` and clean `SIGTERM` `TRUNCATE`).
5. Live progress events stream to clients via `server/events.rs` (SSE).

### 3.2 Reading & Progress Synchronization
- **Fixed-Page (Manga/Comics/PDF/DjVu):**
  - Server serves page manifests (`server/page_manifest.rs`) and individual pages (`server/media.rs`) with caching headers and `io_uring_read` / archive random access.
  - Web uses an OffscreenCanvas Web Worker (`worker.js`, `worker_ring.js`) with a `< 150 MiB` LRU bitmap ring.
  - Mobile uses Mihon's `SubsamplingScaleImageView`, `DirectionalViewPager`, and `WebtoonViewer` backed by `LuthescaPageLoader`.
- **Reflowable (EPUB/FB2/MOBI/HTML/TXT/DOCX/RTF):**
  - Server serves sanitized HTML/CSS chapters from `chapter_cache.rs` + embedded resources (`epub_resources.rs`).
  - Web paginates with native DOM **CSS Multi-Column** (`reader_novel_canvas.js` + `reader_novel_measure.js`, with `luthesca-wasm` geometry helpers) and a continuous-scroll mode; page geometry is measured once per resize/typography change and page turns translate the column track. Offline cache is IndexedDB (`text_cache.js`).
  - Mobile parses chapters (`ChapterHtmlParser`) and paginates (`NovelPaginator`) in Compose.
- **Progress:** Content-anchored (`chapter_idx`, `block_idx`, `char_offset`, `pct`, `page_idx`) persisted to `library.db` and synced via `POST /api/v1/works/:id/progress` (with `ProgressSyncManager` on Android).

### 3.3 Search, Metadata & AO3
- **Search (`search/`):** Combines `nucleo` fuzzy matching with SQLite FTS5, supporting `@tag` (AND include), `!@tag` (exclude), and quoted multi-word tags.
- **Metadata (`luthesca-metadata`):** Opt-in auto-match & manual Identify across AniList, MangaDex, MangaUpdates, RanobeDB, OpenLibrary, and Hardcover, with SSRF-guarded cover fetching and a review queue.
- **AO3 & Translation (`luthesca-ao3`):** Passive, rate-governed AO3 client with encrypted per-account sessions, optional FlareSolverr, and cached NMT/LLM translation (`LibreTranslate`, `CTranslate2`, `Ollama`, `OpenAI`, `Gemini`, `Claude`, etc.).

---

## 4. State Management & Build Pipeline

| Component | State Management | Build / Test Entrypoint |
| :--- | :--- | :--- |
| **Server** | Axum `AppState` (`Arc`), SQLite pools (`library.db`, `media.db`), in-memory search catalog & scan coordinator | `nix build .#server` / `cargo test --manifest-path server/Cargo.toml --workspace` |
| **WASM** | `wasm-bindgen` stateful engines (`manga`, `novel`, `grid`, `theme`) | `bash scripts/build-wasm.sh` / `bash scripts/check-wasm-size.sh` |
| **Web UI** | History `router.js`, module-scoped view state + disposers, IndexedDB (`text_cache.js`), `localStorage` prefs; server version reported over SSE `hello` / diagnostics (`views/version.js`) | Embedded by `luthesca-server/build.rs`; audited by `scripts/visual-audit.mjs` |
| **Mobile** | Hilt DI + ViewModels (`StateFlow`), DataStore Preferences, Encrypted `ServerCredentialsStore`, Paging 3, Coil 3 | `nix build .#mobile` / `cd client/mobile && gradle :app:testDebugUnitTest :app:assembleDebug` |

---

## 5. Related Documentation

- [`AGENTS.md`](AGENTS.md) — Engineering rules & constraints
- [`server/README.md`](server/README.md) — Rust workspace & crate details
- [`client/web/README.md`](client/web/README.md) — Zero-bundler Web/WASM client guide
- [`client/mobile/README.md`](client/mobile/README.md) — Native Android client & Nix APK build guide
- [`docs/api.md`](docs/api.md) — Full HTTP API & scope reference
- [`docs/operator.md`](docs/operator.md) — Deployment, NixOS module, backups, troubleshooting
