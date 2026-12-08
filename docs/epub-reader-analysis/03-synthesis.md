# 03 — Deep structural analysis: reflowable EPUB reader (pagination, mobile, position & history)

**Date:** 2026-12-07 · **Commit analysed:** `8574cda` (current `HEAD`) · **Lead:** root agent
**Scope:** the reflowable "novel/EPUB" pipeline only (`render_pipeline = "text"`): `web/js/reader_novel*.js`, `crates/luthesca-wasm/src/novel/`, the server user-state tables/API and the app-shell integration. Manga/PDF (`pages` pipeline) is out of scope except where it shares tables — note that the shared `reading_progress.pct` column already carries **pipeline-dependent semantics** (manga writes whole-work page fraction, novel writes chapter-relative fraction), which is the root of the misleading progress displays in §1.1.

**Verification:** [`04-verification.md`](04-verification.md) independently re-derived both causal chains from HEAD code/raw JSON and re-fetched key sources; its corrections are incorporated below (one PUT per reopen, corrected clip maxima/pairing, F7 code-only confidence, F9 inert-page-mode consequence, HUD overlap on desktop, session-vs-dedupe history wording).

**Implementation status (2026-12-08):** the P0/P1 items and the P2 core model in §7 below are **implemented and verified** on this tree — see [`05-implementation-report.md`](05-implementation-report.md) for the item-by-item status, files, gates and the explicitly deferred follow-ups (chapter hash/positions anchor envelope, RTL, HUD auto-hide, spreads, per-device 409 conflicts, device QA).

**Inputs**

