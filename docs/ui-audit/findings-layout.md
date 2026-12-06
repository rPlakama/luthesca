# Luthesca — U5: Layout & adaptive design (M3 window size classes, navigation patterns, canonical layouts)

**Audit owner:** `audit-layout` · **Shared task:** `task-27` (U5) · **Status:** final deliverable
**Workspace:** `/home/rplakama/Projects/lustheca` · **HEAD:** `95a0dc8`
**Target:** live demo server `http://127.0.0.1:8899` (state `.nix-state/ui-audit/state.json`; authenticated live probes as user-role account `auditor` with grants on all three demo libraries — see §2.2)
**Spec baseline:** Material 3 / Material You **baseline** (2021–2024). M3 Expressive (May 2025) deltas are called out explicitly where they change the expectation; the app does **not** claim Expressive and baseline M3 remains valid per `docs/ui-audit/m3-checklist.md` §2.3.
**Evidence artefacts:** `.nix-state/audit-layout/results.json` (machine measurements), `.nix-state/audit-layout/probe3.json` (follow-up probes), `.nix-state/audit-layout/shots/*.png` (51 screenshots). These are in the git-ignored audit scratch tree because U5 write scope is `docs/ui-audit/findings-layout.md` + `.nix-state/audit-layout/`.
**Audit mode:** read-only on app source (`web/**` untouched); no `git add`/`git commit`.

---

## 1. Executive summary

**Verdict:** the app implements a coherent 4-class responsive skeleton (compact → medium → expanded → large) that is stable under live resize, free of horizontal overflow at every tested width, and correct in RTL. It is **not** a 5-class M3 layout: the extra-large class (≥ 1600) does not exist, the large/XL navigation pattern switches to a 240 px drawer that *reduces* content density when the window grows past 1200 px, canonical list-detail/supporting-pane compositions are absent at expanded+, and a systemic 42–44 px touch-target floor violates the 48 px MUST.

**Finding counts (15):**

| Severity | Count | IDs |
|:--|--:|:--|
| **Major** | **1** | U5-05 |
| **Moderate** | **4** | U5-01, U5-02, U5-03, U5-04 |
| **Minor** | **8** | U5-06, U5-07, U5-08, U5-09, U5-10, U5-11, U5-12, U5-15 |
| **Info** | **2** | U5-13, U5-14 |

**Top issues:**

1. **U5-05 (Major, M3-L05/M3-A01):** every small control is below the 48×48 CSS-px floor — 44 px on coarse pointers, 40 px icon buttons/buttons and 36 px menu items on fine pointers, 32–34 px filter chips; measured 10–11 of 23–30 visible controls per page are under 48 px.
2. **U5-01 (Moderate, M3-L01/L04/L10):** the extra-large class is missing. `windowSize` never reports `"extra-large"` (measured `large` at 1600 and 2560 px), there is no `@media (min-width: 1600px)` anywhere, and no XL layout behaviour exists.
3. **U5-02 (Moderate, M3-L03/L04/L08):** at 1200 px the 80 px rail is replaced by a 240 px drawer. Content width drops from **1055 px → 880 px** and the virtualized library grid drops from **7 → 5 columns** when the window grows 1 px (1199 → 1200). M3 large/XL guidance recommends a navigation rail (collapsed or expanded); the drawer is baseline-allowed but not the current recommendation, and the drawer is used without an XL expansion step.
4. **U5-03 (Moderate, M3-L03/L11/M3-CO15):** the compact navigation bar contains only **2 destinations** (Home, Library) plus **2 action buttons** (Search, Account); M3 requires 3–5 destinations of equal importance and says "Don't use a navigation bar for fewer than three destinations." Search and Account are duplicated as app-bar affordances.
5. **U5-04 (Moderate, M3-L04):** no canonical **list-detail** layout at expanded/large — the library is a single-pane feed at all widths and detail is a full-page route; only the series/work detail splits 38/62 into two panes at 840 px. XL (≥1600) does not consider a third pane/side sheet.

**PASS headline coverage:** breakpoint thresholds at exactly 600/840/1200 switch correctly at the boundaries; no horizontal overflow on 12 widths × 5 live routes (Home, Library, series detail, Settings, reader; admin proven statically), including 599/600, 839/840, 1199/1200, 1599/1600; live resize reflows navigation + virtualized grid with **no reload and route/scroll context preserved**; RTL mirrors nav to the right edge; bottom safe-area insets are respected; compact fixed bottom bar reserves 88 px vs its 81 px height (≈7 px clearance at document bottom); overlays stay inside the viewport. Details in §5.

---

## 2. Method and environment

### 2.1 What was measured

| Phase | What |
|:--|:--|
| P1 viewport matrix | 12 widths: **390×844, 599×900, 600×960, 839×900, 840×900, 1199×900, 1200×900, 1440×900, 1536×960, 1599×900, 1600×900, 2560×1440**; per-point: JS window-size dataset, visible navigation region(s), destination counts, nav geometry (bar height/rail width/drawer width/indicator pill), app-bar height, page gutters, content width, content edge insets, overflow, focus order, control inventory. |
| P2 page matrices | Routes `/` (Home), `/library`, `/series/:id` (novel with 3 chapters), `/settings`, `/reader/:id` (reflowable text) at matrix widths (library all 12; series 8; settings 3; reader 3). For library: Rust/JS `GridCalculator` columns, card width, gap, mounted card count. For series: pane mode, grid columns, aside/main widths, pane gap, sticky aside, chapter rows, hero cover. For reader: prose content width, font size, characters per line, line count. For settings: grid columns, preview prose measure. |
| P3 live resize | Single document session resized 390→600→840→1200→390 on `/library`; verified no reload (injected marker survived), route preserved, nav pattern/class/grid columns updated, no overflow. |
| P4 orientation / compact clearance / 200 % text | 390×844 ↔ 844×390; fixed bottom-bar clearance derived from the reserved main padding (88 px) vs bar height (81 px) plus a scroll-to-bottom probe; root font-size doubled (32 px) overflow probe. |
| P5 RTL | `dir="rtl"` at 1200 and 390; measured mirrored drawer position, content edges, overflow. |
| P6 safe-area | Chromium `Emulation.setSafeAreaInsetsOverride` (`top: 47px`, `bottom: 34px`) at 390/600/1200; measured app-bar, rail/drawer brand, bottom bar, main padding, snackbar offsets. |
| P7 overlays | Account menu and search dialog bounding boxes vs viewport at 390 and 1200. |

### 2.2 Environment

| Item | Value |
|:--|:--|
| Browser | headless Chromium `Chrome/154.0.8037.97` (devShell `CHROME_BIN`), CDP-driven, Node v24.21.0 |
| Viewport emulation | CDP `Emulation.setDeviceMetricsOverride` (DPR 1) + touch emulation for mobile/tablet points (`pointer: coarse` confirmed), desktop pointer at ≥ 1199 px |
| App | `luthesca-server` 0.1.0, demo config `.nix-state/ui-audit/env.yaml`, 13 seeded works / 4 series / 4 collections |
| Accounts | Matrix/page captures use the shared user-role `auditor` (all-library grants); per-auditor `auditor-layout`/password accounts were rolled out mid-audit and are named in §9 for reproduction. Early exploratory runs used `admin` before the shared demo-server etiquette (per-login session revocation) was established; no final evidence depends on them. `/admin` runtime capture was skipped for the same etiquette/RBAC reason (user-role auditors are redirected) — admin-table evidence is static analysis (OBS-6). |
| Theme | dark (server default); layout metrics are theme-independent |
| Deployment context | desktop-first SPA; `web/index.html` declares `viewport-fit=cover` and `color-scheme: dark light` |

### 2.3 Evidence integrity notes

