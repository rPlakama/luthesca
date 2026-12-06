# U2 — Material You 3 color system & design-token audit

**Auditor:** `audit-color` (subagent of `lead`) · **Shared task:** `task-24` (U2) · **Deliverable:** `docs/ui-audit/findings-color.md`
**Audit date:** 2026-12-06 (UTC−03) · **Repo HEAD:** `95a0dc8` · **Checklist:** [`m3-checklist.md`](m3-checklist.md) (U1, `task-23`) · **Official sources:** [`sources.json`](sources.json), cached official M3 token files under `.nix-state/m3-sources/material-web-tokens/v0192/`
**App under test:** Luthesca zero-bundler web UI, demo deployment at `http://127.0.0.1:8899` (`.nix-state/ui-audit/state.json`), dedicated auditor account `auditor-color` (role *user*, grants on all three demo libraries; earlier probes used the shared `auditor` account before per-auditor accounts existed — same role/grants). Read-only audit: no app source was modified; all measurements/screenshots are scratch artifacts under `.nix-state/audit-color/`.
**Scope:** M3 color roles (light + dark, all 49 role properties), tonal/tone mapping vs the M3 web token map and blueprint §B.1.1 resting palettes, dynamic color (cover seed → roles, contrast levels, variant/Spec::Dms, light/dark consistency), on-* contrast computed from actual values, state-layer/opacity/elevation-tint tokens, semantic-mapping consistency across CSS ↔ `luthesca-theme` crate ↔ WASM, and M3 Expressive color usage. Visually verified in the live app (headless Chromium/CDP, 18 route×theme captures, 696 rendered text nodes) and against screenshots.

> **Screenshot note:** U0's niri capture matrix (`docs/ui-audit/screenshots/`) was still being produced while this audit ran. At the time of writing it was only partially populated (desktop "light" group), and those files rendered the **dark** palette (the capture recipe's theme step was apparently not effective yet) and included a Chromium save-password bubble, so this audit did not rely on them. Visual evidence below cites the headless-CDP captures that this audit made against the same live demo/app revision, stored under `.nix-state/audit-color/shots/` (scratch, gitignored, reproducible with §8). Re-map to U0's canonical captures once U0 finishes with correct per-theme captures.

---

## 1. Executive summary

| Severity | Count | Findings |
|:--|--:|:--|
| **BLOCKER** | 0 | — |
| **MAJOR** | **4** | U2-1 stale cover-adaptive palette on theme switch · U2-2 "System"/auto theme never follows `prefers-color-scheme` · U2-3 M3 contrast-level model diverges and can drop text below 4.5:1 · U2-4 filter/theme chips convey selection by color alone |
| **MINOR** | **8** | U2-5 outline-variant boundaries <3:1 · U2-6 dynamic palette emits 32/49 roles (inverse-primary/fixed/surface-dim/bright stale) · U2-7 sepia reading accent 4.24:1 · U2-8 cover-palette swatches always use the dark palette · U2-9 dynamic tone mapping follows M3-2025 spec, not checklist Table C-1 (documentation decision) · U2-10 menu/toolbar/nav container-role deviations · U2-11 reading-HUD selected toggle uses `primary-container` · U2-12 dialog scrim hardcoded 40 % instead of scrim role at 32 % |
| **NIT** | **2** | U2-13 state-layer convention (12 % vs 10 %) and coverage gaps · U2-14 duplicated raw palette values / hardcoded shadow instead of role tokens |
| **Total** | **14** | |

**Overall:** the *core* M3 color-token layer is in excellent shape — **49/49 official role properties are present in both themes**, the resting dark palette is **hex-identical to the M3 baseline web token map**, every canonical on-*/parent pairing passes WCAG (lowest 4.29:1 for outline-on-light-surface with a 3:1 UI floor), the resting light warm-paper palette preserves the canonical HCT tone relationship (max Δtone 1.7) and all 18 live route/theme captures show **0 text-contrast failures**. Dynamic color (cover seed → 32 roles, Smart variant, `Spec::Dms`, light+dark) is implemented correctly and is **byte-identical between the Rust crate, the server cache and the WASM engine**. The systemic gaps are in *how the dynamic palette tracks the light/dark mode*, *the M3 contrast-level model*, and a handful of semantic-role and token-hygiene details.

**Top 10 issues (ranked):**
1. Switching light/dark while a cover-adaptive palette is active leaves the previous mode's palette painted — `data-theme=light` with the dark palette (32/32 inline roles stale), and the stale-state snackbar action measured **1.62:1** (U2-1).
2. The `System`/auto theme choice never follows the OS: `data-theme` is removed and `tokens.css` has no `prefers-color-scheme` media query, so the app always renders the dark tokens while JS reports "light" on a light OS (U2-2).
3. The contrast-level knob: engine default 0.4 is not M3 standard 0.0; Settings defaults to 0.0 while the engine runs 0.4; the knob does nothing on the resting palette; and the app exposes below-standard levels (`Low −1.0`, `Muted −0.5`) that generate text pairs of **3.01–4.02:1** (U2-3).
4. Production filter chips (Library, Settings theme choice) show selection by fill colour only — the check-mark exists in `gallery.html` but not in the real views (U2-4).
5. Interactive boundaries use `outline-variant`: chips **1.99:1** dark / **1.61:1** light, search pill 1.54/1.33, account pill 1.74/1.42, preset cards 1.74/1.42 — M3 explicitly names filter/input chips as a "don't" for outline-variant target boundaries and tells selectable chips to use `outline` for ≥3:1 (U2-5).
6. Cover-adaptive palettes expose only 32 roles; `inverse-primary`, the 12 fixed-accent roles and `surface-dim/bright` are never re-derived, so e.g. the snackbar action keeps the resting purple on a cover-themed inverse surface (U2-6).
7. Sepia reading preset accent (links + current search hit) is **4.24:1** on the sepia paper (U2-7).
8. The "Cover palette" swatch row on the work-detail hero always renders the **dark** palette, even in the light theme (U2-8).
9. Dynamic schemes use the official M3-2025 tone curves, so they intentionally do **not** match U1's Table C-1 canonical tones (e.g. light `primary-container` ≈ tone 77 vs 90; dark `on-surface` 100 vs 90) — no contrast loss, but the divergence must be a recorded product decision (U2-9).
10. Component-container role deviations: menus `surface-container-high` (M3: `surface-container`/`surface-container-low`), floating toolbar `surface-container-high` (M3: `surface-container`), nav rail/drawer `surface-container-low` (M3: `surface`/`surface-container-low` for modal only) (U2-10).

---

## 2. Method & evidence base

| Evidence | What was measured | Artifact |
|:--|:--|:--|
| Static token matrix | 49 app roles × 2 themes parsed from `web/css/tokens.css`; expected role→tone→hex from official `_md-sys-color.scss` + `_md-ref-palette.scss` (v0_192); HCT tone/hue/chroma of every value via the app's own engine (`material-colors` 0.5 HCT solver, scratch binary) | `.nix-state/audit-color/matrix.json`, `matrix.md` |
| Readable contrast table | WCAG 2.x ratios from actual sRGB values for 37 canonical pairings, 27 component pairings and 5 reading presets × 6 pairs, both themes | `.nix-state/audit-color/matrix.json` → §4 |
| Dynamic color analysis | 11 live cover palettes read read-only from `data/media.db` (`cover_color.dark_json/light_json`), HCT tone deltas vs Table C-1, contrast checks, and cached-palette vs freshly-generated-crate diff (22 mode maps) | `.nix-state/audit-color/dynamic-palettes.json`, `dynamic-analysis.json` |
| Dynamic contrast sweep | 1 728 generated schemes (12 seeds × 3 specs × 6 variants × 8 contrast levels) × 2 modes × 12 canonical pair checks = **41 472 computed ratios**; aggregated by pair/level | `.nix-state/audit-color/sweep3.tsv` |
| Live app (headless Chromium 154, CDP) | 18 route × theme captures (`/`, `/library`, `/works/:id`, `/reader/:id`, `/collections`, `/history`, `/settings`, `/admin`, mobile `/library` 390×844), all visible text nodes' computed fg/bg contrast (696 nodes), interactive-border contrast scan, dynamic-palette lifecycle probes, dialog scrim, snackbar, auto theme, reading presets, focus colour | `.nix-state/audit-color/browser-routes.json`, `browser-dynamic.json`, `browser-dynamic_dialog_wasm.json`; PNGs in `shots/` |
| CSS ↔ crate ↔ WASM consistency | Server-cached palettes vs `luthesca-theme` output; WASM `WasmTheme.applySeedHex('#915e52', 54.2)` vs the same cached palette, both modes; role-name/token-format cross-check | `browser-dynamic_dialog_wasm.json`, `dynamic-analysis.json` |
| Visual review | Headless PNG captures of every route in light/dark, detail page with dark+light cover palettes, stale-palette states, snackbar, search dialog, Settings reading presets, reader, mobile library | `.nix-state/audit-color/shots/*.png` |

> All server/session interactions used the dedicated `auditor` account (the demo server revokes the previous session per login; the U0 capture session uses `admin`). No demo-server restart/seed was performed.

---

## 3. Token matrix — light/dark roles vs the M3 web token map

Expected = official M3 generated web token map v0_192 (`_md-sys-color.scss` → `_md-ref-palette.scss` values; baseline purple scheme). Actual = Luthesca resting token (`web/css/tokens.css`). HCT tones computed with the same engine the app ships. `Δ` = actual − expected tone.