| Document | What it is |
|---|---|
| [`01-current-state.md`](01-current-state.md) | Independent current-state fault analysis (15 findings, reproduced on the **real server + real SPA + headless Chromium at 390×844 and 1440×900**; raw evidence in [`repro/`](repro/)) |
| [`02-technical-research.md`](02-technical-research.md) | External technical research: 8 pagination architectures compared, 79 cited sources, line-boundary page-map algorithm, anchor v2/Locator model, session-based history, mobile UX contract, phased migration plan |
| [`04-verification.md`](04-verification.md) | Independent adversarial verification of both documents (claim-by-claim, evidence and citation spot-checks) |
| [`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json) | Raw CDP probe (28/28 checks): scroll-call stacks, PUT bodies, viewport rects, line-clip samples, History API reads |

**One-line verdict.** Both patient-reported symptoms are real, reproduced end-to-end, and are **design-level, not cosmetic**: (1) the app shell silently undoes the reader's restore and then persists the chapter top, so resume never works; (2) paginated mode is modelled as fixed `viewport_height` slices of one long column, so lines are cut in half and the page window cannot fit the mobile reading band, with no touch page-turn and no persisted mode. The server transport and the per-block content anchor are sound; the failures are in composition/geometry/semantics.

---

## 1. Executive summary

### 1.1 What the user is actually hitting

| Symptom (user words) | What is really happening | Root causes |
|---|---|---|
| "history to doesn't work for scrolling, it doesn't save position at all" | The reader *does* save a content anchor while you scroll (debounced PUT, 700 ms). But on **every open** the reader's restore scroll is immediately undone by the SPA shell (`app.js:529` scroll-to-top after `render()`), and the pending debounced save then reads the top of the chapter and **overwrites the server row with `block_idx: 0, pct: 0`** (measured: restore `scrollTo(7359/9659)` → `scrollTo(0)` in the same frame; server progress `0.72 → 0`). Resume never works and History bars regress to 0 %. | **F1** (BLOCKER), **F8** |
| "history" (the History view) "doesn't work for scrolling" | History has no notion of scroll/page position at all: the server keeps one coalesced `read_history` row per contiguous work with only `(chapter_idx, opened_at)`; the History bar borrows `reading_progress.pct`, which is **chapter-relative**, and renders it as whole-work % (measured: `pct 0.75` on chapter 2/4 → bar **75 %**, true whole-work **43.8 %**). "Continue Ch. N" deep-links only `?chapter=N`, i.e. the chapter top. | **F6** (MAJOR), **F11** (MINOR), **F1** |
| "paginated mode is not reliable" (desktop) | Page breaks are computed as `content_top = page_idx × viewport_height`, not line boundaries; the prose is translated by that value inside a clipping stage. With line-height 28.8 px and a 668/700 px page window, **6 of 19 mobile and 6 of 14 desktop page transitions visibly slice a text line** (cuts up to 18.17 px of a 20 px line box). | **F2** (BLOCKER) |
| "…it feels like shit in Mobile" | The paginated page window is `min(100dvh − 176px, 720px)` = **668 px** at 390×844, but the unobstructed band between the sticky 64 px appbar and the fixed floating HUD is only **627 px** → **≥41 px of every page (≈1.4 lines) is permanently behind the HUD** (145 px covered at the natural scroll position once the fixed bottom nav is included). The document still scrolls in "paginated" mode. Toggling mode while scrolled deep leaves the page window at `stage.top = −137 px` (mobile); there is **no swipe/tap page turn at all** — only HUD buttons and keyboard; the reader **mode is never persisted**, so every reopen is continuous again. | **F3** (BLOCKER-mobile), **F4**, **F5**, **F9**, **F10** |

### 1.2 The five structural defects (why this is not "a handful of bugs")

1. **D1 — Wrong page model.** A "page" is defined as a fixed-height vertical slice of one continuous column (`k × viewport_height`). Pages therefore have no relationship to lines, paragraphs, headings or blocks. Any viewport/line-height combination where `viewport_height mod line_height ≠ 0` cuts lines. No local patch to `goToPage` can fix this; page boundaries must come from **measured line geometry** (or browser column fragmentation, which is line-monolithic by spec). → Research §2, P0.
2. **D2 — Missing layout contract between shell and reader.** The reader guesses shell chrome height twice: CSS `100dvh − 176px` for the stage and `12 % × window.innerHeight` for the reading line. The actual chrome (sticky appbar, floating HUD, fixed bottom nav, safe areas, browser URL bar) is neither measured nor reserved, and ownership of *document* scroll is undefined — the SPA shell and the reader both write `window.scrollTo`. Result: pages clipped behind chrome, restore undone, mode toggles leaving the page off-screen. → P0/P1.
3. **D3 — Input model is desktop-only.** Page turns exist only as HUD buttons and a keyboard map; there are no pointer/touch handlers and no `touch-action`/`overscroll-behavior` contract. On a phone the primary gesture does nothing. → P1.
4. **D4 — Persistence semantics are under-specified and pipeline-dependent.** The same `reading_progress.pct` column means "fraction of book" for manga/PDF (`reader_manga.js:267`: `(page+1)/pageCount`) but "fraction of chapter" for novels (`anchor.rs:116-126`), and every shared consumer (`views/ui.js:369-374`, work cards, History) renders it as whole-work progress. Pages are derived from viewport and are never persisted (correct) yet the mode that produced them is not persisted either; "completed" is inferred from a viewport-dependent last page; the server ignores the client `updated_at` despite the schema's LWW comment (stale tab/offline replay always wins). The *anchor vocabulary itself is good* (block + UTF-8 byte offset + chapter fraction) — it needs a work-level progression, a chapter identity/hash, and a documented save/conflict protocol. → P2 (schema v2).
5. **D5 — History is the wrong shape.** History is a per-work "last chapter" list derived from progress writes, not sessions/visits, and it contains no intra-chapter position; the UI therefore cannot reflect scrolling even when saving works. → P2 (session model) + P0 display fix.

### 1.3 What must happen (recommended order)

- **P0 — correctness (days):** fix the shell/reader scroll contract (one-line move + regression test); make paginated page breaks line-correct (CSS multicol first, measured line-map as the deterministic target); size the page window from *measured* chrome and pin the document while paginated; stop displaying chapter-relative `pct` as whole-work progress.
- **P1 — mobile UX:** pointer-based tap-zone/swipe pager with `touch-action`/`overscroll-behavior`, persist mode, page-turn across chapter boundaries, HUD auto-hide, safe-area/visualViewport handling, a11y page announcements.
- **P2 — durable model:** anchor v2 (chapter href/hash + chapter/total progression + position list), server-computed whole-work %, session-based history, `completed`/`finished_at`, LWW/session conflict rule, deep-link anchors.

The full plan with file-level scope and acceptance criteria is in **§7**.

---

## 2. Evidence base (what was actually measured)

The current-state analysis ran the **real** stack, not a fixture: `nix build .#default` server on a loopback port with the synthetic 13-work catalog plus a generated 9,345-word / 57 KB TXT novel (`The Long Tide`, 4 chapters), real admin bootstrap/scan, real SPA in headless Chromium 154, viewports 1440×900 and 390×844 (touch emulation), CDP instrumentation (`Page.addScriptToEvaluateOnNewDocument`) wrapping `scrollTo`, `fetch`, `sendBeacon` and `history`. Raw results: [`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json) (28/28 checks passed); screenshots in [`repro/`](repro/).

| Measurement | Mobile 390×844 | Desktop 1440×900 |
|---|---|---|
| Restore scroll | `scrollTo(9659)` at `reader_novel.js:469` | `scrollTo(7359)` at `reader_novel.js:469` |
| Framework override | `scrollTo(0)` immediately after, stack `app.js:529` | same |
| Saved `reading_progress.pct` before → after reopen | **0.72 → 0** | **0.72 → 0** |
| First debounced PUT after mount (one write; appears twice in `putBodies` because overlapping probe snapshots are concatenated) | `{block_idx:0, char_offset:0, pct:0}` | same |
| Page window | 668 px; unobstructed appbar→HUD band 627 px; HUD top 691; nav top 763 | 700 px; appbar→HUD 756 px |
| Document in paginated mode | `scrollHeight 1157` vs `clientHeight 844` (max scroll 313) | `1048` vs `900` (max scroll 148) |
| Mode toggle from `scrollY 2600` | re-clamped to 313, `stage.top = −137` (201 px under appbar) | re-clamped to 148, `stage.top = +32` |
| Line slicing | 6/19 transitions, max cut **18.17 px** of 20 px line box (page 1→2) | 6/14, max 17.09 px |
| Touch swipe | page unchanged (4/20 → 4/20) | unchanged (keyboard `ArrowRight` works: 4 → 5) |
| Mode after reload | `continuous` | `continuous` |
| History seed `{chapter:2, pct:0.75}` of 4 chapters | bar **75 %** (true work progress **43.8 %**); "Continue Ch. 2"; after Continue `pct → 0`, `scrollY 0` | same |

Refuted hypotheses (important, saves remediation effort): the beacon/CSRF transport is sound (server accepts `POST /progress/{id}` + `?csrf_token=`; the last offset is not lost in transport — only in content); `offsetTop` measurement and the applied `translate3d` share the prose border-box origin (no padding drift). See [`01-current-state.md`](01-current-state.md) §5.1, F12/F13.

---

## 3. Root-cause chains

### 3.1 Symptom 2 — "it doesn't save position at all" (F1 + F8)

```
open /reader/:id
  └─ views/reader.js: mountNovelReader({ progress: work.progress })
       └─ reader_novel.js mount()
            loadChapter(chapter, {restore:true}) → pendingRestore = anchor
            measure()
            restoring = true → restoreAnchor(anchor) → window.scrollTo(target)   ← CORRECT
            ready = true; (queueProgress suppressed while restoring)
  └─ router: await module.render(ctx) returns
       └─ app.js:529  window.scrollTo({top: 0, behavior: "instant"})              ← DESTROYS IT
            └─ scroll event → rAF debounce → queueProgress()
                 └─ 700 ms later saveProgress()
                      currentAnchor(): scrollY=0 ⇒ readingContentY()=0
                      ⇒ PUT {chapter_idx, page_idx:0, block_idx:0, char_offset:0, pct:0}
                      ⇒ server upsert overwrites the real anchor              ← SELF-PERPETUATING
  └─ next open: work.progress is now 0 ⇒ nothing to restore ⇒ "position was never saved"
```

The clobber is not dependent on the scroll listener: `mount()`'s own rAF callback clears `restoring` and calls `queueProgress()` (`reader_novel.js:107`), so the top-of-chapter save happens regardless. Because the clobbered save also writes `completed:false`, a finished book loses completion; because `read_history` is written in the same transaction with `opened_at = now`, the History row reorders/appears fresh while its bar reads 0 %. The POS persistence path is therefore **correctly built but sequenced against the shell's scroll policy**.

### 3.2 Symptom 1 — "paginated mode is not reliable, feels like shit in Mobile" (F2/F3/F4/F5)

```
measure(): per-block offsetTop/offsetHeight → WASM paginate()
  page_count = ceil(content_height / viewport_height)
  page_k top = k × viewport_height          ← lines are NOT consulted; cuts are structural
goToPage(k): prose.style.transform = translate3d(0, -k×viewport_height, 0)
  stage: .novel-stage--paged { height: min(100dvh − 176px, 720px); overflow: hidden }
  → at 390×844 the page is 668 px, but the visible band is 627 px (appbar 64 → HUD 691);
    document still scrolls, in-page text under HUD/nav is unreachable
setMode(): swap class, re-measure, restore page index — never touches window.scrollY
  → toggling from continuous scroll deep in the chapter leaves the page window partly
    above the viewport (stage.top = −137), and nothing scrolls it back into view
input: HUD buttons + keyboard only; no pointer/touch/gesture/touch-action at all
mode: not in progress payload, not in /prefs, host passes no mode ⇒ always continuous on open
paging model: no next-chapter path in paginated mode (`.novel-reader[data-mode="paginated"]
  .novel-chapter-nav { display:none }`), so on a phone the only way forward is the TOC
```

---

## 4. Consolidated findings (current state)

The authoritative detail is [`01-current-state.md`](01-current-state.md) §6; this table is the lead's merged, deduplicated view grouped by structural defect.

| # | Finding (merged) | Sev | Conf. | Structural defect |
|---|---|---|---|---|
| F1 | SPA `scrollTo(0)` after render destroys restore; next save overwrites anchor with chapter top on every open | **BLOCKER** | CONFIRMED (runtime + code) | D2 |
| F2 | Page breaks are fixed `k×viewport` slices; 6/19 mobile (≈32 %, fixture-specific) and 6/14 desktop (≈43 %) transitions slice a line (up to 18.17 px of a 20 px box; desktop max 17.09 px top / 17.64 px bottom) | **BLOCKER** | CONFIRMED (DOM probe) | D1 |
| F3 | Mobile page window (668 px) > unobstructed band (627 px); ≥41 px/page permanently behind HUD, 145 px covered at rest; doc still scrolls | **BLOCKER (mobile)** | CONFIRMED | D2 |
| F4 | Mode toggle ignores document scroll; no touch/pointer/swipe page turn; no next-chapter path in paginated mode | **MAJOR** | CONFIRMED | D2/D3 |
| F5 | Reader mode never persisted (payload/prefs/host) → always continuous on reopen | **MAJOR** | CONFIRMED | D4 |
| F6 | `pct` is chapter-relative for text works but rendered as whole-work progress (75 % vs 43.8 %; manga rows are already whole-work, so the same column means two things); History has only chapter; Continue resets to chapter top | **MAJOR** | CONFIRMED | D4/D5 |
| F7 | No server-side LWW/session guard; stale tab/offline replay/clobbered save always wins (schema comment claims LWW) | **MAJOR** | LIKELY (code-confirmed; no preserved two-writer trace) | D4 |
| F8 | Anchor sampled at 12 % innerHeight and clamps to content 0 at scroll top; any save at top writes pct 0 | MODERATE | CONFIRMED | D2/D4 |
| F9 | Mounting with `mode:'paginated'` never adds the paged class: stage stays natural-height, `pageCount = 1`, page mode is inert (no test mounts paginated; host never passes it) | MODERATE | CONFIRMED (code) | D1 |
| F10 | URL-bar/`dvh` reflow re-paginates and restores only a page index; late images/fonts can invalidate measured geometry; oversized images/tables clipped with no inner scroll | MODERATE | HYPOTHESIS | D2/D4 |
| F11 | History coalesces only consecutive same-work saves (GET dedupes per work), has no intra-chapter offset and cannot represent scrolling | MINOR | CONFIRMED | D5 |
| F12 | Beacon/CSRF transport is sound (refuted hypothesis) | MINOR | CONFIRMED | — |
| F13 | Measurement origin vs transform origin consistent (refuted hypothesis) | MINOR | CONFIRMED | — |
| F14 | `completed` is recomputed from the clobbered position; regresses to false on reopen; continuous check uses full `innerHeight` | MINOR | LIKELY | D4 |
| F15 | No RTL/`page-progression-direction` handling for reflowable books | MINOR | HYPOTHESIS | D3 |

**Why the green test suites missed all of it** — the novel E2E suite mounts `mountNovelReader()` into a bare `#root` with a fixture server: no `app.js`, no router, no appbar/bottom-nav/HUD, no shell `scrollTo(0)`, no History view, no real touch, no line-boundary assertions, desktop-first (mobile gets only 2 assertions), and its "reopen restores" check re-mounts directly — i.e. the exact composition that breaks is the part the harness replaces. The real-server E2E (`web/tests/e2e-phases.mjs`) does navigate the reader and asserts a PUT fires, but never asserts *what* is persisted on reopen or where restore lands. The failure mode is composition failure between individually correct parts; see [`01-current-state.md`](01-current-state.md) §7 for the 11 concrete blind spots.

---

## 5. What "done well" looks like (from the technical research)

Summarised from [`02-technical-research.md`](02-technical-research.md); the full matrices, algorithm and citations live there.

### 5.1 Pagination: measure, don't divide

- **Root rule:** a page boundary must land on a line boundary (or an atomic box boundary), and pages must be derived from measured geometry, not from `k × viewport_height`. CSS Fragmentation guarantees line boxes are monolithic ("Since line boxes contain no possible break points"), which is why mature readers piggyback on column fragmentation instead of slicing a translated column.
- **P0 mechanism — CSS multi-column column-strip** (epub.js/foliate-js/Readium CSS approach): fixed-height prose box, `column-width` = page width, `column-gap`, `column-fill: auto`, clip the stage and translate/scroll horizontally by one page width per turn. Line-correct by browser construction, tiny JS, keeps DOM/search/selection intact. Known risk: WebKit fragmentation quirks (RTL/vertical), mitigated by the target architecture.
- **Target mechanism — line-boundary page map** (the project's strength: deterministic Rust/WASM): JS measures line boxes via `Range.getClientRects()` grouped by `y`, plus atomic boxes (`img/svg/table/pre/figure/hr`); WASM computes `PageMap { pages: [{start,end}] }` snapped to line boundaries (pure, unit-testable in Rust, no browser dependency for the math). Rendering: clip wrapper sized to `pages[k].end − start`, translate prose by `−start`. This is the spec'd replacement/fallback and should be unit-tested like `paginate.rs` is today.
- **Anchor↔page:** anchor resolves to content-space `y`; page = last page with `start ≤ y`; page → anchor = first line at `page.start` → `(block_idx, char_offset)`, refined in JS. Page index stays derived/transient — never persisted.
- **Measurement invalidation:** `ResizeObserver(stage)`, `visualViewport.resize`, orientation change, `document.fonts.ready`, image `load/decode`, typography/chapter change; debounce 120–200 ms; capture anchor before re-measure, restore after, suppress saves while restoring (the reader already has a `restoring` flag — the hook exists).
- **Positions, not pages, in persistence/UI:** Readium deliberately has no page concept for reflowable books; it uses `positions`/`totalProgression` because pages are viewport-dependent. Page labels should be local affordances only ("3 / 11 in this chapter").

### 5.2 Mobile UX contract

Pointer Events + `setPointerCapture` (not Touch Events) for tap zones (left/right/middle) and horizontal swipe; `touch-action` on the paged surface; `overscroll-behavior: contain` to stop scroll chaining/rubber-band leaks; page window sized from `dvh` **minus measured chrome** (`ResizeObserver` on appbar/HUD/nav, CSS custom property) rather than the magic `176px/200px`; `visualViewport.resize` invalidation; safe-area insets; RTL tap-zone mirroring and `page-progression-direction`; keyboard map preserved; `aria-live` page announcements; reduced-motion-aware turn animation; document scroll pinned/locked while paginated (the current "paginated but still document-scrollable" hybrid must go); page turn across a chapter boundary continues into the next chapter.

### 5.3 Position model (schema v2) and honest progress

- Keep the numeric anchor (ao3instance parity, already good) and add a Readium-Locator-shaped envelope: `chapter_idx + chapter_href + block_idx + char_offset (UTF-8, documented) + block_fraction + chapter_progression + total_progression + chapter_content_hash + schema_version`. Reconstruction ladder: exact block/char → chapter progression (hash mismatch) → total progression (chapter gone) — the same 3-level clamp `anchor.rs` already implements at chapter scale.
- **Whole-work % must be computed from chapter length weights**, e.g. `total_progression = (chars_before_chapter + chapter_progression × chapter_chars) / work_chars` using `chapters.word_count` (already in SQLite and exposed to the client) or a new `chapters.text_chars` at scan time. Do **not** use `chapter_idx / chapter_count` or raw chapter `pct`.
- `completed` = reached the end of the last readable chapter (`total_progression ≥ ~0.995` + end-of-content) or explicit "mark complete"; store `finished_at`; never infer from `page_idx == page_count−1` of a viewport-dependent paginator. **Product decision [J]:** preserve completion on reopen (show "re-reading" instead of auto-clearing) — this reverses today's recompute-on-every-save behaviour.
- Multi-device: server assigns the canonical `updated_at`; add a session/seq rule (or at minimum a monotonic guard + "incoming is behind the stored row by > tolerance" rejection) so a stale tab/offline replay cannot silently regress the position.

### 5.4 History semantics

Split the two concerns the current schema conflates:

| Concern | Storage | Update | Used for |
|---|---|---|---|
| Current position | `reading_progress` (one row per account/work): anchor v2, `completed`, `finished_at` | throttled ~5–10 s while reading; immediate on chapter/mode change; flush on `visibilitychange:hidden` / `pagehide` | resume, Continue-reading, progress bars |
| Reading history | append-only **sessions** (`opened_at`, `last_read_at`, chapter at activity) coalesced by a ~30–60 min window | on open + heartbeat | History screen ("all visits" optional), stats |

Continue-reading ordering should come from `reading_progress.updated_at` (stable during a session), not from the history-row order (which currently churns on every progress save). History shows latest session per work; both are user-deletable. Transport: keep the existing (working) debounce + `sendBeacon` CSRF-query flush + IndexedDB offline queue; add a minimum save interval, dedupe identical payloads, and flush on deliberate navigation/exit, not `unload`.

### 5.5 Browser history / deep links

`history.scrollRestoration = "manual"` for the reader route (the content anchor is the source of truth); keep `replaceState` for chapter changes (Back should leave the reader, matching most reading apps); deep-link contract `/reader/:id?chapter=N` (+ optional `&anchor=block:char` for future bookmarks/search results — never a page index); on `pageshow.persisted` (bfcache) re-measure and re-sync from the anchor; invalid/out-of-range chapter anchors clamp with a status message.

---

## 6. Target architecture (mapped to this codebase)

From [`02-technical-research.md`](02-technical-research.md) §7, with the lead's scoping decisions:

```
web/js/
  reader_novel.js              orchestrator: lifecycle, chrome, save queue (shrinks)
  reader_novel_pager.js   NEW  page surface: page-map consumption, translate/clip or column-strip,
                               pointer tap-zones/swipe, keyboard, animation, aria-live
  reader_novel_measure.js NEW  DOM measurement: block rects, line rects (Range.getClientRects),
                               atomics, UTF-8↔UTF-16 mapping, caret/point mapping
  reader_novel_position.js NEW anchor v2 ⇄ content-y ⇄ page; payload build/parse; work progression
  reader_novel_engine.js       extended WASM session API (unchanged shape, JS fallback kept)
crates/luthesca-wasm/src/novel/
  paginate.rs             →    page_map.rs: Line/Atomic geometry → PageMap (pure, Rust unit-tested)
  anchor.rs                    extend with chapter/total progression + hash plumbing
  tokenizer.rs                 unchanged (server BlockRef parity is a strength — keep)
crates/luthesca-server/src/server/
  user_state.rs                progress PUT v2: validate anchor v2, store total_pct, completed/finished_at,
                               session upsert in one tx, conflict rule
  user_state/history.rs        session model + continue-reading query
migrations_library/
  0003_reading_position_v2.sql ADD columns on reading_progress/read_history/chapters (+ reading_sessions)
```

WASM additions (additive, keep existing names): `setLineGeometry(flat)`, `setAtomicGeometry(flat)`, `pageMap()`, `pageForContentY(y)`, `contentYForAnchor(...)`; `setMeasuredGeometry`/`estimate_geometry` stay for the JS fallback and tests. Server additions: `total_pct`, `position`, `chapter_hash`, `schema_version`, `finished_at`, sessions table, `chapters.text_chars`, a persisted reading-mode store (new column or account prefs `reader.mode` — decide, otherwise F5 is not fixed), **`chapters[].href` + sanitized-content hash exposed by `GET /works/{id}`** (today `ChapterView` returns only idx/title/page_count/word_count, so the client cannot send `chapter_href`/`chapter_hash`), additive API fields and dual-read v1 rows during migration. Migrations are additive only: `0001_init.sql` is checksum-immutable. No npm/bundler dependency is introduced by any of this (Paged.js/epub.js/foliate-js are references, not dependencies), and the project's `< 800 LOC/module`, WASM-size and modularity gates are all satisfiable by the split above.

---

## 7. Prioritised remediation plan

Effort sizes are engineering estimates (S ≤ 1 day, M 1–3 days, L 3–7 days) for one developer familiar with the codebase; ordering respects dependencies.

### P0 — make the two complaints go away (S–M, ~2–4 days total)

| # | Fix | Scope (files) | Acceptance |
|---|---|---|---|
| P0.1 | **Fix the shell/reader scroll contract (F1).** Move the framework `window.scrollTo(0)` *before* `module.render(ctx)` (or exempt views that declare scroll ownership, e.g. `ctx.scrollPolicy = "reader"`), so the reader's post-mount restore survives. Do not rely on the scroll listener alone: `mount()`'s own rAF queues a save as soon as `restoring` clears (`reader_novel.js:107`), so the regression test must assert the persisted anchor, not just the visual scroll. Add a regression assertion to the real-server E2E: open → scroll → leave → reopen → server anchor/PUT is not regressed and `window.scrollY` matches the restored target. | `web/js/app.js`, optionally `web/js/router.js`, `web/tests/e2e-phases.mjs` | Reopen restores the same paragraph; server pct after reopen equals the previous value (not 0); no progress write at chapter top on mount. |
| P0.2 | **Line-correct pagination (F2).** Ship the CSS multi-column column-strip pager as the P0 pager (measured page count from a content range, one page per turn, clip wrapper / translate by page width); keep the existing block geometry for continuous mode. Spec/implement the deterministic `page_map.rs` line-boundary target in parallel (unit-tested; becomes the fallback/exactness oracle). | `web/css/reader.css`, `web/js/reader_novel.js`, `crates/luthesca-wasm/src/novel/paginate.rs` (+ tests) | No page transition cuts a line at 320–430 px and font 14–28 px; page count from measured content; every line fully inside exactly one page (unit + DOM assertions). |
| P0.3 | **Shell-aware page geometry + scroll ownership (F3/F4/F8).** Measure appbar/HUD/bottom-nav/safe-area and set `--novel-page-height`; stage height = measured visible reading band; pin/lock document scroll while paginated (body overflow hidden + reader-owned scroll), so pages cannot be half-scrolled off-screen; on mode toggle scroll the page window into the visible band. Replace the `176px/200px` constants and the 12 % innerHeight reading-line constant with the measured reading band. | `web/js/reader_novel.js`, `web/js/reader_novel_measure.js`, `web/css/reader.css`, `web/js/shell.js` | Page window fully visible (top ≥ appbar bottom, bottom ≤ HUD top) at 390×844, 360×640, 1440×900; toggling mode any scroll position leaves page 1 line 1 visible; no document scrollbar in paginated mode. |
| P0.4 | **Stop lying about progress (F6, minimal version).** Display chapter position honestly now: either show `Ch. N · chapter-%` labels, or compute a client-side approximate work % from `chapter_idx/chapter_count` (explicitly approximate) until P2 lands the weighted `total_progression`; remove the `pct*100` whole-work bar for text works. Fix `completed` to not regress on reopen (do not overwrite a true completion with a top-of-chapter save). | `web/js/views/history.js`, `web/js/views/library.js`, `web/js/views/series.js`, `web/js/views/ui.js`, `web/js/reader_novel.js` | History/library cards no longer show chapter-% as book-%; a finished book stays completed after reopen. |
| P0.5 | **Persist the reading mode (F5) and honour the mount option (F9).** Store the mode explicitly — either account prefs (`reader.mode` via the existing `PATCH /api/v1/prefs` deep merge) or a `reading_progress.mode` column (needed if the mode should follow the work across devices) — and pass/restore it from `views/reader.js`; apply the paged class in `buildDom()` when mounting in paginated. | `web/js/reader_novel.js`, `web/js/reader_novel_config.js`, `web/js/views/reader.js` | Reload after choosing paginated stays paginated; both modes restore the anchor correctly. |

### P1 — make it feel native (M, ~3–5 days)

| # | Fix | Scope | Acceptance |
|---|---|---|---|
| P1.1 | **Touch pager (F4):** Pointer Events + `setPointerCapture`; left/right tap zones (HUD-safe), horizontal swipe with threshold/velocity, RTL mirroring, keyboard parity, `touch-action` on the surface, `overscroll-behavior: contain`; page-announcement `aria-live`; reduced-motion-aware turn | new `reader_novel_pager.js`, CSS | CDP touch swipe turns pages; no page turn while selecting/searching; no scroll chaining; VoiceOver/TalkBack announce page. |
| P1.2 | **Chapter boundaries in pagination:** last page → next chapter page 1 (and reverse), with `replaceState` chapter sync; keep TOC jump as chapter start; show a subtle end-of-chapter affordance instead of a dead disabled button | `reader_novel.js`, pager | Reading a whole book in paginated mode never requires the TOC just to continue. |
| P1.3 | **Real mobile hardening (F10):** `visualViewport.resize` + `ResizeObserver` invalidation, `dvh`/chrome re-measure, image/font invalidation, oversized atomics (scale/scroll), orientation/`pageshow.persisted` re-sync | measure module, pager | Orientation flip/URL-bar collapse keeps the same line at the reading position; late-loaded image does not shift the page map silently. |
| P1.4 | **HUD/reader chrome on mobile:** auto-hide HUD while reading (show on tap), dock to a reserved band, respect safe areas; keep 48 dp targets and keyboard access | `reader_novel_chrome.js`, CSS | No page text permanently hidden; HUD reachable one-handed; a11y unchanged. |

### P2 — durable model (L, ~1–2 weeks)

| # | Fix | Scope | Acceptance |
|---|---|---|---|
| P2.1 | **Anchor v2 + migration** (`schema_version`, `chapter_href`, `chapter_hash`, `chapter_progression`, `total_progression`, optional positions), dual-read v1; document UTF-8 byte contract; backfill `total_pct` for text rows from chapter weights and `total_pct = pct` for pages rows (manga already whole-work) | migration `0003`, server user_state + `catalog/detail.rs` (`ChapterView` must add `href` and a sanitized-content hash — it currently sends only idx/title/page_count/word_count), `reader_novel_position.js`, WASM/anchor glue | Old rows migrate (position preserved ± clamp); new rows reflow/device invariant; chapter edits clamp by progression with diagnostics. |
| P2.2 | **Honest whole-work progression + positions** server-side from `chapters.word_count`/new `text_chars`; expose `totalProgression`/`position` in work/history APIs; UI reads it | scanner/format payload, catalog/detail/history, UI | Book % monotonic for linear reads, matches true weighted progress (±1 %); "position N of M" stable across devices. |
| P2.3 | **Session-based history** (`reading_sessions` coalescing by 30–60 min window, dedupe identical payloads) + Continue-reading ordered by progress `updated_at`; keep DELETE endpoints/privacy | migration, history.rs, `views/history.js`, home rail | One row per reading sitting; Continue stable during a session; History reflects visits; deletion works. |
| P2.4 | **Conflict/save protocol:** server-assigned `updated_at`, session/seq or behind-by-tolerance rejection, canonical row in response, offline replay ordering (drop stale), minimum save interval; `completed`/`finished_at` semantics | user_state.rs, text_cache queue, reader save queue | Stale tab/replay cannot regress position; completion survives reopen; write rate bounded. |
| P2.5 | **Deep links & bfcache:** `scrollRestoration="manual"`, `?chapter=&anchor=`, `pageshow.persisted` re-sync, invalid-link clamping | router/reader, views | Back/forward and share links land on the right line; bfcache restore re-arms saving. |

### Test strategy (must ship with P0, not after)

- **Real-shell E2E route tests** (the gap that let F1 exist), built on the repo's existing zero-npm CDP harness (`web/tests/audit-support.mjs`; no Playwright/Puppeteer dependency): a headless test that uses the actual SPA + real server and asserts *UX outcomes*, not protocol fields: reopen restores the same block/pct; no top-of-chapter PUT after mount; page window rect inside the visible band; touch swipe turns pages; mode survives reload; History "Continue" restores intra-chapter position; line-boundary invariant for every page transition.
- **Rust unit tests for the page map** (style of existing `paginate.rs` tests): empty chapter, line exactly fits, line straddling boundary (must not split), atomic fitting/straddling/taller than page, headings, last short page, multi-byte anchors, anchor↔page round-trip, `total_progression` monotonicity.
- **DOM/JS contract tests:** measurement invalidation doesn't stack; save queue throttle/coalesce/offline replay order; URL/history state transitions.
- **Manual device matrix** (what headless cannot cover): iOS Safari + Android Chrome, portrait/landscape, URL-bar collapse, notched safe areas, bfcache, real fonts/late images, VoiceOver/TalkBack, RTL EPUB. Headless emulation validates math/layout but not platform behaviour — state this in the QA plan.

### 7.4 Implementation status

All P0.1–P0.5, P1.1–P1.4 and P2.1–P2.5 core items were implemented on 2026-12-08; see [`05-implementation-report.md`](05-implementation-report.md) for the code map, the exact semantics that shipped (weighted `total_pct`, sticky `completed`/`finished_at`, 30-min session history, 60 s stale-write guard + dedupe, 3 s client save throttle, deep-link `?anchor=block:char`), the test evidence (workspace Rust suites, modularity, WASM size, 363/363 real-shell E2E including new F1–F5 regressions) and the deferred backlog (chapter hash/positions anchor envelope, RTL, HUD auto-hide, spreads, per-device conflict picker, real-device QA).

---

## 8. Decisions needed from the product owner

1. **Page numbers vs positions.** Persist only positions/anchors (recommended, Readium-style) and show page numbers as a local "in this chapter" affordance — or keep a print `page-list` for EPUBs that have one?
2. **Completion semantics.** Auto-complete at end of last readable chapter vs explicit "Mark complete" button; does re-reading clear completion? (Recommendation: auto at ≥99.5 % + explicit override; never auto-clear.)
3. **History depth.** Latest session per work (default) vs "all visits" expandable; retention window; whether to store an opaque device id for cross-device labels (privacy tradeoff).
4. **Multi-device conflict policy.** Strict server-time LWW vs "behind-by-tolerance" rejection (409 + choose) vs per-device sequence — needs product sign-off because it affects "which device wins".
5. **RTL/vertical writing.** Ship `page-progression-direction` handling in P1 or defer until a RTL work exists?
6. **Double-page spreads (tablet/desktop).** Keep one-page-per-view in the pager interface now so spreads can be added later as a layout mode?
7. **Where the reading mode lives.** Account prefs (`reader.mode`, follows the user across books/devices) vs `reading_progress.mode` (per-work last mode) — needed to actually close F5; pick one before P0.5.

---

## 9. Risks / watch-outs

- **Measurement thrash on low-end phones** is the main P0 risk: measure lines once per layout epoch (read-only pass, one layout flush), debounce resizes 120–200 ms, measure top-level blocks only, keep a budget and fall back to column-fragmentation page count if exceeded.
- **Late layout changes** (web fonts, lazy images) silently change geometry and can re-introduce "position drifts": invalidation on `fonts.ready` + image load/decode is mandatory, not optional.
- **WebKit fragmentation quirks** for the multicol P0 (RTL/vertical, column-break offsets): keep the deterministic line-map path as the fallback and gate both in the device matrix.
- **Do not change the block/UTF-8 anchor vocabulary casually** — it is the one thing that is already right (ao3instance parity) and bookmarks/search/highlights share it; extend with an envelope, keep numeric parity, document the unit.
- **The `restoring` suppression and debounce are correct patterns** — reuse them for the new save protocol rather than inventing a second queue; avoid double-writers (`TextCache.enqueueProgress` + reader PUT) without an ordering rule.
- **Accessibility regressions** from a custom pager (focus order, screen-reader reading order, live announcements) must be in the definition of done; the existing keyboard map and `aria-live` status should be preserved.
- **Zero-bundler/WASM-size/modularity gates**: no npm dependency is added; **`web/js/reader_novel.js` is already at 797/800 LOC** (`scripts/check-modularity.sh`), so extract search/settings/beacon or chapter lifecycle before adding pager code and keep every new file under the ceiling; the shipped WASM is 110,976 B gzip vs the 350 KiB budget (ample headroom) but the new page map must be measured after landing (`scripts/check-wasm-size.sh`) and stay free of new crates.
- **Migration immutability**: `0001_init.sql` is checksum-guarded, so schema v2 must land as a new additive migration (`0003_…`); never edit applied migrations.

---

## 10. Reproduction

```sh
# From the repo root, inside the pinned env (the eval cache must stay in-repo):
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
  nix develop --option eval-cache false -c node docs/epub-reader-analysis/repro/probe_reader_cdp.mjs
```

The probe boots an isolated demo server under `.nix-state/reader-analysis/` on port 8911 (`scripts/ui-audit/demo.sh` with `LUTHESCA_UI_AUDIT_DIR`/port overrides), generates the long TXT fixture, scans it, then drives the real SPA over CDP at 390×844 and 1440×900 and writes [`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json) (28/28 checks). Use a throwaway state dir; stop the server afterwards (`demo.sh stop`). Current-state details/commands: [`01-current-state.md`](01-current-state.md) Appendix B.

---

## Appendix — evidence-to-claim map (spot-check trail)

| Claim | Primary evidence |
|---|---|
| Shell scrollTo(0) destroys restore; progress regresses | `repro/probe_reader_cdp.json` → `phases.resume.{desktop,mobile}.first.scrollCalls` / `putBodies`; code `app.js:529`, `reader_novel.js:102-108,454-471` |
| Page boundaries cut lines | `probe.json` → `phases.pagination.{mobile,desktop}.clip`; code `paginate.rs:254-267`, `reader_novel.js:491` |
| Page window does not fit mobile band | `probe.json` → `phases.pagination.mobile.fitStage/fittedGeometry`; CSS `reader.css:99-105,772-775` + `layout.css:287` |
| Mode toggle/scroll/input/mode persistence | `probe.json` → `phases.pagination.*` (`touch`, `keyboard`, `reload`, `paged.rects`); code `reader_novel.js:497-512,186-201` |
| Chapter-relative pct shown as work % | `probe.json` → `phases.history.phase`; code `anchor.rs:116-126`, `history.js:138-150`, `ui.js:369-374` |
| Beacon transport sound / measurement origin fine | `probe.json` + `01-current-state.md` F12/F13; server accepts POST+CSRF query (`user_state.rs:58-61`) |
| Target design, algorithms, citations | [`02-technical-research.md`](02-technical-research.md) §2–§8 (79 sources) |
| Claim-by-claim verification | [`04-verification.md`](04-verification.md) |
