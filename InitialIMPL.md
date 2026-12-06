# Luthesca — Initial Implementation Plan (A.1 Structure & B.1 Design)

> **Scope:** Deep-research engineering blueprint for **A.1 (Structure)** and **B.1 (Design)** as defined in [`README.md`](README.md), covering a lightweight, multi-account, Linux-only self-hosted library and reader for **Mangas**, **Novels**, and **Books**.  
> **Future seam:** **C.1 (External Connections — `ao3instance` first)** is explicitly **not implemented** in this initial phase, but its schema columns, trait boundaries, and content-anchored progress model are reserved cleanly so C.1 lands later without breaking migrations.

---

## 0. Naming, Scope & Reference Lineage

### 0.1 Canonical Naming & Nix-First Target
The repository directory and remote slug use `lustheca`, whereas [`README.md`](README.md) names the project **Luthesca**. Per finalized decision:
- **Canonical Identifier:** **`luthesca`** across all Cargo workspace crates (`luthesca-theme`, `luthesca-wasm`, `luthesca-server`), binary (`luthesca-server`), configuration directory (`~/.config/luthesca`), environment prefix (`LUTHESCA_*`), and NixOS module (`services.luthesca`).
- **Nix-First Distribution:** Luthesca is built for **Nix** (`flake.nix` + `nix/module.nix`), which pins the Rust toolchain, `wasm32-unknown-unknown` target, `wasm-bindgen-cli`, `wasm-opt`, `fd`, `openssl`, `sqlite`, `mupdf`, and archive libraries reproducibly.

### 0.2 Reference Lineage (`musika` & `ao3instance`)
Both reference projects were cloned into [`references/`](references/) (`references/musika` at `de8b001` / `v0.8.2`, `references/ao3instance` at `f632334` / `v0.1.8`; also cross-checked against `../musika` at `b14d562`). Every architectural primitive in Luthesca builds directly on battle-tested patterns from those two codebases:

| Domain | Inherited Pattern | Reference Source |
| :--- | :--- | :--- |
| **SQLite Split & Pools** | Two physical WAL databases (`library.db`, `media.db`), dedicated single-writer pools, lazy search pool, `SCHED_IDLE` sync writer, 60s idle burst reaping | `references/musika/src/db.rs` |
| **SQLite PRAGMAs & Cheats** | `cache_size = -2048` (2 MiB), `mmap_size = 268435456` (256 MiB), `temp_store = MEMORY`, `journal_size_limit = 16777216`, `statement_cache_capacity(32)`, `optimize_on_close(true, 400)`, `PRAGMA shrink_memory` | `references/musika/src/db.rs:691-721` |
| **Linux OS Primitives** | `mallopt` (`M_ARENA_MAX=1`, `M_TRIM_THRESHOLD`, `M_MMAP_THRESHOLD`), `malloc_trim(0)`, `sched_setscheduler(SCHED_IDLE)` + `ioprio_set(IOPRIO_CLASS_IDLE)`, `readahead(2)` + `posix_fadvise(WILLNEED)`, `close_range(3, u32::MAX, CLOSE_RANGE_CLOEXEC)`, `/proc/self/smaps_rollup` RSS probe | `references/musika/src/linux.rs` |
| **Optional `io_uring` Batching** | Reusable 64-slot thread-local `IoUring` reader (`read_many`) with `EINTR` retry, short-read resubmission, and poison recovery | `references/musika/src/io_uring_read.rs` |
| **Crypto & Security Standards** | OpenSSL CSPRNG + AES-256-GCM (`hex(nonce \|\| tag \|\| ct)`), `0600` key file via `create_new`, `verify_private_dir`/`verify_private_key`, `write_volatile` + `SeqCst` fence zeroization, purpose AAD binding, `SecretString` redaction, S1–S10 normative security rules | `references/musika/src/crypto.rs`, `references/ao3instance/src/crypto.rs`, `references/ao3instance/docs/security-standards.md` |
| **Safe Config / Env Hygiene** | Owner-only, non-symlink, non-group/world-writable file checks; key allowlist/denylist; single typed startup config | `references/musika/src/entry.rs`, `references/ao3instance/src/config.rs` |
| **Bulk SQL & Atomic Writes** | `INSERT_BATCH = 32`, `IN_BATCH = 500`, keyset pagination (`LIMIT 500`), revision-gated FTS rebuilds, streaming diff hashes, atomic temp-file + `rename` | `references/musika/src/cache.rs`, `references/musika/src/library/sync.rs` |
| **Hybrid Search** | Memory-budgeted in-process `nucleo` fuzzy index (64 MiB default) backed by SQLite FTS5 fallback (`unicode61` + quoted prefix tokens) | `references/musika/src/search.rs` |
| **Cover Pipeline** | 320 px thumbnails, 4096 px max raw cap, 8192 px dimension pre-check, RAII `Claim` deduplication for in-flight jobs | `references/musika/src/covers.rs` |
| **Material 3 Color Engine** | `material-colors` HCT solver, `QuantizerCelebi`, `Dominant`/`Colorful` scoring, Hasler–Süsstrunk colorfulness → `Smart` variant, `Spec::Dms` (`Spec2025` + raised accent chromas + TonalSpot neutrals), `PaletteMotion` crossfade | `references/musika/src/colors/{scheme,engine,seed}.rs`, `references/musika/src/ui/palette.rs` |
| **Web Stack & Reader Schema** | `axum` 0.8 router, `SameSite=Lax` / `Origin` guard, `ammonia` HTML sanitization, content-anchored reading progress (`chapter_idx`, `block_idx`, `char_offset`, `pct`), `cleanSourceWith` Nix allowlist, hardened `nix/module.nix` | `references/ao3instance/src/server/mod.rs`, `references/ao3instance/migrations/0001_init.sql`, `references/ao3instance/flake.nix`, `references/ao3instance/nix/module.nix` |
| **Strict Lint Floor** | Rust `edition = "2024"`, `unwrap_used = "deny"`, `undocumented_unsafe_blocks = "deny"`, `multiple_unsafe_ops_per_block = "deny"`, `allow_attributes_without_reason = "deny"`, `unused_result_ok = "deny"`, `match_wildcard_for_single_variants = "deny"`, `dbg_macro`/`todo`/`unimplemented = "deny"` | `references/musika/Cargo.toml`, `references/ao3instance/Cargo.toml` |

---

## A.1 System Structure & Backend Architecture

### A.1.0 High-Level Architecture Overview

Luthesca deploys as a **single Linux server binary** (`luthesca-server`) embedding a zero-bundler **Pure HTML + Pure ES Module JS + Rust WebAssembly (`luthesca-wasm`)** frontend. No Node.js, npm, or external database daemon is required at runtime.

```mermaid
flowchart TD
    subgraph Browser["Client Browser (Desktop & Mobile)"]
        HTML["Pure HTML5 Shell + M3 Expressive CSS Tokens"]
        JS["Pure ES Modules (Router, API, Gestures, SendBeacon)"]
        TextCache["TextCache (IndexedDB: Novel/Book Text & TOC Only)"]
        Worker["Web Worker: luthesca-wasm (WASM)"]
        Canvas["OffscreenCanvas / ImageBitmap Manga & PDF Renderer"]
        Reflow["Reflowable EPUB/Novel Paginator & Chapter Search"]
        ThemeWasm["Shared luthesca-theme HCT Dynamic Palette Engine"]
        HTML <--> JS
        JS <--> TextCache
        JS <--> Worker
        Worker --> Canvas
        Worker --> Reflow
        Worker --> ThemeWasm
    end

    subgraph Server["Linux Host: luthesca-server (axum + tokio)"]
        HTTP["Axum 0.8 HTTP + Static Assets + SSE /api/v1/events"]
        Auth["OpenSSL Auth: scrypt + HMAC-SHA256 Sessions + AES-256-GCM SecretKey"]
        Batch["FsyncBatcher (20s Timer / WAL Cap / SIGTERM Checkpoint)"]
        Search["Hybrid Search: nucleo (64 MiB cap) + SQLite FTS5"]
        Scan["Library Scanner: fd --print0 + SCHED_IDLE / IOPRIO_CLASS_IDLE"]
        Cover["Cover, MuPDF & Archive Cache + M3 HCT Quantizer"]

        HTTP --> Auth
        HTTP -->|Instant WAL Writes & Reads| LibDB
        Batch -->|Batched fsync: wal_checkpoint| LibDB
        Batch -->|Batched fsync: wal_checkpoint| MediaDB
        HTTP --> Search
        Scan --> Cover
    end

    subgraph Storage["Linux Filesystem & Hot In-Memory SQLite WAL"]
        Env["env.yaml (0600/0640)"]
        Key["key (32B hex, mode 0600)"]
        LibDB[("library.db (WAL, synchronous=NORMAL, mmap 256M)")]
        MediaDB[("media.db (WAL, synchronous=NORMAL, mmap 256M)")]
        Roots["Library Roots (Mangas / Novels / Books)"]
        FD["System fd binary (execve, close_range)"]

        Scan -->|spawns| FD
        FD -->|NUL paths| Scan
        Scan -->|SCHED_IDLE scan_write| LibDB
        Cover --> MediaDB
        Auth --> Key
        Server --> Env
        FD --> Roots
    end

    JS <-->|HTTPS / JSON / Binary / SSE| HTTP
```

---

### A.1.1 Linux-Only Target & OS-Level Performance Primitives

Luthesca explicitly targets Linux with **no Windows support**. Rather than treating Linux as a generic POSIX target, the server crate enforces it at compile time and exploits Linux-specific kernel mechanisms:

1. **Compile-Time Guard:**
   - `crates/luthesca-server/src/lib.rs` (and `main.rs`) opens with:
     ```rust
     #[cfg(not(target_os = "linux"))]
     compile_error!("Luthesca server supports Linux only.");
     ```
   - `crates/luthesca-theme` and `crates/luthesca-wasm` remain pure platform-agnostic Rust so they compile cleanly for both `x86_64-unknown-linux-gnu`/`aarch64-unknown-linux-gnu` and `wasm32-unknown-unknown`.

2. **glibc Allocator Tuning (`linux::tune_allocator` & `malloc_trim`):**
   - Ported verbatim from `references/musika/src/linux.rs:165-195` (`#[cfg(all(target_os = "linux", target_env = "gnu"))]`).
   - Invoked on the very first line of `main()` before spawning threads:
     - `mallopt(M_ARENA_MAX, 1)` — prevents multi-arena RSS fragmentation across `tokio` and `sqlx` threads.
     - `mallopt(M_TRIM_THRESHOLD, 128 * 1024)` — aggressively returns freed heap top pages.
     - `mallopt(M_MMAP_THRESHOLD, 512 * 1024)` — routes large one-shot allocations (EPUB HTML buffers, cover decode RGBA slabs, archive entry reads) directly through `mmap`/`munmap` so peak bursts immediately return physical pages to the kernel.
   - `libc::malloc_trim(0)` is invoked at deterministic burst boundaries: after a library scan finishes, after cover batch thumbnailing, and after large write-batch flushes.

3. **Background Thread & SQLite Worker Demotion (`SCHED_IDLE` + `IOPRIO_CLASS_IDLE`):**
   - Ported from `references/musika/src/linux.rs:116-151` and `db.rs:577-635`.
   - Before opening the dedicated `scan_write` SQLite pool, snapshot `/proc/self/task` TIDs, open the 1-connection pool, probe `/proc/self/task/<tid>/comm` for newly spawned threads matching `"sqlx-sqlite-wor"`, and apply:
     - `sched_setscheduler(tid, SCHED_IDLE, ...)` (CPU yields completely to web HTTP handlers and auth workers).
     - `syscall(SYS_ioprio_set, IOPRIO_WHO_PROCESS, tid, IOPRIO_CLASS_IDLE << 13)` (block I/O yields to interactive page/chapter reads).
   - The startup DB warmer, `fd` scanner metadata workers, and cover thumbnail workers also call `linux::demote_current()`.

4. **Zero-Copy Page-Cache Warming (`readahead(2)` + `posix_fadvise`):**
   - Ported from `references/musika/src/linux.rs:78-100` & `db.rs:158-201`.
   - At startup, a detached `SCHED_IDLE` OS thread opens `library.db`, `library.db-wal`, `media.db`, and `media.db-wal` and calls `libc::readahead(fd, 0, len)` + `libc::posix_fadvise(fd, 0, 0, POSIX_FADV_WILLNEED)`. The HTTP listener binds immediately without waiting; page warming completes asynchronously without copying bytes into userspace.

5. **Descriptor Hygiene (`close_range(2)`):**
   - Ported from `references/musika/src/linux.rs:254-260`.
   - Any subprocess spawn (`fd`, `djvulibre` `ddjvu`/`djvused`) installs an async-signal-safe `pre_exec` hook calling `libc::close_range(3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC)` so SQLite file descriptors, epoll fds, and key handles never leak into child processes.

6. **Optional `io_uring` Batched File Reader (`feature = "io-uring"`):**
   - Ported from `references/musika/src/io_uring_read.rs` (64-slot thread-local `IoUring`, `read_many` chunked submission, `EINTR` retry, short-read offset resubmission, buffer-leak safety on ring poison + automatic thread-local ring replacement).
   - Used for reading loose-image manga chapter directories and cover thumbnail batches without spawning one `tokio::fs` blocking task per file. Falls back transparently to standard `pread`/buffered reads if the kernel/container seccomp policy blocks `io_uring_setup` (`EPERM`/`ENOSYS`).

7. **Process Telemetry, Signals & Systemd Integration:**
   - `/proc/self/smaps_rollup` (`Rss:`, falling back to `/proc/self/status` `VmRSS:`) feeds `/api/v1/admin/diagnostics` memory telemetry (`linux::rss_kib()`).
   - `tokio::signal::unix`:
     - `SIGTERM` / `SIGINT`: triggers the ordered graceful flush & shutdown sequence (§A.1.4).
     - `SIGHUP`: logs diagnostics summary and triggers an incremental scan without dropping active HTTP connections.
   - Optional lightweight `sd_notify` socket write (`NOTIFY_SOCKET` Unix datagram: `READY=1`, `STATUS=...`, `STOPPING=1`) with zero external systemd crate dependency.

