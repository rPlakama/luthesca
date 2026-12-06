# Findings — M3 / M3 Expressive Components (audit U4)

**Deliverable:** `docs/ui-audit/findings-components.md` · **Shared task:** `task-26` (U4)
**Auditor:** `audit-components` (delegated by lead) · **Date:** 2026-12-06 · **Repo:** `/home/rplakama/Projects/lustheca` @ `95a0dc8`
**Spec baseline:** [`docs/ui-audit/m3-checklist.md`](m3-checklist.md) (M3 content build `2026-12-01_23-50-07`, U1 `task-23`) — items **M3-CO01…M3-CO27**, plus cross-cutting M3-A/M3-C items where component behaviour requires them.
**Expressive policy:** the app claims "M3 Expressive" (gallery title, T4.2). Per checklist §11-D, Expressive deltas are **optional tier-2/tier-3**; this audit separates *baseline-M3 MUST failures* (always findings) from *Expressive-not-adopted* (flagged but lower severity). The app adopts some Expressive deltas (10-step shape scale, rounded vertical menus, split buttons, toolbars, wavy progress, flexible-ish bottom bar) and mixes them with baseline metrics — mixed baseline/Expressive metrics inside one component is itself called out where observed.

**Method:** source read of all files in scope; headless-Chromium (chromium 154.0.8037.97) DOM/computed-style/ARIA/geometry probes over CDP against the live demo (`http://127.0.0.1:8899`, `auditor` account for authenticated runs, gallery public), viewports 390×844 / 700×900 / 900×900 / 1200×900 / 1440×900, dark + light, coarse-pointer emulation, reduced-motion emulation; contrast recomputed with WCAG formula from resolved foreground/background pairs (alpha composited). Scripts + raw JSON + screenshots are scratch evidence under `.nix-state/audit-components/` (gitignored): `probe-gallery.mjs`, `probe-gallery2.mjs`, `probe-app.mjs`, `probe-app2.mjs`, `probe-contrast.mjs`, `data/*.json`, `shots/*.png`. `docs/ui-audit/screenshots/` (U0) was still empty during this audit; U0 captures should be cross-referenced when they land.

**Scope note:** all component CSS/JS in scope was inspected. The component *library* (T4.2 gallery) and the *shipped app* (T4.3+) are assessed separately where they differ: several components exist only in the gallery and are **not used by any app view** (bottom/side sheets, vibrant/floating toolbars), and some app surfaces re-implement components locally (reader HUDs, admin tabs).

---

## 1. Verdict at a glance

| Severity | Count | Findings |
|:--|--:|:--|
| **BLOCKER** | **0** | — (no component defect blocks a core task) |
| **MAJOR** | **12** | U4-01 … U4-12 |
| **MINOR** | **12** | U4-13 … U4-24 |
| **NIT** | **4** | U4-25 … U4-28 |
| **Total findings** | **28** | 12 MAJOR / 12 MINOR / 4 NIT |

**Status distribution across 27 checklist component items (M3-CO01…CO27):** PASS **2** (CO03, CO26) · PASS-with-note **2** (CO01, CO13) · DEVIATION **17** · MISSING/NOT-ADOPTED **6** (CO05, CO06, CO08, CO23, CO25, CO27).

**Component-level matrix (29 rows incl. 2 custom widgets):** PASS **4** · NOTE **5** · DEVIATION **15** · MISSING **5**.

The component layer is functionally strong — ARIA on menus/dialogs/search, focus management, reduced motion, contrast and most shape/spacing metrics are solid — but it is **not yet M3-metric-conformant**: the recurring failure pattern is *Expressive look, baseline-or-invented measurements*: (a) touch targets below the 48 dp floor, (b) no web tooltips for icon-only controls, (c) a targeted set of component metrics that ignore the official spec (menu/item heights, sheet responsive maxima, toolbar heights, snackbar shape, nav destination count, search view sizing), and (d) badge/FAB/segmented/tooltip components simply absent.

### Top issues (12, priority order)

| # | ID | Severity | Issue | Checklist |
|--:|:--|:--|:--|:--|
| 1 | U4-02 | MAJOR | Interactive targets below 48×48 dp: icon buttons 40 (44 coarse), chips 34 (44), menu items 36 (44), split XS/S 32/40, snackbar action 40, account pill 42 | M3-A01, M3-CO02/04/07/10/14 |
| 2 | U4-01 | MAJOR | **No tooltips at all** (0 `role=tooltip`, 1/3 icon buttons has a `title`): icon-only controls are unlabeled for sighted keyboard/touch users; M3 explicitly requires web tooltips on hover **and** focus | M3-CO07/CO25, M3-A06 |
| 3 | U4-07 | MAJOR | Snackbars with an action **auto-dismiss after 4 s** (default duration applied regardless of `actionLabel`); shape 16 dp instead of 4 dp baseline; no inline web feedback for auto-dismissing snackbars | M3-CO22, M3-A07 |
| 4 | U4-04 | MAJOR | Compact bottom nav has **2 destinations + 2 single-task actions** (Search/Account) instead of 3–5 equal-importance destinations; active state lacks filled-icon + bold-label second cue | M3-CO15 |
| 5 | U4-11 | MAJOR | Sheets ignore responsive spec: at 700 px the bottom sheet is full-window (no 640 dp max / 56 dp margins); side sheet is flush 360 px (docked token 256) with no 16 dp inset; drag handle is not a 48 dp focusable control | M3-CO12/CO13 |
| 6 | U4-08 | MAJOR | Search overlay is not a full-screen search view on compact (342×268 at 390 px), input 48 px vs 56 dp, desktop capped at **560 px** (720 expected — CSS specificity bug), hinted text not a persistent label | M3-CO19 |
| 7 | U4-03 | MAJOR | Menus: list items **36 px** (44 coarse) vs 48 dp; container max-width **320 px** vs 280 dp max; container padding 6 px | M3-CO14 |
| 8 | U4-05 | MAJOR | Rail active indicator is the whole 73.6×64 item with 16 px radius; spec indicator is **56×32 dp `full`**; icon box 40×28; label-small 11 px | M3-CO16 |
| 9 | U4-06 | MAJOR | Large-window navigation is a 240 px drawer with 223×48 full-radius items — neither the baseline drawer (360 dp / 336×56) nor the M3 Expressive expanded rail that replaces it | M3-CO17 (+Expressive policy) |
| 10 | U4-09 | MAJOR | Admin "tabs" use `role=tablist`/`role=tab` but expose `aria-pressed` (no `aria-selected`), no roving tabindex, no arrow-key navigation; panels are `aria-label`led not `aria-labelledby` | M3-A03/A05/A14 |
| 11 | U4-10 | MAJOR | List/navigation selection relies on **color alone** in chapter rows and rail items (no icon/shape/label/weight change) | M3-C11, M3-CO24, M3-A10 |
| 12 | U4-12 | MAJOR | Toolbars: floating toolbar 56 px (spec: all toolbars 64 dp); docked outside padding 8 px (min 16 dp); reader compact "docked" bar has **rounded 18 px corners** (explicitly wrong for docked) and a custom 52 px text-reader HUD | M3-CO20 |

---

## 2. Component × spec conformance matrix

Legend: **PASS** = conforms (measured); **NOTE** = conforms but with a documented nuance; **DEV** = deviation (see finding); **MISS** = component/required variant absent; **N/A** = not applicable / not claimed. "Exp." marks M3 Expressive-only expectations.

