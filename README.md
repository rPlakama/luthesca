# Luthesca

Self-hosted, multi-account manga, novel, and book library & reader. Linux-only, Nix-first, single-binary Rust server with an embedded zero-bundler web/WASM client.

## Features

- **Readers**:
  - *Fixed-page (manga, comics, PDF, DjVu, XPS)*: OffscreenCanvas Web Worker, `< 150 MiB` LRU bitmap ring, spring pan/zoom, margin auto-crop, warm-night LUT, and single-page / double-spread / webtoon modes.
  - *Reflowable (novels, books)*: Client WebAssembly Canvas2D layout (`< 1 ms` page turns), content-anchored progress (`chapter_idx`, `block_idx`, `char_offset`, `pct`), and IndexedDB offline chapter/progress cache.
- **Formats**:
  - *Fixed-page*: `.cbz`/`.zip`, `.cbr`/`.rar`, `.cb7`/`.7z`, `.cbt`/`.tar`, loose image directories, PDF/XPS (MuPDF), DjVu, fixed-layout EPUB.
  - *Reflowable*: EPUB 2/3, FB2, MOBI/AZW3, HTML, TXT, Markdown, DOCX/ODT, RTF — sanitized via `ammonia` and zstd-cached.
- **Library & Scanner**: `fd`-based incremental scanning with live SSE progress HUD, structured chapter/volume/extra series ordering (`cNNN.M`, `Chapter`, `Vol.`, `ComicInfo.xml`, OPF/FB2), and deterministic keyset pagination.
- **Search**: Hybrid `nucleo` fuzzy + SQLite FTS5 search with `@tag` (include, `AND`), `!@tag` (exclude), and quoted multi-word tags (`@"Slice of Life"`), scoped to series, works, and cached AO3 entries.
- **Metadata Matching & Review**: Opt-in auto-match and manual cherry-pick/identify across **AniList**, **MangaDex**, **MangaUpdates**, **RanobeDB**, **OpenLibrary**, and **Hardcover** (optional API key). Replaces extracted file covers with SSRF-guarded matched covers, includes a dedicated **Metadata review** queue (40%–100%, configurable minimum), field locks (*Do Not Match*), and direct URL/ID/ISBN lookup.
- **AO3 Integration**: Optional, passive, rate-governed AO3 frontend with encrypted per-account sessions, official mirror presets, optional reader writes (kudos, comments, bookmarks, subscriptions, mark for later), local work/image caching, and optional local **FlareSolverr** support.
- **Machine Translation**: Cached translation of titles, summaries, and chapters for both local reflowable works and AO3 via **LibreTranslate/Argos** (local CPU NMT), **CTranslate2/NLLB-200**, **Ollama**, **OpenAI-compatible**, **Gemini**, **Claude**, **NanoGPT**, **OpenRouter**, or **OpenCode**, with per-user language settings, encrypted API keys, and custom glossaries. Configure defaults in **Admin → External → Translations**.
- **Multi-Account & Tracking**: Admin/user RBAC with per-library ACLs, reading history, series-aware *Continue reading*, sticky completion, bookmarks, custom collections, and bulk mark read/unread.
- **UI & Architecture**: Rust + Axum + SQLx (SQLite WAL with 20 s batched `fsync` and graceful `SIGTERM` WAL `TRUNCATE`), zero-bundler HTML/CSS/ES-module UI, Material 3 Expressive adaptive shell with cover-derived dynamic color (`luthesca-theme`), and a hardened NixOS module (`server/nix/module.nix`).

## Quickstart

Requires Linux (`x86_64`) with Nix and flakes enabled.

```sh
# Development (first run bootstraps admin at /setup)
nix develop
cargo run --manifest-path server/Cargo.toml -p luthesca-server

# With a config file
cp server/env.yaml.example env.yaml
cargo run --manifest-path server/Cargo.toml -p luthesca-server -- --config "$PWD/env.yaml"

# Release builds
nix build .#server
nix run .#server -- --config /path/to/env.yaml
nix build .#mobile
```

For local CPU-only translation on NixOS, enable `services.libretranslate` on `127.0.0.1:5000` (e.g. `extraArgs = { load-only = "zh,en"; };`) and point **Admin → External → Translations** at it.

## Repo Layout

```text
server/                 # Rust workspace and server sources
├── Cargo.toml
├── crates/
│   ├── luthesca-server/    # Axum + SQLx server, scanner, format adapters, embedded web assets
│   ├── luthesca-wasm/      # wasm-bindgen client core (canvas readers, grid, theme)
│   ├── luthesca-theme/     # WASM-safe Material 3 HCT palette engine
│   ├── luthesca-metadata/  # External metadata providers, matcher, SSRF-guarded cover fetcher
│   └── luthesca-ao3/       # Rate-governed AO3 client, parser, encrypted session store
├── migrations_library/ # library.db schema
├── migrations_media/   # media.db schema (covers, palettes, archive_entries, chapter_cache)
└── nix/module.nix      # Hardened NixOS service
client/
├── web/                # Zero-bundler HTML/CSS/ES-module UI
└── mobile/             # Native Android (Jetpack Compose / Material 3) app
docs/                   # Operator, API, and audit documentation
scripts/                # WASM build, modularity, visual & E2E gates
```

## Checks & Docs

- Run all quality gates: `nix develop -c scripts/check-all.sh` (`fmt`, `clippy`, tests, modularity `< 800 LOC`/file, WASM size, headless visual audit).
- [`docs/operator.md`](docs/operator.md) — configuration, systemd/NixOS, backups, troubleshooting.
- [`docs/api.md`](docs/api.md) — API keys, scopes, endpoint reference, policy and rate limits.
- [`server/env.yaml.example`](server/env.yaml.example) — annotated config schema.

## Special Thanks

- [Kavita](https://github.com/Kareadita/Kavita) Major system inspired by it.
- [Suwayomi](https://github.com/Suwayomi/Suwayomi-Server) The way to handle mangas and design inspired by it.
- [AO3](https://github.com/otwcode/otwarchive) I love you // External connection to handle fanfics/og works (Luthesca do not intend to harm it in anyway, Luthesca is a passive non-crawler frontend.)
- [Mihon](https://github.com/mihonapp/mihon) Manga Reading Tech, amazing application, cho-cho <3. (Basically the whole engine came from Mihon)

## License

[GPLv3](LICENSE)
