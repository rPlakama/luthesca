# 05 — Implementation report: EPUB reader remediation (P0/P1/P2)

**Date:** 2026-12-08 · **Base:** `8574cda` + working-tree changes · **Lead:** root agent
**Companions:** [`03-synthesis.md`](03-synthesis.md) (plan), [`01-current-state.md`](01-current-state.md) (faults), [`02-technical-research.md`](02-technical-research.md) (target design), [`04-verification.md`](04-verification.md) (review).

This report records what was **actually implemented and verified** against the remediation plan in `03-synthesis.md` §7. Work was split across the lead (reader/pager/WASM/shell), a server agent (progress/history model) and a client-UI agent (honest progress display) on disjoint write scopes; all gates below were run on the integrated tree.

---

## 1. Status by plan item

| Plan item | Status | What landed | Verification |
|---|---|---|---|
| **P0.1** shell/reader scroll contract (F1) | **Done** | `web/js/app.js`: the document scroll reset now runs **before** `view.render()`; `history.scrollRestoration = "manual"`; the reader's post-mount `restoreAnchor()` is no longer overridden. | New real-shell regression: restore survives, reopen reports the saved block at the reading line, no chapter-top overwrite. |
| **P0.2** line-correct pagination (F2) | **Done** | New `crates/luthesca-wasm/src/novel/page_map.rs` (pure, 9 host tests): page spans are snapped to measured line/atomic boxes, never mid-line; `NovelEngine.setPageGeometry/pageEnd/pageMapped`; JS measurement `web/js/reader_novel_measure.js` (`Range.getClientRects()` grouped by `y` + atomics); clip wrapper `reader_novel_pager`/CSS keeps exactly one page visible; JS fallback page map mirrors the Rust engine. | 9 Rust page-map unit tests; DOM regression asserts **0 sliced lines** on pages 1–2 in the real shell (previously 6/19 mobile transitions cut a 20 px line). |
| **P0.3** shell-aware geometry + scroll ownership (F3/F8) | **Done** | Page window height = measured band `hudTop − appbarBottom` via `measureReadingBand()` + `--novel-page-height` (magic `−176/200px` constants only fallback); the reader parks the page under the appbar and reconciles on every scroll; wheel and touch turns are intercepted; CSS `touch-action: none` / `overscroll-behavior` on the paged surface; sticky appbar/HUD keep working (no `overflow:hidden` document lock — that would break `position: sticky`). | Real shell: stage height == measured band (627 px @390×844), stage parked 64→691 (appbar→HUD), page fully visible, scroll ownership released on leaving the reader. |
| **P0.4** honest progress display (F6) | **Done** | Server computes weighted whole-work `total_pct` (see P2.1); `web/js/views/ui.js pct()` prefers `totalPct`; History bar + `Continue Ch. N · X%`; series hero and work cards use whole-work progress; older servers fall back to chapter `pct`. | Client normalizer/probe checks; history bar no longer shows 75 % for a 43.8 % work. |
| **P0.5** persist reading mode (F5) | **Done** | `reader.mode` written through `PATCH /api/v1/prefs` (debounced), restored by `views/reader.js` via `readerModeFromPrefs()`; direct `mode:"paginated"` mounts now apply the paged class + geometry. | Real shell reload stays paginated; prefs payload observed. |
| **P1.1** touch pager (F4) | **Done** | `web/js/reader_novel_pager.js`: Pointer Events + `setPointerCapture`, left/right tap zones (coarse pointers only so desktop keeps selection), horizontal swipe, long-press guard, centre-tap focus toggle; keyboard parity; wheel page turns. | CDP touch swipe turns the page (3/3 → 1/3), keyboard/wheel still work, no accidental turn on HUD/links. |
| **P1.2** chapter-crossing turns | **Done** | `turnPage(delta)` flushes a page at the chapter edge into the next/previous chapter (start/end page), with end-of-book status; `setChapter(index, {position})`. | Covered by manual/e2e page turns; next/prev chapter navigation still passes its existing suite. |
| **P1.3** mobile hardening (F10) | **Done (headless-verified)** | `visualViewport.resize`, window resize, `ResizeObserver`-equivalent measurement on chrome, image `load` capture, `document.fonts.ready`, `pageshow.persisted` → debounced re-measure + anchor restore. Real-device QA still required (see §5). | No layout regressions in the 390×844 phases; orientation/URL-bar behaviour remains platform-QA. |
| **P1.4** HUD/chrome band | **Done** | Measured band reserves the floating HUD so no page text sits behind it; centre tap/focus mode re-measures when chrome visibility changes. Auto-hide-on-inactivity was not added (focus toggle covers the affordance) — tracked below. | Stage bottom == HUD top in the real shell. |
| **P2.1** whole-work progression + migration | **Done** | `migrations_library/0003_reading_progress_v2.sql`: `total_pct`, `finished_at` (+ word-weighted backfill, pages pass-through, uniform fallback); `ProgressView` exposes both through list/detail/history queries; server computes `total_pct` from `chapters.word_count` on every write (client total never trusted). | 291 unit + 6 progress-v2 + 5 history tests green; migration verified against SQLite (0.25 / 0.375 / 0.42 cases). |
| **P2.2** completion semantics | **Done** | `completed` is sticky (never auto-cleared by a progress write); end-of-book inferred (text: `total_pct ≥ .995` on last readable chapter; pages: `pct ≥ .999`); `finished_at` stamped once. | Completion-preservation and `finished_at` tests. |
| **P2.3** session-coalesced history | **Done** | `record_open` coalesces into the latest row for the **same work** only inside a 30-min window, otherwise inserts a new visit; `GET /history` keeps latest-row-per-work dedupe; `HistoryEntryView.pct` = whole-work `total_pct` (chapter fallback). | Session-window split test (SQL-aged `opened_at`), history-pct test. |
| **P2.4** save protocol | **Done** | Client: 700 ms debounce + **3 s minimum interval**, content-key dedupe, immediate beacon flush on `pagehide`/`visibilitychange`/route destroy (CSRF via query), offline queue remains. Server: optional client `updated_at`, 60 s stale-write guard returns the canonical row, identical-payload dedupe skips progress+history writes. | Stale-guard, dedupe + `updated_at`-unchanged, pagehide beacon tests; client throttle covered by e2e waits. |
| **P2.5** browser history / deep links | **Done** | `scrollRestoration = "manual"`; `?chapter=N&anchor=block:char` share links restore the exact block/line via `session.anchorAt`; chapter changes keep `replaceState` (no anchor); `pageshow.persisted` re-measures and re-arms saving. | `?anchor=4:0` lands the block exactly on the reading line; back/forward no longer fights restored scroll. |

