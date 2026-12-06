# Luthesca

Luthesca is a selfhosted Library, it's designed for multi-account access, to be light and a reliable reader. It contains many technologies already used by other Projects (Musika and ao3instance). (Mangas, Novels and Books)

**Status:** **v0.0.1** first release — initial implementation complete — all 21 tracker tasks (M0–M6) are implemented and committed (one task = one commit), the release gates are green, the Material 3 UI has been deep-audited against the official Material You 3 / M3 Expressive guidance (see [`docs/ui-audit/report.md`](docs/ui-audit/report.md)), and an optional, config-gated self-service registration flow (default off) is verified on the real server in [`docs/registration/README.md`](docs/registration/README.md). See [`InitialIMPL.md`](InitialIMPL.md) for the tracker and [`docs/operator.md`](docs/operator.md) for running, configuring, backing up and troubleshooting an instance.

The project is Linux-only and Nix-first: the flake pins the Rust toolchain, the WASM pipeline (`wasm32-unknown-unknown` + wasm-bindgen + `wasm-opt`), `fd`, OpenSSL, SQLite and the book/archive format libraries. The server is a single self-contained executable with the HTML/CSS/ES-module/WebAssembly UI embedded.

## Features

- **Multi-account library** with per-account library-root ACLs, isolated
  progress/bookmarks/collections/history and a first-run `/setup` admin
  bootstrap (no default passwords).
- **Optional self-service registration** (config-gated, default off): with
  `security.allow_registration: true` the sign-in screen advertises a
  "Create account" action, and new accounts get role `user` with **no**
  library access until an administrator grants roots in Admin → Accounts.
- **Wide format coverage**: manga/archive formats (`.cbz`/`.zip`, `.cbr`/`.rar`,
  `.cb7`/`.7z`, `.cbt`/`.tar`, loose image dirs), fixed-page PDF/XPS and DjVu,
  and reflowable books (EPUB 2/3, FB2, MOBI/AZW3, HTML, TXT, Markdown,
  DOCX/ODT, RTF) sanitized through `ammonia`.
- **Responsive Material 3 Expressive UI** (bottom navigation ↔ rail ↔
  expanded drawer), cover-derived dynamic colour, light/dark/cover-adaptive
  themes, pure HTML/CSS/ES modules with **no bundler, no npm**.
- **Client WebAssembly core** — canvas manga/PDF reader, deterministic novel
  paginator, virtualized library grid, M3 palette engine — kept under
  **350 KiB gzipped**; the server rasterizes PDF/DjVu pages instead of
  shipping a multi-MiB PDF engine to the browser.
- **Fast, durable local storage**: SQLite WAL with instant writes and a 20 s
  batched `fsync`/checkpoint (`FsyncBatcher`), graceful `SIGTERM` WAL
  `TRUNCATE`, `fd`-based incremental scanning with an empty-root abort guard,
  and hybrid nucleo + FTS5 search.
- **Text-only client cache**: IndexedDB caches novel/book chapters, TOC and
  metadata for offline reading; manga pages, PDF tiles and covers are never
  persisted in the browser.

## Requirements

- Linux (x86_64) with Nix and flakes enabled — the only supported build/run
  path.
- A writable data directory/cache directory for the service user, and at
  least one readable library root.
- `fd` for scanning (provided by the dev shell and NixOS module).
- A modern browser (ES2022 modules + WebAssembly) for the UI.

## Build and run

```sh
nix develop

# development run with built-in loopback defaults:
cargo run -p luthesca-server

# with a configuration file:
cp env.yaml.example env.yaml
$EDITOR env.yaml
cargo run -p luthesca-server -- --config "$PWD/env.yaml"
```

Release builds are packaged by the flake and verified (`nix build .#default`,
`nix flake check`, and the NixOS VM checks):

```sh
nix build .#default
nix run .#default -- --config /path/to/env.yaml
```

