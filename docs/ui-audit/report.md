# Luthesca — Material You 3 / M3 Expressive UI deep-dive & conformance report

**Date:** 2026-12-06 · **Base:** committed fix tree (HEAD `45d6d29` + audit deliverables) · **Auditors/reviewer:** independent agents, read-only on app source; all fixes gated by a separate UI reviewer.

This report documents a full, evidence-based audit of the Luthesca web UI against **Google Material You 3 (Material 3)** and **Material 3 Expressive**, the fixes applied, the independent verification, and the items deliberately left as product/blueprint decisions.

---

## 1. Executive summary

| Metric | Value |
|:--|:--|
| Official M3 sources fetched / cited | 180 sources (178×HTTP 200; 2 documented 404 probes), 113 normative checklist items, 9 rendered official reference pages |
| Live UI surfaces audited | every app route at 390×844, 600/840/1200/1440/1536/1600/2560 widths, light + dark + cover-adaptive + reduced-motion + 200 % zoom + coarse pointer |
| Findings | **112** — 1 BLOCKER, 30 MAJOR, 4 moderate, 59 MINOR, 16 NIT, 2 info |
| Findings fixed in this wave | all BLOCKER + MAJOR non-decision findings, plus the majority of minor/nit items (**60+ unique items**, cross-report duplicates merged) |
| Deliberated but not changed | 16 needs-decision / blueprint-intended items (register in §6) |
| Fix commits | 4 atomic commits (tokens/components, adaptive shell, views/ARIA, readers) |
| Independent reviewer | every fix area APPROVED after live re-measurement + rendered screenshots + full web test suites |
| Verification screenshots | **27 real niri window captures** after the fixes (+ the pre-fix set preserved for comparison) |
| Final gates | `check-all --strict` 6/6 PASS, integration smoke 3/3 PASS, web suites (components 117/117, shell 141/141, manga reader 103/103, novel reader 63/63), `nix build`/`nix flake check` PASS |

The headline defects were functional, not just cosmetic: M3 state layers were entirely broken app-wide by an invalid `color-mix()` unit (`hover/pressed` tints computed to transparent), the theme switch left stale cover-adaptive palettes on dynamic pages, System/auto theme ignored `prefers-color-scheme`, library covers never painted, and the manga reader HUD was completely inoperable by pointer *and* keyboard (BLOCKER). All are fixed and independently re-verified.

---

## 2. Method & evidence base

1. **Official-source checklist** — [`m3-checklist.md`](m3-checklist.md) (113 items; MUET/SHOULD/RECOMMENDED with source URL + web verification hint) and [`sources.json`](sources.json) (180 entries). m3.material.io is a JS SPA, so its official content JSON (`/_dsm/content/m3/<build>/…`) and rendered pages were used (build `2026-12-01_23-50-07`); supplementary official sources: developer.android.com M3/Compose docs, `material-components/material-web` v0.192 tokens, `material-foundation/material-color-utilities`, design.google Material 3 Expressive posts.
2. **Official visual references** — [`references/`](references/) — 9 rendered official M3 pages (color roles, typography, shape, motion, buttons, nav bar, dialogs, lists, Expressive).
3. **Live demo deployment** — the real release binary with a synthetic 13-work catalog (CBZ comics, EPUB/TXT novels, PDFs; 4 series; 4 collections; gradient cover art), served on loopback. Scripts: [`../../scripts/ui-audit/demo.sh`](../../scripts/ui-audit/demo.sh), reproducible catalog in [`../../scripts/ui-audit/demo_lib.py`](../../scripts/ui-audit/demo_lib.py).
4. **Real niri screenshots** — the UI was launched as a real Chromium window on the user's **niri** Wayland session (`niri msg action spawn`), driven over CDP, and captured with `niri msg action screenshot-window` → PNG via `wl-paste`, cropped to the opaque content rect (removes niri drop shadow). Matrix: desktop 1440×900 (18 shots), full-output 1536×960 (2), mobile 390×844 (7), light + dark, including overlays (search, account menu, dialog) and readers. Harness: [`../../scripts/ui-audit/capture.sh`](../../scripts/ui-audit/capture.sh) + [`screenshots.json`](screenshots/screenshots.json) (per-shot route, viewport, theme assertion, body-background check, sha256).
5. **Five parallel deep audits** — color/tokens, typography/shape/elevation, components, adaptive layout, motion/accessibility. Findings: [`findings-color.md`](findings-color.md), [`findings-typography-shape-elevation.md`](findings-typography-shape-elevation.md), [`findings-components.md`](findings-components.md), [`findings-layout.md`](findings-layout.md), [`findings-motion-a11y.md`](findings-motion-a11y.md).
6. **Independent calibration + fix gates** — a separate UI reviewer re-derived sampled findings against the official sources and the project blueprint (InitialIMPL.md §B.1), corrected severities/false positives, and then gated each fix area live (computed styles, rects, ARIA, screenshots, full test suites) before commit. It re-verified the final rebuilt build and the niri matrix.

