# AGENTS.md — Engineering Rules & Constraints for Luthesca

This file is the authoritative engineering contract for all AI agents and contributors working in the Luthesca monorepo. Read this before modifying any file.

---

## 1. Core Engineering Rules (Non-Negotiable)

### 1.1 Performance-Focused
- **Low latency, minimal memory footprint, zero unnecessary allocations, efficient I/O** across the Rust server, WASM core, Web client, and Android mobile client.
- **Server (`server/`):**
  - Never block the Tokio async runtime with synchronous disk I/O, heavy parsing, or CPU-bound work; offload to `spawn_blocking` or dedicated pools, and use `io_uring_read` / streaming where appropriate.
  - Eliminate N+1 SQLite queries; use batched queries, keyset pagination, and prepared/indexed lookups across `library.db` and `media.db`.
  - Respect the 20s batched `fsync` (`fsync_batcher`) and WAL `TRUNCATE` lifecycle; avoid unbatched write amplification.
  - Keep WASM gzipped bundle size strictly under **350 KiB** (`scripts/check-wasm-size.sh`).
- **Web (`client/web/`):**
  - Zero-bundler vanilla ES modules; no Node build toolchain or framework bloat.
  - Keep the fixed-page reader bitmap ring `< 150 MiB`; the reflowable novel reader paginates with native DOM **CSS Multi-Column** (`reader_novel_canvas.js` / `reader_novel_measure.js`, with WASM geometry helpers) and continuous scroll, measuring page geometry once per resize/typography change to avoid layout thrashing on page turns.
- **Mobile (`client/mobile/`):**
  - Never block the Android main thread (no sync disk/network/HTML parsing on UI thread).
  - Minimize Jetpack Compose recompositions: use `@Immutable`/`@Stable` types, `kotlinx.collections.immutable` (`ImmutableList`), stable keys in `LazyColumn`/`LazyVerticalGrid`, `derivedStateOf`, and `compose-stability.conf`.
  - Configure Coil memory/disk caches and image downsampling appropriately; avoid decoding full-resolution bitmaps for thumbnails.

### 1.2 Linux-Only
- Luthesca targets **Linux (`x86_64-linux`) exclusively** for development, server runtime, CI, and Nix build pipelines.
- Do **not** add Windows or macOS workarounds, conditional `#[cfg(windows)]` / `#[cfg(target_os = "macos")]` shims, or cross-platform bloat.
- The server crate intentionally hard-fails on non-Linux targets (`server/crates/luthesca-server/src/linux.rs`).

### 1.3 Nix-First Builds
- All dev environments, toolchains, quality gates, and release artifacts must be reproducible via **Nix** (`flake.nix`, `server/nix/`, `client/mobile/package.nix`).
- Do **not** depend on globally installed host tools or unpinned external downloads in build scripts.
- Mobile Gradle dependencies are pinned in `client/mobile/deps.json` for offline Nix builds (`mitmCache`).
- Standard commands:
  - Dev shell: `nix develop`
  - Server package: `nix build .#server`
  - Mobile APK: `nix build .#mobile`
  - Full quality gates: `nix develop -c scripts/check-all.sh`

### 1.4 Material 3 (Material You)
- Strictly follow **Material Design 3** and **Material 3 Expressive** guidelines across both Web and Android.
- Use semantic Material 3 color roles (`primary`, `surfaceContainer*`, `onSurfaceVariant`, etc.) and cover-derived dynamic HCT palettes (`luthesca-theme` on Web/Server, `material-kolor` + dynamic color on Android).
- Prefer tonal surface hierarchy over decorative drop shadows; never use glassmorphism, blur, or arbitrary hardcoded hex colors for themed UI.
- Ensure reachable states are handled cleanly: loading, refresh, empty, error with retry, offline/stale, pressed/focused/selected, and accessible touch targets (`>= 48dp` on Android).

### 1.5 Web <-> Native 1:1 Parity
- The Web UI (`client/web/`) and Native Mobile Client (`client/mobile/`) must maintain near **1:1 parity** in:
  - Features & user flows (Home, Library, Series/Work detail, Search with `@tag` / `!@tag`, Fixed-page Manga & Reflowable Novel readers, Reading Progress/History, Likes, Bookmarks/Annotations, Collections, AO3 integration, Translations, Settings & API keys).
  - Navigation structure and mental model.
  - Visual hierarchy, Material 3 tokens, dynamic cover theming, and responsive states.
- When adding or modifying a user-facing feature or API contract, update both clients or explicitly track any platform-justified exception.

---

## 2. Code Hygiene & Reuse (`/inherit`)

- **Always inherit from the existing codebase.** Search before writing; call and extend existing helpers, DTOs, components, and pipelines rather than duplicating logic.
- **Rust lints (enforced by `server/Cargo.toml` & `scripts/check-all.sh`):**
  - `unwrap_used = "deny"`, `todo = "deny"`, `unimplemented = "deny"`, `dbg_macro = "deny"`, `unused_result_ok = "deny"`.
  - Every `unsafe` block must contain a single operation and a `// SAFETY:` comment (`undocumented_unsafe_blocks = "deny"`, `multiple_unsafe_ops_per_block = "deny"`).
  - Prefer `#[expect(..., reason = "...")]` over `#[allow(...)]`.
- **Modularity gate:** Keep source files `< 800 LOC` (`scripts/check-modularity.sh`). Split cohesive submodules rather than creating monoliths.
- **No secret leaks:** Never log passwords, session cookies, API keys, or decrypted secrets.

---

## 3. Quick Verification Commands

```sh
# Rust formatting, clippy, unit tests, modularity, WASM size
nix develop -c scripts/check-all.sh --no-visual

# Specific Rust gates
nix develop -c cargo fmt --manifest-path server/Cargo.toml --all --check
nix develop -c cargo clippy --manifest-path server/Cargo.toml --all-targets -- -D warnings
nix develop -c cargo test --manifest-path server/Cargo.toml --workspace

# Android unit tests & debug APK
nix develop -c bash -c 'cd client/mobile && gradle :app:testDebugUnitTest :app:assembleDebug'

# Reproducible Nix builds
nix build .#server
nix build .#mobile
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for the complete system map, data flow, and module responsibilities.
