# U3 — Typography, Shape & Elevation Audit (M3 / M3 Expressive)

**Audit ID:** U3 (shared task `task-25`) · **Auditor:** audit-type-shape · **Repo:** Luthesca @ `95a0dc8`
**Checklist source:** [`docs/ui-audit/m3-checklist.md`](m3-checklist.md) (U1, M3 content build `2026-12-01_23-50-07`; sources in [`sources.json`](sources.json))
**Scope:** M3-T01…T12 (typography), M3-S01…S09 (shape), M3-E01…E11 (elevation & state layers), plus the shape/type/elevation portions of M3-CO02/03/09/11/12/13/14/15/16/18/19/20/22/24, M3-A01/A02/A08.
**Read-only:** no app source was modified. Scratch measurements/screenshots: `.nix-state/audit-type-shape/` (gitignored). No git add/commit.

## 0. Method, environment, and evidence

| Item | Value |
|:--|:--|
| Live app | demo server `http://127.0.0.1:8899` (state `.nix-state/ui-audit/state.json`), account `auditor` (user role; admin console unavailable to it) |
| Browser | headless Chromium 154.0.8037.97 from the repo devShell (`nix develop -c node …`), CDP over `web/tests/audit-support.mjs`; deviceScaleFactor 1 |
| Probe passes | `.nix-state/audit-type-shape/measure.mjs` (computed styles, forced pseudo-states, token declarations, radii/shadows, reader/measure, 19 screenshots), `extra.mjs` (transitions-disabled state matrix, focus rings, series/search/manga, reduced motion, font availability), `micro.mjs` (CSS.supports + invalid-at-computed-value-time proof), `final.mjs` (per-auditor account `auditor-type`, compact 390×844 manga HUD confirmation) |
| Raw data | `.nix-state/audit-type-shape/measurements.json`, `extra.json`, `micro.json`, `final.json` |
| Screenshots | `.nix-state/audit-type-shape/shots/*.png` (gallery + app states, dark/light, mobile, overlays, readers); U0's `docs/ui-audit/screenshots/` matrix was not yet populated when this audit was written — see §5 |
| Specs targeted | Baseline M3 **plus** the M3 Expressive additions the app claims in `InitialIMPL.md` §B.1.2 and `web/css/tokens.css` (header "Material 3 Expressive design tokens"). Where baseline and expressive differ, the adopted tier is recorded with the finding. |
| State-layer opacities | App targets the **official Material Web v0.192 token convention** (focus/pressed **0.12**) rather than the live M3 spec text (**0.10**). This is the documented divergence M3-E05 asks the auditor to record (§3.4). |

**Severity legend:** BLOCKER = unusable/inaccessible core flow · MAJOR = clear MUST violation with visible/user impact · MINOR = spec deviation with limited impact · NIT = cosmetic/token hygiene. “PASS” items are listed in §4.

**Counts:** BLOCKER **0** · MAJOR **4** · MINOR **15** · NIT **3** → **22 findings**.

### Top 10 issues (ranked)

| # | ID | Severity | Finding |
|--:|:--|:--|:--|
| 1 | U3-14 | MAJOR | State layers are **broken** app-wide: `color-mix()` receives unitless decimals (`0.08`) as percentages → declaration is invalid at computed-value time → background snaps to `transparent`. Filled buttons, split buttons, icon buttons, menu items and chips have **no working hover/pressed/focus layers**; filled buttons/split buttons **lose their fill on hover**. 10 broken declarations in `components.css`. |
| 2 | U3-01 | MAJOR | All 15 type-scale roles are **px, not rem** (M3-T04 MUST): root-font-size scaling has zero effect (24px stays 24px at root 32px), so user/browser font scaling cannot enlarge UI text (M3-T10). |
| 3 | U3-17 | MAJOR | Component elevation levels systematically wrong (M3-E02 MUST): dialog **5** (expected 3), modal sheet **3** (expected 1), floating toolbar **3** (expected 2), reader settings dialog **4** (expected 3), reader HUD **3** (expected 2); shadows and tonal surfaces disagree (e.g. dialog tonal level 3 + shadow level 5). |
| 4 | U3-16 | MAJOR | Keyboard focus ring missing on text input: `.search-dialog__input` (`outline:none` in `surfaces.css` wins over the `views.css` ring because of stylesheet order) and `.novel-search__input` (`reader.css`). Forced `:focus-visible` → `outline-style: none`. M3-E08. |
| 5 | U3-03 | MINOR | Tracking not applied where `font:` shorthand is used without `letter-spacing`: components inherit body-large 0.5px instead of their role tracking (drawer item label-large 0.5 vs 0.1; settings card title-medium 0.5 vs 0.15; body-small 0.5 vs 0.4 …), and some tracking is hard-coded off-token (menu shortcut 0.72px; split-button 0.1px for roles needing 0.5/0.15). |
| 6 | U3-04 | MINOR | Role-mapping misses: navigation-rail label uses **label-small 11px** (M3 rail uses label-medium 12px), search-overlay query text uses **title-medium 500** instead of body-large 400, reader chrome uses non-scale sizes 13/15/18/22/26px and weight 600. |
| 7 | U3-05 | MINOR | Reading measure **68ch** default (`612px ≈ 66.7ch`) and preset slider up to 80ch — M3-T06/L06 recommends 40–60 characters per line. |
| 8 | U3-12 | MINOR | Navigation-rail active indicator shape does not follow M3: whole 64px-tall item gets a 16px-radius background instead of a 56×32 full-radius indicator behind the icon (M3-CO16). |
| 9 | U3-10 | MINOR | Snackbar corner radius **16px** vs M3 baseline **4px** (M3-S03/CO22): mixing expressive/baseline metrics without a recorded spec tier. |
| 10 | U3-06 | MINOR | No font assets are shipped; declared families (Inter, Overused Grotesk, Literata, Atkinson/OpenDyslexic …) all fall back to system fonts — the “Dyslexic” reader font resolves to a plain sans. M3-T08; reading-preset feature promise not met in practice. |

---

## 1. Typography

### 1.1 Declared type scale vs M3 Table T-1 (measured from CSSOM)

All values below were read with `getComputedStyle(document.documentElement).getPropertyValue(...)` (`tokens.css:188-339`). “Composite” = the `font:` shorthand token exists.

| Role | Declared size / line-height / weight / tracking | Expected (M3 Table T-1, v0.192) | Numeric match | Unit (M3-T04) | Composite token |
|:--|:--|:--|:--|:--|:--|
| display-large | 57px / 64px / 400 / −0.25px | 3.5625rem (57px) / 4rem (64px) / 400 / −0.015625rem (−0.25px) | ✅ | ❌ px | ✅ |
| display-medium | 45px / 52px / 400 / 0px | 2.8125rem / 3.25rem / 400 / 0 | ✅ | ❌ px | ✅ |
| display-small | 36px / 44px / 400 / 0px | 2.25rem / 2.75rem / 400 / 0 | ✅ | ❌ px | ✅ |
| headline-large | 32px / 40px / 400 / 0px | 2rem / 2.5rem / 400 / 0 | ✅ | ❌ px | ❌ **missing** |
| headline-medium | 28px / 36px / 400 / 0px | 1.75rem / 2.25rem / 400 / 0 | ✅ | ❌ px | ✅ |
| headline-small | 24px / 32px / 400 / 0px | 1.5rem / 2rem / 400 / 0 | ✅ | ❌ px | ✅ |
| title-large | 22px / 28px / 400 / 0px | 1.375rem / 1.75rem / 400 / 0 | ✅ | ❌ px | ✅ |
| title-medium | 16px / 24px / 500 / 0.15px | 1rem / 1.5rem / 500 / 0.009375rem (0.15px) | ✅ | ❌ px | ✅ |
| title-small | 14px / 20px / 500 / 0.1px | 0.875rem / 1.25rem / 500 / 0.00625rem (0.1px) | ✅ | ❌ px | ✅ |
| body-large | 16px / 24px / 400 / 0.5px | 1rem / 1.5rem / 400 / 0.03125rem (0.5px) | ✅ | ❌ px | ✅ |
| body-medium | 14px / 20px / 400 / 0.25px | 0.875rem / 1.25rem / 400 / 0.015625rem (0.25px) | ✅ | ❌ px | ✅ |
| body-small | 12px / 16px / 400 / 0.4px | 0.75rem / 1rem / 400 / 0.025rem (0.4px) | ✅ | ❌ px | ✅ |
| label-large | 14px / 20px / 500 / 0.1px | 0.875rem / 1.25rem / 500 / 0.00625rem (0.1px) | ✅ | ❌ px | ✅ |
| label-medium | 12px / 16px / 500 / 0.5px | 0.75rem / 1rem / 500 / 0.03125rem (0.5px) | ✅ | ❌ px | ✅ |
| label-small | 11px / 16px / 500 / 0.5px | 0.6875rem / 1rem / 500 / 0.03125rem (0.5px) | ✅ | ❌ px | ✅ |

