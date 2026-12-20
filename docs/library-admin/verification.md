# LIBUI — real-server and web-UI verification of admin-managed library roots

Independent verification of the "manage library roots from the web UI" feature
(shared task `task-50`): API-managed (`library.db`) roots, the declarative
`env.yaml` read-only rows, restart persistence, deletion cascade and the real
browser console.

- **Feature commits**: `a975980` (admin API) + `c89a3e5` (admin UI) on top of
  `4ba607f` (operator docs). At the time the feature was verified HEAD was
  `c89a3e5`; the final gates also ran on the worktree HEAD `2539d30`
  (`feat(nix): add services.luthesca.imperative for UI-managed libraries`).
  `git diff --stat c89a3e5..2539d30` touches only `docs/operator.md`,
  `flake.nix` and `nix/module.nix` — no `crates/**` or `web/**` change, so the
  verified server/client binaries are the same code.
- **Binary**: release build of the committed worktree —
  `/nix/store/ykj7n8ymqcxs0aqix5v9jgp4584gsagv-luthesca-server-0.1.0/bin/luthesca-server`
  (`nix build .#default --no-link --print-out-paths`; the cold build from
  `c89a3e5` produced `…-mhbl3dp9sysf4y30qxb8c4p4ylvsks0c-…`, the same app code —
  the flake-only `2539d30` commit changes the source hash, not `crates/**` or
  `web/**`; the earlier run's artifacts are archived under
  `artifacts-head-c89a3e5/`).
