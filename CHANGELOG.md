# Changelog

All notable changes to Luthesca are documented here. The project follows
semantic versioning once it leaves 0.x.

## Unreleased

### AO3 connection & FlareSolverr stability

- Reuse a persistent named FlareSolverr browser session across requests when
  the local solver supports sessions, lazy-recreating it if the daemon evicts
  or restarts, and disabling media/screenshot overhead in solver requests.
- Enforce the FlareSolverr hourly budget and cooldown gate before every solve,
  falling back immediately to direct HTTP instead of waiting; failed or
  challenged solves fall back once to the direct client with captured clearance.
- Only propagate Cloudflare clearance cookies whose domain matches the AO3
  host, clear stale clearance when no fresh matching cookies are returned, and
  drop clearance when a direct response is an edge challenge.
- Make AO3 login via FlareSolverr reset the browser session, retry once on a
  CSRF expiry with a fresh browser session, then fall back to direct login; reset
  the browser session after logout, cookie import, and direct login fallback.
- Continue to keep Luthesca a passive, non-crawler frontend: all solver use is
  user-action-driven or single-flight read-only, with no background crawling.

## 0.0.5

### AO3 bug fixes

- Treat restored `imported` AO3 sessions (loaded from encrypted SQLite cookies
  after a server restart) as signed in across the UI, eliminating the false
  "Browsing AO3 anonymously" banner and enabling lazy session validation in
  restricted-work access checks.
- Fixed AO3 tag browse & search sort column mapping so AO3's native column names
  (`revised_at`, `kudos_count`, `word_count`, etc.) are preserved instead of
  falling back to `_score` (which bypassed AO3's cache on `/tags/:tag/works` and
  caused timeouts/429s), and mapped numeric rating/warning/category IDs to AO3's
  dedicated filter fields.
- Excluded AO3 history entries from the Home page's local **Continue reading**
  shelf so AO3 works only appear in **Continue reading (AO3)** with proper
  `/ao3/read/:id/:chapter` resume links instead of broken `/works/:id` links.

## 0.0.4

### AO3: clickable tag hyperlinks & full Sort & Filter system

- Made every tag on AO3 work cards, Work Detail, Reader notes, and Fandoms/Tags
  a clickable SPA hyperlink (`/ao3/tags/:tag`) — including ratings, fandoms,
  archive warnings, relationships, characters, and freeform tags (clamped to
  12 visible chips with an inline `+N more` toggle) plus clickable author links.
- Added the dedicated `/ao3/tags/:tag` Tag Browse view (`GET /api/v1/ao3/tags/{tag}/works`)
  with AO3 canonical synonym redirect handling, unwrangled tag fallback to
  `/works/search`, live `#work-filters` Include/Exclude facet checkboxes with
  counts, live AO3 autocomplete chip inputs, batched "Sort and Filter" apply,
  URL query-param sync, and a "Cached only" offline toggle.
- Upgraded **Search & Browse** to the full AO3 Work Search form (with live
  autocomplete and kudos/hits/comments/bookmarks minimums) and **Cached
  Library** to an instant offline 2-column Sort & Filter sidebar backed by
  local `ao3.db` facets.

### AO3: autocomplete fix & full AO3Instance backend parity

- Fixed live AO3 autocomplete (`GET /api/v1/ao3/autocomplete`) to query AO3's
  `/autocomplete/{kind}.json` endpoint with 30-minute SQLite caching and a
  graceful offline fallback over locally cached tags.
- Completed remaining AO3Instance backend modules in `luthesca-ao3` and
  `luthesca-server`: AO3 Home/Dashboard modules (`/api/v1/ao3/home`), public
  site skins (`/api/v1/ao3/skins`), My Works & My Drafts lists, author work &
  chapter composer/editor/publish/delete routes (writes-gated + audited), and
  optional loopback-guarded FlareSolverr read-only fallback configurable from
  **Admin → External**.

## 0.0.3

### Optional AO3 integration (`luthesca-ao3`)

- Merged AO3Instance technologies into a dedicated `luthesca-ao3` workspace
  crate with a lazy-opened `ao3.db` (zero runtime or file overhead when
  disabled), multi-account AES-256-GCM encrypted cookie jars, request-spacing
  governor, HTML parsers, SSRF-guarded author-image cache, opt-in reader writes
  (kudos, comments post/reply/edit/delete, bookmarks create/edit/delete,
  subscribe, mark for later/read) with rate budgets and append-only audit log,
  and an enhanced in-reader translation engine (sliding-window context,
  metadata glossary injection, strict inline HTML tag preservation, preset
  tuning for hosted LLMs and local MT models, 429 backoff, refusal detection,
  and SSE progress streaming).