**Precedence rule used:** InitialIMPL.md §B.1 is the product spec; M3 is the design system. Where M3 differs from an explicit blueprint decision, the item is recorded as a **needs-decision**, not silently changed.

---

## 3. Audit results by area

### 3.1 Color system & tokens (14 findings)
Confirmed defects: stale cover-adaptive palettes after theme switch (light theme kept dark inline roles; stale snackbar action 1.62:1), System/auto theme never followed `prefers-color-scheme`, contrast-level model displayed/behaved inconsistently (negative levels produced 3.01–4.02:1 text; knob partly a no-op), production filter chips were colour-only, `inverse-primary` leaked a static role into dynamic themes, sepia reading accent 4.24:1, several target boundaries below 3:1, and 40 % hardcoded scrim vs the 32 % scrim role. **PASS:** 49/49 roles present, resting dark palette hex-identical to the M3 baseline, 0 text-contrast failures across 696 rendered text nodes/18 route-theme captures, 11 live cover palettes + 1 728 synthetic schemes coherent.

### 3.2 Typography, shape, elevation & state layers (22 findings)
Confirmed defects: **state layers app-wide invalid** (`color-mix()` received unitless `0.08`; hovered filled buttons lost their fill entirely), type scale in `px` (0 % scaling at 200 % root), wrong elevation levels (dialog 5 vs 3, sheet 3 vs 1, toolbars 3 vs 2), no focus ring on search inputs, missing shape steps (32/48), off-scale nested card radius, missing hover elevation, and some component/type role drift. **PASS:** all 15 type-role sizes/line-heights/weights/tracking numerically exact, shape-morph approximation reduced-motion aware, elevation token values byte-identical to official v0.192, text contrast and focus rings (2 px primary, 10.9:1) elsewhere.

### 3.3 Components (28 findings)
Confirmed defects: touch targets below 48 dp (icon buttons/chips/menu items/split halves/snackbar action), no tooltips at all, actionable snackbars auto-dismissed in 4 s, sheets without margins/handle affordance, rail active indicator covering the whole item, search dialog width from a CSS-specificity bug, menus wider than 280 dp, progress stop inset, colour-only nav selection, invalid admin-tab ARIA, cardboard M3-Expressive toolbar/split metrics. **PASS:** button colour/emphasis roles and 40 dp height, split-button interaction contract, menu keyboard model, dialogs (28 px radius, focus trap, restraint), chip contrast, progress geometry/ARIA/wavy, snackbar roles/live region, nav landmarks, 120/120 text-pair contrast checks.

### 3.4 Adaptive layout & navigation (15 findings)
Confirmed defects: missing extra-large class (stayed `large` at 1600/2560), content-width/grid-column **density regression** at the 1200 px drawer switch (7→5 columns), gutters 32/40 instead of 24, app bar 72 px, dead `.wsc-compact-only` cascade, compact nav composition (2 destinations + 2 actions), no list-detail pattern, 27–36 chars/line at compact, landmark/keyboard issues. **PASS:** size-class thresholds exact (600/840/1200), no horizontal overflow anywhere, stacked↔2-pane series behaviour, safe-area insets, 200 % zoom at view level.