Open <http://127.0.0.1:8088/>. A fresh instance redirects to `/setup` until
the first administrator is created; after that everything is at `/login` and
the UI. NixOS users should use the hardened `services.luthesca` module
(`nix/module.nix`, verified by the NixOS VM checks: boot, `/health`, UI, and a
clean `systemctl stop` that truncates both WAL files to 0 bytes).

Configuration is resolved once at startup from `--config`, `$LUTHESCA_CONFIG`,
`$XDG_CONFIG_HOME/luthesca/env.yaml`, `/etc/luthesca/env.yaml` or built-in safe
defaults, with `LUTHESCA_*` environment overrides for container/NixOS
deployment. The annotated schema and every operator behaviour are in
[`env.yaml.example`](env.yaml.example) and [`docs/operator.md`](docs/operator.md).

## Repository layout

```text
lustheca/
├── Cargo.toml                 # workspace: theme, wasm, server crates
├── flake.nix                  # pinned toolchain, devShell, package, checks
├── nix/module.nix             # hardened services.luthesca NixOS module
├── env.yaml.example           # annotated configuration reference
├── migrations_library/        # library.db schema migrations
├── migrations_media/          # media.db schema migrations
├── crates/
│   ├── luthesca-theme/        # WASM-safe Material 3 HCT colour engine
│   ├── luthesca-wasm/         # wasm-bindgen client core (canvas, paginator, grid)
│   └── luthesca-server/       # Axum + SQLx server, scanner, formats, crypto, assets
├── web/                       # zero-bundler HTML/CSS/ES-module UI
├── scripts/                   # quality gates (fmt/clippy/tests, LOC, WASM size, browser audit)
├── tests/                     # integration suites + visual audit config
└── docs/operator.md           # operator manual
```

`references/` holds local read-only clones of the sibling projects (`musika`,
`ao3instance`) and is gitignored; nothing under it ships or builds.

## Quality gates

The release gate is one command inside the pinned environment:

```sh
nix develop -c scripts/check-all.sh
```

It runs, and prints a `PASS` / `FAIL` / `SKIP` table for:

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test --workspace`
- `scripts/check-modularity.sh` — < 800 LOC per source file, zero
  `unwrap`/`expect`/`panic` in non-test Rust, secret-redaction markers and no
  credential leaks
- `scripts/check-wasm-size.sh` — shipped WASM < 350 KiB gzipped
- `scripts/visual-audit.mjs` — headless Chromium audit of Desktop `1440×900`
  and Mobile `390×844` across light/dark/cover-adaptive: zero horizontal
  overflow, no console errors, semantic landmarks, and a hard
  computed-palette assertion (light ≠ dark; cover-adaptive ≠ neutral, so a
  shell that only re-labels the theme attribute fails); screenshots and
  `summary.json` land in `.nix-state/visual-audit/`

Point the visual audit at a running server with
`scripts/visual-audit.mjs --base-url http://127.0.0.1:8088`; without it, the
audit serves the built `web/` shell and reports `SKIP` (exit 2) until the UI
exists. `scripts/visual-audit.mjs --self-test` exercises the browser harness
against a static fixture.

## Design notes (original project intent)

### A.1 Structure

Luthesca utilizes a Linux focused structure, with no version available for Windows at all. This shall also be _fast_ in web-ui, by utilizing WebAssembly to render in Client, pure JS and HTML.

About the backend, it shall utilizate SQL (sqlx) with batches of writing (`env.yaml`) configuration. (Default every 20s keeps the info in memory, to later actually write) -- Or in system poweroff (graceful) it writes off the information.

Security: OpenSSL with SALT, Luthesca follows a similar security pattern of MUSIKA.

Library Scan: Luthesca utilizates the best, why not? `fd` to search library, it's a good tool.

DB performance: Like in MUSIKA, Luthesca utilizates certain 'cheats' for SQLite (check Musika design).

### B.1 Design