### Deferred (explicitly not shipped in this pass)

1. **Chapter identity/hash anchor envelope** (`chapter_href` + sanitized-content hash, positions list): the numeric `(chapter_idx, block_idx, char_offset, chapter_pct)` anchor + weighted `total_pct` covers resume/reflow; exposing `chapters.href`/content hash and adding `text_chars`/position lists is a follow-up migration when cross-edit stability or "position N of M" is wanted. Tracked in `03-synthesis.md` P2.1/P2.2.
2. **RTL / vertical writing**: `page-progression-direction` is not exposed by the API; tap-zone mirroring and RTL column order remain follow-ups (finding F15).
3. **HUD auto-hide on inactivity** (focus toggle exists; automatic hide was not added to avoid re-pagination churn).
4. **Double-page spreads** on tablets/desktops.
5. **Per-device conflict resolution** (409 choose-newest) — the 60 s stale guard is the shipped, documented mitigation.

---

## 2. Files changed (high level)

**WASM / pagination engine**
- `crates/luthesca-wasm/src/novel/page_map.rs` (new, 20 kB) — pure line-boundary `PageMap` + 9 tests.
- `crates/luthesca-wasm/src/novel/wasm.rs` — `setPageGeometry`, `pageEnd`, `pageMapped`; page-map-aware `pageCount/pageTop/pageAt`; geometry invalidation on metrics/chapter/block changes.
- `crates/luthesca-wasm/src/novel.rs`, `pkg/*` (rebuilt; **114,215 B gzip** vs 350 KiB gate).

