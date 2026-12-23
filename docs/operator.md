# Operator guide

Luthesca is a self-hosted, multi-account library and reader for **mangas,
novels and books**. One `luthesca-server` process owns a library directory
tree, indexes it with `fd`, stores the catalog in SQLite, and serves a
zero-bundler HTML/CSS/WASM web UI. This page is for whoever runs it.

The project is **Linux-only** and **Nix-first**: `flake.nix` pins the Rust
toolchain, `wasm32-unknown-unknown`, `wasm-bindgen`, `wasm-opt`, `fd`,
OpenSSL, SQLite, MuPDF, DjVuLibre and libunrar. There is no Windows or macOS
build, and no supported non-Nix build path.

- Configuration reference: [`env.yaml.example`](../server/env.yaml.example)
- Task/milestone tracker: [`InitialIMPL.md`](../InitialIMPL.md)

## Requirements

- Linux (x86_64; the server hard-fails to compile on other operating systems).
- Nix with flakes enabled (the dev shell and the packaged module both come
  from [`flake.nix`](../flake.nix)).
- A writable data directory and cache directory for the service user.
- At least one library root readable by the service user.
- The `fd` binary (provided by the flake dev shell / NixOS module; a store
  path can be pinned with `scanner.fd_bin`).
- A modern browser for the UI (ES2022 modules + WebAssembly).

`io_uring` support is optional and runtime-detected: when the kernel,
container seccomp profile or NixOS hardening blocks `io_uring_setup` with
`EPERM`/`ENOSYS`, Luthesca falls back to ordinary buffered reads. No
configuration change is needed.

## Quick start

Development / first run from the repository:

```sh
nix develop
# built-in safe defaults, loopback only:
cargo run --manifest-path server/Cargo.toml -p luthesca-server
# or with an explicit config:
cargo run --manifest-path server/Cargo.toml -p luthesca-server -- --config /path/to/env.yaml
```

Release builds are packaged by the flake and verified (`nix build .#default`,
`nix flake check`, and the NixOS VM checks):

```sh
nix run .#default -- --config /path/to/env.yaml
nix build .#default          # single self-contained server binary
```

The default listener is `127.0.0.1:8088`. Open <http://127.0.0.1:8088/>; a
fresh instance redirects to `/setup` until the first administrator exists.

## Configuration

### Discovery and precedence

Configuration is resolved **once at startup** into an immutable config. The
first match wins:

1. `--config /path/to/env.yaml` (CLI flag)
2. `$LUTHESCA_CONFIG` (environment variable)
3. `$XDG_CONFIG_HOME/luthesca/env.yaml` (default `~/.config/luthesca/env.yaml`)
4. `/etc/luthesca/env.yaml` (system service)
5. Built-in safe defaults (loopback, `/var/lib/luthesca`-style paths are
   **not** defaulted; the defaults are per-user XDG paths)

Every key can also be supplied through the environment for NixOS/container
deployments, either sectioned or flat:

```sh
LUTHESCA_SERVER_PORT=9090          # sectioned: LUTHESCA_<SECTION>_<FIELD>
LUTHESCA_WRITE_BATCH_ENABLED=false
LUTHESCA_PORT=9090                 # flat alias; sectioned spelling wins
LUTHESCA_KEY_FILE=/run/secrets/luthesca-key
```

A `.env`-style file, when loaded, may only supply allowlisted keys; it can
never set `LUTHESCA_KEY_FILE` or `LUTHESCA_CONFIG`.

### File security (S5)

Before parsing, the loader checks the config file with `symlink_metadata`:

- it must be a **regular file** — symlinks are refused;
- it must be owned by `geteuid()` (or `root` for `/etc/luthesca/env.yaml`
  loaded by the system service);
- it must not be group- or world-writable (`mode & 0o022 == 0`). Use `0600`
  or `0640`.

Parsing is strict: an unknown key (a typo such as `flush_intervel_secs`) is a
**startup error**, not a silently ignored line. `serde(deny_unknown_fields)`
reports the offending key so a bad deploy fails fast.

### Reference

Copy [`env.yaml.example`](../server/env.yaml.example) to a discovery location and
edit it. The full annotated schema lives there; the tables below are the
operator-level summary. Sizes are MiB unless stated.

**`server`**

| key | default | meaning |
| --- | --- | --- |
| `bind` | `127.0.0.1` | listener address; keep loopback unless behind a proxy |
| `port` | `8088` | listener port |
| `base_url` | `http://127.0.0.1:8088` | public origin, no trailing slash |
| `trust_proxy` | `false` | trust `X-Forwarded-For`/`X-Forwarded-Proto` **only** behind a TLS reverse proxy |
| `cookie_secure` | `"auto"` | `auto` = true when https is detected; otherwise `"true"`/`"false"` |
| `max_upload_mib` | `64` | request body cap for future uploads |
| `shutdown_drain_secs` | `15` | drain window for in-flight requests on SIGTERM/SIGINT |

**`storage`**

| key | default | meaning |
| --- | --- | --- |
| `data_dir` | — | persistent state (`library.db`, `media.db`, `key`, WAL) |
| `cache_dir` | — | rebuildable data (covers, unpacked archives, PDF tiles) |
| `key_file` | `<data_dir>/key` | 32-byte hex AES-256-GCM key, mode `0600` |
| `covers_dir` | `<cache_dir>/covers` | cover thumbnails/originals |
| `unpacked_archive_cache_mib` | `512` | LRU hot-unpack cache for solid `.cb7`/`.cbr` chapters |
| `pdf_tile_cache_mib` | `256` | LRU cache for MuPDF-rendered page tiles |
| `thumbnail_max_edge` | `320` | thumbnail long edge (px) |
| `cover_max_edge` | `4096` | stored cover long edge (px); `8192 px` pre-decode guard is separate |