- All source citations are `path:line` against HEAD `95a0dc8`.
- All runtime numbers are from `.nix-state/audit-layout/results.json` (`savedAt` 2026-12-06T06:25:45Z) and `probe3.json`; screenshots in `.nix-state/audit-layout/shots/`. The demo server was not restarted or re-seeded.
- One matrix cell (`library @ 1440`) and one page cell (`reader-text @ 390`) were lost to a transient session revocation during a capture run and were re-measured in a follow-up pass; both are present in the final JSON.
- Safe-area insets cannot be simulated by CSS/DevTools display settings; they were injected through the Chromium CDP experimental `Emulation.setSafeAreaInsetsOverride` and confirmed present via computed `env()` tokens (`47px`/`34px`).
- Niri/compositor captures in `docs/ui-audit/screenshots/` were not available at capture time (directory empty); the audit used its own headless screenshots. No niri windows were launched.

---

## 3. Breakpoint matrix

### 3.1 Normative M3 expectation → actual app behaviour

M3 window-size-class definitions (M3-L01; [Breakpoints overview](https://m3.material.io/foundations/layout/breakpoints/overview)): compact `<600`, medium `600–839`, expanded `840–1199`, large `1200–1599`, extra-large `≥1600` dp (treated as CSS px on web).

| Width class | M3 expected navigation (baseline) | M3 expected window margins / panes / grid | App actual | Verdict |
|:--|:--|:--|:--|:--|
| **Compact `<600`** | Navigation **bar**, bottom, **3–5 destinations**, vertical items ([nav bar guidelines](https://m3.material.io/components/navigation-bar/guidelines)) | 16 dp margins; **single pane**; compact feed stacks ([canonical feed](https://m3.material.io/foundations/layout/canonical-examples/feed)) | Fixed bottom bar, vertical items, 80 px content height + 1 px border (81 total), indicator 64×32 ✓; **4 slots = 2 destinations + 2 actions** ✗; page gutter 16 ✓; single pane ✓; library 2-col card grid, Home feed 1-col at 390 / 2-col at 599 | **Partial** — component right, destination contract wrong (U5-03) |
| **Medium `600–839`** | Bar with horizontal items **or** navigation **rail** (single-pane layouts: rail) ([medium](https://m3.material.io/foundations/layout/breakpoints/medium); [rail guidelines](https://m3.material.io/components/navigation-rail/guidelines)) | 24 dp margins; single pane (two panes allowed only for low-density content); 8-column layout-grid example (M3-L06 SHOULD) | 80 px collapsed rail, 5 destinations (3–7 ✓) + brand; page gutter 24 ✓; single pane ✓; library 3 columns at 600, 4 at 839; series stacked | **Pass** for baseline rail selection; expressive flexible bar not targeted |
| **Expanded `840–1199`** | Navigation **rail**, collapsed or expanded ([expanded](https://m3.material.io/foundations/layout/breakpoints/expanded)); 2 panes often best | 24 dp margins + 24 dp pane spacer; two panes for content that benefits (M3-L04 MUST) | 80 px collapsed rail ✓; page gutter **32** ✗; library still single-pane feed (4 cols at 840, 7 at 1199); series detail becomes 38/62 two-pane with 24 px gap ✓ | **Partial** — nav ok, margins off, no expanded feed/list-detail (U5-04, U5-06) |
| **Large `1200–1599`** | [Large/XL guidance](https://m3.material.io/foundations/layout/breakpoints/large-extra-large): navigation **rail**, collapsed or expanded; navigation drawer guidelines still allow a **standard drawer** in expanded/large/XL; Expressive replaces drawer with expanded rail | 24 dp margins; two-pane recommended; XL supports third pane (side sheet) | 240 px **standard drawer** (no scrim) replaces the rail; page gutter **40** ✗; library single pane 5–8 columns; series 38/62 pane ✓ | **Partial/At-risk** — density regression at 1200 (U5-02), margins off (U5-06), no list-detail (U5-04) |
| **Extra-large `≥1600`** | Consider **expanded navigation rail** by default at XL ([large & XL](https://m3.material.io/foundations/layout/breakpoints/large-extra-large)); up to **three panes** | 24 dp margins; expanded rail best suited to XL; third pane via standard side sheet | **No XL class at all**: same 240 px drawer, same 40 px gutter, page capped at 1600 px + centred inside the content pane, same 2-pane series; `windowSize` stays `"large"` | **Fail** (U5-01) |

**Baseline-vs-Expressive policy (documented):** Luthesca targets the **baseline M3 navigation mapping** — bottom navigation bar (compact), navigation rail (medium/expanded), standard drawer (large). It does not implement the M3 Expressive **flexible navigation bar** (shorter bar, horizontal items in medium) or the Expressive **expanded navigation rail** (which "replaces the navigation drawer" and "is best suited for extra-large windows"). That is a legitimate optional choice per `m3-checklist.md` §2.3, but two consequences must be recorded: (a) the baseline nav bar itself is flagged "no longer recommended" in the current M3 site; (b) at large/XL the app keeps a **baseline drawer** where the current large/XL page recommends a rail and Expressive explicitly deprecates the drawer. The drawer-vs-rail decision should be an explicit, recorded product decision (see U5-02).

### 3.2 Measured viewport matrix (12 points)

Legend: gutter = `.page` inline padding (CSS); content inset = content-edge distance from window edge (includes rail/drawer where present); ovf = `scrollWidth/viewportWidth` of the document. Navigation items counted where visible (`/` Home page; user role, so rail/drawer show 5 destinations + brand).

| W×H | M3 class | JS `windowSize` | Visible nav | Nav geometry | Appbar h | Page gutter L/R | Content inset L/R | Content width | Library grid cols | Appbar/overflow |
|--:|:--|:--|:--|:--|--:|:--|:--|--:|:--|:--|
| 390×844 | compact | compact | bottom bar | bar 390×81; 4 slots × 90.5 (2 dest + 2 actions), pill 64×32 | 65 | 16/16 | 16/16 | 358 | 2 | 65 / 390/390 |
| 599×900 | compact | compact | bottom bar | bar 599×81; 4 slots ×142.75, pill 64×32 | 65 | 16/16 | 16/16 | 567 | 3 | 65 / 599/599 |
| 600×960 | medium | medium | rail | rail 80 wide; 5 dest + brand; item 73.6×64; indicator 40×28 | 72 | 24/24 | 104/24 | 472 | 3 | 72 / 600/600 |
| 839×900 | medium | medium | rail | same | 72 | 24/24 | 104/24 | 711 | 4 | 72 / 839/839 |
| 840×900 | expanded | expanded | rail | same | 72 | **32/32** | **112/32** | 696 | 4 | 72 / 840/840 |
| 1199×900 | expanded | expanded | rail | same | 72 | **32/32** | **112/32** | **1055** | **7** | 72 / 1199/1199 |
| 1200×900 | large | large | drawer | drawer 240 wide; 5 dest + brand; item 223×48; brand 56 h | 72 | **40/40** | **280/40** | **880** | **5** | 72 / 1200/1200 |
| 1440×900 | large | large | drawer | same | 72 | 40/40 | 280/40 | 1120 | 7 | 72 / 1440/1440 |
| 1536×960 | large | large | drawer | same | 72 | 40/40 | 280/40 | 1216 | 8 | 72 / 1536/1536 |
| 1599×900 | large | large | drawer | same | 72 | 40/40 | 280/40 | 1279 | 8 | 72 / 1599/1599 |
| 1600×900 | **extra-large** | **large** | drawer | same | 72 | 40/40 | 280/40 | 1280 | 8 | 72 / 1600/1600 |
| 2560×1440 | **extra-large** | **large** | drawer | same | 72 | 40/40 | **640/400** | 1520 (page capped 1600, centred in 2320 px pane) | 8 | 72 / 2560/2560 |

Observations from the matrix:

- **Boundary correctness:** 599→600 (bar→rail), 839→840 (no nav change; gutter 24→32 and series stacked→2-pane), 1199→1200 (rail→drawer; gutter 32→40; page max-width 1440→1600) all switch exactly at the M3 thresholds. JS `data-window-size` matched the CSS-selected class at every measured boundary in headless Chromium (no classic scrollbar).
- **Non-monotonic density:** the 1199→1200 transition is a **regression**, not an adaptation: content width −175 px, library columns 7→5 (see U5-02). The 2560 XL point is likewise merely a scaled large point with a capped/centred page.
- **App bar:** 65 px incl. 1 px border at compact (64 px min-block-size), **72 px** at every medium+ point (M3 small app bar = 64 dp; U5-08). The scan HUD (`.app-shell__scan`) is only displayed at ≥840 px (`web/css/shell.css:404-408`) — phones/tablets never see live scan progress in the bar (observation OBS-1).
- **No horizontal overflow** at any point or page (all `scrollWidth == viewportWidth`, 0 offending elements); see §5 PASS-6.

### 3.3 Canonical-layout matrix

| Route / composition | Compact | Medium | Expanded | Large | XL 2560 | M3 canonical reference |
|:--|:--|:--|:--|:--|:--|:--|
| Library (feed/grid) | 1 pane, 2-col card grid | 1 pane, 3–4 col | 1 pane, 4–7 col | 1 pane, 5–8 col | 1 pane, 8 col, capped 1600 | Feed: compact stacks / mobile 2 cols, tablet 4 cols, columns increase at expanded ([feed](https://m3.material.io/foundations/layout/canonical-examples/feed)) |
| List → item detail | full-page navigate `/library` → `/series/:id` | same | same | same | same | **List-detail**: "display explorable lists of items alongside each item's details… two side-by-side panes" ([list-detail](https://m3.material.io/foundations/layout/canonical-examples/list-detail)) — **not implemented** (U5-04) |
| Series/work detail | stacked single pane | stacked single pane | **two-pane 38/62** (255/417 px at 840), aside sticky | 2-pane 325/531 at 1200 | 2-pane 568/928 inside capped 1520 layout | Two-pane at expanded+ ✓ (M3-L04); ratio ≈ M3 supporting-pane "primary ~two-thirds / remainder" ([supporting pane](https://m3.material.io/foundations/layout/canonical-examples/supporting-pane)) — **partial pass** |
| Settings | 1 col cards | (not captured) | (not captured) | 2 col at 1200 | 3 col at 1536 | Settings screen is M3's example of acceptable **two-pane medium** content; app adapts as card grid instead — acceptable |
| Reader (reflowable) | prose 351 px → ~30–36 chars/line | (not captured) | (not captured) | prose 500 px → **45 chars/line** at 1200/1536 | same 500 px (capped by 68ch) | 40–60 chars/line across breakpoints ([breakpoints overview](https://m3.material.io/foundations/layout/breakpoints/overview)) — compact below floor (U5-12) |

---

## 4. Findings

Severity scale: **Major** = MUST-level, systemic, blocks/degrades use or accessibility; **Moderate** = MUST-level deviation or meaningful adaptive/IA defect; **Minor** = SHOULD-level deviation or contained defect; **Info** = observation/robustness note, no normative failure.

---

### U5-01 — Extra-large window size class is not implemented (four classes only)

- **Severity:** Moderate · **M3 IDs:** M3-L01 (MUST), M3-L04 (two panes expanded/large MUST; XL three panes is "consider"), M3-L10 (SHOULD)
- **Expected:** five classes — compact `<600`, medium `600–839`, expanded `840–1199`, large `1200–1599`, extra-large `≥1600` — with layout behaviour changing at each; XL "consider using three panes" and "an expanded navigation rail is best suited for extra-large windows". Source: [Breakpoints overview](https://m3.material.io/foundations/layout/breakpoints/overview), [Large & extra-large](https://m3.material.io/foundations/layout/breakpoints/large-extra-large).
- **Actual:** the JS class stops at `large` and no CSS breakpoint exists beyond 1200 px:
  - `web/js/shell.js:635-642` — `width < 600 ? "compact" : width < 840 ? "medium" : width < 1200 ? "expanded" : "large"`; there is no `extra-large` branch.
  - All CSS media queries: `web/css/layout.css:191,197,203,223,233,239,436,458,500,507,513,623`; `web/css/shell.css:341,391,404,410`; `web/css/views.css:373`; `web/css/components.css:357`; `web/css/reader*.css` — **none at 1600 px** (verified with `grep -n "@media" web/css/*.css`).
  - Measured `/` at 1600×900 and 2560×1440: `document.documentElement.dataset.windowSize === "large"`; identical drawer/gutter/page-max as 1536 (`results.json` → viewportMatrix[10..11]); page content width 1280/1520, page capped at 1600 and centred (2560 content insets 640 L / 400 R).
  - Screenshot: `.nix-state/audit-layout/shots/matrix-1600-home.png`, `matrix-2560-home.png`.
- **Impact:** XL laptops/ultrawides get no denser or richer layout: no expanded rail, no third pane, no XL-specific margin/grid policy; the only XL behaviour is accidental (page max-width cap). M3-L04's "Do not simply stretch one pane across a 1600px+ window" is mitigated by the 1600 cap, but XL otherwise behaves pixel-identically to large.
- **Fix:** add the fifth class (`width < 1600 ? "large" : "extra-large"` in `updateBreakpoint`) and a `@media (min-width: 1600px)` block; use it for an expanded rail (see U5-02), XL margin/density policy and (optionally) a third pane/standard side sheet on detail routes. If XL is deliberately out of scope, record that decision in `InitialIMPL.md`/design notes; the checklist treats all five classes as MUST for web.

---

### U5-02 — Large/XL uses a 240 px drawer; crossing 1200 px shrinks content and grid density

- **Severity:** Moderate · **M3 IDs:** M3-L03, M3-L04, M3-L08, M3-CO16, M3-CO17
- **Expected:** large/XL should use a navigation **rail** (collapsed or expanded) — [Large & extra-large](https://m3.material.io/foundations/layout/breakpoints/large-extra-large) ("Use a navigation rail, either collapsed or expanded… An expanded navigation rail is best suited for extra-large windows"). A standard drawer is baseline-allowed in expanded/large/XL by [navigation drawer guidelines](https://m3.material.io/components/navigation-drawer/guidelines), but the drawer is marked "no longer recommended" in the Expressive update, replaced by the expanded rail ([rail guidelines](https://m3.material.io/components/navigation-rail/guidelines)). Additional space must not reduce usable content (M3-L04: "Additional space doesn't just mean making the same thing bigger").
- **Actual:**
  - `web/js/shell.js:287-301` renders full destinations into both rail and drawer; CSS `web/css/layout.css:435-470` shows rail at `min-width:600px` and **replaces it with the drawer at `min-width:1200px`** (`grid-template-columns: var(--md-sys-nav-drawer-width) minmax(0,1fr)`). Drawer width token `--md-sys-nav-drawer-width: 240px` (`web/css/tokens.css:407`), no XL expansion step.
  - Measured at 1199 vs 1200 (`results.json` → viewportMatrix[5..6]): content width **1055 → 880 px**; library virtual-grid columns **7 → 5** (card width 140.4 → 166.4 px); content inset from window 112 → 280 px. A 1 px wider window loses 2 columns.
  - Measured 2560: drawer still 240 px, no expanded rail; content page is centred inside the 2320 px pane so window insets are asymmetric 640 L / 400 R (`matrix-2560-home.png`).
  - Screenshot: `shots/boundary-1199.png` (rail) vs `shots/boundary-1200.png` (drawer); `shots/library-1200.png`.
- **Impact:** the breakpoint that should enrich the layout (rail → maybe expanded rail) instead takes 160 px more horizontal space and reduces content density, exactly opposite to M3's adaptive intent; the switch also forces a navigation pattern the current M3 site discourages.
- **Fix (choose and record one):**
  1. **Baseline rail:** keep the 80 px rail at large/XL (remove the 1200 px drawer swap), optionally expanding it to a labelled (expanded) rail at XL per the Expressive expanded-rail pattern; this makes density monotonic and matches the large/XL page.
  2. **Drawer per baseline component spec:** keep the drawer but make it 360 dp wide with a 336 dp active indicator (M3-CO17), and add an XL expanded-rail/third step; still record the Expressive divergence.
  Either way, verify the 1199→1200 grid-count sequence becomes non-decreasing.

---

### U5-03 — Compact navigation bar exposes only 2 destinations (minimum is 3) and duplicates Search/Account actions

- **Severity:** Moderate · **M3 IDs:** M3-L03, M3-L11, M3-CO15
- **Expected:** compact window → navigation bar with **3–5 destinations of equal importance**, vertical items; "Don't use a navigation bar for fewer than three destinations. Instead, use tabs." ([Navigation bar guidelines](https://m3.material.io/components/navigation-bar/guidelines); M3-CO15). Scaffolds "must not duplicate navigation actions in ways that confuse assistive tech" (M3-L11).
- **Actual:**
  - `web/js/shell.js:274-285` — the comment calls the four slots "the four §B.1.4 destinations", but only two are destinations: `PRIMARY_DESTINATIONS[0]` Home and `[1]` Library; the remaining two are `actionItem({action:"search"})` and `actionItem({action:"account"})`.
  - Measured at 390/599: 4 visible items, **`destinationCount = 2`, `actionCount = 2`** (`results.json` viewportMatrix; each item 90.5×64 at 390).
  - Duplicated affordances: the app bar also exposes `#search-trigger` (search) and `#account-button` (account menu); at compact both pairs are visible and open the same overlay/menu (`web/js/shell.js:672-682`). Screenshot `shots/boundary-599.png`.
  - Meanwhile Collections/History (real destinations used by the rail/drawer) are only reachable through the account menu on phones (`shell.js:274-276` comment).
- **Impact:** compact IA does not match the M3 destination model; two slots carry actions instead of destinations, the bar is below the 3-destination minimum, and Search/Account have duplicate focus stops with different accessible names ("Search works, authors, tags" vs "Search"; "Account menu — X" vs "Account").
- **Fix:** promote 1–3 top-level destinations into the bar (e.g. Home, Library, Collections or History) so it carries 3–5 destinations of equal importance; move Search to the app bar (already present) and Account into the app-bar avatar; keep the bar destinations-only. Alternatively, if only two destinations are truly top-level, use tabs per M3 instead of a nav bar.

---

### U5-04 — No canonical list-detail composition at expanded/large; XL never considers a third pane

- **Severity:** Moderate · **M3 IDs:** M3-L04 (MUST), M3-L01 (XL panes)
- **Expected:** compact/medium single pane; **expanded and large two panes**; extra-large up to three panes; use canonical layouts: **list-detail** "divides the window into two side-by-side panes" for selecting/opening items, **supporting pane** primary ≈ two-thirds + secondary remainder ([breakpoints overview](https://m3.material.io/foundations/layout/breakpoints/overview), [canonical examples](https://m3.material.io/foundations/layout/canonical-examples/overview), [list-detail](https://m3.material.io/foundations/layout/canonical-examples/list-detail), [supporting pane](https://m3.material.io/foundations/layout/canonical-examples/supporting-pane)). Desktop guidance: "Consider using multi-column or multi-pane layouts for medium, large, and extra-large breakpoints… Start with Material canonical layouts" ([Desktop](https://m3.material.io/foundations/desktop)).
- **Actual:**
  - Route model is full-page navigation: `/library` list (`web/js/views/library.js:172-380`) and `/series/:id` detail (`web/js/views/series.js:32-83`) are separate routes (`web/js/routes/index.js:44-61`); the router replaces the view root (`web/js/app.js:419-453`). No master list is kept beside a detail pane at any width.
  - Measured library viewport at 840/1200/1536/2560: **single content pane** (`.page` width = available width; 0 split containers), grid columns 4/5/8/8; no second pane in the DOM.
  - Series detail *does* split at expanded+: `web/css/layout.css:610-633` → 2 columns `minmax(0,38fr) minmax(0,62fr)` with 24 px gap; measured 840: 255.36 / 416.63 px; 1200: 325.27 / 530.73; 2560: 568.47 / 927.53 (inside the capped 1520 px layout). Screenshots `shots/series-390.png` (stacked) vs `shots/series-840.png` (split).
  - XL: no third pane/side sheet on any route; series stays 2-pane at 2560.
  - Mitigating: desktop guidance explicitly permits a single pane if capped and centred — the app does cap `.page` at 1600 px and centre it (2560: content 1520, centred in the pane), so the library is not a "stretched phone UI". The finding is the missing **two-pane composition** at expanded/large, not stretching.
- **Impact:** at 840–1536 px the library is a wide single feed with no list-detail workflow (browse list + preview/detail side by side), which M3 presents as a primary canonical desktop adaptation; at XL the third-pane opportunity is unexplored.
- **Fix:** at expanded+ adapt `/library` to a list-detail canonical layout (grid/list pane + detail/supporting pane, 24 dp pane spacer, list pane intially ~40–50% / detail remainder), preserving the stacked full-page route for compact/medium; at XL consider the standard side sheet as third pane ("The extra-large breakpoint supports using a standard side sheet as a third pane", large/XL page). Keep the existing single-pane routes as fallback for deep links.

---

### U5-05 — Interactive targets are below the 48×48 CSS-px floor

- **Severity:** **Major** · **M3 IDs:** M3-L05 (MUST), M3-A01 (MUST)
- **Expected:** every pointer/touch target ≥ **48×48 CSS px** at every density/breakpoint; the visual element may be smaller but the interactive target must not be ([Layout overview — density](https://m3.material.io/foundations/layout/layout-overview/overview), [Designing — elements](https://m3.material.io/foundations/designing/elements); M3-L05/M3-A01).
- **Actual:** the app's design tokens encode a smaller floor and almost every small control is below 48 px:
  - `web/css/tokens.css:392-394` — `--md-sys-touch-target-min: 44px`, `--md-sys-touch-target-compact: 36px`, `--md-sys-control-min-height: 40px`.
  - `web/css/components.css:412-417` — coarse-pointer media raises sizes to **44 px only** (`icon-button`, `menu-item`, `filter-chip`, `button`, `snackbar__action`); desktop defaults: `.icon-button` 40×40 (`components.css:50-51`), `.button` min-height 40 (`components.css:30`), `.menu-item` min-height 36 (`components.css:207`), `.filter-chip` min-height 32 (`components.css:229`).
  - Measured coarse-pointer pages (390/600/839/840): `icon-button` **44×44**, `account-pill` **42×42**, `.button` height **44**, `filter-chip` height **44** (width of "All" chip 47.67), split-button trigger/main height **40** (the `data-size="s"` control is not covered by the coarse rule); 10–11 of 23–30 visible controls per route are under 48 px (`results.json` secondaryPages → controls.byClass). Library 390: 10/23; library 1200 desktop: 10/30.
  - Measured fine-pointer pages (1199–2560): `icon-button` **40×40**, `.button` height **40**, `account-pill` **42**, `filter-chip` height **34**, menu items 36 (computed, not opened), split-button 40.
  - Nav destinations themselves pass: bottom-nav items 64 h, rail items 64 h, drawer items 48 h.
- **Impact:** motor-impaired/touch users get undersized targets for search, theme, account, filter chips, sort split-button and primary page actions — on all breakpoints; this is one of the checklist's top-risk MUST items (rank 2).
- **Fix:** raise the tokens to `--md-sys-touch-target-min: 48px` (retain visual sizes via padding/`::before` hit-area or `min-block-size` on the interactive box), apply the coarse rule to all interactive components (including split buttons, preset cards, chips, menu items) at all pointer types, and keep `--md-sys-control-min-height: 48px` for buttons. Re-run the control inventory to 0 under-48 results per page.

---

### U5-06 — Window margins exceed official 24 dp at expanded/large/XL

- **Severity:** Minor · **M3 IDs:** M3-L02
- **Expected:** compact **16 dp** leading/trailing; medium, expanded, large and extra-large **24 dp**; 24 dp pane spacing where multiple panes exist ([compact](https://m3.material.io/foundations/layout/breakpoints/compact), [medium](https://m3.material.io/foundations/layout/breakpoints/medium), [expanded](https://m3.material.io/foundations/layout/breakpoints/expanded), [large & XL](https://m3.material.io/foundations/layout/breakpoints/large-extra-large); M3-L02).
- **Actual:** `web/css/layout.css:176-208` — `.page` inline padding **16 px** base, **24 px** at ≥600, **32 px** at ≥840, **40 px** at ≥1200. Measured gutters: 16/16 compact (✓), 24/24 medium (✓), **32/32 expanded**, **40/40 large & XL**. Content inset from nav edge adds the nav width (rail 80/drawer 240).
  - Series pane spacer is 24 px (`layout.css:623-632`, measured `columnGap: 24` at 840+ — M3-L02 pane spacing ✓).
- **Impact:** expanded/large/XL content sits 8–16 px further from the pane edge than the M3 window-margin spec. Visually benign (still consistent and not cramped) and arguably defensible as "wider margins for larger screens" (layout-overview permits scaling margins), but it contradicts the explicit 24 dp figures on the breakpoint pages.
- **Fix:** set `.page` inline padding to 24 px for every `min-width: 600px` tier (keep optional inner max-widths/centering for readability); or record an explicit design decision that margins scale 16/24/32/40 as a deliberate deviation.

---

### U5-07 — Rail/drawer do not honour the top safe-area window inset

- **Severity:** Minor · **M3 IDs:** window insets (U5 scope) / M3-L02 edges, M3-L11 scaffold
- **Expected:** window insets (`env(safe-area-inset-*)`, enabled by `viewport-fit=cover`, `web/index.html:5`) must be applied to all edge-anchored chrome so content is not placed under notches/status bars. M3 layout guidance keeps navigation and content inside window margins/edges ([layout overview — margins](https://m3.material.io/foundations/layout/layout-overview/overview)).
- **Actual:** only the app bar consumes the top inset (`web/css/layout.css:308` `padding-block-start: calc(8px + var(--md-sys-safe-area-top))`); the token is defined at `web/css/tokens.css:416` and **never used elsewhere** (`grep -rn safe-area-top web/css` → 1 use). The rail (`web/css/shell.css:391-402`) and drawer (`shell.css:410-417`) are `position: sticky; inset-block-start: 0` with no top padding.
  - Measured with CDP inset `top: 47px, bottom: 34px`: app bar top padding becomes 55 px (8+47) and height 111–112 px ✓; but `.nav-rail__brand` / `.nav-drawer__brand` top stays at **8 px** at 600 and 1200 (should be ≥55 px), i.e. under a simulated notch/status bar. Compact bottom path is correct (bar height 81→115, padding-bottom 42, main padding-bottom 88→122) — `probe3.json` → safeAreaInsets.
- **Impact:** only affects standalone/fullscreen contexts where insets are non-zero (installed PWA/tablet with notch); in a normal browser the inset is 0 so the defect is latent. Still a title-bar/rail clipping risk in the exact layouts where the rail owns the leading edge.
- **Fix:** add `padding-block-start: var(--md-sys-safe-area-top)` (or `inset-block-start`/`padding`) to the rail and drawer containers, and double-check `main` top spacing on medium+.

---

### U5-08 — Navigation geometry deviates from M3 component specs (app bar, drawer width, rail indicator)

- **Severity:** Minor · **M3 IDs:** M3-CO16, M3-CO17, M3-CO18
- **Expected / actual:**
  - **Small app bar height 64 dp** (M3-CO18; [`_md-comp-top-app-bar-small.scss`](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-comp-top-app-bar-small.scss) = 64 px). Actual: **65 px** compact (64 + 1 px border) ✓-ish, but **72 px at every ≥600 breakpoint** (`web/css/shell.css:399-401` `min-block-size: 72px`; measured 72 at 600…2560).
  - **Navigation rail width 80 dp, active indicator 56×32 dp** (M3-CO16; [`_md-comp-navigation-rail.scss`](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-comp-navigation-rail.scss)). Actual: rail width **80 px ✓**, but the highlight/indicator is `.nav-rail__icon` **40×28 px** (`web/css/shell.css:244-250`; measured 40×28 at every rail width) and item width 73.6 px.
  - **Navigation drawer container 360 dp, active indicator 336 dp** (M3-CO17; [`_md-comp-navigation-drawer.scss`](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-comp-navigation-drawer.scss)). Actual: drawer width **240 px** (`web/css/tokens.css:407`, `layout.css:404-412`), item width **223 px**; drawer item height 48 ✓ and brand 56.
  - Navigation bar: **80 px content height (81 px incl. 1 px border) ✓** (M3-CO15 80 dp) and indicator **64×32 ✓** (`web/css/layout.css:384-391`; measured 64×32).
- **Impact:** large-screen chrome is visibly tighter than M3 spec (72 vs 64 app bar; 240 vs 360 drawer; small rail highlight). Because the drawer is already non-standard at large/XL (U5-02), the width deviation compounds the mismatch.
- **Fix:** restore 64 px app bar at all sizes; if the drawer is kept, widen to 360 px with 336 px indicator; set rail active indicator to 56×32 px (visual element can be smaller, but the spec indicator is the M3 signature).

---

### U5-09 — Adaptive-nav keyboard order flips; drawer is not a navigation landmark; duplicate home/search/account controls

- **Severity:** Minor · **M3 IDs:** M3-L11, M3-A03, M3-A05
- **Expected:** stable scaffold landmark semantics — top app bar, one navigation region (bar/rail/drawer) and content — with no duplicated navigation actions that confuse assistive tech (M3-L11); every interactive element keyboard reachable (M3-A03).
- **Actual (measured focus inventory, `results.json` → focus):**
  - **Compact order:** `[0] skip-link → [1..4] app bar brand/search/theme/account → [5..20] main content (buttons + 16 work cards) → [21..24] bottom-nav items`. Primary navigation is reachable only **after all page content** (bottom nav first index 21; 25 focusables total).
  - **Medium/expanded/large order:** `[0] skip-link → [1] rail brand → [2..6] rail destinations → [7..10] app bar → main`. Navigation is **first**.
  - So the same user action ("reach primary navigation") changes from last to first depending on window width; there is no "skip to navigation" link.
  - The large/XL drawer is rendered as `<aside class="app-shell__drawer" aria-label="Primary navigation (expanded)">` (`web/index.html:68-95`) → a **complementary** landmark, not `navigation`; the rail and bottom bar are `<nav>` (`index.html:97,164`). Only one nav surface is visible/focusable at a time (display:none removes the others) ✓.
  - Duplicate controls: app-bar brand + rail/drawer brand both link Home (`index.html:75,99,117`); Search exists in the app bar and in the compact bar; Account exists in the app-bar pill and compact bar. The app-bar brand (`.appbar__brand.wsc-compact-only`) should be hidden at ≥600 but is visible at all widths (U5-10), adding a third Home link on medium+.
- **Impact:** keyboard/screen-reader users get a different navigation position per breakpoint and duplicate same-action controls; the large-screen primary navigation is not a `navigation` landmark. Not a hard M3 failure, but a consistency/AT-quality gap in exactly the "keyboard order in adaptive nav" area of U5.
- **Fix:** keep a stable DOM/tab order for navigation across breakpoints (or add a skip-to-navigation link); wrap the drawer in `<nav aria-label="Primary navigation">` (or set `role="navigation"`); hide the compact app-bar brand at ≥600 (see U5-10); remove the duplicated Search/Account entries from the compact bar (see U5-03).

---

### U5-10 — `.wsc-compact-only` cascade bug; several responsive helpers are dead code

- **Severity:** Minor · **M3 IDs:** M3-L01, M3-L10, M3-L11
- **Expected:** window-size-class visibility helpers should actually switch with the class; breakpoints expressed as 600/840/1200/1600 min-width queries with mobile-first defaults (M3-L10).
- **Actual:**
  - The app-bar brand is declared `<a class="appbar__brand wsc-compact-only" …>` (`web/index.html:117`). `.wsc-compact-only { display: initial }` and `@media (min-width:600px) { .wsc-compact-only { display:none } }` live in `web/css/layout.css:213-231`, but `web/css/shell.css:55-69` (loaded **after** layout.css, see `index.html:14-19`) sets `.appbar__brand { display:inline-flex }` with equal specificity — the later rule wins, so the "compact-only" brand is visible at **all** widths. Measured `appbarBrand.visible = true` with computed `display:flex` at 600–2560; screenshots `boundary-600.png`, `boundary-1200.png` show the logo twice (rail/drawer brand + app-bar brand).
  - Unused responsive scaffolding: `.library-grid` (`layout.css:488-518`, breakpoint-tuned card mins 140/158/172/184 px) has **no consumer** (`grep` in `web/index.html web/js` → 0 hits); same for `.page--narrow` and `.page--prose` (`layout.css:176-189`), `.wsc-medium-up`/`.wsc-expanded-up`/`.wsc-large-up` (`layout.css:217-243`), `.app-shell__nav` (`layout.css:320-322`) and layout tokens `--md-sys-bottom-nav-height` / `--md-sys-page-gutter` (`tokens.css:408,413`; 1 occurrence each = defined only).
- **Impact:** the intended responsive utility layer is partly dead, and one broken helper causes real visual duplication (extra Home link/logo) at medium+; dead breakpoint CSS also hides that the grid density plan was never wired (see U5-11).
- **Fix:** make `.wsc-compact-only` win (`.app-shell__appbar .wsc-compact-only { display:none }` at ≥600 or move the helper rules after shell.css); remove or wire the unused helpers/tokens.

---

### U5-11 — Feed/grid column plan is not breakpoint-aware; fixed 140 px card floor; medium is under-dense and 1200 dips

- **Severity:** Minor · **M3 IDs:** M3-L06, M3-L10; canonical feed
- **Expected:** responsive column grid — M3-L06 (SHOULD): 4 columns compact / 8 columns medium official examples, increasing at larger sizes; canonical feed: "mobile 2 columns → tablet 4 columns", "The number of columns should usually increase at expanded breakpoints", compact feed stacks ([feed](https://m3.material.io/foundations/layout/canonical-examples/feed), [Grids](https://m3.material.io/foundations/layout/grids-spacing/grids)).
- **Actual:**
  - The library uses the virtualized grid with a **single fixed** `minCardWidth: 140`, `cardAspect: 1.85`, gap 12, `maxColumns: 8` at every width (`web/js/views/library.js:231-239`); the breakpoint-aware `.library-grid` CSS in `layout.css:488-518` is dead (U5-10). Column count is therefore purely a function of available width and nav width.
  - Measured library columns (390→2560): **2, 3, 3, 4, 4, 7, 5, 7, 8, 8, 8, 8** (widths 390/599/600/839/840/1199/1200/1440/1536/1599/1600/2560); card width 173 → 140 → 166 → 180 px; mounted cards 8–13 (virtualization correct).
  - Medium 600–~750 renders **3** columns where the canonical feed example shows 4 at tablet widths; 839 already renders 4. The 1199→1200 dip 7→5 is covered in U5-02.
  - Home `.continue-row` (`web/css/views.css:236-240`, `minmax(220px,1fr)`) provides 1/2/2/3/3/4/3/4/5/5/5/6 columns at the same widths — two different column models for "feed" content.
- **Impact:** density at medium is lower than the canonical feed suggests, and the largest breakpoint reuses the same 140 px floor so cards on an ultrawide are only ~180 px wide at 8 columns (comfortable, but no deliberate XL density policy). Not a hard M3 failure (M3-L06 is SHOULD; the 2-column compact grid matches the canonical mobile illustration).
- **Fix:** wire the breakpoint-aware grid (restore `--lib-card-min` steps or pass explicit min widths per window class: e.g. 2 cols ≤599, 4 cols 600–839, 4–6 expanded, up to 8+ XL); unify Home and Library on one feed/grid token; make columns non-decreasing across breakpoints (assert in tests).

---

### U5-12 — Compact reader line length is below the M3 40-character guideline

- **Severity:** Minor · **M3 IDs:** M3-L06, M3-T06
- **Expected:** "Across all breakpoints, adjust margins and type styles to keep text between **40–60 characters per line**" ([breakpoints overview](https://m3.material.io/foundations/layout/breakpoints/overview); also [Applying type](https://m3.material.io/styles/typography/applying-type); M3-T06/M3-L06).
- **Actual:** default reading typography is 18 px serif at `--reading-measure: 68ch` (`web/css/tokens.css:473`, `web/js/reader_novel_config.js:25,30`; user range 50–80 ch). Measured on `/reader/:id` (reflowable novel):
  - 1200×900 and 1536×960: prose content box **500 px**, **median 45 chars/line** (44–45 range) — **within 40–60 ✓**.
  - 390×844: prose content box **351 px**, **~30–36 chars/line** (median 30; measurement splits on inline spans so treat as approximate) — **below the 40-char floor**.
  - Screenshots: `shots/reader-text-1200.png`, `shots/reader-text-1536.png` (390 capture failed transiently, numbers retained).
  - Note: the CSS `ch` unit (width of "0") overstates rendered characters for a proportional serif: 68ch ≈ 500 px content ≈ 45 actual characters. The settings "Line length (ch)" slider (`web/js/views/settings.js:177-179`, range 50–80) is calibrated in CSS `ch`, not real characters.
- **Impact:** compact reading measure is shorter than the M3 lower bound; the physical constraint of a 390 px viewport at 18 px serif makes 40 characters require ≈15–16 px type, so this is partly inherent. Desktop measure is compliant.
- **Fix:** document the compact exception, or make the default font-size/measure responsive (e.g. 16 px at compact, or an auto measure clamp that targets ≥40 chars when width permits), and relabel/calibrate the measure slider in effective characters rather than raw `ch`.

---

### U5-13 — Landscape-phone rail overflows the viewport and needs internal scrolling (Info)

- **Severity:** Info · **M3 IDs:** M3-L03, M3-L08
- **Actual:** at 844×390 (phone rotated) the window is width-classified **expanded**, so the 80 px rail renders 5 destinations + brand: measured rail `clientHeight 390`, `scrollHeight 408` → **18 px overflow**, `overflow-y: auto` (`web/css/shell.css:391-397`), so the last destination/footer requires scrolling to reach; page itself has no horizontal overflow (844/844) and library shows 4 columns (`results.json` → orientation). At 390×844 → compact bar (normal).
- **Impact:** on short landscape viewports the rail can hide its last item below the fold; reachable by scroll, but M3 expects rail destinations to remain visible. Minor/edge case: no scrolling indicator, and mobile browsers with browser chrome reduce height further.
- **Fix (if desired):** compact the rail at short heights (reduce item height/brand padding below ~600 px viewport height, or move secondary destinations into a menu), and/or make the rail a horizontal bar for landscape compact heights.

---

### U5-14 — JS window-size class and CSS breakpoints use different width sources; unused layout tokens (Info)

- **Severity:** Info · **M3 IDs:** M3-L01, M3-L10
- **Actual:** `web/js/shell.js:636` computes the class from `document.documentElement.clientWidth` (excludes a classic scrollbar width), while CSS media queries use the viewport width. With classic (non-overlay) scrollbars a window of exactly 600/840/1200 px can have `clientWidth` 585/825/1185 → the JS dataset reports the lower class while CSS paints the higher one. Headless Chromium (overlay/hidden scrollbars) agreed at all boundaries; the divergence is latent on Windows/Linux desktop with classic scrollbars. Today `data-window-size` is only consumed by tests/debug (`web/js/shell.js:637-641`; no CSS selector uses it), so impact is diagnostic — but it would become a real defect if JS-driven adaptive behaviour is added.
- Also unused: `--md-sys-bottom-nav-height: 80px` and `--md-sys-page-gutter: 16px` (`tokens.css:408,413`) are defined but never referenced; bottom bar height/gutter are duplicated as literal values in `layout.css:331-354` and `:176-208`.
- **Fix:** classify via `window.innerWidth`/`matchMedia` in JS (single source of truth), and either use the tokens or delete them.

---

### U5-15 — No M3 spacing-token layer; layout uses hardcoded 12 px values outside the 8 dp scale

- **Severity:** Minor · **M3 IDs:** M3-L07
- **Expected:** 8 dp spacing scale (`space100 = 8dp`), nested 2/4/6/10 dp only where components need them, prefer spacing tokens ([Spacing tokens](https://m3.material.io/styles/spacing/tokens); M3-L07).
- **Actual:** no `--md-sys-space*` token layer exists in `web/css/tokens.css` (grep: none); layout gaps/paddings are literals. Main layout gutters *are* 8 dp multiples (16/24/32/40) ✓, but **12 px** (not an approved nested unit) is used 32× across layout/shell/views/surfaces, e.g. `web/css/shell.css:51` (app bar gap), `shell.css:93/180/270/309`, `web/css/layout.css:417/419` (drawer item gap/padding); 6 px also appears (`shell.css:455-456` page-subtitle margin, `shell.css:485` tag-row gap).
- **Impact:** rhythm is visually consistent, but the tokenisation claim of M3-L07 is not met and future theme/density changes cannot adjust spacing centrally.
- **Fix:** add `--md-sys-space-*` tokens (8/16/24/32/40 + nested 2/4/6/10) and replace layout-level literals; normalise 12 px to 8/16 or justify 12 as a component-level nested value (M3 nested units are 2/4/6/10, so 12 should be re-derived).

---

## 5. PASS list (verified requirements / coverage)

| # | Requirement | Evidence |
|--:|:--|:--|
| PASS-1 | **M3 breakpoint thresholds** at 600/840/1200 are implemented and switch exactly at the boundary (no 1 px gap between `max-width: 599.98px` and `min-width: 600px`) | CSS media list `web/css/layout.css:191-208,213-243,435-470,500-518,623-633`, `shell.css:341-417`; measured 599 (compact/bar) vs 600 (medium/rail), 839 vs 840 (expanded class; series becomes 2-pane), 1199 vs 1200 (large/drawer); `results.json` viewportMatrix/secondaryPages |
| PASS-2 | **Navigation component selection per class (baseline):** bottom bar compact, rail medium+expanded, drawer large | measured visible regions: 390/599 `bottom`; 600/839/840/1199 `rail`; 1200+ `drawer`; only one visible at a time, no duplicated focus targets (`results.json`; `shell.js:266-313`) |
| PASS-3 | **Rail destination count + width:** 5 destinations (3–7 allowed, user role) and rail width exactly 80 px | measured rail 80 wide, 5 destination links + brand; `tokens.css:406`; M3-CO16 |
| PASS-4 | **Navigation bar geometry:** 4 vertical slots, bar 80 px (81 incl. 1 px border), active indicator 64×32 px, labels visible, fixed to thumb zone | measured 390/599; `layout.css:331-391`; screenshots `boundary-599.png`; M3-CO15 |
| PASS-5 | **Compact fixed bottom bar does not obscure content:** main reserves 88 px vs 81 px bar → ≈7 px clearance at document bottom | `web/css/shell.css:349-351` (main `padding-block-end: calc(88px + safe-area)`); `layout.css:331-354`; clearance computed from fixed geometry (screenshot `shots/compact-library-bottom.png`); scroll-reveal artifact in probe3 library measure corrected (page not at max scroll) |
| PASS-6 | **No horizontal overflow at any tested width/page** | 12 widths × `/` + library at all 12 + series 8 + settings 3 + reader 3: `scrollWidth == viewportWidth` and 0 offending elements in every case, incl. 599/600, 839/840, 1199/1200, 1599/1600/2560; admin table proven static-safe (`.table-wrap { overflow-x:auto }` `surfaces.css:169-181`, `.data-table { min-inline-size:560px }`: scrolls inside wrapper only) |
| PASS-7 | **Dynamic resize without reload; layout class preserved** | one session resized 390→600→840→1200→390 on `/library`: injected marker survived (42), path `/library` preserved, `data-window-size` compact→medium→expanded→large→compact, visible nav bottom→rail→rail→drawer→bottom, grid columns 2→3→4→5→2, mounted 8→13→13→13→8, no overflow (`results.json` resizeTests); M3-L08 |
| PASS-8 | **Virtualized grid reflows on resize and bounds the DOM** | `VirtualGrid` listens to `window.resize` + `ResizeObserver` on the container (`web/js/views/virtual-grid.js:42-50,109-161`); mounted cards stayed 8–13 while total works = 13 (all mounted because fixture is small); columns and card widths recomputed after each resize |
| PASS-9 | **Series detail: stacked compact/medium → two-pane expanded+ with 24 px pane spacer** | measured single column at 390/600 (358/472 px); 2 columns at 840+ (`255.36px 416.63px`, gap 24); aside sticky at 840+ (`position: sticky`, `layout.css:610-633`); M3-L04 partial (expanded/large two panes) and M3-L02 pane spacing |
| PASS-10 | **Supporting-pane ratio ≈ two-thirds/remainder on series detail** | 38/62 split (`layout.css:623-632`), measured aside ≈ 36.7–38 % of layout width across 840–2560; M3 supporting-pane canonical: primary ≈ two-thirds, secondary remainder ([supporting pane](https://m3.material.io/foundations/layout/canonical-examples/supporting-pane)) |
| PASS-11 | **Reader readable measure at desktop widths is inside 40–60 chars/line** | 1200/1536: prose content 500 px, font 18 px, median **45 chars/line**; `reader.css:102-118`; M3-T06/M3-L06 |
| PASS-12 | **RTL/bidi mirroring works with logical properties and no overflow** | at 1200 `dir=rtl`: drawer moves to `left:960/right:1200`, content starts at the left pane, no overflow; at 390 bar/page mirror with content left 16; CSS uses `inset-inline`, `padding-inline`, `margin-inline` throughout (`layout.css`/`shell.css`); M3-L09 |
| PASS-13 | **Bottom + app-bar safe-area insets respected** | with `top:47/bottom:34` injected: app bar padding-top 55 px, height 112; compact bottom bar 115 px with padding-bottom 42; main `padding-bottom` 122; snackbar bottom 122; tokens `tokens.css:415-416`, applied at `layout.css:308,339,351`, `shell.css:36,350,355`; `probe3.json` |
| PASS-14 | **Overlays stay within the viewport at all classes** | account menu 223×450 at 390 (left 159/right 382) and at 1200 (961–1184); search dialog 342×269 at 390 (24–366) and 560×269 at 1200 (320–880); both fully inside; `probe3.json` |
| PASS-15 | **Keyboard reachability of every visible control; hidden nav surfaces are not tabbable** | focus inventory enumerates all visible controls in DOM order; the two hidden nav regions are `display:none` and absent from the tab order; only one nav region is focusable per breakpoint (`results.json` → focus) — order-consistency caveat in U5-09 |
| PASS-16 | **200 % text does not create horizontal overflow/clipping of layout** | root `font-size:32px` at 390 on `/library`: `scrollWidth 390/390`, 0 offenders, bottom bar 81 px, tab 64 px (`results.json` textZoom); typography itself is px-based and does not scale — cross-ref accessibility audit (M3-A08/T10) |
| PASS-17 | **XL single-pane content is capped and centred (not stretched)** | `.page` max-inline-size 1600 px at ≥1200 (`layout.css:203-208`); 2560: page 1600 centred in the 2320 px content pane, content 1520 px; matches desktop guidance "If keeping a single pane on desktop, cap and center the content width" ([Desktop](https://m3.material.io/foundations/desktop)) |
| PASS-18 | **No console/page errors during the layout runs** | `results.json` consoleErrors 0 / pageErrors 0 across all phases (session revocations handled by re-login; no app exceptions observed) |

---

## 6. Observations outside the scored findings (cross-references)

- **OBS-1 — Scan HUD hidden below 840 px:** `.app-shell__scan { display:none }` base, `@media (min-width:840px) { .app-shell__scan { display:flex } }` (`web/css/shell.css:174-182,404-408`). On compact/medium the live scan progress is not visible in the chrome (rail has a circular indicator only at ≥600, drawer footer at ≥1200); phones rely on completion snackbars. Visibility-by-breakpoint decision, not a layout failure.
- **OBS-2 — Nav-bar selected-state cues:** selected destination changes the indicator-pill background and label colour (`layout.css:374-391`) but does not switch to the filled icon or bold label required by M3-CO15/M3-A10 (the indicator shape does appear only for the active item, giving a second cue). Cross-ref components/accessibility audit.
- **OBS-3 — Two column models for feeds:** library virtual grid (fixed 140 px min) and Home `.continue-row` (220 px min) differ; unify under one responsive grid token (see U5-11).
- **OBS-4 — Reader `ch` calibration:** CSS `ch` vs actual characters (68 ch ≈ 45 chars); affects the user-facing "Line length (ch)" control semantics (see U5-12).
- **OBS-5 — App-bar title:** pages use the in-content `.page-title` heading rather than an app-bar title; the app bar is a global search/account bar. Not a layout failure (M3 allows a search/action bar), but the scaffold's top-app-bar role is effectively a utility bar.
- **OBS-6 — Admin table:** runtime `/admin` capture was skipped because the only admin credential is the shared `admin` account (probe etiquette: each login revokes the previous session and other auditors' harnesses were using it) and user-role auditors are RBAC-redirected to `/`. Static analysis: `.table-wrap` scrolls the 560 px-min table internally (`surfaces.css:169-181`; `admin.js:130-160`) → no page-level overflow at any width. If required, the components auditor can confirm with a coordinated admin session.

---

## 7. Coverage map (U5 scope → evidence)

| U5 scope item | Result | Where |
|:--|:--|:--|
| M3 window size classes vs app breakpoints | 4 of 5 classes; thresholds 600/840/1200 correct, 1600 missing | §3.1–3.2, U5-01, U5-14 |
| Navigation pattern per class (bar 3–5 / rail / drawer; baseline vs Expressive policy) | baseline mapping bar→rail→drawer; bar destination count wrong; drawer at large/XL at risk; Expressive flexible bar / expanded rail not targeted (documented) | §3.1, U5-02, U5-03, U5-09; PASS-2/3/4 |
| Canonical layouts: list-detail / series split / supporting pane / feed-grid | series split + supporting-pane ratio pass at expanded+; list-detail absent; feed columns non-monotonic; XL 3-pane absent | U5-04, U5-11; PASS-9/10; §3.3 |
| Margins/gutters 16 dp compact, 24 dp larger; 24 dp pane spacing | compact/medium pass; expanded/large/XL oversized; pane spacer 24 pass | U5-06; PASS-9 |
| Content max widths / readable measure | page cap 1440→1600 & centre pass; reader desktop 45 chars pass; compact ~30–36 below floor | PASS-11/17, U5-12 |
| Safe-area / window insets | bottom + app-bar top pass; rail/drawer top inset missing | PASS-13, U5-07 |
| Virtualized grid column behaviour / density | reflow + virtualisation pass; density plan fixed/literal; 1200 dip | PASS-8, U5-11, U5-02 |
| Orientation / resize | resize no-reload pass; landscape rail needs 18 px scroll | PASS-7, U5-13 |
| Keyboard order in adaptive nav | reachable, one surface only; order flips between breakpoints; drawer landmark missing | U5-09, PASS-15 |
| No horizontal overflow at any width | pass: 12 widths × routes incl. boundaries | PASS-6 |
| Touch targets ≥48 | fail: 32–44 px controls | U5-05 |
| RTL | pass | PASS-12 |
| 8 dp spacing scale | gutters on scale; token layer/12 px issues | U5-15 |

---

## 8. Sources cited

All M3 URLs below were fetched during the audit research window (HTTP 200; see `docs/ui-audit/sources.json` for the 61-page content-JSON inventory and its fetch status). The canonical-example URLs were additionally probed live during this audit (HTTP 200, 2026-12-06).

**Layout / window size classes**
- https://m3.material.io/foundations/layout/breakpoints/overview
- https://m3.material.io/foundations/layout/breakpoints/compact
- https://m3.material.io/foundations/layout/breakpoints/medium
- https://m3.material.io/foundations/layout/breakpoints/expanded
- https://m3.material.io/foundations/layout/breakpoints/large-extra-large
- https://m3.material.io/foundations/layout/layout-overview/overview
- https://m3.material.io/foundations/layout/layout-overview/adaptive-design
- https://m3.material.io/foundations/layout/layout-overview/parts-of-layout
- https://m3.material.io/foundations/layout/scaffold/overview
- https://m3.material.io/foundations/layout/grids-spacing/grids
- https://m3.material.io/foundations/layout/grids-spacing/density
- https://m3.material.io/foundations/layout/bidirectionality-rtl
- https://m3.material.io/foundations/desktop
- https://m3.material.io/styles/spacing/overview
- https://m3.material.io/styles/spacing/tokens
- Canonical examples: https://m3.material.io/foundations/layout/canonical-examples/overview · https://m3.material.io/foundations/layout/canonical-examples/feed · https://m3.material.io/foundations/layout/canonical-examples/list-detail · https://m3.material.io/foundations/layout/canonical-examples/supporting-pane

**Navigation components**
- https://m3.material.io/components/navigation-bar/guidelines
- https://m3.material.io/components/navigation-bar/specs
- https://m3.material.io/components/navigation-bar/accessibility
- https://m3.material.io/components/navigation-rail/guidelines
- https://m3.material.io/components/navigation-rail/specs
- https://m3.material.io/components/navigation-drawer/overview
- https://m3.material.io/components/navigation-drawer/specs
- https://m3.material.io/components/navigation-drawer/guidelines
- https://m3.material.io/components/app-bars/specs
- https://m3.material.io/components/app-bars/overview
- Official web token (numeric reference): `material-components/material-web/tokens/versions/v0_192/_md-comp-navigation-bar.scss`, `_md-comp-navigation-rail.scss`, `_md-comp-navigation-drawer.scss`, `_md-comp-top-app-bar-small.scss` (baseline v0.192, Web platform)

**Typography / targets**
- https://m3.material.io/styles/typography/applying-type
- https://m3.material.io/foundations/designing/elements

**Checklist** — items M3-L01…L12, M3-CO15…CO18, M3-A01/A03/A05, M3-T06, M3-L05: `docs/ui-audit/m3-checklist.md` (§8 layout table, §9 components, §10 accessibility).

---

## 9. Reproduction

```bash
cd /home/rplakama/Projects/lustheca
export XDG_CACHE_HOME="$PWD/.nix-cache" XDG_STATE_HOME="$PWD/.nix-state"

# Full 12-point viewport + page matrix (+ resize / orientation / RTL / safe-area / overlays)
AUDIT_USER=auditor-layout AUDIT_PASSWORD=luthesca-audit \
  nix develop -c node .nix-state/audit-layout/layout-audit.mjs          # -> .nix-state/audit-layout/results.json, shots/*.png

# Follow-up probes (compact clearance, safe-area at medium/large, overlay bounds)
AUDIT_USER=auditor-layout AUDIT_PASSWORD=luthesca-audit \
  nix develop -c node .nix-state/audit-layout/probe3.mjs               # -> .nix-state/audit-layout/probe3.json
```

Harness notes: `AUDIT_ONLY_EXTRA=1` re-runs only the resize/RTL/safe-area/orientation/overlay phases against the persisted matrix; each run logs in once (demo server revokes the previous session per account on login). Screenshots referenced in this document are all under `.nix-state/audit-layout/shots/`.

---

*End of U5 deliverable — `docs/ui-audit/findings-layout.md`.*