| # | Component | M3 items | Status | Key measured evidence | Exp. items | Finding |
|--:|:--|:--|:--|:--|:--|:--|
| 1 | Buttons — filled / tonal / outlined / text | CO01–CO03 | **DEV** | height 40 ✓; padding 24 px (16 recommended); icons 24 px (20 expected); no XS–XL sizes, no elevated, no toggle variant; disabled = 38 % whole-button opacity | size scale, square/shape morph, toggle | U4-13 |
| 2 | Split button (XS–XL) | CO04 | **DEV** | heights 32/40/48/56/64 ✓; gap 2 ✓; menu gap 4 ✓; inner radius 4 px at rest for L/XL (spec 8/12); XS/S halves 32/40 tall, no 48 dp target padding | sizes are Expressive | U4-14 + U4-02 |
| 3 | FAB / extended FAB / FAB menu | CO05–CO06 | **MISS** | no `.fab`, `[class*=fab]`, extended FAB or FAB menu anywhere | (Expressive sizes moot) | U4-26 |
| 4 | Icon buttons | CO07 | **DEV** | 40×40 container ✓ full ✓ icon 24 ✓; target 40/44 < 48; **no tooltip**; toggle selected = container tint only, no outlined→filled icon swap | 4 size/width configs | U4-01, U4-02, U4-21 |
| 5 | Segmented buttons / connected button groups | CO08 | **MISS** | no `.segmented-button` / `.button-group` / `.connected-button-group`; admin "tabs" are filter chips (see U4-09) | successor = connected group (Exp.) | U4-27 |
| 6 | Cards — work cards / settings cards | CO09 | **DEV** | radius 12 ✓; flat/no shadow ✓; coplanar grid ✓; **padding 8 px vs 16 dp**; inter-card gap 12–20 px vs ≤8 dp; card title `title-small` 14/20 (title-medium expected); whole card is one link with no nested actions ✓ | lower elevation/no shadow ✓ | U4-15 |
| 7 | Chips — filter | CO10 | **DEV** | 32 dp min ✓ but computed **34 px**; radius 8 ✓; gap 8 ✓; check+tonal selected ✓ two cues; label contrast 9.56:1 dark / 7.79:1 light ✓; target 34/44 < 48; check icon 16 (18 expected); border `outline-variant` = current Expressive update ✓ | updated stroke token ✓ | U4-16 + U4-02 |
| 8 | Dialogs | CO11 | **NOTE/DEV** | `<dialog>` modal, 560 max ✓, 28 ✓, padding 24 ✓, focus trap/Esc/restore ✓, scroll ✓, 2 footer actions ✓; **scrim 0.40 vs 0.32**; gallery demo adds a header close icon (3 focusables); no 280 min-width guard | — | U4-18 |
| 9 | Bottom sheet | CO12 | **DEV** | 28 top ✓, 640 max ✗ (full width at 700), 56 margins ✗, handle 32×4 ✓ but not focusable / no 48 dp target (not `role=button`); max-height 88 dvh; scrim 0.40 | — | U4-11 |
| 10 | Side sheet | CO13 | **DEV** | 16 dp corner ✓, close affordance ✓, native dialog role ✓, 360 px ≤400 max ✓; flush to edge (docked token 256 expected for docked; modal inset 16 dp optional); **not used in any app view** | — | U4-11 |
| 11 | Menus (rounded vertical) | CO14 | **DEV** | Popover+anchor ✓; 112–280 ✗ (220–320); item height 36/44 vs 48 ✗; container padding 6; gap 4 ✓; first-item focus/Esc/outside/Home/End/j/k/Enter/disabled-skip ✓; role/aria-expanded ✓; theme menu exposes a check icon ✓ (other menus have no selected marker) | rounded shape/morph claimed | U4-03, U4-23 |
| 12 | Navigation bar (compact) | CO15 | **DEV** | present `<600` ✓ 64×32 full indicator ✓ labels always visible ✓ fixed/safe-area ✓; **2 destinations + 2 single-task actions** ✗; no filled-icon/bold-label selected cue; container 81 px (baseline 80) | flexible bar not implemented | U4-04 |
| 13 | Navigation rail (medium/expanded) | CO16 | **DEV** | present ≥600 ✓, 80 px ✓, 6 destinations (3–7) ✓, labels visible ✓, collapsed never hidden ✓; **indicator 73.6×64 r16** (56×32 full spec); icon box 40×28; labels label-small 11 px; no FAB slot | expanded rail absent | U4-05 |
| 14 | Navigation drawer | CO17 | **DEV** | present ≥1200 with labels ✓; **240 px width vs 360**, active item 223×48 vs 336×56; full-width selection pill; no destination-group dividers; compact/medium use bar/rail ✓ (no tiny-screen trap) | expanded rail is Expressive successor (policy) | U4-06 |
| 15 | Top app bars | CO18 | **NOTE/DEV** | sticky small bar 65 px compact ✓; **72 px ≥600** (64 spec); no scrolled elevation (level 2 missing: shadow `none` before/after 500 px scroll); custom search-app-bar composition (brand+search pill+actions) rather than titled app bar | flexible small/medium/large absent | U4-19 |
| 16 | Search bar / search view | CO19 | **DEV** | search pill 48 px (56 expected), full shape ✓ surface-container-high ✓ icon 20 (24); search overlay = `<dialog>` 28 r; **compact 342×268 not full-screen**; **desktop 560 px** (720 expected, specificity); margins 12/24 not implemented; keyboard/aria strong ✓ | expanding search bar not implemented | U4-08, U4-22 |
| 17 | Toolbars (docked/floating/vibrant) | CO20 | **DEV** | role=toolbar ✓; docked 64 ✓ square in gallery ✓; **floating 56 px vs 64**; **outside padding 8 px vs 16 min**; vibrant primary-container pairing ✓; reader compact docked bar 56 px **rounded 18 px**; text-reader HUD custom 52 px | floating/vibrant are Expressive | U4-12, U4-24 |
| 18 | Progress indicators — linear/wavy/circular | CO21 | **NOTE/DEV** | linear 4 px ✓ stop dot 4 px ✓; wavy 14 px with stop ✓; circular 48 px stroke 4 ✓; ARIA ranges + indeterminate ✓; reduced-motion freeze ✓; **track color `surface-container-highest` vs secondary-container**; **no 4 dp inset** (stop flush to end); determinate/indeterminate/ARIA coverage verified across app surfaces | wavy ✓ | U4-17 |
| 19 | Snackbar | CO22 | **DEV** | inverse-surface/on-surface/inverse-primary ✓ contrast 10.17 / 4.97 ✓; min-height 48 ✓; one-at-a-time queue ✓; `aria-live=polite` ✓ no focus move ✓; default 4 s ∈ 4–10 s ✓; **actionable auto-dismisses** ✗; **radius 16 vs 4** ✗; no inline feedback ✗ | — | U4-07 |
| 20 | Badges | CO23 | **MISS** | no dot/count badges; `.work-card__badge` is a 20 px pill media-type tag (radius full), `.badge` a 20 px status pill; no nav/icon counts; label-small used | — | U4-25 |
| 21 | Lists | CO24 | **DEV** | chapter rows 56 ✓ target ≥48 ✓ `<ol>` ✓; **padding 12 vs 16**; selected row radius 12 (Expressive 16/4); selection color-only ✗; menu divider inset 8 vs 16; table cells 16 padding ✓ | selected 16/4 corners (Exp.) | U4-10, U4-20 |
| 22 | Tooltips | CO25 | **MISS** | no tooltip pattern; 0 `[role=tooltip]`; 1 of 3 icon buttons has `title`; menus/toolbars use inline labels instead | rich tooltip absent | U4-01 |
| 23 | Dividers | CO26 | **PASS** | 1 px everywhere (`hr`, `.list-divider`, `.menu-divider`, table row borders); no contrast minimum required; not sole grouping cue (cards+spacing used) | — | — |
| 24 | Loading indicator | CO27 | **MISS** | not implemented/claimed; library loading = `aria-hidden` skeleton grid + `role=status` "Loading catalog…"; no `progressbar` role with purpose label for the initial load | loading indicator is Expressive | U4-28 |
| 25 | Focus indicator (cross-cutting) | M3-E08/A03 | **PASS** | `2 px solid primary` + 2 px offset; measured on button/chip; contrast ≥3:1 in both themes; overlays use native focus containment | — | — |
| 26 | State layers (cross-cutting) | M3-E/M3-C14 | **NOTE** | hover 8 % / focus 12 % / pressed 12 % / disabled content 38 %; spec focus/pressed 10 %; state layer derived from `currentColor` ✓; dialog/overlay scrim 40 % (see U4-18) | — | (U3 owns detail) |
| 27 | Reduced motion (cross-cutting) | M3-A09/M3-MO08 | **PASS** | `prefers-reduced-motion` collapses tokens and freezes wavy/linear/circular/overlay/snackbar animations; `getAnimations()===0` measured; split/menu/chip transitions removed | — | — |
| 28 | Contrast (cross-cutting) | M3-C06/A02 | **PASS** | 120 text pairs per theme, **0 failures** dark & light (gallery) and app views; outlined-button border 5.14:1 dark / 3.8:1 light; disabled exempt | — | — |
| 29 | Component inventory (claimed-in-app) | — | **NOTE** | every in-app icon button has `aria-label`; no `[role=button]` divs; no horizontal overflow at 390/1440 | — | — |

Also audited (not in M3-CO list): **admin tab widget** (U4-09) and **reader HUD toolbars** (U4-24) — both custom re-implementations.

---

## 3. Findings

Severity = user impact × spec MUST-ness. Every finding lists: checklist item(s), status, evidence (file:line + measured value + screenshot), expected value with source URL, and a concrete fix.

### MAJOR