Verdicts at token level: **M3-T02 PASS**, **M3-T03 weight/tracking values PASS**, **M3-T05 line-heights PASS**, **M3-T04 FAIL (px)**, **M3-T01 PARTIAL** (14/15 composites; expressive emphasized set absent). No emphasized styles are used by default → **M3-T09 PASS**.

### 1.2 Findings — typography

#### U3-01 · MAJOR · Type-scale tokens are px, not rem (M3-T04 MUST; M3-T10 SHOULD)
- **Evidence:** `web/css/tokens.css:201-274` — every `*-size`, `*-line-height`, `*-tracking` token is `px` (e.g. `--md-sys-typescale-body-large-size: 16px`). Computed test (`extra`/`measurements.textScale`): with `document.documentElement.style.fontSize = "32px"`, `.page-title` stays 28px, `.settings-card__title` 16px, `.field__label` 14px, `.text-field` 16px, `.button` 14px (0% change; gallery roles 24/14/14/24/22px unchanged as well).
- **Expected:** “[Web browsers calculate the REM … SP_SIZE/16 = rem]” — official web tokens are rem (`_md-sys-typescale.scss`); enlarging the root font size must scale type (M3-T04/M3-T10; [Applying type](https://m3.material.io/styles/typography/applying-type), [_md-sys-typescale.scss](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-sys-typescale.scss)).
- **Impact:** OS/browser “larger text”/user style sheets cannot scale the UI; only page zoom does (which scales layout too). Directly undermines M3-T10/M3-A08 200 %-text support.
- **Fix:** convert all 15 roles to rem: `57px → 3.5625rem`, `64px → 4rem`, `45px → 2.8125rem`, … `0.15px → 0.009375rem`, `0.5px → 0.03125rem`, etc. Keep px only for hairlines (borders, progress tracks).

#### U3-02 · MINOR · Type-scale completeness: 15 emphasized styles absent; `headline-large` composite missing (M3-T01 MUST expressive)
- **Evidence:** `tokens.css:188-339` declares the 15 baseline per-axis sets, but only 14 `font:` composite shorthands — `--md-sys-typescale-headline-large` is missing (`tokens.css:216-219` has the per-axis tokens; shorthands at `tokens.css:277-338` skip it). No emphasized-style tokens exist anywhere in `web/css` (`grep -i emphasized` only hits motion tokens/curves).
- **Expected:** M3 Expressive type set = 15 baseline + 15 emphasized composite tokens ([Type scale & tokens](https://m3.material.io/styles/typography/type-scale-tokens)); each style “implemented as one composite token plus per-axis tokens”.
- **Nuance:** The app does **not** default anything to emphasized → M3-T09 PASS. This finding is about a claimed-Expressive token set being incomplete, not about misuse.
- **Fix:** add the missing `headline-large` shorthand (same pattern as the other 14). If the product claims the full expressive set, add the 15 `-emphasized-*` size/weight/tracking tokens (heavier weights per the official type-scale table) and use them only for deliberate states per M3-T09.

#### U3-03 · MINOR · Letter-spacing/tracking drift and inheritance (M3-T03 MUST)
- **Evidence (computed, `measurements.json`/`extra.json`):**
  - `.nav-drawer__item` → label-large but **0.5px** tracking instead of 0.1px (`layout.css:414-427`; body `letter-spacing: 0.5px` at `layout.css:38` is inherited because `font:` shorthand does not set letter-spacing).
  - `.nav-drawer__brand` → title-medium 16px but tracking 0.5 px (expected 0.15px) (`shell.css:273-279`).
  - `.settings-card__title` title-medium → 0.5px vs 0.15px; `.settings-card__subtitle`/`.field__hint` body-small → 0.5px vs 0.4px; `.info-grid dd` body-medium → 0.5px vs 0.25px (`surfaces.css:274-283`, `views.css:24-27`, `views.css:353-356`).
  - `.manga-reader__title` title-medium → 0.5px vs 0.15px (`reader_manga.css:209-215`); `.reader-toolbar__title` title-medium → 0.5px vs 0.15px (`views.css:408-415`).
  - `.menu-item__shortcut` label-medium with `letter-spacing: 0.06em` = **0.72px** vs token 0.5px (`components.css:222`).
  - `.split-button__main/trigger` hard-codes `letter-spacing: 0.1px` for every size (`components.css:127`): XS runs label-medium (expects 0.5px) and L/XL run title-medium (expects 0.15px) → both wrong.
  - `.account-pill`/`.search-dialog__input` get `normal` (0) because the UA stylesheet resets form controls' letter-spacing and no role tracking is set (`shell.css:125-138`, `surfaces.css:28-37`).
- **Expected:** tracking is part of each style token (e.g. label-medium 0.5px, title-medium 0.15px, body-small 0.4px) — M3-T03; [_md-sys-typescale.scss](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-sys-typescale.scss).
- **Fix:** pair every `font: var(--md-sys-typescale-<role>)` with `letter-spacing: var(--md-sys-typescale-<role>-tracking)` (most components already do); remove hard-coded `0.1px`/`0.06em`; optionally set `body { letter-spacing: normal }` so omissions fail visibly instead of inheriting body-large tracking.

#### U3-04 · MINOR · Role-to-component mapping misses (M3-T11 SHOULD, M3-T02 MUST)
- **Evidence (computed):**
  - Navigation rail label = **label-small 11px/16px/500** (`shell.css:220-232`); `_md-comp-navigation-rail.scss:92-95` uses **label-medium** (12px/16px/500). Measured `.nav-rail__item` 11px.
  - Search overlay query text = **title-medium 16px/500/0.15px** (`surfaces.css:28-40`); M3 search bar input text is body-large (16px/400) per official search-bar tokens/spec ([Search specs](https://m3.material.io/components/search/specs)); measured 16/24/500/tracking-normal.
  - Reader chrome bypasses the scale: `.novel-reader__title` 26px/32.5px (`reader.css:71-75`), `.novel-reader__chapter` 14/20 (`reader.css:77-81`), HUD label / chapter-nav buttons **13px/18px** (`reader.css:400-408`, `427-439`), search input **15px/22px** (`reader.css:289-297`), kicker 12/16 + 0.08em tracking (`reader.css:63-69`), TOC `font-weight: 600` (`reader.css:654-657`), status 12/16 (`reader.css:466-480`); measured 13/18, 15/22, 26/32.5, 600-weight.
- **Expected:** controls use label-large/label-medium, body text body-large/body-medium, dialog title headline-small, etc. (M3-T11; typography roles are fixed by token, M3-T02; weights are 400/500/700 — 600 is not in the M3 typeface reference).
- **Fix:** rail label → `label-medium`; search field → `body-large` (+ tracking); reader chrome 13/15px → `label-medium` (12/16) or `label-large` (14/20), drop 600 → 500/700, express all chrome sizes as role tokens.

#### U3-05 · MINOR · Reading measure exceeds M3’s 40–60 character guidance (M3-T06 SHOULD; M3-L06)
- **Evidence:** `--reading-measure: 68ch` (`tokens.css:473`); default `measure: 68` (`web/js/reader_novel_config.js:25`), slider 50–80ch default 68 (`web/js/views/settings.js:177`); engine estimates `charsPerLine = measure * 1.05` (`web/js/reader_novel_engine.js:137`). Measured on `/reader/<text work>` at 1440×900: `.novel-prose` max-inline-size **612px**, `ch` width **9.18px** → **66.7 ch per line** at 18px/1.6 serif; line-height 28.8px; first line ~56–60 glyphs depending on word breaks.
- **Expected:** “recommended line length is between 40 to 60 characters” (M3-T06; [Applying type](https://m3.material.io/styles/typography/applying-type), [Breakpoints overview](https://m3.material.io/foundations/layout/breakpoints/overview)).
- **Fix:** default `--reading-measure: 60ch` (or 56–60ch) and clamp the settings slider to 40–65ch; update `reader_novel_config.js` defaults/limits so persisted prefs match.

#### U3-06 · MINOR · No brand/plain font assets; declared families all fall back (M3-T08 SHOULD)
- **Evidence:** no `@font-face` and no font files under `web/`; CSP `font-src 'self'` (`web/index.html:10`). Font-probe in Chromium: Literata width **==** generic `serif` width (205.47), while Atkinson Hyperlegible / OpenDyslexic / Noto Sans / Inter widths **==** generic `sans-serif` width (196.56) — i.e. none of the declared faces is available; UI renders the platform `system-ui` face and the reader serif falls back to the generic serif. Host font set in this environment contains Noto CJK only.
- **Expected:** brand typeface for display/headline + plain typeface for body/label, Roboto default, declared fallback stack, fallback tested ([Fonts](https://m3.material.io/styles/typography/fonts)).
- **Impact:** the “Dyslexic” reader font family (Atkinson/OpenDyslexic stack, `tokens.css:198-199`, selected via `reader_novel_chrome.js:194`) silently becomes a normal sans — an accessibility feature that does not deliver.
- **Fix:** bundle the two named families (or at least one dyslexia-friendly face + Literata) with `@font-face`/`font-src 'self'`, or relabel presets and document fallbacks. Keep the fallback stack.

### 1.3 Component → type-role mapping (computed)

`label-large` and `title-small` are numerically identical in M3 (14/20/500/0.1px); rows marked “label-large*” were declared with the label-large token in CSS. Expected roles per M3 component tokens.

| Component / selector | Declared token | Measured (size/lh/weight/tracking) | Expected M3 role | Status |
|:--|:--|:--|:--|:--|
| `.button` (filled/tonal/outlined/text) | `label-large` | 14/20/500/0.1px | label-large | ✅ |
| `.filter-chip` | `label-large` | 14/20/500/0.1px | label-large | ✅ |
| `.menu-item` | `label-large` | 14/20/500/0.1px | label-large | ✅ |
| `.toolbar__label` | `label-large` | 14/20/500/0.1px | label-large | ✅ |
| `.snackbar__message` / `.snackbar__action` | body-medium / label-large | 14/20/400/0.25px / 14/20/500/0.1px | body-medium / label-large (`_md-comp-snackbar.scss:104-110,44-62`) | ✅ |
| `.dialog__heading` / `.dialog__body` | headline-small / body-medium | 24/32/400/0 / 14/20/400/0.25px | headline-small / body-medium (`_md-comp-dialog.scss:76-105`) | ✅ |
| `.sheet__title` | title-large | 22/28/400/0 | title-large (expressive sheet title) | ✅ |
| `.page-title` | headline-medium | 28/36/400/0 | headline (M3 page headline) | ✅ |
| `.section__title` / `.section__subtitle` | headline-small / body-medium | 24/32 / 14/20 | headline-small / body-medium | ✅ |
| `.work-card__title` / `.work-card__meta` | title-small / body-small | 14/20/500/0.1 / 12/16/400/0.4 | title-small/body-small (dense card metadata) | ✅ |
| `.bottom-nav__item` | label-medium | 12/16/500/0.5 | label-medium (`_md-comp-navigation-bar.scss:92-95`) | ✅ |
| `.nav-drawer__item` | label-large | 14/20/500/**0.5** | label-large (`_md-comp-navigation-drawer.scss:113-116`) | ⚠ tracking (U3-03) |
| `.nav-rail__item` | **label-small** | 11/16/500/0.5 | **label-medium** (`_md-comp-navigation-rail.scss:92-95`) | ❌ U3-04 |
| `.account-pill` | label-large | 14/20/500/**normal(0)** | label-large | ⚠ tracking U3-03 |
| `.search-pill` | body-large | 16/24/400/0.5 | body-large (search bar input) | ✅ |
| `.search-dialog__input` | **title-medium** | 16/24/**500**/normal | **body-large** (search input, 400) | ❌ U3-04 |
| `.search-result__title` / `__meta` | body-large / label-small | 16/24/400/normal / 11/16/500/normal | body-large / label-small | ✅ (tracking minor) |
| `.info-grid dt` / `dd` | label-medium / body-medium | 12/16/500/0.5 / 14/20/400/**0.5** | label-medium / body-medium | ⚠ tracking U3-03 |
| `.field__label` / `.field__hint` | label-large / body-small | 14/20/500/0.1 / 12/16/400/**0.5** | label-large / body-small | ⚠ hint tracking |
| `.text-field` | body-large | 16/24/400/0.5 | body-large (`_md-comp-outlined-text-field.scss:95-96`) | ✅ |
| `.data-table` / `th` | body-small / label-medium | static: 12/16/400/0.4, 12/16/500/0.5 (admin page RBAC-blocked; declared values) | body-small / label-medium | ✅ (static) |
| `.novel-prose` | custom reading surface | 18px/28.8/400/serif/0.18px | custom reading text (allowed) | ✅ (measure finding U3-05) |
| Reader chrome (title/kicker/chapter/HUD/nav) | custom px | 26/32.5, 12/16+0.96px, 14/20+0.5px, 13/18, 15/22, 600 weight | role tokens | ❌ U3-04 |
| `.manga-reader__title` / `__counter` / `__prefetch` | title-medium / label-medium / label-small | 16/24/500/**0.5** / 12/16/500/0.5 / 11/16/500/0.5 | title-medium (0.15px) / label-medium / label-small | ⚠ title tracking |

### 1.4 Reading typography / presets

| Aspect | Measured | M3/expected | Status |
|:--|:--|:--|:--|
| Prose font | Literata → Georgia → serif; actual = generic serif (Literata/Georgia absent) | brand/plain fallback declared and usable | ⚠ U3-06 |
| Prose size / line-height | 18px / 1.6 (28.8px) | custom reading text ≈1.5× is fine; 1.6 acceptable for prose | ✅ |
| Measure | 612px = **66.7ch** (default 68ch), slider 50–80 | 40–60 chars (M3-T06) | ❌ U3-05 |
| Presets | 5 presets (Warm Paper, Sepia, Soft Sage, Deep Slate, OLED Black) via `[data-reading-preset]` (`tokens.css:423-467`); prose isolates app palette | reading surfaces are app-defined; contrast checked by U2 | ✅ feature present |
| Reader “Dyslexic” family | falls back to sans (no bundled face) | dyslexia-friendly face expected by the UI label | ❌ U3-06 |
| Links in prose | `.novel-prose a` underlined + accent color (`reader.css:210-214`) | underlined, non-color cue (M3-T07) | ✅ |

---

## 2. Shape

### 2.1 Declared shape scale vs M3 10-step scale (M3-S01/S02)

| M3 step | Expected | Declared token | Declared value | Status |
|:--|--:|:--|:--|:--|
| none | 0 | `--md-sys-shape-none` | 0px | ✅ |
| extra-small | 4 | `--md-sys-shape-xs` | 4px | ✅ |
| small | 8 | `--md-sys-shape-sm` | 8px | ✅ |
| medium | 12 | `--md-sys-shape-md` | 12px | ✅ |
| large | 16 | `--md-sys-shape-lg` | 16px | ✅ |
| large-increased (Expressive) | 20 | `--md-sys-shape-lg-inc` | 20px | ✅ |
| extra-large | 28 | `--md-sys-shape-xl` | 28px | ✅ |
| extra-large-increased (Expressive) | 32 | — | **missing** | ❌ U3-07 |
| extra-extra-large (Expressive) | 48 | — | **missing** | ❌ U3-07 |
| full | 9999/full | `--md-sys-shape-full` | 9999px | ✅ |
| directional variants | top/start/end | per-corner assignments from the same tokens (no directional token names) | used correctly in split-button/sheet CSS | ✅ functionally |

Source: [Corner radius scale](https://m3.material.io/styles/shape/corner-radius-scale), [_md-sys-shape.scss](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-sys-shape.scss), M3-S01/S02.

### 2.2 Findings — shape

#### U3-07 · MINOR · Shape scale incomplete: 32px and 48px steps missing (M3-S01 MUST / Expressive)
- **Evidence:** `tokens.css:171-180` defines only 8 of the 10 M3 steps (none, xs 4, sm 8, md 12, lg 16, lg-inc 20, xl 28, full). No `32px` (extra-large-increased) or `48px` (extra-extra-large) tokens exist; radius inventory across app pages finds no 32/48 values either (all measured radii ∈ {0,4,8,12,16,20,28,9999}).
- **Expected:** 10-step scale “none 0 … extra-large-increased 32dp … extra-extra-large 48dp … full” (M3-S01; [Corner radius scale](https://m3.material.io/styles/shape/corner-radius-scale)).
- **Fix:** add `--md-sys-shape-xl-inc: 32px` and `--md-sys-shape-xxl: 48px`; use 32 for large expressive containers/feature cards if desired (current feature surfaces use 20/28).

#### U3-08 · MINOR · Nested optical roundness violated on work cards (M3-S05 SHOULD)
- **Evidence (`measurements.pages.library.nestedCard`):** `.work-card` radius **12px**, padding **8px**, `.work-card__cover` radius **8px** → inner should be outer − padding = **4px** (M3-S05 example “48 − 14 = 34”), actual 8px. `layout.css:520-545`.
- **Expected:** “inner radius = outer radius − padding” ([Corner radius scale](https://m3.material.io/styles/shape/corner-radius-scale)).
- **Fix:** `.work-card__cover { border-radius: var(--md-sys-shape-xs) }` (4px) or reduce card padding to 4px.

#### U3-09 · MINOR · Off-scale raw radii and dead/incorrect shape tokens in the readers (M3-S01/S09)
- **Evidence:**
  - `reader_manga.css:302` — compact manga HUD `border-radius: 18px` (not an M3 step; 18px ∈ (16,20)); confirmed live at 390×844: computed `.manga-reader__bottombar` radius **18px** (`final.json`; screenshot `app-reader-manga-compact-390.png`); desktop (≥600px) is 9999px.
  - `reader_manga.css:168,235` — raw `9999px` instead of `var(--md-sys-shape-full)` (same rendered value, token bypass; M3-S09); confirmed computed 9999px at 1440px and 390px.
  - `reader_manga.css:25` — `--_radius: var(--md-sys-shape-corner-extra-large, 28px)` references a **non-existent token name** and the variable is never used (dead token, no visual effect).
  - `reader.css`/`reader_manga.css` use `var(--md-sys-shape-*, px)` fallbacks (correct values) — acceptable defensively.
- **Expected:** all radii from the 10-step scale via tokens (M3-S01, M3-S09).
- **Fix:** 18px → `var(--md-sys-shape-lg)` or `lg-inc`; 9999px → token; delete `--_radius`/fix token name.

#### U3-10 · MINOR · Snackbar radius 16px vs M3 baseline 4px (M3-S03 MUST; M3-CO22)
- **Evidence:** `components.css:377-381` — `.snackbar { border-radius: var(--md-sys-shape-lg) }`; computed **16px** (gallery and live app). Gallery even labels the demo “16px radius”.
- **Expected:** baseline M3 snackbar `container-shape = corner-extra-small` (4px) — [_md-comp-snackbar.scss:81](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-comp-snackbar.scss), M3-S03, M3-CO22. The checklist does not document an M3 Expressive snackbar radius change; the app also uses baseline 4px for nothing else in this family.
- **Nuance/uncertainty:** The app claims M3 Expressive. M3 Expressive vertical menus officially “add rounded shape”, but the snackbar is tagged baseline in the checklist and the v0.192 token file still specifies 4px. If the team intends an expressive snackbar restyle, it must be recorded as a deliberate tier-2 deviation (checklist §11-D: “do not mix baseline and expressive metrics in one component”).
- **Fix:** either set snackbar to `var(--md-sys-shape-xs)` (4px) or record the expressive override + verify against a published M3 Expressive snackbar spec.

#### U3-11 · MINOR · Text-field shape 12px vs official 4px (M3-S02/S03 baseline mapping)
- **Evidence:** `views.css:29-42` — `.text-field/.select-field/.textarea-field { border-radius: var(--md-sys-shape-md) }`; computed **12px** (settings page, `measurements.pages.settings.textField`). Blueprint explicitly lists 12px for text fields (`InitialIMPL.md:861`).
- **Expected:** M3 filled text field `container-shape = corner-extra-small-top`, outlined text field `container-shape = corner-extra-small` (4px) — [_md-comp-filled-text-field.scss:40](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-comp-filled-text-field.scss), [_md-comp-outlined-text-field.scss:32](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-comp-outlined-text-field.scss), [Text fields specs](https://m3.material.io/components/text-fields/specs).
- **Fix:** use `var(--md-sys-shape-xs)` (4px) for fields; if 12px is a deliberate design-system override, document it as such (M3-S09 token remap, not instance override).

#### U3-12 · MINOR · Navigation-rail active indicator shape/geometry (M3-CO16; M3-S03)
- **Evidence (`measurements.pages.rail`):** `.nav-rail__item` is an `<a>` **73.6×64px**, radius **16px**; selected state paints `secondary-container` across that whole box (`shell.css:220-242`, `layout.css`-independent). `.nav-rail__icon` inside is 40×28 with full radius but is transparent in both states (`shell.css:244-250`).
- **Expected:** collapsed rail active indicator **56×32dp, `corner-full`** behind the icon (`_md-comp-navigation-rail.scss:39-41`; M3-CO16); rail label label-medium.
- **Fix:** move the selected background to `.nav-rail__icon` (56×32, full), keep the item transparent; add label-medium.

#### U3-13 · NIT · List-row radius mapping (M3-CO24)
- **Evidence:** `.chapter-row`, `.search-result`, `.account-switch-item` all use `border-radius: var(--md-sys-shape-md)` 12px (`views.css:297-307`, `surfaces.css:63-77`, `surfaces.css:394-407`); no outer/inner distinction for selected rows.
- **Expected:** expressive lists use 16dp outer / 4dp inner corners for selected rows (M3-CO24).
- **Fix:** for selected list rows, 16px outer radius with 4px inner content radius (cover/thumb), or document as a custom list style.

### 2.3 Component → shape mapping (computed)

| Component | Measured radius | Expected (M3 baseline unless noted) | Status |
|:--|:--|:--|:--|
| Filled/tonal/elevated/outlined/text button | 9999px (`components.css:31`) | full (M3-S03) | ✅ |
| Icon button | 9999px (`components.css:52`) | full | ✅ |
| Split button outer / inner rest | outer 9999px; inner **4px** rest → 12px on hover/focus/press (`components.css:132-150`) | outer full; inner corners follow size, pressed shape morph (M3-CO04); expressive Web morph unavailable → CSS approximation accepted if reduced-motion safe (M3-S07) | ✅ with uncertainty (§5) |
| Search bar / search pill | 9999px (`shell.css:95`) | full (M3-CO19) | ✅ |
| Work card | 12px (`layout.css:526`) | medium 12 (M3-CO09) | ✅ (nested radius ⚠ U3-08) |
| Filter chip | 8px (`components.css:230`) | small 8 (M3-CO10) | ✅ |
| Dialog (incl. search overlay) | 28px (`components.css:320`; measured) | extra-large 28 (M3-CO11) | ✅ |
| Bottom sheet top corners | 28/28/0/0 (`components.css:341-342`; measured 28px at 390px) | 28 top (M3-CO12) | ✅ |
| Side sheet start corners | 16px on start edge at ≥840px (`components.css:357-369`; measured “16px 0 0 16px”) | corner-large-start 16 (M3-CO13) | ✅ |
| Snackbar | 16px (`components.css:380`) | extra-small 4 (M3-CO22/S03) | ❌ U3-10 |
| Rounded vertical menu / item | 16px / 8px (`components.css:180,208`) | baseline menu 4px; M3 Expressive “vertical menu adds rounded shape” (M3-CO14) — exact radius not published | ⚠ uncertainty §5 |
| Text fields/select/textarea | 12px (`views.css:37`) | 4px (text-field specs) | ❌ U3-11 |
| Navigation bar active indicator | pill 64×32, full (`layout.css:384-391`; measured 64×32 `border-radius 9999px`) | 64×32 full (M3-CO15) | ✅ |
| Navigation rail active indicator | whole item 73.6×64, radius 16 (`shell.css:220-232`) | 56×32 full (M3-CO16) | ❌ U3-12 |
| Navigation drawer item | full (`layout.css:421`) | full (M3-CO17) | ✅ |
| Chapter/search/list rows | 12px uniformly | expressive list selected 16 outer / 4 inner (M3-CO24) | ⚠ NIT U3-13 |
| Progress linear active bar/stop dot | full / 4px dot full (`components.css:251-260`; measured) | full-radius bar; 4dp stop dot (M3-CO21) | ✅ |
| Docked toolbar / floating toolbar | square / full pill (`components.css:75-86`; measured 0px / 9999px) | docked square, floating expressive pill (M3-CO20) | ✅ |
| Decorative 35-shape library | not used | optional (M3-S08) | N/A ✅ |
| Corner smoothing (superellipse) | CSS circular arcs only | Web platform has no corner-smoothing API (M3-S07 caveat) | N/A ✅ |
| Reduced motion for shape morph | `transition: none !important` for split-button/chips/etc. (`components.css:421-433`; emulated reduce → split transition `none 0s`, wavy animation 0s) | shape morph must obey reduced motion (M3-S07/M3-MO08) | ✅ |

---

## 3. Elevation & state layers

### 3.1 Elevation token values vs official web tokens

| Level | Declared (`tokens.css:363-375`) | Official v0.192 | Status |
|:--|:--|:--|:--|
| 0 | none | none | ✅ |
| 1 | `0 1px 2px 0 rgb(0 0 0/30%), 0 1px 3px 1px rgb(0 0 0/15%)` | identical | ✅ |
| 2 | `0 1px 2px 0 …, 0 2px 6px 2px …` | identical | ✅ |
| 3 | `0 1px 3px 0 …, 0 4px 8px 3px …` | identical | ✅ |
| 4 | `0 2px 3px 0 …, 0 6px 10px 4px …` | identical | ✅ |
| 5 | `0 4px 4px 0 …, 0 8px 12px 6px …` | identical | ✅ |

Source: [_md-sys-elevation.scss](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-sys-elevation.scss), M3-E01. **PASS.** `--md-sys-color-surface-tint` is defined (`tokens.css:76,153`) but never used in any rule → no deprecated tint overlay (**M3-E04 PASS**); tonal elevation is expressed with `surface-container-*` roles as M3 recommends.

### 3.2 Component elevation mapping (measured shadows → level)

| Component | Measured shadow (level) | Expected resting level (M3-E02 / component tokens) | Status |
|:--|:--|:--|:--|
| Rounded menu | level 2 (`components.css:182`) | 2 (`_md-comp-menu.scss:32`) | ✅ |
| Snackbar | level 3 (`components.css:381`) | 3 (`_md-comp-snackbar.scss:79`) | ✅ |
| Elevated split button | level 1 (`components.css:155`) | 1 (elevated button) | ✅ |
| Card / work card | none (filled tonal, no shadow) | expressive cards: lower elevation / no shadow (M3-CO09) | ✅ |
| Search pill (collapsed search bar) | no shadow, `surface-container-high` = tonal level 3 | level 3 (`_md-comp-search-bar.scss:40`) | ✅ (tonal) |
| **Dialog** | **level 5** (`components.css:321`) + `surface-container-high` (tonal 3) | **level 3** (`_md-comp-dialog.scss:74`) | ❌ U3-17 |
| **Modal sheet** (bottom + side) | **level 3** (`components.css:344`) + `surface-container-low` (tonal 1) | **level 1** (bottom sheet; `_md-comp-sheet-side.scss:86-89` modal side sheet level 1) | ❌ U3-17 |
| **Floating toolbar** | **level 3** (`components.css:85`) | **level 2** (toolbar, M3-E02) | ❌ U3-17 |
| **Reader settings/TOC dialog** | **level 4** (`reader.css:503`) | **level 3** (dialog) | ❌ U3-17 |
| **Reader floating HUD** | **level 3** (`reader.css:357`) | **level 2** (toolbar) | ❌ U3-17 |
| Manga prefetch pill | raw `0 1px 3px rgb(0 0 0/0.32)` (`reader_manga.css:173`) | level 1 token | ❌ U3-20 (raw) |
| Manga bottom HUD | raw `0 4px 12px rgb(0 0 0/0.36)` (`reader_manga.css:237`) | level 2 toolbar token | ❌ U3-20 (raw) |
| Auth card | level 2 + `surface-container` (`views.css:124`) | custom card; M3 card default lower — acceptable but note | ⚠ note |
| Hero cover frame | level 3 (`layout.css:643`) | decorative image, not an M3 component — note | ⚠ note |
| Navigation bar (compact) | no shadow, `surface-container` (tonal 2) | level 2 | ✅ (tonal) |
| Navigation rail | no shadow, `surface-container-low` (tonal 1) | level 0 (`_md-comp-navigation-rail.scss:66`) | ⚠ 1 high (NIT) |
| Navigation drawer (standard, ≥1200px) | no shadow, `surface-container-low` (tonal 1) | level 0 standard drawer | ⚠ 1 high (NIT) |

#### U3-17 · MAJOR · Component resting elevations deviate from M3 defaults (M3-E02 MUST, M3-E03 MUST)
- **Evidence:** see table above. Declared in `components.css:321` (dialog level 5), `components.css:344` (sheet level 3), `components.css:85` (floating toolbar level 3), `reader.css:503` (reader dialog level 4), `reader.css:357` (reader HUD level 3). Also inconsistent within a surface: dialog uses tonal level 3 (`surface-container-high`, `components.css:320`) but shadow level 5; sheet tonal level 1 + shadow level 3.
- **Expected:** modal dialogs level 3, modal bottom/side sheets level 1, toolbars level 2; levels 4–5 are reserved for user-interacted states (M3-E01/E02; [Elevation tokens](https://m3.material.io/styles/elevation/tokens); `_md-comp-dialog.scss`, `_md-comp-sheet-side.scss`; material-web elevation docs).
- **Impact:** overlay depth hierarchy is inverted/over-emphasised (dialogs feel heavier than the spec, sheets float like dialogs); dark-mode surfaces read as “elevated cards” rather than M3 levels.
- **Fix:** dialog → `var(--md-sys-elevation-3)`, sheet → `var(--md-sys-elevation-1)`, floating toolbar/HUD → `var(--md-sys-elevation-2)`, reader settings dialog → 3.

#### U3-18 · MINOR · Scrim opacity 40 % / 48 % vs official 0.32 (M3-CO11)
- **Evidence:** `components.css:327` — `dialog::backdrop, dialog.sheet::backdrop { background: rgb(0 0 0 / 40%) }`; `reader.css:511-514` uses 48 %. Measured `::backdrop` background `rgba(0,0,0,0.4)` (search dialog, account dialog, sheet); reader settings 0.48.
- **Expected:** official dialog scrim opacity 0.32 (`_md-comp-scrim.scss`, cited by M3-CO11) obscuring the rest of the UI.
- **Fix:** `rgb(0 0 0 / 32%)` (or a scrim token + opacity).
- **Note:** the checklist M3-CO11 is components-owned (U4); recorded here because scrim is part of elevation/separation.

#### U3-19 · MINOR · Hover does not raise elevation as M3 expects (M3-E10 SHOULD)
- **Evidence:** `.button--filled:hover` only changes background (and that declaration is broken — U3-14); computed `box-shadow: none` at rest and on forced hover for filled buttons, split buttons, icon buttons. Official filled button token `hover-container-elevation = level 1` (`_md-comp-filled-button.scss:52`). No component increases elevation on hover/focus.
- **Expected:** hover/focus may raise elevation by one level, tokenized (M3-E10; [Elevation tokens](https://m3.material.io/styles/elevation/tokens)).
- **Fix:** add `:hover { box-shadow: var(--md-sys-elevation-1) }` to filled/tonal/elevated buttons and split buttons (respect reduced motion); keep cards on tonal raising (`surface-container` → `surface-container-high`, which is already implemented).

#### U3-20 · NIT · Raw/un-tokenized shadows in the readers; misleading fallback shadows (M3-E01/E03)
- **Evidence:** raw shadows `0 1px 3px rgb(0 0 0/0.32)` (`reader_manga.css:173`; computed on `.manga-reader__prefetch`) and `0 4px 12px rgb(0 0 0/0.36)` (`reader_manga.css:237`; computed on `.manga-reader__bottombar` at both 1440px and 390×844, `final.json`) — neither matches a level token exactly; `reader.css:274,357,503` ship non-M3 shadows as `var(--md-sys-elevation-*, …)` fallbacks (not used while tokens exist, but if tokens go missing the fallbacks are off-spec).
- **Expected:** every shadow is one of the six levels; no arbitrary shadow values (M3-E01/E03).
- **Fix:** use `var(--md-sys-elevation-1/2)`; drop or align fallback shadows.

### 3.3 State-layer opacities and implementation

#### U3-14 · MAJOR · State layers are non-functional: unitless opacity passed where `color-mix()` requires `<percentage>` (M3-E05 MUST)
- **Evidence:** `--md-sys-state-hover-opacity: 0.08` (`tokens.css:381-386`) is injected into `color-mix(in srgb, <color> var(--md-sys-state-hover-opacity), …)` (`components.css:40,45,56,57,163,167,171,214,217,237`). Chromium: `CSS.supports("background", "color-mix(in srgb, rgb(208,188,255) 0.08, rgb(56,30,114))") === false`, while `8%` and `calc(0.08 * 100%)` are `true` (`micro.json`). The declarations are **invalid at computed-value time**, so the property takes its **initial value** (`background: transparent`), not the previous fill.
  - Filled button (`#btn-dialog-open`): rest `rgb(208,188,255)` (primary) → forced `:hover` **`rgba(0,0,0,0)`** (fill disappears); `:active` back to primary (no pressed layer).
  - Filled split button: rest primary → hover **transparent**.
  - Icon button: rest transparent → hover transparent, `:active` transparent (no feedback).
  - Menu item: rest transparent → `:hover` transparent, `[data-highlighted]` (keyboard j/k/arrows) transparent, `:focus-visible` background transparent (ring only).
  - Filter chip (unselected): rest transparent → hover transparent; selected chip keeps its selected container (its later `[aria-pressed]` rule wins), so it has no hover layer either.
  - Valid (percentage) implementations do work: `.snackbar__action:hover` 8 % (`components.css:400`); reader hover layers use hard-coded 10 % (`reader.css:331,387`, measured `oklab(… / 0.1002)` ≈ 10 % vs token 8 %).
  - **Visual proof:** `.nix-state/audit-type-shape/shots/micro-filled-button-hover.png` — the hovered filled button (“Open dialog”) renders as bare dark-purple text with no container, immediately beside the identical non-hovered filled button (“Open table of contents”) which keeps its purple fill.
- **Expected:** state layers of the component’s content color at hover 8 %, focus 10 % (web tokens 12 %), pressed 10 % (web 12 %), dragged 16 %, one at a time (M3-E05; [State layers](https://m3.material.io/foundations/interaction/states/state-layers)).
- **Impact:** the primary interaction feedback of the design system is missing or actively wrong; **filled buttons and split buttons lose their fill while hovered**, text buttons and icon buttons get no feedback, and menu hover/keyboard highlight is invisible (keyboard users only see the ring on the focused item). Visible regression, not just a spec nicety.
- **Fix (either):**
  1. Change the tokens to percentages: `--md-sys-state-hover-opacity: 8%` … and use them directly in `color-mix()`; or
  2. Keep decimals and use `calc(var(--md-sys-state-hover-opacity) * 100%)` in every `color-mix()`; or
  3. Add explicit overlay pseudo-elements (`::before` with `background: currentColor; opacity: var(…)`) as M3 describes.
  Also normalize the reader’s hard-coded 10 % hover layers to the token.

#### State-layer opacity table (declared vs M3 live spec vs official web v0.192)

| State | Declared token | Live M3 spec (m3.material.io) | Official web tokens v0.192 | App convention |
|:--|--:|--:|--:|:--|
| hover | 0.08 | 8 % | 0.08 | ✅ matches both |
| focus | **0.12** | **10 %** | **0.12** | targets web tokens; diverges from live spec (documented per M3-E05 note) |
| pressed | **0.12** | **10 %** | **0.12** | targets web tokens; diverges from live spec |
| dragged | 0.16 | 16 % | 0.16 | ✅ |
| disabled content | 0.38 | 38 % | 0.38 | ✅ |
| disabled container | 0.12 | 12 % | 0.12 | ✅ declared (not applied — see U3-15) |

Sources: `tokens.css:380-386`; [State layers](https://m3.material.io/foundations/interaction/states/state-layers); [_md-sys-state.scss:17-20](https://github.com/material-components/material-web/blob/main/tokens/versions/v0_192/_md-sys-state.scss). **PASS with documented divergence (U3-23).**

#### Implementation coverage (measured with transitions disabled)

| Component | hover | focus layer | pressed | disabled | Notes |
|:--|:--|:--|:--|:--|:--|
| Filled/tonal/outlined/text button | ❌ broken (filled/text) / ❌ missing rule (tonal/outlined) | ring only ✅ | ❌ | whole-control 0.38 ❌ | U3-14/U3-15 |
| Icon button | ❌ broken | ring only ✅ | ❌ broken | 0.38 whole (icon-only, effectively OK) | |
| Split button | ❌ broken (filled/tonal/outlined); elevated uses container swap ✅ | ring ✅ | ❌ (only inner-radius morph) | ❌ no styling | |
| Menu item | ❌ broken; `[data-highlighted]` ❌ | ❌ background broken, ring ✅ | ❌ | 0.38 whole row ⚠ | |
| Filter chip | ❌ broken; selected has no layer | ring ✅ | ❌ | ❌ no styling | |
| Snackbar action | ✅ 8 % hard-coded | ring ✅ | ❌ | ❌ | |
| Work card | tonal raise `surface-container`→`high` ✅ | ring ✅ | ❌ | n/a | hover feedback differs from overlay model |
| Search pill / account pill | container swap (tonal) ✅ | ring ✅ | ❌ | n/a | |
| Navigation drawer item | ❌ no `:hover` rule | ring ✅ | ❌ | n/a | |
| Navigation bar item (compact) | ❌ no `:hover`/`:active` rules | ring ✅ | ❌ | n/a | |
| Reader HUD buttons | ⚠ 10 % hard-coded (valid but 10 % ≠ 8 %) | 3px ring ✅ | ❌ | 0.38 ✅ | `reader.css:386-393` |
| Reader chapter-nav buttons | ❌ none | 3px ring ✅ | ❌ | 0.38 ✅ | |
| Text fields | border-color hover ✅ | ring ✅ (except search inputs — U3-16) | n/a | n/a | |
| Todo: dragged state | token defined, no draggable components | n/a | n/a | n/a | acceptable |

#### U3-15 · MINOR · Pressed/disabled state coverage and disabled treatment (M3-E07 MUST, M3-E11 SHOULD)
- **Evidence:** only `.icon-button:active` exists (`components.css:57`, itself broken by U3-14); no `:active` for buttons, split buttons, menu items, chips, snackbar action, nav items, cards. Disabled treatment is a single `opacity: 0.38` on the whole control (`.button[disabled]`, `.icon-button[aria-disabled]`, `.menu-item[aria-disabled]`, `components.css:46-48,61,219`) instead of M3’s **container 0.12 / label 0.38** for filled-style controls (`_md-comp-filled-button.scss:44-46`); the 0.12 container token is declared but unused. Filter chips/split buttons have no disabled styling.
- **Expected:** full state coverage per component type; disabled container 12 %, label/icon 38 % (M3-E07; [Applying states](https://m3.material.io/foundations/interaction/states/applying-states)), and M3-E11 state matrix.
- **Fix:** add `:active` layers (same overlay mechanism as hover), add unavailable hover for tonal/outlined buttons, nav items; implement disabled as `color: color-mix(... 38%)` + container `color-mix(... 12%)` rather than element opacity.

### 3.4 Focus indicators

| Element | Forced `:focus-visible` result | Expected (M3-E08) | Status |
|:--|:--|:--|:--|
| Search pill, theme icon-button, account pill, filter chip, work-card link, drawer item | `2px solid rgb(208,188,255)` offset 2px | ring-like, visible, one at a time | ✅ |
| Gallery buttons, menu items, chips | 2px solid primary (menu offset −2px) | ✅ | ✅ |
| `.search-dialog__input` | **`outline-style: none`** | visible ring required | ❌ U3-16 |
| `.novel-search__input` | **`outline-style: none`** | visible ring required | ❌ U3-16 |
| `.text-field` (views.css) | 2px primary, offset 0, border transparent | ✅ (allowed variant) | ✅ |
| Non-interactive containers (app bar, cards as containers, main) | no ring | focus not inherited by containers | ✅ |
| Ring contrast | primary `#d0bcff` on surface `#141218` = **10.9:1**; on toolbar primary-container = 5.5:1 | ≥3:1 | ✅ |
| Ring width consistency | shell/focus token 2px; novel reader 3px (`reader.css:44-48`); manga stage 2px inset (`reader_manga.css:54-57`) | tokenized, consistent | ⚠ NIT U3-21 |

#### U3-16 · MAJOR · No keyboard focus ring on the search inputs (M3-E08 MUST)
- **Evidence:** `.search-dialog__input:focus-visible { outline: none }` at `surfaces.css:43-45` — and because `surfaces.css` is loaded **after** `views.css` (`index.html:18` then `19`), it overrides the 2px primary ring declared at `views.css:54-61` (same specificity). `.novel-search__input:focus-visible { outline: none }` at `reader.css:303-305` has no replacement at all. Forced `:focus-visible` computed `outline-style: none` for both (`extra.json`).
- **Expected:** ring-like keyboard focus indicator on every interactive element (M3-E08; [State layers — Keyboard focus indicator](https://m3.material.io/foundations/interaction/states/state-layers)).
- **Impact:** keyboard users tabbing into the hybrid search overlay or the reader’s in-chapter search get no visible focus location until they type (caret only); combined with the dialog’s focus trap this is hard to follow.
- **Fix:** delete both `outline: none` rules (let the global `:focus-visible` ring apply) or add an explicit inset ring on the input container.

#### U3-21 · NIT · Focus-ring width/anchor inconsistency (M3-E08)
- **Evidence:** token ring 2px/offset 2 (`tokens.css:388-390`); `.novel-reader :focus-visible` hard-codes `outline: 3px` (`reader.css:44-48`); `.manga-reader__stage:focus-visible` 2px offset −2 (`reader_manga.css:54-57`); `.app-shell__main:focus { outline: none }` (`shell.css:39-41`, programmatic skip target — acceptable).
- **Fix:** use the ring tokens everywhere (`var(--md-sys-focus-ring-width)` etc.), including the reader.

#### U3-22 · MINOR · Icon-button state layer/target below M3’s 48dp (M3-E06 MUST, M3-A01, M3-CO07)
- **Evidence:** `.icon-button` is 40×40 (`components.css:49-52`) with state layer = the 40×40 background itself; coarse-pointer minimum is 44px (`components.css:412-418`, `tokens.css:392` `--md-sys-touch-target-min: 44px`). M3: state layer 40dp while target is 48dp (M3-E06), targets ≥48px (M3-A01/L05/CO07).
- **Fix:** add an invisible 48×48 hit area (padding or `::after`) while keeping the 40px visual/state-layer, raise `--md-sys-touch-target-min` to 48px. (Full target audit is U6’s.)

#### U3-23 · PASS with note · State-opacity convention divergence (M3-E05 note)
The app targets the official Material Web v0.192 token convention (focus/pressed 0.12), not the live spec’s 10 %. The checklist explicitly asks auditors to record which convention is used and flag the divergence to the design owner. **Recommendation:** document “Material Web baseline v0.192” as the adopted convention in the design-system README; if the live M3 spec is the desired target, change both opacity tokens to 0.10 (and keep the `color-mix` fix from U3-14).

---

## 4. PASS list (audited and compliant)

| M3 item | Status | Evidence |
|:--|:--|:--|
| M3-T02 exact role sizes | ✅ PASS | All 15 sizes match Table T-1 (@16px root) — §1.1; `tokens.css:201-274` |
| M3-T03 weights + tracking token values | ✅ PASS (token level; application drift U3-03) | display/headline/body 400; title-medium/small, label 500; tracking −0.25/0.15/0.1/0.5/0.25/0.4/0.5px all exact |
| M3-T05 line-height tokens | ✅ PASS | 64/52/44/40/36/32/28/24/20/24/20/16/20/16/16px exact |
| M3-T07 underlined prose links | ✅ PASS | `.novel-prose a { text-decoration: underline }` `reader.css:210-214`; layout base link keeps UA underline |
| M3-T09 emphasized type not defaulted | ✅ PASS | no emphasized token used anywhere; baseline styles only |
| M3-T11 role semantics (mostly) | ✅ PASS | buttons label-large, dialog headline-small/body-medium, snackbar body-medium/label-large, nav bar label-medium, drawer label-large, page title headline-medium — table §1.3 (exceptions U3-04) |
| M3-T12 editorial treatments | ✅ PASS / N/A | only gallery uses display-small; no editorial misuse in product screens |
| M3-S02 baseline shape values | ✅ PASS | none 0, xs 4, sm 8, md 12, lg 16, xl 28, full 9999; directional radii applied via per-corner properties (32/48 missing → U3-07) |
| M3-S03 buttons/full, search full, cards 12, dialogs 28, chips 8 | ✅ PASS | §2.3; computed 9999/9999/12/28/8 |
| M3-S04 round buttons stay full | ✅ PASS | all buttons/icon buttons/FAB n/a use full |
| M3-S07 shape morph (CSS approximation) + reduced motion | ✅ PASS | split-button inner corners 4px→12px (`components.css:103-150`); emulated `prefers-reduced-motion` → transitions `none 0s`; web shape-morph API correctly not claimed as native |
| M3-S08 decorative shape library | ✅ N/A | not used |
| M3-E01 elevation levels 0–5 values | ✅ PASS | tokens byte-identical to `_md-sys-elevation.scss` — §3.1 |
| M3-E02 menu 2 / snackbar 3 / elevated button 1 / search 3 / nav bar 2 | ✅ PASS | §3.2 |
| M3-E04 tonal elevation, no deprecated surface-tint overlay | ✅ PASS | `surface-tint` token unused; surfaces use `surface-container-*` |
| M3-E05 opacity tokens (hover 8, dragged 16) | ✅ PASS (values) | `tokens.css:381-386`; implementation U3-14 |
| M3-E08 global focus ring on interactive elements | ✅ PASS (except inputs U3-16) | 2px primary ring, offset 2, measured on the app's primary controls; ring contrast 10.9:1 |
| M3-E09 activated states use secondary-container | ✅ PASS | nav items, chips, selected search row, preset cards (`aria-pressed`) |
| M3-E10 tonal hover raise on cards | ✅ PASS (cards) | `.work-card:hover` `surface-container` → `surface-container-high` |
| Reduced motion (shape/animations) | ✅ PASS | `components.css:420-433`, `reader.css:707-714`; measured transitions/animation 0s under emulation |
| No arbitrary border-radius values in app shell | ✅ PASS | radius inventory across library/rail/mobile/settings/reader: only {0,4,8,12,16,20,28,9999}; reader_manga compact HUD is the one off-scale exception (U3-09) |
| No arbitrary shadows in app shell | ✅ PASS | library/dialog/menu shadows are elevation tokens; raw shadows only in manga reader (U3-20) |

---

## 5. Uncertainties & limitations

1. **U0 screenshot matrix unavailable.** `docs/ui-audit/screenshots/` contained no PNGs at audit time (only a `screenshots.json` with `count: 0`; U0 in progress). All rendered evidence in this report comes from independent headless-Chromium captures under `.nix-state/audit-type-shape/shots/` (list in §6), taken at the same URL/state file as the demo server. Cross-referencing U0's niri captures is recommended once they land.
2. **Expressive vs baseline spec tier.** The app claims M3 Expressive but the published Material Web v0.192 token set is baseline-only. Two shape mappings (rounded menu 16px, snackbar 16px) have no published expressive numeric value in the checklist; snackbar is flagged (U3-10), menu is treated as the official expressive “rounded vertical menu” variant. Recommend recording the adopted tier per component (checklist §11-D).
3. **State-layer convention** (focus/pressed 0.12 vs 0.10) is a deliberate open decision — recorded in §3.3/U3-23 as the checklist requires.
4. **Admin console** (`/admin`: data tables, stat cards) is RBAC-blocked for the `auditor` account; its type/elevation values were verified statically from `surfaces.css` (`body-small`/`label-medium`/`title-medium`, no shadows), not rendered. U4/U2 may capture it with the admin account.
5. **Accounts / session revocation:** the main pass used the shared `auditor` account (the demo server revokes the previous session on each login, so two navigations had to re-login mid-run — `extra.json/env`); the final compact-manga confirmation used the dedicated `auditor-type` account (`final.mjs`). Measurements unaffected (each page re-verified its ready selector).
6. **Font availability is host-dependent.** In the devShell environment no Latin UI/prose font beyond Noto CJK is installed, so all declared families fell back; on a desktop with Literata/Georgia/Inter installed the rendered faces differ (the *fallback stacks* are still valid).
7. **Role-name ambiguity:** label-large and title-small are numerically identical in M3 (14/20/500/0.1px); component mapping judgments use the declared CSS token, not the numeric values alone.
8. **Forced pseudo-state measurements** were taken with transitions disabled (to read settled values) and independently validated with `CSS.supports()`; real pointer/keyboard interaction may expose intermediate states (e.g. transitions), but the invalid `color-mix` result is deterministic.
9. **Manga reader work-data anomaly:** “The Lantern Sea Vol. 1” (`01a249db-e260-…`) returns “not in your permitted libraries” for per-auditor accounts whose `libraries` list includes all three demo libraries, while “The Lantern Sea Vol. 2” opens normally (catalog/library grant data issue, outside this audit’s scope — flagged for the lead). Compact-width measurements now confirmed live on Vol. 2 at 390×844 (`final.json`).
10. **Corner smoothing:** not available in CSS/browser; judged per M3-S07 web caveat as N/A (no approximation required).

---

## 6. Evidence index

**Measurements:** `.nix-state/audit-type-shape/measurements.json` (tokens, 19 route/overlay samples, radius/shadow inventories, reader measure, state/focus matrices), `extra.json` (transitions-disabled state matrix, focus rings, series/search/manga, reduced-motion, font probes), `micro.json` (CSS.supports + invalid-at-computed-value-time proof), `final.json` (dedicated `auditor-type` pass: compact manga HUD, library access survey).

**Screenshots (`.nix-state/audit-type-shape/shots/`):** `gallery-desktop-dark.png`, `gallery-menu-open.png`, `gallery-dialog-open.png`, `gallery-sheet-open-1440.png`, `gallery-sheet-open-mobile.png`, `gallery-snackbar.png`, `app-library-desktop-dark.png`, `app-library-desktop-light.png`, `app-library-medium-rail.png`, `app-library-mobile-dark.png`, `app-search-dialog.png`, `app-account-menu.png`, `app-snackbar.png`, `app-series-desktop.png`, `app-collections-desktop.png`, `app-admin-desktop.png` (login redirect — admin RBAC, not a valid admin shot), `app-settings-desktop.png`, `app-reader-novel.png`, `app-reader-manga.png`, `app-reader-manga-compact-390.png` (compact manga HUD: 18px radius / raw shadow / docked toolbar), `micro-filled-button-hover.png` (broken hover fill — U3-14).

**Key source references:** [`m3-checklist.md`](m3-checklist.md) §4 (M3-T), §5 (M3-S), §6 (M3-E), §9 (M3-CO), §12 (comparison protocol); official URLs cited inline above; local official captures in `docs/ui-audit/references/` (`m3-typography-type-scale.png`, `m3-shape-corner-radius-scale.png`, `m3-buttons-specs.png`, `m3-dialogs-specs.png`).

---

## 7. Suggested fix order (handoff)

1. **U3-14** (one-line class of fixes): percentages in `color-mix` / `calc(var()*100%)` — restores the entire interaction-feedback layer of the design system.
2. **U3-16**: delete the two `outline: none` rules (or add replacement rings) — accessibility.
3. **U3-01**: convert the 15 type roles to rem (mechanical; verify no layout regressions via `web/tests/components-audit.mjs`/`scripts/visual-audit.mjs`).
4. **U3-17 + U3-18 + U3-20**: correct five elevation declarations + scrim opacity; use tokens in readers.
5. **U3-03 + U3-07 + U3-12 + U3-09/10/11**: token/role/shape clean-up sweep (low risk).
6. **U3-05 + U3-06**: reading measure default 60ch; bundle or relabel the reading fonts.
7. Re-run `nix develop -c node web/tests/components-audit.mjs` and the U0 capture matrix to confirm no visual regressions; regenerate the radius/shadow inventories as a regression guard.