### 3.5 Motion & accessibility (33 findings)
**BLOCKER:** manga reader HUD inoperable for pointer and keyboard (`closest("[data-mode]")` matched the reader root before the action switch). MAJOR: no navigation landmark at large widths (drawer `<aside>`), search input focus ring suppressed, 200 % zoom overflow + clipped nav labels, hidden HUD kept 11 controls tabbable, actionable snackbar auto-dismiss, expanded motion/reduced-motion gaps, focus-restore failure in the account dialog, generic page titles, missing h1/ARIA in reader/admin/search. **PASS:** text contrast, focus rings, menu/dialog keyboard models, search keyboard flow, progressbar/live-region semantics, reduced-motion CSS matrix, auth form labels.

---

## 4. Fix wave (reviewer-gated, atomic commits)

| Commit | Scope | Key fixes |
|:--|:--|:--|
| `1527395` `fix(ui): …tokens and component conformance` | design tokens, theme engine, components, tooltip module, component tests | state-layer opacity tokens → valid `<percentage>` (hover/pressed/focus restored app-wide); System/auto theme now follows `prefers-color-scheme` (JS + CSS fallback) and theme switches re-derive/clear adaptive palettes via `luthesca:thememodechange`; contrast model aligned (Product default 0.4 / Standard 0.0 / Medium / High, negatives removed, knob applies); dynamic `inverse-primary` derived; sepia accent 4.24→5.24:1; type scale in `rem` (200 % scaling); shape steps 32/48; semantic elevation tokens (dialog 3, sheet 1, toolbar 2, hud 2, snackbar 3); scrim 32 %; **M3 web tooltip component** (hover 500 ms + focus, role=tooltip, aria-describedby, 1.5 s hide); 48 dp hit areas (component controls); menus ≤280 dp; snackbars r=4 px and actionable ones persist; sheets 640/56 + focusable 48 dp handle; toolbars 64/16; split radii 4/4/4/8/12; chips 32 px + outline role + 18 px check; progress 4 px inset; hover elevation +1; dialog triggers `aria-haspopup`; generic focus restore. |
| `409bcde` `fix(ui): align adaptive navigation, layout metrics, and shell accessibility` | layout.css, shell.css, shell.js | gutters 16/24/24/24, app bar 64 px at all classes, rail active indicator 56×32 full pill behind the icon, non-colour selection cue (bold label), dead compact-only cascade fixed, safe-area insets, 200 % zoom no overflow, account-dialog focus restore, `--md-sys-compact-nav-height`, density fix (grid columns non-decreasing 7→7→8→8→8), targets ≥48 px for shell controls. |
| `784eda1` `fix(ui): correct view-level M3/ARIA issues, cover art, and search` | views, router, views.css, surfaces.css, index.html | **work-card covers now paint** (0→207/307 px visible; absolute image fill); adaptive-palette lifecycle in series view; mode-correct palette swatches; chip two-cue in production; sepia/target boundaries; search dialog 720 px + 56 dp input + aria-label + combobox/activedescendant; admin tabs full ARIA tabs + roving tabindex/arrow keys; chapter row non-colour cue; dynamic document titles; virtual grid list semantics + roving focus + reduced-motion scroll; 200 % zoom view overflow; loading progressbar; nav landmark; cover-adaptive + theme handling. |
| `45d6d29` `fix(reader): repair manga HUD activation and align reader M3 metrics` | reader JS/CSS + reader E2E | **manga HUD BLOCKER fixed** (pointer + keyboard activation of next/prev/night/zoom/menu/mode/back; menu focus/arrow/Escape); compact HUD = docked 64 dp above bottom nav (no clipping), desktop floating 64 dp; hidden HUD `inert`/`aria-hidden`/`visibility`; reader type scale on M3 roles; reader targets ≥48 dp incl. 48 px scrubber; HUD pressed role → secondary-container; elevation 2; scrim 32 %; novel search focus ring + 56 dp bar; reduced-motion fling off; reader keyboard maps; heading/live-region/ARIA fixes; reader regression E2E 84→103 checks. |

Reviewer gate evidence per area (live re-measurement + suite runs) was captured before each commit; the final rebuilt binary was re-verified live (see §5).

### Before → after (real niri screenshots)
The pre-fix capture set is preserved in [`screenshots-before/`](screenshots-before/) and the post-fix set in [`screenshots/`](screenshots/), same filenames/routes:

