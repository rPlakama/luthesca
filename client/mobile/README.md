# Luthesca Mobile

Native Android (Jetpack Compose / Material 3 Expressive) client for Luthesca, maintaining 1:1 feature and design parity with the Web UI (`client/web/`).

## Architecture

- **Language & UI:** Kotlin 2.4, Jetpack Compose (BOM `2025.06.01`), Material 3 Expressive (`1.4.0-alpha16`), `material-kolor` cover-derived dynamic theming, Adaptive Navigation Suite.
- **DI & State:** Hilt (`dagger.hilt`), ViewModels exposing `StateFlow`, `kotlinx.collections.immutable`, DataStore Preferences, Paging 3.
- **Networking & Auth:** Retrofit + OkHttp + `kotlinx.serialization`, Android Keystore-backed `CryptoManager` & `ServerCredentialsStore` (supports cookie sessions and Bearer API keys), `ProgressSyncManager`.
- **Readers:**
  - *Manga / Fixed-page (`feature/reader/manga/`):* Mihon-proven `SubsamplingScaleImageView`, `DirectionalViewPager`, `PhotoView`, `WebtoonViewer`, and `LuthescaPageLoader` with prefetching.
  - *Novel / Reflowable (`feature/reader/novel/`):* `ChapterHtmlParser` + `NovelPaginator` with configurable typography, themes, and content-anchored progress.
- **Native Rust Core (`rust-core/`):** Optional JNI library (`libluthesca_core.so`) built via `cargo-ndk` (`arm64-v8a`, `x86_64`). It is not cross-compiled inside the Nix package by default; opt in locally with `LUTHESCA_BUILD_RUST_CORE=1` when an Android NDK is present (see [`../../docs/release-hardening.md`](../../docs/release-hardening.md)).

## Module Layout

```text
app/src/main/java/dev/luthesca/mobile/
├── core/
│   ├── auth/         # CryptoManager, ServerCredentialsStore
│   ├── network/      # LuthescaApi, LuthescaInterceptors, LuthescaRepository, dto/
│   ├── rust/         # RustBackend, RustBackendBridge (JNI)
│   └── sync/         # ProgressSyncManager
├── di/               # NetworkModule (Hilt)
├── feature/
│   ├── connect/      # Server connection & authentication
│   ├── home/         # Continue reading, recently added, shelves
│   ├── library/      # Library browsing, series/work grids, filters
│   ├── detail/       # SeriesDetailScreen, WorkDetailScreen
│   ├── search/       # Hybrid search with @tag / !@tag filters
│   ├── reader/       # manga/ (Pager & Webtoon) and novel/ (Reflowable)
│   ├── ao3/          # AO3 browsing & reading
│   └── more/         # History, Collections, Bookmarks, Settings, API Keys
└── ui/
    ├── theme/        # LuthescaTheme (M3 + dynamic cover color), Typography
    ├── components/   # ExpressiveComponents
    └── navigation/   # LuthescaNavHost
```

## Development & Nix Builds

From the repository root (Linux-only, Nix-first):

```sh
# Local dev build & unit tests
nix develop -c bash -c 'cd client/mobile && gradle :app:testDebugUnitTest :app:assembleDebug'

# Reproducible offline Nix APK builds (use deps.json mitmCache)
nix build .#mobile          # debug-signed universal APK
nix build .#mobile-release  # unsigned R8/lintVital/compose-mapping release APK

# Optional local release signing via environment variables (keystore stays out of the Nix store)
LUTHESCA_RELEASE_STORE_FILE=/path/keystore.jks LUTHESCA_RELEASE_STORE_PASSWORD=... \
LUTHESCA_RELEASE_KEY_ALIAS=... gradle :app:assembleRelease
```

See [`../../docs/release-hardening.md`](../../docs/release-hardening.md) for release signing, publishing, lint/FIR workaround, and the native core policy.

See [`../../AGENTS.md`](../../AGENTS.md) and [`../../ARCHITECTURE.md`](../../ARCHITECTURE.md) for engineering rules and parity guidelines.