- Added the **Admin → External** tab with the master **Enable AO3** toggle
  (live activation via SSE without restart), Reader Writes toggle, upstream &
  safety controls, translation policy & optional Admin default engine, and live
  AO3 diagnostics.
- Added the dynamic **AO3** sidebar entry (Archiver icon), AO3 Hub (Cached
  Library, live Search & Sort/Filter, Fandoms & Tags, My Lists, Session login,
  Audit Log), AO3 Work Detail, and Luthesca novel reader AO3 overlay (author
  notes, comments drawer, gated writes, and translation).
- Added a dedicated horizontal **Continue reading (AO3)** shelf on Home,
  **Series / Individual Works / AO3** scope filter chips in Global Search
  (local cached AO3 FTS5 only), and AO3 badges/routing in History and
  Collections.

### Novel reader, Home shelves & Reading history

- Client WebAssembly Canvas2D paginated novel reader with scan-time zstd
  chapter cache (`media.db`), line-snapped pagination, leaf-block progress
  anchoring, sticky completion, and reader navigation fixes.
- Replaced Home vertical grids with single-row horizontal scrolling shelves
  (**Continue reading** and **Recently added**).
- Added full reading history API, recording, and UI (`/history`).

### Scanner: re-home works when their library/media type changes

- Incremental scans now re-inspect already-catalogued files whose owning
  library changed (or whose library media type changed) instead of
  stat-gate-skipping them, while keeping the same `works.id` so progress,
  bookmarks, tags and collections survive. This fixes the case where an
  earlier `book`-typed library kept every work after declaring typed
  Mangas/Novels roots, leaving all badges "Book". The most specific configured
  root wins for nested roots; only roots in the current scan are touched.

### Web UI: per-library separation

- The navigation drawer now has a **Libraries** group (heading, "All works" and
  one entry per configured/granted library) linking to
  `/library?library=<id>`; rail/bottom navigation stay fixed. The library view
  gets a library-aware heading/subtitle/document title, a compact library
  selector chip row (mobile-friendly), library-scoped paging, media-type chips
  narrowed to the selected library's type, sort preservation across library
  switches, and a graceful fallback for unknown `?library=` ids.
- Fixed a real filter bug: the library view passed `library_id`/`media_type`
  snake_case keys to `api.works.list`, which expects camelCase and maps to the
  frozen query names — so the filters were silently ignored and every view
  showed the global catalog. Library/media filters are now actually sent.

### NixOS module: settings syntax validation

- The module now checks `services.luthesca.settings` keys at evaluation time
  against the typed `env.yaml` schema (sections, fields and
  `scanner.libraries[]` entry fields). Unknown keys such as
  `settings.librar`/`settings.scanner.libaries`, non-attrset sections and
  misspelled library entry fields fail the build with a message listing the
  allowed keys, instead of deploying a service that exits at startup with the
  server's `unknown field` serde error. Reserved module keys
  (`settings.imperative`, `settings.library`) are handled separately and are
  not serialized. New `module-settings-syntax` flake contract check covers the
  positive and rejection cases.

### NixOS module: declarative libraries by content type

- `services.luthesca.settings.library` accepts a named attribute set of
  libraries instead of the flat `libraryRoots` list, mirroring content-type
  libraries such as Kavita's Novels/Books/Manga shelves:
  `{ Mangas = "/media/literature/mangas"; Novels = { type = "novel"; path = "…"; }; Books = { type = "book"; paths = [ … ]; }; }`.
  The attribute name is the display name, the id is slugged (overridable),
  media type is declarable per library (plural aliases accepted, defaults to
  `libraryMediaType`), and all value forms are validated at eval time —
  malformed values produce actionable assertions rather than Nix evaluation
  errors — with `ReadOnlyPaths`/`preStart` covering `libraryRoots` plus
  `settings.library`. It may be combined with `libraryRoots`, not with the raw
  `settings.scanner.libraries` override (rejected); imperative mode forbids it.
  It is a module convenience, not an `env.yaml` key. Covered by a new
  `module-libraries` flake check.

## 0.0.2 — "Polish"

### Scanner progress

- The admin scanner HUD now answers "how much?" during the long `fd` walk: the
  server streams discovery counts (`stage_progress {stage:"discover",
  processed:<files found>, total:0}`) immediately, roughly five times a second,
  so the panel shows a growing *files found* count instead of a dead
  "Scanning…" line, and the elapsed time ticks every second while the scan
  runs. Once discovery finishes, the existing determinate
  `processed/total (percent%)` extraction/commit progress and the wavy M3 bar
  are unchanged; the discovery bar stays honestly indeterminate with
  scan-specific ARIA text (no fabricated percentage).