| Role | Dark expected | Dark actual (HCT tone) | Δ | Light expected | Light actual (HCT tone) | Δ |
|:--|:--|:--|--:|:--|:--|--:|
| `background` | `#141218` (5.8) | `#141218` (5.8) | +0.0 | `#fef7ff` (98.0) | `#faf8f5` (97.7) | -0.3 |
| `error` | `#f2b8b5` (79.9) | `#f2b8b5` (79.9) | +0.0 | `#b3261e` (39.7) | `#b3261e` (39.7) | +0.0 |
| `error-container` | `#8c1d18` (30.7) | `#8c1d18` (30.7) | +0.0 | `#f9dedc` (90.6) | `#f9dedc` (90.6) | +0.0 |
| `inverse-on-surface` | `#322f35` (19.9) | `#322f35` (19.9) | +0.0 | `#f5eff7` (95.1) | `#f4eff4` (94.9) | -0.2 |
| `inverse-primary` | `#6750a4` (40.1) | `#6750a4` (40.1) | +0.0 | `#d0bcff` (80.0) | `#d0bcff` (80.0) | +0.0 |
| `inverse-surface` | `#e6e0e9` (89.9) | `#e6e0e9` (89.9) | +0.0 | `#322f35` (19.9) | `#313033` (20.1) | +0.2 |
| `on-background` | `#e6e0e9` (89.9) | `#e6e0e9` (89.9) | +0.0 | `#1d1b20` (10.2) | `#1c1b1f` (10.0) | -0.2 |
| `on-error` | `#601410` (20.1) | `#601410` (20.1) | +0.0 | `#fff` (100.0) | `#ffffff` (100.0) | +0.0 |
| `on-error-container` | `#f9dedc` (90.6) | `#f9dedc` (90.6) | +0.0 | `#410e0b` (12.4) | `#410e0b` (12.4) | +0.0 |
| `on-primary` | `#381e72` (20.0) | `#381e72` (20.0) | +0.0 | `#fff` (100.0) | `#ffffff` (100.0) | +0.0 |
| `on-primary-container` | `#eaddff` (90.1) | `#eaddff` (90.1) | +0.0 | `#21005d` (9.9) | `#21005d` (9.9) | +0.0 |
| `on-primary-fixed` | `#21005d` (9.9) | `#21005d` (9.9) | +0.0 | `#21005d` (9.9) | `#21005d` (9.9) | +0.0 |
| `on-primary-fixed-variant` | `#4f378b` (30.1) | `#4f378b` (30.1) | +0.0 | `#4f378b` (30.1) | `#4f378b` (30.1) | +0.0 |
| `on-secondary` | `#332d41` (19.9) | `#332d41` (19.9) | +0.0 | `#fff` (100.0) | `#ffffff` (100.0) | +0.0 |
| `on-secondary-container` | `#e8def8` (89.9) | `#e8def8` (89.9) | +0.0 | `#1d192b` (10.0) | `#1d192b` (10.0) | +0.0 |
| `on-secondary-fixed` | `#1d192b` (10.0) | `#1d192b` (10.0) | +0.0 | `#1d192b` (10.0) | `#1d192b` (10.0) | +0.0 |
| `on-secondary-fixed-variant` | `#4a4458` (30.1) | `#4a4458` (30.1) | +0.0 | `#4a4458` (30.1) | `#4a4458` (30.1) | +0.0 |
| `on-surface` | `#e6e0e9` (89.9) | `#e6e0e9` (89.9) | +0.0 | `#1d1b20` (10.2) | `#1c1b1f` (10.0) | -0.2 |
| `on-surface-variant` | `#cac4d0` (79.9) | `#cac4d0` (79.9) | +0.0 | `#49454f` (30.0) | `#49454f` (30.0) | +0.0 |
| `on-tertiary` | `#492532` (19.9) | `#492532` (19.9) | +0.0 | `#fff` (100.0) | `#ffffff` (100.0) | +0.0 |
| `on-tertiary-container` | `#ffd8e4` (89.8) | `#ffd8e4` (89.8) | +0.0 | `#31111d` (10.1) | `#31111d` (10.1) | +0.0 |
| `on-tertiary-fixed` | `#31111d` (10.1) | `#31111d` (10.1) | +0.0 | `#31111d` (10.1) | `#31111d` (10.1) | +0.0 |
| `on-tertiary-fixed-variant` | `#633b48` (30.0) | `#633b48` (30.0) | +0.0 | `#633b48` (30.0) | `#633b48` (30.0) | +0.0 |
| `outline` | `#938f99` (60.0) | `#938f99` (60.0) | +0.0 | `#79747e` (49.6) | `#79747e` (49.6) | +0.0 |
| `outline-variant` | `#49454f` (30.0) | `#49454f` (30.0) | +0.0 | `#cac4d0` (79.9) | `#cac4d0` (79.9) | +0.0 |
| `primary` | `#d0bcff` (80.0) | `#d0bcff` (80.0) | +0.0 | `#6750a4` (40.1) | `#6750a4` (40.1) | +0.0 |
| `primary-container` | `#4f378b` (30.1) | `#4f378b` (30.1) | +0.0 | `#eaddff` (90.1) | `#eaddff` (90.1) | +0.0 |
| `primary-fixed` | `#eaddff` (90.1) | `#eaddff` (90.1) | +0.0 | `#eaddff` (90.1) | `#eaddff` (90.1) | +0.0 |
| `primary-fixed-dim` | `#d0bcff` (80.0) | `#d0bcff` (80.0) | +0.0 | `#d0bcff` (80.0) | `#d0bcff` (80.0) | +0.0 |
| `scrim` | `#000` (-0.0) | `#000000` (-0.0) | +0.0 | `#000` (-0.0) | `#000000` (-0.0) | +0.0 |
| `secondary` | `#ccc2dc` (79.9) | `#ccc2dc` (79.9) | +0.0 | `#625b71` (40.0) | `#625b71` (40.0) | +0.0 |
| `secondary-container` | `#4a4458` (30.1) | `#4a4458` (30.1) | +0.0 | `#e8def8` (89.9) | `#e8def8` (89.9) | +0.0 |
| `secondary-fixed` | `#e8def8` (89.9) | `#e8def8` (89.9) | +0.0 | `#e8def8` (89.9) | `#e8def8` (89.9) | +0.0 |
| `secondary-fixed-dim` | `#ccc2dc` (79.9) | `#ccc2dc` (79.9) | +0.0 | `#ccc2dc` (79.9) | `#ccc2dc` (79.9) | +0.0 |
| `shadow` | `#000` (-0.0) | `#000000` (-0.0) | +0.0 | `#000` (-0.0) | `#000000` (-0.0) | +0.0 |
| `surface` | `#141218` (5.8) | `#141218` (5.8) | +0.0 | `#fef7ff` (98.0) | `#faf8f5` (97.7) | -0.3 |
| `surface-bright` | `#3b383e` (24.0) | `#3b383e` (24.0) | +0.0 | `#fef7ff` (98.0) | `#fdfbf8` (98.7) | +0.7 |
| `surface-container` | `#211f26` (12.2) | `#211f26` (12.2) | +0.0 | `#f3edf7` (94.5) | `#eeeae3` (92.8) | -1.7 |
| `surface-container-high` | `#2b2930` (17.1) | `#2b2930` (17.1) | +0.0 | `#ece6f0` (92.0) | `#e8e3db` (90.4) | -1.6 |
| `surface-container-highest` | `#36343b` (22.1) | `#36343b` (22.1) | +0.0 | `#e6e0e9` (89.9) | `#e2ddd4` (88.3) | -1.6 |
| `surface-container-low` | `#1d1b20` (10.2) | `#1d1b20` (10.2) | +0.0 | `#f7f2fa` (96.1) | `#f4f1ec` (95.2) | -0.9 |
| `surface-container-lowest` | `#0f0d13` (3.9) | `#0f0d13` (3.9) | +0.0 | `#fff` (100.0) | `#ffffff` (100.0) | +0.0 |
| `surface-dim` | `#141218` (5.8) | `#141218` (5.8) | +0.0 | `#ded8e1` (87.0) | `#e0dbd2` (87.6) | +0.6 |
| `surface-tint` | `#d0bcff` (80.0) | `#d0bcff` (80.0) | +0.0 | `#6750a4` (40.1) | `#6750a4` (40.1) | +0.0 |
| `surface-variant` | `#49454f` (30.0) | `#49454f` (30.0) | +0.0 | `#e7e0ec` (90.0) | `#e7e0ec` (90.0) | +0.0 |
| `tertiary` | `#efb8c8` (80.1) | `#efb8c8` (80.1) | +0.0 | `#7d5260` (40.0) | `#7d5260` (40.0) | +0.0 |
| `tertiary-container` | `#633b48` (30.0) | `#633b48` (30.0) | +0.0 | `#ffd8e4` (89.8) | `#ffd8e4` (89.8) | +0.0 |
| `tertiary-fixed` | `#ffd8e4` (89.8) | `#ffd8e4` (89.8) | +0.0 | `#ffd8e4` (89.8) | `#ffd8e4` (89.8) | +0.0 |
| `tertiary-fixed-dim` | `#efb8c8` (80.1) | `#efb8c8` (80.1) | +0.0 | `#efb8c8` (80.1) | `#efb8c8` (80.1) | +0.0 |

**Interpretation**