| Surface | Before | After |
|:--|:--|:--|
| Library / Home covers | blank 2:3 placeholders (image clipped) | gradient cover art fills the card; filter chip shows checkmark |
| Filter chips | text-only selection | colour + 18 px check + ≥3:1 outline |
| Search (`/`) | 560 px dialog, 48 dp input, no ring, duplicate hints | 720 px dialog, 56 dp input with focus ring, combobox semantics |
| Reader (manga, mobile) | HUD 56 px clipped 9 px below viewport; controls dead | docked 64 dp bar above the nav, all controls functional, page counter `3 / 4` |
| Reader (novel) | off-scale chrome type, no search ring | M3 title/body/label roles, in-chapter search ring, presets |
| Theme (light/dark/system/adaptive) | stale dark roles after switching; auto ignored OS | correct resting + cover-adaptive palettes; auto follows OS, CSS-only fallback |
| Adaptive shell | app bar 72 px, gutters 32/40, rail indicator whole item | app bar 64 px, gutters 24, 56×32 rail indicator, bold selected label |
| Admin / Settings / Collections / History | no nav landmark / invalid tab semantics / colour-only states | nav landmark, full tabs ARIA, two-cue selection, progressbars |

---

## 5. Verification (independent)

**Functional/browser suites (final tree):**

| Gate | Result |
|:--|:--|
| `node web/tests/components-audit.mjs` | **117/117 PASS** (includes the new M3-conformance phase) |
| `node web/tests/shell-e2e.mjs` (fixture) | **141/141 PASS** |
| `node web/tests/reader_manga_e2e.mjs` | **103/103 PASS** (new HUD-activation/hidden-HUD/target regressions) |
| `node web/tests/reader_novel_e2e.mjs` | **63/63 PASS** |
| `screen scripts/check-all.sh --strict` | **6/6 PASS** — fmt, clippy, cargo workspace tests, modularity (`<800 LOC`, no unwrap), wasm size (108.1 KiB / 350 KiB), responsive visual audit |
| `scripts/integration-smoke.sh` | **PASS** — assembled-server smoke (SPA + WASM ETag/304 + auth/CSRF + SIGTERM WAL) + real-server seeded-catalog API + **real-browser shell E2E** + fixture baseline |
| `nix build .#default` / `nix flake check .` | **exit 0 / exit 0** (both NixOS VM checks still pass) |

**Reviewer sign-off:** the independent UI reviewer re-measured the fix matrix (state layers valid; auto/system theme; 33 inline roles + inverse-primary; rem scaling 28→56; sepia 5.24:1; tooltip 24 px/inverse surface/aria-describedby; 40 px visual buttons with 48 px hit areas; menus ≤280; snackbar 4 px + persist; sheet 588/56/48-handle; toolbars 64/16; split radii; chips 32/outline/check; scrim 0.32; dialog 3/sheet 1; rail 56×32; gutters 16/24; appbar 64; 200 % zoom no overflow; manga HUD live activation; docked HUD 390×64 bottom 755 < nav top 763; covers visible; tabs ARIA; dynamic titles; theme disposal) and approved **F1–F5** before the commits, then re-verified the rebuilt binary and the final niri matrix.

---

## 6. Needs-decision register (not changed — product/blueprint decisions)

These are **not defects**; they were deliberately kept because InitialIMPL.md §B.1 specifies them (or they are optional M3-Expressive/product choices). Each entry names the M3 guidance and the blueprint decision to reconcile.

