# U6 — Motion & Accessibility audit (M3 / M3 Expressive, WCAG-informed)

**Auditor:** `audit-motion-a11y` (task U6 / shared task `task-28`)
**Repo:** `/home/rplakama/Projects/lustheca` @ HEAD `95a0dc8` (all T-tasks committed)
**Checklist:** [`docs/ui-audit/m3-checklist.md`](./m3-checklist.md) — M3-MO01…13 (motion), M3-A01…15 (accessibility), plus M3-E08/E05, M3-CO19/22/25/27, M3-L05/L11 cross-references
**Deliverable scope:** this file only; app source read-only (no source edits, no git add/commit)

---

## 0. Method, environment & evidence

| Item | Value |
|---|---|
| Browser | headless Chromium **154.0.8037.97** (devShell `CHROME_BIN`), driven over CDP |
| Live app | demo server `http://127.0.0.1:8899` (`.nix-state/ui-audit/state.json`), catalog 13 works / 4 series / 4 collections |
| Account | dedicated **`auditor-motion` / `luthesca-audit`** (role `user`, grants to all libraries). **No admin login was used** (would revoke the capture owner's session) |
| Viewports | desktop 1440×900; compact 390×844 (mobile + touch emulation, `pointer:coarse`, `hover:none`); 200 % zoom emulated as 195×422 and 720×450 CSS viewport (browser-zoom equivalence, checklist §12.2) |
| Themes | resting **light** (headless `prefers-color-scheme: light` default) and **dark** (`data-theme="dark"`; static token recomputation for both) |
| Motion probes | computed `transition-*`/`animation-*` via `getComputedStyle`, `document.getAnimations({subtree:true})` immediately after interactions, `Emulation.setEmulatedMedia` `prefers-reduced-motion:reduce`, CSSOM inventory, source review of `web/css/*.css`, `web/js/*.js`, `crates/luthesca-theme/src/anim.rs`, `crates/luthesca-wasm/src/theme.rs` |
| A11y probes | DOM geometry/rect sweep of every interactive element (all routes × desktop/mobile), CDP `Accessibility.getFullAXTree` (home, open menu, open dialog), keyboard traces (`Input.dispatchKeyEvent`), `:focus-visible` computed styles, 60-element text-contrast sweeps per theme, border/focus non-text contrast, 200 % zoom overflow/clip detection |
| Evidence files (scratch, gitignored) | `.nix-state/audit-motion-a11y/motion.json`, `a11y.json`, `a11y2.json`, `a11y3.json` / `a11y4.json`, `shots/*.png` |
| U0 captures used | `docs/ui-audit/screenshots/desktop-light-{home,library,series,reader-text,reader-pages,collections,admin,settings,search,account-menu,dialog,login}.png`, `desktop-dark-{library,series-adaptive}.png` |

**Adopted spec level:** the app claims *M3 Expressive* tokens/components (`InitialIMPL.md` §B.1.2–B.1.4; `web/css/*.css` headers). Hence Expresssive motion items (M3-MO01/MO02/MO03) are treated as applicable MUSTs with the published web conversion fallback (Table MO-1); baseline M3 items are audited as well. M3 Expressive adoption tiers per checklist §11-D.

**Limitations / uncertainties** (repeated in §7):
1. `/admin` is RBAC-guarded for role `user`; per the lead's instruction the admin console was **not** live-probed (a full admin login would invalidate the niri-capture session). Admin findings are source-verified (`web/js/views/admin.js`, `web/css/surfaces.css`) and cross-checked against `desktop-light-admin.png`; they are marked *static*.
2. `aria-modal`/focus-trap tests use headless Chromium; one transient `document.body` stop was observed when tabbing past the last native-dialog control (headless/browser-chrome focus artifact, not reproducible as an app bug from source). Native `<dialog>` focus containment is otherwise verified.
3. Touch-target measurement is `getBoundingClientRect()` of the interactive element (M3 permits targets extending beyond visual bounds; none of the failing controls use a pseudo-element hit-area expansion — checked CSS).
4. 200 % text scaling: the type scale is authored in **px**, so user *font-size* preference does not scale text; browser zoom (halves the CSS viewport) was used as the web-equivalent test, per checklist §11-B.
5. Screen-reader announcements were inferred from the AX tree/live-region roles, not with a real AT (no screen reader in the environment).
6. Motion durations are short (≤260 ms) so `getAnimations()` reliably captured enter transitions; exit animations were verified by absence of keyframes + post-close state, not frame-by-frame video.

---

## 1. Executive summary

**Counts (all findings below):** **BLOCKER 1 · MAJOR 9 · MINOR 16 · NIT 7** (33 findings), plus **PASS coverage: 22 audited-and-compliant areas** (§6).

Top issues, in order of user impact:

1. **U6-01 (BLOCKER) — fixed-page reader HUD is completely inoperable by pointer *and* keyboard activation.** `web/js/reader_manga.js:451-453` checks `target.closest("[data-mode]")` **before** the `[data-action]` switch; the reader root template itself carries `data-mode="single"` (`reader_manga.js:82`), so every click inside the reader is swallowed by the mode branch. Live-verified: next/night/zoom/menu/mode/back clicks do nothing; `Enter` on the focused ⋯ menu button does not open the menu. Page turns survive only through document-level key shortcuts and tap-zone `pointerup`.
2. **U6-02 (MAJOR) — touch targets below M3 48×48:** every route has failing targets; e.g. `/reader/{pages}` 14 of 20 compact targets and 16 of 24 desktop targets are <48 px on at least one axis (icon buttons 44, split buttons 36/40, chips 34, account pill 42, menu items 36/44, scrubber 20 px tall); desktop equivalents 40×40. Tokens themselves declare 44/36 px (`tokens.css:392-394`).
3. **U6-03 (MAJOR) — no navigation landmark at large/extra-large widths:** the visible primary navigation is `<aside id="nav-drawer">` (`index.html:68`) with no `nav` role; AX tree at 1440 px contains **0 navigation roles** (only drawer `complementary`). Compact/medium are fine.
4. **U6-04 (MAJOR) — search field has no visible focus indicator:** `surfaces.css:43-45` `.search-dialog__input:focus-visible { outline: none }` overrides the global 2 px ring; live computed outline while focused = `none`. This is the one control in the DOM without a focus ring (M3-E08 / WCAG 2.4.7).
5. **U6-05 (MAJOR) — 200 % zoom breaks the compact shell:** at 195×422 CSS px the document is 215 px wide (horizontal overflow) and the bottom-nav labels “Library”/“Account” clip (`scrollWidth 45/48 > clientWidth 39`).
6. **U6-06 (MAJOR) — hidden manga HUD remains focusable/AT-exposed:** `reader_manga.css:273-277` hides the HUD with `opacity:0; pointer-events:none` only; 11 controls stay in the tab order (`focusWorksWhileHidden: true`, opacity 0) — invisible focus targets.
7. **U6-07 (MAJOR) — actionable snackbars auto-dismiss:** actionable snackbar present at 60 ms, gone at 4.3 s (default duration 4000 ms set in `shell.js:599-606` / `components.js:569`); M3 requires actionable snackbars to not auto-dismiss (M3-A07 / M3-CO22).
8. **U6-08 (MAJOR, motion) — no M3 Expressive physics-spring motion and no Table MO-1 fallback curves:** the app ships a custom legacy-style vocabulary `quick 120 ms / standard 160 ms / emphasized 240 ms` with only 2 of the 6 official easing curves (`0.2,0,0,1` and `0.05,0.7,0.1,1`); none of the 12 published spring→curve rows is used (M3-MO01/02/03/04/05/06).
9. **U6-09 (MAJOR) — reduced-motion gaps in JS physics/scroll:** manga pan/fling camera physics (`reader_manga.js:51-70,300-306, onPointerUp` → `fling()`) and virtual-grid keyboard focus scrolling (`virtual-grid.js:199-206`, `behavior:"smooth"` + 240 ms focus timer) ignore `prefers-reduced-motion` (M3-MO08/M3-A09).
10. **U6-10 (MAJOR) — dialog focus restoration fails for the account-switch dialog:** after Esc *or* “Cancel”, `document.activeElement` is `<body>` (invoker was a menu item inside a now-closed popover; the native `<dialog>` restore target is hidden and `components.js` only restores for `data-dialog-open` triggers). First focus inside the dialog is correct.

Motion headline: the **reduced-motion CSS matrix is complete** (every declared transition/animation is neutralised; see §2.4) and **no overlong/jank-prone durations** exist (max non-loop transition 260 ms), but the motion **language is not M3 Expressive** and has no route/panel transitions (instant jump cuts). PaletteMotion's WASM spring-free crossfade engine exists but its animated path is effectively dead in production (U6-13).

A11y headline: **text contrast, focus rings, menus, dialogs, search keyboard flow, novel-reader semantics and progress/snackbar live regions are largely correct** (§6 PASS list); the failures are target size, landmark structure at large widths, the reader HUD `data-mode` bug, the search focus ring, 200 % overflow, hidden-HUD focusability and a handful of ARIA-pattern/keyboard gaps (admin tabs, search combobox, manga menus, grid roles).

---

## 2. Motion audit (M3-MO01…13)

### 2.1 Verdict matrix

| ID | Requirement (short) | Verdict | Evidence / findings |
|---|---|---|---|
| M3-MO01 | Expressive physics-spring system is primary motion language | **FAIL** | No spring solver/tokens in CSS, JS or theme crate: grep for `spring`/`stiffness`/`damping` in `web/` and `crates/` finds only prose/comments and the T5.2 gesture fling (`reader_manga.js:51-70`, exponential decay, not an M3 spring token). `anim.rs` implements only cubic-bezier easing. |
| M3-MO02 | Official web spring→curve conversion table fallback | **FAIL** | None of the 12 Table MO-1 curves (`0.42,1.67,0.21,0.90` …) appears anywhere; declared set is `0.2,0,0,1` and `0.05,0.7,0.1,1` only (`tokens.css:353-357`). |
| M3-MO03 | Standard-scheme conversion row | **FAIL** | No standard scheme at all; one custom scheme everywhere (U6-08). |
| M3-MO04 | Legacy easing/duration pairs (500/400/200/300/250/200 ms) | **FAIL** | Declared/used durations are 120/160/240/1200/1400/1820 ms; no 500/400/300/250 pairing exists. |
| M3-MO05 | Official easing curves | **PARTIAL** | `0.2,0,0,1` (= official standard) and `0.05,0.7,0.1,1` (= official emphasized-**decelerate**) are present, but **no accelerate curves**, no `standard-decelerate` `0,0,0,1`, no `emphasized-accelerate` `0.3,0,0.8,0.15`; the decelerate curve is used as a generic “emphasized” for slides *and* progress. |
| M3-MO06 | Duration token scale | **FAIL** | Custom scale 120/160/240/400 ms + loop durations; `120/160/240` are not in the official short/medium/long/extra-long scale; `--md-sys-motion-long: 400ms` is declared but **never consumed** (U6-14). |
| M3-MO07 | Duration scales with area; exits shorter than enters | **PARTIAL** | Small control 120 ms vs sheet/dialog/snackbar 240 ms shows some area scaling; but dialogs/sheets have **no exit animation at all** (instant removal) and non-loop durations are compressed vs M3 (enter 240 ms vs 400/500 ms). See U6-12. |
| M3-MO08 | Reduced motion: subtle fades, no slide/scale/parallax/morph | **PARTIAL** | CSS matrix is complete (computed `none/0s` everywhere, §2.4) — but it **freezes** motion instead of using subtle fades, and **JS physics/scroll gaps** remain (U6-09). |
| M3-MO09 | Stable layouts, skeleton loaders, no jump cuts | **PARTIAL** | Skeletons exist on home/library only (`surfaces.css:486-512`, `library.js:105,225`); route changes are hard cuts with 0 animations on all 8 routes (U6-11); series replaces “Loading title…” text inline. |
| M3-MO10 | Expressive vs standard scheme per context | **FAIL** | One custom scheme for every interaction; no context distinction (U6-08). |
| M3-MO11 | Shape morph uses expressive scheme, obeys reduced motion | **PARTIAL** | Split-button inner-corner morph 4px→12px on `:hover/:focus-within/:active/[aria-expanded]` via `border-radius` transition (`components.css:128,148-150`) — present and reduced-motion-aware, but 160 ms legacy curve, not expressive spring (U6-13/dur). |
| M3-MO12 | Rapid-interaction modified curve | **NIT** | No modified curve; 120 ms/every click is idempotent, but split-button radius/ chevron transitions can retrigger under rapid clicks (U6-N1). |
| M3-MO13 | Composite spring tokens, scheme selector | **FAIL** | Token names are custom (`--md-sys-motion-quick` …), no `md.sys.motion.spring.*`, no scheme-level selector (U6-14). |

### 2.2 Motion token table — declared vs M3 expected

Source: `web/css/tokens.css:341-358`, Rust mirror `crates/luthesca-theme/src/anim.rs:19-24`; computed values from `motion.json`.

| Token (declared) | Declared value | Used by | M3 expected (baseline / Expressive web fallback) | Verdict |
|---|---|---|---|---|
| `--md-sys-motion-quick` | **120 ms** | hover/state layers, chips, cards, icon buttons, menu items, reader HUD buttons (`components.css:35,54,211,233`, `layout.css:530`, `reader.css:327,373`) | Duration scale short1–short4 = 50/100/150/200 ms; expressive *fast effects* = 150 ms | **off-scale** (between short3 and short4; no token) |
| `--md-sys-motion-standard` | **160 ms** | menu expand/collapse, split-button morph, snackbar exit, boot splash, account chevron, paged-reader transform (`components.css:128,145,183,387`, `reader.css:122`, `shell.css:155`, `surfaces.css:524`) | Legacy standard = **300 ms**; standard-decelerate (enter) = 250 ms; expressive *default effects* = 200 ms | **off-spec** (≈half of baseline) |
| `--md-sys-motion-emphasized` | **240 ms** | dialog/sheet/snackbar enter, determinate progress (`components.css:254,308,325,348,383`) | Legacy emphasized = **500 ms**, emphasized-decelerate (enter) = **400 ms**, emphasized-accelerate (exit) = 200 ms; expressive springs 350–750 ms | **off-spec** (under-length; no exit pairing) |
| `--md-sys-motion-long` | **400 ms** | *nothing* (dead token — no consumer in `web/`) | long/medium4 = 400 ms is a real token value; unused | **dead token** |
| `--md-sys-motion-palette` | **160 ms** | `.palette-motion` colour crossfade (`components.css:406-409`) | Colour/effects motion ≈ M3 *default effects* 200 ms; expressive spring→curve `0.34,0.80,0.34,1.00` | custom/linear (U6-13) |
| `--md-sys-motion-wavy` | **1200 ms** | wavy determinate wave slide loop (`components.css:285`) | Loop duration not governed by duration scale | acceptable (loop) |
| `--md-sys-motion-indeterminate` | **1400 ms** | linear/circular indeterminate loops; wavy indeterminate = ×1.3 = 1820 ms (`components.css:266,299,312`) | Loop duration not governed by duration scale | acceptable (loop) |
| `--md-sys-motion-easing-quick` | `cubic-bezier(0.2, 0, 0, 1)` | 120 ms control transitions | official **standard** / **emphasized** curve `0.2,0,0,1` | curve value official, pairing off |
| `--md-sys-motion-easing-standard` | `cubic-bezier(0.2, 0, 0, 1)` | menu opacity, snackbar exit, boot splash | official standard-decelerate = `0,0,0,1`; standard = `0.2,0,0,1` | curve value official (name collision with decelerate intent) |
| `--md-sys-motion-easing-emphasized` | `cubic-bezier(0.05, 0.7, 0.1, 1)` | sheet/snackbar slides, progress | official **emphasized-decelerate** (enter) — curve value official, but used for exits too | partial |
| `--md-sys-motion-easing-emphasized-decelerate` | identical (`0.05,0.7,0.1,1`) | dialog enter | official emphasized-decelerate (enter) | value official |
| `--md-sys-motion-easing-linear` | `linear` | wavy/indeterminate loops | allowed for loops | PASS |
| *(missing)* | — | — | official standard-decelerate `0,0,0,1`, standard-accelerate `0.3,0,1,1`, emphasized-accelerate `0.3,0,0.8,0.15`, and **all 12 Table MO-1 spring curves** | **absent** |
| `--md-sys-touch-target-min` | **44 px** | coarse-pointer target floor (`tokens.css:392`, `components.css:411-418`) | M3 minimum target = **48×48 CSS px** | **token-level a11y defect** (U6-02) |
| `--md-sys-touch-target-compact` | **36 px** | desktop menu-item height (`tokens.css:393`) | 48 px target (visual height may be smaller but target must be padded) | defect |
| `--md-sys-focus-ring-*` | 2 px solid primary, offset 2 px (`tokens.css:388-390`) | global `:focus-visible` ring | ring-like indicator, ≥3:1 contrast (M3-E08) | PASS (contrast 6.08 light / 10.91 dark; except search input U6-04) |

Reduced-motion overrides collapse **all seven** duration tokens to `0.01 ms` (`tokens.css:485-499`) and each CSS file adds targeted `animation/transition: none` blocks (`components.css:420-434`, `layout.css:777-785`, `surfaces.css:574-583`, `reader.css:707-714`, `reader_manga.css:333-339`).

### 2.3 Declared motion inventory (CSSOM/source) + computed runtime values

Computed values measured live at 1440×900, motion enabled (`motion.json → computed.home`, `interactions`).

| Interaction / surface | Property | Declared | Computed (live) | M3 expectation | Verdict |
|---|---|---|---|---|---|
| Buttons, icon buttons, menu items, chips, cards, nav work-card | `background-color` (+`box-shadow`) | `quick 120 ms` standard curve (`components.css:35,54,211,233`; `layout.css:530`) | `0.12s cubic-bezier(0.2,0,0,1)` | state-layer fade, baseline 200 ms-ish | off-scale (MINOR) |
| Rounded vertical menu open/close | `opacity`, `transform`, `display`, `overlay` | `standard 160 ms` (opacity/display/overlay standard curve; transform emphasized-decelerate) (`components.css:183-186,188-193`) | `opacity 160 ms standard`, `transform 160 ms cubic-bezier(0.05,0.7,0.1,1)`, display/overlay `160 ms ease`; `getAnimations` shows 4 running transitions | M3 menu expand ≈200–300 ms with standard/expressive curve; close should be shorter | PARTIAL |
| Split-button inner-corner shape morph + chevron | `border-radius`, `transform` | `standard 160 ms` emphasized-decelerate (`components.css:128,145`) | 160 ms | shape morph default = expressive spring (500 ms spatial fallback) | PARTIAL |
| Dialog enter | `opacity`, `transform` | `emphasized 240 ms` emphasized-decelerate (`components.css:323-335`) | `CSSAnimation luthesca-dialog-in 240 ms` + `translateY(12px) scale(0.94)→none` | emphasized-decelerate enter = **400 ms**; expressive default spatial = 500 ms | too fast, off-spec |
| Bottom sheet / side sheet enter | `opacity`, `transform` | `emphasized 240 ms` emphasized-decelerate (`components.css:346-356,365`) | `CSSAnimation luthesca-sheet-up/-in 240 ms`, `translateY(48px)` / `translateX(48px)` | enter 400–500 ms; large-area should be long | too fast; no exit |
| Snackbar enter / exit | `transform`,`opacity` / `opacity`,`transform` | enter `emphasized 240 ms` emphasized; exit `standard 160 ms` standard + 180 ms removal timer (`components.css:383,385-389`; `components.js:573-591`) | enter `luthesca-snackbar-in 240 ms`; exit state transition 160 ms; removed after 180 ms | enter/exit shorter is right; curves/durations custom | PARTIAL |
| Determinate linear progress | `inline-size` | `emphasized 240 ms` emphasized-decelerate (`components.css:251-255`) | `0.24s cubic-bezier(0.05,0.7,0.1,1)` | progress updates should be smooth; M3 stop-dot etc. is component audit | acceptable |
| Determinate circular progress | `stroke-dashoffset` | `emphasized 240 ms` (`components.css:305-309`) | `0.24s` | fine | acceptable |
| Indeterminate linear | `translateX` | `indeterminate 1400 ms` emphasized-decelerate infinite (`components.css:264-272`) | 1400 ms infinite | M3 indeterminate speed not tokenised | acceptable |
| Wavy progress (determinate wave + indeterminate sweep) | `translateX` | 1200 ms linear infinite; 1820 ms linear infinite (`components.css:283-301`) | 1200/1820 ms | expressive wavy | acceptable |
| Circular indeterminate | `rotate` | 1400 ms linear infinite (`components.css:310-314`) | 1400 ms | — | acceptable |
| Skeleton loader | `background-position` | `1.4 s ease-in-out infinite` (`surfaces.css:493,506-510`) | 1.4 s | “subtle pulsing” skeleton | acceptable (not tokenised) |
| Boot splash fade-out | `opacity` | `standard 160 ms` standard (`surfaces.css:524`) | 160 ms | — | acceptable |
| Account-pill chevron rotate | `transform` | `standard 160 ms` emphasized-decelerate (`shell.css:155`) | 160 ms | rotate 180° | acceptable |
| PaletteMotion crossfade | background/color/border/fill/stroke of **all descendants** | `palette 160 ms linear` (`components.css:403-409`) | `background-color 0.16s linear, color …` on `.series-hero` and descendants | effects motion with official curve/spring | PARTIAL (U6-13) |
| Paged novel reader page turn | `transform` | `var(--md-sys-motion-standard,160ms) var(--md-sys-motion-ease, cubic-bezier(0.2,0,0,1))` — **`--md-sys-motion-ease` is undefined** (`reader.css:119-123`) | falls back to 160 ms standard curve (only in paginated mode) | — | token drift (U6-14) |
| Novel HUD/search buttons | `background-color`,`color` | `quick 120 ms` (undefined-ease fallback) (`reader.css:327,371-375`) | `0.12s` | — | acceptable |
| Manga HUD show/hide | `opacity` | **hard-coded `180 ms ease` (show) / `260 ms ease` (hide)** (`reader_manga.css:190,273-277`) | `opacity 0.18s ease` / `0.26s ease`; `getAnimations` captured a 260 ms hide transition | not tokenised / non-M3 curve | MINOR (U6-10/U6-14) |
| Route/view changes | — | none | `document.getAnimations()` = 0 on all 8 routes; view root replaced synchronously | shared-axis/fade-through or at least fade | FAIL (U6-11) |

**No overlong transitions:** longest non-loop transition/animation = 260 ms (manga HUD hide) and 240 ms (dialogs/sheets/snackbar/progress); long values are only infinite loop animations (1200/1400/1820 ms) — no 2–5 s control transitions, no jank-prone `transition: all` on large trees except the intentionally scoped `.palette-motion` subtree (U6-13 notes the cost).

### 2.4 Reduced-motion matrix

Live emulation `Emulation.setEmulatedMedia{prefers-reduced-motion:reduce}` (`motion.json → reduced`); every probe below returned `transition-property: none` / `animation-name: none` / `0s`:

| Area | Mechanism | Result |
|---|---|---|
| All token-driven CSS transitions (buttons, icon buttons, menu items, chips, cards, menus, progress, snackbar exit, boot splash, account chevron, palette crossfade, paged novel transform) | tokens collapse to `0.01 ms` + per-file `transition:none !important` blocks | **PASS** — computed `none/0s` (e.g. `.button--filled`, `.icon-button`, `.rounded-menu`, `.progress-linear__active`, `.work-card`) |
| Menu open/close | `.rounded-menu { transition:none; opacity:1; transform:none }` | **PASS** — `getAnimations` = 0, menu `opacity 1 / transform none` |
| Dialog/sheet enter | `animation:none` | **PASS** — `animation-name: none`, `getAnimations` = 0 |
| Progress indicators (wavy/linear/circular/skeleton) | `animation:none !important` | **PASS** — static indicators |
| Snackbar | JS `prefersReducedMotion()` → exit removal immediate | **PASS** — removed synchronously (`presentAfter250ms=false`) |
| Paged novel reader | `transition:none; animation:none` | **PASS** (computed transition `none`) |
| Manga HUD opacity transitions | `reader_manga.css:333-339` | **PASS** (CSS) |
| Smooth scrolling | `html{scroll-behavior:auto}` in `layout.css:777-785` + `tokens.css:495-498` | **PASS** (CSS) |
| PaletteMotion JS | `wasm-client.js:28,69,116` `matchMedia` check + `setReduceMotion` in WASM engine (`theme.rs:306-309`, `anim.rs:140-150`) | **PASS** |
| Snackbar JS | `components.js:53-58,589` | **PASS** |
| **Manga camera pan/zoom/fling (JS rAF physics)** | none — `reader_manga.js` has **no `matchMedia`**; `JsCamera.step` (`reader_manga.js:64-69`) keeps applying velocity decay; `onPointerUp` calls `fling()` (`:543`) and `kickCamera()` (`:300-306`) | **FAIL** (U6-09) |
| **Virtual-grid keyboard focus auto-scroll** | `virtual-grid.js:199-206` `behavior:"smooth"` hard-coded + 240 ms timer | **FAIL** (U6-09) |
| Runtime pref change without reload | CSS updates immediately; JS checks are per-call except the WASM engine’s `setReduceMotion` (set once at creation, `wasm-client.js:69`) | NIT (U6-N2) |

### 2.5 PaletteMotion crossfade specifics (source + live)

* Design claim: “smooth `160 ms` PaletteMotion crossfade when browsing between works” (`InitialIMPL.md` §B.1.1; `anim.rs:97-227`; `README` references) and the engine implements a correct 160 ms standard-curve interpolation with retargeting and reduced-motion snap.
* **The animated engine path is never exercised by the shipping UI**: `applyWorkPalette()` builds a **fresh engine per series-detail mount** (`series.js:40-48`), and `PaletteMotion::set()` always snaps the *first* target (`anim.rs:169-187`); Settings palette knob updates call `paintThemeNow(engine,{animate:false})` (`settings.js:102-120`). Live probe confirms palette variables jump in a single frame.
* The visible crossfade actually comes from the **blanket CSS transition** on `html.palette-motion` and every descendant: `background-color/color/border-color/fill/stroke 160 ms linear` (`components.css:403-409`, class added in `wasm-client.js:208-219`). On leaving a series page, `destroy()` removes the class and clears overrides (`wasm-client.js:212-218`) so the palette snaps back with **no reverse crossfade**.
* Reduced motion removes the class transitions (PASS), so the net effect is snap.
* Consequence: M3 “effects” motion here is linear (not an official curve), the engine’s curve is unused, and the transition applies to a potentially large subtree (perf risk on 13-work grids/series pages). See U6-13.

### 2.6 Motion findings (detail)

#### U6-MOT-01 / **U6-08 (MAJOR)** — No M3 Expressive physics-spring language, no Table MO-1 fallback
- **Checklist:** M3-MO01 (MUST), M3-MO02 (MUST), M3-MO03 (SHOULD), M3-MO06 (SHOULD), M3-MO10 (SHOULD), M3-MO13 (RECOMMENDED).
- **Evidence:** `web/css/tokens.css:341-358` (whole motion token set), `crates/luthesca-theme/src/anim.rs:19-56` (only 3 cubic-bezier curves), `crates/luthesca-wasm/src/theme.rs:290-311` (`is_animating`/`duration_ms` = linear time + cubic curve; no spring), computed transition values in §2.3, `grep -R "stiffness|damping|spring.fast" web crates` → no hits.
- **Expected (M3 Expressive):** springs `md.sys.motion.spring.{fast,default,slow}.{spatial,effects}` (stiffness/damping/initial velocity; expressive & standard schemes), web fallback = Table MO-1 curves, e.g. expressive fast spatial `cubic-bezier(0.42,1.67,0.21,0.90)` @350 ms, default spatial `0.38,1.21,0.22,1.00` @500 ms; standard spatial `0.27,1.06,0.18,1.00` @350/500/750 ms; effects `0.31,0.94,0.34,1.00` @150 ms etc. Source: [Motion specs — Convert springs to curves](https://m3.material.io/styles/motion/overview/specs), [Motion overview](https://m3.material.io/styles/motion/overview/how-it-works).
- **Actual:** single ad-hoc scheme, 120/160/240 ms with legacy curves; no spatial/effects split, no scheme selector.
- **Fix:** add a documented motion layer: `:root[data-motion="expressive"]` vs `standard`; introduce `--md-sys-motion-spring-*` variables with Table MO-1 fallbacks (spatial/effects × fast/default/slow) and map component transitions to them (spatial for dialog/sheet/menu/split-morph; effects for colour/state layers). If a JS spring is desired later, implement critically-damped springs for interruptions and keep the curve fallback for unsupported cases.
- **Source:** m3.material.io motion specs / easing tokens (`_md-sys-motion.scss` v0_192), M3 Expressive blog.

#### U6-MOT-02 / **U6-08 (MAJOR, second aspect)** — Legacy easing/duration pairs not used; exits have no accelerate curve
- **Checklist:** M3-MO04 (MUST), M3-MO05 (MUST), M3-MO07 (MUST, partial).
- **Evidence:** §2.2 table; dialogs/sheets/snackbar enter use the *decelerate* curve, but there is no exit keyframe/animation for dialogs/sheets and no accelerate curve token; `components.css:323-356` only defines `[open]` animations.
- **Expected:** emphasized 500 ms (begin+end), emphasized-decelerate 400 ms (enter), emphasized-accelerate 200 ms (exit), standard 300/250/200; official curves incl. accelerate (`0.3,0,0.8,0.15`), standard-decelerate `0,0,0,1`, standard-accelerate `0.3,0,1,1`. Source: [Applying easing and duration](https://m3.material.io/styles/motion/easing-and-duration/applying-easing-and-duration).
- **Actual:** 120/160/240/400 (400 unused) + 2 curves; assign decelerate to both enter and (absent) exit.
- **Fix:** either migrate to spring→curve tokens (preferred) or adopt the documented pairs and add exit animations (accelerate) for dialogs/sheets.

#### U6-MOT-03 / **U6-11 (MINOR)** — No route/view transitions: jump cuts everywhere
- **Checklist:** M3-MO09 (SHOULD), M3-MO07 (MUST partial), M3-MO01 transition patterns.
- **Evidence:** live `document.getAnimations()` immediately after each of the 8 route mounts = `[]` and `settled = []` (`motion.json → routes`); `app.js:401-468` replaces `#view-root` synchronously and `window.scrollTo({behavior:"instant"})`; series view shows text “Loading title…” then replaces it inline (`series.js:35-44`).
- **Expected:** M3 transition patterns (shared-axis X/Y, fade-through, container transform) or at minimum a short fade; skeletons rather than content popping.
- **Actual:** hard cut on every navigation; skeletons only home/library.
- **Fix:** add a `<400 ms` fade/fade-through on the view container toggled by a class in `handleNavigate` (and honour reduced motion), or shared-axis transform for series/reader; keep skeletons for async panels.
- **Source:** [Applying transitions](https://m3.material.io/styles/motion/transitions/applying-transitions), [Transition patterns](https://m3.material.io/styles/motion/transitions/transition-patterns).

#### U6-MOT-04 / **U6-12 (MINOR)** — Dialogs/sheets/snackbars lack exit motion; enter under-length for large areas
- **Evidence:** `components.css:316-369` (only `[open]` enter keyframes; no close/exit keyframes or class), `components.js:490-508` (`closeDialog` → `dialog.close()` immediately, browsers remove the top layer instantly), live close traces show scroll/clip cut.
- **Expected:** exits shorter than enters **but present** (M3-MO07: “exit transitions are faster”), e.g. emphasized-accelerate 200 ms; large sheets/dialogs enter at 400–500 ms (area-scaled).
- **Actual:** enter 240 ms, exit 0 ms (instant). Perceptually a hard disappearance for modal surfaces.
- **Fix:** add `dialog.dialog--closing` exit animation (accelerate curve, ~150–200 ms) guarded by `prefers-reduced-motion`; raise large-surface enter to spring/fallback spatial duration (350–500 ms).

#### U6-MOT-05 / **U6-09 (MAJOR)** — Reduced motion not honoured by JS camera physics and smooth focus scrolling
- **Checklist:** M3-MO08 (MUST), M3-A09 (MUST).
- **Evidence:** `web/js/reader_manga.js` (no `matchMedia` anywhere in file; `JsCamera.step` decays velocity every rAF frame `:64-69`; `onPointerUp` fling `:543`; `kickCamera` `:300-306`; double-click zoom `:551-553`); `web/js/views/virtual-grid.js:185-206` (keyboard focus scrolls with `behavior:"smooth"` and re-focuses after 240 ms); contrast with compliant usages in `components.js:53-58,589`, `wasm-client.js:28,69,116`.
- **Expected:** with `prefers-reduced-motion: reduce`, disable momentum/fling, use instant zoom/pan or short fades; instant scroll for focus moves.
- **Actual:** fling/pan/zoom animation and smooth scrolling run regardless.
- **Fix:** read `matchMedia("(prefers-reduced-motion: reduce)")` in `mountMangaReader` (and in the virtual grid) — when reduced: `fling()` no-op, `step()` settle immediately, `behavior:"instant"` and no 240 ms timer; re-check on `change` listener.
- **Source:** [Applying transitions — follows accessibility settings](https://m3.material.io/styles/motion/transitions/applying-transitions).

#### U6-MOT-06 / **U6-13 (MINOR)** — PaletteMotion crossfade engine dead path; visible crossfade is a blanket linear CSS transition
- **Evidence/expected/actual/fix:** §2.5. Checklist M3-MO02/MO13, spec §B.1.1. Fix: reuse one engine per session (retarget across series/work changes) so `PaletteMotion::set` animates with the standard/effects curve, or replace the CSS blanket with a scoped pseudo-element colour overlay fade; remove linear timing.
- **Note for U2/U3 owners:** the blanket `.palette-motion` selectors also mean the crossfade touches every descendant (`span, svg, path, button…`) — colour audit may see transient intermediate contrast; it is reduced-motion-safe but not contrast-stable during the 160 ms.

#### U6-MOT-07 / **U6-14 (MINOR)** — Token drift: undefined `--md-sys-motion-ease`, dead `--md-sys-motion-long`, hard-coded manga HUD timings
- **Evidence:** `web/js/../css/reader.css:122,327,372-374` reference `--md-sys-motion-ease` which is **never defined** (`tokens.css` defines `--md-sys-motion-easing-*`); fallbacks keep it visually working. `--md-sys-motion-long` (`tokens.css:348`) has no consumer. `reader_manga.css:190,276` hard-code `180 ms ease`/`260 ms ease`.
- **Fix:** rename to `--md-sys-motion-easing-standard` (or add the alias), remove/consume `-long`, move manga HUD timings onto motion tokens and the official curve set.

#### U6-MOT-08 / **U6-12 (MINOR, loop timings)** — Indeterminate progress curves/durations are custom; loop-only durations acceptable but not tokenised
- **Evidence:** `components.css:264-314` uses `emphasized-decelerate` for a translational indeterminate sweep (M3 progress uses dedicated indeterminate assets/speeds); durations 1400/1820/1200 ms hard-wired in tokens as loop values.
- **Fix:** low priority; document as intentional product tokens or adopt M3 loading-indicator guidance (M3-CO27).

#### U6-MOT-N1 / **NIT** — no rapid-interaction modified curve (M3-MO12) and no `will-change` cleanup concerns (only reader canvas/layers use it) — acceptable at current scale.

---

## 3. Accessibility audit (M3-A01…15 + WCAG-informed)

### 3.1 Verdict matrix (M3-A)

| ID | Requirement (short) | Verdict | Main evidence |
|---|---|---|---|
| M3-A01 | Targets ≥48×48 CSS px | **FAIL** | §3.2 measured table; U6-02 |
| M3-A02 | Text 4.5:1 / large 3:1; non-text 3:1 | **PARTIAL** | text PASS (0 failures across 60 elements/theme, §3.5); **non-text boundaries fail** (search pill/chips borders 1.6–2.0:1; U6-23) |
| M3-A03 | Full keyboard operability incl. Space/Enter activation | **PARTIAL** | PASS for nav/menus/dialogs/search/readers by key; **FAIL** manga HUD activation (U6-01), admin tabs arrows missing (U6-16), HUD hidden focus (U6-06) |
| M3-A04 | Overlay focus management | **PARTIAL** | menus: first item + Escape restore PASS; native dialogs: first focus/containment/escape PASS; **invoker focus restore FAIL for account-switch dialog (U6-10)**; manga menus no focus move (U6-18) |
| M3-A05 | Names/roles/labels | **PARTIAL** | 48-node AX home tree, **0 unnamed** interactive nodes; dialog role/name/modal PASS; progressbar/toolbar/menu/listbox roles PASS; **navigation landmark missing at large widths (U6-03)**; grid/link roles diluted (U6-19) |
| M3-A06 | Icon-only controls show tooltip on hover **and** focus | **FAIL** | no tooltip mechanism at all (no `title`, no `aria-describedby` tooltip, only `aria-label`); e.g. `#theme-toggle`, reader HUD buttons; U6-15 |
| M3-A07 | Snackbar announce without focus move, no auto-dismiss when actionable | **PARTIAL→FAIL timing** | aria-live polite atomic host, focus stays on main-content PASS; **actionable auto-dismiss 4 s FAIL** (U6-07) |
| M3-A08 | 200 % text/zoom without clipping | **FAIL** | mobile shell overflow at 195 px (U6-05); buttons labels wrap within 2 lines at normal sizes (no observed clip); px-only type scale blocks user font scaling (NIT) |
| M3-A09 | Reduced motion honoured | **PARTIAL** | CSS matrix PASS; JS physics/smooth-scroll gaps (U6-09) |
| M3-A10 | State by ≥2 visual cues | **PARTIAL** | nav (pill+colour+aria-current) PASS; filter chips **colour-only** (no checkmark rendered) FAIL; admin tabs colour-only; listbox selection colour (`aria-selected` only); U6-20 |
| M3-A11 | Gesture-only interaction alternatives | **PASS** | reader tap zones/swipe ↔ keyboard arrows/tap buttons; pinch ↔ +/− buttons & keys; no pull-to-refresh; U6-01 breaks activation but alternatives exist for core page-turn/zoom via keys |
| M3-A12 | No essential info hover-only; tooltips don’t trap focus | **PASS** | no hover-only essential information found; names in DOM |
| M3-A13 | Primary actions in focus order, not obscuring focus | **PARTIAL/NIT** | router focuses `#main-content` after navigation; app-bar actions are before main so Tab from content doesn’t reach them (Shift+Tab does); floating reader toolbars use safe-area insets and do not cover focus rings (checked visually) |
| M3-A14 | Expose state (aria-expanded/pressed/selected/current, live, dialog modal) | **PARTIAL** | PASS menus/split buttons (`aria-expanded`), toggle buttons (`aria-pressed`), nav (`aria-current`), listbox (`aria-selected`), dialogs native; **admin tabs use `aria-pressed` on `role=tab` (no `aria-selected`)** (U6-16); dialog triggers misuse `aria-expanded` (U6-27) |
| M3-A15 | Native controls remain accessible when used | **PASS** | native `<dialog>`/`<select>`/`<input type=range>` labelled and keyboard-usable; focus-visible styles present (except search input U6-04) |

### 3.2 Touch-target table (measured `getBoundingClientRect`, CSS px)

M3 minimum **48×48**; compact = 390×844 with `pointer:coarse`/`hover:none`; desktop = 1440×900 mouse. “✗” = at least one axis <48; “✓” = both ≥48.

| Element | Compact (390, coarse) | Desktop (1440) | M3 min | Verdict |
|---|---|---|---|---|
| `.icon-button` app bar / reader HUD (`#theme-toggle`, HUD buttons, back) | **44×44** | **40×40** | 48×48 | ✗ (all routes) |
| `.account-pill#account-button` | **42×42** | 185×42 | 48×48 | ✗ |
| `.appbar__brand` (logo link) | **44×44** | 44×44 | 48×48 | ✗ |
| `.skip-link` | 154×**44** | 154×44 | 48×48 | ✗ (height) |
| `.button` (filled/tonal/outlined/text) | 44 h (some 40–42) | **40–42 h** | 48×48 | ✗ |
| `.filter-chip` (All/Mangas/Novels/Books) | 47.7–84.9 × **44** | **47.7–84.9 × 34** | 48×48 | ✗ |
| `.menu-item` (account menu) | 44 h (coarse rule) | **208×36** measured (`--md-sys-touch-target-compact`) | 48 h | ✗ |
| `.split-button__main` / `__trigger` | **40 h / 40×40** (no coarse bump) | 40 / 40 | 48 | ✗ |
| `.novel-hud__button` | **44×44** | 44×44 | 48 | ✗ |
| `.novel-nav__button` (chapter nav) | **40 h** | 40 h | 48 | ✗ |
| `.manga-reader__scrubber` (range) | 48×**20** | 48×20 | 48×48 | ✗ (hit area 20 px tall) |
| `.search-pill` | 48×48 | c. 320×48 | 48 | ✓ |
| `.bottom-nav__item` (compact primary nav) | **91×64** | hidden | 48 | ✓ |
| `.nav-rail__item` (medium rail) | hidden | 74×64 (at 900 px) | 48 | ✓ |
| `.nav-drawer__item` (large drawer) | hidden | 240×48 | 48 | ✓ |
| `#search-trigger` on compact | 48×48 | 48 h | 48 | ✓ |
| app-bar brand on compact | 44×44 | — | 48 | ✗ |
| Dialog/snackbar actions | snackbar action **61×44** (coarse); dialog buttons 40 h | snackbar action **61×40**; dialog Cancel **72×40**, primary **220×40** | 48 | ✗ |
| Dialog close icon button | 44×44 coarse | **40×40** measured | 48 | ✗ |
| Toggles/checks (theme chips, presets) | 34–44 h | 34–40 h | 48 | ✗ |

**Measured violation counts** (visible, enabled interactive elements, `<48` on either axis):

| Route | Desktop violations | Compact violations |
|---|---:|---:|
| `/` home | 6 of 25 | 6 of 24 |
| `/library` | 10 of 31 | 10 of 24 |
| `/series/{id}` | 4 of 13 | 4 of 11 |
| `/collections` | 6 of 13 | 6 of 11 |
| `/history` | 5 of 12 | 6 of 11 |
| `/settings` | 10 of 30 | 10 of 28 |
| `/reader/{text}` | 10 of 19 | 10 of 17 |
| `/reader/{pages}` | **16 of 24** | **14 of 20** |

Root cause: `tokens.css:392-394` (`--md-sys-touch-target-min: 44px`, `--md-sys-touch-target-compact: 36px`, `--md-sys-control-min-height: 40px`), coarse-pointer bumps in `components.css:411-418` that omit `.split-button__main/__trigger`, `.novel-nav__button`, `.manga-reader__scrubber`, and no transparent hit-area expansion. **Fix:** set the floor to 48 px (44 px is below M3), give every control a `::after`/wrapper hit area of ≥48×48 where the visual is smaller (split buttons XS/S, icon buttons, chips, snackbar action), and add the missing coarse-pointer rules (`media (pointer:coarse)` min 48 for split buttons, novel nav, scrubber wrapper, dialog close, menu items 48).
**Source:** [Designing — Elements](https://m3.material.io/foundations/designing/elements) (“at least 48×48dp”), [Layout overview — density](https://m3.material.io/foundations/layout/layout-overview/overview) (“at least 48×48 CSS pixels”), M3-A01/L05.

### 3.3 Focus & keyboard audit table

Live traces: Tab from `#main-content` desktop home (15 stops, all `:focus-visible`), menu/dialog/search keyboard traces (`a11y.json`, `a11y2.json`, `a11y3.json` / `a11y4.json`).

| Surface / flow | Expected (M3) | Measured behaviour | Verdict |
|---|---|---|---|
| Skip link | First focusable, visible on focus, jumps to main | `.skip-link` focusable (154×44), on focus moves to `top:16px`, `Enter` → hash `#main-content`, focus `MAIN#main-content` | **PASS** (note: router focuses `#main-content` after load, so a plain first Tab lands in content — equivalent effect, U6-N3) |
| Global focus ring | Visible ring on every control, 3:1 | 15/15 tab stops had `outline-style: solid; width 2px; color rgb(103,80,164)` (light primary), offset 2px; dark primary contrast 12.32:1 live / 10.91 static | **PASS** except search input (below) |
| Search input (`#search-input`) | Visible focus indicator | `:focus-visible` computed `outline: none` (`surfaces.css:43-45` overrides `views.css:54-58`); no border/background change either | **FAIL — U6-04** |
| Account menu (`role=menu`) | First item focus on open, arrows/j/k, Escape closes + restores | open→ first `menuitem` focused; ArrowDown/Up & j/k move (all items `tabindex=-1`); Escape closes, focus back to `#account-button`; `aria-expanded` syncs | **PASS** |
| Split-button menus (library sort, series actions) | Same menu semantics | `aria-haspopup=menu`, `aria-expanded`, `aria-controls` present; menu keys handled by `components.js:279-342` | **PASS** (spot) |
| Account-switch `<dialog>` | initial focus first element, Tab/Shift+Tab cycle, Esc closes, focus returns to invoker | initial focus = close icon ✓; focusables 6, Tab cycles inside (headless artifact: one body stop at browser-chrome boundary) ✓; Esc closes ✓; **focus lands on `<body>`** after Esc and after Cancel ✗ | **PARTIAL — U6-10** |
| Search `<dialog>` | initial focus first interactive, Esc closes, focus returns | input focused ✓; Esc closes; opened from search pill → focus returns to `#search-trigger` ✓; opened via `/` shortcut → focus returns to main (reasonable); Tab cycle native | **PASS** (focus-ring caveat U6-04) |
| Search overlay keyboard | ↑/↓/j/k move selection, Enter opens, Esc closes | `aria-activedescendant` set (`search-option-1` after ArrowDown), `aria-selected` follows, status live, Esc restores | **PASS** (pattern caveats U6-17) |
| Novel reader | keys turn/scroll/chapters, HUD toolbar semantics | document keymap (`Arrow/PageUp/Down/j/k/space[/]`), HUD `role=toolbar` labelled, page output `aria-live`, TOC/settings dialogs labelled + close buttons, `Esc` closes search/dialogs | **PASS** |
| Manga reader keyboard | arrows/page keys, HUD modes, Esc | document keymap works (arrows/h/j/k/space/Home/End/d/w/t/f/+/−/0/[/]), stage `role=region tabindex=0` with 2 px focus ring, scrubber labelled + `aria-valuetext` | **PASS for shortcuts**; **HUD button activation FAIL (U6-01)**; hidden-HUD tabbing FAIL (U6-06) |
| Library virtual grid | roving focus, Enter/Space opens, no double tab stops | container `role=grid tabindex=0`, `j/k/h/l` and Home/End implemented (`virtual-grid.js:216-249`), Enter/Space click link; cells are `<a role="gridcell">`; container + links are both tab stops (`tabIndex 0` on grid + each card link) → extra stop | **PARTIAL — U6-19** |
| Admin tabs (static) | `role=tablist/tab`, `aria-selected`, arrow keys, tabpanel `aria-labelledby` | buttons have `role=tab` **and `aria-pressed`**, no `aria-selected`, no keydown handlers; panels `role=tabpanel aria-label` but no `aria-labelledby`; click-only | **FAIL (admin-only)** — U6-16 |
| Global shortcuts | `/` + Ctrl/Cmd-K open search, Esc closes overlays | verified; no `aria-keyshortcuts` exposure | **PASS** (NIT) |

### 3.4 ARIA / semantics table (live AX tree + DOM)

| Surface | Role / name / state (measured) | Issue |
|---|---|---|
| Document | `lang="en"` ✓; titles per route: Home/Library/Collections/History/Settings ✓; `/series/:id` and `/works/:id` = **“Title · Luthesca”**, `/reader/:id` = **“Reader · Luthesca”** (router static title overwrites view title, `router.js:199-205`, `app.js:453-455`) | U6-24 (MINOR) |
| Landmarks @1440 | AX: `complementary 1` (the drawer!), `banner 1`, `main 1`, **`navigation 0`** — the visible primary nav is `<aside id="nav-drawer">` (`index.html:68-95`); rail `<nav>` and bottom `<nav>` are `display:none` | **U6-03 (MAJOR)** |
| Landmarks @compact/medium | compact: bottom `<nav aria-label="Primary navigation (compact)">` visible; medium/expanded: rail `<nav aria-label="Primary navigation">` visible; banner/main correct; headings h1→h2→h3 ordered | PASS |
| Headings | h1 per view (Home/Library/Series title/Collections/History/Settings/novel title); manga reader route has **no h1** (title is a `<span class="manga-reader__title">`, `reader_manga.js:92,277`) | U6-25 (MINOR) |
| Icon buttons | accessible names present (AX unnamed = 0): “Switch to dark theme”, “Search works, authors, tags”, “Account menu — Motion Auditor”, HUD “Previous page” etc. | names PASS; **no tooltips on hover/focus (U6-15)** |
| Menus | AX `role=menu` name “Account”, `menuitem` names, trigger `expanded=true`; account menu label from `aria-label`; split menus labelled | PASS; manga custom menus no focus/arrows (U6-18) |
| Dialogs | AX `role=dialog` name “Switch account”, **modal=true**; search/novel TOC/settings dialogs labelled; close affordances present; `:modal` true | PASS except account-dialog restore (U6-10) |
| Search overlay | `role=status` live result count; input `aria-controls`, `aria-describedby="search-status"`; **input has no label/role** (placeholder only; AX name would fall back to placeholder); results `role=listbox` labelled, `role=option` have `aria-selected`; options are `<button role=option>` and remain tab stops (`tabindex` default 0) → tab order pollutes the dialog and listbox pattern is non-standard (no `role=combobox`/`aria-expanded`/`aria-autocomplete` on input) | U6-17, U6-22 |
| Progress indicators | scan/loading `role=progressbar` with `aria-label`, `aria-valuemin/max/now`; indeterminate drops `aria-valuenow`, sets `aria-valuetext="Loading"`; boot splash `role=status` (not progressbar) | PASS (NIT boot splash) |
| Live regions | snackbar host `role=status aria-live=polite aria-atomic=true`, focus not moved; search status/position, grid status, novel status/page label live | PASS |
| Snackbar action | 61×40 button labelled “Undo”; **auto-dismiss 4 s even with action** | U6-07 (MAJOR) |
| Nav lists | `role="list"` containers (`index.html:79,102,165`) whose children are `<a>/<button>` without `role=listitem` | NIT (U6-28) |
| Dialog triggers | `bindDialogTriggers` adds `aria-expanded` to triggers (`components.js:436-451`) although dialogs are not expandable; should be `aria-haspopup="dialog"` | MINOR (U6-27) |
| Virtual grid | `role=grid` container with `tabindex=0`, 13 `role=gridcell` elements that are `<a class=work-card>` links (link role overridden), **no `role=row`** | U6-19 (MINOR) |
| Library filter chips | `aria-pressed` syncs; **no checkmark/icon rendered** (`library.js:206-217`, CSS `.filter-chip__check` unused) → selection colour-only | U6-20 (MINOR) |
| Forms (auth) | `<label for>` + autocomplete + hints associated for password (`aria-describedby`), error `role=alert`; no `aria-invalid`/`aria-describedby` linking error to the offending field; empty-submit does not focus a field | U6-21 (MINOR) |
| Reader hidden HUD | `.manga-reader--hud-hidden` HUD `opacity:0` only; 11 controls remain focusable; no `inert`/`visibility:hidden`/`aria-hidden`; focus into hidden button succeeds | **U6-06 (MAJOR)** |
| Reduced-motion misc | see §2.4 | — |

### 3.5 Contrast tables (recomputed)

WCAG/M3 thresholds: small text 4.5:1, large text (≥24 px, or ≥18.66 px bold) 3:1, non-text/UI boundary 3:1; disabled states exempt (M3-A02 / M3-C06/C07).

**Text contrast — automated sweep of 60 text elements per theme, all routes:** **0 failures** (light) / **0 failures** (dark) — every tested text role pair passes; representative pairs from the static token matrix (`tokens-static.json`):

| Pair (foreground / background) | Light ratio | Dark ratio | Threshold | Verdict |
|---|---:|---:|---:|---|
| `on-surface` / `surface` | 16.16 | 14.35 | 4.5 | PASS |
| `on-surface-variant` / `surface` | 8.81 | 10.91 | 4.5 | PASS |
| `on-surface-variant` / `surface-container-high` | 7.32 | 8.42 | 4.5 | PASS |
| `on-surface-variant` / `surface-container-highest` | 6.91 | 7.20 | 4.5 | PASS |
| `primary` / `surface` | 6.08 | 10.91 | 4.5 | PASS |
| `on-primary` / `primary` | 6.44 | 7.71 | 4.5 | PASS |
| `on-primary-container` / `primary-container` | 13.32 | 7.23 | 4.5 | PASS |
| `on-secondary-container` / `secondary-container` | 13.24 | 7.19 | 4.5 | PASS |
| `error` / `surface` | 6.17 | 10.89 | 4.5 | PASS |
| `inverse-on-surface` / `inverse-surface` | 11.55 | 10.17 | 4.5 | PASS |
| `inverse-primary` / `inverse-surface` | 7.69 | 4.97 | 4.5 | PASS |
| `outline` / `surface` (icon strokes, borders) | 4.29 | 5.87 | 3.0 | PASS |
| `outline-variant` / `surface` (1 px control boundaries, dividers) | **1.61** | **1.99** | 3.0 | **FAIL (non-text)** — U6-23 |
| `outline-variant` / `surface-container` | **1.42** | **1.74** | 3.0 | **FAIL (non-text)** |
| focus ring `primary` / `surface` | 6.08 | 10.91 | 3.0 | PASS |
| focus ring `primary` / `surface-container-high` | 5.04 | 8.42 | 3.0 | PASS |

Live non-text checks (`a11y3.json` / `a11y4.json`): `.search-pill` 1 px `outline-variant` border vs surrounding surface — **1.33:1 (light), 1.74:1 (dark)**; unselected filter chip border uses the same token (**1.61 / 1.99** by token math); `work-card` background `surface-container` vs page `background` = 1.13 (light) / 1.14 (dark) so cards have no tonal boundary (relies on cover imagery; overlaps U3 elevation). Text inside all these controls passes; the control *boundary/affordance* does not meet WCAG 1.4.11 / M3-A02 non-text. **Fix:** use `outline` (passes 3:1 in both themes) or a container tone with ≥3:1 separation for input/chip/control boundaries; reserve `outline-variant` for decorative dividers only. (U2 color audit owns the role-mapping change.)

### 3.6 200 % zoom (browser-zoom equivalent: CSS viewport halved)

| Context | Viewport (CSS px) | Horizontal overflow | Clipping | Verdict |
|---|---|---|---|---|
| Mobile home (normal) | 390×844 | 390 = 390 | none | PASS |
| Mobile home at 200 % | **195×422** | **doc 215 > client 195 (body 214)** | bottom-nav labels “Library” (`scrollW 45 > clientW 39`) and “Account” (`48 > 39`) clipped | **FAIL — U6-05** |
| Login at 200 % | 195×422 | 195 = 195 | none | PASS |
| Desktop at 200 % | 720×450 | 720 = 720 | none; window-size class “medium”, rail nav visible | PASS |
| Dialog at 200 % | 195×422 | — | account dialog did not open through the (broken) bottom-nav account action path on this pass; dialog at normal size is 24 px side margins (`width: min(560, 100vw-48)`) → 147 px wide at 195 viewport | inconclusive/limited |

**Fix for U6-05:** identify the 20 px overflow source at 195 px (likely `.account-pill`/`.search-pill` min widths or un-breakable `.bottom-nav__label` letter-spacing); add `min-inline-size:0`, allow label wrapping (2 lines) or shrink gap at `max-width: 240px`; test `300%` too. M3-A08 explicitly requires nav-bar labels fully visible at 2× and may wrap.

---

## 4. Findings — consolidated register

Severity: **BLOCKER** (primary UI surface unusable) / **MAJOR** (M3/WCAG MUST broken for real users) / **MINOR** (SHOULD/partial, admin-only or polish with a workaround) / **NIT**.
`M3` = checklist IDs; `WCAG` = WCAG 2.2 SC where directly applicable.

| ID | Sev | Area | Finding | M3 IDs / WCAG | Evidence (file:line / computed / measured) | Expected vs actual | Fix |
|---|---|---|---|---|---|---|---|
| **U6-01** | **BLOCKER** | Operability (reader) | All pointer + keyboard-activation clicks inside the manga reader HUD are swallowed by the `[data-mode]` branch; HUD controls (next/prev, night, text overlay, zoom, fullscreen, ⋯ menu, mode split menu, back) inert | M3-A03, M3-A04, M3-A14; WCAG 2.1.1 | `reader_manga.js:443-480` (branch order at `:451-453`, root has `data-mode` at `:82`); live: next click → counter stays “2 / 4”; night `aria-pressed` false; ⋯ menu `aria-expanded` false; Enter on ⋯ → menu closed; back click → no navigation. U0 shot: `docs/ui-audit/screenshots/desktop-light-reader-pages.png` | expected: each HUD button activates its action; actual: no-op (shortcut keys still work) | scope selector: `target.closest("button[data-mode]")` for mode options (or move `[data-action]` branch before it); regression test clicking every HUD control |
| **U6-02** | **MAJOR** | Touch targets | Targets <48×48 on every route: icon buttons 40/44, buttons 40–44, chips 34/44, menu items 36/44, split buttons 40, novel nav 40, scrubber 20 h, snackbar action 40, account pill 42 | M3-A01, M3-L05; WCAG 2.5.5 (AAA)/2.5.8 | §3.2 measured table; tokens `tokens.css:392-394`; coarse rules `components.css:411-418` omit split buttons/novel nav/scrubber | expected ≥48×48 CSS px every interactive element; actual 40–44 (and 20 h scrubber) | raise target token to 48; add invisible hit-area (`::after`/wrapper) for visual-small controls; extend coarse rules; add 48 px min for dialog/snackbar actions/close |
| **U6-03** | **MAJOR** | Landmarks | At large/extra-large width the visible primary navigation is `<aside id="nav-drawer">` (complementary), not a navigation landmark; AX home @1440 has **0 `navigation`** roles | M3-A05, M3-L11; WCAG 1.3.1/2.4.1 | `index.html:68-95`; `layout.css:458-469` (drawer visible ≥1200; rail/bottom hidden); `a11y2.json → ax.home.landmarks/byRole`; `a11y3` landmarks matrix | expected: primary navigation exposed as `navigation` at every size class; actual: only compact/medium widths have a `<nav>` | change drawer wrapper to `<nav aria-label="Primary navigation">` (keep visual aside styling) or add `role="navigation"`; keep one landmark per width |
| **U6-04** | **MAJOR** | Focus visibility | Search overlay input suppresses the focus ring; it is the only control without one | M3-E08, M3-A03; WCAG 2.4.7 | `surfaces.css:43-45` (`.search-dialog__input:focus-visible{outline:none}`, later sheet than `views.css:54-58`); live computed outline while focused = `none` (`a11y3.json → dialogTrap.searchOpened`) | expected: 2 px ring on every control (as all other stops); actual none | delete that override (keep `views.css` rule) or provide an equivalent container focus style |
| **U6-05** | **MAJOR** | 200 % zoom | Compact shell overflows horizontally at 200 % and bottom-nav labels clip | M3-A08, M3-L05; WCAG 1.4.4/1.4.10 | §3.6 (`195×422`: doc scrollWidth 215 vs 195; labels scrollW 45/48 > clientW 39) | expected: reflow, no 2-D scrolling, labels visible up to 2× (may wrap); actual 20 px overflow + truncated labels | fix min-widths/allow label wrap at narrow widths; retest 200 %/300 % |
| **U6-06** | **MAJOR** | Hidden focusable content | Auto-hidden manga HUD keeps 11 controls tabbable & exposed to AT (opacity only) | M3-A03, M3-E08; WCAG 2.4.3/2.4.7 | `reader_manga.css:273-277`; `reader_manga.js:271,287`; live: `opacity 0`, `visibility visible`, `focusableCount 11`, `focusWorksWhileHidden true`, no `inert`/`aria-hidden` | expected hidden ⇒ removed from tab order/AT; actual invisible focus targets | on HUD hide add `inert` (or `visibility:hidden` after transition + `aria-hidden="true"`), restore on show; keep focus out of HUD |
| **U6-07** | **MAJOR** | Snackbar a11y | Actionable snackbars auto-dismiss after 4 s | M3-A07, M3-CO22 | `shell.js:599-606` (`duration: options.duration ?? (error?6000:4000)`), `components.js:566-570` timer independent of action; live: action present at 60 ms, gone at 4.3 s (`a11y.json → aria.snackbar*`, `a11y2.json → snackbar.actionable.presentAfter4300ms=false`) | expected: no auto-dismiss if action (or ≥10 s + inline feedback); actual 4 s | when `actionLabel` present set `duration: 0`/persist until action/short inline-only fallback; keep host aria-live |
| **U6-08** | **MAJOR** | Motion language | No M3 Expressive spring system nor Table MO-1 fallback; custom 120/160/240 ms vocabulary and 2/6 official easing curves | M3-MO01/02/03/04/05/06/10/13 | `tokens.css:341-358`; `anim.rs:19-56`; computed values §2.3; no spring hits in repo | expected springs or official conversion table per scheme; actual custom legacy-ish scheme | add motion theme layer with spring/effects tokens (MO-1 fallbacks), map components; document scheme choice |
| **U6-09** | **MAJOR** | Reduced motion (JS) | Manga camera fling/pan/zoom physics and virtual-grid smooth focus scroll ignore `prefers-reduced-motion` | M3-MO08, M3-A09; WCAG 2.3.3 | `reader_manga.js:51-70,300-306,543` (no `matchMedia` in file); `virtual-grid.js:199-206` (`behavior:"smooth"`, 240 ms) | expected reduce ⇒ no momentum/animated transform/instant scroll; actual animations run | gate on `matchMedia(reduce)` (+`change` listener); fling no-op/settle, `behavior:"instant"` |
| **U6-10** | **MAJOR** | Dialog focus restore | Account-switch dialog returns focus to `<body>` after Esc/Cancel instead of invoker | M3-A04; WCAG 2.4.3 | `components.js:436-473` restores only for `[data-dialog-open]`; dialog opened from menu item (`shell.js:557-563`); live `afterEscape`/`afterCancel` = `body` (`a11y2/a11y3`) | expected focus back to invoker (account menu / button); actual lost | record invoker in `openAccountSwitcher`/`openDialog` and restore on `close`; or open switch dialog from a real trigger with `data-dialog-open` variant |
| **U6-11** | MINOR | Route motion | No view transitions at all — hard cuts on every navigation | M3-MO09, M3-MO07 | §2.3 last row; `app.js:401-468`; `motion.json → routes.*.during/settled = []` | expected fade/shared-axis or skeleton continuity; actual jump cut | add short fade (or fade-through) class on view root, reduced-motion aware |
| **U6-12** | MINOR | Overlay exits | Dialogs/sheets have no exit animation (instant), enter 240 ms < M3 enter (400–500 ms) | M3-MO07 | `components.css:323-369`; computed enter 240 ms; close via `.close()` | expected shorter-but-present accelerate exit, area-scaled enter; actual instant close/too-fast enter | add closing animation (accelerate, ~150–200 ms, reduced-motion gated); raise enter duration |
| **U6-13** | MINOR | PaletteMotion | Engine interpolation path never runs (fresh engine per mount snaps; settings animate:false); visible crossfade is blanket 160 ms **linear** CSS transition on all descendants; no reverse crossfade on leave | M3-MO02/MO13; spec §B.1.1 | §2.5; `series.js:40-48`, `settings.js:102-120`, `anim.rs:169-187`, `components.css:403-409`, `wasm-client.js:208-219`; live samples jump in one frame, `.series-hero` transition `0.16s linear` | expected smooth 160 ms standard/expressive crossfade tied to work changes; actual snap engine + linear CSS blanket | reuse engine across series/work changes (retarget) or scoped overlay crossfade with official curve; add reverse on dispose |
| **U6-14** | MINOR | Motion tokens | Undefined `--md-sys-motion-ease` used 4× in reader CSS (fallback works); `--md-sys-motion-long` unused; manga HUD hard-codes 180/260 ms `ease` | M3-MO06/MO13 | `reader.css:122,327,372-374`; `tokens.css:348`; `reader_manga.css:190,276` | expected one coherent token set; actual drift | fix token names, delete/consume long, tokenise reader timings |
| **U6-15** | MINOR | Tooltips | Icon-only controls have accessible names but no tooltip on hover **or** focus (no `title`, no tooltip element/`aria-describedby`) | M3-A06, M3-CO25 | `index.html:120-141`; `reader_manga.js:91-111`; `grep title` in views → none on icon buttons; `desktop-light-*` shots show no tooltip | expected web tooltip describing action on hover+focus; actual none | add CSS/ARIA tooltip (or at least `title` for pointer + visually-hidden/aria-describedby text on focus) |
| **U6-16** | MINOR | ARIA tabs (admin, static) | `role=tablist` with `role=tab` children but `aria-pressed` instead of `aria-selected`, no roving tabindex/arrow keys, panels lack `aria-labelledby` | M3-A03/A14; WCAG 1.3.1/2.1.1 | `admin.js:54-88` (static audit); admin shot `desktop-light-admin.png` | expected tab pattern; actual pressed-button chips with tab roles | use `aria-selected`, roving tabindex + Arrow/Home/End, panel `aria-labelledby`, or drop tab roles and keep toggle-button semantics |
| **U6-17** | MINOR | Search ARIA pattern | Input lacks `role=combobox`/`aria-expanded`/`aria-autocomplete`; options are tabbable buttons inside `role=listbox` (extra tab stops) | M3-A05/A14; WCAG 4.1.2 | `index.html:238-258`, `search.js:64-125,269`; live `options tabindex=null` (`a11y.json → searchResults`); `aria-activedescendant` works | expected combobox+listbox (or a documented alternative); actual partial listbox with tab stops | add combobox semantics (`role=combobox aria-expanded aria-controls aria-autocomplete=list`) and `tabindex=-1` on options; keep activedescendant |
| **U6-18** | MINOR | Manga menus | Custom manga menus (⋯ overflow, mode) never move focus into the menu and have no arrow-key navigation (items tabbable) | M3-A04 | `reader_manga.js:430-433,466,474-477`; live menu focus stays on trigger (`a11y3 → manga.menu.active`) | expected focus first item, arrows/Escape; actual no focus management | reuse `components.openMenu` (focus/first/arrows/Escape) instead of the local minimal openMenu |
| **U6-19** | MINOR | Grid ARIA | `role=grid` with `role=gridcell` on `<a>` and no `role=row`; grid container and card links are both tab stops | M3-A05; WCAG 1.3.1 | `virtual-grid.js:39-40,153`; `library.js:221`; live `tabindex=0`, cells are links | expected grid→row→gridcell or plain list of links; actual mixed semantics + double stops | either implement row semantics + roving tabindex (container only when using arrows), or drop `role=grid` and use list/listitem with links |
| **U6-20** | MINOR | Selection cues | Library filter chips show selection by colour only — CSS check icon exists but is never rendered | M3-A10; WCAG 1.4.1 | `library.js:206-217` (no check element); `components.css:242-243` unused; live `check:false` for pressed “All” | expected ≥2 cues (check/shape); actual colour only | render `.filter-chip__check` span in chip markup (as admin/series chips may) |
| **U6-21** | MINOR | Form errors | Errors are announced (`role=alert`) and focus is moved for login submit errors, but fields have no `aria-invalid`/`aria-describedby` association; empty-submit does not focus a field | M3-A? / WCAG 3.3.1/1.3.1 | `auth.js:48-60,120-130,206-228`; live empty submit: error text + `role=alert`, inputs `aria-invalid=null`, focus stayed main | expected programmatic association; actual alert-only | set `aria-invalid`/`aria-describedby` on failing fields, focus first invalid field |
| **U6-22** | MINOR | Search label | Search input’s only label is the placeholder (no `<label>`/`aria-label`) | M3-CO19/WCAG 3.3.2 | `index.html:238-249`; live input labels `[]`, AX name falls back to placeholder | expected persistent accessible label; actual placeholder | add `aria-label="Search the library"` (or visible label) matching hint |
| **U6-23** | MINOR | Non-text contrast | Control boundaries using `outline-variant` are 1.42–1.99:1 (<3:1): search pill, unselected chip borders, appbar/divider borders; cards share page tone (1.13:1 light / 1.14:1 dark) | M3-A02/M3-C07; WCAG 1.4.11 | §3.5; `tokens.css` values; `surfaces.css:28-45`; live `.search-pill` 1.33 (light)/1.74 (dark) | expected ≥3:1 for control boundaries; actual ~1.5–2.0 | use `outline` (3:1+) for interactive boundaries; leave `outline-variant` for decorative dividers (U2 sign-off) |
| **U6-24** | MINOR | Page titles | Series/work detail pages title “Title · Luthesca”; reader pages “Reader · Luthesca” (route static title overwrites view `ctx.setTitle`) | WCAG 2.4.2 | `router.js:199-205`, `app.js:451-455`; live titles per route (`a11y.json → routes.*.structure.title`) | expected “The Lantern Sea Vol. 2 · Luthesca”; actual generic | make route title a function returning work/chapter title, or skip router overwrite when view already set a title |
| **U6-25** | MINOR | Headings | Manga reader has no `<h1>`/heading for the work (title is a styled `<span>`); all other routes have one | WCAG 1.3.1/2.4.6 (informative) | `reader_manga.js:92,277`; live `h1: []` (only hidden fatal h1 in DOM) | expected one h1 naming the work; actual none | render the work title as `<h1 class="manga-reader__title">` (or `<h2>` if the reader is nested) |
| **U6-26** | MINOR | `aria-expanded` misuse | Dialog triggers get `aria-expanded` (semantics for expandable regions) instead of `aria-haspopup="dialog"` | M3-A14 | `components.js:436-451`; `index.html` search trigger correctly uses `aria-haspopup="dialog"` | expected haspopup; actual expanded | switch to `aria-haspopup="dialog"` and drop expanded sync for dialog triggers |
| **U6-27** | NIT | Snackbar/boot semantics | Boot splash uses `role=status` (not `progressbar`/loading semantics); boot-splash is a loading indicator per M3-CO27 — acceptable simplification | M3-CO27 | `index.html:268-271` | expected loading semantics | optionally add `role=progressbar`/`aria-label="Loading Luthesca"` and `aria-busy` on shell |
| **U6-28** | NIT | Nav list roles | `role="list"` containers (`nav-drawer-list`, `nav-rail-list`, `nav-bottom-list`) contain non-`listitem` links/buttons; some ATs may not announce counts | ARIA list pattern | `index.html:79,102,165`; `shell.js:200-259` renders anchors/buttons directly | expected listitem children or no list role | drop `role="list"` (nav links are sufficient) or add `role="listitem"` wrappers |
| **U6-N1** | NIT | Rapid interaction | No modified rapid-click curve for buttons/split morph (M3-MO12) | M3-MO12 | §2.3 | — | low priority |
| **U6-N2** | NIT | Reduced-motion live update | WASM theme engine reduce flag set once at creation; OS setting changes while a series view is open need re-mount | M3-MO08 | `wasm-client.js:69`, `anim.rs:148-150` | — | add `matchMedia` change listener calling `setReduceMotion` |
| **U6-N3** | NIT | Skip-link initial focus | Router focuses `#main-content` after every navigation, so a plain first Tab starts in content and the skip link is only reachable via Shift+Tab/body focus (equivalent effect achieved, but the link’s advertised mechanism is bypassed) | M3-A? / WCAG 2.4.1 | `app.js:452`, `shell.js:630-633`; skip link itself PASSes explicit test | — | acceptable SPA pattern; document it; optional: don’t focus main on first load only |
| **U6-N4** | NIT | Type-scale units | Type scale authored in px → user browser font-size preference does not scale text (browser zoom works) | WCAG 1.4.4 (via zoom only) | `tokens.css:199-...` (`px` values) | — | consider `rem` for text tokens (U3 owner) |
| **U6-N5** | NIT | Focus-opacity convention | `--md-sys-state-focus-opacity: 0.12` vs M3 0.10 (official web tokens ship 0.12; record convention) | M3-E05 | `tokens.css:382` | — | record in U3 state-layer audit |

---

## 5. Dev-environment / harness notes (for reproducibility)

```sh
# all U6 probes (read-only; writes only .nix-state/audit-motion-a11y/)
export XDG_CACHE_HOME="$PWD/.nix-cache" XDG_STATE_HOME="$PWD/.nix-state"
nix develop -c node .nix-state/audit-motion-a11y/probe-motion.mjs   # motion.json  + shots/
nix develop -c node .nix-state/audit-motion-a11y/probe-a11y.mjs     # a11y.json    (routes, targets, contrast, focus, overlays)
nix develop -c node .nix-state/audit-motion-a11y/probe-a11y2.mjs    # a11y2.json   (AX tree, landmarks, auth, zoom, dark)
nix develop -c node .nix-state/audit-motion-a11y/probe-a11y3.mjs    # a11y3.json   (skip, HUD, dialog trap, non-text contrast, nav sizes)
```
Probes use an isolated Chromium profile + `auditor-motion` cached session (`.nix-state/audit-motion-a11y/session-auditor-motion.json`); never log in as `admin` while U0 captures run.

---

## 6. PASS list (audited & compliant)

| # | PASS area | Evidence |
|---|---|---|
| P1 | **Text contrast** 4.5:1 / 3:1 large — 0 failures across 60 text elements per theme on all tested routes; static token matrix passes in both themes | §3.5; `a11y.json → routes.*.contrast`, `a11y2.json → dark`; `tokens-static.json` |
| P2 | **Keyboard focus ring** — 2 px solid `primary`, 2 px offset on all keyboard-focused controls; measured light `rgb(103,80,164)`, dark `rgb(208,188,255)`; contrast 6.08:1 light / 10.91:1 dark (≥3:1) | `a11y.json → focus.tabOrder` (15/15), `a11y3`/`a11y4` outline traces; static ratio table |
| P3 | **Skip link** present, focusable (154×44), visibly slides in on focus (`top:16px`), target `#main-content` exists and receives focus; `Enter` sets `#main-content` | `a11y3.json → skip` |
| P4 | **Landmarks/headings at compact/medium**: bottom-nav `<nav>` / rail `<nav>` + `banner` + `main`; h1→h2→h3 order; `lang="en"`; per-route titles for home/library/collections/history/settings; no duplicate ids | `a11y2.json → landmarks`, `ax.home` |
| P5 | **Account/overflow menus (header)**: `role=menu` + label, `role=menuitem` (tabindex −1), first-item focus on open, ArrowUp/Down + j/k + Home/End, Escape closes and restores trigger focus, `aria-expanded` synced, `aria-haspopup=menu`+`aria-controls` | `components.js:184-409`; live `a11y.json → overlays.menu*`, `a11y2.json → ax.menu` |
| P6 | **Native dialogs**: `role=dialog`, accessible name via `aria-labelledby`, `:modal` true, initial focus on first interactive element, Esc closes, native focus containment (Tab cycles; one headless browser-chrome stop noted), search dialog restores focus to its pill invoker | `a11y2/a11y3` dialog traces; `components.js:490-508` |
| P7 | **Search overlay keyboard**: `/` and Ctrl/Cmd-K open, input auto-focus, ↑/↓/j/k + Home/End move `aria-activedescendant`/`aria-selected`, Enter opens, Esc closes, `role=status` result count | `search.js:104-246`; live `a11y.json → searchResults/searchAfterArrow/searchAfterEscape` |
| P8 | **Novel reader semantics**: HUD `role=toolbar` labelled; buttons `aria-label`/`aria-pressed`; prose `role=document tabindex=0 aria-label="Chapter text"`; page indicator `aria-live`; chapter nav landmark labelled; TOC/settings `<dialog>` labelled + close affordances; 3 px focus-visible ring; reading presets `aria-pressed` | `reader_novel.js:147-188`, `reader_novel_chrome.js:63-211`; `a11y2.json → patterns.novel*` |
| P9 | **Manga reader keyboard + semantics**: comprehensive shortcuts (arrows/h/j/k/space/Home/End/d/w/t/f/+/−/0/[/]), stage `role=region` labelled + focusable with visible ring, tap zones `aria-hidden`, scrubber labelled + `aria-valuetext`, night/text toggles `aria-pressed`, prefetch/status live region | `reader_manga.js:83-111,483-501`; live `a11y2/a11y3` (keyboard path) |
| P10 | **Progress indicators**: `role=progressbar` + `aria-label` + min/max/now; determinate updates `aria-valuenow`/`aria-valuetext`; indeterminate omits `aria-valuenow`; reduced motion freezes all loops | `index.html:83-135`, `ui.js:121-250`, `components.js:635-666`; `motion.json → reduced` |
| P11 | **Snackbar live region**: host `role=status aria-live=polite aria-atomic=true`; message announced without moving focus (focus stayed `#main-content`); no focus trap; action labelled | `index.html:266`, `components.js:511-526`; `a11y.json → aria.snackbar`, `a11y2.json → snackbar` |
| P12 | **Reduced-motion CSS matrix complete**: every declared token transition/loop collapses to `none/0s` under emulation; menus appear instantly and static; progress freezes; snackbar exit instant; paged-reader transform off; smooth-scroll off; palette crossfade off | §2.4 (`motion.json → reduced.*`); source overrides listed |
| P13 | **No overlong/jank-prone motion**: max non-loop transition = 260 ms; loops only for indeterminate/skeleton; `will-change` only on reader layers; no parallax/scroll-linked effects | §2.3 |
| P14 | **Shape morph present & reduced-motion aware**: split-button inner radius 4→12 px, chevron 180° rotate, both tokenised + neutralised under reduce | `components.css:102-150,428-434` |
| P15 | **Forms (auth) labelled**: visible `<label for>`, autocomplete, password hints via `aria-describedby`, error box `role=alert`; error messages human-readable | `auth.js:26-60,120-130`; `a11y2.json → auth.login` |
| P16 | **State models wired**: nav `aria-current="page"`, filter/theme/preset buttons `aria-pressed`, dialog/split triggers `aria-expanded`+`aria-controls`, listbox options `aria-selected`, `aria-haspopup` present | `shell.js`, `library.js`, `components.js`; live AX/menu/dialog snapshots |
| P17 | **Touch target PASS subset**: search pill 48 h, compact bottom-nav items 91×64, medium rail items 74×64, nav drawer items 48 h | §3.2 |
| P18 | **200 % zoom on login + desktop** (195×422 login: no overflow/clip; 720×450 desktop: no overflow, rail nav at medium) | `a11y2.json → zoom` |
| P19 | **No gesture-only dead ends for page turns**: tap zones/swipe have keyboard arrows and tactile HUD buttons (buttons currently blocked by U6-01 but keyboard path works); no pull-to-refresh gesture to accommodate | `reader_manga.js` keymap; `a11y2.json → reader.mangaKeys` |
| P20 | **No duplicate ids**, **no SVG missing aria-hidden in practice** (sprite + icons all `aria-hidden`; the apparent 2 unhidden SVGs are inside `aria-hidden` parents; SVG sweep = 0), images decorative with `alt=""` when labelled by parent link | `a11y.json/a11y2.json → structure/ax`, `svgs.unhidden: []` |
| P21 | **Focus is moved to `#main-content` after route changes** (SPA focus management), `tabindex=-1` + programmatic focus; document titles update for 5 routes | `app.js:451-455`, `shell.js:630-633` |
| P22 | **RBAC/route guards behave** (auditor redirect from `/admin` with informative snackbar) — verified inadvertently while probing | `motion.json → rbac`, `rbac.adminTabs=false` |

---

## 7. Uncertainties & cross-audit overlaps

1. **Admin console (`/admin`) was not live-probed** (RBAC + session-etiquette); U6-16/U6-25 tabs semantics and dialog focus are source-verified, and visual evidence is `docs/ui-audit/screenshots/desktop-light-admin.png`. If the lead can grant one coordinated read-only admin session, re-run `probe-a11y2`/`probe-a11y3` against `/admin` to confirm the tab-pattern findings live.
2. **`aria-modal` focus containment** in headless Chromium: a transient `body` stop occurred when tabbing past the last dialog control; this is likely browser-chrome focus (headless artifact) rather than an app defect — flagged as PARTIAL, not a finding by itself.
3. **U6-23 (non-text boundaries)** overlaps **U2 (color roles/contrast)** and **U3 (elevation/state layers)**: the fix needs an `outline` vs `outline-variant` role change and surface-tone decisions owned by U2/U3; U6 only records the WCAG 1.4.11 measurement.
4. **M3 Expressive applicability**: the app self-describes as “M3 Expressive”; if the lead decides Tier-1-only adoption (checklist §11-D), U6-08/U6-MOT-01/02 remain non-compliant with the *claimed* tier but M3 baseline would accept the curves/durations as “legacy” only if they matched M3-MO04/05 pairs (they do not). No motion items are fixable by docs alone.
5. **Manga camera physics** (U6-09) is a T5.2 implementation detail; reduced-motion gating is required regardless of M3 spec level.
6. **Touch targets**: M3 48 dp is stricter than WCAG 2.2 AA (24 px) / 2.5.8; the finding is M3-mandatory, and the root token (`44 px`) is a deliberate blueprint deviation (`InitialIMPL.md` §B.1.3) — the audit records it as an M3 violation, not a WCAG failure.
7. **Palette crossfade contrast during transition**: `.palette-motion` transitions all descendant colours for 160 ms; transient intermediate colour pairs were not contrast-checked frame-by-frame (U2 may want to sample mid-transition).
8. **Working tree is not frozen during this audit.** All findings and measurements above are against **HEAD `95a0dc8`**. While this audit ran, another agent began applying **uncommitted** fixes in the working tree (`git status` shows modified `web/css/layout.css`, `surfaces.css`, `shell.css`, `views.css`, `index.html`, `web/js/views/{admin,library,search,series,ui,virtual-grid}.js`; comments cite U2/U4/U5 review IDs). Those edits are **not part of this audit and were not authored by U6**. The table below (§7.1) records which U6 findings they appear to address so the lead can re-verify after the fixes are committed/reviewed; severities in §4 remain valid for the audited HEAD.

### 7.1 Post-audit working-tree fix status (uncommitted, not audited)

| Finding | Working-tree status hint (from `git diff` at audit end) | Re-verify |
|---|---|---|
| U6-03 (nav landmark at large+) | `index.html` drawer wrapper `<aside>` → `<nav>`; `layout.css` retires the 240 px drawer at ≥1200 in favour of a collapsed rail and an expanded rail at ≥1600 (single `nav` landmark at every width per the new U5 nav policy) | after commit: AX nav landmarks = 1 at 390/900/1440/1680 |
| U6-04 (search focus ring) | `surfaces.css` `.search-dialog__input:focus-visible` now `outline: 2px solid primary; outline-offset:-2px` | focused search input computed outline ≠ none |
| U6-16 (admin tabs ARIA) | `admin.js` now uses `role=tab` + `aria-selected` + roving `tabindex` + Arrow/Home/End + `aria-labelledby` panels + check icon | keyboard cycle + AX selected state on /admin (needs admin session) |
| U6-17 (search combobox) | `search.js` options get `tabindex=-1`, input gets `aria-expanded` and initial `aria-activedescendant` (still no explicit `role=combobox`/`aria-autocomplete` in the diff → partially addressed) | re-check input role/expanded |
| U6-19 (grid semantics) | grid label changes to “Library works” + visually-hidden keyboard help; row roles not added in the diff → partially addressed | AX grid/row/gridcell tree |
| U6-20 (chip 2nd cue) | `library.js` appends `svg("check","filter-chip__check")` + label span; CSS shows it when `aria-pressed=true` | hc/grayscale screenshot |
| U6-23 (non-text boundaries) | `surfaces.css` search/text-field/toolbar borders `outline-variant` → `outline` (search pill is in `shell.css`; not all borders changed — partial) | re-run non-text contrast sweep |
| U6-28 (nav list roles) | `index.html` removes `role="list"` from nav destination containers | AX/ARIA review |
| (positive) loading a11y | `ui.js` `loadingSkeletonGrid` gains an optional labelled `role=progressbar`; library/home pass purpose labels | PASS-adjacent |
| Not addressed in the diff seen | U6-01 (manga HUD data-mode bug), U6-02 (target tokens 44/36), U6-05 (200 % overflow), U6-06 (hidden HUD focus), U6-07 (snackbar persist), U6-08/U6-09 (M3 Expressive motion, reduced-motion JS gaps), U6-10 (dialog restore), U6-15 (tooltips), U6-18 (manga menus), U6-21/22/24/25/26 (form errors, search label, page titles, manga h1, haspopup) | still expected open on the new tree |

9. Screenshots from U0 are niri/Wayland captures with `device_scale_factor 1.25` and one Chrome “Save password?” bubble overlaying `desktop-light-home.png` (browser UI, not app UI); measurements here were taken from the headless viewport, not from those PNGs.

---

## 8. Source index (key references)

* Motion tokens/reduced motion: `web/css/tokens.css:341-358,479-499`; `crates/luthesca-theme/src/anim.rs:19-227`; `crates/luthesca-wasm/src/theme.rs:270-311`.
* Motion usage: `web/css/components.css:35,54,128,145,183,211,233,254,266,285,299,308,312,325,335,348,355,383,387-389,403-409,420-434`; `layout.css:26,530,777-785`; `shell.css:155`; `surfaces.css:493,506-512,524,574-583`; `reader.css:119-123,327,371-375,707-714`; `reader_manga.css:190,273-277,333-339`.
* Motion JS: `web/js/components.js:53-58,566-591`; `web/js/views/wasm-client.js:28,69,106-133,180-231`; `web/js/views/series.js:40-48`; `web/js/views/settings.js:102-120`; `web/js/views/virtual-grid.js:185-206`; `web/js/reader_manga.js:51-70,300-306,443-480,543`; `web/js/app.js:401-468`.
* A11y structure: `web/index.html:25,67-167,170-286`; `web/js/shell.js:200-313,436-473,599-606,630-660`; `web/js/components.js:184-508,511-591,635-666`; `web/js/router.js:199-205`; `web/js/views/{search,library,admin,auth,series}.js`; `web/js/reader_{manga,novel,novel_chrome}.js`; `web/css/{components,layout,surfaces,views,shell,reader,reader_manga}.css`.
* Checklist/spec: `docs/ui-audit/m3-checklist.md` §7 (M3-MO), §10 (M3-A), §12 (protocol), §13 (top-risk); `InitialIMPL.md` §B.1.1–B.1.4.