**Reader client (`web/js`)**
- `reader_novel.js` — orchestrator: measured band, page window/pin, paged pointer/wheel input, page turn/chapter crossing, deep-link restore, throttled save; split to stay under 800 LOC.
- `reader_novel_measure.js` (new) — live shell-band measurement + line/atomic box measurement.
- `reader_novel_pager.js` (new) — Pointer Events pager, sticky-safe document ownership helpers.
- `reader_novel_source.js` (new) — work/chapter fetch, tokenize, render.
- `reader_novel_progress.js` (new) — debounced/throttled PUT, dedupe, beacon, offline fallback.
- `reader_novel_search.js` / `reader_novel_prefs.js` (new) — extracted search and preference persistence (mode included).
- `reader_novel_config.js` — `readerModeFromPrefs`, `workProgression`, deep-link anchor parsing.
- `reader_novel_engine.js` — JS fallback page map mirroring the Rust algorithm.
- `web/js/views/{reader,history,series,ui,admin}.js`, `api_normalize.js` — mode handoff, honest progress display, admin accounts library-shape fix (pre-existing bug found by the newly reachable admin phase).
- `web/js/app.js` — pre-render scroll reset + manual scroll restoration.

**CSS**
- `reader.css` (paged rules extracted) + new `reader_paged.css` + `index.html` link — measured page window, page clip, document-ownership hooks, touch-action.

**Server**
- `migrations_library/0003_reading_progress_v2.sql` (new).
- `server/user_state/progress.rs` (new handler module, 445 LOC), `user_state.rs`, `user_state/history.rs`, `catalog.rs`, `catalog/detail.rs`.
- Tests: `tests/progress_v2.rs` (new), `tests/history.rs` (extended), `tests/common/mod.rs`.

**Tests / harness**
- `web/tests/reader_novel_shell_phase.mjs` (new) — real-shell regressions F1–F5 + deep link (works against fixture **and** external server).
- `web/tests/e2e-phases.mjs` — wire the new phases, re-issue CSS layer check (nine layers), admin timeout diagnostics removed, save-throttle wait.
- `web/tests/reader_novel_e2e.mjs` — surface harness mount errors.
- `web/tests/e2e-admin-libraries.mjs` — edit/disable semantics split (rescan only while enabled) and snackbar race fix.

---

## 3. Verification evidence (integrated tree)

