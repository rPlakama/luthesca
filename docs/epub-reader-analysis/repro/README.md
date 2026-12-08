# Repro artifacts — current-state reader analysis

Reproduce the evidence behind [`../01-current-state.md`](../01-current-state.md).

## Prerequisites

- Run inside the repo's nix dev shell (`nix develop --option eval-cache false -c bash -lc '…'`) so
  `CHROME_BIN`, `node` and `cargo` exist.
- A real `luthesca-server` demo instance. Do **not** reuse `.nix-state/ui-audit` (owned by another
  workflow); this analysis used an isolated `.nix-state/reader-analysis/`:

```bash
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 \
nix develop --option eval-cache false -c bash -lc \
  'LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 scripts/ui-audit/demo.sh start'
```

The stock demo catalog's EPUB chapters are ~30 words, too short for page-boundary work. The analysis
generated one long TXT fixture and re-scanned it through the real admin API:

```bash
# write .nix-state/reader-analysis/library/novels/The Long Tide.txt
#   4 chapters, 9,345 words (ch1 = 2,976 words), 57,460 bytes
# then POST /api/v1/admin/scan with the admin cookie + X-Luthesca-CSRF header
# resulting work id: 01a25360-23f2-7610-bb5b-c9ce523fa96b
```

## Run

```bash
W=01a25360-23f2-7610-bb5b-c9ce523fa96b
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
BASE_URL=http://127.0.0.1:8911 WORK_ID=$W ADMIN_USER=admin ADMIN_PASSWORD=luthesca-dev \
nix develop --option eval-cache false -c \
  'node docs/epub-reader-analysis/repro/probe_reader_cdp.mjs'
```

Expected tail: `28/28 checks passed`, and `probe_reader_cdp.json` is rewritten next to this README.
The script drives the real app (`web/js/app.js` shell + router) against the real server, at 390×844
(mobile emulation + touch) and 1440×900, in headless Chromium over CDP. It records `window.scrollTo`
calls with stacks, `/api/v1/progress|prefs|history` fetch bodies, `sendBeacon`, `history.*State`, page
geometry, DOM line-box clipping at every page boundary, and touch/keyboard page-turn attempts.

## What each artifact shows

| Artifact | Finding |
|---|---|
| `probe_reader_cdp.json` → `phases.resume.*` | `scrollTo(7359/9659)` restore immediately followed by `scrollTo(0)` from `app.js:529`; PUT bodies `{block_idx:0,pct:0}`; server progress 0.72→0 (F1) |
| `probe_reader_cdp.json` → `phases.pagination.*.clip` | 6/19 mobile and 6/14 desktop page transitions cut a text line; cuts up to 18.17 px of a 20 px line box (F2) |
| `probe_reader_cdp.json` → `phases.pagination.mobile.fitStage` | 668 px page window vs 627 px unobstructed band; document still scrollable (max 313 px) (F3) |
| `probe_reader_cdp.json` → `phases.pagination.*` (`scrolled`, `paged`, `touch`, `reload`) | mode toggle keeps/clamps document scroll (stage.top −137 mobile/+32 desktop), touch swipe does nothing, reload returns continuous (F4/F5) |
| `probe_reader_cdp.json` → `phases.history.phase` | chapter-relative pct 0.75 shown as 75 % history bar (true whole-work 43.8 %), Continue `?chapter=2` only, reopen pct 0, back/forward at scrollY 0 (F6) |
| `probe-*-reopen.png` | reader after reopen: chapter top despite saved anchor |
| `probe-mobile-paged-while-scrolled.png` | paginated mode right after HUD toggle from deep scroll |
| `probe-mobile-paged-fitted.png`, `probe-desktop-paged-fitted.png` | the manual document scroll required to see the page window |
| `probe-history-view.png` | History row `Continue Ch. 2` + 75 % bar on a 4-chapter work |

Teardown:

```bash
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis LUTHESCA_UI_AUDIT_PORT=8911 \
nix develop --option eval-cache false -c bash -lc \
  'LUTHESCA_UI_AUDIT_DIR=$PWD/.nix-state/reader-analysis scripts/ui-audit/demo.sh stop'
```