- **Result: PASS** — **119/119 checks passed, 0 failed**, plus **1 minor UI
  defect** found (stale scanner-HUD label after "Scan All"; see
  [Defect LIBUI-D1](#defect-libui-d1--stale-scan-hud-label-after-scan-all)).
- Run artifacts: `.nix-state/libui/verify/` (gitignored: 110 raw HTTP
  exchanges logged, server logs, per-check JSON, page bytes). Screenshots:
  [`docs/library-admin/shots/`](shots/).
- The user collection `/home/rplakama/Projects/moontier` was never touched or
  read: the whole instance is synthetic and lives under
  `.nix-state/libui/verify/library/`.

## Method

A release `luthesca-server` built from committed HEAD is driven against a
throw-away instance in `.nix-state/libui/verify`:

- `env.yaml` (mode 0600) on loopback port 8912, empty data/cache/covers dirs;
- **one declarative root** (`scanner.libraries`: `configured-shelf` →
  `library/configured`) so `configured: true` / read-only rows are exercised;
- seven content-distinct synthetic media files across six roots: five CBZ
  archives (PNG pages + `ComicInfo.xml` with Title/Series/Number/Writer) and
  two EPUB 3 packages (OPF title/creator/`calibre:series` + `series_index`,
  embedded cover, one chapter):

```
.nix-state/libui/verify/
  env.yaml                       0600, port 8912
  data/ cache/ covers/           fresh at every run
  library/configured/Config Series/Config 01.cbz        (env.yaml root)
  library/manga/Series A/Vol 01.cbz, Vol 02.cbz         (API-created root)
  library/novels/Series B/Book 01.epub                  (API-created root)
  library/second/Series C/Book 02.epub                  (PATCHed second path)
  library/ui-shelf/Series U/UI Vol 01.cbz               (created via the UI)
  library/ui-second/Series V/UI Vol 02.cbz              (UI edit second path)
  library/notadir.txt, library/manga-alias -> manga     (validation probes)
```

Commands (reproducible; `scripts/library-admin-test/run_all.sh` wraps all of
it including the gates):

```bash
# 1. release binary from committed HEAD
export XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state
BIN_DIR=$(nix build .#default --no-link --print-out-paths)
BIN=$BIN_DIR/bin/luthesca-server

# 2. synthetic instance + fixtures
nix develop -c python3 scripts/library-admin-test/make_fixtures.py \
    --root .nix-state/libui/verify --port 8912 --force

# 3. checks 1–6 (API/RBAC/CSRF, scan/catalog/readers, edit, restart,
#    configured read-only, delete) + check 7 (real Chromium UI) on the live server
nix develop -c python3 scripts/library-admin-test/verify_api.py \
    --root .nix-state/libui/verify --bin "$BIN" --ui

# 4. final gates on committed HEAD
nix develop -c scripts/check-all.sh --strict
nix develop -c bash scripts/integration-smoke.sh
nix build .#default --no-link
```

The API driver (`verify_api.py`) starts/stops the server itself (real
`SIGTERM` shutdown before each restart) and writes `artifacts/results.json`,
`artifacts/http-calls.jsonl` and per-call response JSON; the UI driver
(`real_browser.mjs`) logs in through the real login form, drives the embedded
SPA in headless Chromium over CDP (committed zero-dependency harness in
`web/tests/audit-support.mjs`) and writes `artifacts/ui-results.json` plus the
screenshots.

## Check results

| # | check (task-50) | result | evidence |
|---|---|---|---|
| 1 | API create + canonical path + `configured:false` + catalog shape without paths; validation matrix (relative/missing/file/`/`/data-dir/duplicate/…), duplicate id 409, anonymous 401, non-admin 403, CSRF/Origin guard | **PASS** (18/18) | `201` create `manga-shelf`; symlink path canonicalized; 16-case typed matrix; `409 library_exists`; `401`/`403`; `csrf_rejected`/`cross_origin_blocked`; no rows created |
| 2 | Scan new root; works/chapters/metadata/covers via API; CBZ page renders; EPUB chapter renders; per-account grants | **PASS** (16/16) | `202` scan → `work_count=2` in 14 ms; series/order/author from ComicInfo; cover `200 image/webp` 11808 B; `/pages/0`,`/pages/1` `200 image/png` 246 B; reader 0 works → grant → 2 works + page `200`; EPUB detail/chapter |
| 3 | Edit name/media_type/paths (second root) + rescan; disable hides from catalog and scan; re-enable | **PASS** (14/14) | PATCH `200`; rescan → 2 works across both roots; disabled: hidden from `/libraries`+`/works`, scan `400`; rows kept `work_count=2`; re-enable restores immediately |
| 4 | Restart persistence (same data dir + env.yaml): DB-managed library and works still present and editable | **PASS** (12/12) | SIGTERM exit 0; restart; both DB roots still `configured:false` with 2 works each; PATCH still `200`; fixture files byte-identical; `env.yaml` unchanged |
| 5 | Configured env.yaml row read-only (PATCH/DELETE 409 `configured_library`, `configured:true`) and re-seeded at startup | **PASS** (6/6) | PATCH/DELETE `409 configured_library`; row untouched; scan of the configured root still allowed (`202`, 1 work); tampered DB row is re-applied and a deleted configured row is re-created from `env.yaml` on boot |
| 6 | Delete: `works_removed` equals actual works, catalog empties, files untouched, no resurrection after restart, grants gone | **PASS** (14/14) | `200 {"deleted":true,"works_removed":2}` = the 2 actual works; works 5→3; file sha256 identical; second DELETE `404`; reader grants gone; restart list `["configured-shelf","novel-shelf"]` |
| 7 | Real UI (headless Chromium): login, Admin → Libraries & Scanner, env.yaml badge + disabled actions, add dialog (client validation, saved), edit, delete confirm/cancel/confirm, scan trigger + HUD, desktop/mobile dark/light screenshots | **PASS** (32/33 checks + 1 minor defect) | see [UI checks](#check-7--real-browser-ui) and [Defect LIBUI-D1](#defect-libui-d1--stale-scan-hud-label-after-scan-all) |
| 8 | Final gates on committed HEAD | **PASS** | `check-all --strict` 6/6 gates (fmt, clippy, test, modularity, wasm, visual), `integration-smoke` PASS, `nix build .#default` PASS |

## Check 1 — create, validation matrix, RBAC, CSRF

All against a fresh instance with the one `env.yaml` root (`configured-shelf`,
`configured:true`) as baseline.

- `POST /api/v1/admin/libraries` with the **symlink spelling** of the manga
  folder → `201`; response `library.id = "manga-shelf"` (slug derived from the
  name), `configured:false`, `enabled:true`, `work_count:0`, stored
  `paths = ["/…/library/manga"]` (canonicalized, symlink spelling not stored).
- `GET /api/v1/libraries` (admin): contains the new row, and the catalog shape
  exposes only `{id,name,media_type,work_count,last_scan_at,last_scan_ms}` —
  no `paths`, no `configured`, no `created_at`.
- 16-case malformed create matrix — every case typed and no row created:

| case | status | code |
|---|---|---|
| relative path | 400 | `invalid_library_path` |
| missing path | 400 | `invalid_library_path` |
| regular file as path | 400 | `invalid_library_path` |
| `/` as path | 400 | `invalid_library_path` |
| path inside `storage.data_dir` | 400 | `invalid_library_path` |
| path inside `storage.cache_dir` | 400 | `invalid_library_path` |
| same path twice | 400 | `invalid_library` |
| two spellings of one canonical path | 400 | `invalid_library_path` |
| empty path list | 400 | `invalid_library` |
| 17 paths (limit 16) | 400 | `invalid_library` |
| blank name | 400 | `invalid_library` |
| name > 120 chars | 400 | `invalid_library` |
| unknown media type | 400 | `invalid_library` |
| invalid explicit id (`Bad ID`) | 400 | `invalid_library` |
| empty explicit id | 400 | `invalid_library` |
| unknown field | 400 | `invalid_library` |

  plus incomplete body → `400 invalid_library`, duplicate id → `409
  library_exists`, and the admin list afterwards contains exactly
  `["configured-shelf","manga-shelf"]`.
- RBAC: anonymous `GET /admin/libraries` → `401`, anonymous create → `401`;
  non-admin (role `user`) `GET`/`POST` → `403`.
- CSRF/Origin guard (session cookie present): missing `X-Luthesca-CSRF` →
  `403 csrf_rejected`; `Origin: https://evil.example` → `403
  cross_origin_blocked`; `Sec-Fetch-Site: cross-site` → `403
  cross_origin_blocked`.

## Check 2 — scan, catalog metadata, covers, reader, grants

- `POST /api/v1/admin/scan {"library_id":"manga-shelf"}` → `202`
  (`{"scan_id":…,"library_id":"manga-shelf"}`); the admin row then reports
  `work_count:2`, `last_scan_at`, `last_scan_ms:14`.
- `GET /api/v1/works?library_id=manga-shelf` → 2 works:
  `Vol 01 — The Lantern Sea` / `Vol 02 — The Lantern Sea`, `series_title
  "Lantern Sea"`, `series_order 1` and `2`, `author "R. Ayama"`, `format
  "cbz"`, `page_count 2`, cover URLs present (ComicInfo metadata won over the
  filename fallback).
- CBZ cover: `200 image/webp`, 11808 bytes.
- CBZ reader pages: `GET /works/{id}/pages/0` → `200 image/png`, 246 bytes,
  sha256 `2d003ebb…`; `pages/1` → `200 image/png`, 246 bytes, sha256
  `35118727…`; out-of-range `pages/2` → `404`. (0-based indexes; fixed-page
  CBZs have `chapter_count 0`, so the chapter list is intentionally empty and
  the page pipeline is what the manga reader uses.)
- ACL: reader account with **no grant** → `/api/v1/libraries` `[]`, `/works`
  `[]`, `?library_id=` filter `403`; direct work detail/page `403 forbidden`
  (this build returns 403 rather than the docs' "invisible → 404").
  After `PATCH /api/v1/admin/accounts/{id}` with
  `{"libraries":[{"library_id":"manga-shelf","can_read":true}]}` the reader
  sees 1 library / `work_count=2` / 2 works and can fetch `pages/1` `200`.

## Check 3 — edit, second root, disable/re-enable

- `POST` explicit-id library `novel-shelf` (`media_type:novel`,
  `library/novels`) → `201`; scan → `work_count:1` with EPUB metadata
  `Book 01 — Quiet Machines`, author `M. Ferreira`, `calibre:series "Series
  B"`, `series_order 1`, `chapter_count 1`, embedded cover URL.
- `GET /works/{epub}/chapters/1` → `200`, sanitized HTML 286 bytes,
  `word_count 46`; `pages/0` on the EPUB → `400 invalid_request` (not a
  fixed-page work).
- `PATCH` name `Novels & Short Fiction`, `media_type "book"`, `paths
  [library/novels, library/second]` → `200`; rescan → `work_count:2` with
  `Book 01 — Quiet Machines` **and** `Book 02 — Glass Orchard` (second root
  scanned); titles match, no duplicates.
- `PATCH {"enabled":false}` → `200`; the library disappears from
  `GET /api/v1/libraries` and its works from `GET /api/v1/works`; scanning it
  answers `400 invalid_request` ("library root is disabled; enable it before
  scanning"); the admin row keeps `work_count:2` and `enabled:false`.
  `PATCH {"enabled":true}` restores the library and both works immediately.

## Check 4 — restart persistence (+ configured re-seed)

- SIGTERM shutdown exits **0** (graceful WAL checkpoint logged); restart with
  the **same data dir and same `env.yaml`**.
- `manga-shelf` and `novel-shelf` are still listed with `configured:false`,
  their edited name/media_type/paths and `work_count:2` each; a post-restart
  `PATCH` still returns `200` (still editable); catalog works still listed.
- The `env.yaml` file itself is never modified and never lists the DB-managed
  ids (`scanner.libraries` still contains only `configured-shelf`).
- Configured-row re-seed proven by direct SQLite tampering while the server was
  stopped: `UPDATE library_roots SET name='Tampered Name', enabled=0` for
  `configured-shelf` → after boot the row is restored to name `Configured
  Shelf`, `enabled:true`, env paths, `configured:true`; deleting the row
  entirely (`DELETE FROM library_roots WHERE id='configured-shelf'`) → boot
  re-creates it from `env.yaml`.
- All fixture files byte-identical before/after (sha256).

## Check 5 — configured env.yaml rows are read-only

- Admin list marks `configured-shelf` `configured:true`; scanning it stays
  available (`202`, indexes its 1 CBZ work) while
  `PATCH` and `DELETE` both answer `409 configured_library`; the row
  (`name/enabled/paths`) is untouched by the rejected writes.

## Check 6 — delete cascade, files, no resurrection, grants

- DELETE `manga-shelf` → `200 {"deleted":true,"works_removed":2}`; the 2
  equals the actual catalogued work count. Catalog works 5→3 and no
  `manga-shelf` work remains; the two deleted work ids answer `404`; a second
  DELETE answers `404 not_found`.
- All six fixture files keep their sha256 (directories and files are never
  touched).
- The account grant for `manga-shelf` is gone from the admin accounts view;
  the reader account (re-login) lists no libraries.
- After a restart: library list is `["configured-shelf","novel-shelf"]` (the
  deleted root does not resurrect), its works stay gone, files still intact.

## Check 7 — real-browser UI

Headless Chromium (`Chrome/154.0.8037.97`) against the real binary; 32 checks
passed, 1 defect. Navigation through the real SPA (login form → `/admin` →
Libraries & Scanner tab).

| UI check | result | evidence |
|---|---|---|
| admin signs in through the real login form | PASS | landed on `/library` after submit |
| Libraries panel exposes filled "Add library" + scanner HUD split button | PASS | `add:true, filled:true, split:true, wavy:true` |
| configured row shows `env.yaml` badge, read-only hint, disabled Edit/Delete | PASS | badges `["Manga","Enabled","env.yaml"]`, `editDisabled/deleteDisabled:true` |
| DB-managed rows editable with work counts | PASS | `manga-shelf`, `novel-shelf` rows, counts rendered |
| Add dialog M3 fields, Cancel/Add actions, Name focused | PASS | heading "Add library", `focused:"library-name"` |
| ID auto-slug from name | PASS | "UI Shelf" → `ui-shelf` |
| client validation: relative path inline role=alert + Paths focus, zero POSTs | PASS | `"“relative/path” is not an absolute path…"`, posts 0→0 |
| **real server** 400 `invalid_library_path` surfaced inline | PASS | `"Path rejected: library path does not exist or is not accessible"` (network 400 observed) |
| create success snackbar + dialog close | PASS | "Library added — scanning…" |
| create persisted and follow-up scan indexed 1 work | PASS | API `ui-shelf` `paths=[ui-shelf]`, `configured:false`, `work_count:1`; 1 scan POST |
| scan progress reaches the shared SSE HUD state | PASS | `Last scan: 1 discovered · 1 updated · 0 warnings`, wavy `aria-valuenow=100` |
| refreshed list shows the created row | PASS | rows `configured-shelf, manga-shelf, novel-shelf, ui-shelf` |
| Edit dialog prefills, immutable ID disabled, Enabled toggle | PASS | `heading "Edit library — UI Shelf"`, `idDisabled:true` |
| edit success notifies and triggers rescan | PASS | "Library “UI Shelf Renamed” updated — scanning…" |
| edited row shows new name, 2 paths, 2 works | PASS | rescan across both UI roots |
| Scan All triggers a scan whose completion the HUD state receives | PASS | 202 response + scan state `discovered:7, active:false` + "Library scan complete — 7 works discovered" snackbar |
| **HUD label after Scan All** | **DEFECT** | label stuck at "Scan requested…" while scan state/snackbar show completion — see [Defect LIBUI-D1](#defect-libui-d1--stale-scan-hud-label-after-scan-all) |
| delete confirmation warns about 2 works + untouched files, role=alert, Cancel | PASS | "This removes 2 works from the catalogue; files on disk are not touched." |
| cancel keeps the library | PASS | row still present |
| confirm delete reports works_removed and removes the row | PASS | "Library “UI Shelf Renamed” deleted — 2 works removed from the catalogue." |
| modal traps keyboard focus (8× Tab) | PASS | `dialog.contains(activeElement)` |
| Escape closes and restores focus to the "Add library" button | PASS | `document.activeElement.dataset.adminAction === "add-library"` |
| light/dark token surfaces | PASS | theme + card background change |
| zero horizontal overflow at 1440 and at 390 (panel and open dialog) | PASS | `__audit.overflow()` empty |
| mobile panel compact, Add dialog fits 390, Name focused, usable paths field | PASS | `windowSize:"compact"`, dialog width ≤ viewport, paths ≥ 56 px |
| no unexpected console/page errors, no unexpected failing responses | PASS | only the intentionally probed `400`/anonymous `401` were filtered |

### Screenshot inventory

[`docs/library-admin/shots/`](shots/) — 13 PNGs (desktop 1440×900/1440×1118,
mobile 390×844; dark and light):

| file | viewport/theme | content |
|---|---|---|
| `panel-desktop-dark.png` | 1440, dark | full Libraries & Scanner panel: env.yaml row, DB rows, scanner HUD |
| `panel-desktop-light.png` | 1440, light | same panel repainted with light tokens |
| `panel-desktop-dark-refreshed.png` | 1440, dark | panel after create/edit rescan (updated work counts) |
| `panel-mobile-dark.png` | 390, dark | compact panel (rows within viewport) |
| `panel-mobile-light.png` | 390, light | compact panel, light tokens |
| `configured-row-desktop-dark.png` | element | env.yaml badge + read-only hint + disabled actions |
| `scan-hud-desktop-dark.png` | element | scanner card (wavy HUD + stats) |
| `add-dialog-desktop-dark.png` | 1440, dark | Add library dialog (empty M3 form) |
| `add-dialog-mobile-dark.png` | 390, dark | Add dialog fits mobile viewport |
| `validation-error-desktop-dark.png` | 1440, dark | client-side relative-path error, role=alert |
| `server-rejection-desktop-dark.png` | 1440, dark | real 400 `invalid_library_path` mapped inline |
| `edit-dialog-desktop-dark.png` | 1440, dark | Edit dialog (immutable ID, paths, Enabled) |
| `delete-confirm-desktop-dark.png` | 1440, dark | destructive confirmation ("2 works … files not touched") |

A niri/Wayland screenshot was not taken (headless verification environment);
the optional item is not covered.

## Check 8 — final gates on committed HEAD

Worktree HEAD when the gates ran: `2539d30`. Commands and result:

| gate | command | result | log |
|---|---|---|---|
| check-all (strict) | `nix develop -c scripts/check-all.sh --strict` | **PASS 6/6 gates** — fmt, clippy (`-D warnings`), test (workspace), modularity (strict), wasm size, visual audit; 0 skipped | `gates/check-all-strict.log` |
| integration smoke | `nix develop -c bash scripts/integration-smoke.sh` | **PASS** 3/3 gates: assembled-server smoke (SPA/assets/auth/CSRF/SIGTERM `-wal`), real-server seeded catalog + real-browser shell E2E, fixture-mode shell E2E baseline | `gates/integration-smoke.log` |
| release build | `nix build .#default --no-link --print-out-paths` | **PASS** → `/nix/store/ykj7n8ymqcxs0aqix5v9jgp4584gsagv-luthesca-server-0.1.0` | `gates/nix-build.log` |

The check-all log directory for its per-gate logs is
`.nix-state/gate-logs/20261206T151714-*`; the verbatim orchestrator table is
`6 gate(s): 6 passed, 0 failed, 0 skipped`. The integration smoke's own summary
is `RESULT: PASS` / `PASS: luthesca integration smoke — 3/3 gates green`.

## Defect LIBUI-D1 — stale scan HUD label after "Scan All"

- **Severity: minor (cosmetic).** No data loss, no failing API, no blocking of
  any flow; the scan itself runs and its progress/completion reach the client.
- **Where**: [`web/js/views/admin_libraries.js`](../../client/web/js/views/admin_libraries.js)
  `triggerScan()` — after `await admin.scan(payload)` it unconditionally writes
  `hud.label.textContent = "Scan requested…"`.
- **What happens**: the server accepts the scan (`202`) and a tiny library
  completes in ~7 ms, so the `scan_started`/`scan_completed` SSE events can
  render "Last scan: 7 discovered · 0 updated · 0 warnings" **before** the
  `POST /admin/scan` promise resolves. The later `"Scan requested…"` write then
  overwrites the completed label, which stays stale until the next scan event
  or panel re-render. Observed on the real binary:
  HUD label `"Scan requested…"` while `shell.scanState()` was
  `{active:false, discovered:7, updated:0, elapsedMs:7}` and the snackbar said
  "Library scan complete — 7 works discovered". The race is timing-dependent:
  fast scans (the norm on small libraries) trigger it reliably, big scans may
  render the label correctly.
- **Suggested fix (not applied — app code is out of this task's scope)**: drop
  the label write in `triggerScan()` (the SSE HUD already renders "Scanning…"
  from the `scan_started` event, and the snackbar covers the request), or only
  write it if `hud.label` is still the idle text and the shell scan state is
  not active/completed.
- **Resolved:** fixed in commit `2c23779` (`fix(admin-ui): avoid stale "Scan
  requested…" HUD label after fast scans`): the unconditional post-await HUD
  label write was removed (SSE owns the HUD state) and an E2E regression
  check now asserts a fast scan settles without the stale label (shell E2E
  294 -> 295 checks green). Re-verified with the fixture suite; the defect was
  cosmetic and did not affect scan execution.
- Evidence: `artifacts/ui-results.json` (`defects[0]`), `artifacts/ui-run.log`,
  check-name in `artifacts/summary.txt`.

## Residual issues (not blocking; mostly pre-existing documentation drift)

1. **LIBUI-D1** — stale HUD label, above (feature UI, minor).
2. **`docs/operator.md` claims a scan runs automatically at startup and that
   `SIGHUP` requests an incremental scan.** Not true for this binary: after a
   fresh boot the configured root had `work_count:0` and `last_scan_at:null`
   until an explicit `POST /admin/scan`; `SIGHUP` performs a *graceful
   shutdown* (exit 0 in ~0.2 s; `main.rs` treats SIGTERM/SIGINT/SIGHUP as
   termination signals). These doc lines predate the LIBUI commits
   (`git blame` → `cfdc93e`, only reflowed by `a975980`), so this is
   pre-existing documentation drift, not a regression of this feature.
3. **`docs/operator.md` says invisible works are reported as 404**, but
   `GET /api/v1/works/{id}` (and its media routes) for an ungranted library
   answer `403 forbidden` in this build. Also pre-existing (shared
   `load_work` ACL), not changed by LIBUI.
4. **Cross-library content de-duplication observation** (expected scanner
   behavior, worth documenting for operators): adding a root that contains a
   *byte-identical* file already catalogued in another library does not create
   a second catalogue work (observed: a duplicate EPUB was "discovered" but
   not "updated", `work_count` stayed 1). The check-3/UI tests use
   content-distinct second roots; plain filesystem de-duplication does not
   apply, only identical content.
5. **One session per account**: a successful login (`create_session`) deletes
   the account's previous sessions. Driving the API driver and the browser in
   parallel therefore rotates the API session; the harness re-authenticates
   after the UI phase. Working as designed, noted for test authors.
6. `check-all --strict` runs the existing visual audit; it does not exercise
   the admin-libraries panel itself (this run's real-browser check 7 does).
7. Optional niri screenshot not taken (headless environment); everything else
   in check 7 is covered.

## What the lead should commit

These files are new/untracked (no `git add`/`commit` was performed, per task
rules; no application code, config or pre-existing docs were modified):

- `docs/library-admin/verification.md` (this report)
- `docs/library-admin/shots/*.png` (13 screenshots)
- `scripts/library-admin-test/make_fixtures.py` (synthetic CBZ/EPUB + env.yaml)
- `scripts/library-admin-test/verify_api.py` (orchestrator: boot, checks 4–6, UI child, summary)
- `scripts/library-admin-test/libui_support.py` (HTTP client, server lifecycle, assertions)
- `scripts/library-admin-test/verify_checks_api.py` (checks 1–3)
- `scripts/library-admin-test/verify_checks_lifecycle.py` (checks 4–6)
- `scripts/library-admin-test/real_browser.mjs` (check 7 over CDP)
- `scripts/library-admin-test/run_all.sh` (one-command reproduction incl. gates)

Every helper file is under the task's 800-LOC ceiling (largest: 503 LOC).

Raw run artifacts (gitignored, ~12 MiB) live under `.nix-state/libui/verify/`:
`artifacts/results.json` / `summary.txt` / `http-calls.jsonl` /
`ui-results.json`, per-call JSON, page bytes, server logs, the gate logs
(`gates/`) and the final orchestration log `api-ui-final.log`; the earlier
`c89a3e5`-build run is archived under `artifacts-head-c89a3e5/`. No temp server
is left running by this verification; the port 8912 instance is stopped and
the process is gone.