Musika follows a material you like design, having soothing colors and rounded menus like Material you 3 (<https://m3.material.io/>). Having Toolbars, split buttons, progress indicators and more. Having designs both for Desktop and Mobile.

### (Future) C.1 External Connections

Luthesca is designed to be able to receive contents from other places; initially, ao3instance (where it didn't have impl yet, just keep it for the future).

## Material 3 UI conformance audit

The UI was deep-audited against the official **Material You 3 / Material 3
Expressive** guidance: 113 cited checklist items sourced from 180 official
Google pages, five independent audits (color/tokens, typography/shape/elevation,
components, adaptive layout, motion/accessibility), and **real niri Wayland
window screenshots** captured with the demo harness. The report, findings,
source checklist and before/after screenshot matrices live in
[`docs/ui-audit/`](docs/ui-audit/report.md):

- [`docs/ui-audit/report.md`](docs/ui-audit/report.md) — summary, fixed
  defects, verification and the needs-decision register.
- [`docs/ui-audit/m3-checklist.md`](docs/ui-audit/m3-checklist.md) — the
  authoritative audit checklist with source URLs per item.
- [`docs/ui-audit/findings-*.md`](docs/ui-audit/) — the five audit reports.
- [`docs/ui-audit/screenshots/`](docs/ui-audit/screenshots/) — post-fix niri
  capture matrix; [`screenshots-before/`](docs/ui-audit/screenshots-before/)
  holds the pre-fix set for comparison.
- [`scripts/ui-audit/`](scripts/ui-audit/) — reproducible demo deployment +
  niri screenshot harness (`demo.sh`, `capture.sh`).

## Real-library validation (moontier)

The catalogue was validated against a **real 29 GB collection**
(`mangas/` 530 CBZ + 85 CBR + 46 PDF, `novels/` 199 EPUB, `books/`,
`articles/`), configured as four typed libraries and scanned read-only with
the release binary. 862 works were catalogued with metadata taken from the
files themselves — ComicInfo (title/series/order/author/summary/genre/
language), EPUB OPF (title/creators/language/description/subjects/calibre
series/cover) and clean folder/filename fallbacks (folder-derived series,
volume/chapter order, release-tag-stripped titles) — grouped into 81
browsable series with covers, and verified with the official acceptance
oracle:

- [`docs/moontier/verification-report.md`](docs/moontier/verification-report.md)
  — **18/18 acceptance criteria PASS**, readers 17/17 PASS, spot checks 8/8;
- [`docs/moontier/expected-metadata.md`](docs/moontier/expected-metadata.md)
  and [`docs/moontier/ground-truth.json`](docs/moontier/ground-truth.json) —
  read-only metadata census + per-work oracle (A1–A18);
- [`docs/moontier/baseline-report.md`](docs/moontier/baseline-report.md) —
  measured pre-fix baseline for before/after comparison;
- [`scripts/moontier-test/`](scripts/moontier-test/) — reproducible harness
  (scan/measure/oracle/acceptance/reader-CDP/report).

Measured on the same mount: cold scan **412 s → 298 s** (125 → 173
works/min), warm re-scan **0.2 s**, peak RSS **502 MiB** (settled 101 MiB),
`library.db` 21 MiB, cover cache 560 MiB, cover coverage **99.9 %**
(one oversized cover documented), series grouping 100 %, series order
100 % of declared, tags/language/author 99–100 % of declared. Cached
container parsing (bounded, version-keyed) cut steady-state page/chapter
reads from **67.8 → 13.7 ms** (CBZ page) and **163.0 → 17.0 ms** (EPUB
chapter) p50 on that mount, with identical output bytes. Series are
browsable at `/series` and `/series/{id}`; the work detail links into
them. See the reports for the exact numbers, deviations and limitations.

## Documentation

- [`docs/operator.md`](docs/operator.md) — operator guide: config, first run,
  NixOS/systemd, backup/restore and WAL semantics, library roots and scan
  diagnostics, security notes, troubleshooting.
- [`InitialIMPL.md`](InitialIMPL.md) — architecture, API contract, milestones
  and the task tracker.
- [`env.yaml.example`](env.yaml.example) — annotated configuration reference.