#### U4-01 — Tooltips are entirely missing for icon-only controls
- **Status:** MISSING · **M3:** [M3-CO07](m3-checklist.md#components) (icon button, web tooltip), M3-CO25 (tooltips), M3-A06 · **Expressive relevance:** baseline MUST.
- **Evidence:** DOM survey across app + gallery: `0` elements with `[role="tooltip"]`; `1` of `3` app icon buttons carries a `title` (`#theme-toggle`, set in `shell.js:renderThemeState`); gallery: 15 icon buttons, 0 with `title`, 0 tooltips; no `.tooltip` CSS selector exists (`__m.selectorsExist`). Readers: manga HUD icon buttons (`web/js/reader_manga.js:91-111`) rely on `aria-label` only. Screenshot: [app-1440-library.png](../../.nix-state/audit-components/shots/app-1440-library.png) (theme icon has no text/tooltip), [app-mobile-reader-text.png](../../.nix-state/audit-components/shots/app-mobile-reader-text.png).
- **Expected:** "On web, display a tooltip describing the action while hovering" and "icon buttons should display a tooltip on web hover **and** focus"; plain tooltip 24 dp high, 8 dp padding, 4 dp gap from target, disappears ~1.5 s after leave, `role="tooltip"`. Source: <https://m3.material.io/components/icon-buttons/overview> (web tooltip), <https://m3.material.io/components/icon-buttons/accessibility>, <https://m3.material.io/components/tooltips/specs>, <https://m3.material.io/components/tooltips/accessibility>.
- **Fix:** add a `web/js/components.js` tooltip module (popover/`aria-describedby` + `role="tooltip"`, CSS in `components.css` using 24 dp/8 dp/4 dp metrics, show on hover+focus, hide 1.5 s), and attach to every `.icon-button` with a `data-tooltip` derived from its `aria-label`; wire topbar/HUD icon buttons in `shell.js`, `reader_manga.js`, `reader_novel_chrome.js`.

#### U4-02 — Interactive targets below the 48×48 dp floor
- **Status:** DEVIATION · **M3:** M3-A01, M3-CO02, M3-CO04, M3-CO07, M3-CO10, M3-CO14 · **Expressive relevance:** baseline MUST (Expressive explicitly keeps XS/S targets at 48 dp).
- **Evidence (measured rendered boxes, desktop then coarse-pointer emulation):**
  - `.icon-button` 40×40 desktop; 44×44 coarse (`components.css:49-58`, coarse rule `components.css:412-418` sizes to `--md-sys-touch-target-min: 44px` `tokens.css:392`). Screenshot: app read HUD.
  - `.filter-chip` 34 px tall desktop (44 coarse) — `components.css:227-241`, measured gallery `chips.h=34`, app `44`.
  - `.menu-item` 36 px desktop / 44 coarse — `components.css:205-207` (`min-block-size: var(--md-sys-touch-target-compact)` = 36 px, `tokens.css:393`), measured account menu items 36.
  - Split button XS/S halves 32/40 px tall; **no coarse rule for `.split-button`** (`components.css:412-418` omits it) → still 32/40 on touch. Measured gallery XS 40×32 main / 32×32 trigger, S 40×40.
  - `.snackbar__action` 40 px (44 coarse); account pill 42 px; reader novel HUD buttons 44 px.
- **Expected:** every pointer target ≥48×48 dp; extra-small/small buttons/split-buttons "must still expose a ≥48×48 target" (visible container may be smaller, target area padded). Source: <https://m3.material.io/foundations/designing/elements>, <https://m3.material.io/components/buttons/overview> (target areas), <https://m3.material.io/components/split-button/accessibility>, <https://m3.material.io/components/icon-buttons/accessibility>, <https://m3.material.io/components/chips/guidelines>.
- **Fix:** raise the coarse/fine floor for component targets to 48 px (`.icon-button`, `.menu-item`, `.filter-chip`, `.snackbar__action` must be ≥48 px in both pointer modes — keep 40 px visual for icon buttons but add a `::before`/`min-block-size` hit area); add `.split-button` to the coarse rule with `min-block-size:48px` and vertically-centred composition (XS/S variants need padding or a 48 px wrapper); account pill min 48; reader HUD buttons 48. Accept >48 min-height where it changes layout (chips 48 px tall is allowed by M3 for touch).

#### U4-03 — Menu metrics: item height and container width exceed/undershoot spec
- **Status:** DEVIATION · **M3:** M3-CO14 · **Expressive relevance:** vertical menu rounding is Expressive; item height/container limits are baseline MUSTs.
- **Evidence:** all 15 `.rounded-menu` instances: `min-inline-size:220px`, **`max-inline-size:320px`** (`tokens.css:411-412` consumed at `components.css:175-181`), container padding **6 px**; `.menu-item` min-block-size **36 px** desktop / 44 coarse (`components.css:205-207`), measured item boxes `[36,36,36,36]` and 9-item account menu 426 px tall. Screenshot: [gallery-menu-open.png](../../.nix-state/audit-components/shots/gallery-menu-open.png), [app-account-menu.png](../../.nix-state/audit-components/shots/app-account-menu.png).
- **Expected:** container width **112 dp min / 280 dp max**, item height **48 dp**, left/right padding **12 dp**, divider top/bottom padding 8 dp, targets 48 dp; first-item focus, Esc/outside close (all present). Source: <https://m3.material.io/components/menus/specs>.
- **Fix:** set `--md-sys-menu-max-width: 280px` (or clamp with `min(280px, 100vw-16px)`); `--md-sys-menu-min-width: 112px` (keep a practical 200–220 px *width* via `inline-size` on menus that need it, not `min-inline-size`, if design wants wider); `--md-sys-menu-inline-padding: 8px`; set `.menu-item { min-block-size:48px; padding-block:12px }`; divider margin-block 8 dp.

#### U4-04 — Compact bottom navigation: only 2 destinations + 2 single-task actions; weak selected cue
- **Status:** DEVIATION · **M3:** M3-CO15 · **Expressive relevance:** flexible nav bar not implemented; baseline bar is "no longer recommended" in Expressive but still the audit floor.
- **Evidence:** `shell.js:275-284` renders `PRIMARY_DESTINATIONS[0..1]` (Home, Library) as links and then appends **action buttons** Search + Account (`actionItem(... "bottom")`). Measured at 390 px: `destinations:2`, `actions:2`, items 90.5×64, active indicator 64×32 full ✓, labels visible 12/16 ✓; active item uses icon+label color change + pill, **same icon glyph for both states**, label weight stays 500. Screenshot: [app-mobile-library.png](../../.nix-state/audit-components/shots/app-mobile-library.png).
- **Expected:** nav bar "provides access to **three to five destinations**" of equal importance; "Navigation bars shouldn't be used for accessing single tasks"; selected destination uses **filled icon + bold label**, unselected outlined icon + medium label; active indicator 64×32 `full`. Source: <https://m3.material.io/components/navigation-bar/guidelines>, <https://m3.material.io/components/navigation-bar/specs>, <https://m3.material.io/components/navigation-bar/accessibility>.
- **Fix:** put Collections/History (already implemented destinations) into the compact bar → 4 destinations; move Search to the app-bar affordance (already present) and Account to the app-bar account pill (already present) — removes single-task actions. Add a filled-variant icon per destination (sprite pairs `i-home`/`i-home-fill`, etc.) and `font-weight:600` on the selected label.

#### U4-05 — Navigation rail active indicator uses the wrong shape/size
- **Status:** DEVIATION · **M3:** M3-CO16 · **Expressive relevance:** collapsed rail metrics are baseline.
- **Evidence:** 900 px viewport: rail 80 px wide ✓, 6 items 73.6×64; active item paints the **whole 73.6×64 item** with `secondary-container` and `border-radius:16px` (`shell.css:236-241`), icon wrapper 40×28 (`shell.css:244-250`), label `label-small` 11 px (`shell.css:228`). No 56×32 indicator element exists. Screenshot: [app-1440-library.png](../../.nix-state/audit-components/shots/app-1440-library.png) (drawer state) / measured at 900 px.
- **Expected:** rail 80 dp wide, **3–7 destinations**, active indicator **56×32 dp, `full` shape**, icon 24 dp, label medium; medium→XL only. Source: <https://m3.material.io/components/navigation-rail/guidelines>, <https://m3.material.io/components/navigation-rail/specs>, web token `_md-comp-navigation-rail.scss` (indicator 56×32, width 80).
- **Fix:** add a dedicated `.nav-rail__icon` pill: `inline-size:56px; block-size:32px; border-radius:9999px; background: transparent` and set the indicator background on it when `aria-current=page` (not on the item); keep item hover subtle; raise label to `label-medium` 12/16; item height 56–64.

#### U4-06 — Large-window navigation: 240 px drawer is neither baseline M3 drawer nor Expressive expanded rail
- **Status:** DEVIATION · **M3:** M3-CO17 · **Expressive relevance:** M3 Expressive explicitly says the **expanded navigation rail replaces the drawer** — a policy decision the app hasn't recorded.
- **Evidence:** `tokens.css:407` `--md-sys-nav-drawer-width: 240px`; `.nav-drawer__item` 223×48 with `border-radius: full` (`layout.css:414-427`); measured drawer 240 px wide, 6 items 223×48, no group dividers (`shell.js` renders flat list), item labels truncated only by `overflow` on a plain span. Screenshot: [app-1440-library.png](../../.nix-state/audit-components/shots/app-1440-library.png).
- **Expected (baseline drawer):** container **360 dp**, active indicator **336×56 dp**, left/right padding 28 dp, full-width dividers between destination groups, modal variant in compact/medium with scrim. Source: <https://m3.material.io/components/navigation-drawer/specs>, <https://m3.material.io/components/navigation-drawer/guidelines>. **Expressive alternative:** expanded navigation rail (standard or modal, opens from a menu icon) replaces the drawer — <https://m3.material.io/components/navigation-rail/guidelines>, <https://m3.material.io/blog/building-with-m3-expressive>.
- **Fix (choose + document one):** (a) baseline: 360 px drawer, 336 px indicator, 28 px side padding, group dividers, truncation class on labels; or (b) Expressive: replace ≥1200 px drawer with expanded rail (80 px collapsed ↔ expanded, menu-icon toggle, FAB slot) and record the decision in the design doc. The current 240 px variant matches neither.

#### U4-07 — Snackbar: actionable snackbars auto-dismiss; shape 16 dp vs 4 dp; no inline fallback
- **Status:** DEVIATION · **M3:** M3-CO22, M3-A07 · **Expressive relevance:** snackbar has **no** Expressive update — 4 dp corner is current.
- **Evidence:** `components.js:600-607` — `duration` defaults to **4000 ms regardless of `actionLabel`**; `pumpSnackbarQueue()` arms the timeout whenever `duration > 0` (`components.js:565-571`), so an actionable snackbar times out. Measured: gallery action snackbar with `duration:1200` resolved `"timeout"` after **1612 ms**; shell `notify()` (`shell.js:568-576`) sends actionLabel + 4000 ms (e.g. scan-complete "Open admin"). Shape: `.snackbar { border-radius: var(--md-sys-shape-lg) }` = **16 px** (`components.css:377-381`), not `extra-small` 4 dp. Links host `aria-live=polite`, no focus move, one at a time, 48 px min-height, inverse roles — those PASS. Screenshot: [gallery-snackbar.png](../../.nix-state/audit-components/shots/gallery-snackbar.png).
- **Expected:** elevation level 3, shape **extra-small 4 dp**, 48→64/68 px for 1–2 lines; auto-dismiss only when **no action** (4–10 s), **actionable snackbars must not auto-dismiss**; on web, auto-dismissing snackbars must also communicate inline near the triggering action. Source: <https://m3.material.io/components/snackbar/specs>, <https://m3.material.io/components/snackbar/accessibility>, web token `_md-comp-snackbar.scss` (`corner-extra-small`).
- **Fix:** `showSnackbar`: if `actionLabel` and no explicit duration → `duration: 0` (persist; dismiss on action/Esc); caller may pass a short duration only with an inline confirmation. Set radius to `var(--md-sys-shape-xs)` (4 px). Add optional inline confirmation text/aria-live near the trigger for auto-dismissing messages (or make all action messages actionable).

#### U4-08 — Search bar/search view sizing and responsive behaviour
- **Status:** DEVIATION · **M3:** M3-CO19 · **Expressive relevance:** expanding search bar not implemented; baseline metrics apply.
- **Evidence:** compact 390 px: `#search-dialog` measured **342×268.8**, `fullScreen:false`, input `48 px` high (`surfaces.css:28-38`), radius 28 (dialog, not search bar 56/full), scrim 0.4; desktop 1440: **560 px wide** although `.search-dialog { inline-size: min(720px,…) }` exists (`surfaces.css:11-13`) — it is overridden by the higher-specificity `dialog.dialog { inline-size: min(560px, calc(100vw-48px)) }` (`components.css:317-318`). App-bar search pill: 48 px high, radius full, `surface-container-high` ✓, leading icon 20 px (24 expected), no 24→12 px focused margin change. Input has no `aria-label`/`<label>`; placeholder is the only hint. Screenshots: [app-mobile-search-overlay.png](../../.nix-state/audit-components/shots/app-mobile-search-overlay.png), [app-desktop-search-overlay.png](../../.nix-state/audit-components/shots/app-desktop-search-overlay.png).
- **Expected:** search bar height **56 dp**, width min 360/max 720, `full` shape, `surface-container-high`, level 3, leading icon 24, margins 24 dp unfocused → 12 dp focused; full-screen search **view** on compact (full width & height of the window), hinted text doubles as the accessible label. Source: <https://m3.material.io/components/search/specs> (height/width/paddings), <https://m3.material.io/components/search/guidelines> (full-screen layout), <https://m3.material.io/components/search/accessibility>.
- **Fix:** bump specificity (`.search-dialog.dialog` or reorder) so the search view can reach 720 px; on `<600px` render the search dialog edge-to-edge (`inline-size:100vw; block-size:100dvh; margin:0; border-radius:0`) to form a full-screen search view; input min-height 56 px; search pill min-height 56 px (or 48 with documented note); leading icon 24; add `aria-label` on the input (keep placeholder as hint) and implement the 24→12 px margin transition if adopting the Expressive expanding bar.

#### U4-09 — Admin "tabs" misuse tab semantics; no keyboard arrow navigation
- **Status:** DEVIATION · **M3:** M3-A03 (keyboard), M3-A05 (roles), M3-A14 (states); ARIA Tabs pattern.
- **Evidence:** `admin.js:54-77` — `div role="tablist"` containing `button role="tab"` with `aria-pressed` (not `aria-selected`), no `tabindex` roving; panels `role="tabpanel"` labelled with `aria-label` instead of `aria-labelledby`; selection handler is `queueMicrotask(selectTab)` (`admin.js:103`). Measured: all three tabs `aria-selected:null`, `aria-pressed:"true/false"`; pressing ArrowRight on a focused tab leaves focus on the same tab (`afterArrow` = "Libraries & Scanner"); tab boxes 34 px. Screenshot: [app-admin-libraries.png](../../.nix-state/audit-components/shots/app-admin-libraries.png).
- **Expected:** ARIA tabs: `aria-selected`, one `tabindex=0` roving (others `-1`), Left/Right (or Up/Down) arrow navigation, `aria-controls`/`aria-labelledby` pair, panels focusable when no focusable content; M3 keyboard operability for composite widgets. Source: <https://m3.material.io/components/tabs/specs> (M3 tabs component), <https://developer.android.com/develop/ui/compose/accessibility> (semantics concepts), <https://m3.material.io/foundations/interactive-states> (keyboard focus). *(M3 tabs is not in the M3-CO checklist list; assessed as the closest M3 pattern.)*
- **Fix:** either implement M3 tabs properly (roving tabindex, `aria-selected`, arrow keys, `aria-labelledby`) or demote the control to a `role=group` of toggle buttons with correct `aria-pressed` (`data-filter-chip` chips already render that way) — do not mix `role=tab` with `aria-pressed`.

#### U4-10 — Selection conveyed by color alone (chapter list, rail, nav)
- **Status:** DEVIATION · **M3:** M3-C11, M3-CO24, M3-A10 · **Expressive relevance:** lists selected-state radii are Expressive, the two-cue rule is baseline.
- **Evidence:** chapter rows (`series.js:229-245`, `views.css:297-315`): current chapter gets only `aria-current="true"` + `background: secondary-container` + `color: on-secondary-container`; measured active row `bg rgb(149,95,111)`, `color rgb(255,255,255)`, **no icon, font-weight unchanged (400)**. Rail/nav active items likewise change background+label color only, same icon. Screenshot: [app-series-auditor.png](../../.nix-state/audit-components/shots/app-series-auditor.png).
- **Expected:** "Indicate selection with more than color" — e.g. filled icon + bold label, checkmark, or shape change. Source: <https://m3.material.io/components/lists/accessibility>, <https://m3.material.io/components/navigation-bar/accessibility>, <https://m3.material.io/components/lists/specs>.
- **Fix:** chapter row: bold `title-small`/`label-large` on active + leading `i-play`/dot icon; rail/nav: filled icon + 600 weight label; keep `aria-current`.

#### U4-11 — Bottom/side sheets: responsive maxima, handle accessibility, and app usage
- **Status:** DEVIATION (component exists only in gallery; **no app view uses `dialog.sheet`** — verified by grep). · **M3:** M3-CO12, M3-CO13.
- **Evidence:** at 700×900 the bottom sheet is **700 px wide, 0 margins**, `max-inline-size:100%` (`components.css:338-347`); measured x=0/right=700. Spec: "full window width **up to 640 dp**; when window width exceeds 640 dp, **56 dp top and side margins**", modal initial height capped at 50 % of screen. Handle: `.sheet__handle` 32×4 ✓ (`components.css:350`) but rendered as `<span aria-hidden>` in gallery markup (`gallery.html:sheet-toc`) — not focusable, no `role=button`, no 48 dp hit area, no resize behaviour. Side sheet ≥840: 360 px flush right (`inset-inline-end:0`, `views/components.css:358-370`), 16 px start corners ✓; max-width 400 ✓; docked token is 256 dp; modal inset 16 dp is optional. Screenshots: [gallery-sheet-mobile.png](../../.nix-state/audit-components/shots/gallery-sheet-mobile.png), [gallery-sheet-700.png](../../.nix-state/audit-components/shots/gallery-sheet-700.png), [gallery-sheet-desktop.png](../../.nix-state/audit-components/shots/gallery-sheet-desktop.png).
- **Expected:** bottom sheet 28 dp top corners, 640 dp max width + 56 dp top/side margins >640 dp, drag handle 32×4 with accessible **48 dp** hit area (top 48 dp interactive when resizable; `role=button`, Tab-focusable, Space/Enter cycles heights), level-1 elevation; side sheet: standard vs modal variants, modal 16 dp corners, always-present close affordance, `dialog` role, docked width 256 dp (web token)/max 400 dp. Source: <https://m3.material.io/components/bottom-sheets/overview>, <https://m3.material.io/components/bottom-sheets/specs>, <https://m3.material.io/components/bottom-sheets/accessibility>, <https://m3.material.io/components/side-sheets/specs>, <https://m3.material.io/components/side-sheets/accessibility>.
- **Fix:** add `@media (min-width:640px){ dialog.sheet { max-inline-size:640px; margin-inline:auto 56px; margin-block-start:56px; border-radius:28px } }` (or centered with 56 px margins); implementation of drag handle as `<button class="sheet__handle" aria-label="Resize sheet" role="button">` with 48 px tall hit area and preset-height cycle; if the app keeps using dialogs instead of sheets, remove the unused component from the "shipped surface" claims or wire it to the TOC/settings surfaces (currently plain dialogs).

#### U4-12 — Toolbar metrics: floating height, outside padding, docked rounding in reader
- **Status:** DEVIATION · **M3:** M3-CO20 · **Expressive relevance:** toolbars are Expressive components; metrics are normative for the component.
- **Evidence:** tokens `--md-sys-toolbar-floating-height:56px` (`tokens.css:402`), measured floating toolbar **56 px** (gallery), `padding:6px 10px`; docked 64 px ✓ but `padding-inline:8px` (`components.css:75-80`) with measured first/last item inset **8 px** — spec minimum outside padding **16 dp**; docked square corners ✓ in gallery; reader compact "docked" equivalent: `.manga-reader__bottombar` at `<600px` is 374×**56** with **`border-radius:18px`** and measured 9 px below the 844 px viewport bottom (`reader_manga.css:287-310`, measured bottomGap −9); reader text HUD is a custom 52 px pill (`reader.css:342-360`, measured w=284/h=52, buttons 44, icons 20). Screenshots: [app-reader-pages.png](../../.nix-state/audit-components/shots/app-reader-pages.png), [app-mobile-reader-pages.png](../../.nix-state/audit-components/shots/app-mobile-reader-pages.png), [app-mobile-reader-text.png](../../.nix-state/audit-components/shots/app-mobile-reader-text.png).
- **Expected:** "all toolbars are **64 dp** high, center-aligned, equal padding between items, minimum outside padding of **16 dp**"; docked toolbar spans full width, **square corners** (rounded docked corners imply expansion and are wrong); toolbar itself has no default interactions; web container exposes `role="toolbar"`. Source: <https://m3.material.io/components/toolbars/specs>, <https://m3.material.io/components/toolbars/guidelines>, <https://m3.material.io/components/toolbars/accessibility>.
- **Fix:** floating height 64 px (or document a deliberate 56 px expressive variant with design sign-off — current tokens say 56 while the spec says 64); docked `padding-inline:16px` (plus inner item gap consistent 8 px); reader compact: remove border-radius (square docked) or switch to the floating pill variant explicitly, fix the 9 px below-viewport offset (align HUD inside the reader mount above the shell bottom bar/safe area); raise the novel HUD to 64 px/48 px targets or reuse `.toolbar` classes.

### MINOR

#### U4-13 — Button metrics: padding, icon size, missing variants, disabled state
- **Status:** DEVIATION · **M3:** M3-CO01, M3-CO02, M3-CO03 · **Expressive relevance:** size scale/shape morph/toggle are Expressive; small-button padding and icon size are current Expressive recommendations.
- **Evidence:** `.button { padding: 8px 24px; min-block-size:40px }` (`components.css:28-37`) — 40 dp height ✓ label-large ✓; filled/tonal/outlined/text all present with correct role pairs (`components.css:38-45`); **no `.button--elevated`** (CSS probe `false`) though checklist lists five color options; **no size configurations** (`.button[data-size]` absent); **no toggle variant**; **no `.button .md-icon` sizing rule** → icons render 24 px (spec 20 dp); home "Search" outlined button with icon measured **42 px** tall (border adds 2 px vs 40 for filled/tonal); disabled is `opacity:.38` on the whole button (`components.css:46-48`; measured opacity 0.38) instead of 12 % container + 38 % label. Screenshot: [app-1440-home-auditor.png](../../.nix-state/audit-components/shots/app-1440-home-auditor.png).
- **Expected:** default 40 dp; **16 dp horizontal padding for small buttons (24 dp no longer recommended)**; leading/trailing icons **20 dp**; five sizes XS–XL/squares/pressed morph are Expressive; disabled container 12 %/label 38 %. Source: <https://m3.material.io/components/buttons/overview>, <https://m3.material.io/components/buttons/specs>, web token `_md-comp-filled-button.scss` (height 40, icon 18 baseline), <https://m3.material.io/styles/interaction/states/state-layers>.
- **Fix:** change default padding to `8px 16px` (keep 24 for a `button--wide` opt-in); add `.button .md-icon { inline-size:20px; block-size:20px }`; add `.button--elevated` (surface-container-low + level-1 shadow, primary label); align `box-sizing`/border so outlined+icon is 40 px; implement disabled as `background: color-mix(... 12%)` + label 38 % rather than whole-element opacity; add `data-size="xs…xl"` sizings + square shape + pressed radius table if adopting Expressive buttons.

#### U4-14 — Split button: inner-corner radii at rest for L/XL (and morph target)
- **Status:** DEVIATION · **M3:** M3-CO04 · **Expressive relevance:** split button is Expressive; sizes/gap/targets normative.
- **Evidence:** default `--_split-radius-inner: var(--md-sys-shape-xs)` = 4 px for every size (`components.css:103-110`); radius only applied at `:hover/:focus-within/:active/:has(...)` to 12 px (`components.css:148-150`). At rest: XS 4 (spec 4 ✓), S 4 ✓, M 4 ✓, **L 4 vs 8 dp**, **XL 4 vs 12 dp**; measured all sizes `mainInnerRadius/triggerInnerRadius = 4px`. Morph target is uniformly 12 px (pressed/hover values are not machine-readable in the official diagram; cannot assert). Screenshot: [gallery-split-l-open.png](../../.nix-state/audit-components/shots/gallery-split-l-open.png).
- **Expected:** inner corners follow the size: **XS 4 / S 4 / M 4 / L 8 / XL 12 dp**; gap always 2 dp; menu 4 dp from the split button; 48×48 targets per half; trailing control exposes expanded/collapsed state + “more options” label. Source: <https://m3.material.io/components/split-button/specs>, <https://m3.material.io/components/split-button/accessibility>.
- **Fix:** per-size inner radius tokens (`data-size="l" → 8px`, `xl → 12px`) at rest and a per-size morph (+4 px) on hover/press; keep 2 px gap ✓ and 4 px menu offset ✓; add the 48 dp targets (U4-02).

#### U4-15 — Cards: padding, inter-card spacing, headline type role
- **Status:** DEVIATION · **M3:** M3-CO09 · **Expressive relevance:** "lower elevation/no shadow" adopted ✓.
- **Evidence:** `.work-card { padding:8px; border-radius:12px }` (`layout.css:520-534`) — measured 149.7×277 card, padding 8, radius 12, shadow none ✓, filled surface-container ✓, whole card is one `<a>` with no nested actions ✓ (progressbar role is non-interactive); library grid gaps 12/16/20 px (`layout.css:499-518`); card title uses `title-small` 14/20 (`layout.css:568-576`); gallery demo cards use 16 px padding (`.demo-card`) but shrink to 8 px once in the app grid. Screenshot: gallery cards section / [app-1440-library.png](../../.nix-state/audit-components/shots/app-1440-library.png).
- **Expected:** corner radius 12 dp, **left/right padding 16 dp**, **padding between cards 8 dp max**, label alignment start; Expressive cards lower elevation/no shadow. Source: <https://m3.material.io/components/cards/specs>, <https://m3.material.io/components/cards/overview>, <https://m3.material.io/components/cards/accessibility>.
- **Fix:** card padding 16 px (cover may bleed with negative margin if the 2:3 cover needs full width), grid gap ≤8 px (or explicitly document the 12 px density choice), headline `title-medium`.

#### U4-16 — Chips: computed height, icon size, missing chip families
- **Status:** DEVIATION · **M3:** M3-CO10 · **Expressive relevance:** updated stroke token adopted ✓; 18 dp icons per spec.
- **Evidence:** `.filter-chip { min-block-size:32px; padding:6px 14px; border:1px solid outline-variant; border-radius:8px }` (`components.css:227-241`) → **measured 34 px** at rest (content 20 px line-height + 12 px block padding + 2 px border > 32 px min-height), 44 px coarse; `.filter-chip__check` is **16 px** (`components.css:243`) vs 18 dp spec; gap 8 ✓; label contrast 9.56:1 (dark)/7.79:1 (light) ✓; selected = tonal fill + check ✓; only **filter** chips exist (no assist/input/suggestion chips; no input-chip text entry). Screenshot: [gallery-390-chips.png](../../.nix-state/audit-components/shots/gallery-390-chips.png).
- **Expected:** container height 32 dp, 8 dp corner, 18 dp icons, 8 dp min space, 48 dp target, label ≥3:1; update "stroke color from outline to outline variant" (Expressive). Source: <https://m3.material.io/components/chips/specs>, <https://m3.material.io/components/chips/guidelines>, web token `_md-comp-assist-chip.scss` (height 32, outline 1).
- **Fix:** make 32 px exact (`min-block-size:32px` includes border — set `block-size:32px; padding-block:0; align-items:center`), check icon 18 px, add assist/input/suggestion variants only if product needs them; the filter-only set is otherwise acceptable.

#### U4-17 — Progress track color and edge inset
- **Status:** DEVIATION · **M3:** M3-CO21 · **Expressive relevance:** stop dot/wavy adopted ✓.
- **Evidence:** linear track: active primary ✓, **inactive `surface-container-highest`** (`components.css:256-259`) and circular track same (`components.css:307`); stop dot 4 px ✓ but `stopInsetEnd = 0` — the 4 px stop circle sits flush with the container end (`components.css:247-250` grid with trailing 4 px column; measured track 296 px, stop right edge = track right edge). No 4 dp inset from container edges. Wavy 14 px + stop ✓; circular 48 px/stroke 4 ✓.
- **Expected:** active **primary**, track **secondary-container** (Expressive color spec); linear indicator inset from the edge by 4 dp; stop indicator 4 dp circle for determinate linear; active ≥3:1 against background (passes). Source: <https://m3.material.io/components/progress-indicators/specs>, <https://m3.material.io/components/progress-indicators/overview>, web token `_md-comp-linear-progress-indicator.scss` (track/active 4).
- **Fix:** `--md-sys-color-surface-container-highest → secondary-container` for progress tracks (both linear + circular), add 4 px inline inset on `.progress-linear` wrapper and keep the stop circle inside it.

#### U4-18 — Dialog scrim opacity, action count, min width guard
- **Status:** NOTE/DEVIATION · **M3:** M3-CO11 · **Expressive relevance:** none.
- **Evidence:** dialog 560 max ✓ 28 ✓ 24 padding ✓ focus trap/Esc/restore ✓ 2 footer actions with confirming rightmost ✓ dismissive never disabled ✓ body scrolls ✓; **`::backdrop` background `rgba(0,0,0,0.4)`** (`components.css:327`, computed) vs official token **0.32**; gallery demo dialog has header close icon + 2 footer actions = **3 focusable actions** (`gallery.html:dialog-demo`); `inline-size: min(560px, calc(100vw-48px))` with no `min-inline-size` → below a ~328 px window the dialog would be <280 dp. Screenshot: [gallery-dialog.png](../../.nix-state/audit-components/shots/gallery-dialog.png).
- **Expected:** width 280–560 dp, 28 dp shape, scrim obscuring the rest (web token opacity 0.32), at most two actions (one confirming/one dismissing), Esc closes, initial focus first interactive, focus cycles, scrolls on overflow. Source: <https://m3.material.io/components/dialogs/specs>, <https://m3.material.io/components/dialogs/guidelines>, web tokens `_md-comp-dialog.scss`/`_md-comp-scrim.scss`.
- **Fix:** backdrop `rgb(0 0 0 / 32%)`; `min-inline-size:280px` (and on very narrow windows use `min(280px, calc(100vw-32px))`); remove the header close icon from dialogs with explicit Cancel (or document the third affordance as an intentional exception — official dialog guidance is max two actions).

#### U4-19 — Top app bar: height and scroll elevation
- **Status:** DEVIATION · **M3:** M3-CO18 · **Expressive relevance:** medium/large flexible app bars not adopted (optional).
- **Evidence:** compact app bar 65 px (64 + 1 px border) ✓; at ≥600 px `min-block-size:72px` (`shell.css:391-402`) measured **72 px** at 700/900/1200/1440 — no M3 size is 72 dp (small 64; baseline medium 112, deprecated in Expressive; flexible heights hug content). Scrolled state: no elevation/shadow change — measured `boxShadow: none` before and after `scrollTo(0,500)` (`shell.js`/`app.js` contain **no scroll listener**; only `updateBreakpoint` on resize); app bar stays level 0 while content scrolls under it. Screenshot: [app-mobile-library-scrolled.png](../../.nix-state/audit-components/shots/app-mobile-library-scrolled.png).
- **Expected:** small app bar **64 dp**; scrolled app bar elevation level 2, unscrolled level 0; don't customize heading/actions; Expressive flexible bars replace baseline medium/large. Source: <https://m3.material.io/components/app-bars/specs>, <https://m3.material.io/components/app-bars/overview>, web token `_md-comp-top-app-bar-small.scss` (64).
- **Fix:** keep 64 px at all breakpoints (or implement the flexible hug-height variant deliberately); add a scroll listener/`IntersectionObserver` toggling `data-scrolled` on `.app-shell__appbar` with `--md-sys-elevation-2`; consider an M3 flex app-bar title pattern for page titles.

#### U4-20 — Lists: item padding, selected radii, divider inset
- **Status:** DEVIATION · **M3:** M3-CO24 · **Expressive relevance:** selected 16/4 radii are Expressive.
- **Evidence:** `.chapter-row { min-block-size:56px; padding:8px 12px; border-radius:12px }` (`views.css:297-315`) → measured 56 px ✓ but **12 px inline padding vs 16 dp**; selected radius 12 (spec Expressive selected = 16 dp outer/4 dp inner, unselected inner 4); menu divider `margin:4px 8px` (`components.css:223`) → **8 px inset vs 16 dp** for inset dividers; search results 56 px rows ✓; data-table cells 16 px padding ✓; no list dividers in long lists (chapter list uses spacing). Target ≥48 ✓.
- **Expected:** 56/72/88 dp heights; leading/trailing padding 16 dp; 1 dp divider, 16 dp inset; target ≥48; two visual cues for selection; Expressive selected list-item corners 16 outer/4 inner. Source: <https://m3.material.io/components/lists/specs>, <https://m3.material.io/components/lists/guidelines>, <https://m3.material.io/components/lists/accessibility>, web token `_md-comp-list.scss` (16 px padding/inset).
- **Fix:** chapter-row padding-inline 16 px; selected row radius 16 px with 4 px inner corners (or full-radius supported-pane style); menu/list dividers 16 dp inset; add divider between chapter groups only if it aids scanning.

#### U4-21 — Toggle icon buttons don't switch outlined→filled icon
- **Status:** DEVIATION · **M3:** M3-CO07 · **Expressive relevance:** toggle icon button is Expressive naming; behaviour spec applies.
- **Evidence:** `.icon-button[aria-pressed="true"]` only changes container to `secondary-container` (`components.css:60-63`); no icon-pair switching. Reader manga night/text toggles use plain glyphs `☾`/`Aa` (`reader_manga.js:93-94`) with `aria-pressed`; reader novel HUD selected mode uses `primary-container` background on the same icon (`reader.css:381-384`).
- **Expected:** "in toggle buttons, use the outlined style of an icon for the unselected state, and the filled style for the selected state". Source: <https://m3.material.io/components/icon-buttons/overview>, <https://m3.material.io/components/icon-buttons/specs>.
- **Fix:** provide outlined/filled sprite pairs and swap the `<use href>` on `aria-pressed` in `components.js` (generic helper); apply to theme/account? (not toggles) and reader toggles (moon/sun already pairs for the theme icon-button in the app bar — reuse that pattern).

#### U4-22 — Search overlay a11y/detail defects
- **Status:** DEVIATION · **M3:** M3-CO19, M3-A14 · **Expressive relevance:** none.
- **Evidence:** (a) initial result selection sets `aria-selected="true"` on the first option but **`aria-activedescendant` is only set in `updateSelection()`** (`search.js:92-115`), so SRs aren't told which option is visually selected until the first ArrowDown; (b) listbox options are `<button role="option">` without `tabindex="-1"` (`search.js:68-78`) — button semantics leak into an option role and Tab order can enter options inside the popup; (c) **duplicate “Type to search the catalog.” text** rendered twice in the open overlay (static `#search-status` in `index.html:255-257` + `renderEmpty()` placeholder `search.js:55-62`) — visible in screenshot; (d) input has no explicit accessible name (placeholder only) though M3 allows the hinted text as the label; (e) `role="listbox"` container has `tabindex="-1"` and no `aria-labelledby`. Screenshot: [app-mobile-search-overlay.png](../../.nix-state/audit-components/shots/app-mobile-search-overlay.png).
- **Expected:** hinted search text is the accessibility label; listbox/option semantics with active-descendant management; no duplicate status announcements. Source: <https://m3.material.io/components/search/accessibility>.
- **Fix:** set `input.setAttribute("aria-activedescendant", options[0].id)` when results render; make options `<div role="option" tabindex="-1">` or set `tabindex="-1"` explicitly; render the empty-state hint in only one place; add `aria-label` to the input (or a visually-hidden label) and `aria-labelledby` on the listbox; keep the status live region single.

#### U4-23 — ARIA structure nits across shell components
- **Status:** DEVIATION · **M3:** M3-A05 · **Expressive relevance:** none.
- **Evidence:** `role="list"` containers (`nav-bottom-list`, `nav-rail-list`, `nav-drawer-list`, `index.html:174/191/213`) contain `<a>`/`<button>` children **without `role="listitem"`**; the library filter bar uses `role="search"` on a div containing chips + split button (`library.js:194`) — a search landmark without a search field (semantics misuse); account menu's "Match system" theme item has no `[data-menu-check]` checkmark, so the active theme indicator is missing for auto mode (`index.html:198-210`, `shell.js:renderThemeState`); `.nav-drawer__meta` footer is outside the labelled list ✓.
- **Expected:** accessible names/roles correct for navigation lists and search landmark; state exposed on controls. Source: <https://m3.material.io/foundations/overview/principles> / <https://developer.android.com/develop/ui/compose/accessibility>; ARIA Authoring Practices for list/listitem.
- **Fix:** drop `role="list"` (native `<nav>`+`<ul>` semantics) or add `role="listitem"` wrappers; remove `role="search"` from the filter toolbar (use `role="group"` + aria-label); add a check glyph for the auto theme item (and update `renderThemeState` to show it when no `data-theme` is set).

#### U4-24 — Reader HUDs re-implement toolbars/icon buttons with off-spec metrics
- **Status:** DEVIATION · **M3:** M3-CO20, M3-CO07, M3-A11 · **Expressive relevance:** floating vibrant toolbar (Expressive) is claimed by T5.2/T5.3.
- **Evidence:** manga HUD: `.manga-reader__bottombar` uses `toolbar toolbar--vibrant` classes but not `--docked/--floating`, is 720 px at desktop floating-pill ✓ but at compact is 374×56 with **radius 18 px**, its `.icon-button`s contain text glyphs `‹ › − + ⛶` (font 16 px) instead of 24 dp icons, measured bottom edge 9 px below the 844 px viewport; zoom buttons hidden on compact (`reader_manga.css:296-300`) leaving pinch-gesture-only zoom. Novel HUD: `.novel-hud` 52 px tall pill, `.novel-hud__button` 44×44 with 20 px icons, no tooltips (`reader.css:342-390`). Screenshots: [app-mobile-reader-pages.png](../../.nix-state/audit-components/shots/app-mobile-reader-pages.png), [app-mobile-reader-text.png](../../.nix-state/audit-components/shots/app-mobile-reader-text.png).
- **Expected:** toolbar height 64 dp, docked square corners vs floating pill, 40/48 dp icon buttons with 24 dp icons and tooltips; gesture-only interactions need a single-pointer/keyboard alternative. Source: <https://m3.material.io/components/toolbars/specs>, <https://m3.material.io/components/icon-buttons/specs>, <https://m3.material.io/components/loading-indicator/accessibility> (gesture alternative principle), <https://m3.material.io/components/carousel/accessibility> (single-pointer alternative).
- **Fix:** reuse the shared `.toolbar`/`.icon-button`/`md-icon` components in the HUDs (remove duplicated CSS), make compact HUD a true docked 64 px square bar, keep zoom buttons visible on compact (or offer a zoom menu) as a non-gesture alternative, add tooltips, fix HUD bottom offset so it sits above the shell bottom navigation.

### NIT

#### U4-25 — Badges: M3 badge component absent; "badges" are 20 px tag pills
- **Status:** MISSING · **M3:** M3-CO23.
- **Evidence:** no dot/count badge anywhere; `.work-card__badge` is a media-type tag 20 px tall, full radius, label-small (`layout.css:561-575`), `.badge` status pill 20 px (`shell.css:468-478`); no badge on nav/rail icons (`badgeOnNav: 0`).
- **Expected:** small badge 6 dp dot/3 dp radius; large badge 16 dp (one digit)/8 dp radius; 16×34 max; offsets 6×6/14×12; label-small; usage for counts/status only. Source: <https://m3.material.io/components/badges/specs>, web token `_md-comp-badge.scss`.
- **Fix:** add `.badge--dot`/`.badge--count` classes with those metrics and use count badges on nav destinations (e.g. unread/scan), rename the existing tag class to `tag`/`status-pill` to avoid conflating with M3 badges.

#### U4-26 — FAB / extended FAB / FAB menu absent
- **Status:** MISSING (not adopted; no disabled FAB risk) · **M3:** M3-CO05, M3-CO06.
- **Evidence:** DOM sweep `{".fab":false,".fab--extended":false,".extended-fab":false,"[class*=fab]":false}`; primary actions live in page headers/content ("Browse library" tonal button, "New collection"/"Create account"/"Scan All" buttons/split buttons). No FAB icons/contrast/elevation to check; "never disable FAB" is moot.
- **Expected:** FAB 56/96 (+80 medium Expressive), shape 16 dp large radius/elevation, ≥3:1 icon, hide (never disable) when unavailable; extended FAB 56/80/96, 16 dp padding/margin, title-medium (Expressive). Source: <https://m3.material.io/components/floating-action-button/overview>, <https://m3.material.io/components/extended-fab/overview>, <https://m3.material.io/components/floating-action-button/accessibility>.
- **Fix:** product decision: either adopt a single-context FAB (e.g. "Scan" in admin/libraries, "Continue reading" on Home) with 56/80 px sizing at compact/expanded and a FAB slot in the rail, or record "no FAB" in the design doc. If added, follow sizes/shape/elevation above.

#### U4-27 — Segmented buttons / connected button groups absent
- **Status:** MISSING (Expressive deprecates segmented buttons; successor connected group not adopted) · **M3:** M3-CO08.
- **Evidence:** no `.segmented-button`, `.button-group`, `.connected-button-group`; comparable controls are filter-chip sets (single-select in library/admin) — visually similar but not the M3 component.
- **Expected:** if used: 40 dp height, 1 dp outline ≥3:1, checkmark+color selection, Tab enters/arrows move; M3 Expressive: segmented buttons no longer recommended, use connected button groups (48×48 targets for XS/S, min width 48). Source: <https://m3.material.io/components/segmented-buttons/specs>, <https://m3.material.io/components/segmented-buttons/accessibility>, <https://m3.material.io/components/button-groups/overview>.
- **Fix:** no change required if filter chips are the intended pattern; if grouped actions need stronger affordance, implement connected button groups (shared 2 dp inner corners, 48 dp targets).

#### U4-28 — Loading indicator not adopted; loading states exposure
- **Status:** MISSING (Expressive component; not claimed) · **M3:** M3-CO27.
- **Evidence:** library loading uses `loadingSkeletonGrid()` (`views/ui.js:276-282`) with `aria-hidden="true"` and a `role="status" aria-live="polite"` text "Loading catalog…" (`library.js:222-226`); the exported `spinner()` helper (`views/ui.js:232-264`) is **unused**. No progressbar role/purpose label for initial loads; no pull-to-refresh gesture therefore no gesture alternative needed.
- **Expected (Expressive):** loading indicator uses `progressbar` role with purpose label, active ≥3:1; shape morph must honor reduced motion; non-gesture alternative to pull-to-refresh. Source: <https://m3.material.io/components/loading-indicator/overview>, <https://m3.material.io/components/loading-indicator/accessibility>.
- **Fix:** add `role="progressbar"` + `aria-label="Loading library"` to the loading container (or reuse `spinner()`); keep the live-region status text; ensure reduced-motion freeze (already global).

---

## 4. M3-CO checklist coverage

| Item | Subject | Status | Finding(s) |
|:--|:--|:--|:--|
| M3-CO01 | Button emphasis/variants | **PASS/NOTE** (4 variants used correctly; elevated absent) | U4-13 |
| M3-CO02 | Button height 40 / padding 16 / icons 20 / XS–XL targets | **DEVIATION** (padding 24, icons 24, no sizes, 40 px targets) | U4-13, U4-02 |
| M3-CO03 | Button shapes/corner table/pressed morph | **PASS (round `full`)**; square/morph not adopted | — |
| M3-CO04 | Split button metrics/targets/state | **DEVIATION** (inner corners L/XL; 48 dp targets) | U4-14, U4-02 |
| M3-CO05 | FAB sizes/contrast/never-disable | **MISSING (not adopted)** | U4-26 |
| M3-CO06 | Extended FAB sizes/type | **MISSING (not adopted)** | U4-26 |
| M3-CO07 | Icon button 40 dp/24 icon/48 target/tooltip/toggle | **DEVIATION** (targets, tooltips, toggle cue) | U4-01, U4-02, U4-21 |
| M3-CO08 | Segmented buttons / connected groups | **MISSING (not needed/not adopted)** | U4-27 |
| M3-CO09 | Cards 12 dp/16 padding/flat | **DEVIATION** (padding 8, gaps, title role) | U4-15 |
| M3-CO10 | Chips 32 dp/8 r/48 target/8 gap | **DEVIATION** (34 px, 16 px check, targets) | U4-16, U4-02 |
| M3-CO11 | Dialogs 280–560/28/2 actions/scrim/focus | **DEVIATION (minor)** (scrim .40, extra close action, no min-width guard; core focus/width/radius pass) | U4-18 |
| M3-CO12 | Bottom sheet 28/640/56 margins/handle 48 | **DEVIATION** | U4-11 |
| M3-CO13 | Side sheet variants/16 r/max 400/close/dialog | **PASS core / MINOR DEV** (docked width, inset; unused) | U4-11 |
| M3-CO14 | Menus 112–280/48 item/12 padding/keyboard | **DEVIATION** (width max, item 36) | U4-03 |
| M3-CO15 | Nav bar 3–5 dest/80/64×32/labels/filled+bold | **DEVIATION** (2 destinations + actions; cue) | U4-04 |
| M3-CO16 | Nav rail 3–7/80/56×32 indicator/medium→XL | **DEVIATION** (indicator shape/size) | U4-05 |
| M3-CO17 | Drawer 360/336 indicator/variants/dividers | **DEVIATION** (240 px; neither variant) | U4-06 |
| M3-CO18 | App bars 64/112/scrolled elevation | **DEVIATION** (72 px ≥600, no scroll elevation) | U4-19 |
| M3-CO19 | Search 56/360–720/24→12/full-screen view | **DEVIATION** (48 px, 560 cap, not full-screen) | U4-08, U4-22 |
| M3-CO20 | Toolbars 64/16 outside padding/role/docked square | **DEVIATION** (floating 56, padding 8, reader rounding) | U4-12, U4-24 |
| M3-CO21 | Progress 4/stop 4/inset/color/circular 48 | **DEVIATION (minor)** (track color, no 4 dp edge inset; geometry/stop/ARIA pass) | U4-17 |
| M3-CO22 | Snackbar inverse/4/shape/auto-dismiss rules | **DEVIATION** (actionable auto-dismiss, radius 16) | U4-07 |
| M3-CO23 | Badges 6/16 metrics | **MISSING** | U4-25 |
| M3-CO24 | Lists 56/72/88/16 padding/divider 16/two cues | **DEVIATION** (padding, selected radii, color-only) | U4-10, U4-20 |
| M3-CO25 | Tooltips 24 dp/8 padding/4 gap/role/hover+focus | **MISSING** | U4-01 |
| M3-CO26 | Dividers 1 dp/full or 16 inset | **PASS** (1 px all; 8 px menu inset noted under U4-20) | — |
| M3-CO27 | Loading indicator progressbar role/label/3:1 | **MISSING (not adopted)** | U4-28 |

---

## 5. PASS list (audited & compliant)

**Fully passing items** (measured, both themes where relevant):

1. **Buttons — colour/emphasis semantics:** filled = primary/on-primary, tonal = secondary-container/on-secondary-container, outlined = 1 px outline (border contrast 5.14:1 dark, 3.8:1 light), text = primary; no neutral text button anywhere; disabled-content opacity token present. `components.css:38-48`.
2. **Button default geometry:** height 40 px, label-large 14/20 w500, full radius. Measured app + gallery.
3. **Split button — interaction contract:** gap 2 px (measured all sizes), menu opens 4 px below, `aria-expanded` sync, two separately focusable halves, trailing "…options" label, chevron 180° rotation, label swap on menu select, Popover anchor + viewport fallback. `components.js:397-449`; `gallery-split-l-open.png`.
4. **Menus — keyboard/ARIA/motion:** `role=menu`/`menuitem`, `aria-haspopup`, `aria-expanded`, disabled items skipped, first item focused on open, Arrow/j/k/Home/End, Enter selects, Escape closes and restores trigger focus, light dismiss, `allow-discrete` enter/exit, reduced-motion freeze. Measured (menuKeyboard capture).
5. **Dialogs — focus management & semantics:** native `<dialog>` + `showModal`, 28 px, ≤560 px, 24 px padding, `aria-labelledby`, first-focus, Tab cycle contained, Escape closes, focus restored to invoker, body scrolls, two footer actions with confirming rightmost and dismiss never disabled. Measured.
6. **Cards — structure:** whole-card link with accessible name, no nested actions, flat/no-shadow Expressive treatment, coplanar grid, 12 px radius, 2:3 covers, progress-with-stop inside the card. Measured.
7. **Chips — state & contrast:** 8 px radius, 8 px gap, checkmark + tonal fill (two cues), label contrast 9.56:1 (dark) / 7.79:1 (light), focus ring visible, `aria-pressed` managed single/multi groups. Measured.
8. **Progress — geometry/ARIA/motion:** 4 px linear track + 4 px stop dot (determinate), stop hidden when indeterminate, wavy 14 px with stop, circular 48 px/4 px stroke, `role=progressbar` + label + min/max/now everywhere, indeterminate omits `aria-valuenow`, `aria-valuetext` support, reduced-motion animation freeze (getAnimations()=0). Measured.
9. **Snackbar — live-region/focus/timing basics:** inverse-surface/on-surface/inverse-primary roles, 48 px min height, one at a time, queued, `aria-live=polite aria-atomic=true`, no focus movement while shown, default 4 s (within 4–10 s), Escape dismiss, action contrast 4.97:1. Measured.
10. **Toolbar roles/colours:** `role=toolbar` + label, docked 64 px full-width, floating full-pill with elevation 3, vibrant primary-container/on-primary-container pairing. Measured.
11. **Navigation rail presence/limits:** exists 600–1199 px, 80 px wide, 6 destinations (3–7), labels always visible, collapsed rail never hidden, supports current-page state. Measured.
12. **Bottom navigation presence:** compact-only fixed bottom bar, 64×32 full indicator, labels always visible (12/16 label-medium), safe-area padding, 65 px app bar above. Measured.
13. **Drawer presence/labelling:** ≥1200 px drawer with labelled destinations + brand + account footer; no mini-screen trap (compact/medium use bar/rail). Measured.
14. **App bar compact:** 64/65 px small app bar, sticky, `role=banner`, search trigger + theme + account actions fit at 390 px with no overflow. Measured.
15. **Search — keyboard & roles:** `dialog` + hidden heading label, `listbox`/`option` roles, `aria-selected`, ↑/↓/j/k/Home/End/Enter/Esc, `aria-controls`/`aria-describedby`, debounce + abort + position `[i/N]`, status live region, results list keyboard-operable; focused input retained. Measured.
16. **Cards/chips/menus/nav contrast:** 120 text pairs per theme → **0 failures** in dark and light on gallery; app light/dark spot checks 0 failures. Measured (probe-contrast).
17. **Focus indicator:** `2px solid var(--md-sys-color-primary)` + 2 px offset on all interactive elements, visible and ≥3:1 against surfaces; overlays keep native focus containment. Measured + `gallery-focus-ring.png`.
18. **Reduced motion:** all component animations/transitions freeze under `prefers-reduced-motion` (wavy/linear/circular/snackbar/dialog/sheet/tooltips) and durations collapse via tokens. Measured.
19. **No horizontal overflow:** 390 px and 1440 px, every route tested (home/library/settings/series/readers/search/admin) → `scrollWidth == clientWidth`, no overflowing components. Measured.
20. **Divider thickness:** all dividers/hr 1 px (full-width and inset variants), no contrast dependency; not used as sole grouping cue. Source-inspected + DOM.
21. **ARIA basics across overlays:** 10+ menus `role=menu`/`menuitem` with `aria-disabled`, all determinate progressbars have `aria-valuenow` + range, snackbar host `aria-live`, dialogs all have resolvable `aria-labelledby`, filter chips have `aria-pressed` (verified by U4 probes and existing `web/tests/components-audit.mjs`).
22. **`<dialog>`/popover platform primitives:** modal focus containment, Escape, light-dismiss and `::backdrop` work natively; reduced-motion-safe exit transitions. Measured.

---

## 6. Not-adopted / missing components (summary)

| Component | M3 items | Status | App impact | Disposition |
|:--|:--|:--|:--|:--|
| Tooltips | CO25/A06 (and CO07 web tooltip) | **MISSING** | Icon-only controls have no visual label | Must fix (U4-01) |
| FAB / Extended FAB / FAB menu | CO05, CO06 | **MISSING** | Primary actions inline instead of floating action | Product decision (U4-26) |
| Segmented buttons / connected button groups | CO08 | **MISSING** | Filter chips cover the use case | No action unless grouped actions needed (U4-27) |
| Badges (dot/count) | CO23 | **MISSING** | ".badge"/".work-card__badge" are tag pills; no count badges on nav/icons | Add badge variants (U4-25) |
| Loading indicator | CO27 | **MISSING / not claimed** | Skeleton grid + status text; no progressbar semantics | Add progressbar role/label (U4-28) |
| Expanded / modal navigation rail; modal drawer | CO17, CO16 | **MISSING** | Large windows use a 240 px drawer; medium uses collapsed rail; no modal drawer at compact (bottom bar is used — legitimate M3 pattern) | Policy decision (U4-06) |
| M3 tabs component | (not in M3-CO list) | **MISSING/replaced** | Admin uses chips wired as fake tabs | Fix semantics (U4-09) |
| Assist/input/suggestion chips | CO10 variants | **MISSING** | Only filter chips used | No action unless product needs input chips |
| Floating/docked toolbars in shipped app | CO20 | **GALLERY ONLY** | Reader HUDs re-implement them off-spec | Wire shared toolbar or accept documented custom HUD (U4-24) |
| Bottom/side sheets in shipped app | CO12, CO13 | **GALLERY ONLY** | App uses plain dialogs (account switcher, admin forms); TOC/settings dialogs instead of sheets | Wire sheets to TOC/settings or drop claims (U4-11) |

---

## 7. Measurement appendix (selected raw numbers)

### 7.1 Button / icon-button / chip / menu / split metrics (measured, dark, desktop unless stated)

| Element | Height | Padding | Radius | Other | Status |
|:--|--:|:--|:--|:--|:--|
| `.button` (filled/tonal/outlined) | 40 px | 8/24 | full | label-large 14/20 w500; icon 24 px; outlined+icon = 42 px | DEV (U4-13) |
| `.button--text` | 40 px | 8/12 | full | — | PASS |
| `.icon-button` | 40 px (44 coarse) | 0 | full | icon 24 px; target 40/44 | DEV (U4-02) |
| `.filter-chip` | 34 px (44 coarse) | 6/14 | 8 px | check 16 px; gap 8; label contrast 9.56 | DEV (U4-16) |
| `.menu-item` | 36 px (44 coarse) | 6/12 | 8 px | font label-large 14/20; gaps 4 px | DEV (U4-03) |
| `.rounded-menu` | content | 6 px | 16 px | width 220–320 px | DEV (U4-03) |
| `.split-button` XS | 32 px | 0/12 | inner 4 px | trigger 32×32 | DEV targets |
| `.split-button` S | 40 px | 0/16 | inner 4 px | trigger 40×40 | DEV targets |
| `.split-button` M | 48 px | 0/20 | inner 4 px | trigger 48×48 | PASS |
| `.split-button` L | 56 px | 0/24 | inner 4 px (spec 8) | trigger 56×56 | DEV (U4-14) |
| `.split-button` XL | 64 px | 0/28 | inner 4 px (spec 12) | trigger 64×64 | DEV (U4-14) |
| `.snackbar` | 48 px | 10/12/10/16 | 16 px (spec 4) | inverse-surface | DEV (U4-07) |
| `.snackbar__action` | 40 px (44 coarse) | 8/12 | full | inverse-primary 4.97:1 | DEV target |

### 7.2 Navigation breakpoint matrix (measured)

| Viewport | Window class (`data-window-size`) | Navigation surface | Metrics | M3 expectation | Verdict |
|:--|:--|:--|:--|:--|:--|
| 390×844 | compact | fixed bottom bar | 81 px tall; 4 slots = **2 destinations + 2 actions**; indicator 64×32 full; labels 12/16 | nav bar 3–5 destinations, 64×32 indicator, 80 dp | **DEV** (U4-04) |
| 700×900 | medium | collapsed rail | 80 px wide; 6 destinations; items 73.6×64; indicator = whole item r16 | 80 dp rail, 56×32 indicator, 3–7 destinations | **DEV** (U4-05) |
| 900×900 | expanded | collapsed rail | same | same | **DEV** (U4-05) |
| 1200×900 | large | drawer | 240 px wide; 6 items 223×48 r-full | 360 dp drawer/336×56 or expanded rail | **DEV** (U4-06) |
| 1440×900 | large | drawer | same | same | **DEV** (U4-06) |

### 7.3 App bar / search / sheet metrics

| Surface | Measured | Spec expectation | Status |
|:--|:--|:--|:--|
| App bar (compact) | 65 px (64+1 border), sticky, `banner`, no shadow | small 64 dp, scrolled level 2 | NOTE/DEV (U4-19) |
| App bar (≥600) | **72 px** | 64 dp (small) / flexible hug | DEV (U4-19) |
| App bar scrolled | shadow `none` before & after 500 px scroll | level 2 elev. scrolled | DEV (U4-19) |
| Search pill | 640×48 (desktop) / 48 circle (compact); radius full; surface-container-high; icon 20 | search bar 56 dp; icon 24 | DEV (U4-08) |
| Search overlay compact | 342×268.8 at x24,y287.6 (`fullScreen:false`), scrim 0.4 | full-screen view; input 56 | DEV (U4-08) |
| Search overlay desktop | 560×269 (CSS says 720; specificity override) | 720 max width | DEV (U4-08) |
| Dialog | 560×209 (gallery), 342 wide at 390; radius 28; padding 24; scrim 0.4; actions 2 (+header close in gallery) | 280–560; 28; scrim 0.32; ≤2 actions | MINOR DEV (U4-18) |
| Bottom sheet (390) | 390×284, top radius 28, handle 32×4, no margin | full width ≤640; handle 48 target; 28 | PASS geometry / DEV handle (U4-11) |
| Bottom sheet (700) | **700 wide, 0 margins** | max 640 + 56 margins | DEV (U4-11) |
| Side sheet (1440) | 360 wide flush right, r16 start corners, close button | modal: ≤400, 16 r, close ✓; docked 256 | NOTE/DEV (U4-11) |

### 7.4 Toolbar / progress / reader HUD metrics

| Element | Measured | Spec | Status |
|:--|:--|:--|:--|
| Docked toolbar | 64 px, padding 8 px, radius 0, role toolbar | 64 dp, ≥16 dp outside padding, square | DEV padding (U4-12) |
| Floating toolbar | 56 px, padding 6/10, full pill, elevation-3 | 64 dp | DEV height (U4-12) |
| Vibrant toolbar | bg `primary-container` #4f378b, color `on-primary-container` | vibrant role pairs | PASS |
| Linear progress | track 4 px, active 4 px, stop 4×4, stop inset 0 | 4 px, 4 dp inset, stop 4 dp | DEV inset (U4-17) |
| Wavy progress | 14 px tall, stroke 3 px, stop 4 px | variable height allowed; stop 4 | PASS |
| Circular progress | 48 px, stroke 4 px | 24–240 allowed; active primary | PASS |
| Reader manga HUD (compact) | bar 374×56 r18, 9 px below viewport bottom; icon buttons 44×44 (40 desktop), glyph text icons | docked 64 square or floating pill; 24 dp icons | DEV (U4-12/U4-24) |
| Reader novel HUD | pill 284×52, buttons 44×44, icons 20 px | toolbar 64; icon button 40/48 | DEV (U4-24) |

### 7.5 Contrast survey (gallery, WCAG ratio)

| Pair | Dark | Light | Requirement | Verdict |
|:--|--:|--:|:--|:--|
| Filled button label / container | 7.71 | 6.44 | ≥4.5 | PASS |
| Tonal button label | 7.19 | 13.24 | ≥4.5 | PASS |
| Outlined/text button label | 9.56 | 5.37 | ≥4.5 | PASS |
| Outlined button border | 5.14 | 3.80 | ≥3.0 UI | PASS |
| Chip label (unselected) | 9.56 | 7.79 | ≥4.5 | PASS |
| Chip border (outline-variant) | 1.74 | 1.42 | decorative (Expressive update) | NOTE |
| Menu item on menu surface | 11.08 | 13.41 | ≥4.5 | PASS |
| Snackbar message / inverse-surface | 10.17 | — | ≥4.5 | PASS |
| Snackbar action / inverse-surface | 4.97 | — | ≥4.5 | PASS |
| All text nodes (120/theme) | 0 fails | 0 fails | — | PASS |

### 7.6 Focus / targets / misc

| Probe | Result | Verdict |
|:--|:--|:--|
| Focus ring on button/chip | `rgb(208,188,255) solid 2px`, offset 2 px, `:focus-visible` true | PASS |
| Small targets (<48 px) count at 390 coarse (gallery) | 12+ listed incl. chips 44, icon buttons 44, split 32/40 | DEV (U4-02) |
| `role=tooltip` count (app + gallery) | 0 | MISSING (U4-01) |
| `title` on icon buttons | 1/3 app, 0/15 gallery | MISSING (U4-01) |
| FAB selectors | none | MISSING (U4-26) |
| Segmented/connected selectors | none | MISSING (U4-27) |
| Nav badge count | 0 | MISSING (U4-25) |
| Reduced motion: animations on frozen indicators | 0 | PASS |
| Horizontal overflow (390/1440, all routes) | none | PASS |
| Toolbar role | `role="toolbar"` on docked/floating/reader bars | PASS |
| Dialog focus trap/Esc/restore | works (native dialog + focus restore in components.js) | PASS |
| Menu first-item focus / keyboard / Escape restore | works | PASS |

---

## 8. Screenshot evidence index (scratch, gitignored)

All captures are in `.nix-state/audit-components/shots/` and regenerable with the scripts in §9 (Chromium 154 headless, dpr=1). `docs/ui-audit/screenshots/` (U0) was empty during this audit.

| File | What it shows |
|:--|:--|
| [gallery-1440-top.png](../../.nix-state/audit-components/shots/gallery-1440-top.png) | component gallery hero + tollbars section (dark) |
| [gallery-split-l-open.png](../../.nix-state/audit-components/shots/gallery-split-l-open.png) | split button L with menu open (4 px offset, first-item focus) |
| [gallery-menu-open.png](../../.nix-state/audit-components/shots/gallery-menu-open.png) | rounded vertical menu open over chips (36 px items, 220 px width) |
| [gallery-dialog.png](../../.nix-state/audit-components/shots/gallery-dialog.png) | modal dialog (560 px, 28 r, scrim) |
| [gallery-sheet-mobile.png](../../.nix-state/audit-components/shots/gallery-sheet-mobile.png) | bottom sheet 390 px, handle 32×4, 28 r |
| [gallery-sheet-700.png](../../.nix-state/audit-components/shots/gallery-sheet-700.png) | bottom sheet full-window at 700 px (no 640 max/56 margins) |
| [gallery-sheet-desktop.png](../../.nix-state/audit-components/shots/gallery-sheet-desktop.png) | adaptive side sheet 360 px flush right |
| [gallery-snackbar.png](../../.nix-state/audit-components/shots/gallery-snackbar.png) | snackbar inverse-surface, 16 px radius |
| [gallery-390-top.png](../../.nix-state/audit-components/shots/gallery-390-top.png) / [gallery-390-chips.png](../../.nix-state/audit-components/shots/gallery-390-chips.png) | compact component gallery; chips 44 px coarse |
| [gallery-focus-ring.png](../../.nix-state/audit-components/shots/gallery-focus-ring.png) | 2 px primary focus ring |
| [app-1440-home.png](../../.nix-state/audit-components/shots/app-1440-home.png) / [app-1440-home-auditor.png](../../.nix-state/audit-components/shots/app-1440-home-auditor.png) | home, buttons with icons, drawer nav |
| [app-1440-library.png](../../.nix-state/audit-components/shots/app-1440-library.png) | library grid, cards, chips, split sort, 240 px drawer, 72 px app bar |
| [app-mobile-library.png](../../.nix-state/audit-components/shots/app-mobile-library.png) | compact bottom nav (2 destinations + 2 actions) |
| [app-mobile-library-scrolled.png](../../.nix-state/audit-components/shots/app-mobile-library-scrolled.png) | scrolled app bar with no elevation change |
| [app-library-sort-menu.png](../../.nix-state/audit-components/shots/app-library-sort-menu.png) | in-app sort menu (36 px items, 220 px) |
| [app-mobile-search-overlay.png](../../.nix-state/audit-components/shots/app-mobile-search-overlay.png) / [app-mobile-search-results.png](../../.nix-state/audit-components/shots/app-mobile-search-results.png) | compact search overlay not full-screen; duplicate hint text |
| [app-desktop-search-overlay.png](../../.nix-state/audit-components/shots/app-desktop-search-overlay.png) | search view capped at 560 px |
| [app-account-menu.png](../../.nix-state/audit-components/shots/app-account-menu.png) | account rounded menu 9 items × 36 px |
| [app-settings.png](../../.nix-state/audit-components/shots/app-settings.png) | settings cards, preset cards, selects |
| [app-admin-libraries.png](../../.nix-state/audit-components/shots/app-admin-libraries.png) | admin chips-as-tabs, scanner split button, data table |
| [app-admin-create-dialog.png](../../.nix-state/audit-components/shots/app-admin-create-dialog.png) | 560 px form dialog with labelled fields |
| [app-series.png](../../.nix-state/audit-components/shots/app-series.png) / [app-series-auditor.png](../../.nix-state/audit-components/shots/app-series-auditor.png) | series hero, split L, chapter list color-only selection |
| [app-reader-pages.png](../../.nix-state/audit-components/shots/app-reader-pages.png) / [app-mobile-reader-pages.png](../../.nix-state/audit-components/shots/app-mobile-reader-pages.png) | manga reader HUD pill / compact rounded docked bar |
| [app-mobile-reader-text.png](../../.nix-state/audit-components/shots/app-mobile-reader-text.png) | novel reader custom 52 px HUD |
| [app-mobile-library-light.png](../../.nix-state/audit-components/shots/app-mobile-library-light.png) | light theme components (contrast PASS) |

---

## 9. Method, environment, and reproducibility

- **Environment:** Linux, headless Chromium `154.0.8037.97` from the devShell (`nix develop -c node …`, `CHROME_BIN` set), CDP over Node 24 global WebSocket, DPR 1, no network beyond `127.0.0.1:8899`.
- **Demo:** running server `.nix-state/ui-audit/state.json` (port 8899); gallery is public; authenticated app captures used the `auditor` account (per lead's session-revocation rule) and one pre-`auditor` admin session for the admin console (admin-only route) — **no mutations, no server restart/seed**.
- **Scripts (scratch):** `.nix-state/audit-components/{lib.mjs,probe-gallery.mjs,probe-gallery2.mjs,probe-contrast.mjs,probe-app.mjs,probe-app2.mjs}`; raw JSON in `data/{gallery,gallery2,app,app2,contrast}.json`. Rerun (from repo root):

  ```bash
  export XDG_CACHE_HOME="$PWD/.nix-cache" XDG_STATE_HOME="$PWD/.nix-state"
  nix develop -c node .nix-state/audit-components/probe-gallery.mjs
  nix develop -c node .nix-state/audit-components/probe-gallery2.mjs
  nix develop -c node .nix-state/audit-components/probe-contrast.mjs
  nix develop -c node .nix-state/audit-components/probe-app2.mjs   # needs auditor creds in env
  ```

- **Viewports / emulation:** 390×844 (mobile/coarse), 700×900, 900×900, 1200×900, 1440×900; `prefers-reduced-motion` and `prefers-color-scheme`/`data-theme` toggled via CDP.
- **Source evidence:** line numbers are `HEAD 95a0dc8`; CSS in `web/css/*.css`, JS in `web/js/*`, markup in `web/index.html` / `web/gallery.html`.
- **Spec values** cross-checked against U1 `m3-checklist.md` items (each carries its official URL) and, where numeric, the official web token set (`material-components/material-web` v0.192, Platform: Web).

---

## 10. Limitations / uncertainties

1. **M3 Expressive numeric specs are partly image-only.** U1 could not machine-read the measurement diagrams for button/split-button *heights*, vertical-menu padding/radius, and flexible nav/app-bar heights. This audit therefore anchors deviations to *machine-readable* normative text (button padding 16, icon 20, split inner radii 4/4/4/8/12, gap 2, menu 112–280/48 dp, toolbar 64/16, sheets 640/56, search 56/720, snackbar extra-small, badges 6/16, lists 16 dp, etc.) and treats unverifiable Expressive-only values (e.g. vertical-menu 16 px radius, split XS–XL heights) as **PASS-by-claim / not asserted**. If the lead wants diagram-derived numbers, those need a separate image-reading pass.
2. **Bottom/side sheet and toolbar components are gallery-only.** Their metrics were measured in `gallery.html`; the shipped app does not currently mount `dialog.sheet`, and reader HUDs re-implement toolbars. Severity reflects library quality (component will be used later) plus the reader deviations where equivalent patterns are shipped.
3. **Reader manga HUD visibility:** HUD auto-hides, so the measured 9 px below-viewport bottom offset is a geometry fact but its user-visible impact should be confirmed with a visible HUD capture (niri/U0) — flagged as uncertainty in U4-12/U4-24.
4. **Admin console captured once with an admin session** (before the `auditor` account existed); admin routes are RBAC-blocked to `auditor`, so re-verification of admin-only dialogs/tabs wasn't repeated. No data mutated.
5. **`docs/ui-audit/screenshots/` was empty**; all screenshots in this report are scratch captures (paths §8). Cross-check with U0 niri captures when available; niri window scale is 1.25 so U0 shots are not dpx=1 measurement shots.
6. **200% text scaling / 2× label tests (M3-A08)** were not run here — owned by U6; chips/menus/nav labels use `overflow:hidden`+ellipsis and may clip at 2× (flag for U6).
7. **Virtual grid** mounts only the visible window; card/target counts were taken on the mounted slice (13 works seeded; ~13 cards mounted at 1440), not the full hypothetical catalog.
8. **Overlaps with sibling audits:** color/tokens (U2), typography/shape/elevation/state-layer percentages (U3), breakpoints/adaptive layout and navigation IA at a deeper level (U5), motion/a11y deep tests (U6). Cross-cutting items were included only where component conformance required; their verdicts here should agree with, not replace, U2/U3/U5/U6.
9. **Tabs** is not an M3-CO item in the U1 checklist; the admin tab widget was assessed against the M3 tabs pattern/ARIA because `role=tab` is used in the app.
10. **Session etiquette:** authenticated probing used a single login per run; the server revokes prior sessions on login, so concurrent live-app captures (UI harness) can invalidate each other. The admin console measurements may be stale after any future server restart/seed.

---

*Prepared by `audit-components` for lead/U4. Read-only on app source; the only written deliverable is this file (plus gitignored scratch under `.nix-state/audit-components/`). No `git add`/`commit` was performed.*