- **Dark (default "Resting Dark") is canonically exact:** 47/47 comparable roles are hex-identical to the official baseline; the remaining two (`scrim`, `shadow`) are `#000000` vs official `#000` — same colour. All Δtone = 0.0.
- **Light ("Warm Paper") is canonical in tone, custom in hue/chroma by design** (§B.1.1): 30/49 roles are hex-identical; the surface family is warm-tinted but tone-preserving (light surface 97.7 vs 98.0, container-low 95.2 vs 96.1, container 92.8 vs 94.5, container-high 90.4 vs 92.0, container-highest 88.3 vs 89.9, dim 87.6 vs 87.0, bright 98.7 vs 98.0; max Δ 1.7 tone). `background`, `on-background`, `on-surface`, `inverse-surface`, `inverse-on-surface` differ only by ≤0.3 tone because they are re-created with the warm neutral instead of `neutral98/10/90/20/95`.
- The Δ for `primary-container` light (90.1 expected → 90.1 actual), `on-primary` (100→100), `outline` (49.6 vs 50) etc. confirms the canonical role→tone table is honoured in the static layer.
- **Coverage:** 49/49 official role properties exist in both themes (no missing roles, no extra ad-hoc `--md-sys-color-*` names). The generated dynamic palette is a separate matter — 32/49 (see U2-6).

**Allowed exception, not a finding:** `--md-sys-color-surface-tint` is present but never consumed by any component (`grep` over `web/css/*.css`): it is the deprecated role and no tint overlay is painted, so M3-C04 passes. It is kept only for API compatibility with the 49-role token map.

---

## 4. Contrast tables (computed from actual token values)

Floors: 4.5:1 body text; 3.0:1 large text / UI graphics / target boundaries (M3-C06/M3-C07); 1.5:1 decorative `outline-variant` pairing documented for reference.

### 4.1 Canonical M3 pairings (resting palettes)

| Pair (foreground on background) | FG role | BG role | Floor | Dark ratio | Light ratio | Verdict |
|:--|:--|:--|--:|--:|--:|:--|
| primary/on-primary | `on-primary` | `primary` | 4.5 | 7.71 | 6.44 | PASS |
| primary-container/on-primary-container | `on-primary-container` | `primary-container` | 4.5 | 7.23 | 13.32 | PASS |
| secondary/on-secondary | `on-secondary` | `secondary` | 4.5 | 7.74 | 6.45 | PASS |
| secondary-container/on-secondary-container | `on-secondary-container` | `secondary-container` | 4.5 | 7.19 | 13.24 | PASS |
| tertiary/on-tertiary | `on-tertiary` | `tertiary` | 4.5 | 7.75 | 6.47 | PASS |
| tertiary-container/on-tertiary-container | `on-tertiary-container` | `tertiary-container` | 4.5 | 7.20 | 13.18 | PASS |
| error/on-error | `on-error` | `error` | 4.5 | 7.66 | 6.54 | PASS |
| error-container/on-error-container | `on-error-container` | `error-container` | 4.5 | 7.17 | 12.77 | PASS |
| surface/on-surface | `on-surface` | `surface` | 4.5 | 14.35 | 16.16 | PASS |
| surface/on-surface-variant | `on-surface-variant` | `surface` | 4.5 | 10.91 | 8.81 | PASS |
| background/on-background | `on-background` | `background` | 4.5 | 14.35 | 16.16 | PASS |
| surface-variant/on-surface-variant | `on-surface-variant` | `surface-variant` | 4.5 | 5.48 | 7.24 | PASS |
| inverse-surface/inverse-on-surface | `inverse-on-surface` | `inverse-surface` | 4.5 | 10.17 | 11.55 | PASS |
| inverse-surface/inverse-primary | `inverse-primary` | `inverse-surface` | 3.0 | 4.97 | 7.69 | PASS |
| surface/outline | `outline` | `surface` | 3.0 | 5.87 | 4.29 | PASS |
| surface/outline-variant | `outline-variant` | `surface` | 1.5 | 1.99 | 1.61 | PASS |
| surface-container-lowest/on-surface | `on-surface` | `surface-container-lowest` | 4.5 | 14.90 | 17.13 | PASS |
| surface-container-low/on-surface | `on-surface` | `surface-container-low` | 4.5 | 13.17 | 15.20 | PASS |
| surface-container/on-surface | `on-surface` | `surface-container` | 4.5 | 12.57 | 14.29 | PASS |
| surface-container-high/on-surface | `on-surface` | `surface-container-high` | 4.5 | 11.08 | 13.41 | PASS |
| surface-container-highest/on-surface | `on-surface` | `surface-container-highest` | 4.5 | 9.47 | 12.67 | PASS |
| surface-container/on-surface-variant | `on-surface-variant` | `surface-container` | 4.5 | 9.56 | 7.79 | PASS |
| surface-container-high/on-surface-variant | `on-surface-variant` | `surface-container-high` | 4.5 | 8.42 | 7.32 | PASS |
| surface-container-high/outline | `outline` | `surface-container-high` | 3.0 | 4.53 | 3.56 | PASS |
| surface-container-highest/outline | `outline` | `surface-container-highest` | 3.0 | 3.87 | 3.37 | PASS |
| surface/primary | `primary` | `surface` | 4.5 | 10.91 | 6.08 | PASS |
| surface-container/primary | `primary` | `surface-container` | 4.5 | 9.56 | 5.37 | PASS |
| surface-container-high/primary | `primary` | `surface-container-high` | 4.5 | 8.42 | 5.04 | PASS |
| surface/secondary | `secondary` | `surface` | 4.5 | 10.91 | 6.09 | PASS |
| surface/tertiary | `tertiary` | `surface` | 4.5 | 10.94 | 6.10 | PASS |
| surface/error | `error` | `surface` | 4.5 | 10.89 | 6.17 | PASS |
| surface-container-high/error | `error` | `surface-container-high` | 4.5 | 8.41 | 5.12 | PASS |
| surface-container-low/primary (elevated split button) | `primary` | `surface-container-low` | 4.5 | 10.02 | 5.72 | PASS |
| surface-container-highest/on-surface-variant (search view) | `on-surface-variant` | `surface-container-highest` | 4.5 | 7.20 | 6.91 | PASS |
| surface-container-highest/primary (progress track) | `primary` | `surface-container-highest` | 3.0 | 7.20 | 4.76 | PASS |
| primary/secondary-container (nav indicator glyph) | `on-secondary-container` | `secondary-container` | 4.5 | 7.19 | 13.24 | PASS |
| snackbar surface/inverse-primary action | `inverse-primary` | `inverse-surface` | 3.0 | 4.97 | 7.69 | PASS |

### 4.2 Component pairings actually used by the CSS layer

These are the foreground/background role combinations found by scanning every `color`/`background`/`border` declaration in the eight app stylesheets. (The CSS uses exactly these pairings — there are no arbitrary cross-role combinations; single failures are boundary colours, not text pairings.)

| Pair used by the CSS component layer | FG role | BG role | Floor | Dark ratio | Light ratio | Verdict |
|:--|:--|:--|--:|--:|--:|:--|
| filled button label | `on-primary` | `primary` | 4.5 | 7.71 | 6.44 | PASS |
| tonal button label | `on-secondary-container` | `secondary-container` | 4.5 | 7.19 | 13.24 | PASS |
| outlined button label on surface | `primary` | `surface` | 4.5 | 10.91 | 6.08 | PASS |
| text button label on surface | `primary` | `surface` | 4.5 | 10.91 | 6.08 | PASS |
| icon button icon on surface-container-high | `on-surface-variant` | `surface-container-high` | 4.5 | 8.42 | 7.32 | PASS |
| filter chip label (unselected) | `on-surface-variant` | `surface` | 4.5 | 10.91 | 8.81 | PASS |
| filter chip border (unselected) | `outline-variant` | `surface` | 3.0 | 1.99 | 1.61 | **FAIL** |
| filter chip selected | `on-secondary-container` | `secondary-container` | 4.5 | 7.19 | 13.24 | PASS |
| text field label/value | `on-surface` | `surface-container-lowest` | 4.5 | 14.90 | 17.13 | PASS |
| text field border | `outline` | `surface-container-lowest` | 3.0 | 6.10 | 4.55 | PASS |
| dialog body | `on-surface-variant` | `surface-container-high` | 4.5 | 8.42 | 7.32 | PASS |
| menu item label | `on-surface` | `surface-container-high` | 4.5 | 11.08 | 13.41 | PASS |
| menu item shortcut | `on-surface-variant` | `surface-container-high` | 4.5 | 8.42 | 7.32 | PASS |
| snackbar label | `inverse-on-surface` | `inverse-surface` | 4.5 | 10.17 | 11.55 | PASS |
| snackbar action | `inverse-primary` | `inverse-surface` | 3.0 | 4.97 | 7.69 | PASS |
| docked toolbar label | `on-surface` | `surface-container` | 4.5 | 12.57 | 14.29 | PASS |
| floating toolbar label | `on-surface` | `surface-container-high` | 4.5 | 11.08 | 13.41 | PASS |
| vibrant toolbar label | `on-primary-container` | `primary-container` | 4.5 | 7.23 | 13.32 | PASS |
| nav rail item (resting) | `on-surface-variant` | `surface-container-low` | 4.5 | 10.02 | 8.29 | PASS |
| nav rail item (active) | `on-secondary-container` | `secondary-container` | 4.5 | 7.19 | 13.24 | PASS |
| bottom nav item (resting) | `on-surface-variant` | `surface-container` | 4.5 | 9.56 | 7.79 | PASS |
| work card title | `on-surface` | `surface-container` | 4.5 | 12.57 | 14.29 | PASS |
| work card meta | `on-surface-variant` | `surface-container` | 4.5 | 9.56 | 7.79 | PASS |
| form error has border+on-surface text | `on-surface` | `surface-container-high` | 4.5 | 11.08 | 13.41 | PASS |
| focus ring on surface | `primary` | `surface` | 3.0 | 10.91 | 6.08 | PASS |
| focus ring on surface-container-high | `primary` | `surface-container-high` | 3.0 | 8.42 | 5.04 | PASS |
| scrollbar thumb | `outline-variant` | `surface` | 1.5 | 1.99 | 1.61 | PASS |

