# EPUB reader — deep structural analysis (pagination · mobile · position/history)

Analysis of the reflowable "novel/EPUB" reading pipeline (`render_pipeline = "text"`) at commit `8574cda`, triggered by two user reports:

> "paginated mode is not reliable, it feels like shit in Mobile"
> "history doesn't work for scrolling, it doesn't save position at all"

**Read the synthesis first: [`03-synthesis.md`](03-synthesis.md)** — root causes, target architecture, prioritised remediation plan and product decisions.

**Status:** analysis complete, independently verified, and **remediated**. `01`/`02` are **APPROVED WITH CORRECTIONS** by [`04-verification.md`](04-verification.md) (corrections applied). The P0/P1 fixes and the P2 core model from `03` §7 are implemented and verified — see [`05-implementation-report.md`](05-implementation-report.md); deferred follow-ups are listed there.

## Documents

| Document | Role | Status |
|---|---|---|
| [`03-synthesis.md`](03-synthesis.md) | **Main deliverable** — merged structural analysis, root-cause chains, consolidated findings (F1–F15), target architecture, P0/P1/P2 remediation plan with acceptance criteria, risks, reproduction | final |
| [`01-current-state.md`](01-current-state.md) | Independent current-state fault analysis: 15 findings, data-flow maps, pagination/history deep dives, why the existing E2E tests stay green, unknowns | verified; corrections applied |
| [`02-technical-research.md`](02-technical-research.md) | External technical research: 8 pagination architectures compared, line-boundary page-map algorithm, anchor v2/Locator model, session-based history, mobile UX contract, phased migration, 79 cited sources | verified; corrections applied |
| [`04-verification.md`](04-verification.md) | Independent adversarial verification of 01/02 (claims vs code/evidence, citation spot-checks, corrections) | final |
| [`05-implementation-report.md`](05-implementation-report.md) | **Remediation implementation report** — what shipped for P0/P1/P2, files, test/gate evidence, deferred backlog, manual QA plan | implemented |
| [`repro/`](repro/) | Reproducible CDP probe (real server + real SPA, 28/28 checks), raw JSON evidence, 7 screenshots, README | reproducible |

## The two answers in one paragraph each

**Position/history.** The reader *does* persist a content anchor while scrolling — the transport is sound. But after `mountNovelReader()` restores the saved scroll position, the SPA shell runs `window.scrollTo(0)` (`web/js/app.js:529`), the reader's pending debounced save then reads the chapter top and PUTs `{block_idx:0, pct:0}`, overwriting the real position (measured `0.72 → 0` on every open). So resume never works, History bars collapse to 0 %, and completion regresses. On top of that, `pct` is chapter-relative for novels but displayed as whole-work progress (75 % bar for a true 43.8 %), History stores only `chapter_idx`, and "Continue" deep-links only `?chapter=N`.

**Paginated mode.** A page is modelled as a fixed `k × viewport_height` slice of one long translated column (`crates/luthesca-wasm/src/novel/paginate.rs:254-267`), so line boundaries are ignored — 6 of 19 mobile page transitions slice a text line (cuts up to 18.17 px of a 20 px line box). The page window (`min(100dvh − 176px, 720px)` = 668 px at 390×844) does not fit the 627 px unobstructed band between the sticky appbar and the floating HUD, so ≥41 px of every page is permanently hidden; the document still scrolls; toggling mode while scrolled leaves the page window off-screen (`stage.top = −137`); there is no touch/swipe page turn; and the mode is never persisted.

## Remediation in one line

P0 (days): fix the shell/reader scroll contract, make pages line-correct (CSS multi-column first, deterministic line boundary map as the target), size the page window from measured chrome and pin the document while paginated, show progress honestly, persist the mode. P1: pointer/touch pager, chapter-crossing page turns, mobile reflow hardening. P2: anchor v2 + weighted whole-work progression + session-based history + save/conflict protocol. See [`03-synthesis.md`](03-synthesis.md) §7.

## Reproduce the evidence

```sh
XDG_CACHE_HOME=$PWD/.nix-cache XDG_STATE_HOME=$PWD/.nix-state \
  nix develop --option eval-cache false -c node docs/epub-reader-analysis/repro/probe_reader_cdp.mjs
```

The probe runs an isolated real server on loopback (`.nix-state/reader-analysis/`, port 8911) with a synthetic catalog + long TXT fixture, drives the real SPA over CDP at 390×844 and 1440×900, and writes [`repro/probe_reader_cdp.json`](repro/probe_reader_cdp.json). Details: [`01-current-state.md`](01-current-state.md) Appendix B.

## Implementation (2026-12-08)

The two reported symptoms are fixed on this tree: the SPA no longer undoes the reader's restored position (reopen lands on the saved block/line and no longer overwrites it with the chapter top), paginated pages are line-snapped with a page window measured from the live appbar/HUD/nav band (no more clipped lines or covered text), touch swipe/wheel page turns work, the reading mode survives reloads, whole-work progress is honest (weighted server-side `total_pct`, sticky completion), History is session-coalesced, and saves are throttled + stale-write-guarded. Gates: Rust fmt/clippy/tests green, modularity PASS, WASM 114 KB gzip vs 350 KiB budget, fixture shell E2E **364/364**, real-server browser E2E **150/150**, integration smoke **3/3 PASS**. Details and the deferred backlog: [`05-implementation-report.md`](05-implementation-report.md).

## Method

Three independent agents plus the lead: a current-state analyst (read the whole pipeline, ran the real stack, produced reproduced evidence), an external researcher (primary-source web research on pagination/position/history), an independent verifier (re-checked claims against code and re-fetched key sources), and the lead (synthesis, prioritisation, architecture and product decisions). The analysis is read-only: no application source was modified and no commits were made.
