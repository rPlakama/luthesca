# Luthesca

Self-hosted, multi-account manga, novel, and book library & reader. Linux-only, Nix-first, single-binary server with an embedded zero-bundler web/WASM client.

## Stack & Architecture

- **Backend (`luthesca-server`)**: Rust + Axum + SQLx (SQLite WAL with 20 s batched `fsync`/checkpoint via `FsyncBatcher` and graceful `SIGTERM` WAL `TRUNCATE`), `fd`-based incremental library scanner, and hybrid `nucleo` + FTS5 search.
- **Client (`web/` + `luthesca-wasm`)**: Pure HTML/CSS/ES modules (no npm, no bundler) + WebAssembly (`wasm32-unknown-unknown`, ~120 KiB gzipped) for:
  - **Manga / PDF / DjVu**: OffscreenCanvas Web Worker, `< 150 MiB` LRU bitmap ring, spring pan/zoom, margin auto-crop, warm-night LUT.
  - **Novels / Books**: Client WebAssembly Canvas2D text layout & page renderer (`< 1 ms` page turns), leaf-block content-anchored progress (`(chapter_idx, block_idx, char_offset, pct)`), and IndexedDB offline chapter/progress cache.
  - **UI**: Material 3 Expressive adaptive shell with cover-derived dynamic color (`luthesca-theme`).
- **Formats**:
  - Fixed-page: `.cbz`/`.zip`, `.cbr`/`.rar`, `.cb7`/`.7z`, `.cbt`/`.tar`, loose image dirs, PDF/XPS (MuPDF), DjVu, fixed-layout EPUB.
  - Reflowable: EPUB 2/3, FB2, MOBI/AZW3, HTML, TXT, Markdown, DOCX/ODT, RTF — sanitized via `ammonia` and pre-indexed zstd-compressed into `media.db` (`chapter_cache`).

## Quickstart

Requires Linux (`x86_64`) with Nix + flakes enabled.

```sh
nix develop

# Run with loopback defaults (first run bootstraps admin at /setup)
cargo run -p luthesca-server

# Or with a config file
cp env.yaml.example env.yaml
cargo run -p luthesca-server -- --config "$PWD/env.yaml"
```

Release build / NixOS module (`nix/module.nix`):

```sh
nix build .#default
nix run .#default -- --config /path/to/env.yaml
```

## Repo Layout

```text
├── crates/
│   ├── luthesca-theme/   # WASM-safe Material 3 HCT palette engine
│   ├── luthesca-wasm/    # wasm-bindgen client core (canvas readers, grid, theme)
│   └── luthesca-server/  # Axum + SQLx server, scanner, format adapters, embedded assets
├── web/                  # Zero-bundler HTML/CSS/ES-module UI
├── migrations_library/   # library.db schema
├── migrations_media/     # media.db schema (covers, palettes, archive_entries, chapter_cache)
├── nix/module.nix        # Hardened NixOS service
└── scripts/              # WASM build, modularity, visual & E2E gates
```

## Quality Gates

```sh
nix develop -c scripts/check-all.sh
```

Runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, `check-modularity.sh` (< 800 LOC/file, zero `unwrap`/`expect`/`panic` in non-test Rust), `check-wasm-size.sh` (< 350 KiB gzipped), and `visual-audit.mjs` (headless Chromium).

## Docs

- [`docs/operator.md`](docs/operator.md) — config, systemd/NixOS, backups, troubleshooting
- [`env.yaml.example`](env.yaml.example) — annotated config schema

## Special Thanks

- [Kavita](https://github.com/Kareadita/Kavita) Major system inspired by it.
- [Suwayomi](https://github.com/Suwayomi/Suwayomi-Server) The way to handle mangas and design inspired by it.
- [AO3](https://github.com/otwcode/otwarchive) I love you // External connection to handle fanfics/og works (Luthesca do not intend to harm it in anyway, Luthesca is a passive non-crawler frontend.)


## License

[GPLv3](LICENSE)

