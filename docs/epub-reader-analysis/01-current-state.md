# Reflowable (text) reader — current-state fault analysis

**Scope:** EPUB/FB2/TXT reader (`web/js/reader_novel*.js`, Rust→WASM `crates/luthesca-wasm/src/novel/`,
`crates/luthesca-server/src/server/user_state{,.rs,/history.rs}`, `migrations_library/`).
**Status:** analysis only — no application source was modified, nothing committed.
**Verification:** independently reviewed in [`04-verification.md`](04-verification.md) (APPROVED WITH CORRECTIONS); the corrections below have been applied.
**Date:** 2026-12-07 · **Repo revision:** `8574cda` (`fix(ui): repair search input keys, …`, 2026-12-07 10:41 −03:00)
**Deliverables:** this file + [`repro/probe_reader_cdp.mjs`](repro/probe_reader_cdp.mjs),
[`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json) (28/28 probe checks, raw values),
7 screenshots `repro/probe-*.png`.

---

## 1. Method

### Versions / environment

| Component | Version |
|---|---|
| Repo | `8574cda` (git rev-parse --short) |
| Server | `luthesca-server-0.0.2`, built by `nix build .#default` → `/nix/store/b1gnhba4hijyyk7w6lv8f1p8xyc2rifc-luthesca-server-0.0.2` |
| Rust / cargo | `rustc 1.98.1`, `cargo 1.98.0` (nix dev shell) |
| Node | `v24.21.0` (nix dev shell) |
| Browser | Headless Chromium `154.0.8037.97` over CDP (`web/tests/audit-support.mjs` `CdpSession`/`PageDriver`) |
| Viewports | **390 × 844** (`Emulation.setDeviceMetricsOverride mobile:true`, touch emulation on) and **1440 × 900** (`mobile:false`) |

### Server harness / fixtures

Started the real demo stack **in an isolated state dir** (not the other workflow's `.nix-state/ui-audit`):

```bash
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 \
nix develop --option eval-cache false -c bash -lc \
  'LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 scripts/ui-audit/demo.sh start'
```

This builds + runs the real Axum server (port **8911**), bootstraps `admin`/`luthesca-dev`, generates the
13-work synthetic catalog (3 EPUB + 2 TXT novels, CBZ/PDF), scans it and seeds auditor progress.
The bundled EPUB chapters are tiny (29–39 words), so for pagination geometry I generated one long TXT
fixture and re-scanned through the real admin API:

```bash
# 57,460-byte / 9,345-word "The Long Tide.txt", 4 chapters (ch1 = 2,976 words) written under
# .nix-state/reader-analysis/library/novels/; then POST /api/v1/admin/scan (discovered=14 changed=1)
# work id: 01a25360-23f2-7610-bb5b-c9ce523fa96b   (format=txt, render_pipeline=text, 4 chapters)
```

### Probe

[`repro/probe_reader_cdp.mjs`](repro/probe_reader_cdp.mjs) drives the **real web app** (`web/index.html` +
`web/js/app.js` shell/router) against the real server. It injects a `Page.addScriptToEvaluateOnNewDocument`
shim that records every `window.scrollTo` (with stack), every `/api/v1/{progress,prefs,history}` fetch
(method/body/status), every `navigator.sendBeacon`, and every `history.pushState/replaceState`, then:

- **Phase A (resume):** seed `reading_progress = {chapter_idx:1, block_idx:0, char_offset:0, pct:0.72}` for the
  admin account, open `/reader/<id>` (no `?chapter`), wait for mount + debounce; snapshot scroll calls, PUT
  bodies, `GET /works/:id` progress, `GET /history`. Desktop then mobile. A small “park on `/history`” step
  isolates the seed from the previous reader's pending writes.
- **Phase B (pagination):** open reader in continuous mode, `window.scrollTo(0, 2600)`, wait for the save,
  click the **HUD mode button** (`.novel-hud [data-novel-action="mode"]`), measure stage/appbar/bottom-nav/HUD
  rects, document scrollability, attempt a **touch swipe**, press **ArrowRight**, reload and check mode
  persistence. Line clipping is measured directly from the DOM: for every flipped page
  `k` the probe sets `#novel-prose { transform: translate3d(0,-k*pageHeight,0) }`, walks every text node with
  `Range.getClientRects()` and counts text boxes straddling the stage top/bottom edge.
- **Phase C (history/pct):** seed `{chapter_idx:2, pct:0.75}` on the 4-chapter work, reload `/history`, read the
  rendered row (title, Continue label/href, `aria-valuenow`), follow the rendered Continue affordance, then
  browser `history.back()`/`history.forward()`.

Run command (reproducible):

```bash
W=$(cat /tmp/longwork)   # 01a25360-23f2-7610-bb5b-c9ce523fa96b
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
BASE_URL=http://127.0.0.1:8911 WORK_ID=$W \
nix develop --option eval-cache false -c \
  bash -lc 'node docs/epub-reader-analysis/repro/probe_reader_cdp.mjs'
```

Also read (not only grepped): `reader_novel.js`, `reader_novel_config.js`, `reader_novel_chrome.js`,
`reader_novel_engine.js` (API surface), `views/reader.js`, `views/history.js`, `views/normalize.js`,
`views/ui.js`, `app.js` (router/dispatch), `router.js`, `text_cache.js` (progress queue/replay),
`crates/luthesca-wasm/src/novel/{paginate,anchor,wasm}.rs`, `server/user_state.rs`,
`server/user_state/history.rs`, `server/catalog/detail.rs`, `migrations_library/0001_init.sql`,
`web/css/{reader,layout,shell,views}.css`, `web/tests/reader_novel_e2e.mjs`.

---

## 2. Executive summary — the causes that actually explain the user symptoms

1. **The app shell destroys the restored position immediately after the reader restores it.** `app.js:529`
   runs `window.scrollTo({top:0})` *after* `await module.render(ctx)` (reader mount) returns; the reader's
   `mount()` already ran `restoreAnchor()` (`reader_novel.js:102-108` → `:454-471`). The very next debounced
   save (700 ms) then reads the now-top-of-chapter scroll position and **overwrites the server-side anchor with
   `block_idx:0, pct:0`**. Measured: restore `scrollTo(7359)` (desktop) / `scrollTo(9659)` (mobile) followed
   one frame later by `scrollTo(0)` from `app.js:529`; server progress 0.72 → 0; the first debounced save after
   mount (PUT t≈769–789 ms) carried `{block_idx:0, pct:0}`; `window.scrollY === 0` after mount. This is the
   primary cause of *“history doesn't save position at all”*.
2. **Paginated page breaks are fixed `k·viewport_height` slices, not line-aligned.** `paginate.rs:254-267`
   (`content_top = index * viewport`) and `goToPage` translates by `-pageTop` (`reader_novel.js:491`). With
   line-height 28.8 px and a 668 px mobile page window (668/28.8 = 23.19 lines) boundaries fall mid-line: the
   DOM probe found **6 of 19 page transitions show a visibly sliced line**, with cuts up to **18.17 px** of a
   20 px text box (desktop: 6 of 14, up to 17.09 px top / 17.64 px bottom).
3. **On mobile the page window never fits unobstructed inside the visible reading band.** `.novel-stage--paged`
   is `min(calc(100dvh - 176px), 720px)` = **668 px** at 390×844 (`reader.css:772-775`), but the appbar (64 px,
   `layout.css:287`) plus the fixed floating HUD (top at 691 px, `reader.css:357-375`) leave only **627 px**
   unobstructed → **≥41 px of every page (≈1.4 text lines) is permanently hidden behind the HUD**, and at the
   natural scroll position **145 px (21.7 %) of the page is covered** by HUD + fixed bottom nav. The document
   still scrolls in paginated mode (scrollHeight 1157 vs 844; max scroll 313) but nothing tells the user to
   scroll ~112 px to see the page.
4. **Mode toggling does not fix the document scroll position.** `setMode()` never touches `window.scrollY`
   (`reader_novel.js:497-512`). Toggling from a deep continuous scroll (scrollY 2600) leaves the page window at
   `stage.top = -137 px` on mobile (−137 ⟹ 201 px hidden under the appbar) / `+32 px` on desktop; the document
   only re-clamps to 313/148. There is **no touch/pointer/swipe page turn at all** — only the floating 48 px HUD
   buttons and keyboard (`bindEvents` `:186-201`; a real CDP touch swipe changes nothing).
5. **Reader mode is never persisted** (not in the progress payload, not in `/prefs`, and `views/reader.js`
   never passes `mode`; `normalizeOptions` defaults to `continuous`). Every reopen — and every History
   “Continue” — therefore lands in continuous mode, and because of cause 1 at the chapter top.
6. **`pct` is chapter-relative but rendered as whole-work progress, and the History view stores chapter only.**
   Stored `pct=0.75` on chapter 2/4 renders a **75 %** History bar while true whole-work progress is **43.8 %**;
   `read_history` has only `(work_id, chapter_idx, opened_at)` — no intra-chapter position — and “Continue Ch. N”
   carries only `?chapter=N`, so even a correct restore starts at the chapter top after cause 1 rewrites it.
   Every reopen also resets the bar to 0 %, which is the most plausible reading of “history doesn't work for
   scrolling”.

Secondary/contributing: no last-write-wins check server-side (a stale reader tab overwrites newer progress);
`completed` is recomputed at the top and regresses; mounting directly in paginated mode never adds the
`novel-stage--paged` class (latent).

---

## 3. Architecture / data-flow map

### 3.1 Reading position: scroll → anchor → PUT → DB → History UI

```
window scroll
  └─ reader_novel.js:187-188  this.onScroll = debounceFrame(() => { updateHud(); queueProgress(); })
        └─ queueProgress()                        reader_novel.js:534-538
              clearTimeout + setTimeout(700 ms)   TIMINGS.progress = 700   config.js:223,229-235
              (skipped when !ready || restoring || disposed)
        └─ saveProgress()                         reader_novel.js:540-559
              currentPayload()                    reader_novel.js:520-532
                currentAnchor()                   reader_novel.js:440-452
                  continuous: readingContentY()   reader_novel.js:436-438
                     = window.scrollY + readingOffset() - proseTop
                       readingOffset() = clamp(12% × window.innerHeight, 12..120)  :432-434
                     session.positionAt(contentY) → {blockIdx,charOffset,pct}
                  paginated: session.pageAnchor(pageIdx)   wasm.rs:377-381
              PUT /api/v1/progress/{work_id}      reader_novel.js:569-578 (keepalive, X-Luthesca-CSRF)
                  └─ on failure → TextCache.enqueueProgress + replay on `online`  :549-555; text_cache.js:708-793
  exit paths:
     visibilitychange hidden → flushBeacon()      reader_novel.js:195
     pagehide               → flushBeacon()       reader_novel.js:196
     destroy() (SPA route)  → flushBeacon()       reader_novel.js:121-124
        └─ sendBeacon(POST, ?csrf_token=…)        reader_novel.js:580-598 (server accepts POST: user_state.rs:58-61)

server: PUT/POST /api/v1/progress/{work_id}      server/user_state.rs:94-184
  load_work() → load_progress() → validate → upsert reading_progress (single row/account/work) :139-171
    updated_at = now_ms()  (client-supplied updated_at ignored — no LWW)                     :139,146-153
    history::record_open(tx, account, work, chapter_idx, updated_at)                         :167
  record_open: if latest read_history row is same work → UPDATE chapter_idx,opened_at; else INSERT
      history.rs:81-124   (coalesces all of a work's reading into ONE row: no per-scroll history)
  GET /api/v1/history: latest row per work (ROW_NUMBER rn=1), LEFT JOIN reading_progress for pct/completed
      history.rs:127-188  (entry.pct ← reading_progress.pct; entry.chapter_idx ← read_history.chapter_idx)

client History view: web/js/views/history.js
  normalizeHistory → normalize.js:34-54 (pct = raw.pct, chapter-relative, unchecked)
  progressLinear(entry.pct * 100)        history.js:138-139   ← chapter-relative pct shown as whole-work %
  labels: "Continue Ch. ${chapterIdx}"   history.js:142-147   ← no block/char/pct/mode in the URL
  href: /reader/{id}?chapter={N}         history.js:148-150
Library/work cards: pct(work.progress) → 0-100      views/ui.js:369-374; views/library.js:143-145

reader host / restore path: web/js/views/reader.js
  GET /works/{id} → work.progress                    reader.js:78
  requestedChapter = ?chapter ?? work.progress.chapterIdx ?? 1   reader.js:137
  mountNovelReader({ ..., progress: work.progress }) reader.js:140-169  (NOTE: mode not passed, :154)
  resolveOpeningChapter()                             config.js:196-207
  mount() → loadChapter(chapter,{restore:true})       reader_novel.js:92-93
        → pendingRestore = progressAnchorOf(progress) reader_novel.js:342; config.js:64-71
        → progressBelongsToChapter()                  reader_novel.js:117-119
        → restoreAnchor(anchor)                       reader_novel.js:102-108, 454-471
  onChapter → history.replaceState("?chapter=N")      reader.js:162-168 (chapter only!)
  app framework: await module.render(ctx) → window.scrollTo({top:0})   app.js:522-530 (line 529)  ← kills restore
```

### 3.2 Pagination

```
measure()                                       reader_novel.js:409-425
  metricsArgs(): paginated ? max(240, stage.clientHeight) : max(240, window.innerHeight)
                                                reader_novel.js:399-403
  flat = [node.offsetTop, node.offsetHeight] per .novel-block   :415-420
  session.setMeasuredGeometry(flat)             wasm.rs:241-259
      → paginate(&geometry, metrics.viewport_height)  paginate.rs:234-273
          content_height = max(top+height); page_count = ceil(content_height / viewport)  :240-252
          for index in 0..page_count: content_top = index * viewport                        :254-267
  pageCount = session.pageCount; if paginated goToPage(min(pageIdx, pageCount-1))           :422-423

goToPage(page)                                  reader_novel.js:488-495
  prose.style.transform = translate3d(0, -session.pageTop(page)px, 0)  :491  (pageTop == k*viewport)
  updateHud(); queueProgress()

CSS: .novel-stage--paged { block-size: min(calc(100dvh - 200px), 860px); overflow: hidden; contain: content }
     reader.css:99-105;  mobile 390: min(calc(100dvh - 176px),720px) → 668px at 844  reader.css:772-775
     .novel-prose { position:relative; padding: clamp(20px,4vw,56px) …; }              reader.css:107-122
     .novel-stage--paged .novel-prose { transform: translate3d(0,0,0); will-change:transform; transition 160ms }
                                                                                        reader.css:124-130

mode switch: setMode()                          reader_novel.js:497-512
  anchor = currentAnchor() → mode/class swap → nextFrame → applySessionMetrics → measure()
  → if anchor restoreAnchor(anchor) else if paginated goToPage(0)   (never resets window.scrollY)
HUD/keys:
  HUD mode/prev/next buttons                    reader_novel_chrome.js:70-88
  syncHud hides page controls unless paginated  reader_novel_chrome.js:238-256
  keyboard map (space/arrows/PageUp/Down/Home/End/m/[/])  reader_novel_chrome.js:288-302
  scrollByViewport() = window.scrollBy(0, 85% innerHeight)  reader_novel.js:222-225
  NO touch/pointer/swipe handlers anywhere in reader_novel*.js (grep: none)
```

---

## 4. Pagination deep dive

### 4.1 Geometry model (code)

`paginate()` models content space as `content_height = max(block.top + block.height)` and creates
`page_count = ceil(content_height / viewport_height)` pages whose starts are exactly
`page.content_top = page_idx * viewport_height` (`paginate.rs:240-267`). `page_top()` returns that value
(`paginate.rs:150-154`) and the reader translates the whole prose by `-page_top` (`reader_novel.js:491`).
A page is therefore **not a set of lines or blocks — it is a fixed-height vertical window**; the only
block-awareness in the projection is `position_at()`/`page_anchor()` to *name* the first block of a page
(`paginate.rs:280-299`, `wasm.rs:377-381`). The module doc even states the intent: “A block that straddles a
page boundary is reported as `(block_idx, within_block)`” (`paginate.rs:14-16`) — the boundary itself is never
snapped to a line or block.

`offsetTop` measurement and the applied transform share one origin: `.novel-prose` is `position: relative`
(`reader.css:108`) with no border, so `offsetTop` is relative to the prose border-box top (= stage top; padding
is inside the box), and `translate3d` also moves the prose border box. **Seed hypothesis “measurement offset vs
transform origin inconsistent by prose padding” → REFUTED** (no evidence of drift; page k starts exactly
`k×viewport` in the same coordinate space). Residual risk: adding a border/padding to `.novel-stage` or
changing `contain` would silently shift every page.

### 4.2 Page boundaries cut text lines — CONFIRMED (hypothesis accepted)

Measured with the DOM probe on “The Long Tide” ch. 1 (2,976 words) at both viewports; the probe sets the
transform for each page and counts text-line boxes (`Range.getClientRects()`) that straddle the stage edge.

| Viewport | page height | line box | text rect | pages | transitions w/ sliced top line | max top cut | max bottom cut |
|---|---|---|---|---|---|---|---|
| 390×844 | **668 px** | 28.8 px | ~20 px | **20** | **6 / 19** | **16.05 px** (JSON page idx 7) | **18.17 px** (page 1→2) |
| 1440×900 | **700 px** | 28.8 px | ~20 px | **15** | **6 / 14** | **17.09 px** (page 5→6) | **17.64 px** (JSON page idx 10) |

Examples from [`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json) (`phases.pagination.mobile.clip.pages`);
adjacent boundaries are complements of a 20 px text box: JSON idx 0→1 bottom cut 16.69 px ↔ idx 1 top cut
3.31 px; idx 1→2 bottom cut 18.17 px ↔ idx 2 top cut 1.83 px (each pair sums to 20 px). 668 = 23 × 28.8 + 5.6,
so the boundary phase is 5.6 px and paragraph spacing (0.9 em = 16.2 px) / heading sizes randomise it;
**6/19 ≈ 32 % is mobile-fixture-specific** (desktop 6/14 ≈ 43 %), the count depends on the viewport-mod-line-height
phase, paragraph margins and content — the *mechanism* holds for any metrics. Desktop 700 = 24 × 28.8 + 8.8 is
the same structural defect. **Severity: BLOCKER for “paginated mode is not reliable”.**

### 4.3 Mobile shell interference — the page window does not fit the visible band

Measured at 390×844 (`probe.json` → `pagination.mobile.fitStage` / `fittedGeometry` / `resume.mobile.rects`):

| element | rect (viewport coords) |
|---|---|
| appbar (sticky, 64 px) | 0 → 64 |
| reader header chrome (kicker/title/chapter) | 88 → 164 (scrolls away with document) |
| `.novel-stage--paged` at natural scroll (scrollY 0, **derived**: `stage.top = −137 + 313`) | **176 → 844**, height 668 |
| floating `.novel-hud` (fixed) | **691 → 755** |
| fixed compact bottom nav | **763 → 844** |
| document (paginated) | scrollHeight **1157**, clientHeight 844 → max scroll **313** |

Consequences:

- At the natural scroll position **145 px of the 668 px page window (21.7 %) is covered** (64 px by the HUD,
  81 px by the bottom nav). To clear the nav a user must scroll ~81–112 px; the app never does this.
- Even when “fitted” (scrollY 112 → stage 64 → 732), the fixed HUD (top 691) still covers the last **41 px**
  of the page. The unobstructed band between appbar bottom (64) and HUD top (691) is **627 px < 668 px**, so
  **there is no document scroll position at which a full page is unobstructed**: ~41 px (≈1.4 lines) is
  unreachable on every page.
- The CSS constant `calc(100dvh - 176px)` (`reader.css:772-775`) is `176 ≈ appbar 64 + bottom nav 81 + ~31 px
  margin`; it ignores the in-document reader header above the stage (`reader_chrome` 88→164) and the overlaid HUD
  (`--novel-hud-height: 64px` + bottom offset 89 px on mobile, `reader.css:25-34, 357-375, 759-761`).
- **The document still scrolls in paginated mode** (scrollHeight 1157 > 844), so scroll gestures move the whole
  page window (and browser overscroll / URL-bar reflow is possible) instead of turning pages.
- Desktop 1440×900: the stage is 700 px, appbar 64, HUD 820→884, no bottom nav; at scrollY 0 the stage
  (180→880) is within the 900 px viewport but its **bottom 60 px sit under the floating HUD**. A document scroll
  of ≈60 px (max scroll 148) clears appbar and HUD, so desktop still has a valid resting position — but it is
  not “fully visible” at scrollY 0. The defects that remain on desktop are line slicing (4.2), the HUD overlap
  and the mode-toggle scroll artifact (4.4).

### 4.4 Mode toggle while the window is scrolled — CONFIRMED

`setMode()` (`reader_novel.js:497-512`) swaps the class/anchor and re-measures but never resets or re-anchors
`window.scrollY`. The stage also shrinks from full chapter height to a fixed page window, so the browser
re-clamps the document scroll:

| | before toggle (continuous) | after toggle (paginated) |
|---|---|---|
| mobile 390×844 | scrollY **2600**, doc height ≈ 13,850 | scrollY **313** (clamped max), `stage.top = -137` (201 px under appbar), only 531 px of 668 visible |
| desktop 1440×900 | scrollY 2600 | scrollY **148** (clamped max), `stage.top = 32` (32 px under appbar) |

So a scrolled reader tapping the HUD layout button sees an arbitrary mid-chapter page window, partly/entirely
pushed under the sticky appbar, with no way to know where they are. Going paginated→continuous has the mirror
problem: the fixed-height stage disappears while scrollY stays at the old clamped value; `restoreAnchor` for
continuous re-scrolls only if `currentAnchor()` resolves (it uses `pageAnchor`, so usually yes) — but the
document reflow can clamp that target again.

Also latent: `buildDom()` always creates `class="novel-stage"`; the `novel-stage--paged` class is added only by
`setMode()` (`reader_novel.js:153` vs `:497-503`). Any host that mounts with `mode:'paginated'` leaves the stage
at natural height, so `metricsArgs()` (`:401`) uses the whole chapter height as the page viewport: `pageCount = 1`
and page mode is **inert** (page 1/1, no translation, no page turns) rather than broken-but-paginated. The app
never does this today (mode is never passed) and no test mounts with `mode:'paginated'` — harness calls use
default mode + `setMode()`.

### 4.5 Mobile input — no touch page turn, only the HUD/keyboard

`bindEvents()` registers only `window.scroll`, `window.resize`, `document.keydown`,
`visibilitychange`, `pagehide`, and the mount abort signal (`reader_novel.js:186-201`). A grep of all
`reader_novel*.js` finds **no** `touchstart`/`pointerdown`/`wheel`/`scrollend` handler; page turns are:
HUD prev/next buttons (`reader_novel_chrome.js:70-88`, 48 px buttons, floating pill at the bottom,
`reader.css:357-418`), keyboard (`Space/←/→/PageUp/PageDown/Home/End`, `reader_novel_chrome.js:288-302`) and
`nextPage/previousPage` handle methods. Runtime: a CDP touch swipe across the prose left the HUD page label at
`4 / 20` unchanged (`probe.json` → `pagination.mobile.touch`), while `ArrowRight` moved it to `5 / 20`.
The HUD is the only touch affordance, it overlays the bottom of the page window (4.3), and it does not turn
pages on tap outside its buttons.

### 4.6 Resize / URL-bar / `dvh` reflow

- `window.resize` → 180 ms debounce → `refreshLayout()` (`reader_novel.js:189-192, 475-486`): captures
  `currentAnchor()`, re-applies metrics, `measure()` (which itself calls `goToPage(min(pageIdx, pageCount-1))`),
  then `restoreAnchor(anchor)`. In paginated mode `restoreAnchor` only re-pages (`goToPage`), it does not
  re-position the document — after a mobile URL-bar resize (dvh change → stage height change → page count
  change) the document scroll clamp can again leave the page window partly under the chrome.
- `100dvh` in `.novel-stage--paged` plus `min(…,720px)` means iOS/Android URL-bar show/hide changes the page
  height by ~50–100 px, re-paginating the chapter and changing the page count under the user.
- Not runtime-tested on a real mobile browser (headless Chromium has a static viewport) → see §8.

### 4.7 Overflow / other content

`.novel-prose img,svg { max-inline-size:100%; height:auto }`, `pre { overflow-x:auto; white-space:pre-wrap }`,
`table { display:block; overflow-x:auto }` (`reader.css:197-247`) — horizontal overflow is handled, and block
heights are measured once per reflow. But an image/table taller than the page window is simply clipped by
`overflow:hidden` with no scroll inside the page, and `measure()` is only re-run on resize/mode/typography
(no content change/decoded-image re-measure hook), so late-loading images change block heights *after*
pagination → page boundaries/pages drift. Not reproduced (catalog EPUBs are text-only); flagged HYPOTHESIS.

RTL: the reader never sets `dir`/`direction` from the work metadata; only the manga reader has an RTL path.
Blank/front-matter chapters are skipped by `resolveOpeningChapter` (`config.js:196-207`) but an “empty
chapter” still paginates to one blank page (`paginate.rs:243-245`, `page_count=1`); safe. Selection and search
use CSS Custom Highlights (`reader_novel.js:675-683`) and are not affected by pagination geometry, except that
`jumpToHit` in paginated mode flips to the hit's page (`:653-664`) so the highlighted range can still be split
across two pages.

---

## 5. Position / history deep dive

### 5.1 Save triggers and gaps

| trigger | code | gap |
|---|---|---|
| scroll (rAF-debounced) | `reader_novel.js:187-188` → 700 ms debounce `:534-538` | writes whatever `currentAnchor()` says *now*; no check that this is newer than the stored row |
| page turn / chapter change | `goToPage` `:488-495`; `setChapter` sends previous payload via beacon `:742-754` | beacon flush of the *previous* chapter can race the new chapter's save |
| pagehide / visibilitychange | `:195-196` → `flushBeacon()` `:561-567` / `sendBeacon` `:580-598` | works (POST accepted by server, CSRF via query), but flushes the same possibly-clobbered anchor |
| SPA route destroy | `destroy()` `:121-124` → `flushBeacon()` | same |
| offline queue | `TextCache.enqueueProgress` + replay on `online` (`:549-555`; `text_cache.js:708-793`) | queue has no ordering/version guard; a replayed stale payload can overwrite a newer online save |
| server | upsert + `record_open` in one tx (`user_state.rs:139-171`) | no dedupe, no compare with `updated_at` |

The transport is **not** the problem: the beacon path is real and accepted (`user_state.rs:58-61` accepts
`PUT` *and* `POST`; the client sends a JSON Blob and appends `?csrf_token=`; verified working in the e2e test and
by code). The loss is caused by *what* is saved, not *how*.

### 5.2 The clobber chain (root cause of symptom 2), step by step

1. `mount()` loads the chapter, waits two frames, measures, then
   `restoring = true; restoreAnchor(anchor)` → `window.scrollTo(target)` (`reader_novel.js:100-108`).
   Measured target: **7359 px** (desktop, pct 0.72 of ch1) / **9659 px** (mobile).
2. `mount()` resolves → `await module.render(ctx)` resolves in `app.js:523` → **`window.scrollTo({top:0})`
   (`app.js:529`)** on the very next line. A `Page.addScriptToEvaluateOnNewDocument` wrapper records both calls
   with their stacks:
   `top=7359, t=73, at NovelReader.restoreAnchor (reader_novel.js:469)` then
   `top=0, t=74, at Router.handleNavigate (app.js:529)`.
3. The scroll to 0 fires the reader's scroll listener → rAF-debounce → `queueProgress()` → 700 ms later
   `saveProgress()` reads `currentAnchor()`. At scrollY 0, `readingContentY()` is
   `101 − proseTop(<0)` → clamped **0**, so `positionAt(0)` → block 0, pct 0 → `PUT {chapter_idx:1,
   `block_idx:0, char_offset:0, pct:0}`. Measured after reopen: **one** PUT per viewport
   (`{chapter_idx:1, block_idx:0, char_offset:0, pct:0}`, t≈769/789 ms), also queued by `mount()`'s own rAF
   callback when `restoring` clears (`reader_novel.js:107`) — so the clobber does not depend on the scroll
   listener; server `reading_progress` went **0.72 → 0** (desktop and mobile). In `probe_reader_cdp.json` the same
   write appears twice in `putBodies` because the probe concatenates overlapping `first`/`later` fetch snapshots
   (identical `t`/`updated_at`); only one write reached the server.
4. `GET /api/v1/works/:id` now reports `progress.pct = 0`; `GET /api/v1/history` reports pct 0 for the work;
   `read_history.chapter_idx` is whatever chapter was open. So the book always “restarts” at the chapter top,
   History bars collapse to 0 %, and a finished book loses `completed` (recomputed at top → false).
5. Because the host passes `work.progress` into the reader on every mount, this is self-perpetuating: each
   open overwrites with 0, so the next open has nothing to restore.

This is why the standalone e2e suite stays green: it mounts the reader directly and never runs `app.js`
(`reader_novel_e2e.mjs:279-330`), and its “reopen restores” check reloads the harness without the framework's
`scrollTo(0)` (`reader_novel_e2e.mjs:431-436, 476-486`).

### 5.3 Restore path details

`resolveOpeningChapter()` (`config.js:196-207`) → `loadChapter(restore:true)` sets
`pendingRestore = progressAnchorOf(progress)` (`reader_novel.js:342`), then `progressBelongsToChapter()`
(`:117-119`) gates restore on `progress.chapterIdx === this.chapterIdx`. `restoreAnchor()` resolves the anchor
through the WASM engine (`resolve` → `anchor.rs:164-195`) and scrolls so the anchor line sits at
`readingOffset()` = **12 % of `window.innerHeight`** (clamped 12–120 px: 101 px mobile / 108 px desktop), i.e.
just under the 64 px sticky appbar (`reader_novel.js:432-434, 454-471`). The alignment itself is reasonable; it
is simply undone afterwards (5.2). In paginated mode `restoreAnchor` does `goToPage(resolved.pageIdx)` and never
touches the document scroll (`:457`) — so a paginated resume would also be misaligned in the shell (4.3).

Anchors are content-anchored `(block_idx, char_offset, pct)` and survive reflow (`anchor.rs:116-126,
164-195`); `pct` is explicitly the **chapter-level character fraction** fallback (`anchor.rs:7-9`, tolerance
0.02 `:21`). The vocabulary is consistent on the wire; the *display* is not (5.5).

### 5.4 Server coalescing / history semantics

- `record_open` keeps **one `read_history` row per contiguous work** (updates the newest row if it is the same
  work, otherwise inserts) (`history.rs:81-124`). `GET /history` dedupes to the latest row per work
  (`ROW_NUMBER() … PARTITION BY work_id`, `history.rs:142-170`). `read_history` has only
  `(work_id, chapter_idx, opened_at)` (`migrations_library/0001_init.sql:180-187`) — **intra-chapter position is
  never stored in history**; the History view gets `pct` only because the query `LEFT JOIN`s
  `reading_progress` (`history.rs:160-166, 236-273`). Consequence: “history” cannot represent scrolling at all;
  it is a per-work last-chapter list.
- The server stores `updated_at = now_ms()` and never compares the client's `updated_at` (though the schema
  comment claims “Millisecond epoch for LWW conflict resolution”, `0001_init.sql:144`). Progress writes are
  plain last-write-wins by arrival order (`user_state.rs:78-86,139,146-153`). A second tab, a stale offline
  replay, or the clobbered top-of-chapter save always wins. (An earlier probe iteration showed a mounted
  reader's queued save overwriting an externally seeded row; that two-writer trace is not preserved in
  `probe_reader_cdp.json`, so this stays LIKELY / code-confirmed only.)
- `completed` is derived from the auto-saved payload (`isCompleted`, `reader_novel.js:514-518`) and stored in
  `reading_progress.completed`; because the clobbered top save recomputes it as false, completion state is lost
  on reopen (the library “continue reading” shelf filters `!progress.completed`, `views/library.js:203`).

### 5.5 `pct` semantics vs History / works-list display — CONFIRMED chapter-relative displayed as whole-work

Code: `pct` is chapter-relative (`anchor.rs:7-9, 116-126`; client `progressAnchorOf` just clamps it,
`config.js:64-71`); consumers treat it as 0–100 % of the work: `ui.js:369-374` (`pct()` = `pct*100`),
`views/library.js:143-145` (work card progress), `views/history.js:138-139` (History bar).
Runtime (`probe.json` → `phases.history.phase`): seeded `{chapter_idx:2, pct:0.75}` on the 4-chapter work →
`GET /history` returns `chapter_idx:2, pct:0.75`; History renders **`aria-valuenow="75"`** and “Continue Ch. 2”,
while true whole-work progress is `(2−1+0.75)/4 =` **43.8 %**. Also `chapterCount=4`; there is no whole-work
aggregation anywhere. Combined with 5.2, the same bar reads 0 % after any reopen.

### 5.6 Browser history / deep links

- The reader URL carries **only the chapter**: `history.replaceState({}, "", "/reader/{id}?chapter={N}")`
  (`views/reader.js:162-168`), triggered from `onChapter` after every chapter change. No block/char/pct, no
  mode, no page index. Deep links open the chapter but rely entirely on `work.progress` for the anchor — which
  is clobbered on that very load (5.2).
- SPA route change to a reader → `destroy()` flushes a beacon; back/forward re-mounts the reader from scratch
  and re-fetches `work.progress`.
- Runtime: after History → Continue and a `history.back()` + `history.forward()` round trip, forward lands on
  `/reader/<id>?chapter=2` at **scrollY 0, HUD 0 %** — position not restored (`probe.json` →
  `phases.history.phase.afterForward`).
- If the user's phrase means “browser history doesn't restore my scrolling”: true, by construction — the URL
  has no anchor state and the mount path ignores browser scroll restoration.

### 5.7 Mapping each user symptom to mechanism and evidence

| User symptom (interpretation) | Mechanism | Evidence |
|---|---|---|
| “history doesn't save position at all” = resume never works | restore is undone by `app.js:529`; next debounced save PUTs `pct:0`; server row overwritten | restore `scrollTo(7359/9659)` → `scrollTo(0)` same frame (stacks `reader_novel.js:469` / `app.js:529`); progress 0.72→0; PUT bodies `{block:0,pct:0}` |
| …= History view shows no/incorrect progress | History pct comes from the clobbered `reading_progress`; `read_history` itself has no offset; chapter-relative pct shown as whole-work | `history.rs:81-124,236-273`; `history.js:138-150`; runtime bar 75 % vs 43.8 %; bar 0 % after reopen |
| …= “Continue” from History ignores where I was | link is `?chapter=N` only; reopen clobbers anchor | `history.js:142-150`; runtime: seed 0.75 → Continue → progress 0, scrollY 0 |
| …= browser back/forward doesn't restore scroll | URL has only chapter; mount destroys restores | `reader.js:162-168`; runtime forward scrollY 0, 0 % |
| “paginated mode is not reliable, feels like shit on Mobile” = broken page breaks | fixed `k·viewport` slices cut lines | 6/19 transitions sliced, cuts up to 18.17 px; `paginate.rs:254-267`; `reader_novel.js:491` |
| …= page content hidden | page window 668 px inside a 627 px unobstructed band; doc still scrolls; HUD+nav overlay | `fitStage`/`fittedGeometry` in probe.json; `reader.css:99-105,772-775,357-375` |
| …= mode button behaves unpredictably | toggle keeps/relies on document scroll; no touch page turn | toggle 2600→313/148 clamp, stage.top −137/+32; swipe no-op; `setMode` `:497-512`; `bindEvents` `:186-201` |
| …= can't stay in paginated mode | mode never persisted; reload → continuous | `config.js:257`; `reader.js:139-166`; runtime reload check |

---

## 6. Finding table

Severity: BLOCKER / MAJOR / MODERATE / MINOR. Confidence: CONFIRMED (runtime probe + code), LIKELY (code path
clear, not fully reproduced), HYPOTHESIS (unverified).

| ID | Sev | Area | Claim | Evidence | Conf. |
|---|---|---|---|---|---|
| F1 | BLOCKER | persist/resume | App shell `scrollTo(0)` after `render()` destroys the reader's restored anchor; the next debounced save persists chapter-top (`block_idx:0,pct:0`), overwriting the saved position on every open. | `app.js:522-530` vs `reader_novel.js:92-108,454-471`; probe: scrollTo(7359/9659) then scrollTo(0) same frame, PUTs `{block:0,pct:0}`, server 0.72→0; `probe_reader_cdp.json` `phases.resume.*` | CONFIRMED |
| F2 | BLOCKER | pagination | Page breaks are fixed `k×viewport_height` content slices, never snapped to line boundaries; 6/19 mobile (≈32 %) and 6/14 desktop (≈43 %) transitions visibly slice a text line (up to 18.17 px of a 20 px line box; counts depend on the viewport-mod-line-height phase). | `paginate.rs:234-273` (esp. 254-267), `reader_novel.js:488-495`; probe clip counts mobile 6/19 (max 18.17 px), desktop 6/14 (max 17.09 px top / 17.64 px bottom) | CONFIRMED |
| F3 | BLOCKER (mobile) | pagination/geometry | Mobile page window (668 px) exceeds the unobstructed visual band (appbar→HUD = 627 px), so ≥41 px of every page is permanently behind the HUD; at rest 145 px (HUD 64 + nav 81) is covered; document still scrolls (max 313 px), so the page window can be half-scrolled out. | `reader.css:99-105,772-775,357-375`; `layout.css:287`; probe `fitStage`, `fittedGeometry`, `pagination.mobile.rects` | CONFIRMED |
| F4 | MAJOR | pagination/input | Toggling mode while scrolled does not reset/adjust the document scroll (stage.top −137 mobile / +32 desktop; scrollY clamped 2600→313/148); there is no touch/pointer/swipe page turn — only HUD buttons/keyboard. | `reader_novel.js:497-512,186-201`; runtime toggle geometry + CDP touch swipe no-op (`pagination.mobile.touch`) | CONFIRMED |
| F5 | MAJOR | mode persistence | Reader mode is never persisted (not in progress payload, not in `/prefs`, host never passes `mode`); reload/History-Continue always returns to continuous. | `config.js:257`; `reader_novel.js:520-532,717-733`; `views/reader.js:140-168`; runtime reload mode=continuous | CONFIRMED |
| F6 | MAJOR | history/pct | History has only chapter+opened_at; Continue link carries `?chapter=` only; `pct` is chapter-relative but rendered as whole-work progress (75 % bar for true 43.8 %); reopen resets bar to 0 %. | `history.rs:81-124,142-170,236-273`; `history.js:138-150`; `anchor.rs:7-9`; `ui.js:369-374`; runtime `phases.history.phase` | CONFIRMED |
| F7 | MAJOR | server concurrency | Server ignores client `updated_at` (no LWW); plain upsert last-write-wins, no dedupe. A stale reader tab / queued offline replay / clobbered top save always wins. | `user_state.rs:78-86,139,146-153`; schema comment `0001_init.sql:144` | LIKELY (code-confirmed; no preserved two-writer trace) |
| F8 | MODERATE | anchor capture | Reading position is sampled at `12 % × window.innerHeight` (101/108 px) and clamps to content y=0 whenever `window.scrollY=0`; any save at the top writes pct 0. | `reader_novel.js:432-442`; probe PUT bodies | CONFIRMED |
| F9 | MODERATE | pagination latent | `buildDom()` never adds `novel-stage--paged`; only `setMode()` does. Mounting with `mode:'paginated'` leaves the stage at natural height, so `metricsArgs()` uses the whole chapter height as the page viewport → `pageCount = 1` and page mode is **inert** (no translation, no page turns). No test mounts with `mode:'paginated'` (they call `setMode()`); the host never passes mode. | `reader_novel.js:144-153,399-403` vs `497-503`; `config.js:257` | CONFIRMED (code) |
| F10 | MODERATE | reflow | URL-bar/`dvh` reflow re-paginates and only restores a page index; document scroll is not re-anchored, so chrome can again cover the page; images/tables taller than the page window are clipped with no inner scroll (late image decode can also invalidate measured heights). | `reader_novel.js:189-192,475-486,409-425`; `reader.css:99-105,221-247`; not reproducible in headless static viewport | HYPOTHESIS |
| F11 | MINOR | history model | `read_history` coalesces only consecutive same-work saves (`history.rs:88-111`); `GET /history` deduplicates to the latest row per work (`ROW_NUMBER`, `:142-170`). No intra-chapter offset: “history” cannot represent scrolling/page turns, only last chapter. | `history.rs:81-124,142-170`; `0001_init.sql:180-187` | CONFIRMED |
| F12 | MINOR | save transport | Beacon path is sound: server accepts POST for `/progress/{id}` and CSRF via `?csrf_token=`; last offset is not lost in transport, only in content. | `user_state.rs:58-61,187-209`; `reader_novel.js:580-598`; e2e pagehide check | CONFIRMED (refutes hypothesis) |
| F13 | MINOR | measurement origin | `offsetTop` and the applied `translate3d` share the prose border-box origin (prose is `position:relative`, no border); no padding-origin mismatch. | `reader.css:107-130`; `reader_novel.js:415-421,491`; page alignment consistent in probe | CONFIRMED (hypothesis refuted) |
| F14 | MINOR | completion | `completed` is recomputed from the current (clobbered) position and written on every save, so a completed last-chapter flag regresses to false on reopen; also `isCompleted` continuous branch uses `window.innerHeight` (includes area under nav/HUD). | `reader_novel.js:514-518,529`; `user_state.rs:132-137`; `library.js:203` | LIKELY |
| F15 | MINOR | misc content | No RTL/dir handling for reflowable books; selection/highlight unaffected by pagination except hit jumps (range may span page turn). | `reader_novel.js:653-664,675-683`; no `dir`/`direction` in reader code or CSS | HYPOTHESIS (not reproduced) |

---

## 7. Why `web/tests/reader_novel_e2e.mjs` stays green (63 assertions)

The suite is a good unit/integration harness for the engine, but it never exercises the integration that
breaks: the app shell + real router + real server + mobile browser chrome.

1. **No app shell.** It imports `mountNovelReader` and mounts it into a bare `#root` in a generated page
   (`reader_novel_e2e.mjs:279-330`); `web/js/app.js`, `router.js`, the appbar, bottom nav and the
   post-render `window.scrollTo(0)` (`app.js:529`) are absent. The restore-destroyer (F1) cannot exist there.
2. **Its reopen path reloads the harness directly** (`reloadHarness()` `:431-436`; “reopen restores …” check
   `:476-486`), i.e. it re-mounts the reader the way the app *should* work — bypassing the app's `scrollTo(0)`.
3. **Mode is driven through the diagnostic handle**, `window.__handle.setMode('paginated')` (`:491, :543, :591,
   :647`), not the HUD button. The suite never asserts document `scrollY` or stage geometry after a toggle, so
   the shell scroll/clamp interaction (F4) is invisible (the *first* toggle actually happens from a scrolled
   view left by `phaseContinuous()`, which makes the gap more visible, not less).
4. **Desktop-first.** The 1440×900 viewport is used for the main continuous/paginated/search phases
   (`:53-54, :533-538, :747`); mobile 390×844 gets exactly two assertions — “multi-page window” and “zero
   horizontal overflow” (`:542-552`). There is no assertion that the page window is visible between appbar and
   bottom nav/HUD, no geometry of the stage rect, no line-boundary check.
5. **No line-boundary assertions** at all: pagination checks only `pageCount > 1`, the `translate3d` regex,
   page-label text and page-index movement (`:491-530`). F2 is invisible.
6. **No touch/pointer input**: page turns are tested with `ArrowRight`, `Space`, `End` and handle calls
   (`:501-528`); nothing dispatches touch events. F4's “no swipe” is invisible.
7. **No History view, no browser history**: the suite never navigates `/history`, never asserts
   `?chapter=`/`replaceState`, never tests back/forward (`grep history` → only `history.replaceState` in the
   fixture? none in the reader phase). F6/F5 are invisible.
8. **Fixture server only** — the header explicitly says “real-server E2E is PENDING-INTEGRATION” (`:24-31`); the
   fixture accepts the progress PUTs its own reader sends, so no clobber/ordering semantics are exercised.
   `reading_progress` is server-fixture state, not SQLite; `read_history` doesn't exist in the fixture.
9. **Short fixture chapters and synthetic HTML**: the fixture chapter has enough text for >1 page (pageCount
   assertions pass) but nothing measures line boxes vs page edges; also fonts in the bare harness differ from
   the app (the fixture page doesn't load the app's font stack, so line metrics/likely clipping differ).
10. **`pagehide` is simulated with `window.dispatchEvent(new Event("pagehide"))`** inside the reader's own
    phase (`:471`), not a real navigation/unload, so the beacon-vs-SPA-destroy interaction and the
    app's `scrollTo(0)` ordering never meet.
11. **Protocol/shape assertions instead of UX assertions**: the suite checks payload fields, ARIA labels and
    computed colors — all of which are correct in isolation; the failures are composition failures between
    correct parts (correct restore call + correct framework scrollTop reset; correct page count + wrong
    viewport placement).

Note: `web/tests/e2e-phases.mjs` **does** drive the real app shell + router (and can target the real server
via `LUTHEsca_E2E_BASE_URL`) and asserts the reader mounts, a preset applies, a progress PUT occurs and
`/history` renders — but it never seeds a non-zero anchor and then asserts what is restored, never checks
page geometry or `window.scrollY`, and never exercises touch/mode persistence. The blind spot is therefore
**"shell tests assert mount/existence, not position/geometry semantics"**, not "no test uses the shell".

---

## 8. Unknowns / limitations

- **Real mobile browsers** (iOS Safari/Chrome, Android Chrome) were not available; the mobile viewport was
  CDP emulation with a static viewport. Dynamic URL-bar show/hide (`dvh` changes), address-bar scrolling,
  scroll-chaining/overscroll and momentum gestures are therefore **unverified** (F10 stays HYPOTHESIS;
  F4's no-touch-handler part is code+CDP-confirmed).
- **Physical touch**: CDP `Input.dispatchTouchEvent` reproduces the absence of handlers, but iOS-specific
  behaviours (scroll lock, rubber-band) are out of scope.
- **Fonts**: the probe ran with the app font stack; if `Literata` is not installed/loaded the measured line
  height could differ from a real device. `document.fonts.ready` is awaited (4 s cap, `reader_novel.js:427-430`)
  but the screenshots show fallback serif; the clipping *mechanism* (fixed viewport slices vs the line grid) holds
  for any font size/line-height combination, but the clipping *count* depends on the viewport-mod-line-height
  phase, paragraph margins and content — the 6/19 figure is fixture- and metric-specific.
- **Late-decoding images / tables / `<pre>` inside chapters** could not be tested with the text-only demo
  catalog; their effect on measured pagination (F10) is reasoned from code.
- **Reading-progress conflict semantics** (F7): no two-writer trace is preserved in `probe_reader_cdp.json`; an
  earlier probe iteration suggested a mounted reader overwriting an externally seeded row, but a clean two-tab
  matrix was not run, so F7 remains code-confirmed / LIKELY.
- Desktop paginated geometry has no bottom nav in the `≥600 px` layout; the probe's `bottomNav` rect is 0×0
  there, so “hidden under bottom nav” numbers are only meaningful for the mobile viewport (the desktop row in
  §4.3 uses the HUD/appbar only).
- The demo server was built from the current `nix build .#default`; the nix store path/version string is quoted
  above. The long TXT fixture is synthetic random prose; chapter content shape (paragraph lengths) affects the
  precise clipping percentage, not the mechanism.

---

## Appendix A — probe artifacts

| File | Content |
|---|---|
| [`repro/probe_reader_cdp.mjs`](repro/probe_reader_cdp.mjs) | reproducible CDP probe (real app + real server) |
| [`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json) | raw results: 28/28 checks, all recorded scroll calls/stacks, PUT bodies (beacon arrays are empty in this run), rects, clip counts, history records |
| `repro/probe-desktop-reopen.png`, `probe-mobile-reopen.png` | reader right after reopen (top of chapter despite saved anchor) |
| `repro/probe-mobile-paged-while-scrolled.png` | paginated mode immediately after HUD toggle from deep scroll (page window under the appbar) |
| `repro/probe-mobile-paged-fitted.png`, `probe-desktop-paged-fitted.png` | after the manual document scroll needed to see the page |
| `repro/probe-history-view.png` | History view: “Continue Ch. 2”, 75 % bar for chapter 2/4 (true whole-work 43.8 %) |

Sample clipped-line records (mobile, from the JSON):

```
page 1 bottom: cut 18.17px of 20px text box  "Harbor crossing tide crossing window o"
page 2 top:    cut  3.31px of 20px text box  "Gull iron rope clock fog orchard signa"
page 5 top:    cut 17.09px (desktop)         "River rope harbor market fog market or"
```

Sample scroll-call trace (desktop resume, stacks abbreviated):

```
top=7359 t=73  at NovelReader.restoreAnchor (reader_novel.js:469) <= NovelReader.mount (reader_novel.js:106)
top=0    t=74  at Router.handleNavigate (app.js:529) <= Router.dispatch (router.js:196)
```

## Appendix B — commands that produced this report

```bash
# server (isolated state dir, port 8911)
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 \
nix develop --option eval-cache false -c bash -lc \
 'LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 scripts/ui-audit/demo.sh start'

# long fixture + rescan (admin API; id 01a25360-23f2-7610-bb5b-c9ce523fa96b)
#   python generated .nix-state/reader-analysis/library/novels/The Long Tide.txt (57,460 B, 9,345 words)
#   POST /api/v1/admin/scan (cookie + X-Luthesca-CSRF) -> discovered=14 changed=1

# probe (headless Chromium inside the dev shell)
W=01a25360-23f2-7610-bb5b-c9ce523fa96b
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
BASE_URL=http://127.0.0.1:8911 WORK_ID=$W \
nix develop --option eval-cache false -c \
 'node docs/epub-reader-analysis/repro/probe_reader_cdp.mjs'
# -> 28/28 checks passed; results: docs/epub-reader-analysis/repro/probe_reader_cdp.json

# teardown
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 \
nix develop --option eval-cache false -c bash -lc \
 'LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis scripts/ui-audit/demo.sh stop'
```

No files outside `docs/epub-reader-analysis/` were modified; no commits were made. Scratch state (server DB,
catalog, Chromium profile, nix caches) lives in git-ignored `.nix-state/reader-analysis/`.