| # | Item | M3 says | Blueprint / current | Recommendation |
|:--|:--|:--|:--|:--|
| 1 | Extra-large window class (≥1600) | fifth size class with distinct layout | §B.1.4 merges Large/XL into one row (`large` reported at 1600/2560) | Decide: adopt XL class + update §B.1.4, or record deviation |
| 2 | Large/XL navigation surface | rail recommended; drawers allowed at expanded+ | §B.1.4 specifies 240 px expanded drawer ≥1200 | Keep drawer; density monotonicity already fixed (7→8 cols by sizing) |
| 3 | Compact nav composition | 3–5 equal destinations, not single-task actions | §B.1.4 specifies 4 slots: Home, Library, Search, Account/More | Keep blueprint; non-colour cue added; consider moving Search/Account to app-bar actions later |
| 4 | Canonical list-detail | recommended (two panes) for expanded+ | blueprint library is a single-pane grid at all sizes | Future feature if product wants list-detail; series already does 2-pane |
| 5 | Drawer expanded width | baseline 360 dp / 336 dp items | §B.1.4 240 px collapsible | Documented design choice |
| 6 | Menu item height/padding/radius | 48 dp items, updated menu metrics | §B.1.3 records 36 dp desktop / 44 dp coarse, 6 px padding, 8 px radius | Keep blueprint; max-width tightened to 280 dp |
| 7 | Unselected chip boundary | `outline` for target boundaries | §B.1.3 prescribes `outline-variant` for unselected filter chips | Revisit blueprint; interactive boundaries elsewhere now use `outline` |
| 8 | 49-role color schema | M3 full role set incl. fixed roles/inverse | §T3.1/§B.1.1 specify 32-role maps; dynamic path derives inverse-primary (33rd inline role) only | Decide whether to expand schema (crate + server cache + wasm generator) |
| 9 | `Spec::Dms`/2025 tone curves | baseline M3 tone metric table | §B.1.1 pins `Spec::Dms` (2025 curves) — contrast preserved | Documented product decision |
| 10 | Reading measure | 40–60 printed characters/line | §B.1.2/§B.1.4 specify 50–80 ch user range, default 68 ch (≈45–54 glyphs — inside M3 range); compact floor now ≥40 | Keep desktop default; decide if 68 ch slider range should tighten |
| 11 | Bundled webfonts | product may ship fonts | no local assets; system fallback stacks used (M3 allows) | Decide licensing/size vs fallback quality |
| 12 | M3 Expressive physics motion | springs (Expressive tier) | §B.1.2 defines quick 120/standard 160/emphasized 240 ms + 0 ms reduced motion | Decide tier; tokens/curves now complete for baseline tier |
| 13 | Compact search full-screen | search-view guidance on compact | blueprint uses modal `<dialog>`; kept modal (720 px max desktop, compact modal) | Optional refinement |
| 14 | Progress indicator track role | Expressive uses secondary container | baseline web token `surface-container-highest` retained; wavy/stop from Expressive | Decide single tier for progress |
| 15 | Fonts/measure/type: emphasized type set | 15 emphasized styles | not claimed by product | no action |

### Approved M3-over-blueprint deltas (implemented, recorded explicitly)

These three changes intentionally superseded the literal §B.1 text after the audit (they were reviewer-approved as M3 fixes; the blueprint text should be updated accordingly):

1. **Unselected filter-chip border** now uses the `outline` role (≈5.9:1 dark / 4.3:1 light) instead of §B.1.3's `outline-variant` (2.0:1), because M3 requires target boundaries to reach 3:1.
2. **Menu container max width** is now **280 px** (M3 maximum) instead of the 320 px token value; menu item heights/padding/radius remain the §B.1.3 decisions (36/44 dp, 6 px, 8 px).
3. **Sepia reading accent** is now `#7a5c30` (5.24:1) instead of `#8a6a3b` (4.24:1, below the 4.5:1 text floor).

Minor implementation conventions now documented in `tokens.css`: state-layer opacities follow the Material Web v0.192 convention (hover 8 %, focus/pressed 12 %, dragged 16 %) while the live M3 text states 10 %; the 48 px **target** floor is applied to hit areas/boxes while visual sizes stay 40/36/32 dp per M3; app-bar height (64 px) and page gutters (24 px ≥600) were set from M3 values because the blueprint gives no numbers for them; dynamic themes derive `inverse-primary` as a 33rd inline role while keeping the blueprint's 32-role maps.

Additionally, M3 **Android/Compose-only** features (shape-morph API, some navigation-bar APIs, dynamic-color platform services) are recorded in the checklist as N/A for this pure-web implementation; CSS approximations are used where claimed (split-button inner-corner morph, shape transitions) and are reduced-motion aware.

---

## 7. Known limitations / risks