8. **Nix-First Packaging & Hardened NixOS Module:**
   - `flake.nix` is the primary build and runtime contract, following `references/ao3instance/flake.nix` (`cleanSourceWith` strict allowlist of `crates/`, `web/`, `migrations_library/`, `migrations_media/`, `Cargo.toml`, `Cargo.lock`, `flake.nix` so `references/` and local `env.yaml` never leak into `/nix/store`). Pins Rust, `wasm32-unknown-unknown`, `wasm-bindgen-cli`, `wasm-opt`, `fd`, `openssl`, `sqlite`, `mupdf` (`.pdf`/`.xps`/`.oxps`), `djvulibre` (`.djvu`/`.djv`), and `libunrar`.
   - `nix/module.nix` follows `references/ao3instance/nix/module.nix`: dedicated `luthesca` system user/group, `UMask=0077`, `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`, `NoNewPrivileges=true`, `ReadWritePaths=[dataDir cacheDir]`, `ReadOnlyPaths=libraryRoots`, `TimeoutStopSec=30` (guaranteeing sufficient time for final WAL checkpoint `TRUNCATE` on `systemctl stop` or host poweroff).

---

### A.1.2 Configuration via `env.yaml`

Configuration is resolved **once at startup** into an immutable `Arc<Config>` (matching `ao3instance`'s "single `Config` struct, `std::env` isolated to `config.rs`").

#### Discovery & Precedence Order
1. CLI flag: `--config /path/to/env.yaml`
2. Environment variable: `LUTHESCA_CONFIG`
3. User XDG path: `$XDG_CONFIG_HOME/luthesca/env.yaml` (fallback `~/.config/luthesca/env.yaml`)
4. System path: `/etc/luthesca/env.yaml`
5. Built-in safe defaults if no file is provided, with explicit `LUTHESCA_*` environment variable overrides for container/NixOS deployments (denylisting `LUTHESCA_KEY_FILE` from untrusted `.env` files per S5).

#### File Security Validation (S5 Parity)
Before parsing `env.yaml`, the loader executes `std::fs::symlink_metadata(path)`:
- Must be a regular file (`!is_symlink()` — symlinks are refused).
- Owned by `geteuid()` (or `root` when loaded from `/etc/luthesca/env.yaml` by a system service).
- Not group- or world-writable (`mode & 0o022 == 0`). If `env.yaml` contains future external credentials, require `0o600`/`0o640` and warn loudly otherwise.

#### Parsing Crate
Use **`serde_yaml_ng`** (the maintained community continuation of archived `serde_yaml`) with `#[serde(deny_unknown_fields)]` on strict sections (with a clear startup error pointing to the unknown key) so typos like `flush_intervel_secs: 20` fail fast on boot instead of silently running with unintended defaults.

#### Reference `env.yaml` Schema
```yaml
server:
  bind: "127.0.0.1"
  port: 8088
  base_url: "http://127.0.0.1:8088"
  trust_proxy: false          # Trust X-Forwarded-For / X-Forwarded-Proto only behind reverse proxy
  cookie_secure: "auto"       # "auto" (true when https/proxy-https), "true", or "false"
  max_upload_mib: 64
  shutdown_drain_secs: 15

storage:
  data_dir: "/var/lib/luthesca"
  cache_dir: "/var/cache/luthesca"
  key_file: "/var/lib/luthesca/key"          # 32-byte hex AES-256-GCM key, mode 0600
  covers_dir: "/var/cache/luthesca/covers"
  unpacked_archive_cache_mib: 512            # Hot LRU cache for solid .cb7/.cbr unpacked chapters
  pdf_tile_cache_mib: 256                    # Hot LRU cache for MuPDF-rendered page tiles
  thumbnail_max_edge: 320                    # Musika THUMB_EDGE parity
  cover_max_edge: 4096                       # Musika COVER_MAX_EDGE parity

database:
  library_db: "/var/lib/luthesca/library.db"
  media_db: "/var/lib/luthesca/media.db"
  read_pool_max: 4
  media_pool_max: 2
  cache_size_kib: 2048                       # PRAGMA cache_size = -2048
  mmap_size_mib: 256                         # PRAGMA mmap_size = 268435456
  journal_size_limit_mib: 16                 # PRAGMA journal_size_limit = 16777216
  busy_timeout_ms: 5000

write_batch:
  enabled: true
  fsync_interval_secs: 20                    # README requirement: batch fsync every 20s (0 = synchronous=FULL per commit)
  max_wal_mib: 16                            # Early checkpoint trigger if -wal exceeds 16 MiB
  checkpoint_on_shutdown: true               # Mandatory PRAGMA wal_checkpoint(TRUNCATE) on SIGTERM/SIGINT
  idle_skip_checkpoint: true                 # Skip disk wakeup when 0 writes occurred since last checkpoint

scanner:
  fd_bin: "fd"                               # System fd binary (or absolute Nix store path)
  parallel_workers: 4
  follow_symlinks: false                     # Prevent symlink traversal escapes
  min_scan_interval_secs: 60                 # Debounce manual/SIGHUP triggers
  empty_root_abort_guard: true               # Refuse bulk prune if root vanished / returned 0 files unexpectedly
  libraries:
    - id: "manga-main"
      name: "Manga Library"
      media_type: "manga"                    # "manga" | "novel" | "book"
      paths:
        - "/srv/library/manga"
    - id: "novels-main"
      name: "Light Novels & Web Fiction"
      media_type: "novel"
      paths:
        - "/srv/library/novels"
    - id: "books-main"
      name: "Books"
      media_type: "book"
      paths:
        - "/srv/library/books"

search:
  engine: "hybrid"                           # "hybrid" | "nucleo" | "fts"
  nucleo_budget_mib: 64                      # Musika ARC-SEARCH 64 MiB fuzzy index cap

security:
  scrypt_log_n: 15                           # N = 32,768 (CPU/memory hard via OpenSSL)
  scrypt_r: 8
  scrypt_p: 1
  max_concurrent_kdf: 4                      # Semaphore prevents login KDF CPU/RAM DoS
  session_ttl_days: 30
  login_rate_limit_per_min: 10

ui:
  default_theme: "dark"                      # "dark" | "light" | "auto"
  color_spec: "dms"                          # "dms" | "2025" | "2021" (Musika Spec)
  color_variant: "smart"                     # "smart" | "tonal_spot" | "vibrant" | "expressive" | "neutral"
  color_contrast: 0.4                        # Musika DEFAULT_CONTRAST
  dynamic_cover_color: true
  client_text_cache_mib: 50                  # IndexedDB cache for Novel/Book text & TOC only (never images)
```

---

### A.1.3 SQLite Storage Engine & Musika "Cheats"

#### Physical Database & Pool Topology
Following `references/musika/src/db.rs`, Luthesca splits storage across **two physical SQLite files** and **five logical `sqlx::SqlitePool` handles** to eliminate lock contention between reads, batched writes, background scans, and search:

| Pool | Physical DB | Connections | Idle Timeout | Durability | Thread Priority | Responsibility |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `library_read` | `library.db` | `min=1, max=4` | `60s` | `NORMAL` (WAL)* | Normal | HTTP read queries (catalog, progress reads, auth verification) |
| `library_write` | `library.db` | `min=1, max=1` | `None` | `NORMAL` (WAL)* | Normal | Serialized instant WAL writes (0 `fsync` per commit) + 20s `FsyncBatcher` checkpoints |
| `scan_write` | `library.db` + `media.db` | `min=1, max=1` | `None` | `NORMAL` (WAL)* | `SCHED_IDLE` + `IOPRIO_CLASS_IDLE` | Bulk library scan reconciliation so large scans never starve reader traffic |
| `search` | `library.db` | `min=0, max=1` (lazy) | `60s` | `NORMAL` | Normal | SQLite FTS5 queries isolated from writers and normal readers |
| `media` | `media.db` | `min=1, max=2` | `60s` | `NORMAL` | Normal | Covers, `color_seed`, `cover_color`, archive entry offsets, page dimensions |

*\*When `write_batch.fsync_interval_secs == 0` (or `write_batch.enabled == false`), `library_read`, `library_write`, and `scan_write` fall back to `synchronous = FULL` for per-commit `fsync`.*

> **Why single-writer pools (`max_connections = 1`)?** SQLite WAL allows unlimited concurrent readers alongside **one** writer. Keeping `library_write` at `max_connections = 1` serializes mutations in Rust's async pool queue before touching SQLite's write lock, eliminating `SQLITE_BUSY` between interactive requests. `scan_write` shares `library.db` with `busy_timeout = 5000ms` and commits in bounded micro-transactions (`<= 256` works per transaction) so interactive writes never stall behind a 10,000-file scan.

#### The Complete Musika SQLite "Cheat" Sheet
| Optimization / PRAGMA | Configured Value | Mechanism & Performance Effect | Musika Source |
| :--- | :--- | :--- | :--- |
| `journal_mode` | `WAL` | Concurrent readers never block writers; sequential WAL appends avoid random B-tree syncs on every write | `db.rs:695` |
| `synchronous` | `NORMAL` (batched `fsync` on checkpoint) | Zero `fsync()` on transaction commits (commits run in-RAM/page-cache in microseconds); `fsync` runs exclusively during `FsyncBatcher` checkpoints while WAL checksums guarantee zero B-tree corruption | `db.rs:80-92` |
| `wal_autocheckpoint` | `0` | Disables random 1000-page mid-request checkpoint stalls; `FsyncBatcher` owns all disk syncs every 20s / WAL cap / shutdown | — |
| `busy_timeout` | `5000 ms` | Kernel-level backoff if `scan_write` briefly overlaps `library_write` | `db.rs:696` |
| `foreign_keys` | `ON` | Enforces `ON DELETE CASCADE` integrity across `works -> chapters -> progress` | `db.rs:697` |
| `cache_size` | `-2048` (2 MiB / conn) | Bounds per-connection RSS (~16 MiB total ceiling across all pools) while relying on shared `mmap` | `db.rs:703-706` |
| `mmap_size` | `268435456` (256 MiB) | Maps SQLite pages directly into virtual address space; shared OS page cache across read/write connections with zero `read(2)` syscalls for hot pages | `db.rs:707` |
| `temp_store` | `MEMORY` | Keeps `ORDER BY`, `GROUP BY`, and FTS temporary B-trees in RAM | `db.rs:708` |
| `journal_size_limit` | `16777216` (16 MiB) | Caps `-wal` file size after checkpoint truncation | `db.rs:709` |
| `statement_cache_capacity` | `32` | Keeps prepared SQLite VM bytecode cached per connection | `db.rs:710` |
| `optimize_on_close` | `(true, 400)` | Runs bounded `PRAGMA optimize` automatically on graceful pool close | `db.rs:712` |
| `PRAGMA shrink_memory` | Post-scan / post-checkpoint | Reclaims SQLite lookaside and transient page-cache allocations back to glibc (`malloc_trim`) | `db.rs:717-721` |
| `INSERT_BATCH` / `IN_BATCH` | `32` rows / `500` binds | Multi-row `QueryBuilder::push_values` reduces parse/VM overhead without hitting SQLite's bind parameter limit | `cache.rs:32-35,109-137` |
| Keyset Pagination | `WHERE id > ?1 ORDER BY id LIMIT 500` | Replaces slow `OFFSET` scans during FTS rebuilds and large catalog exports | `search.rs:99-133` |
| Revision-Gated FTS Rebuild | `meta.library_rev == meta.search_rev` + count check | Skips FTS5 rebuild completely when a scan finds no catalog changes | `search.rs:104-110,166-172` |
| Streaming Diff Hashes | `HashMap<String, u64>` (`DefaultHasher`) | Holds compact 64-bit hashes instead of cloning full row structs when diffing old vs. scanned works | `library/sync.rs:58-139` |

#### Hybrid Search Architecture (`nucleo` + FTS5)
1. On catalog load/post-scan, `luthesca-server` builds an in-memory `nucleo` fuzzy catalog of `(work_id, title, author, series_title, sort_score)` **bounded to `search.nucleo_budget_mib` (64 MiB default)**, measured strictly by heap bytes of strings + entries.
2. Interactive `/` quick-search hits `nucleo` first (sub-millisecond typo-tolerant fuzzy ranking).
3. If `nucleo` hits the 64 MiB cap on massive libraries, or returns fewer results than `limit`, SQLite **FTS5 (`work_search`)** answers/backfills using `musika/src/search.rs` sanitized prefix tokenization (each whitespace token double-quoted + `*`, neutralizing FTS5 syntax injection while making `"re"` match `"Re:Zero"`).

#### Complete SQLite Schema (DDL)

##### `migrations_library/0001_init.sql` (`library.db`)
```sql
-- Accounts & Auth
CREATE TABLE IF NOT EXISTS accounts (
    id              TEXT PRIMARY KEY,              -- UUIDv7 / ULID
    username        TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name    TEXT NOT NULL,
    password_hash   TEXT NOT NULL,                 -- $osl-scrypt$ln=15,r=8,p=1$<salt_hex>$<dk_hex>
    role            TEXT NOT NULL DEFAULT 'user' CHECK (role IN ('admin', 'user')),
    is_active       INTEGER NOT NULL DEFAULT 1,
    prefs_json      TEXT NOT NULL DEFAULT '{}',    -- Theme, M3 spec/variant, reader typography defaults
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash      TEXT PRIMARY KEY,              -- HMAC-SHA256(SecretKey-derived pepper, raw_token)
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    csrf_secret_enc TEXT NOT NULL,                 -- AES-256-GCM (AAD: b"luthesca/session-csrf")
    user_agent      TEXT,
    created_at      INTEGER NOT NULL,
    last_seen_at    INTEGER NOT NULL,              -- Instant WAL commit (0 fsync; batched at checkpoint)
    expires_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_account ON sessions (account_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires ON sessions (expires_at);

-- Library Roots & Per-Account Access Control
CREATE TABLE IF NOT EXISTS library_roots (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    media_type      TEXT NOT NULL CHECK (media_type IN ('manga', 'novel', 'book')),
    paths_json      TEXT NOT NULL,                 -- JSON array of canonical Linux paths
    enabled         INTEGER NOT NULL DEFAULT 1,
    last_scan_at    INTEGER,
    last_scan_ms    INTEGER,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS account_library_access (
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    library_id      TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    can_read        INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (account_id, library_id)
);

-- Future C.1 Seam (unused in A.1/B.1; zero runtime coupling)
CREATE TABLE IF NOT EXISTS external_connectors (
    id              TEXT PRIMARY KEY,
    kind            TEXT NOT NULL,                 -- e.g. 'ao3instance'
    base_url        TEXT NOT NULL,
    auth_blob_enc   TEXT,                          -- AES-256-GCM (AAD: b"luthesca/ext-cred")
    enabled         INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

-- Catalog: Series, Works, Chapters, Tags
CREATE TABLE IF NOT EXISTS series (
    id              TEXT PRIMARY KEY,
    library_id      TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    title           TEXT NOT NULL,
    sort_title      TEXT NOT NULL,
    author          TEXT,
    summary         TEXT,
    cover_id        TEXT,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_series_lib_sort ON series (library_id, sort_title);

CREATE TABLE IF NOT EXISTS works (
    id                  TEXT PRIMARY KEY,
    library_id          TEXT NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    series_id           TEXT REFERENCES series(id) ON DELETE SET NULL,
    series_order        REAL,
    media_type          TEXT NOT NULL CHECK (media_type IN ('manga', 'novel', 'book')),
    format              TEXT NOT NULL CHECK (format IN (
                            'cbz', 'cbr', 'cb7', 'cbt', 'img_dir',
                            'pdf', 'xps', 'djvu',
                            'epub', 'epub_fxl', 'fb2', 'mobi', 'azw3',
                            'html', 'txt', 'md', 'docx', 'odt', 'rtf'
                        )),
    render_pipeline     TEXT NOT NULL CHECK (render_pipeline IN ('pages', 'text')),
    title               TEXT NOT NULL,
    sort_title          TEXT NOT NULL,
    author              TEXT,
    summary             TEXT,
    language            TEXT,
    fs_path             TEXT NOT NULL UNIQUE,      -- Canonical UTF-8 or lossy-display path; fs_path_b64 for raw non-UTF-8 Linux paths if needed
    fs_inode            INTEGER NOT NULL,
    fs_size             INTEGER NOT NULL,
    fs_mtime_ns         INTEGER NOT NULL,
    content_hash        TEXT,
    page_count          INTEGER NOT NULL DEFAULT 0,
    chapter_count       INTEGER NOT NULL DEFAULT 0,
    cover_id            TEXT,
    -- Reserved C.1 external source columns:
    source_kind         TEXT NOT NULL DEFAULT 'local' CHECK (source_kind IN ('local', 'ao3instance', 'external')),
    source_connector_id TEXT REFERENCES external_connectors(id) ON DELETE SET NULL,
    external_id         TEXT,
    added_at            INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_works_library_sort ON works (library_id, sort_title);
CREATE INDEX IF NOT EXISTS idx_works_series_order ON works (series_id, series_order);
CREATE INDEX IF NOT EXISTS idx_works_added_at ON works (added_at DESC);

CREATE TABLE IF NOT EXISTS chapters (
    id              TEXT PRIMARY KEY,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    idx             INTEGER NOT NULL,              -- 1-based display order
    title           TEXT NOT NULL,
    href            TEXT NOT NULL,                 -- Archive entry path / spine href / dir subpath
    page_count      INTEGER NOT NULL DEFAULT 0,    -- Manga pages or PDF page span
    word_count      INTEGER NOT NULL DEFAULT 0,    -- Novel/Book word count
    UNIQUE (work_id, idx)
);
CREATE INDEX IF NOT EXISTS idx_chapters_work_idx ON chapters (work_id, idx);

CREATE TABLE IF NOT EXISTS tags (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    kind            TEXT NOT NULL DEFAULT 'genre', -- 'genre' | 'fandom' | 'author' | 'character' | 'custom'
    name            TEXT NOT NULL,
    UNIQUE (kind, name)
);

CREATE TABLE IF NOT EXISTS work_tags (
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    tag_id          INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (work_id, tag_id)
);
CREATE INDEX IF NOT EXISTS idx_work_tags_tag ON work_tags (tag_id, work_id);

-- Multi-Account User State (Content-Anchored Progress compatible with ao3instance)
CREATE TABLE IF NOT EXISTS reading_progress (
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    page_idx        INTEGER NOT NULL DEFAULT 0,    -- Manga/PDF 0-based page index
    block_idx       INTEGER NOT NULL DEFAULT 0,    -- Novel/EPUB deterministic block anchor (ao3instance parity)
    char_offset     INTEGER NOT NULL DEFAULT 0,    -- Novel/EPUB intra-block offset
    pct             REAL NOT NULL DEFAULT 0.0,     -- 0.0..=1.0
    completed       INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL,              -- Millisecond epoch for LWW conflict resolution
    PRIMARY KEY (account_id, work_id)
);
CREATE INDEX IF NOT EXISTS idx_progress_account_updated ON reading_progress (account_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS bookmarks (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    page_idx        INTEGER NOT NULL DEFAULT 0,
    block_idx       INTEGER NOT NULL DEFAULT 0,
    char_offset     INTEGER NOT NULL DEFAULT 0,
    label           TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_bookmarks_account_work ON bookmarks (account_id, work_id);

CREATE TABLE IF NOT EXISTS collections (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    description     TEXT NOT NULL DEFAULT '',
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (account_id, name)
);

CREATE TABLE IF NOT EXISTS collection_items (
    collection_id   TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    position        INTEGER NOT NULL DEFAULT 0,
    added_at        INTEGER NOT NULL,
    PRIMARY KEY (collection_id, work_id)
);

CREATE TABLE IF NOT EXISTS read_history (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    work_id         TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    opened_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_history_account_time ON read_history (account_id, opened_at DESC);

-- Full-Text Search (Standalone FTS5 kept in sync via revision-gated rebuild)
CREATE VIRTUAL TABLE IF NOT EXISTS work_search USING fts5(
    work_id UNINDEXED,
    library_id UNINDEXED,
    media_type UNINDEXED,
    title,
    author,
    series_title,
    tags_text,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS meta (
    key             TEXT PRIMARY KEY,
    value           TEXT NOT NULL
);
```

##### `migrations_media/0001_init.sql` (`media.db`)
```sql
CREATE TABLE IF NOT EXISTS covers (
    id              TEXT PRIMARY KEY,              -- Content/source hash
    file_orig       TEXT,                          -- Capped <= 4096px blob relative filename
    file_thumb      TEXT NOT NULL,                 -- <= 320px WebP/JPEG thumbnail relative filename
    hash            TEXT NOT NULL,                 -- SHA-256/MD5 of cover bytes
    width           INTEGER NOT NULL,
    height          INTEGER NOT NULL,
    mime            TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL,
    fetched_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS color_seed (
    cover_hash      TEXT NOT NULL,
    mode            TEXT NOT NULL,                 -- 'dominant' | 'colorful'
    engine          TEXT NOT NULL,                 -- 'seed-v1'
    seed            INTEGER NOT NULL,              -- ARGB u32
    colorfulness    REAL NOT NULL,
    used            INTEGER NOT NULL,
    PRIMARY KEY (cover_hash, mode, engine)
);

CREATE TABLE IF NOT EXISTS cover_color (
    cover_id        TEXT PRIMARY KEY,
    cover_hash      TEXT NOT NULL,
    scheme          TEXT NOT NULL,
    seed            INTEGER NOT NULL,
    colorfulness    REAL NOT NULL,
    dark_json       TEXT NOT NULL,                 -- 32 M3 roles (#rrggbb)
    light_json      TEXT NOT NULL,                 -- 32 M3 roles (#rrggbb)
    generator       TEXT NOT NULL,                 -- luthesca-colors/<spec>/<variant>/<mode>/<contrast>/<sat>
    role_hash       TEXT NOT NULL,
    generated_at    INTEGER NOT NULL
);

-- Pre-indexed page lists & dimensions for fast manga/PDF random page access
CREATE TABLE IF NOT EXISTS archive_entries (
    work_id         TEXT NOT NULL,
    page_idx        INTEGER NOT NULL,
    chapter_idx     INTEGER NOT NULL DEFAULT 1,
    entry_name      TEXT NOT NULL,
    width           INTEGER,
    height          INTEGER,
    byte_size       INTEGER,
    PRIMARY KEY (work_id, page_idx)
);

CREATE TABLE IF NOT EXISTS media_meta (
    key             TEXT PRIMARY KEY,
    value           TEXT NOT NULL
);
```

---

### A.1.4 Batched `fsync` Durability Engine & Graceful Shutdown

Per `README.md` and finalized design decision #3, **all SQLite actions run directly against SQLite and reflect instantly** in memory/WAL across every connection, while **only the physical `fsync()` barrier is batched every 20 seconds** (`write_batch.fsync_interval_secs`) and on graceful poweroff/shutdown.

```mermaid
sequenceDiagram
    participant Client as Browser / WASM Reader
    participant HTTP as Axum Handler
    participant Write as library_write (1-conn WAL)
    participant Read as library_read (4-conn mmap)
    participant Batcher as FsyncBatcher (20s / WAL Cap / SIGTERM)
    participant Disk as NVMe / Disk Hardware

    Client->>HTTP: Any mutation (Progress, Bookmark, Collection, Prefs, Auth)
    HTTP->>Write: BEGIN IMMEDIATE ... COMMIT (synchronous=NORMAL)
    Note over Write: Appends to OS page-cache -wal (~20-50 µs, ZERO fsync)<br/>Increments AtomicU64 write_epoch
    Write-->>HTTP: Committed
    HTTP-->>Client: 200 OK (persisted in WAL)

    Client->>Read: Immediate subsequent GET (same or another tab)
    Read->>Read: Reads hot mmap + -wal index
    Read-->>Client: Reflects committed state instantly (no overlay needed)

    alt Every 20s (when write_epoch changed) OR WAL >= 16 MiB
        Batcher->>Write: PRAGMA wal_checkpoint(PASSIVE)
        Note over Batcher,Disk: Escalates to RESTART if WAL exceeds max_wal_mib
        Write->>Disk: Batched fsync(-wal) + copy frames + fsync(.db)
    end

    alt Graceful Poweroff (SIGTERM / SIGINT)
        Batcher->>Write: PRAGMA wal_checkpoint(TRUNCATE)
        Write->>Disk: Full fsync + truncate -wal to 0 bytes
    end
```

#### Why `WAL` + `synchronous=NORMAL` + `wal_autocheckpoint=0` + `mmap` Works Cleanly
1. **All SQLite actions reflect instantaneously:** Every write (`accounts`, `sessions`, `reading_progress`, `bookmarks`, `collections`, `read_history`, `prefs_json`, `scan_write`) executes normal ACID SQLite transactions with real foreign keys and unique constraints. Every concurrent reader (`library_read`) sees the new row immediately via the shared WAL-index (`-shm`) and `mmap` page cache—there is no duplicate in-memory shadow state or overlay merge logic to drift.
2. **Database runs hot in memory:** Startup `readahead(2)` + `posix_fadvise(WILLNEED)` pre-faults `library.db` and `media.db` into the Linux kernel page cache, `mmap_size = 256 MiB` avoids `read(2)` copies, `temp_store = MEMORY` keeps sorts in RAM, and `synchronous = NORMAL` skips `fsync()` on every `COMMIT`, reducing write latency from milliseconds to tens of microseconds.
3. **Idle-aware `FsyncBatcher`:**
   ```rust
   pub struct FsyncBatcher {
       write_epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
       last_synced_epoch: std::sync::atomic::AtomicU64,
       notify: tokio::sync::Notify,
       metrics: CheckpointMetrics,
   }
   ```
   - Every successful write transaction increments `write_epoch`.
   - Every `fsync_interval_secs` (default `20s`), `FsyncBatcher` compares `write_epoch` against `last_synced_epoch`. When `idle_skip_checkpoint: true` and no writes happened, **it skips touching the disk completely** (allowing NAS/laptop drives to sleep).
   - When writes occurred, it runs `PRAGMA wal_checkpoint(PASSIVE)` (which flushes WAL frames and performs the batched `fsync` without blocking readers).
4. **WAL High-Water Guard (Preventing Unbounded `-wal` Growth):**
   - Because `wal_autocheckpoint = 0` disables SQLite's automatic 1000-page checkpoint, a long-running reader could otherwise hold back `PASSIVE` checkpoints.
   - `FsyncBatcher` inspects `(busy, log_frames, checkpointed_frames)` returned by `PRAGMA wal_checkpoint(PASSIVE)` and tracks `-wal` file size. If `-wal` exceeds `write_batch.max_wal_mib` (default `16 MiB`), `FsyncBatcher` immediately escalates to `PRAGMA wal_checkpoint(RESTART)` to reclaim the WAL cleanly.
5. **Client Chatty-Scroll Debouncing:** While the backend commits every request instantly with zero `fsync`, the novel/manga client still debounces continuous scroll events (e.g., every ~1.5s + discrete page turns + immediate `visibilitychange`/`pagehide` `navigator.sendBeacon`) purely to avoid unnecessary HTTP traffic.

#### Graceful Shutdown & Poweroff Lifecycle
When `SIGTERM` (systemd stop / host poweroff) or `SIGINT` (Ctrl-C) arrives:
1. Notify systemd (`sd_notify("STOPPING=1")`) and broadcast `ShutdownNotice` to SSE clients.
2. Stop accepting new HTTP connections; drain in-flight HTTP requests (including final `navigator.sendBeacon` progress beacons from open tabs) up to `server.shutdown_drain_secs` (15s).
3. Cancel any active background `fd` scan (`CancellationToken`) so `scan_write` finishes or rolls back its current micro-transaction cleanly.
4. Execute `PRAGMA wal_checkpoint(TRUNCATE)` on both `library.db` and `media.db` (`checkpoint_on_shutdown: true`), issuing the final batched `fsync` and resetting both `-wal` files to `0` bytes.
5. Run `PRAGMA optimize` and close all `SqlitePool` instances in order (`search`, `media`, `scan_write`, `library_read`, `library_write`) (S7).
6. Log checkpoint metrics (`wal_frames_flushed`, `elapsed_ms`) and exit `0`.

#### Crash & Power-Loss Behavior Matrix
| Event | Data Integrity / B-Tree Safety | Data Loss Window |
| :--- | :--- | :--- |
| **Graceful Shutdown / Poweroff (`SIGTERM`/`SIGINT`)** | 100% consistent (`-wal` truncated to 0 B) | **0 data loss** |
| **Process Crash / OOM / `SIGKILL`** | 100% consistent (OS page cache retains `-wal`) | **0 data loss** (recovered automatically on next open) |
| **Sudden AC Power Cut (no UPS)** | 100% consistent (SQLite WAL checksums prevent corruption) | Up to `fsync_interval_secs` (**20s**) of uncheckpointed writes roll back cleanly (`0s` if `fsync_interval_secs: 0` sets `synchronous = FULL`) |

---

### A.1.5 Security Architecture (OpenSSL + Salt + Musika/AO3Instance Patterns)

#### Inherited Security Standards (S1–S10)
Luthesca enforces `ao3instance`'s S1–S10 standards adapted from `musika`:
- **S1–S4 (Key & AEAD):** 32-byte CSPRNG key in `key_file` (`0600`, hex-encoded, created atomically with `O_CREAT | O_EXCL` via `create_new(true)` + `sync_all`), parent directory verified (`symlink_metadata`, real dir, owned by `euid`, mode `& 0o022 == 0`, never silently chmodded), loaded once into memory, zeroized on drop via `std::ptr::write_volatile` + `SeqCst` compiler fence.
- **S5 (Safe Config):** `env.yaml` validated for ownership, non-symlink, and permissions; security keys (`key_file`) denylisted from untrusted `.env` files.
- **S6 (Browser Boundary):** Local HTTP sessions use `HttpOnly; SameSite=Lax; Secure` cookies + `Origin`/`Sec-Fetch-Site` + CSRF tokens on state-changing requests.
- **S7–S8 (Lifecycle & Deletion):** Pools closed before deleting DBs; wipes use strict compile-time allowlists, never `rm -rf`.
- **S9–S10 (Lint & Hygiene):** `unwrap_used = "deny"`, `undocumented_unsafe_blocks = "deny"`, `allow_attributes_without_reason = "deny"`, `SecretString` redaction (`Debug`/`Display` emit `[redacted]`).

#### Password Hashing: OpenSSL `scrypt` with Per-User CSPRNG Salt
To satisfy `README.md` (*"OpenSSL with SALT, Luthesca follows a similar security pattern of MUSIKA"*) with strong offline brute-force resistance while staying 100% inside the OpenSSL dependency already linked by `musika` and `ao3instance`:

1. **Salt Generation:** Per-account 16-byte random salt via `openssl::rand::rand_bytes(&mut salt)`.
2. **KDF Algorithm:** `openssl::pkcs5::scrypt(password.as_bytes(), &salt, N=32768 (2^15), r=8, p=1, maxmem=64 MiB, &mut dk[..32])`.
   - *Why `scrypt` over `pbkdf2_hmac`?* Both are available in `openssl::pkcs5`, and `pbkdf2_hmac(SHA-256/512)` is a fine fallback if ever constrained, **but `scrypt` is memory-hard (~32 MiB per hash)**, resisting GPU/ASIC password cracking far better than PBKDF2 with zero extra crate dependencies.
3. **Encoded Storage Format:** Versioned self-describing string:
   ```text
   $osl-scrypt$ln=15,r=8,p=1$<32-char-hex-salt>$<64-char-hex-dk>
   ```
4. **Verification & Anti-DoS Guarantees:**
   - Executed inside `tokio::task::spawn_blocking` gated by a `tokio::sync::Semaphore::new(cfg.security.max_concurrent_kdf)` (default `4`, max ~128–256 MiB total KDF RAM under burst attack).
   - Constant-time comparison via `openssl::memcmp::eq(&computed_dk, &stored_dk)`.
   - Unknown usernames still execute one dummy `scrypt` verification against a precomputed dummy hash to prevent user-enumeration timing side channels.
   - Sliding-window per-IP and per-username login rate limiter (`login_rate_limit_per_min`).

#### At-Rest Secret Encryption (`SecretKey` + AAD Purpose Binding)
Ported from `references/ao3instance/src/crypto.rs`:
- Format: `hex(nonce_12B || tag_16B || ciphertext)` via `Cipher::aes_256_gcm()`.
- Mandatory purpose AAD constants (preventing cross-context ciphertext substitution):
  - `AAD_SESSION_CSRF = b"luthesca/session-csrf"`
  - `AAD_EXT_CRED = b"luthesca/ext-cred"` (reserved for C.1 `ao3instance` tokens)
- Session cookie tokens are 256-bit `rand_bytes`, encoded as URL-safe base64/hex to the browser, and stored in SQLite **only as `HMAC-SHA256(pepper, token)`** (where `pepper` is derived once at startup via `HMAC-SHA256(SecretKey, b"luthesca/session-pepper")`). Even a leaked `library.db` without `key` cannot forge active sessions.

#### Threat Model (T1–T8)
| ID | Threat | Attack Vector | Mitigation Control |
| :--- | :--- | :--- | :--- |
| **T1** | XSS via EPUB / HTML / MD / SVG | Malicious script, `onload`, `javascript:` URLs in book/novel files | Server-side strict `ammonia` HTML sanitization before serving chapters + strict `Content-Security-Policy` (`script-src 'self' 'wasm-unsafe-eval'`, `object-src 'none'`, `frame-ancestors 'self'`) |
| **T2** | Zip-Slip & Decompression Bomb | `../../etc/passwd` entries or 10 KB → 10 GB `.cbz`/`.epub` zip bomb | Canonicalize/reject any archive path with `..`, leading `/`, or NUL; cap uncompressed entry read (`<= 64 MiB` image, `<= 16 MiB` XHTML) and total compression ratio |
| **T3** | Symlink Escape during `fd` Scan | Symlink inside library root pointing to `/etc/shadow` | `fd` runs without `--follow` (`follow_symlinks: false`); scanner verifies `fs::canonicalize(&path)?.starts_with(&canonical_root)` before opening |
| **T4** | Image Decoder OOM Bomb | 20000×20000 JPEG/PNG cover or manga page | Probe dimensions with `ImageReader::into_dimensions()` before pixel allocation; reject covers `> 8192 px` (`MAX_SOURCE_EDGE` from `musika/src/colors/seed.rs:46`) |
| **T5** | Cross-Account Data Leak | User A fetches User B's bookmark, progress, or unpermitted library | Every query binds `auth.account_id` + checks `account_library_access` (`role == 'admin'` or explicit grant) |
| **T6** | CSRF / Cross-Origin Write | Malicious site posts to `/api/v1/progress` or `/api/v1/admin/*` | `SameSite=Lax` + `Origin`/`Sec-Fetch-Site` check (`ao3instance/src/server/mod.rs:460-496`) + `X-Luthesca-CSRF` header verified against encrypted session CSRF secret |
| **T7** | Secret Leakage in Logs / Errors | Key, password, or session token printed in tracing or HTTP error JSON | `SecretString` type; typed API errors never include upstream payloads or raw secrets; unit test asserts no secret fields serialize |
| **T8** | KDF CPU/Memory Exhaustion | Flood of `POST /api/v1/auth/login` requests | Per-IP rate limiter + `max_concurrent_kdf = 4` semaphore bounding scrypt RAM |

---

### A.1.6 Library Scanner (`fd` Pipeline)

Per `README.md`, Luthesca uses **`fd`** for high-speed filesystem discovery.

#### Exact `fd` Invocation & Safety
- **Never invoke via shell** (`sh -c`). Always spawn `Command::new(&cfg.scanner.fd_bin)` directly with explicit `args`:
  ```text
  fd --print0 --type f --hidden=false \
     -e cbz -e zip -e cbr -e rar -e cb7 -e 7z -e cbt -e tar \
     -e pdf -e xps -e oxps -e djvu -e djv \
     -e epub -e fb2 -e mobi -e azw -e azw3 -e kf8 -e html -e htm -e xhtml -e txt -e md -e markdown -e docx -e odt -e rtf \
     -e jpg -e jpeg -e png -e webp -e avif -e gif -e jxl -e bmp -e tif -e tiff \
     . <canonical_library_root_1> [<canonical_library_root_2> ...]
  ```
- `pre_exec` calls `linux::close_inherited_fds()` and `linux::demote_current()` (`SCHED_IDLE` + `IOPRIO_CLASS_IDLE`).
- Stdout is read incrementally using `tokio::io::AsyncBufReadExt::read_until(b'\0', &mut buf)` (or synchronous `BufReader` in a blocking worker) converting bytes via `OsStr::from_bytes` so filenames with spaces, quotes, newlines, or non-ASCII characters never break parsing.
- **Archive & Compound Format Classification:** Generic archive extensions (`.zip`, `.rar`, `.7z`, `.tar`) are inspected by magic/entries before indexing: if they contain `.fb2` (e.g., `.fb2.zip`), they index as `fb2`; if they contain `>= 1` sequential raster images (plus optional `ComicInfo.xml`), they index as comic archives (`cbz`/`cbr`/`cb7`/`cbt`); non-media archives are skipped cleanly without polluting the catalog.

#### Unified Format Support Matrix (`FormatAdapter` → Two Pipelines)
Every supported format is parsed by a pluggable `FormatAdapter` into one of two uniform internal pipelines—**Fixed-Page Canvas (`render_pipeline = 'pages'`)** or **Reflowable Text (`render_pipeline = 'text'`)**—so the HTTP media routes and WASM client support maximum formats with zero per-format UI duplication:

| Pipeline | Formats | Domain | Backend Engine / Crate | Extraction, Grouping & Performance Strategy |
| :--- | :--- | :--- | :--- | :--- |
| **`pages`** | `.cbz`, `.zip` | Manga / Comic | Pure-Rust `zip` | O(1) archive entry offsets indexed in `media.db:archive_entries`; natural numeric sort (`Ch. 2` < `Ch. 10`); `ComicInfo.xml` metadata |
| **`pages`** | `.cbr`, `.rar` | Manga / Comic | Nix `libunrar` (in-process) | Solid archives unpack once on open into 512 MiB LRU hot-cache (`cache_dir/unpacked/<work_id>/`); pages 2..N serve in `< 2 ms` via `io_uring`/page-cache |
| **`pages`** | `.cb7`, `.7z` | Manga / Comic | Pure-Rust `sevenz-rust2` | Shares the 512 MiB LRU hot-unpack cache for instant solid-archive page flips |
| **`pages`** | `.cbt`, `.tar` | Manga / Comic | Pure-Rust `tar` | Sequential entry scan indexed into `archive_entries` / hot-unpack cache |
| **`pages`** | `img_dir` (`jpg`, `jpeg`, `png`, `webp`, `avif`, `gif`, `jxl`, `bmp`, `tif`/`tiff`) | Manga / Artbook | Native image pass-through + `image` / `jxl` decode | Parent directory with `>= 2` sequential images becomes a chapter/work (`cover.*` excluded from pages). Server auto-transcodes `jxl`/`bmp`/`tiff` to WebP if browser `Accept` lacks native support |
| **`pages`** | `.pdf`, `.xps`, `.oxps` | Book / Manga | In-process **MuPDF** (`pkgs.mupdf` + `mupdf` crate) | Open-document LRU + 256 MiB tile cache; Fitz renders pages in ~5–15 ms (2–5× faster than Poppler) and extracts outline TOC + text boxes in one pass |
| **`pages`** | `.djvu`, `.djv` | Book / Scan | Nix `djvulibre` (`ddjvu` / `djvused`) | Invoked safely via `close_range` + `SCHED_IDLE`, rasterizing pages into the shared 256 MiB tile cache |
| **`pages`** | `.epub` (Fixed-Layout `epub_fxl`) | Manga / Illustrated | `zip` + `quick-xml` | Detected via `rendition:layout="pre-paginated"` in OPF; extracts spine page images/SVGs directly into the Fixed-Page Canvas pipeline |
| **`text`** | `.epub` (EPUB 2 & 3 Reflowable) | Novel / Book | `zip` + `quick-xml` + `ammonia` | `META-INF/container.xml` → `.opf` Dublin Core + spine + NCX/Nav TOC → strictly sanitized chapter HTML |
| **`text`** | `.fb2`, `.fb2.zip` | Novel / Book | `quick-xml` + `ammonia` | FictionBook 2 parser extracting `<title-info>`, embedded `<binary>` cover art, `<section>` chapters, and footnotes |
| **`text`** | `.mobi`, `.azw`, `.azw3`, `.kf8` | Novel / Book | Pure-Rust `mobi` / KF8 extractor + `ammonia` | Unpacks PalmDB / KF8 HTML streams, EXTH metadata, and embedded covers into sanitized chapter HTML |
| **`text`** | `.html`, `.htm`, `.xhtml` | Novel / Webfic | `scraper` + `ammonia` | Extracts `<title>`, author meta, and `<h1>`–`<h3>` heading TOC; sanitizes inline prose cleanly |
| **`text`** | `.txt` | Novel | `chardetng` + `encoding_rs` | Auto-detects UTF-8/UTF-16/Shift-JIS/GBK; splits chapters via heading heuristics (`Chapter \d+`, `Prologue`, `第.+章`) into semantic `<p>` blocks |
| **`text`** | `.md`, `.markdown` | Novel / Notes | `pulldown-cmark` + `ammonia` | Renders CommonMark + headings into sanitized chapter HTML |
| **`text`** | `.docx`, `.odt` | Book / Drafts | `zip` + `quick-xml` + `ammonia` | Streams `word/document.xml` (DOCX) or `content.xml` (ODT) paragraphs, headings, emphasis, and embedded cover into clean sanitized HTML |
| **`text`** | `.rtf` | Book / Drafts | Pure-Rust RTF parser + `ammonia` | Strips control words safely into semantic paragraphs/headings and sanitizes output |

```rust
#[async_trait::async_trait]
pub trait FormatAdapter: Send + Sync {
    fn format_id(&self) -> &'static str;
    fn pipeline(&self) -> RenderPipeline; // Pages | Text
    async fn inspect(&self, path: &Path) -> Result<InspectedWork>;
    async fn read_page(&self, work: &WorkRecord, page_idx: u32, accept: &AcceptCaps) -> Result<PagePayload>;
    async fn read_chapter(&self, work: &WorkRecord, chapter_idx: u32) -> Result<SanitizedChapter>;
}
```

#### 4-Stage Incremental Pipeline
1. **Stage 1 — `fd --print0` Discovery & Empty-Root Guard:**
   - Verify every configured `library_root` exists and is a readable directory before scanning.
   - If a previously populated root (`existing_count > 0`) returns `0` entries (e.g., unmounted NFS/SMB share or external drive), and `empty_root_abort_guard: true`, **abort pruning** and surface a warning banner in Admin + SSE rather than wiping the user's catalog and reading progress!
2. **Stage 2 — Fast-Stat Gate (`inode`, `size`, `mtime_ns`):**
   - Query `(fs_path, fs_inode, fs_size, fs_mtime_ns)` from `library.db` into a compact lookup map.
   - If `(inode, size, mtime_ns)` matches verbatim, skip opening/decompressing the file completely (100,000 files re-scan in milliseconds).
3. **Stage 3 — Bounded Parallel Extraction & Cover/Palette Pipeline:**
   - Changed/new files enter a bounded `tokio` worker pool (`scanner.parallel_workers`, `SCHED_IDLE`).
   - Extracts cover image (first page of CBZ/loose dir, OPF `cover-image` of EPUB, page 1 of PDF), enforces `8192 px` pre-decode limit, caps stored original at `4096 px`, generates `320 px` WebP/JPEG thumbnail atomically (`write_atomic` tmp + rename from `musika/src/cache.rs:40-55`), and computes the Material 3 `Seed` + `CoverScheme` (`dark_json` + `light_json`) using `luthesca-theme`.
   - Uses `musika/src/covers.rs` RAII `Claim` sets so concurrent requests never decode or thumbnail the same cover twice.
4. **Stage 4 — Batched Commit, Safe Prune & Search Refresh:**
   - Commits changes via `scan_write` in micro-transactions of `<= 256` works (`INSERT_BATCH = 32` per statement).
   - Removes missing works only after verifying the root was healthy.
   - Increments `meta.library_rev`, triggers revision-gated FTS5 rebuild (`work_search`) + `nucleo` catalog swap, runs `PRAGMA shrink_memory` + `linux::malloc_trim()`, and emits completion over SSE (`/api/v1/events`).

---

### A.1.7 Client Rendering Architecture (WebAssembly + Pure JS & HTML)

Per `README.md`: *"This shall also be _fast_ in web-ui, by utilizing WebAssembly to render in Client, pure JS and HTML."*

#### Zero-Bundler Build & Delivery
- **No Node.js, npm, Vite, or Webpack.**
- `crates/luthesca-wasm` compiles via `cargo build --target wasm32-unknown-unknown --release` + `wasm-bindgen --target web --no-typescript` + `wasm-opt -Oz` (all pinned in `flake.nix`).
- `web/` contains static pure HTML, CSS, and ES2022+ JavaScript modules, embedded directly into `luthesca-server` (`include_bytes!` or `rust-embed` with compile-time manifest hashing) so the server runs as a single self-contained executable with `ETag`, `Cache-Control: immutable` on content-hashed assets, and `zstd`/`gzip` compression.

#### Strict Division of Responsibilities

| Layer | Technology | Exact Responsibilities |
| :--- | :--- | :--- |
| **Document & Visual Shell** | Pure HTML5 + CSS3 | Semantic landmarks (`<nav>`, `<main>`, `<aside>`), native `<dialog>` & `popover="auto"` M3 menus, responsive Grid/Flexbox breakpoints, Material 3 Expressive CSS custom properties & animations |
| **Orchestration & Text Cache** | Pure ES Module JS (`web/js/*.js`) | `History` API SPA router, `fetch` + `EventSource` (SSE) client, Pointer/Touch/Keyboard (`j/k/h/l`, pinch-zoom) event capture, DOM slot patching, **IndexedDB Text-Only Cache (`text_cache.js`)**, debounced progress sync + `navigator.sendBeacon` flush |
| **Compute & Canvas Core** | Rust WASM (`luthesca-wasm`) + Web Worker | High-FPS Manga/PDF Canvas rendering & bitmap cache orchestration, deterministic Novel/EPUB block pagination & chapter search, virtualized library window calculation, live Material 3 HCT palette generation & `PaletteMotion` interpolation |

#### Core WASM Subsystems
1. **Manga & PDF Canvas Engine (`reader_manga`):**
   - Runs inside a dedicated **Web Worker** (`OffscreenCanvas` where supported, falling back cleanly to `ImageBitmap` transfer to main-thread `<canvas>`).
   - **Predictive Ring Prefetcher:** WASM state machine maintains a sliding fetch/decode priority queue `[p-1, p+1, p+2, p+3, p+4]` (plus previous-page safety buffer) conditioned on reading direction (LTR, RTL, Vertical Webtoon).
   - **Strict Memory Ceiling (`< 150 MiB` decoded bitmaps):** Tracks decoded `(width * height * 4)` bytes in WASM; explicitly calls `bitmap.close()` on LRU pages outside the active window so mobile Safari/Chrome tabs never OOM on 300-page volumes.
   - **Double-Page Spread Pairing:** Inspects natural aspect ratios (`width > height * 1.15` → auto single spread); handles cover-page offset toggle and RTL/LTR ordering cleanly in WASM.
   - **Optional WASM Pixel Filters:** Zero-copy SIMD/linear-memory border auto-crop detection (whitespace trimming on manga scans) and e-ink/warm-night LUT color grading.
   - **60/120fps Pan & Pinch-Zoom:** `requestAnimationFrame` render loop driven by WASM spring physics (`zoom`, `pan_x`, `pan_y`, `velocity`).
2. **Novel & Book Reflowable Engine (`reader_novel`):**
   - Parses sanitized chapter HTML into an indexed AST / block vector inside WASM, emitting deterministic `(chapter_idx, block_idx, char_offset)` anchors identical to `ao3instance`'s progress model.
   - Supports **Continuous Scroll** and **Paginated Column Flip** (computing clean line/block page breaks without `getBoundingClientRect()` DOM thrashing per scroll tick).
   - Sub-millisecond in-chapter `/` search with highlighted match spans and `[i/N]` jump navigation (mirroring Musika's `/` line search).
3. **PDF Hybrid Rendering Strategy:**
   - Shipping a full C++/WASM PDF engine (`pdfium` / `mupdf.wasm`) bloats client download size by 3–10 MiB and drains mobile batteries.
   - Instead, `luthesca-server` rasterizes requested PDF pages on demand at client DPR (cached briefly in `media.db`/cache dir as WebP/PNG tiles) + extracts lightweight text-box coordinates as JSON so the **client uses the exact same tiny WASM Canvas + selectable text-overlay engine**, keeping the entire `luthesca_wasm_bg.wasm` bundle **under 350 KiB gzipped**.
4. **WASM Material 3 Dynamic Color Engine (`luthesca-theme`):**
   - Compiles `luthesca-theme` directly to WASM so users tweaking `contrast`, `saturation`, `variant`, or `spec` (`dms` / `2025` / `2021`) in Settings see real-time 60fps updates to all 32 `--md-sys-color-*` CSS variables with zero server round-trips, plus smooth `PaletteMotion` crossfades when browsing between works.
5. **Virtualized Library Layout Calculator:**
   - Given `(total_items, viewport_width, viewport_height, scroll_top)` and responsive M3 card sizing, WASM outputs the exact slice `[start_idx..end_idx]` and `(x, y)` grid coordinates so JS mounts only **~30–50 DOM nodes** even for 25,000+ works.

#### Client Text-Only Cache (`web/js/text_cache.js` via IndexedDB)
Per finalized decision #4, Luthesca implements a lightweight **text-only client cache** in IndexedDB (no heavyweight Service Worker intercepting binary image blobs):
- **Strictly Text & Metadata Only:** Automatically caches sanitized chapter HTML/text (`/api/v1/works/{id}/chapters/{idx}`), chapter TOC/outline JSON, and work metadata for **all `render_pipeline = 'text'` formats** (`.epub`, `.fb2`, `.mobi`/`.azw3`, `.html`, `.txt`, `.md`, `.docx`, `.odt`, `.rtf`), keyed by `(account_id, work_id, chapter_idx)` with `ETag` (`If-None-Match`) revalidation.
- **Images Explicitly Excluded:** Manga pages (`/pages/{idx}` across `.cbz`/`.cbr`/`.cb7`/`.cbt`/`img_dir`/`epub_fxl`), `.pdf`/`.xps`/`.djvu` raster tiles, and full-size covers are **never persisted to IndexedDB**, avoiding mobile quota bloat; image-based `render_pipeline = 'pages'` formats run strictly in the transient in-memory WASM `ImageBitmap` ring buffer.
- **Predictive Chapter Prefetch & Offline Reading:** Opening chapter `N` automatically prefetches `[N+1, N+2]` text payloads (typically 15–60 KB each) in the background for instant zero-latency chapter turns and smooth offline reading on commutes.
- **Bounded LRU & Offline Progress Queue:** Enforces `ui.client_text_cache_mib` (`50 MiB` default) with automatic LRU eviction and a one-click **"Clear Text Cache"** button in Settings. Reading progress updates made while offline queue in IndexedDB and replay via `PUT /api/v1/progress/{work_id}` on reconnect.

---

### A.1.8 Future C.1 Seam (`ao3instance` & External Connectors)

**Not implemented in A.1/B.1** — zero network client code or `ao3instance` runtime coupling ships in v1. Only non-breaking seams are kept open:
1. **Schema Seams:** `works.source_kind` (`'local' | 'ao3instance' | 'external'`), `works.source_connector_id`, `works.external_id`, and `external_connectors` (`auth_blob_enc` encrypted with `AAD = b"luthesca/ext-cred"`).
2. **Progress Anchor Parity:** `reading_progress` (`chapter_idx`, `block_idx`, `char_offset`, `pct`) matches `references/ao3instance/migrations/0001_init.sql:31-40` field-for-field so syncing/importing works from `ao3instance` maps directly without conversion loss.
3. **Rust Trait Seam:**
   ```rust
   #[async_trait::async_trait]
   pub trait ContentProvider: Send + Sync {
       fn kind(&self) -> &'static str;
       async fn fetch_cover(&self, external_id: &str) -> Result<Option<CoverBytes>>;
       async fn fetch_chapter_html(&self, external_id: &str, chapter_idx: u32) -> Result<String>;
       async fn fetch_page_bytes(&self, external_id: &str, page_idx: u32) -> Result<Vec<u8>>;
   }
   ```
   A.1 registers only `LocalFilesystemProvider`; C.1 later plugs in `Ao3InstanceProvider`.

---

## B.1 Design System & UX Architecture (Material You 3 / M3 Expressive)

Guided directly by [Material Design 3 (`https://m3.material.io/`)](https://m3.material.io/) and `musika`'s soothing Material You 3 color engineering (`references/musika/src/colors/scheme.rs` & `references/musika/src/ui/palette.rs`).

### B.1.1 Visual Language & Color System

#### Soothing Default Palettes (Resting Dark & Resting Light)
Default Resting Dark matches Musika's proven eye-friendly plum-charcoal canvas (`references/musika/src/ui/palette.rs:49-85`), paired with a warm paper Resting Light theme so neither mode suffers harsh `#000000`/`#FFFFFF` glare:

| M3 Color Role | CSS Token | Resting Dark (Default) | Resting Light (Warm Paper) | Usage |
| :--- | :--- | :--- | :--- | :--- |
| `background` | `--md-sys-color-background` | `#141218` | `#FAF8F5` | Base viewport backdrop |
| `surface` | `--md-sys-color-surface` | `#141218` | `#FAF8F5` | Primary page canvas |
| `surface_container_lowest` | `--md-sys-color-surface-container-lowest` | `#0F0D13` | `#FFFFFF` | Embedded media wells |
| `surface_container_low` | `--md-sys-color-surface-container-low` | `#1D1B20` | `#F4F1EC` | Navigation rail, side sheets |
| `surface_container` | `--md-sys-color-surface-container` | `#211F26` | `#EEEAE3` | Work cards, docked toolbars |
| `surface_container_high` | `--md-sys-color-surface-container-high` | `#2B2930` | `#E8E3DB` | Floating toolbars, vertical menus, dialogs |
| `surface_container_highest` | `--md-sys-color-surface-container-highest` | `#36343B` | `#E2DDD4` | Hover surfaces, active search inputs |
| `on_surface` | `--md-sys-color-on-surface` | `#E6E0E9` | `#1C1B1F` | Primary titles & body text |
| `on_surface_variant` | `--md-sys-color-on-surface-variant` | `#CAC4D0` | `#49454F` | Author names, chapter counts, metadata |
| `primary` | `--md-sys-color-primary` | `#D0BCFF` | `#6750A4` | Filled buttons, active progress track |
| `on_primary` | `--md-sys-color-on-primary` | `#381E72` | `#FFFFFF` | Text/icons inside `primary` |
| `primary_container` | `--md-sys-color-primary-container` | `#4F378B` | `#EADDFF` | Active nav indicator, split buttons (tonal) |
| `on_primary_container` | `--md-sys-color-on-primary-container` | `#EADDFF` | `#21005D` | Text/icons inside `primary_container` |
| `secondary_container` | `--md-sys-color-secondary-container` | `#4A4458` | `#E8DEF8` | Tonal buttons, selected filter chips |
| `tertiary` | `--md-sys-color-tertiary` | `#EFB8C8` | `#7D5260` | Reading streak badges, bookmarks |
| `outline` | `--md-sys-color-outline` | `#938F99` | `#79747E` | Outlined buttons, focused borders |
| `outline_variant` | `--md-sys-color-outline-variant` | `#49454F` | `#CAC4D0` | Subtle hairlines, inactive dividers |
| `error` / `error_container` | `--md-sys-color-error` | `#F2B8B5` / `#8C1D18` | `#B3261E` / `#F9DEDC` | Scan failures, destructive actions |

#### Cover-Adaptive Dynamic Theming (Musika `Spec::Dms` Parity)
- Every scanned cover extracts a seed color (`QuantizerCelebi`, 128 clusters, 112 px sample) + Hasler–Süsstrunk `colorfulness` metric (`musika/src/colors/seed.rs:323-360`).
- `VariantChoice::Smart` maps colorfulness automatically (`>70 Vibrant`, `20..70 TonalSpot`, `6..20 Neutral`, `<6 Monochrome`), built with `Spec::Dms` (`Spec2025` raised accent chromas + calm Tonal Spot neutral surfaces) and `contrast = 0.4`.
- **Crucial Reading Comfort Rule:** Cover-extracted dynamic palettes theme the **Library, Series Detail, and Reader Chrome** via a smooth `160ms` `PaletteMotion` crossfade (`musika/src/ui/palette.rs:184-245`), while the **Novel/Book prose reading surface** always respects the user's chosen low-strain Reading Preset (**Warm Paper**, **Sepia**, **Soft Sage**, **Deep Slate**, or **OLED Black**) so neon manga/book covers never hurt reading contrast.

---

### B.1.2 Shape Scale, Typography & Expressive Motion

#### Material 3 Expressive Shape Scale
Roundedness is central to B.1 (`README.md`: *"soothing colors and rounded menus like Material you 3"*):

| Token | Value | Luthesca Components |
| :--- | :--- | :--- |
| `--md-sys-shape-none` | `0px` | Docked full-bleed dividers, full-bleed manga canvas |
| `--md-sys-shape-xs` | `4px` | Inner joined corners of Split Buttons (resting), linear progress stop dots, small tags |
| `--md-sys-shape-sm` | `8px` | Filter chips, compact cover thumbnails, menu item hover pills |
| `--md-sys-shape-md` | `12px` | Standard media cards, text fields, joined corners of Split Buttons (expanded/pressed) |
| `--md-sys-shape-lg` | `16px` | **Rounded Vertical Menus**, hero cover frames, side sheets, snackbars |
| `--md-sys-shape-lg-inc` | `20px` | Elevated feature cards, Continue Reading hero cards |
| `--md-sys-shape-xl` | `28px` | **Dialogs**, **Mobile Bottom Sheets** (top corners), large containers |
| `--md-sys-shape-full` | `9999px` | **Floating Toolbars** (pill), **Outer Split Button corners**, FABs, nav active pills, switches |

#### Typography & Motion Tokens
- **UI Typeface:** Clean humanist sans (`system-ui, "Inter", "Overused Grotesk", sans-serif`).
- **Prose Reader Choices (user-selectable):** Serif (*Literata* / *Georgia*), Humanist Sans, Monospace, and OpenDyslexic/Atkinson Hyperlegible; user-adjustable `font-size` (14–28 px), `line-height` (1.35–2.0), and `max-measure` (50–80 ch).
- **Motion System:**
  - `--md-sys-motion-quick: 120ms` (`cubic-bezier(0.2, 0.0, 0.0, 1.0)`) — hover state layers, chip toggles.
  - `--md-sys-motion-standard: 160ms` — `PaletteMotion` crossfade, menu expand, split-button corner morph.
  - `--md-sys-motion-emphasized: 240ms` (`cubic-bezier(0.05, 0.7, 0.1, 1.0)`) — bottom/side sheet slides, floating toolbar show/hide.
  - `@media (prefers-reduced-motion: reduce)` forces all transitions/animations to `0ms` and freezes wavy progress oscillations cleanly into static indicators.

---

### B.1.3 M3 Expressive Core Component Specifications

All components below are built in **pure semantic HTML + CSS + minimal ES module JS** (no framework overhead):

1. **Toolbars (Docked & Floating — Standard & Vibrant):**
   - **Floating Toolbar (Pill, `radius: full`, `surface_container_high` or `primary_container` Vibrant mode):**
     - Used in the **Reader HUD** (auto-hides on tap/idle; contains Previous Chapter, Chapter Picker, Page/Progress Scrubber, Split Layout Mode button, Theme/Typography Settings, Overflow Rounded Menu).
     - Used in **Library Multi-Select** mode (Vibrant `primary_container` floating pill at bottom-center with Selection Count, Add to Collection, Mark Read, Clear).
   - **Docked Toolbar (`height: 64px`, full-width bottom anchor):**
     - Used on **Compact Mobile Reader** when locked/pinned by the user so thumb controls sit consistently above `env(safe-area-inset-bottom)`.

2. **Split Buttons (XS–XL; Elevated / Filled / Tonal / Outlined):**
   - **Anatomy:** Two adjacent buttons separated by a `2px` structural gap inside a pill wrapper:
     - *Leading Action Button:* Outer-left corners `9999px` (pill); inner-right corners `4px` (resting) morphing to `12px` on hover/press.
     - *Trailing Menu Trigger Button:* Inner-left corners `4px` (morphing to `12px`); outer-right corners `9999px`; chevron icon rotates `180deg` with `aria-expanded="true"` when its rounded menu opens.
   - **Luthesca Placements:**
     - **Series Detail Hero (`L` Filled):** `[ ▶ Continue Ch. 42 | ▾ ]` → menu offers *Start from Ch. 1*, *Jump to Chapter…*, *Mark Complete*.
     - **Reader Mode Switch (`S` Tonal):** `[ Single Page | ▾ ]` → *Double Spread*, *Webtoon Vertical*, *RTL / LTR*.
     - **Admin Library Bar (`M` Outlined/Tonal):** `[ Scan All | ▾ ]` → *Scan Manga Only*, *Rebuild Thumbnails*, *Flush Write Batch*.

3. **Progress Indicators (Linear & Circular; Flat & Wavy M3 Expressive):**
   - **Linear Progress (`4dp` / `4px` track height):**
     - **Determinate Flat + Stop Indicator:** `primary` active bar + `4px` gap + `surface_container_highest` inactive track + **`4px` circular terminal stop indicator dot** at `100%` end (M3 Expressive spec). Used at bottom of Library Work Cards (`pct` read) and inside the Reader scrubber.
     - **Indeterminate / Determinate Wavy (`M3 Expressive`):** Smooth animated SVG sinusoidal wave path (`stroke-linecap: round`) inside the active segment when `fd` scanning, cover thumbnailing, or chapter loading is active.
   - **Circular Progress:** Used inside Pull-to-Refresh, individual cover fetch spin-ups, and Admin diagnostic gauges.

4. **Rounded Vertical Menus (M3 Expressive):**
   - Implemented with the native HTML **Popover API (`popover="auto"`)** + CSS Anchor Positioning (with viewport-safe JS fallback for older engines) so menus automatically layer above everything, dismiss on `Esc` or outside click, and require zero z-index hacks.
   - Styling: `background: var(--md-sys-color-surface-container-high)`, `border-radius: 16px`, `padding: 6px`, **`4px` vertical gap** between items, each item `border-radius: 8px` (`min-height: 44px` on touch devices, `36px` on desktop), subtle `8%` state-layer hover, `role="menu"` / `role="menuitem"` with Arrow Up/Down + `j`/`k` + Enter keyboard navigation.

5. **Supporting M3 Surfaces:**
   - **Work & Series Cards:** `12px` rounded container (`surface_container`), `2:3` cover image with subtle `4px` bottom linear reading-progress bar + unread badge pill (`primary_container`).
   - **Filter Chips:** `8px` rounded pill (`outline_variant` border when unselected, `secondary_container` + leading checkmark when selected) for Media Type (`All | Mangas | Novels | Books`), Format, Unread/In-Progress/Completed, and Tags.
   - **Hybrid Search Overlay (`/` or top search bar):** Native `<dialog>` modal (`28px` radius, backdrop scrim) streaming `nucleo` + FTS5 results live per keystroke with `[i/N]` keyboard selection.
   - **Adaptive Sheets:** Bottom Sheet (`28px` top radius, drag handle) on **Compact (<600px)** seamlessly transforms into a trailing **Side Sheet (`360px` wide)** on **Expanded+ (≥840px)** for Table of Contents, Bookmarks, and Reader Typography Settings.

---

### B.1.4 Responsive Desktop & Mobile Layouts (M3 Window Size Classes)

| M3 Breakpoint | Width | Primary Navigation | Library Grid | Series Detail | Reader Chrome |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Compact (Mobile)** | `< 600px` | **Bottom Navigation Bar** (4 destinations: Home, Library, Search, Account/More) | 2–3 cols (`12px` gap) | **Stacked** hero cover + Split Button above chapter list | **Docked or Low Floating Pill Toolbar** + tap zones (left/center/right) + swipe/pinch + Bottom Sheets |
| **Medium (Tablet)** | `600–839px` | **Collapsed Navigation Rail** (`80px` leading edge) | 3–4 cols (`16px` gap) | Stacked or compact 2-col header | Floating Pill Toolbar + Bottom/Modal Sheet |
| **Expanded (Laptop)** | `840–1199px` | **Navigation Rail** (collapsible) | 4–5 cols (`16px` gap) | **Split 2-Pane** (Cover + Metadata left `38%`, Chapters right `62%` — echoing `musika` `PageMode::Split`) | Floating Pill Toolbar + Trailing Side Sheet (TOC/Settings) |
| **Large / XL (Desktop)** | `1200px+` | **Expanded Navigation Rail / Drawer** (`240px`, icons + labels, collapsible) | 5–8 cols (capped max container or fluid grid) | **Split 2-Pane** with generous breathing room | Capped prose measure (`68ch` centered) / Dual-page manga spread + optional pinned TOC Side Sheet + full keyboard shortcuts |

#### ASCII Layout Blueprints

```text
DESKTOP (Expanded / Large ≥ 840px) — Library & Series Split
+------------------+---------------------------------------------------------------+
| [L] Luthesca     |  [ / Search works, authors, tags... (Ctrl+K) ]  [Account ▾]   |
+------------------+---------------------------------------------------------------+
| (•) Home         |  [All] [Mangas] [Novels] [Books]   [Sort: Recent | ▾]         |
| ( ) Library      |                                                               |
| ( ) Collections  |  +-----------+  +-----------+  +-----------+  +-----------+   |
| ( ) History      |  |  Cover    |  |  Cover    |  |  Cover    |  |  Cover    |   |
|                  |  |  2:3      |  |  2:3      |  |  2:3      |  |  2:3      |   |
| ---------------- |  | █████░░ • |  | █████████ |  | ░░░░░░░ • |  | ███░░░░ • |   |
| ( ) Admin / Scan |  | Title     |  | Title     |  | Title     |  | Title     |   |
| [~~~ wavy scan ] |  | Author    |  | Author    |  | Author    |  | Author    |   |
+------------------+--+-----------+--+-----------+--+-----------+--+-----------+---+

MOBILE (Compact < 600px) — Reader View (HUD Visible)
+-----------------------------------+
| [←]  Chapter 14: Rain      [🔖][⋮]|  <- Compact Top Bar (auto-hides)
+-----------------------------------+
|                                   |
|     [ Left Tap ]  [ Right Tap ]   |
|     ( Prev )      ( Next )        |
|          [ Center Tap ]           |
|          ( Toggle HUD )           |
|                                   |
|   Manga Canvas (ImageBitmap)      |
|   OR Reflowable Novel Prose       |
|                                   |
+-----------------------------------+
|  Ch. 14   18 / 32                 |
|  [======o----------- •]           |  <- M3 Expressive Progress + Stop Dot
|  ( < ) [ Single | ▾ ] [Aa] ( > )  |  <- Floating Pill / Docked Bottom Toolbar
+-----------------------------------+
   (safe-area-inset-bottom)
```

#### Desktop Keyboard Map (Musika Lineage)
| Key | Action (Library / Detail) | Action (Reader) |
| :--- | :--- | :--- |
| `j` / `k` or `↓` / `↑` | Move focus down / up | Scroll prose / next-prev webtoon step |
| `h` / `l` or `←` / `→` | Move grid column / switch pane | Previous / Next page (respects RTL manga mode!) |
| `[` / `]` | — | Previous / Next chapter |
| `Space` / `Shift+Space` | — | Page forward / backward |
| `/` or `Ctrl+K` | Open global hybrid search | Open in-chapter search (`[i/N]`) |
| `f` | Toggle fullscreen | Toggle HUD / fullscreen distraction-free mode |
| `b` | Toggle favorite / bookmark | Add bookmark at current `(chapter, page/block)` |
| `m` | Open rounded context menu | Open reader mode menu |
| `Esc` | Close menu / sheet / search | Dismiss HUD / sheet / search |

---

### B.1.5 Multi-Account & Admin UX Flows
1. **First-Run Bootstrap (`/setup`):** When `accounts` table is empty, Luthesca boots into a clean one-time Admin creation screen (zero hardcoded default passwords). Once created, `/setup` permanently locks (`404`/`410`).
2. **Sign-In & Account Switcher:** Rounded M3 card login (`/login`). Authenticated header displays an account avatar pill opening a Rounded Vertical Menu showing active role, storage profile, theme quick-toggle, **Switch Account** (clean session swap), and **Sign Out**.
3. **Strict Multi-Account Isolation:** Each account owns isolated `reading_progress`, `bookmarks`, `collections`, `read_history`, `prefs_json`, and is scoped to its granted `library_roots` (`account_library_access`).
4. **Admin Console (`/admin`):**
   - **Accounts Tab:** Create/disable accounts, reset passwords, assign `library_roots` permissions.
   - **Libraries & Scanner Tab:** View roots, trigger `[ Scan All | ▾ ]` split button, watch live SSE wavy progress (`discovered`, `updated`, `thumbnails`, `errors`, `elapsed_ms`), inspect empty-root guard warnings.
   - **System & Batch Queue Tab:** Live `/proc/self/smaps_rollup` RSS, SQLite pool stats, `-wal` file size & `FsyncBatcher` last-checkpoint timestamp + **"Checkpoint (fsync) Now"** action button.

---

## 3. Workspace Layout, API Contract, Milestones & Finalized Decisions

### 3.1 Cargo Workspace Structure
```text
lustheca/
├── Cargo.toml                        # Workspace + shared strict Clippy/Rust lints
├── Cargo.lock
├── flake.nix                         # Nix build: server + wasm32 target + wasm-bindgen + fd + mupdf + djvulibre + libunrar
├── nix/
│   └── module.nix                    # Hardened systemd NixOS service (services.luthesca)
├── env.yaml.example                  # Annotated default configuration
├── migrations_library/
│   └── 0001_init.sql
├── migrations_media/
│   └── 0001_init.sql
├── crates/
│   ├── luthesca-theme/               # Shared WASM-safe M3 HCT color engine (material-colors)
│   ├── luthesca-wasm/                # wasm-bindgen client core (manga canvas, novel paginator, virtual grid, theme)
│   └── luthesca-server/              # Linux-only Axum + SQLx + OpenSSL + fd scanner + MuPDF + FsyncBatcher
│       └── src/
│           ├── main.rs
│           ├── config.rs             # env.yaml + S5 validation
│           ├── linux.rs              # mallopt, SCHED_IDLE, IOPRIO_CLASS_IDLE, readahead, close_range, RSS
│           ├── io_uring_read.rs      # Optional feature="io-uring"
│           ├── crypto.rs             # SecretKey (AES-256-GCM + AAD), SecretString, OpenSSL scrypt + HMAC
│           ├── db.rs                 # Dual SQLite pools, PRAGMAs (synchronous=NORMAL, wal_autocheckpoint=0), atomic write_epoch
│           ├── fsync_batcher.rs      # FsyncBatcher (20s timer + max_wal_mib guard + SIGTERM wal_checkpoint(TRUNCATE))
│           ├── formats/              # FormatAdapter registry (archives, mupdf, djvu, epub, fb2, mobi, html, txt, md, office, rtf)
│           ├── scanner/              # fd --print0, stat gate, archive/type classifier, cover & palette pipeline
│           ├── search.rs             # Hybrid nucleo + FTS5
│           ├── providers/            # ContentProvider trait (LocalFilesystemProvider; C.1 seam)
│           └── server/               # Axum router, auth middleware, CSRF/Origin guard, API, SSE, assets
├── web/                              # Zero-bundler Pure HTML/CSS/ES-Module frontend + built wasm pkg
│   ├── index.html
│   ├── css/                          # tokens.css, components.css, layout.css, reader.css
│   └── js/                           # app.js, api.js, router.js, shell.js, text_cache.js, reader_manga.js, reader_novel.js, worker.js
├── scripts/                          # Modularity, WASM size budget, clippy, Nix closure checks
└── tests/                            # Integration suites (auth, fsync SIGTERM checkpoint, fd guard, XSS/zip-slip, MuPDF)
```

### 3.2 HTTP REST + SSE API Contract (`/api/v1/*`)
| Endpoint | Method | Persistence Behavior | Purpose |
| :--- | :--- | :--- | :--- |
| `/health` | `GET` | Read-only | Liveness probe (`200 ok`) |
| `/api/v1/setup` | `GET`/`POST` | WAL Commit (0 fsync; batched 20s) | One-time initial admin creation (locks once `accounts > 0`) |
| `/api/v1/auth/login` | `POST` | WAL Commit (0 fsync; batched 20s) | Scrypt verify → `Set-Cookie` + CSRF token |
| `/api/v1/auth/logout` | `POST` | WAL Commit (0 fsync; batched 20s) | Revoke session row + clear cookie |
| `/api/v1/auth/me` | `GET` | Hot WAL Read | Active account profile, role, prefs, permitted libraries |
| `/api/v1/libraries` | `GET` | Hot WAL Read | Permitted library roots for current account |
| `/api/v1/works` | `GET` | Hot WAL Read | Keyset/filtered catalog list (`library_id`, `media_type`, `tag`, `status`, `sort`, `cursor`) |
| `/api/v1/works/{id}` | `GET` | Hot WAL Read | Full work metadata, chapters, dynamic M3 cover palette, current account progress |
| `/api/v1/works/{id}/cover` | `GET` | Media | `?size=thumb\|full` cached WebP/JPEG with `ETag` + `304` |
| `/api/v1/works/{id}/pages/{idx}` | `GET` | Media | Raw CBZ/loose/hot-unpacked page or MuPDF-rendered tile (`ETag` + range/immutable) |
| `/api/v1/works/{id}/chapters/{idx}` | `GET` | Media (Client Text-Cached) | Sanitized EPUB/Novel chapter HTML + deterministic block metadata |
| `/api/v1/progress/{work_id}` | `PUT`/`POST` | WAL Commit (0 fsync; batched 20s) | Update `(chapter_idx, page_idx, block_idx, char_offset, pct)` (also `sendBeacon` compatible) |
| `/api/v1/bookmarks` | `GET`/`POST`/`DELETE` | WAL Read / WAL Commit (0 fsync; batched 20s) | Account bookmarks |
| `/api/v1/collections` | `GET`/`POST`/`PATCH`/`DELETE` | WAL Read / WAL Commit (0 fsync; batched 20s) | Account collections & item ordering |
| `/api/v1/prefs` | `PATCH` | WAL Commit (0 fsync; batched 20s) | Account UI theme, M3 color knobs, reader typography |
| `/api/v1/search` | `GET` | Hybrid In-Memory / WAL Read | Hybrid `nucleo` + FTS5 query (`?q=...&engine=...&limit=...`) |
| `/api/v1/admin/accounts` | `GET`/`POST`/`PATCH` | WAL Commit (0 fsync; batched 20s) | User management & `account_library_access` grants |
| `/api/v1/admin/scan` | `POST` | Background `SCHED_IDLE` | Trigger `fd` incremental scan (all or specific `library_id`) |
| `/api/v1/admin/flush` | `POST` | Force WAL Checkpoint + `fsync` | Execute immediate `PRAGMA wal_checkpoint(TRUNCATE)` on `library.db` + `media.db` |
| `/api/v1/admin/diagnostics` | `GET` | Read | RSS KiB, SQLite pool/`-wal` stats, `FsyncBatcher` epoch/last-checkpoint, scan metrics |
| `/api/v1/events` | `GET` (SSE) | Stream | Live scan progress, checkpoint notices, shutdown events |

### 3.3 Segment-by-Segment Task Tracker (1 Task = 1 Commit)

> **Mandatory Workflow Rule:** **1 Commit = 1 Task Finished.** Never bundle multiple tasks into one commit and never commit unreviewed or broken code. Every task progresses strictly through three gates:
> 1. **Initial Impl (`[ ] Impl`):** Implement the scoped files and unit/integration tests covering happy paths and failure modes (respecting the `< 800 LOC` file modularity ceiling).
> 2. **Review (`[ ] Review`):** Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, all task verification gates, and audit against `InitialIMPL.md` (zero `unwrap`, `SAFETY:` on every `unsafe`, zero secret leaks, strict scope hygiene).
> 3. **Commit (`[ ] Commit`):** Mark `[x]` on all three checkboxes for the task in `InitialIMPL.md` and create a single atomic Git commit with the task's commit subject.

#### Progress Overview (`18 / 21` Tasks Completed)
| Segment | Title | Tasks | Completed |
| :--- | :--- | :--- | :--- |
| **M0** | Foundation, Nix & Linux Core | `T0.1` – `T0.3` (3) | `3 / 3` |
| **M1** | Dual SQLite Engine & Batched `fsync` Durability | `T1.1` – `T1.2` (2) | `2 / 2` |
| **M2** | OpenSSL Security, Multi-Account Auth & Middleware | `T2.1` – `T2.2` (2) | `2 / 2` |
| **M3** | `fd` Scanner, Format Adapters, Covers, Colors & Hybrid Search | `T3.1` – `T3.6` (6) | `6 / 6` |
| **M4** | WASM Core & Material 3 Expressive Web Shell (Desktop + Mobile) | `T4.1` – `T4.3` (3) | `2 / 3` |
| **M5** | High-Speed WASM Readers & Client Text-Only Cache | `T5.1` – `T5.3` (3) | `3 / 3` |
| **M6** | NixOS Hardening, End-to-End Gates & Release Polish | `T6.1` – `T6.2` (2) | `0 / 2` |

---

#### Segment M0 — Foundation, Nix & Linux Core

##### `T0.1` — Cargo Workspace, Strict Lint Floor & Nix Flake
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `Cargo.toml` (workspace members `crates/luthesca-theme`, `crates/luthesca-wasm`, `crates/luthesca-server`; shared Rust `edition = "2024"` & Clippy `deny` floor), compile-time `#[cfg(not(target_os = "linux"))] compile_error!` guard in `luthesca-server`, `clippy.toml`, `flake.nix` (`cleanSourceWith` allowlist + Nix devShell pinning Rust, `wasm32-unknown-unknown`, `wasm-bindgen-cli`, `wasm-opt`, `fd`, `openssl`, `sqlite`, `mupdf`, `djvulibre`, `libunrar`).
- **Review Gate:** `nix develop -c cargo fmt --check`, `nix develop -c cargo clippy --all-targets -- -D warnings`, `cargo check --target wasm32-unknown-unknown -p luthesca-theme -p luthesca-wasm`.
- **Commit Subject:** `chore(workspace): initialize Cargo workspace, lint floor, and Nix flake`

##### `T0.2` — Typed `env.yaml` Config Loader & S5 Permission Hardening
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/config.rs`, `env.yaml.example`. Implements discovery precedence (`--config` > `LUTHESCA_CONFIG` > XDG > `/etc/luthesca/env.yaml`), `LUTHESCA_*` overrides, `serde_yaml_ng` with `deny_unknown_fields`, and S5 `symlink_metadata` validation (regular file, owner-owned, not group/world-writable, denylist `LUTHESCA_KEY_FILE` from `.env`).
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, unit tests verifying unknown-field rejection, symlink refusal, and group/world-writable file refusal.
- **Commit Subject:** `feat(config): add env.yaml loader with S5 permission validation`

##### `T0.3` — Linux Kernel Primitives & Optional `io_uring` Batch Reader
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/linux.rs` (`mallopt` tuning, `malloc_trim`, `SCHED_IDLE` + `IOPRIO_CLASS_IDLE`, `readahead`/`posix_fadvise`, `close_range`, `/proc/self/smaps_rollup` RSS probe, `sd_notify`), `crates/luthesca-server/src/io_uring_read.rs` (`feature = "io-uring"` 64-slot ring with `EINTR` retry, short-read resubmission, and poison recovery).
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, unit tests for RSS probe, `prefetch_file` validation, and `io_uring` chunk/short-read/poison tests.
- **Commit Subject:** `feat(linux): add allocator tuning, idle priority, readahead, close_range, and io_uring`

---

#### Segment M1 — Dual SQLite Engine & Batched `fsync` Durability

##### `T1.1` — Dual SQLite Schemas, Pool Topology & Musika PRAGMAs
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `migrations_library/0001_init.sql`, `migrations_media/0001_init.sql`, `crates/luthesca-server/src/db.rs` (`library_read`, `library_write`, `SCHED_IDLE`-demoted `scan_write`, lazy `search`, `media` pools; `WAL`, `synchronous=NORMAL`, `wal_autocheckpoint=0`, `mmap_size=268435456`, `cache_size=-2048`, `temp_store=MEMORY`, `optimize_on_close`, `warm_startup()`, `INSERT_BATCH=32`/`IN_BATCH=500`, `AtomicU64` `write_epoch`).
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests verifying migration idempotency, foreign-key enforcement, `works.format` / `render_pipeline` `CHECK` constraints, and `write_epoch` increments.
- **Commit Subject:** `feat(db): add dual SQLite schemas, pools, and Musika performance pragmas`

##### `T1.2` — `FsyncBatcher` (20s Checkpointer) & Graceful `SIGTERM` WAL Truncation
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/fsync_batcher.rs`, signal lifecycle in `main.rs` (`SIGTERM`/`SIGINT`/`SIGHUP`). Implements 20s periodic `PRAGMA wal_checkpoint(PASSIVE)`, `write_epoch` idle-skip, `max_wal_mib` `RESTART` escalation, and shutdown drain + `PRAGMA wal_checkpoint(TRUNCATE)` + `PRAGMA optimize` + pool close.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, unit tests for idle-skip and WAL high-water escalation, plus **integration test spawning a real process, writing mutations, sending `SIGTERM`, asserting `-wal` is 0 bytes on exit, and restarting with 0 lost writes**.
- **Commit Subject:** `feat(db): implement 20s FsyncBatcher and graceful SIGTERM WAL truncation`

---

#### Segment M2 — OpenSSL Security, Multi-Account Auth & Middleware

##### `T2.1` — OpenSSL `scrypt` Hashing, `SecretKey` (AES-256-GCM + AAD) & Redaction
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/crypto.rs`. Implements `0600` `create_new` key file + `verify_private_dir`/`verify_private_key`, `write_volatile` zeroization, `SecretString` `[redacted]` wrapper, AES-256-GCM with `AAD_SESSION_CSRF`/`AAD_EXT_CRED`, OpenSSL `pkcs5::scrypt` + 16B CSPRNG salt + `memcmp::eq` + bounded `max_concurrent_kdf` semaphore, and HMAC-SHA256 session token hasher.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, unit tests for AES-GCM round-trip, AAD cross-use rejection, permission-drift refusal, `scrypt` verify/semaphore, and `SecretString` redaction.
- **Commit Subject:** `feat(crypto): add OpenSSL scrypt password hashing and AES-256-GCM SecretKey`

##### `T2.2` — Multi-Account Sessions, `/setup` Bootstrap, RBAC & CSRF Guard
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/server/{mod.rs,auth.rs,middleware.rs}`. Implements Axum 0.8 router, `/health`, one-time `/api/v1/setup` (locks permanently after first admin), `/api/v1/auth/{login,logout,me}`, login rate limiter + dummy `scrypt` timing guard, `HttpOnly; SameSite=Lax; Secure` cookies, `Origin`/`Sec-Fetch-Site` + `X-Luthesca-CSRF` guard, and `account_library_access` ACL extractors.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, integration tests covering `/setup` lock, cross-origin CSRF rejection, rate limiting, and non-admin library isolation.
- **Commit Subject:** `feat(auth): implement multi-account sessions, /setup bootstrap, RBAC, and CSRF guard`

---

#### Segment M3 — `fd` Scanner, Format Adapters, Covers, Colors & Hybrid Search

##### `T3.1` — Shared `luthesca-theme` Material 3 HCT Dynamic Color Crate
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-theme/src/{lib.rs,scheme.rs,seed.rs,palette.rs,anim.rs}`. Ports `musika`'s `Spec::{Dms, Spec2025, Spec2021}`, `VariantChoice::Smart` (Hasler–Süsstrunk colorfulness), `QuantizerCelebi`, `Dominant`/`Colorful` scoring, 32-role dark & light maps, and `PaletteMotion` interpolation for both Linux and WASM.
- **Review Gate:** `cargo fmt --check`, `cargo clippy -p luthesca-theme --all-targets -- -D warnings`, `cargo test -p luthesca-theme`, `cargo check --target wasm32-unknown-unknown -p luthesca-theme`.
- **Commit Subject:** `feat(theme): add shared Material 3 HCT dynamic color crate (luthesca-theme)`

##### `T3.2` — `fd --print0` Incremental Scanner, Archive Classifier & Root Guards
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/formats/mod.rs` (`FormatAdapter` trait & registry), `crates/luthesca-server/src/scanner/{mod.rs,fd.rs}`. Implements `fd --print0` streaming `OsStr` discovery with `close_range` + `SCHED_IDLE`, `(inode, size, mtime_ns)` stat gate, `.zip`/`.rar`/`.7z`/`.tar` media-vs-nonmedia classifier, symlink-escape canonicalization check, empty-root abort guard, and SSE scan progress events.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, integration tests for empty-root abort guard, symlink-escape rejection, non-UTF-8 path handling, and stat-gate skip on unchanged files.
- **Commit Subject:** `feat(scanner): add fd --print0 incremental scanner and empty-root guard`

##### `T3.3` — Fixed-Page `FormatAdapter`s (Archives, Images, MuPDF, DjVu)
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/formats/{archives.rs,images.rs,mupdf.rs,djvu.rs}`. Implements `.cbz`/`.zip`, `.cbr`/`.rar` (`libunrar`), `.cb7`/`.7z` (`sevenz-rust2`), `.cbt`/`.tar` + 512 MiB LRU hot-unpack cache; `img_dir` natural sort + `jxl`/`bmp`/`tiff` content-negotiated WebP transcode; `.pdf`/`.xps`/`.oxps` via in-process MuPDF + open-doc LRU + 256 MiB tile cache + text boxes; `.djvu`/`.djv` via `djvulibre`.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, fixture tests across CBZ/CBR/CB7/CBT/img_dir/PDF/XPS/DjVu, Zip-Slip (`../`) & bomb rejection tests, hot-unpack LRU eviction test, and `Accept` WebP fallback test.
- **Commit Subject:** `feat(formats): add fixed-page adapters for comic archives, images, MuPDF, and DjVu`

##### `T3.4` — Reflowable Text `FormatAdapter`s (`ammonia`-Sanitized)
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/formats/{epub.rs,fb2.rs,mobi.rs,markup.rs,plain.rs,office.rs,rtf.rs}`. Implements EPUB 2/3 (+ `epub_fxl` fixed-layout routing), `.fb2`/`.fb2.zip`, `.mobi`/`.azw`/`.azw3`/`.kf8`, `.html`/`.htm`/`.xhtml`, `.txt` (`chardetng` + `encoding_rs` + chapter splitter), `.md`, `.docx`/`.odt`, `.rtf`, all sanitized through strict `ammonia`.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, fixture tests for every text adapter, Shift-JIS/UTF-16 `.txt` encoding test, `epub_fxl` classification test, and XSS payload stripping tests (`<script>`, `onload=`, `javascript:`).
- **Commit Subject:** `feat(formats): add reflowable text adapters with ammonia sanitization`

##### `T3.5` — Cover/M3-Palette Pipeline, Hybrid `nucleo` + FTS5 Search & C.1 Seam
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/scanner/covers.rs` (8192 px pre-decode guard, 4096 px raw cap, 320 px atomic WebP/JPEG thumbnails, RAII `Claim` dedup, `color_seed`/`cover_color`), `crates/luthesca-server/src/search.rs` (64 MiB `nucleo` fuzzy catalog + revision-gated keyset FTS5 fallback), `crates/luthesca-server/src/providers/mod.rs` (`ContentProvider` C.1 seam + `LocalFilesystemProvider`).
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests for 8192 px image-bomb rejection, `Claim` concurrency dedup, `nucleo` 64 MiB budget fallback to FTS5, and FTS5 operator-injection safety.
- **Commit Subject:** `feat(catalog): add cover/M3-palette cache and hybrid nucleo + FTS5 search`

##### `T3.6` — Catalog, Media, Progress, Collections, Search & SSE HTTP API
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-server/src/server/{catalog.rs,media.rs,user_state.rs,admin.rs,events.rs}`. Exposes all `/api/v1/{libraries,works,progress,bookmarks,collections,prefs,search,admin/*,events}` routes with `ETag`/`304`, `Cache-Control`, `sendBeacon` support, and strict `account_library_access` scoping.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, API integration tests covering keyset pagination, `304 Not Modified`, ACL denials across accounts, and SSE scan/checkpoint events.
- **Commit Subject:** `feat(api): expose catalog, media, progress, collections, search, and SSE endpoints`

---

#### Segment M4 — WASM Core & Material 3 Expressive Web Shell (Desktop + Mobile)

##### `T4.1` — `luthesca-wasm` Core & Zero-Bundler Asset Embedding
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-wasm/src/{lib.rs,theme.rs,grid.rs}`, `crates/luthesca-server/src/server/assets.rs`. Builds WASM dynamic M3 CSS generator + `PaletteMotion` and virtualized library grid calculator via `wasm-bindgen` + `wasm-opt -Oz`, embedded in `luthesca-server` with content hashes, `ETag`, and `zstd`/`gzip`.
- **Review Gate:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, WASM build + `wasm-opt -Oz` size gate verifying **`luthesca_wasm_bg.wasm` < 350 KiB gzipped**, and `assets.rs` `ETag`/`304` test.
- **Commit Subject:** `feat(wasm): build luthesca-wasm core and zero-bundler static asset delivery`

##### `T4.2` — Material 3 Expressive Design Tokens & Pure HTML/CSS Components
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `web/css/{tokens.css,components.css,layout.css}`, `web/js/components.js`. Implements Resting Dark (`#141218`) & Resting Light (`#FAF8F5`) tokens, Reading Presets, M3 Expressive shape scale, Docked & Floating Toolbars (Standard/Vibrant), Split Buttons (XS–XL with morphing inner corners), Flat & Wavy Progress Indicators with stop dots, Rounded Vertical Menus (Popover API + `j`/`k`), Filter Chips, Adaptive Bottom↔Side Sheets, `<dialog>`s, and Snackbars.
- **Review Gate:** Component gallery / headless Chromium verification of ARIA attributes (`aria-expanded`, `role="menu"`), reduced-motion freeze, and zero CSS syntax/overflow issues.
- **Commit Subject:** `feat(ui): implement Material 3 Expressive tokens and pure HTML/CSS components`

##### `T4.3` — Responsive M3 Shell, Auth Flows, Library, Series Split & Admin Views
- **Status:** `[ ] Impl`  `[ ] Review`  `[ ] Commit`
- **Scope & Files:** `web/index.html`, `web/js/{app.js,api.js,router.js,shell.js}`. Implements M3 breakpoints (Bottom Nav `<600px` ↔ Rail ↔ Expanded Drawer), `/setup`, `/login`, Account Switcher menu, virtualized Library Grid, Hybrid `/` Search `<dialog>`, Series Detail (Stacked ↔ 2-Pane Split with cover-adaptive `PaletteMotion` crossfade), Collections, History, and Admin Console (Accounts, Live SSE Wavy Scan, Diagnostics & WAL Checkpoint button).
- **Review Gate:** End-to-end headless browser tests across **Desktop (`1440×900`)** and **Mobile (`390×844`)** verifying zero horizontal overflow, `/setup` → `/login` → library navigation, and live `/` search.
- **Commit Subject:** `feat(ui): add responsive M3 shell, library, series split, search, and admin views`

---

#### Segment M5 — High-Speed WASM Readers & Client Text-Only Cache

##### `T5.1` — IndexedDB Text-Only Cache & Offline Progress Replay (`text_cache.js`)
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `web/js/text_cache.js`. Implements IndexedDB store scoped by `(account_id, work_id, chapter_idx)` caching strictly `render_pipeline = 'text'` chapter payloads, TOCs, and metadata (`50 MiB` LRU cap, `ETag` revalidation, `[N+1, N+2]` prefetch, offline progress queue, Settings "Clear Text Cache").
- **Review Gate:** Browser integration tests verifying offline reading of cached EPUB/TXT/FB2 chapters, LRU eviction at cap, automatic progress replay on reconnect, and strict assertion that `/pages/*` and `/cover` binary URLs are **never** stored in IndexedDB.
- **Commit Subject:** `feat(client): add IndexedDB text-only chapter cache and offline progress queue`

##### `T5.2` — WASM `ImageBitmap` Fixed-Page Manga, Archive & MuPDF Reader
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-wasm/src/manga.rs`, `web/js/{worker.js,reader_manga.js}`. Implements Web Worker `OffscreenCanvas`/`ImageBitmap` ring prefetcher `[p-1..p+4]`, `< 150 MiB` LRU `bitmap.close()`, Single/Double-Spread/Webtoon modes, RTL/LTR + cover offset, WASM margin auto-crop & night LUT, 60/120fps pan/pinch-zoom, selectable PDF text overlay, mobile tap zones, reader HUD toolbar, and desktop keyboard shortcuts.
- **Review Gate:** `cargo test -p luthesca-wasm`, prefetch/LRU eviction memory-cap tests, and headless Chromium walkthrough across CBZ + MuPDF PDF verifying page turns, RTL spread pairing, and progress persistence.
- **Commit Subject:** `feat(reader): add WASM ImageBitmap fixed-page manga and PDF reader`

##### `T5.3` — WASM Reflowable Novel & Book Reader with Stable Anchors
- **Status:** `[x] Impl`  `[x] Review`  `[x] Commit`
- **Scope & Files:** `crates/luthesca-wasm/src/novel.rs`, `web/js/reader_novel.js`, `web/css/reader.css`. Implements deterministic `(chapter_idx, block_idx, char_offset)` block tokenizer (`ao3instance` parity), Continuous Scroll & Column Paginated modes, in-chapter `/` search (`[i/N]`), Reading Presets (Warm Paper, Sepia, Soft Sage, Deep Slate, OLED Black) & font/measure controls, `text_cache.js` hook, and debounced progress + `pagehide` `sendBeacon`.
- **Review Gate:** `cargo test -p luthesca-wasm` anchor round-trip tests, in-chapter `/` search tests, and headless browser test verifying exact scroll/block restore across tab close & reopen.
- **Commit Subject:** `feat(reader): add WASM reflowable novel and book reader with stable anchors`

---

#### Segment M6 — NixOS Hardening, End-to-End Gates & Release Polish

##### `T6.1` — Hardened NixOS Module & Systemd VM Integration Check
- **Status:** `[ ] Impl`  `[ ] Review`  `[ ] Commit`
- **Scope & Files:** `nix/module.nix` (`services.luthesca`, `ProtectSystem=strict`, `ReadOnlyPaths`, `ReadWritePaths`, `UMask=0077`, `TimeoutStopSec=30`), `checks.${system}` NixOS VM test in `flake.nix`.
- **Review Gate:** `nix build .#default` and `nix flake check` pass cleanly; NixOS VM boots `luthesca.service`, passes `/health`, serves UI, and completes clean `systemctl stop` WAL truncation.
- **Commit Subject:** `feat(nix): add hardened NixOS module and systemd VM integration check`

##### `T6.2` — CI Quality Gates, Responsive Visual Audit & Operator Docs
- **Status:** `[ ] Impl`  `[ ] Review`  `[ ] Commit`
- **Scope & Files:** `scripts/{check-modularity.sh,check-wasm-size.sh,check-all.sh}`, headless Chromium visual audit screenshots/assertions (Desktop `1440×900` + Mobile `390×844` across light/dark/cover-adaptive), `docs/operator.md`, `README.md` status sync.
- **Review Gate:** All `scripts/check-all.sh` gates pass (`< 800 LOC` per source file, `< 350 KiB` WASM gzipped, zero `unwrap`/redaction leaks, fmt, clippy, full test suite).
- **Commit Subject:** `chore(release): add CI gates, responsive browser audit, and operator docs`

---

### 3.4 Finalized Architectural Decisions (Signed Off)
1. **Canonical Identifier & Nix-First Target:** Standardize on **`luthesca`** (`luthesca-server`, `luthesca-wasm`, `luthesca-theme`, `services.luthesca`, `LUTHESCA_*`), built and packaged primarily for **Nix** (`flake.nix` + `nix/module.nix`).
2. **Maximum Format Coverage & Snappiest Media Engines on Nix (`FormatAdapter` → Two Pipelines):**
   - **Fixed-Page Canvas (`pages`):** `.cbz`/`.zip` (`zip`), `.cbr`/`.rar` (Nix `libunrar`), `.cb7`/`.7z` (`sevenz-rust2`), `.cbt`/`.tar` (`tar`) with a **512 MiB LRU hot-unpack cache**; loose image folders (`jpg`, `jpeg`, `png`, `webp`, `avif`, `gif`, `jxl`, `bmp`, `tiff` with server WebP fallback); `.pdf`/`.xps`/`.oxps` via in-process **MuPDF** (`pkgs.mupdf` + `mupdf` crate, AGPL-3.0 compatible); `.djvu`/`.djv` via Nix `djvulibre`; and fixed-layout `.epub` (`epub_fxl`).
   - **Reflowable Text (`text`):** `.epub` (2 & 3), `.fb2`/`.fb2.zip`, `.mobi`/`.azw`/`.azw3`/`.kf8`, `.html`/`.htm`/`.xhtml`, `.txt` (multi-encoding), `.md`, `.docx`, `.odt`, and `.rtf` — all sanitized via `ammonia` and routed through the shared WASM reflowable reader.
3. **Instant In-Memory SQLite WAL + 20s Batched `fsync`:** **All SQLite actions** execute immediately against `library.db` / `media.db` (`WAL` + `synchronous=NORMAL` + `wal_autocheckpoint=0` + `256 MiB mmap` + `readahead`), so every mutation reflects across readers immediately with zero `fsync` commit stall; `FsyncBatcher` batches the physical `fsync` via `PRAGMA wal_checkpoint` every **20s** (skipping when idle) and runs `PRAGMA wal_checkpoint(TRUNCATE)` on graceful shutdown.
4. **Client Text-Only Caching:** IndexedDB (`text_cache.js`) caches **Novel/Book chapter text, TOC, and metadata only** (with `[N+1, N+2]` prefetch, 50 MiB LRU cap, and offline progress sync queue). Manga pages, PDF tiles, and covers are never persisted in IndexedDB.