### 4.3 Reading presets (product palette, `--reading-*`)

| Preset | Body text | Muted text | Accent (links/emphasis) | Selected text | Selection highlight | Verdict |
|:--|--:|--:|--:|--:|--:|:--|
| warm-paper | 14.48 | 5.88 | 6.10 | 11.90 | 5.01 | PASS |
| sepia | 10.71 | 5.07 | 4.24 **FAIL** | 9.30 | 3.68 | **FAIL** — only the body-size accent/link pair (4.5 floor) |
| soft-sage | 11.72 | 5.07 | 5.07 | 10.05 | 4.35 | PASS |
| deep-slate | 12.69 | 7.40 | 7.37 | 8.09 | 4.69 | PASS |
| oled-black | 16.20 | 8.44 | 12.32 | 11.08 | 8.42 | PASS |

### 4.4 Live rendered contrast (headless Chromium)

| Capture set | Visible text nodes checked | Text contrast failures | Interactive boundary failures |
|:--|--:|--:|--:|
| 16 desktop route×theme captures (8 routes × light/dark) | 668 | **0** | 2–8 per route (all `outline-variant` borders — U2-5) |
| 2 mobile (390×844) Library captures (light/dark) | 28 | **0** | 5 per capture (same chips/search pill — U2-5) |
| Work detail with cover-adaptive dark palette | 34 | **0** | 0 |
| Work detail with cover-adaptive light palette | 34 | **0** | 0 |
| Reader (novel) light and dark | 22 + 22 | **0** | 2 per capture (search/account pill) |

Rendered minimums observed: surface/on-surface 14.35 (dark) / 16.16 (light); muted metadata 7.79–10.91; filled-button label 7.71 / 6.44; cover-adaptive palettes 6.89–19.26 on the detail page. **No dark-mode leak or wrong-pairing contrast failure was found on any route in either theme**; the only rendered contrast failure found in the whole audit is the stale-palette snackbar in U2-1 (1.62:1), which only occurs after a live theme switch.

### 4.5 Dynamic-color contrast sweep (generated palettes)

| Contrast level | Checks | Failures | Worst text pairs |
|:--|--:|--:|:--|
| −1.0 ("Low") | 5 184 | **1 056** | container on-pairs **3.01–3.03**, `on-surface-variant` on surface **4.02**, `outline` on surface 2.01 (3:1 floor) |
| −0.5 ("Muted") | 5 184 | **768** | container on-pairs **3.77–3.79** |
| **0.0 / 0.25 / 0.4 (default) / 0.5 / 0.75 / 1.0** | 31 104 | **0** | min pair at default Dms/smart/0.4: 4.62 (light), 5.07 (dark) |
| 11 live demo cover palettes (20 pair checks each, both modes) | 440 | **0** | min 4.63 |

Conclusion: with **any contrast level ≥ M3 standard (0.0)** the generated palettes satisfy the 4.5:1 / 3:1 floors for all canonical pairs across all specs/variants/seeds. Total across both below-standard levels: **1 824** failures out of 10 368 checks (the 1 056 at −1.0 plus 768 at −0.5; note `outline`/`on-surface-variant` rows only fail at −1.0). The failures are confined to the app's **below-standard** levels (U2-3).

---

## 5. Findings

**Findings overview table** (details, full evidence and fixes in the subsections below):