| Gate | Command | Result |
|---|---|---|
| Rust format | `cargo fmt --all --check` (dev shell) | clean |
| Rust lint | `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| Rust tests | `cargo test --workspace` | **all green** — 291 wasm unit + 132 wasm-integration + 25/9/… server suites + 6 progress-v2 + 5 history + 3 doctests ignored; 0 failed |
| Modularity / secrets | `bash scripts/check-modularity.sh` | **PASS** — largest source 796/800, zero `unwrap/expect/panic` in 107 non-test Rust files, no secret leaks |
| WASM size | `scripts/build-wasm.sh` | **PASS** — 273,991 B raw / **114,215 B gzip** (31.8 % of 350 KiB budget) |
| Real-shell E2E (fixture) | `node web/tests/shell-e2e.mjs` | **364/364 PASS** (includes new F1–F5 + deep-link reader regressions) |
| Reader engine E2E | `node web/tests/reader_novel_e2e.mjs` | 85/88 — see pre-existing failures below |
| Real-server integration | `scripts/integration-smoke.sh` / `LUTHESCA_E2E_BROWSER=1 cargo test -p luthesca-server --test integration_e2e` | **PASS** — real binary + real SPA with the long-form reader phases: **150/150 external-server checks** (resume restores block 33/…, 16-page chapter swipe 3→4, `?anchor=` lands exactly) |

**Final re-run on the committed tree:** fixture shell E2E **364/364 PASS**, external-server browser E2E **150/150 PASS** (`LUTHESCA_E2E_BROWSER=1`), `cargo fmt/clippy/test --workspace` green, modularity + WASM-size gates green.

Commits (current branch): `4e79fd3` shell scroll contract, `cd75b2b` admin libraries envelope, `79f5de2` progress model/migration, `23cecc7` reader pagination/pager feature, `133a71a` E2E regressions/fixtures, `docs` commit for this analysis set.

### Pre-existing failures found (not introduced by this work, verified against a HEAD worktree)

- `reader_novel_e2e.mjs` has 3 failing checks at `8574cda` baseline: "host-provided TextCache replay sends CSRF…", "multi-work offline replay…", "uncached offline chapter reports the dedicated not-cached message". They reproduce unchanged on a clean `git worktree` of HEAD (85/88), so they are fixture/harness debt, not reader regressions. They should be triaged separately.
- `shell-e2e.mjs` at HEAD aborts in the admin phase because the admin **Accounts** panel called `libraries.find` on the `{ libraries, total }` envelope from `admin.libraries.list()` (pre-existing UI bug; admin phase never reached the rest of the suite). Fixed here (`views/admin.js` normalises the envelope), which is why the suite now runs 363 checks instead of 89.

---

## 4. Real-server integration result (PASS)

`scripts/integration-smoke.sh` runs three gates against the integrated tree: the assembled-binary smoke (SPA/assets/auth/CSRF/SIGTERM WAL release), the real-server seeded-catalog browser E2E, and the fixture-mode shell baseline. All three are green.

The real-server browser gate is the important one for this work: it starts the actual release-style server on the migration-managed SQLite database, scans a generated EPUB/TXT/CBZ/PDF catalog, drives the real SPA over CDP, and runs the same reader regression phases used in fixture mode (via `LUTHESCA_E2E_BASE_URL`). Recent-reader-side results on the real server:

- `F1: reopen restores the saved block at the reading line` — saved `block 33`, restored `derivedBlock 33`, scroll ~4.9 k px;
- `F1: reopen does not persist the chapter top over the saved position` — server row kept `block 33`;
- `P2.5: ?anchor=<block>:<char>` — block lands exactly at the 101 px reading line;
- `F4: mobile horizontal swipe` — page 3/16 → 4/16;
- `F5` — paginated mode survives a reload against server prefs; `total_pct`-weighted progress bars render.

To make the real-server catalog representative (its EPUBs are intentionally tiny), the E2E fixture now gives one bulk EPUB a long chapter and the DB state injector seeds the honest `total_pct`; production data already gets `total_pct` from the progress handler/migration 0003. Migration 0003 is exercised at real-server boot because the test databases are created through the embedded migrations.

---

## 5. Manual / device QA still required

Headless Chromium validates layout math and composition, **not** platform behaviour:

- iOS Safari + Android Chrome: URL-bar collapse (`dvh`/`visualViewport` timing), rubber-band/overscroll, momentum vs swipe thresholds, safe areas/notches, bfcache on iOS.
- Real fonts and late-decoding images (measurement invalidation path is implemented but only synthetic content was exercised).
- VoiceOver/TalkBack page announcements and touch exploration; keyboard-only pass on desktop.
- Low-end device measurement cost (line measurement is one read-only O(n-lines) pass per reflow; budget/fallback exists but has not been profiled on a slow phone).
- RTL/vertical EPUBs are not implemented yet (deferred item 2).

**Suggested manual matrix:** {iPhone Safari, Android Chrome, desktop Chrome/Firefox/Safari} × {portrait, landscape} × {font 14/18/28} × {long chapter, images/table/`pre`, RTL sample} × {online, offline, bfcache, reduced motion, screen reader}.

---

## 6. Follow-up backlog

1. Chapter href/content-hash + positions list for cross-edit/cross-device exact resume and "position N of M".
2. RTL/vertical writing (`page-progression-direction`, mirrored tap zones/swipe).
3. Fix the three pre-existing TextCache replay/offline harness checks.
4. HUD auto-hide and optional double-page spreads.
5. Per-device conflict resolution (409 with both candidates) beyond the 60 s stale guard.
6. Device QA from §5, then close the remaining `01-current-state.md` findings (F10/F15) with measured evidence.
