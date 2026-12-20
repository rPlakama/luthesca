# Luthesca Server Workspace

Linux-only Rust workspace (Edition 2024, MSRV 1.97, pinned via `flake.nix`) powering the Luthesca server and its embedded WASM core.

## Crates

| Crate | Target | Responsibility |
| :--- | :--- | :--- |
| `crates/luthesca-server` | `x86_64-linux` | Axum HTTP/SSE API, SQLx (`library.db` + `media.db`), `fd` incremental scanner, format adapters (CBZ/CBR/CB7/CBT/PDF/DjVu/EPUB/FB2/MOBI/DOCX/ODT/RTF/TXT), hybrid `nucleo` + FTS5 search, `fsync_batcher`, `io_uring_read`, embedded web/WASM asset serving. |
| `crates/luthesca-wasm` | `wasm32-unknown-unknown` | `wasm-bindgen` frontend core: reflowable Canvas2D layout, fixed-page manga viewport math, virtual grid layout, and Material 3 theme bridge. Must stay `< 350 KiB` gzipped. |
| `crates/luthesca-theme` | Host + `wasm32` | Material 3 HCT palette generator, cover seed extraction, and spring/transition helpers. |
| `crates/luthesca-metadata` | `x86_64-linux` | External metadata providers (AniList, MangaDex, MangaUpdates, RanobeDB, OpenLibrary, Hardcover), fuzzy matcher, rate governor, and SSRF-guarded cover fetcher. |
| `crates/luthesca-ao3` | `x86_64-linux` | Passive, rate-governed AO3 frontend client, HTML parser, AES-256-GCM encrypted session store, FlareSolverr integration, and cached NMT/LLM translation service. |

## Databases & Migrations

- `migrations_library/` (`library.db`): Accounts, RBAC/ACLs, libraries, series, works, reading progress, history, annotations, bookmarks, collections, metadata review, Bearer API keys.
- `migrations_media/` (`media.db`): Extracted/matched cover blobs, Material 3 palettes, archive entry indexes, zstd-compressed sanitized chapter cache & CSS.

## Common Commands

```sh
# Enter pinned Linux dev shell
nix develop

# Format, lint, and test workspace
cargo fmt --manifest-path server/Cargo.toml --all --check
cargo clippy --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path server/Cargo.toml --workspace

# Run server locally
cargo run --manifest-path server/Cargo.toml -p luthesca-server -- --config env.yaml

# Build production Nix binary (with embedded web + WASM)
nix build .#server
```

See [`../AGENTS.md`](../AGENTS.md) and [`../ARCHITECTURE.md`](../ARCHITECTURE.md) for strict engineering rules (zero `unwrap_used`, `< 800 LOC`/file, Linux-only).