**`database`**

| key | default | meaning |
| --- | --- | --- |
| `library_db` | `<data_dir>/library.db` | catalog, accounts, progress, writes |
| `media_db` | `<data_dir>/media.db` | covers, palette seeds, archive offsets |
| `read_pool_max` | `4` | read-only SQLite pool |
| `media_pool_max` | `2` | media pool |
| `cache_size_kib` | `2048` | `PRAGMA cache_size` |
| `mmap_size_mib` | `256` | `PRAGMA mmap_size` |
| `journal_size_limit_mib` | `16` | `PRAGMA journal_size_limit` |
| `busy_timeout_ms` | `5000` | `PRAGMA busy_timeout` |

**`write_batch`** — the 20 s durability contract; see
[Backup, WAL and durability](#backup-wal-and-durability).

| key | default | meaning |
| --- | --- | --- |
| `enabled` | `true` | batched writes; `false` = `synchronous=FULL` per commit |
| `fsync_interval_secs` | `20` | checkpoint/fsync cadence; `0` = synchronous commits |
| `max_wal_mib` | `16` | escalate `PASSIVE` → `RESTART` checkpoint above this WAL size |
| `checkpoint_on_shutdown` | `true` | `PRAGMA wal_checkpoint(TRUNCATE)` on SIGTERM/SIGINT |
| `idle_skip_checkpoint` | `true` | skip the disk wakeup when nothing was written |

**`scanner`**

| key | default | meaning |
| --- | --- | --- |
| `fd_bin` | `fd` | `fd` binary name or absolute Nix store path |
| `parallel_workers` | `4` | metadata/classifier workers |
| `follow_symlinks` | `false` | keep false; symlink traversal is rejected |
| `min_scan_interval_secs` | `60` | debounce for manual (Admin/API) scans |
| `empty_root_abort_guard` | `true` | refuse a bulk prune when a root returns 0 files |
| `libraries` | — | list of `{id, name, media_type, paths[]}`, see [Library roots](#library-roots-and-scanning) |

**`search`**

| key | default | meaning |
| --- | --- | --- |
| `engine` | `"hybrid"` | `hybrid` (nucleo + FTS5) \| `nucleo` \| `fts` |
| `nucleo_budget_mib` | `64` | fuzzy catalog memory cap; overflow falls back to FTS5 |

**`security`**

| key | default | meaning |
| --- | --- | --- |
| `scrypt_log_n` | `15` | scrypt N = 2^15 = 32 768 |
| `scrypt_r` / `scrypt_p` | `8` / `1` | scrypt parameters |
| `max_concurrent_kdf` | `4` | semaphore bounding scrypt CPU/RAM bursts |
| `session_ttl_days` | `30` | session lifetime |
| `login_rate_limit_per_min` | `10` | per-IP/username sliding window |
| `allow_registration` | `false` | opt-in self-service sign-up (`POST /api/v1/auth/register`); new accounts are role `user` with no library access |

**`ui`**

| key | default | meaning |
| --- | --- | --- |
| `default_theme` | `"dark"` | `dark` \| `light` \| `auto` |
| `color_spec` | `"dms"` | `dms` \| `2025` \| `2021` |
| `color_variant` | `"smart"` | `smart` \| `tonal_spot` \| `vibrant` \| `expressive` \| `neutral` |
| `color_contrast` | `0.4` | Material 3 contrast level |
| `dynamic_cover_color` | `true` | derive the palette from the work cover |
| `client_text_cache_mib` | `50` | browser IndexedDB text-only cache cap |

## First run: `/setup` and accounts

1. Start the server and open <http://127.0.0.1:8088/>.
2. While `accounts` is empty, the UI (and `GET /api/v1/setup`) exposes the
   one-time **admin creation** screen. There are **no default passwords**.
3. Creating the first administrator permanently locks `/setup`
   (`404`/`410` afterwards). The only way to re-run bootstrap is an empty
   `accounts` table on a fresh data directory.
4. Sign in at `/login`. Additional accounts are created from
   **Admin → Accounts**; each account (role, disabled flag, password reset)
   is scoped to the library roots granted through `account_library_access`.
5. Each account has isolated reading progress, bookmarks, collections,
   history, preferences and library-root access. The administrator account
   can scan libraries, manage accounts and view diagnostics.

There is **no password recovery flow** by design: the server never stores a
password it could hand back. An administrator resets a forgotten password
from the admin console.

### Recovering a locked-out administrator

`POST /api/v1/auth/login` deliberately returns the same `401 unauthorized`
for a disabled account as for a wrong password, so a disabled account cannot
be probed from the sign-in form (the web page says *Invalid username or
password*; a disabled state is never exposed as `403`). The admin API also
refuses to disable or demote the last active administrator.

If the only administrator was disabled, demoted or restored from a bad
backup outside the API, recover from the host:

```sh
luthesca-server --config /etc/luthesca/env.yaml --recover-admin rPlakama
```

The command re-enables and re-promotes the named account (case-insensitive),
revokes its sessions, checkpoints `library.db` and exits without serving
HTTP. It does **not** reset the password; sign in with the existing
credentials. It is safe to run while the server is running (the recovered
account works on the next sign-in) or while it is stopped; with the NixOS
module, invoke the built binary as the service user (or stop the unit first
if your storage backend requires exclusive access).

## Self-service registration

Registration is **off by default**. Opt in explicitly:

```yaml
security:
  allow_registration: true
```

or, for container/NixOS deployments,
`LUTHESCA_SECURITY_ALLOW_REGISTRATION=true`.

When enabled, `POST /api/v1/auth/register` accepts
`{"username", "password", "display_name"?}` and creates *one* account:

- the same username, display-name and password policy as `/setup` applies
  (usernames are compared **case-insensitively**, so `Alice` and `alice` are
  the same account);
- the new account always has role `user`, is active, and starts with **no
  library access** — an administrator must grant library roots in
  **Admin → Accounts** before the account can read anything;
- the endpoint is public but rides the normal browser boundary: cross-origin
  requests are rejected (`403 cross_origin_blocked`), attempts are rate
  limited per client IP (`429 rate_limited`), and the successful response
  logs the account in immediately (`201` + session cookie + CSRF token);
- while no administrator exists the endpoint returns
  `409 setup_required` — run `/setup` first.

`GET /api/v1/setup` reports `registration_enabled`, which is true only when
`security.allow_registration` is on **and** an administrator already exists.
The admin console remains the management surface: deleting accounts, resetting
passwords, disabling sign-in and granting libraries are administrator-only.
Keep the default (`false`) unless the UI is reachable only by the intended
audience (e.g. a trusted LAN behind the TLS reverse proxy); anyone who can
load the same-origin UI can create an account, and sign-up does not verify an
e-mail address or an invite token.

## Library roots and scanning

A library root is a directory (or a small group of directories) the scanner
indexes as one library for one media family. Roots can be added in two ways:

- **Declaratively in `env.yaml`** (`scanner.libraries`) — re-applied on every
  start and therefore read-only in the web UI (see "Declarative roots" below).
- **From the web UI** — an administrator adds them at runtime under
  **Admin → Libraries & Scanner → Add library**; they are stored in
  `library.db` and **persist across restarts without editing `env.yaml`**
  (see "Adding or changing a library root later").

Declarative configuration looks like this:

```yaml
scanner:
  libraries:
    - id: "manga-main"
      name: "Manga Library"
      media_type: "manga"        # "manga" | "novel" | "book"
      paths:
        - "/srv/library/manga"
    - id: "novels-main"
      name: "Novels"
      media_type: "novel"
      paths:
        - "/srv/library/novels"
```

- `id` is stable and appears in the API/UI; renaming the display name is safe,
  changing `id` creates a new library.
- Every path must exist and be readable by the service user. A physical root
  may be shared by several accounts; access is filtered per account through
  `account_library_access`.
- **Symlinks are never followed** (`follow_symlinks: false` is the only safe
  setting): inside a root, symlinks that escape the canonical root are
  rejected, closing the “symlink to `/etc/shadow`” hole.
- Media detection is content-first, extension-aware: archives (CBZ/CBR/CB7/
  CBT/zip/rar/7z/tar), loose image folders, PDF/XPS/OXPS, DjVu, EPUB/EPUB-FXL,
  FB2/FB2.zip, MOBI/AZW/AZW3/KF8, HTML/Markdown/TXT, DOCX/ODT and RTF.
- Scans are incremental: a `(inode, size, mtime_ns)` stat gate skips unchanged
  files, and missing works are removed only after the root is verified healthy.
- UI-managed roots are validated before they are stored: every path must be
  absolute, exist, be a readable directory and resolve to a canonical path
  that is **not** inside the server's `storage.data_dir`, `storage.cache_dir`
  or `storage.covers_dir`; duplicate paths and the filesystem root `/` are
  rejected. An `enabled: false` UI root is hidden from the catalog/search
  views and the scan candidate set, but keeps its catalogue rows.

### File metadata, series grouping and covers

Luthesca fills catalogue entries from the files themselves (no external
metadata service):

- **ComicInfo.xml** in CBZ/CBR/CB7/CBT archives: title, series, number,
  volume, writer (author), summary, genre/tags and language.
- **EPUB OPF**: title, creators, language, description (summary), subjects
  (tags), `calibre:series` / `series_index` / `belongs-to-collection`, and
  the declared cover; a first-image fallback covers books without one.
- **PDF** Info dictionary (title/author) plus page counts from MuPDF.
- **Folder and filename fallbacks** (only where the container declares
  nothing): mangas are grouped by their series folder (`mangas/<Series>/…`)
  and novels likewise; folder names are cleaned of release/year tags;
  volume/chapter order is parsed from filenames (`Vol.`/`Volume`/`vNN`/
  `Chapter`/`Capítulo`/bare trailing number/decimal suffixes). Container
  metadata always wins; authors, summaries and languages are never invented.
- **Covers**: embedded EPUB cover, CBZ/CBR first page (bounded extraction at
  scan time, ~55 ms per CBR on average), PDF page 1; covers above the
  8192 px pre-decode cap are skipped rather than risking memory.
- **Series**: rows are created per library/title from metadata or folder
  fallback, enriched with author/summary/cover when available, and can be
  browsed at `/series` and `/series/{id}`, or the library can be sorted by
  series. The chapter list of a text work contains the materialized readable
  chapters; `chapter_count` is the raw HTML-spine count, and the UI shows a
  “source index” hint only when the two differ (image-only front/back
  matter).

### Catalog API (used by the UI)

Authenticated like the rest of the app; per-account library ACLs apply.
Invisible series are reported as `404`; work/media endpoints for libraries the
account cannot read answer `403`.

- `GET /api/v1/libraries` — enabled roots visible to the account (catalog
  shape: no host paths, no `configured`/`created_at` fields)
- `GET /api/v1/works?library_id=&media_type=&tag=&sort=title|added|updated|series&cursor=&limit=`
- `GET /api/v1/works/{id}`, `GET /api/v1/works/{id}/cover`,
  `GET /api/v1/works/{id}/pages/{idx}`, `GET /api/v1/works/{id}/chapters/{idx}`
- `GET /api/v1/series?cursor=&limit=`,
  `GET /api/v1/series/{id}?cursor=&limit=`

Admin library management (admin role only; every mutating call needs the
session cookie, the `X-Luthesca-CSRF` token and a same-origin `Origin`; errors
use the usual `{"error":{"code","message"}}` envelope):

- `GET /api/v1/admin/libraries` →
  `{"libraries":[{id,name,media_type,paths:[…],enabled,configured,created_at,last_scan_at,last_scan_ms,work_count}],"total":N}`
  ordered by name/id. Only this admin route exposes `paths`.
- `POST /api/v1/admin/libraries` body
  `{"id":optional,"name":"…","media_type":"manga|novel|book","paths":["/abs/dir",…]}`
  → `201 {"library":{…}}`. Without `id`, a unique slug is derived from `name`
  (`-2`, `-3`, … on a clash).
- `PATCH /api/v1/admin/libraries/{id}` body any of
  `{"name"?,"media_type"?,"paths"?,"enabled"?}` → `200 {"library":{…}}`.
  The id is immutable (`scanner.libraries`-derived ids answer
  `409 configured_library`).
- `DELETE /api/v1/admin/libraries/{id}` →
  `200 {"deleted":true,"works_removed":N}` (catalogue rows are removed,
  **files are never touched**); configured ids → `409 configured_library`,
  missing ids → `404 not_found`.

Validation failures are `400` with `invalid_library` (id/name/media type/path
list shape) or `invalid_library_path` (a specific path failed the filesystem
checks); a taken id is `409 library_exists`. These paths are canonicalized and
the server's own data/cache/covers directories are rejected, so a web session
cannot point the scanner at the database or cache.

### Adding or changing a library root later

Library roots are no longer locked to `env.yaml`: an administrator can add,
edit, disable and delete roots from the web UI while the server runs. There
are two ownership modes, and the UI shows both in
**Admin → Libraries & Scanner**:

- **UI-managed** (stored in `library.db`): editable/deletable from the admin
  console, survives restarts, no `env.yaml` entry needed.
- **Configured** (`configured: true`, declared in `scanner.libraries`):
  declarative and read-only in the UI. `PATCH`/`DELETE` answer
  `409 configured_library`; change them in `env.yaml` (or the NixOS module
  options) and restart. At every start the declarative definition wins:
  `name`, `paths` and `enabled` are re-applied (a manually disabled configured
  root is re-enabled).

#### Add a root from the web UI (recommended)

1. Sign in as an administrator and open **Admin → Libraries & Scanner → Add
   library**. Enter a display name (1–120 characters), pick the media family
   (`manga`, `novel` or `book`) and one or more absolute paths (1–16). Each
   path must already exist, be a directory and be readable by the service user
   (`luthesca` by default). The root path itself is canonicalized (a symlink is
   stored as its target); symlinks **inside** the root are still never
   followed. Paths inside the server's data/cache/covers directories,
   duplicate paths and `/` are rejected.
2. Click **Add**. Without an explicit id the server derives a URL-safe slug
   from the name (`-2`, `-3`, … when it is already taken); the id is
   immutable afterwards. The new library appears in the list with
   `configured: false` and `work_count: 0`.
3. Trigger a scan: **Scan All** or the per-library scan action (API:
   `POST /api/v1/admin/scan` or `POST /api/v1/admin/scan?library_id=<id>`).
   The new works then appear in the catalog, search and series views, and the
   admin list's `work_count`/`last_scan_*` fields update.
4. Per-account access: an **admin account sees every enabled library
   automatically**. Other accounts only see libraries explicitly granted to
   them: **Admin → Accounts → (row) Libraries** (or
   `PATCH /api/v1/admin/accounts/{id}` with the library ids).

Editing a UI-managed root (name, media family, path list) has the same
validation and no restart; the id cannot change. Disabling it hides the
library — and its works — from the catalog and search listings and removes it
from the scan candidate set, while its catalogue rows stay in the database so
re-enabling restores them immediately.

#### Delete a UI-managed root (destructive, never touches files)

**Admin → Libraries & Scanner → (row) Delete** (API:
`DELETE /api/v1/admin/libraries/{id}`) removes the root row in one
transaction. The foreign-key cascade also removes the library's works,
series, chapters, tag links, per-account reading progress/bookmarks/
collections/read history and access grants, and the search projection is
cleared; the response reports how many works were removed
(`{"deleted":true,"works_removed":N}`). **The directories and files on disk
are never touched.** Re-adding the same path later starts from an empty
catalogue: a new scan rediscovers the files, but the removed reading progress
and user state are not restored. Configured (`env.yaml`) roots cannot be
deleted this way; remove them from the configuration instead.

#### Declarative `env.yaml` roots (NixOS module / immutable deployments)

The `scanner.libraries` configuration shown earlier is still fully supported
and is applied at startup:

1. Edit the configuration (or the NixOS module options under "Running on
   NixOS") and add/change the `scanner.libraries` entries.
2. Apply it: `systemctl restart luthesca` (or `nixos-rebuild switch` when
   using the NixOS module). The server does **not** scan automatically at
   startup: trigger a scan from **Admin → Libraries & Scanner** (Scan All or
   the per-library action) after the restart.
3. Configure per-account grants as in step 4 above.

Removing a configured root from `env.yaml` does **not** delete its row from
`library.db`; after the next restart it is simply no longer marked
`configured` and becomes editable/deletable in the UI. Adding a configured
entry whose id matches an existing UI-managed root takes the id over (the
declarative name/paths/enabled win).

The old workaround — ask the operator to edit `env.yaml` and restart — is
therefore only needed for declarative roots; adding a path to an existing
library is available directly under **Admin → Libraries & Scanner**.

### Re-homing after library changes

When a file that is already catalogued now belongs to a **different library**
(or the library's media type changed), the next scan does not skip it as
"unchanged": it re-inspects the work, keeps the same `works.id` (so reading
progress, bookmarks, tags and collections survive) and updates its
`library_id`/`media_type`/series to the newly configured owner. Only roots
that are part of the scan are re-homed; unrelated libraries are untouched.
For nested roots the most specific configured root wins.

Typical migration: you previously indexed `/media/literature` as one `book`
library and now declare `Mangas` (manga) and `Novels` (novel) sub-roots.
Run a scan for the typed libraries (or Scan All), then **disable** the old
`book` library in the admin UI — do not delete it before the scan, and avoid
running a scan scoped to the old library afterwards, because that scan is
authoritative for its roots and would move the works back. Two libraries
configured with the *exact same* canonical root are order-dependent (the
first id wins for full scans); use one root per library.

### Triggering and reading a scan

- Scans are operator-triggered: **Admin → Libraries & Scanner → Scan All**
  (or a per-library split-button action) starts one; `min_scan_interval_secs`
  debounces repeated requests. The server does not scan at startup.
- `SIGHUP` starts the same graceful drain + WAL checkpoint shutdown as
  `SIGTERM`/`SIGINT`; it does not trigger a scan.
- Live progress is streamed over SSE (`GET /api/v1/events`): `discovered`,
  `updated`, `thumbnails`, `errors`, `elapsed_ms`, plus a terminal completion
  event. The admin card shows the same numbers with an M3 wavy progress
  indicator and a wall-clock elapsed time that ticks while the scan runs.
- **How much has been done?** Discovery (`fd` walking the roots) has no known
  total, so it streams a growing *files found* count with an indeterminate
  progress bar (`discovering · 1,234 files found · 12s`). Once discovery
  finishes, the total is known and the stat/extract/commit stages stream
  `processed/total (percent%)` with a determinate bar; very large archives can
  leave the extraction bar paused between events, which is normal.

### Scan diagnostics

What to look at when a scan seems wrong:

- **`discovered`/`updated`/`errors`** in the admin scan card or SSE. `errors`
  counts unreadable entries (permissions, corrupt archives, decode failures);
  the scan continues instead of aborting.
- **`raster_images`** in `GET /api/v1/admin/diagnostics` (`scan.last`) counts
  loose raster art that was discovered but intentionally not catalogued (no
  image-folder grouping); `non_media` keeps its archive-classification
  meaning.
- **Empty-root guard** — if a configured root returns 0 files (unmounted,
  typo, permission loss), the scan aborts **without pruning** works and
  surfaces a warning. Fix the mount/permissions, then rescan. This is
  intentional: a transient empty mount must never wipe the catalog.
- **Progress looks jumpy / the wave restarts** — `fd` streams paths, so the
  total is unknown up front and the UI shows “discovered so far”; archive
  unpacking/thumbnailing runs in a later stage (indeterminate wave). A
  An admin-triggered scan restarts an incremental pass, which can reset
  counters.
- **Scan crawls while reading** — worker threads and the scan SQLite pool are
  deliberately demoted to `SCHED_IDLE` + `IOPRIO_CLASS_IDLE`, so interactive
  page reads always win. A huge first scan can take a while; that is expected.
- **`fd` missing** — the server reports the spawn error in the scan event; set
  `scanner.fd_bin` to an absolute path or run inside the Nix dev shell/module,
  which provide `fd`.

### Reader page/chapter caches

Fixed-page and text readers reuse bounded, version-keyed parse caches instead
of re-probing containers on every request (128 archive probes / 32 MiB and 64
EPUB skeletons / 8 MiB by default; key = path + size + mtime). The first read
of a work after a server restart is a normal full parse; any file
rewrite/mtime change invalidates the cached entry automatically. These caches
explain the low steady-state page/chapter latency measured on the real
collection; see `docs/moontier/verification-report.md`.

## Backup, WAL and durability

### Where the data lives

| path | contents | backup? |
| --- | --- | --- |
| `<data_dir>/library.db` | catalog, accounts, progress, bookmarks, sessions | **yes** |
| `<data_dir>/library.db-wal` | SQLite WAL (normally truncated on clean stop) | while running, with care |
| `<data_dir>/media.db` | covers, palette seeds, archive offsets | **yes** |
| `<data_dir>/key` | 32-byte AES key (`0600`) | **yes, secret** |
| `<cache_dir>/` | covers, unpacked archives, PDF tiles | no (rebuildable) |
| `env.yaml` | configuration (no secrets until external connectors exist) | yes |

### WAL / fsync semantics (why a clean stop matters)

Luthesca commits every mutation immediately to SQLite in WAL mode with
`synchronous=NORMAL` and `wal_autocheckpoint=0`, so reads never wait for a
disk flush. A separate `FsyncBatcher`:

- every `write_batch.fsync_interval_secs` (20 s) runs
  `PRAGMA wal_checkpoint(PASSIVE)` — flushing and fsyncing WAL frames —
  and skips the disk wakeup entirely when nothing was written
  (`idle_skip_checkpoint`);
- if `-wal` grows past `write_batch.max_wal_mib` (16 MiB), escalates to
  `PRAGMA wal_checkpoint(RESTART)` so readers can never hold the WAL back
  indefinitely;
- on `SIGTERM`/`SIGINT` (systemd stop, host poweroff) drains HTTP requests,
  cancels a running scan safely, then runs
  `PRAGMA wal_checkpoint(TRUNCATE)` on both databases — `-wal` becomes `0`
  bytes — followed by `PRAGMA optimize` and ordered pool close.

Durability matrix:

| event | database integrity | worst-case data loss |
| --- | --- | --- |
| graceful stop (`systemctl stop`, SIGTERM/SIGINT) | consistent, WAL truncated to 0 B | **none** |
| process crash / OOM / SIGKILL | consistent, OS page cache still holds `-wal`; recovered on next open | **none** |
| sudden power cut (no UPS) | consistent (WAL checksums prevent corruption) | up to `fsync_interval_secs` (20 s) of the very latest writes; `0 s` if `fsync_interval_secs: 0` |

A non-empty `-wal` file at rest is normal after a crash and is replayed on
startup. Do not delete `-wal` files by hand.

### Backup (cold, recommended)

```sh
systemctl stop luthesca
# wait for the graceful checkpoint to finish (TimeoutStopSec=30 covers it)
test ! -s /var/lib/luthesca/library.db-wal && test ! -s /var/lib/luthesca/media.db-wal
tar -C /var/lib -cJf luthesca-data-$(date +%F).tar.xz luthesca
# optional, rebuildable: /var/cache/luthesca
systemctl start luthesca
```

- Back up the **whole data directory including `key`**. A database without
  the key cannot decrypt stored sessions or future external credentials; lose
  the key and you re-import/re-authenticate, while the catalog and reading
  progress survive.
- Treat the archive as being as sensitive as every account: it contains
  session ciphertexts and password hashes.
- Preserve ownership and modes when restoring (`key` `0600`, data dir `0700`,
  service user).
- Hot copies of `library.db` while the server runs are unreliable with
  `wal_autocheckpoint=0`; if you cannot stop the service, use SQLite's own
  online backup (`sqlite3 library.db ".backup '/backup/library.db'"`) and
  stop to copy `key`. Restoring such a hot copy is consistent, but any writes
  after the snapshot are naturally lost.

### Restore

```sh
systemctl stop luthesca
mv /var/lib/luthesca /var/lib/luthesca.old
tar -C /var/lib -xJf luthesca-data-YYYY-MM-DD.tar.xz
chown -R luthesca:luthesca /var/lib/luthesca
chmod 700 /var/lib/luthesca
chmod 600 /var/lib/luthesca/key
systemctl start luthesca
```

Migrations are forward-only and run automatically at startup; restoring an
older data directory is safe because the next start re-applies pending
migrations. Do not restore a newer data directory into an older binary.

## Running on NixOS

The flake exposes a hardened module (`server/nix/module.nix`) with
`services.luthesca`:

```nix
{
  inputs.luthesca.url = "github:rPlakama/lusthesca";  # or a local path/git ref
  # ...
  imports = [ inputs.luthesca.nixosModules.default ];

  services.luthesca = {
    enable = true;
    dataDir = "/var/lib/luthesca";
    cacheDir = "/var/cache/luthesca";
    port = 8088;
    openFirewall = false;                  # keep loopback-only behind a proxy
    libraryRoots = [ "/srv/library" ];     # ReadOnlyPaths in the systemd unit
  };
  # authoritative option set (verified in the NixOS VM checks):
  # nixos-option services.luthesca
}
```

To manage libraries **from the web UI** instead of declaring them in Nix,
turn on imperative mode. The module then generates a config with no library
roots and rejects declarative library configuration at evaluation time:

```nix
services.luthesca = {
  enable = true;
  imperative = true;        # or the alias: settings.imperative = true;
  port = 8088;
  openFirewall = false;
  # libraryRoots / settings.scanner.libraries / configFile must all stay
  # empty/null in this mode; roots are added at runtime under
  # Admin -> Libraries & Scanner and stored in library.db (they survive
  # restarts and nixos-rebuild). Port/firewall/dataDir/cacheDir and other
  # system options remain available.
};
```

When `imperative = true`, `nix flake check` also verifies that declaring
`libraryRoots`, `settings.scanner.libraries` or a hand-written `configFile`
fails the module's assertions with an actionable message, and that the
generated `env.yaml` contains no libraries and no `imperative` key. The
`settings.imperative` alias must be a boolean when set; both spellings are
OR-ed.

Imperative mode is an **evaluation-time guardrail over module options**, not a
runtime lock: environment overrides (`LUTHESCA_SCANNER_LIBRARIES`), systemd
drop-ins or a hand-edited `env.yaml` can still inject declarative roots into
the server. Keep those out of imperative deployments and use the web UI for
library management.

### Settings syntax checking

`services.luthesca.settings` is validated at **evaluation time** against the
typed `env.yaml` schema: top-level sections, their fields, and
`scanner.libraries[]` entry fields are checked, so a typo such as
`settings.librar` or `settings.scanner.libaries` fails `nixos-rebuild` with an
actionable message instead of deploying a service that crash-loops on the
server's `unknown field` error. The reserved module keys `settings.imperative`
and `settings.library` are handled separately and are not serialized.
Value/type validation (ports, paths, enums, …) still happens in the server when
it loads the configuration; `nix flake check` covers the syntax contract with
the `module-settings-syntax` check. The syntax check also runs when
`configFile` is set (that option makes the generated `settings` ignorable, but
a stale typo still fails the build instead of silently rotting).

### Declarative libraries by content type (attribute set)

As an alternative to the flat `libraryRoots` list (or in addition to it), the
module accepts named libraries as an attribute set under `settings.library`.
`settings.library` and `libraryRoots` may be combined; `settings.scanner.libraries`
(the raw env.yaml override) must not be combined with either, because it
replaces the generated library list (the module rejects that combination).
Each attribute is one library: the attribute name is its display name, and the
value declares one or more paths plus optionally the media type/id:

```nix
services.luthesca.settings.library = {
  # name + path; media type falls back to `libraryMediaType` (default "book")
  Mangas = "/media/literature/mangas";

  # explicit media type for a mixed collection
  Novels = { type = "novel"; path = "/media/literature/novels"; };
  Books = { type = "book"; paths = [ "/mnt/books/a" "/mnt/books/b" ]; };

  # optional id override and pretty display name
  Comics = {
    id = "comics";
    name = "Comics (Ongoing)";
    type = "manga";
    paths = [ "/media/literature/comics" ];
  };
};
```

- `type` (aliases: `media_type`, `mediaType`) is `manga`, `novel` or `book`
  (plural spellings accepted) and defaults to `libraryMediaType`.
- `path` (string) or `paths` (list of strings) declares the directory roots;
  a bare string/list value is shorthand for `{ path = …; }` / `{ paths = …; }`.
  When both are present, `paths` wins.
- `id` is optional; otherwise it is slugged from the attribute name (ASCII
  alphanumerics are kept, other characters become `-`; a name without ASCII
  alphanumerics slugs to `library`, so set `id` explicitly for such names).
  `name` overrides the display name (attribute key) inside the UI.
- Paths are declared as strings (absolute host paths), are validated at eval
  time (absolute, not `/`, not under `/home`, not inside `dataDir`) and checked
  for existence in `preStart`, exactly like `libraryRoots`. The generated
  `scanner.libraries` entries and the systemd `ReadOnlyPaths` cover
  `libraryRoots` plus `settings.library` (the raw `settings.scanner.libraries`
  override is intentionally excluded — see above).
- `settings.library` is a module convenience, **not** an `env.yaml` key, and is
  not serialized. `imperative = true` forbids it (libraries are then added in
  the web UI), and invalid values/colliding slugs fail the module assertions
  with a message naming the offending attribute (malformed nested values are
  reported as assertions, never as Nix evaluation errors).
- `nix flake check` includes a `module-libraries` contract check for all value
  forms, the type aliases, generated YAML entries/ReadOnlyPaths and the
  rejection cases.

What the module does (matching the hardening profile):

- runs a dedicated `luthesca` system user/group with `UMask=0077`;
- `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`,
  `NoNewPrivileges=true`;
- `ReadWritePaths=[dataDir cacheDir]` and `ReadOnlyPaths=[all declared library roots]`,
  so a compromised server cannot modify your library;
- `TimeoutStopSec=30`, which is what guarantees the final WAL
  `checkpoint(TRUNCATE)` on `systemctl stop` / host poweroff;
- configuration via the module’s environment/options (or point it at
  `/etc/luthesca/env.yaml`); the key lives under the state directory.

The module and its systemd hardening are verified in CI: `nix flake check`
runs both NixOS VM checks, which boot `luthesca.service`, pass `/health`, serve
the UI, and confirm that a clean `systemctl stop` truncates both `-wal` files
to 0 bytes; `nix build .#default` builds the packaged server binary.

`.env`/environment overrides work with the module, but `LUTHESCA_KEY_FILE` and
`LUTHESCA_CONFIG` are deliberately not settable from an untrusted `.env`.

### Non-NixOS systemd unit (manual)

```ini
[Unit]
Description=Luthesca library server
After=network.target

[Service]
User=luthesca
Group=luthesca
UMask=0077
Environment=LUTHESCA_CONFIG=/etc/luthesca/env.yaml
ExecStart=/usr/local/bin/luthesca-server
Restart=on-failure
TimeoutStopSec=30
StateDirectory=luthesca
CacheDirectory=luthesca
ReadWritePaths=/var/lib/luthesca /var/cache/luthesca
ReadOnlyPaths=/srv/library
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
```

`systemctl stop` sends `SIGTERM`; the drain + checkpoint sequence usually
finishes well inside the 30 s stop timeout. `SIGHUP` and `SIGINT` are treated
like `SIGTERM` (graceful shutdown), not as a rescan trigger.

## Security notes

- **Key file:** `<data_dir>/key` is 32 bytes of CSPRNG output, hex-encoded,
  created atomically with `O_CREAT|O_EXCL` (never overwritten) and mode
  `0600`, then `fsync`ed. The parent directory must be a real directory,
  owned by the effective user, and not group/world-writable; the server
  refuses to run on permission drift and never silently `chmod`s it.
  Backups of the key are as sensitive as the accounts.
- **No password custody:** passwords are hashed with OpenSSL `scrypt`
  (`N=32768, r=8, p=1`) and a per-account 16-byte CSPRNG salt, verified in
  constant time. The plaintext password is never persisted, logged or
  recoverable. KDF work is bounded by `max_concurrent_kdf`, and unknown
  usernames still run a dummy verify to avoid user-enumeration timing.
- **Sessions:** `HttpOnly; SameSite=Lax; Secure` cookies, a CSRF token
  (`X-Luthesca-CSRF`), `Origin`/`Sec-Fetch-Site` checks on state-changing
  requests, and a per-IP/username login rate limit. `POST /auth/login` skips
  only the cookie-bound CSRF check so a stale tab can sign in/switch accounts;
  it still passes the full `Origin`/`Sec-Fetch-Site` guard.
- **Self-service registration:** **off by default** (`security.allow_registration`).
  When enabled, sign-ups are same-origin only, per-IP rate limited, and every
  new account is role `user` with no library access until an administrator
  grants roots. Keep it off unless the same-origin UI is reachable only by the
  intended audience; there is no e-mail verification or invite token.
- **Redaction:** secret-bearing values use a `SecretString` wrapper whose
  `Debug`/`Display` emit `[redacted]`; logs and diagnostics never print
  passwords, tokens, session ciphertexts or provider keys.
- **Config file:** see [File security (S5)](#file-security-s5). `key_file`
  cannot be set from a `.env`.
- **Network stance:** bind loopback by default. If you expose Luthesca, put
  it behind a TLS reverse proxy **and** set `server.trust_proxy: true` (only
  then are `X-Forwarded-*` honoured); `cookie_secure: "auto"` then marks the
  session cookie secure. Do not expose the plain HTTP port to the open
  internet.
- **Filesystem:** the NixOS unit runs with `ProtectHome=true` and the module
  asserts that `services.luthesca.libraryRoots` must not live under `/home`
  (such a root could never be scanned). Use `/srv` or another non-home mount
  point for libraries.

## Monitoring

- `GET /health` — liveness (`200 ok`); use it for systemd/proxy probes.
- **Admin → System & Batch Queue** — `/proc/self/smaps_rollup` RSS, SQLite
  pool stats, `-wal` size, `FsyncBatcher` last-checkpoint timestamp and a
  **Checkpoint (fsync) Now** button.
- `GET /api/v1/events` (SSE) — scan progress, checkpoint notices, shutdown
  events.
- Logs: `journalctl -u luthesca` on NixOS/systemd, otherwise stdout/stderr.
  (Use the Admin diagnostics panels; `SIGHUP` is a graceful-shutdown signal.)

## Troubleshooting

| symptom | likely cause | action |
| --- | --- | --- |
| `failed to spawn fd` / scan never starts | `fd` not installed or not on the service `PATH` | install it (dev shell/module do) or pin `scanner.fd_bin` to an absolute path |
| scan aborts with an empty-root warning | root unmounted, wrong path, permission lost | fix mount/permissions, then rescan; the guard intentionally refuses to prune |
| catalog lost works after a scan | never happens for the above: guard aborts instead | check the warning; restore the root and rescan |
| scan progress stays indeterminate | discovery has no known total, so the bar is indeterminate until `files_discovered`; extraction of very large archives can pause between events | watch the live *files found* count and elapsed time during discovery, then the `processed/total (percent%)` line; this is normal for large trees |
| scan is slow while reading pages | scan workers are demoted to `SCHED_IDLE`/`IOPRIO_CLASS_IDLE` by design | expected; first scans finish eventually, later scans are stat-gated |
| `io_uring_setup: EPERM/ENOSYS` in logs | kernel/container/seccomp blocks io_uring | none — the reader falls back to buffered reads automatically |
| `-wal` keeps growing past `max_wal_mib` | a long-lived reader holds back checkpoints; a filesystem is slow | check the admin card; the batcher escalates to `RESTART`; restart when convenient |
| `database is locked` / slow writes | filesystem stall or `busy_timeout_ms` too low | check disk health/NFS behaviour; keep DBs on local disk |
| startup: `key permission` / `directory is group- or world-writable` | modes changed or wrong owner | `chown luthesca:luthesca`, dir `0700`, key `0600`; never run with a shared world-writable data dir |
| startup: config rejected (symlink / owner / world-writable) | copied config with bad mode, or symlinked from a dotfiles repo | make it a regular file owned by the service user, mode `0600`/`0640` |
| startup: `unknown field` | typo in `env.yaml` | fix the key; strict parsing intentionally fails fast |
| `/setup` returns 404/410 | first admin already exists | expected; sign in at `/login`, use Admin → Accounts |
| login rate limited | too many attempts in the sliding window | wait out `login_rate_limit_per_min`; check for a brute-force source |
| session cookie missing / login loop behind a proxy | `trust_proxy`/`cookie_secure`/`base_url` misconfigured | set the public `base_url`, `trust_proxy: true` only behind your proxy, ideally TLS |
| sign-in fails with "This account is disabled" on an admin account (old web build) or "The server rejected this page's origin" | the login `POST` was rejected with `403 cross_origin_blocked` or `csrf_rejected`; that message was a mis-mapped 403, **not** a disabled account. Genuinely disabled accounts return `401` ("Invalid username or password") | update the server/web build; align `server.base_url` with the URL opened in the browser, set `trust_proxy: true` only behind a reverse proxy that forwards `X-Forwarded-Proto`/`Host`, and reload to refresh the CSRF token |
| only administrator disabled / demoted (locked out) | account state changed outside the admin API (direct SQLite edit, restored backup, old binary) | `luthesca-server --config <env.yaml> --recover-admin <username>` (see "Recovering a locked-out administrator") |
| port already in use | another service or a second instance | change `server.port`; never run two instances against one data dir |
| UI shows stale assets after upgrade | content-hashed immutable assets plus cached old shell | hard refresh once; assets are hash-addressed and safe to cache |
| `systemctl stop` takes long | draining 15 s and checkpointing a large WAL | wait; `TimeoutStopSec=30`; an external poweroff still recovers consistently |
| high RSS under load | mmap + caches + archive caches warm | inspect admin RSS, lower `unpacked_archive_cache_mib`/`pdf_tile_cache_mib`, restart |
| covers/thumbnails missing but files readable | cache dir wiped or unwritable | correct `cache_dir` permissions; covers regenerate on demand |
| library root under `/home` rejected by the module | hardened unit `ProtectHome=true`; `server/nix/module.nix` asserts home roots are unsupported | move the library to `/srv` or another non-home mount point |

## Upgrading

```sh
# pin/update the flake input, then:
nix flake update luthesca
nix build .#default
sudo nixos-rebuild switch        # NixOS module deployment
```

Stop the service before replacing the binary when possible (clean WAL
truncate), back up the data directory, start, and confirm `/health`. Schema
migrations are forward-only and applied on startup; a downgrade may need the
backup.

## Limitations (documented, not bugs)

- Linux only; there is no Windows/macOS support and no non-Nix build path.
- One server process per data directory (SQLite single-writer topology).
- Reading progress is per chapter/position; there is no OPDS or batch import
  in this milestone.
- The client caches **text only** (IndexedDB, novel/book chapters, TOC,
  metadata). Manga pages, PDF tiles and covers are never persisted in the
  browser, by design.
- No password recovery: an administrator must reset accounts.
- `references/` and initial implementation milestones are tracked in
  [`InitialIMPL.md`](../InitialIMPL.md); this guide describes the operator
  surface, not the build plan.