- Scan HUD polish: the determinate extraction bar clears the
  indeterminate classes/wavy animation; a `total=0` stage after a completed
  scan no longer keeps a stale 100 %; the idle Admin card announces
  "No scan running"; sign-out stops the elapsed ticker and hides the HUD;
  completion settles the last-scan line with no stale ticker.

## 0.0.1 — "a blazing fast library, init."

First release. Luthesca is a Linux-only, Nix-first self-hosted library and
reader for mangas, novels and books: one self-contained server binary with the
Material 3 web UI embedded, SQLite storage, no bundler, no npm, no external
services.

### Library and formats

- Multi-account library with per-account library-root ACLs and isolated
  progress/bookmarks/collections/history; first-run `/setup` admin bootstrap
  (no default passwords) and optional config-gated self-service registration.
- Manga/archive formats: CBZ/ZIP, CBR/RAR, CB7/7z, CBT/TAR and loose image
  folders; fixed-page PDF/XPS/OXPS and DjVu; reflowable novels/books: EPUB
  2/3, EPUB fixed-layout, FB2/FB2.zip, MOBI/AZW/AZW3/KF8, HTML, Markdown, TXT,
  DOCX, ODT and RTF (sanitized through `ammonia`).
- Metadata read from the files themselves: ComicInfo.xml (title/series/
  number/volume/writer/summary/genre/language), EPUB OPF (title/creators/
  language/description/subjects/calibre series/cover), PDF info and page
  counts; folder-derived series, filename-derived volume/chapter order and
  cleaned filename-title fallbacks only fill gaps — container metadata always
  wins.
- Covers from embedded art, archive first page, PDF page 1 and EPUB images,
  with a bounded decode pipeline; series rows are enriched with author,
  summary and cover.
- `chapter_count` is the raw HTML-spine count; the chapter list holds the
  readable chapters (image-only front/back matter is documented).
- Incremental scanner with a stat gate, empty-root abort guard, non-media
  skipping and a per-library scan report.

### Web UI and readers

- Material You 3 / M3 Expressive responsive shell (bottom navigation ↔ rail ↔
  expanded drawer), light/dark/system and cover-adaptive dynamic color, full
  keyboard/ARIA support.
- Manga/PDF canvas reader and novel reader (paginator, TOC, in-chapter search,
  reading presets, progress persistence, offline text cache); covers,
  progress, bookmarks, collections and history.
- Library grid (virtualized), series browsing (index + ordered series detail),
  hybrid search, admin console (accounts/grants, scan HUD, diagnostics, WAL
  checkpoint, library management: add/edit/delete roots from the UI, including
  path validation and env.yaml-managed read-only roots).
- Deep-dived against the official Material 3 guidance with real niri
  screenshots; see `docs/ui-audit/report.md`.

### Nix and operations

- Flake-first: reproducible package, dev shell, CI gates and a hardened NixOS
  module (`services.luthesca`) with systemd sandboxing, `StateDirectory`/
  `CacheDirectory`, read-only library roots, clean-stop WAL truncation and
  VM checks.
- NixOS module options for `enable`, `port`, `openFirewall`, `bindAddress`,
  `baseUrl`, `dataDir`, `cacheDir`, `libraryRoots`, `settings` overrides and
  the new `imperative = true` mode (or `settings.imperative = true` alias) for
  web-UI-managed libraries.
- Operator guide, real-library verification against a 29 GB collection
  (862 works, 18/18 acceptance checks, readers, scan speed and resource
  metrics) and the audit reports under `docs/`.

### Performance

- SQLite WAL with a 20 s batched `fsync`/checkpoint and graceful `SIGTERM`
  truncation; single-flight `SCHED_IDLE` scans.
- Measured on the real collection: warm scan ~0.2 s (stat gate), cold scan
  ~298 s over an sshfs mount (173 works/min), warm CBZ page reads ~12 ms and
  EPUB chapter reads ~6 ms with bounded version-keyed parse caches; peak RSS
  ~502 MiB during a cold scan, ~101 MiB settled.
- WASM client (palette engine, manga/PDF renderer, paginator, virtual grid)
  kept under the documented 350 KiB gzipped budget.

### Security

- `scrypt` passwords, hashed session tokens with encrypted CSRF secrets,
  Origin/CSRF guards on mutations, strict CSP, S5 config-file permission
  checks, admin-only APIs, sandboxed systemd unit.

### Known limitations

- Single server instance per data directory; no built-in TLS or external auth
  (run behind a reverse proxy).
- No external metadata providers: fields the files do not declare stay NULL
  rather than being fabricated.
- Some ComicInfo extras (year, publisher, volume count, reading direction) are
  parsed but not yet persisted; reader parse caches are in-process (first read
  after a restart is a full parse); `media.db` cache rows for deleted works are
  left for cache rebuild.