- The **live screenshots were captured on the user's niri session**; window PNGs are 1.25× logical pixels (Wayland scale) — metadata records both logical viewport and PNG size.
- `/setup` cannot be captured on an already-bootstrapped demo; `/login` is captured pre-auth instead.
- The demo catalog uses synthetic gradient cover art (no third-party artwork); visual comparison focuses on layout/tokens/components, not photographic content.
- Headless probes and niri captures were taken at different times but against the same committed build; the reviewer re-ran the measured matrix on the rebuilt demo server.
- Tooltip hover timing (500 ms) is not visible in static screenshots; it was verified by live CDP probes.
- The legacy material-web v0.192 token set documents focus/pressed state layers at 12 % while the live M3 text uses 10 %; the project follows the web-token convention (documented in tokens.css).
- The niri harness clears and uses a dedicated workspace and removes its windows afterward; the user's windows/workspaces are untouched.
- Residual follow-ups from the final review (non-blocking): `data-window-size` can briefly hold an intermediate class during CDP device-metric width transitions (fresh loads/resizes correct; e2e assertions pass) — recommend ResizeObserver/matchMedia classification; desktop reader-page HUD container extends ~8 px past a 900 px viewport (interactive bar is fully inside, no clipping/scroll); reader page exposes 2 `h1` nodes (a11y nit); the capture matrix has no medium-width (600–1199) rail screenshot (rail indicator verified live at 900 px); two `reader-pages` captures are labelled `light` but show the reader's dark reading stage by design (marked in `screenshots.json`).
- Two audits had RBAC-limited access to `/admin` (user-role probe accounts); admin was verified via blueprints+static review by auditors and captured/screenshotted by the harness as admin, and by the reviewer where possible.

---

## 8. Reproduce

```bash
cd lustheca
export XDG_CACHE_HOME="$PWD/.nix-cache" XDG_STATE_HOME="$PWD/.nix-state"

# 1. Live demo (real release binary + synthetic catalog)
scripts/ui-audit/demo.sh start            # prints PORT/BASE_URL/admin credentials

# 2. Real niri screenshots (needs a niri Wayland session + wl-clipboard + chromium)
XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 \
  scripts/ui-audit/capture.sh             # → docs/ui-audit/screenshots/ + screenshots.json

# 3. Test suites used by the fix gates
nix develop -c node web/tests/components-audit.mjs
nix develop -c node web/tests/shell-e2e.mjs
nix develop -c node web/tests/reader_manga_e2e.mjs
nix develop -c node web/tests/reader_novel_e2e.mjs

# 4. Full release gates
nix develop -c scripts/check-all.sh --strict
nix develop -c bash scripts/integration-smoke.sh
nix build .#default && nix flake check .
```

---

## 9. File map

| Path | Contents |
|:--|:--|
| [`m3-checklist.md`](m3-checklist.md) | 113-item normative M3/M3-Expressive checklist with official sources |
| [`sources.json`](sources.json) | 180 fetched sources (URL, title, fetch time, status, method) |
| [`references/`](references/) | 9 rendered official M3 reference pages |
| [`findings-color.md`](findings-color.md) | U2 audit: tokens, roles, contrast, dynamic color |
| [`findings-typography-shape-elevation.md`](findings-typography-shape-elevation.md) | U3 audit: type scale, shape, elevation, state layers |
| [`findings-components.md`](findings-components.md) | U4 audit: component-by-component matrix |
| [`findings-layout.md`](findings-layout.md) | U5 audit: window classes, nav, canonical layouts |
| [`findings-motion-a11y.md`](findings-motion-a11y.md) | U6 audit: motion tokens, accessibility, ARIA/keyboard |
| [`screenshots/`](screenshots/) + [`screenshots.json`](screenshots/screenshots.json) | Post-fix niri capture matrix (27 real window captures) |
| [`screenshots-before/`](screenshots-before/) | Pre-fix niri capture set for comparison |
| [`../../scripts/ui-audit/`](../../scripts/ui-audit/) | Demo deployment + niri capture harness + CDP driver + README |
| `crates/luthesca-server/tests/integration_e2e.rs` | Real-server seeded-catalog + real-browser E2E gate (already committed) |

**License note:** all screenshots are of the self-hosted demo with synthetic cover art; official M3 reference screenshots in `references/` are captured from m3.material.io for design-comparison purposes and are not redistributed as assets in the product.