| ID | Severity | Area | M3 checklist IDs | Expected per M3 (source) | Fix summary |
|:--|:--|:--|:--|:--|:--|
| U2-1 | **MAJOR** | Theme switch vs cover-adaptive palette | M3-C10, M3-C06, M3-C12 | Both schemes re-assign all roles on switch ([Color roles](https://m3.material.io/styles/color/roles)); 4.5:1 text ([Color contrast](https://m3.material.io/foundations/designing/color-contrast)) | Subscribe the palette handle to `luthesca:thememodechange` and call `theme.setMode(...)`+repaint (or clear overrides + rerender) |
| U2-2 | **MAJOR** | "System"/auto theme | M3-C10, M3-C12 | Light+dark schemes selected by system appearance ([Color roles](https://m3.material.io/styles/color/roles)) | Resolve auto to light/dark and set `data-theme` (plus media listener) or add `prefers-color-scheme` CSS block |
| U2-3 | **MAJOR** | Contrast levels | M3-C08, M3-C06, M3-C12 | standard (default)/medium ≥3:1/high 7:1, both themes ([Color system overview](https://m3.material.io/styles/color/system/overview)); body ≥4.5:1 ([Color contrast](https://m3.material.io/foundations/designing/color-contrast)) | Clamp to 0..=1, relabel medium/high, make the knob affect the resting palette, add ≥4.5:1 tests per level |
| U2-4 | **MAJOR** | Chips: colour-only selection | M3-C11, M3-E09 | Non-colour cue for state ([Lists accessibility](https://m3.material.io/components/lists/accessibility); [Segmented buttons accessibility](https://m3.material.io/components/segmented-buttons/accessibility)) | Add the `#i-check` icon to every production chip (as in `gallery.html`) |
| U2-5 | MINOR | outline-variant target boundaries | M3-C07, M3-C12 | Target boundaries ≥3:1; M3 names filter/input chips as a "don't" for outline-variant boundaries ([Color roles](https://m3.material.io/styles/color/roles); [Chips accessibility](https://m3.material.io/components/chips/accessibility); [Color contrast](https://m3.material.io/foundations/designing/color-contrast)) | Use `outline` for chips/preset/account-switch borders or drop app-added pill borders |
| U2-6 | MINOR | Dynamic palette completeness (32/49) | M3-C09, M3-C05, M3-C01 | Fixed/inverse roles generated and paired with their parents ([Color roles](https://m3.material.io/styles/color/roles); [How the system works](https://m3.material.io/styles/color/system/how-the-system-works)) | Emit 49 roles (fixed/inverse/dim/bright) or at least derive inverse-primary; bump cache generator |
| U2-7 | MINOR | Sepia reading accent | M3-C06, M3-T07 | Body text ≥4.5:1 ([Color contrast](https://m3.material.io/foundations/designing/color-contrast)); links underlined+primary/tertiary ([Applying type](https://m3.material.io/styles/typography/applying-type)) | Darken sepia accent to ~`#7a5c30` (5.24:1) |
| U2-8 | MINOR | Palette swatches always dark | M3-C10, M3-C05 | Show the active scheme ([Color roles](https://m3.material.io/styles/color/roles)) | Select `palette[mode]` and refresh on theme change |
| U2-9 | MINOR (decision) | Dynamic tone mapping vs Table C-1 | M3-C03 (baseline) vs M3-C09; M3-C13 | Canonical tone mapping (Table C-1) vs 2025 dynamic spec ([How the system works](https://m3.material.io/styles/color/system/how-the-system-works); [MCU spec2025](https://github.com/material-foundation/material-color-utilities/blob/main/typescript/dynamiccolor/color_spec_2025.ts)) | Document the 2025-spec choice in §B.1.1, or default to `Spec::Spec2021` for strict Table C-1 tones |
| U2-10 | MINOR | Container-role mapping | M3-C01, M3-C04 | Official component container roles ([Menus](https://m3.material.io/components/menus); [Toolbars](https://m3.material.io/components/toolbars)) | Align menu/toolbar/nav aliases with official roles or document deviation |
| U2-11 | MINOR | Reader HUD selected colour | M3-E09, M3-C05 | Activated = secondary-container/on-secondary-container ([State layers](https://m3.material.io/foundations/interaction/states/state-layers)) | Swap to secondary-container pair in `reader.css:381-384` |
| U2-12 | MINOR | Dialog scrim 40 % hardcoded | M3-C01, M3-C12, M3-E04 | Scrim role at 32 %; colours via role tokens ([Elevation tokens](https://m3.material.io/styles/elevation/tokens)) | `color-mix(in srgb, var(--md-sys-color-scrim) 32%, transparent)` |
| U2-13 | NIT | State-layer convention/coverage | M3-E05, M3-E11, M3-C14 | State layers at fixed opacities, full state coverage ([State layers](https://m3.material.io/foundations/interaction/states/state-layers); [Applying states](https://m3.material.io/foundations/interaction/states/applying-states)) | Pick 10 % or official-web-token 12 % convention, document; add tonal/outlined button layers |
| U2-14 | NIT | Duplicated raw palette values | M3-C01, M3-C12 | No raw palette hex outside the token layer ([Color roles](https://m3.material.io/styles/color/roles); [Design tokens](https://m3.material.io/foundations/design-tokens/overview)) | Single-source reading presets; use `--md-sys-color-shadow` in elevation tokens |

### U2-1 · MAJOR — Light/dark switch leaves a cover-adaptive palette in the previous mode

| | |
|:--|:--|
| **Area** | Dynamic color / light–dark consistency / global theming |
| **M3 checklist IDs** | **M3-C10 (MUST)**, **M3-C06 (MUST — measured 1.62:1)**, M3-C12 (SHOULD) |
| **Evidence (source)** | `web/js/views/series.js:47` applies the palette **once** at mount (`applyWorkPalette(work, { mode: ctx.themeMode?.() ?? "dark" })`); `web/js/views/wasm-client.js:181-224` writes the 32 roles as inline `style` properties on `<html>` (inline style outranks `:root[data-theme="light"]`); `web/js/shell.js:520-526` + `web/js/components.js:700-710` only switch `data-theme`; `series.js` registers no `luthesca:thememodechange` listener, and `shell.applyTheme` does not clear/refresh the palette. |
| **Evidence (measured, live)** | Dark→light toggle while on `/works/01a249db-…b71621ca50`: `document.documentElement.dataset.theme = "light"`, **32/32** inline roles still equal the **dark** palette; `.series-hero__title` still `#ffffff` on `#130d0b` (19.26:1, i.e. the page remains dark in light mode). Reverse toggle: 32/32 inline roles still equal the **light** palette. In the stale light state, the snackbar action measured **1.62:1** (`rgb(208,188,255)` on `rgb(255,248,246)`) — unreadable UI text/action. `.nix-state/audit-color/browser-dynamic.json`. |
| **Evidence (screenshots)** | `.nix-state/audit-color/shots/dynamic-light-stale-after-toggle.png` (theme=light, page still dark), `dynamic-dark-stale-after-toggle.png` (theme=dark, page still light), `dynamic-stale-snackbar.png`. |
| **Expected per M3** | Both schemes are derived from the same role set; switching light/dark must re-assign every role/component with no per-component dark palette. "Dark theme colors are also automatically assigned" ([Color roles](https://m3.material.io/styles/color/roles)); 4.5:1 body text ([Color contrast](https://m3.material.io/foundations/designing/color-contrast)). |
| **Suggested fix** | Keep the palette engine handle in the view context and subscribe to the app's existing `luthesca:thememodechange` event: `handle.theme.setMode(mode, performance.now()/1000, true)` + `paintThemeNow(handle.theme)` (the WASM engine already implements `set_mode`/crossfade, `crates/luthesca-wasm/src/theme.rs:314-330`). Alternatively, in `shell.applyTheme`, call `clearThemeOverrides()` from `wasm-client.js` and `ctx.rerender()` so the view re-applies the palette in the new mode. Add an E2E assertion: toggle theme on a work page, then `document.documentElement.style` must contain the `work.palette[mode]` values (not the previous mode's). |

### U2-2 · MAJOR — "System"/auto theme never follows `prefers-color-scheme`

| | |
|:--|:--|
| **Area** | Light/dark scheme switching / token architecture |
| **M3 checklist IDs** | **M3-C10 (MUST)**, M3-C12 (SHOULD) |
| **Evidence (source)** | `web/js/components.js:700-710`: `setTheme("auto")` **deletes** `data-theme` (leaves the attribute unset); `web/css/tokens.css:18-19` declares `color-scheme: dark` and the dark role block on `:root`, the light block only on `:root[data-theme="light"]` (`tokens.css:98`). `grep -rn "prefers-color-scheme" web/css` returns **nothing** — there is no media-query fallback. `web/js/shell.js:130-135,520-522` only resolve the *reported* mode. |
| **Evidence (measured, live)** | Emulated `prefers-color-scheme: light`, then `applyTheme('auto')`: `datasetTheme = null`, JS `currentTheme() = "light"`, `matchMedia(...) = true`, but computed `--md-sys-color-surface = #141218` and `--md-sys-color-on-surface = #e6e0e9` (**dark palette**). `.nix-state/audit-color/browser-dynamic.json` → `other.autoTheme`. The Shell/avatar icons therefore say "light" while everything paints dark. |
| **Expected per M3** | A pre-derived light and dark scheme from the same role set, selected automatically by the OS/appearance setting; contrast must hold in both ([Color roles](https://m3.material.io/styles/color/roles), [Color system overview](https://m3.material.io/styles/color/system/overview)). |
| **Suggested fix** | In `setTheme("auto")` keep the preference but resolve and **apply** the effective mode: `root.dataset.theme = matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark"`, register a `matchMedia(...).addEventListener("change", ...)` to re-apply, and keep the "auto" preference separately (localStorage/account pref). Pure-CSS alternative: add `@media (prefers-color-scheme: light) { :root:not([data-theme]) { …light role block… } }` and keep it in sync with `:root[data-theme="light"]` (single shared token list). |

### U2-3 · MAJOR — M3 contrast-level model diverges; below-standard levels break text contrast

| | |
|:--|:--|
| **Area** | Dynamic color contrast levels / accessibility knobs |
| **M3 checklist IDs** | **M3-C08 (SHOULD)**, **M3-C06 (MUST)**, M3-C12 |
| **Evidence (source)** | `crates/luthesca-theme/src/scheme.rs:35` `DEFAULT_CONTRAST = 0.4` (M3 standard is 0.0; the doc comment says "roughly 40% more separation"); `web/js/views/settings.js:91-93` exposes `Low (-1.0)`, `Muted (-0.5)`, `Standard (0.0)`, `High (0.5)`, `Maximum (1.0)` — negative levels are *below* M3's standard floor and the labels do not map to M3 standard/medium(0.5)/high(1.0); `settings.js:394-401` displays a default of **0.0** while the palette engine actually runs at **0.4**; `crates/luthesca-wasm/src/theme.rs:334-356` (`set_options`) regenerates only when a seed scheme exists — the resting CSS palette is never contrast-adjusted; the Settings page loads the engine with no scheme, so the knob is a no-op there. |
| **Evidence (measured, live)** | On `/settings` after setting Contrast = Maximum (1.0): `--md-sys-color-primary` before = after = `#d0bcff` (**no change**). `.nix-state/audit-color/browser-dynamic.json` → `other.contrastKnob`. |
| **Evidence (sweep)** | 41 472 computed ratios (`.nix-state/audit-color/sweep3.tsv`): at the below-standard levels (**−1.0/−0.5**) — **1 824 failures** in 10 368 checks; min text pairs `primary/secondary/tertiary/error-container` on-colours **3.01–3.03:1** (−1.0) and **3.77–3.79:1** (−0.5), `on-surface-variant` on surface **4.02:1** (−1.0); at **0.0/0.25/0.4 (shipped default)/0.5/0.75/1.0** — **0 failures** (min 4.62). |
| **Expected per M3** | Three contrast levels on top of light/dark — **standard** (default, mixed hierarchy), **medium** (minimum 3:1) and **high** (7:1 for essential elements) — applied to both themes; body text ≥4.5:1 ([Color system overview](https://m3.material.io/styles/color/system/overview), [Color contrast](https://m3.material.io/foundations/designing/color-contrast)). |
| **Suggested fix** | (1) Clamp the knob to `0..=1` and remove/relabel the negative levels as M3 standard(0.0)/medium(0.5)/high(1.0); (2) make the displayed default equal the engine default (0.0, or keep 0.4 but display it); (3) generate per-level **resting** token sets in both themes (if the resting palette must stay static, ship three pre-computed `:root` role blocks or derive them from a neutral seed at boot) so the setting visibly affects the whole app, not just seed-driven pages; (4) add a `luthesca-theme` test asserting all canonical text pairs ≥4.5:1 at standard/medium and ≥7:1 for essential pairs at high. |

### U2-4 · MAJOR — Selected filter/theme chips are conveyed by colour alone

| | |
|:--|:--|
| **Area** | Selection state / non-colour state cue |
| **M3 checklist IDs** | **M3-C11 (MUST)**, M3-E09 (MUST) |
| **Evidence (source)** | Production chips are built text-only: `web/js/views/library.js:199-213` (`h("button", {class:"filter-chip", text: entry.label, attrs:{"aria-pressed":…}})`) and the Settings theme chips `web/js/views/settings.js:74-81`. The check-mark only renders when the markup contains `.filter-chip__check` (`web/css/components.css:242-243`), and only `web/gallery.html:494-507` adds it. Selected state = `secondary-container` fill + no border + no icon (`components.css:238-241`). |
| **Evidence (live)** | Library screenshot: the "All" chip is distinguished from "Mangas/Novels/Books" only by the lavender fill (no visual cue besides colour; `aria-pressed` is screen-reader only). `shots/route-library-dark.png`, `shots/route-library-light.png`; Settings theme row likewise (`shots/route-settings-dark.png`). Live DOM probe of the real views: `/library` chips `All/Mangas/Novels/Books` and `/settings` `Light/Dark/System` all report `hasCheckChild = false` (no `.filter-chip__check`/`svg` child); selected state = `background rgb(74,68,88)` only (`.nix-state/audit-color/browser-chips.json`). |
| **Expected per M3** | "Don't rely on colour as the only visual cue" ([Lists accessibility](https://m3.material.io/components/lists/accessibility)); segmented buttons use "both a checkmark icon and a colour change" ([Segmented buttons accessibility](https://m3.material.io/components/segmented-buttons/accessibility)); activated components change container/content colours *and* stay distinguishable by a non-colour cue. |
| **Suggested fix** | Prepend the existing icon to every production chip, exactly as the gallery does: `<svg class="filter-chip__check" aria-hidden="true"><use href="#i-check"/></svg>` (Library, Settings, Admin/Collections filter rows). Keep `aria-pressed`. Cheap alternative: CSS `[aria-pressed="true"]::before { content:""; …mask:url(#i-check) }`. Add a screenshot assertion that the selected chip contains a visible `::before`/child icon. |

### U2-5 · MINOR — Interactive boundaries below 3:1 (`outline-variant` used as target outline)

| | |
|:--|:--|
| **Area** | Component boundary contrast / role semantics |
| **M3 checklist IDs** | **M3-C07 (MUST)**, M3-C12 |
| **Evidence** | `.filter-chip` border `--md-sys-color-outline-variant` (`web/css/components.css:229`) → **1.99:1** dark (`#49454f` on `#141218`), **1.61:1** light (`#cac4d0` on `#faf8f5`). Same pattern: `.search-pill` (`web/css/shell.css:85-99`, **1.54 / 1.33**), `.account-pill` (`shell.css:125-139`, **1.74 / 1.42**), `.preset-card` (`web/css/surfaces.css:304-311`, **1.74 / 1.42**), `.account-switch-item` (`surfaces.css:401-408`, **1.74 / 1.42**). Live boundary scan found 2–8 such controls per route (`browser-routes.json`). Official M3 flat filter-chip unselected outline token is **`outline`**, not `outline-variant` (`_md-comp-filter-chip.scss`: `flat-unselected-outline-color → outline`); `outline` on surface passes (**5.87 dark / 4.29 light**). M3 names input and filter chips explicitly in the colour-roles "don't": *"Don't use the outline variant color to create visual hierarchy or define the visual boundary of targets. Instead, use the outline color or another color providing 3:1 contrast with the surface color"* ([Color roles](https://m3.material.io/styles/color/roles), image caption "Outline variant color incorrectly used for input and filter chips"), and the Chips accessibility guidance says: *"Use the outline color role, instead of outline variant, to ensure a minimum 3:1 contrast"* ([Chips — Accessibility](https://m3.material.io/components/chips/accessibility)). |
| **Mitigation** | The M3-C07 alternative ("ensure inner content provides the required contrast") is met: all these controls have labels/icons at 7.8–10.9:1. Hence MINOR, not MAJOR. |
| **Expected per M3** | Target boundaries distinguishable ≥3:1; **do not use `outline-variant` to define the visual boundary of targets** ([Color roles — outline-variant](https://m3.material.io/styles/color/roles)), [Color contrast](https://m3.material.io/foundations/designing/color-contrast). |
| **Suggested fix** | `border: 1px solid var(--md-sys-color-outline)` for `.filter-chip`, `.preset-card`, `.account-switch-item`; for `.search-pill`/`.account-pill` either drop the app-added border (the M3 search bar has no outline; the container tone separates it) or use `outline`. Add a computed-style regression check (`border vs effective background ≥ 3:1`). |

### U2-6 · MINOR — Dynamic palette emits 32/49 roles; fixed/inverse/secondary surfaces stay at resting values

| | |
|:--|:--|
| **Area** | Dynamic color completeness / semantic consistency |
| **M3 checklist IDs** | M3-C09 (SHOULD), M3-C05 (MUST pairings), M3-C01 (MUST role system) |
| **Evidence** | `crates/luthesca-theme/src/palette.rs:29-32` (`ROLE_COUNT = 32`), `Role::ALL` (`palette.rs:91-123`) omits `inverse-primary`, `surface-dim`, `surface-bright`, the 12 fixed-accent roles and `scrim`/`shadow`. Server cache rows and `work.palette.dark/light` contain exactly 32 keys (`.nix-state/audit-color/dynamic-palettes.json`); `wasm-client.js:181-224` applies exactly `roleNames()` = 32; `tokens.css:28-49/105-126` defines the fixed roles but they never change with a cover palette, and `tokens.css:89/165` maps snackbar action to `inverse-primary`. |
| **Evidence (live)** | With a cover palette active, the snackbar computed **background `#fff8f6`** (dynamic `inverse-surface` inline) while its action stayed **`#6750a4`** (static resting `inverse-primary`); contrast 6.14:1 passes but the hue belongs to a different palette. After the theme toggle the same pairing drops to **1.62:1** (U2-1). `browser-dynamic.json` → `dynamic.snackbar`, `dynamic.other`. |
| **Expected per M3** | Fixed accent roles "maintain the same tone in light and dark themes" and dynamic schemes change all roles coherently ([Color roles](https://m3.material.io/styles/color/roles)); on-/inverse roles only pair with their own parents ([Color roles — pairing](https://m3.material.io/styles/color/roles)); dynamic color generates "26 standard roles" plus the optional add-ons ([How the system works](https://m3.material.io/styles/color/system/how-the-system-works)). |
| **Suggested fix** | Extend the scheme to the full 49-role map: add `inverse_primary`, `surface_dim`, `surface_bright`, the 12 fixed roles (computed at `isDark=false, contrastLevel=0` per the official spec, exactly as MCU `primaryFixed()` etc.) and constant `scrim`/`shadow`; bump `ThemeOptions::generator()` + `cover_color` schema (cache invalidation) and keep `Role::match`/`css_token` exhaustive (the existing crate test iterates `Role::ALL`, so it will cover the new roles). Minimal interim fix: stop consuming `inverse-primary` in the snackbar (use `primary`/`on-primary`, or alias `inverse-primary` to the dynamic `primary`), so no static role leaks into a dynamic page. |

### U2-7 · MINOR — Sepia reading preset accent text is 4.24:1

| | |
|:--|:--|
| **Area** | Reading presets / link contrast |
| **M3 checklist IDs** | **M3-C06 (MUST)**, M3-T07 (links) |
| **Evidence** | `web/css/tokens.css:434,437`: sepia `--reading-bg: #f4ecd8`, `--reading-accent: #8a6a3b` → **4.24:1** (body-size text). `--reading-accent` is used for prose links (`web/css/reader.css:210-214`, body-size, underlined) and for the current in-chapter search highlight (`reader.css:249-253`: background accent + foreground `--reading-bg`, the same 4.24:1 pair). Other presets: warm-paper 6.10, soft-sage 5.07, deep-slate 7.37, OLED 12.32 (all pass). |
| **Expected per M3** | Small body text ≥4.5:1 ([Color contrast](https://m3.material.io/foundations/designing/color-contrast)); links underlined and primary/tertiary-coloured ([Applying type](https://m3.material.io/styles/typography/applying-type)) — underlining is implemented, so only contrast fails. |
| **Suggested fix** | Darken the sepia accent to e.g. `#7a5c30` (**5.24:1**) or `#7d5f34` (**5.01:1**); keep `--reading-selection`/highlight pairs above 3:1 (currently 3.68 with the highlight colour; recompute after the change). Add the reading-preset pairs to the automated contrast test set. |

### U2-8 · MINOR — Cover-palette swatches always render the dark scheme, even in light mode

| | |
|:--|:--|
| **Area** | Light/dark consistency of cover-adaptive colour |
| **M3 checklist IDs** | M3-C10 (MUST), M3-C05 |
| **Evidence** | `web/js/views/series.js:252-261` (`buildPaletteSwatches`) unconditionally reads `palette.dark[role]` for `primary/secondary/tertiary/surface`. Live light-theme detail page: the hero swatch row ends in a near-black `surface` swatch while the page is warm-paper light (light palette surface = `#fff4f2`); dark palette surface = `#130d0b`. `shots/route-work-detail-light.png` vs `shots/route-work-detail-dark.png`. |
| **Expected per M3** | The light and dark schemes are both derived from the same role set and the UI must show the mode that is active ([Color roles](https://m3.material.io/styles/color/roles)). |
| **Suggested fix** | Select the palette by active mode: `const mode = ctx.themeMode(); … palette[mode][role]`, and refresh on `luthesca:thememodechange` (same lifecycle fix as U2-1). |

### U2-9 · MINOR (documentation decision) — Dynamic schemes follow the M3-2025 spec, not checklist Table C-1

| | |
|:--|:--|
| **Area** | Tone mapping of generated (cover-seeded) palettes |
| **M3 checklist IDs** | M3-C03 (MUST in U1) vs M3-C09 (dynamic color); M3-C13 |
| **Evidence** | `luthesca-theme` defaults to `Spec::Dms` (`crates/luthesca-theme/src/scheme.rs:208-220`), which builds on `SpecVersion::Spec2025`. Measured HCT tones of the 11 live palettes (`.nix-state/audit-color/dynamic-analysis.json`): dark `on_primary_container` ≈ tone **7** vs canonical 90 (mean Δ −82.7), dark `primary_container` ≈ **68** vs 30 (Δ +37.7), dark `on_surface` **100** vs 90 (Δ +10), dark `surface_container_lowest` **0** vs 4, light `primary_container` ≈ **47** vs 90 (Δ −43), light `outline_variant` **52.7** vs 80 (Δ −27.3), light `on_primary` **95.7** vs 100. Contrast is preserved (0/11 cover-palette failures; sweep 0 failures at contrast ≥0). The same tone curves are in Google's official engine: `color_spec_2025.ts` sets dark `surface` tone 4, derives `onSurface` from a 9/11:1 contrast curve and `onPrimary` from `getCurve(6)` ([official source](https://github.com/material-foundation/material-color-utilities/blob/main/typescript/dynamiccolor/color_spec_2025.ts)); the Rust crate is a faithful port (same values reproduced by the scratch engine). U1's Table C-1 is read from the **baseline** web token map v0_192, so the dynamic path is a legitimate spec evolution rather than a port bug. |
| **Expected / decision** | M3-C03 requires canonical tones; M3-C09 requires the 2025-style dynamic algorithm. Recommendation: **document** that cover-adaptive palettes use the M3-2025 dynamic spec while the resting tokens use the baseline table (extend blueprint §B.1.1), or set `default_spec = Spec2021` (`scheme.rs:48-52`) if strict Table C-1 mapping is a hard product requirement — `Spec2021` reproduces Table C-1 exactly (sweep tone rows: dark primary 80.1/on-primary 20.1/surface 5.8, light on-primary 100/primary-container 90). Either way, keep the contrast tests. |
| **Source** | [How the system works](https://m3.material.io/styles/color/system/how-the-system-works) · [Dynamic color](https://m3.material.io/styles/color/dynamic/choosing-a-source) · [MCU spec2025 (official implementation)](https://github.com/material-foundation/material-color-utilities/blob/main/typescript/dynamiccolor/color_spec_2025.ts) |
| **Suggested fix** | Add one sentence to blueprint §B.1.1 recording that cover-adaptive palettes intentionally follow the M3-2025 dynamic spec (with the MCU link) while resting tokens follow the baseline Table C-1; if strict Table C-1 tones are required instead, change `Spec::default()` to `Spec2021` (`crates/luthesca-theme/src/scheme.rs:208-220`) and regenerate the palette cache (bump `ThemeOptions::generator()`), then re-run the contrast sweep. |

### U2-10 · MINOR — Container-role mapping deviates from official component tokens

| | |
|:--|:--|
| **Area** | Semantic role mapping (surfaces) |
| **M3 checklist IDs** | M3-C01 (MUST — role semantics/hierarchy), M3-C04 (tone-based surfaces) |
| **Evidence** | Menu surface alias = `surface-container-high` (`web/css/tokens.css:79,155`); official baseline menu container = `surface-container` (`_md-comp-menu.scss`) and the M3-Expressive vertical menu standard mapping lists **Surface container low** ([Menus — Color](https://m3.material.io/components/menus)) → app is one step too high. Floating toolbar = `surface-container-high` (`tokens.css:84,160`); official floating toolbar colour roles list **Surface container** ([Toolbars — Color](https://m3.material.io/components/toolbars)). Nav rail/drawer background = `surface-container-low` (`web/css/layout.css:393-414`); official nav rail container = `surface`, standard drawer container = `surface` (modal drawer `surface-container-low`). Contrast is unaffected; this is a hierarchy/role-semantics deviation. |
| **Suggested fix** | Align aliases with the documented roles (`--md-sys-color-menu-surface: surface-container` for baseline menus, or `surface-container-low` for the Expressive vertical menu; `--md-sys-color-toolbar-floating: surface-container`; rail `surface`; standard drawer `surface`) — or record the deviation as a deliberate expressive choice in §B.1.3 and keep it out of the "M3 token" list. |

### U2-11 · MINOR — Selected reader-HUD toggle uses `primary-container` instead of `secondary-container`

| | |
|:--|:--|
| **Area** | Activated/selected component colours |
| **M3 checklist IDs** | **M3-E09 (MUST — "activated components use secondary container … and change content colour to on secondary container")**, M3-C05 |
| **Evidence** | `web/css/reader.css:381-384`: `.novel-hud__button[aria-pressed="true"] { background: var(--md-sys-color-primary-container); color: var(--md-sys-color-on-primary-container); }`. Everywhere else the app follows the rule (`components.css:58-60` icon buttons, nav bar/rail/drawer pills, chapter rows, search results all use `secondary-container`/`on-secondary-container`). |
| **Expected per M3** | Selected/activated components use `secondary-container` + `on-secondary-container` ([State layers — activated states](https://m3.material.io/foundations/interaction/states/state-layers)). |
| **Suggested fix** | Swap the two declarations to `secondary-container`/`on-secondary-container`; keep the pill/indicator shape cue. |

### U2-12 · MINOR — Dialog scrim hardcoded at 40 % instead of the scrim role at 32 %

| | |
|:--|:--|
| **Area** | Scrim role / token indirection |
| **M3 checklist IDs** | M3-C01 (MUST — no ad-hoc palette hex), M3-C12 (SHOULD); M3-E04 context |
| **Evidence** | `web/css/components.css:327`: `dialog.dialog::backdrop, dialog.sheet::backdrop { background: rgb(0 0 0 / 40%); }`. Live computed `getComputedStyle(dialog,'::backdrop').backgroundColor = rgba(0,0,0,0.4)` (`browser-dynamic.json` → `other.scrim`). `--md-sys-color-scrim` is defined (`tokens.css:74,151`) but never referenced anywhere else in the CSS. The M3 elevation guidance fetched by U1 states: "Scrims use the scrim color role at an opacity of **32%**" (`m3-checklist` sources: [Elevation tokens](https://m3.material.io/styles/elevation/tokens); cached page `.nix-state/m3-sources/pages/styles_elevation.md:286`). |
| **Expected per M3** | Modal scrim = scrim role colour at 32 % opacity; colours resolve through role tokens, not raw palette values ([Color roles](https://m3.material.io/styles/color/roles)). |
| **Suggested fix** | `background: color-mix(in srgb, var(--md-sys-color-scrim) 32%, transparent);` (fallback `rgb(0 0 0 / 32%)` only if `color-mix` support is a concern — the app already uses `color-mix` elsewhere). One-line change; applies to both dialog and sheet backdrops. |

### U2-13 · NIT — State-layer convention and coverage

| | |
|:--|:--|
| **Area** | State layers / interaction feedback (cross-ref U3 states, U6 a11y) |
| **M3 checklist IDs** | M3-E05 (MUST), M3-E11 (SHOULD), M3-C14 (SHOULD) |
| **Evidence** | Tokens: hover 0.08 ✓, focus **0.12**, pressed **0.12**, dragged 0.16, disabled content 0.38 / container 0.12 (`web/css/tokens.css:381-386`). M3 state-layer guidance says hover 8 %, focus 10 %, pressed 10 %, dragged 16 %; U1's M3-E05 explicitly notes the official web tokens still ship focus/pressed **0.12** and asks auditors to record the convention — Luthesca follows the official **web-token** convention, so this is recorded, not scored as a violation. Coverage gaps: `.button--filled` and `.button--text` have hover layers, but `.button--tonal`/`.button--outlined` have **no** hover/pressed layer (`components.css:38-46`), and no `.button:active` pressed layer exists for any variant. `.menu-item`, `.icon-button`, `.filter-chip`, `.search-result`, `.chapter-row` do have hover/focus layers; focus rings are `2px primary` (`components.css:21-23`) at 8.4–10.9:1 vs surfaces. |
| **Suggested fix** | Consider exactly one convention (either 10 % per M3 body text or 0.12 per official web tokens) and document it; add tonal/outlined button hover+pressed state layers using the content (`on-secondary-container`/`primary`) colour, and a `.button:active` layer. Hand detailed state-matrix scoring to U3/U6. |

### U2-14 · NIT — Duplicated raw palette values outside the token layer

| | |
|:--|:--|
| **Area** | Token hygiene |
| **M3 checklist IDs** | M3-C01 (MUST — "no raw palette hex outside the token layer"), M3-C12 |
| **Evidence** | The five reading presets are defined once in `web/css/tokens.css:423-467`, again as swatch colours in `web/css/surfaces.css:326-348` and `web/css/reader.css:581-585` — three copies of the same 30 hex values (currently matching; drift risk). `web/css/reader_manga.css:40` hardcodes `--manga-stage-bg: #08070a` for the image stage (app-specific surface). Elevation tokens `web/css/tokens.css:363-375` hardcode `rgb(0 0 0 / 30%)`/`15%` shadows instead of using the `--md-sys-color-shadow` role (which is defined and unused elsewhere). Reading preset/reader stage colours are product-mandated additions outside the M3 role set (documented in §B.1.1), so no contrast/role violation — this is maintainability/token-purity. |
| **Suggested fix** | Single-source the reading presets (e.g. the `[data-reading-preset]` token blocks are the source; swatches use `var(--reading-bg)`/`var(--reading-accent)`); reference `var(--md-sys-color-shadow)` in the elevation token definitions; document `--manga-stage-bg` as an app-specific reading-chrome token next to the presets. |

---

## 6. PASS list — audited and compliant

| # | M3 item | Result / evidence |
|:--|:--|:--|
| P1 | **M3-C01** M3 colour-role system (26 standard + add-ons) | **PASS.** All **49** official role properties exist in both themes (`tokens.css:24-76/101-153`), no missing/extra names; `components/layout/shell/views.css` contain **0 raw hex** colour values (only role vars); scratch grep found raw hex only in deliberate reading-preset/reader-stage definitions and the scrim/shadow cases reported above. |
| P2 | **M3-C02** HCT tonal palettes 0–100 | **PASS.** Engine is the official-derived `material-colors` HCT solver (same crate native + WASM); resting roles resolve to canonical tones (dark 49/49 exact; light within 1.7 tone, hue/chroma intentionally warm-paper); no tone drift from hue/chroma changes. |
| P3 | **M3-C03** canonical static role→tone mapping | **PASS (static layer).** Dark 49/49 hex-identical to the official v0_192 baseline (47 exact + `#000`≡`#000000`); light accent/error/outline/inverse roles exact and surface family tone-preserving (Table in §3). Dynamic path divergence is U2-9. |
| P4 | **M3-C04** tone-based surfaces; surface-tint deprecated | **PASS.** All five `surface-container-*` roles + `surface-dim/bright` present in both themes; no elevation tint overlays; `surface-tint` token unused by any component. |
| P5 | **M3-C05** only pair on-* with parents | **PASS.** Every CSS `color`/`background`/`border` combination resolves to documented M3 pairings (§4.2); 37/37 canonical pairings pass both themes in the static layer (one boundary-only exception is U2-5); live scan found no arbitrary cross-role text pairing. (Dynamic `inverse-primary` leakage is U2-6.) |
| P6 | **M3-C06** ≥4.5:1 body / ≥3:1 large/UI | **PASS for the shipped UI.** Measured: surface/on-surface 14.35 dark & 16.16 light; on-surface-variant 10.91/8.81; filled button 7.71/6.44; muted metadata 7.3–10.9; inverse snackbar 10.17/11.55; **0 text failures across 696 rendered nodes in 18 route/theme captures**; focus ring 10.91/6.08. Exceptions: below-standard contrast levels (U2-3), sepia accent (U2-7), stale snackbar (U2-1). |
| P7 | **M3-C07** target boundaries ≥3:1 | **PASS for buttons/text fields.** Outlined buttons and all text/select fields use `outline` (5.87 dark / 4.29–4.55 light vs surface, ≥3:1); failure case is the `outline-variant` set in U2-5. |
| P8 | **M3-C09** dynamic colour from one source | **PASS.** Cover → `QuantizerCelebi` (128 clusters, 112 px sample) + Hasler–Süsstrunk colourfulness → `VariantChoice::Smart` (>70 Vibrant, 20–70 TonalSpot, 6–20 Neutral, <6 Monochrome; demo resolved 10× tonal_spot + 1× monochrome) → complete light+dark palettes; deterministic (crate tests); **crate vs server cache: 0 role diffs (11 palettes × 2 modes)**; **WASM vs server cache: 0 role diffs** for `applySeedHex('#915e52', 54.2)` both modes; PaletteMotion 160 ms crossfade with snap-first, retarget-without-jump and reduced-motion snap (crate tests, verified). Fixed-role completeness is U2-6. |
| P9 | **M3-C10** both light and dark schemes | **PASS (static + explicit toggle).** Complete 49-role light and dark token sets from the same role names; explicit Light/Dark toggle verified live on 8 routes × 2 themes (all render the matching palette, 0 contrast failures). Failing cases: theme switch with dynamic palette (U2-1) and System mode (U2-2). |
| P10 | **M3-C12** named role tokens / single semantic layer | **PASS.** `--md-sys-color-{kebab-case-role}` exactly mirrors the official token names; crate `Role::css_token()` tested to equal `--md-sys-color-` + name; server JSON uses the matching underscore role names, converted 1:1 by `roleNames()`/`apply_argbs`. |
| P11 | **M3-C13** vibrant (Expressive) schemes | **PASS (support present).** `Vibrant/Smart` variants and DMS raised accent chromas (primary/secondary/tertiary 40/28/36); sweep confirms contrast retained for vibrant/expressive/neutral/monochrome across both modes. Observation: the expressive "vibrant" menu/selection mapping (tertiary-based) is not used — menus are standard-only (cross-ref U4). |
| P12 | **M3-C14** state-layer colour from content | **PASS where implemented.** Filled button hover = `on-primary` over `primary`; tonal = `on-secondary-container`; text/icon/menu/chip/snackbar hovers use `currentColor`/`primary` correctly; disabled 0.38 content / 0.12 container tokens defined and used. Coverage gap in U2-13. |
| P13 | **M3-E09** activated = secondary-container | **PASS for nav bar/rail/drawer, icon buttons, chapter rows, search results, chips.** Only the novel-reader HUD toggle deviates (U2-11). |
| P14 | Reading presets (product palette) | **PASS except sepia accent.** Body text 10.71–16.20, muted 5.07–8.44, selection 8.09–11.90; all five presets independent of the cover palette as designed. |
| P15 | Scrim/shadow/inverse roles present | **PASS (definitions).** `scrim`, `shadow` black; `inverse-surface/on-surface/primary` present in both themes and snackbar uses the official inverse pairing; scrim *usage* is U2-12. |

---

## 7. M3 Expressive colour notes

- **Vibrant colour schemes:** supported through `VariantChoice::Vibrant/Expressive` + `Spec::Dms` raised chromas; visible in the settings palette-variant control; contrast preserved (P11). The M3 Expressive "vibrant" colour mapping for menus (tertiary-container selected item, per the Menus page) is **not implemented** — menus use the standard `secondary/tertiary`-free mapping; this is an optional RECOMMENDED enhancement (cross-ref U4, not a U2 finding).
- **Expressive surfaces/toolbars:** vibrant floating toolbar mapping (`primary-container` container, `on-primary-container` content) matches the official toolbar colour roles (verified against `components_toolbars.md`); standard floating toolbar/menu container roles are one step higher than the official roles (U2-10).
- **Emphasized/expressive type & motion:** out of U2 scope (U3/U6); the colour tokens they use are role-correct.
- **Contrast-level expressiveness:** M3-2025 dynamic spec curve behaviour is present via `Spec2025/Dms`; the app's exposed levels are the issue (U2-3).

---

## 8. Reproduction commands

```bash
# 0) prerequisites: demo server up (U0 demo.sh), nix devShell provides node+chromium
export XDG_CACHE_HOME="$PWD/.nix-cache" XDG_STATE_HOME="$PWD/.nix-state"

# 1) static token matrix + contrast tables (HCT tones via scratch binary)
python3 .nix-state/audit-color/tokens.py            # -> matrix.json / matrix.md

# 2) live cover-palette analysis (reads data/media.db read-only) + crate consistency
python3 .nix-state/audit-color/analyze_dynamic.py   # -> dynamic-analysis.json

# 3) dynamic-colour contrast sweep (41 472 ratios)
.nix-state/audit-color/tones/target/debug/audit-color-tones sweep > sweep.tsv

# 4) live headless-Chromium audit (18 route/theme captures, dynamic probes)
AUDIT_SECTIONS="dynamic,dialog,wasm" nix develop -c node .nix-state/audit-color/audit.mjs
AUDIT_SECTIONS="routes,mobile"       nix develop -c node .nix-state/audit-color/audit.mjs
#   screenshots: .nix-state/audit-color/shots/*.png
#   measurements: .nix-state/audit-color/browser-*.json
```

Scratch sources (not app code): `.nix-state/audit-color/{tokens.py,analyze_dynamic.py,audit.mjs,tones/}`; all measurement JSON/PNG artifacts in the same directory.

---

## 9. Uncertainties / limits

1. **U1 checklist baseline vs M3-2025 dynamic spec.** Table C-1 comes from the baseline web token map (v0_192). The app's dynamic default uses Google's official 2025 dynamic spec; U2-9 records the divergence as a documentation decision rather than a defect. If the product definition of "M3" is strictly baseline, the severity of U2-9 should be raised to MAJOR and the default spec switched to `Spec2021`.
2. **Screenshots:** U0's niri matrix had not produced files at audit time; visual evidence cites this audit's headless captures of the same live app (`shots/`). Map them to U0 captures when available; no visual conclusion depends on a single screenshot.
3. **Demo catalog diversity:** the demo's 11 cover palettes resolved to 10× TonalSpot + 1× Monochrome; Vibrant/Neutral/Expressive/monochrome extremes were exercised by the synthetic 1 728-scheme sweep, not by live covers (demo catalog contains no highly-vivid cover).
4. **Shared demo server:** the server revokes the previous session per login; one early headless run lost its session to the U0 admin login. All reported authenticated measurements were re-taken with the dedicated `auditor` account. Server was not restarted/reseeded.
5. **Reading-preset link contrast** was computed from token values (the Settings preview has no anchor element); the underline/colour usage was verified in CSS. Live reader pages were captured for visual confirmation.
6. **Focus indication** measurement via programmatic `element.focus()` was inconclusive (`outline-style: none`, `:focus-visible` not triggered); detailed focus/keyboard audit belongs to U6.
7. **Elevation levels** (dialog `elevation-5` vs M3 default level 3, etc.) are U3's scope; only elevation *colour* aspects (tint/shadow role) were scored here.
8. **Cross-audit note (U4):** `findings-components.md` rates the chip row as "border `outline-variant` = current Expressive update ✓" and "check+tonal selected ✓ two cues". Both conflict with this audit's live production-view measurements: (a) M3's Chips **accessibility** guidance still requires `outline` for selectable chips' 3:1 boundary, and the rendered chip border is 1.61–1.99:1; (b) production `/library` and `/settings` chips have **no** check-mark child and selection is colour-only (`browser-chips.json`), so the two-cue state only exists in `gallery.html`. U4's own scrim finding (0.40 vs 0.32) agrees with U2-12. Lead should reconcile U4's chip row with U2-4/U2-5 when the two reports are merged.

---

## 10. Artifact index

| Artifact | Content |
|:--|:--|
| `.nix-state/audit-color/matrix.json` / `matrix.md` | 49-role × 2-theme token matrix, HCT tones, 36 canonical + 26 component + 30 reading-preset contrast rows |
| `.nix-state/audit-color/dynamic-palettes.json` | All 11 live cover palettes (dark+light role maps) extracted read-only from the demo DB |
| `.nix-state/audit-color/dynamic-analysis.json` | Per-palette tone deltas vs Table C-1, contrast checks, crate-vs-cache diffs |
| `.nix-state/audit-color/sweep3.tsv` | 1 728-scheme contrast sweep, aggregated failures per pair/level + canonical tone rows per spec |
| `.nix-state/audit-color/browser-routes.json` | 18 live route×theme captures: checked nodes, text/boundary failures, screenshots |
| `.nix-state/audit-color/browser-dynamic.json` | Dynamic-palette lifecycle probes (stale modes, snackbar, auto theme, scrim, contrast knob, reading presets) |
| `.nix-state/audit-color/browser-dynamic_dialog_wasm.json` | Same + WASM `applySeedHex` vs crate/server consistency |
| `.nix-state/audit-color/browser-chips.json` | Live DOM/production-view probe: production filter/theme chips have no non-colour selection cue (`hasCheckChild=false`) |
| `.nix-state/audit-color/shots/*.png` | 28 PNG captures: every route light+dark, cover-adaptive detail (correct + stale modes), snackbar, search scrim, settings presets, reader, mobile library |
