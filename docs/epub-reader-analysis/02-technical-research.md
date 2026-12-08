# 02 — External technical research: reliable mobile pagination, reading position & history

**Status:** research input for the lead's synthesis report. Read-only investigation of the current app plus primary-source web research.
**Author:** `ext-researcher` (delegated research task `task-2`).
**Scope:** reflowable "novel/EPUB" reader only (`render_pipeline = 'text'`); manga/PDF page pipeline is out of scope except where it shares user-state tables.
**Access date for every source:** 2026-12-07. All cited URLs were fetched and checked; replacements for dead URLs are noted in §8.
**Claim markers:** **[F]** = specification or implementation fact (quoted/verified in the cited source, or directly read in this repo). **[J]** = my engineering judgement for Luthesca, not a claim about any upstream project.

Current-state grounding (code read for this report; the current-state agent owns the detailed findings). **Post-verification note:** [`04-verification.md`](04-verification.md) re-fetched 12 of the 79 sources (10 exact-support, 1 citation-pairing fix, 1 not independently verified); the un-sampled sources carry this author's fetch claim only, and §9 lists the residual uncertainties.


* `crates/luthesca-wasm/src/novel/paginate.rs` models a page as `content_top = page_idx × viewport_height` (`paginate()` lines 234–273). Page count is `ceil(content_height / viewport_height)`; a block that straddles a boundary is only *described* as `(block_idx, within_block)`, it is not avoided. **[F]**
* `web/js/reader_novel.js` flips a page by `transform: translate3d(0, -pageTop, 0)` (`goToPage()`, line 488) inside a fixed-height `overflow: hidden` stage; the current anchor for a page is taken at the page's top (`pageAnchor(pageIdx)`); resize re-measures after a 180 ms debounce and restores, but there is **no page-turn gesture handling at all** (no pointer/touch listeners; only HUD buttons and keyboard). **[F]**
* Stage height is `min(calc(100dvh - 176px), 720px)` on phones / `-200px` elsewhere (`web/css/reader.css` lines 99–105, 772–775) — a hard-coded guess at shell chrome height. **[F]**
* Persisted model: `reading_progress` PK `(account_id, work_id)` with `chapter_idx, page_idx, block_idx, char_offset, pct, completed, updated_at`; `read_history` rows `(id, account_id, work_id, chapter_idx, opened_at)` coalesced to the *latest consecutive same-work* row on every progress PUT (`crates/luthesca-server/src/server/user_state/history.rs`, `record_open`). `pct` is chapter-level only; no work-level total; `completed` is inferred only on the last chapter/page. **[F]**
* `chapters` already stores `idx, title, href, page_count, word_count` (`migrations_library/0001_init.sql` lines 108–118) — i.e. per-chapter length weights and a stable chapter href are **already available server-side** for a work-level progression model. **[F]**

---

## 1. TL;DR — recommended target design

1. **Never derive a page from a fixed multiple of the viewport.** Build a *measured page map*: page boundaries come from real rendered geometry (line boxes / column boxes + atomic objects), stored as content-space offsets, then flip with translate/clip (transform pager) or `scrollLeft` (scroll pager). Keep `page_idx` as a *derived, transient* value only. This is the root fix for both "lines are cut in half" and "page count/position drift on mobile".
2. **Paginate with CSS multi-column fragmentation as the primary mechanism.** Fixed-height prose box, `column-width` = page width, `column-gap`, `column-fill: auto`, clipped pager surface, explicit page steps. CSS Fragmentation only allows breaks *between line boxes* (line boxes are monolithic: "Since line boxes contain no possible break points"), so page edges are line-correct for free. This is what mature web readers do: epub.js paginates with columns + `scrollLeft`, foliate-js paginates with columns inside an iframe, Readium CSS ships paged/scrolled views. No iframe is required for Luthesca because the content is one sanitized chapter at a time and already lives in one `article`.
3. **Add a line-boundary map as the exactness/fallback layer.** Measure line boxes (`Range.getClientRects()` per top-level block, grouped by `top`) and atomic boxes (`img/svg/table/pre/figure/hr`) into `LineGeometry`/`AtomicGeometry` arrays; the WASM engine computes `PageMap` (page start/end offsets snapped to line boundaries) exactly as it computes `BlockGeometry` today. The same map powers anchor↔page mapping and is the fallback if multicol misbehaves on a browser/device.
4. **Persist an explicit anchor (schema v2), never pixels and never a page index:** `chapter_idx + chapter_href + block_idx + char_offset (UTF-8 bytes, documented) + block_fraction + chapter_progression + total_progression + chapter_content_hash` (+ `schema_version`). This is a Readium-style Locator: resource identity + locations (`progression`, `totalProgression`, `position`) + intra-resource text anchor; it is inherently reflow/resize/font/device invariant because all values are content coordinates.
5. **Compute honest whole-work progress server-side** from per-chapter length weights (`chapters.word_count`, or a new `text_chars`), not from `chapter_idx / chapter_count`. `chapters.href` and `word_count` already exist in SQLite; add `text_chars` at scan time for a character-weighted `total_progression`.
6. **Replace the page-number UI with position/progress UI**: "Ch. 12 · 37%" and (optionally) "position 421 of 1,180" — Readium intentionally has **no page concept** for reflowable books because pages are not stable across screen sizes; it uses positions instead. Keep a per-chapter page label only as a local affordance ("3 / 11 in this chapter").
7. **`completed` must mean "reached the end of the last readable chapter"**, computed from `total_progression` + end-of-content detection (or an explicit "mark complete"), with a `finished_at` timestamp; never from `page_idx == page_count-1` of a viewport-dependent paginator, and never auto-cleared except by explicit user action.
8. **Separate "current position" from "history":** `reading_progress` = one upserted row per `(account, work)` (current truth, LWW-ish); `read_history` = append-only *reading sessions* coalesced by a session window (first `opened_at`, `last_read_at`, chapter at exit), so Continue-reading ordering doesn't churn on every scroll save and history shows real visits, not debounce ticks.
9. **Save protocol:** in-memory dirty state, throttle writes to ~1 per 5–10 s while reading, flush on chapter change, `visibilitychange → hidden`, and `pagehide`; `navigator.sendBeacon` POST (≤64 KiB, no custom headers → CSRF via query param, as the app already does) with a `fetch(..., keepalive: true)` fallback (Fetch caps *all* inflight keepalive bodies at 64 KiB); IndexedDB offline queue + replay. Do not rely on `unload`/`beforeunload`.
10. **Mobile UX contract:** Pointer Events + `setPointerCapture` for tap zones/swipe (no Touch Events), `touch-action` on the paged surface, `overscroll-behavior: contain` to stop chaining/rubber-band leaks (Safari 16+), stage sized from `dvh` minus *measured* shell chrome (not a magic 176 px), `visualViewport.resize` triggers re-measure, `env(safe-area-inset-*)` respected, tap zones mirrored for RTL, full keyboard map, `aria-live` page announcements, and reduced-motion-aware page animation.

---

## 2. Pagination architecture survey + comparison

### 2.1 What the specs actually guarantee

* **[F]** CSS Fragmentation defines "fragmentation containers (fragmentainers)" such as page boxes and column boxes, and the *possible break points* are: Class A between sibling boxes, **Class B between line boxes inside a block container**, Class C between content edges. "Since line boxes contain no possible break points", a single line (and many replaced elements) is **monolithic** [S29]. Therefore any fragmentainer-driven layout (multicolumn, paged media, regions) breaks content **between line boxes**, not through them. This is the single most important spec fact behind a line-correct paginator.
* **[F]** CSS Multi-column introduces a fragmentation context of column boxes; with a fixed block size and `column-fill: auto`, columns are "filled sequentially" (some may be partially filled); column balancing is the default (`column-fill: balance`) and in fragmented contexts only the last fragment is balanced [S28][S46]. The spec's §8 ("Overflow Inside Multicol Containers" / "Pagination and Overflow Outside Multicol Containers") is what makes a fixed-height multicol box usable as a page strip: columns continue outside the container's content box and are exposed as overflow, so a pager can clip/translate or scroll to page *N* instead of relying on one visible column [S28].
* **[F]** CSS Scroll Snap gives snap points/`scroll-snap-type` with `mandatory | proximity` strictness; `scroll-snap-stop: always` prevents flinging past several snap positions; `scroll-snap-stop` is "Baseline widely available since July 2022" [S33][S48][S49][S75].
* **[F]** CSS Paged Media (`@page`, page-margin boxes) and GCPM describe *print* pagination and page chrome ("The @page at-rule is a CSS at-rule used to modify different aspects of printed pages" [S69]); GCPM level 3 is still an Editor's Draft and its abstract scopes it to "paged media" [S32]. **[J]** There is **no browser API that exposes screen pagination**: no CSSOM interface returns page boxes, page count, or page break offsets (a negative claim from CSSOM View + the print scoping of `@page` [S36][S69], not a single quoted sentence); `window.print()` is a print dialog, not a layout query. So CSS GCPM is *not* an implementation option for an on-screen reflowable pager; browsers cannot even be asked "where would page N break?".
* **[F]** Geometry primitives *are* exposed and are the real basis of custom pagination: `Element.getClientRects()` returns one rect per CSS border box, and "a multiline inline-level element … has a border box around each line" [S59]; `Range.getClientRects()` aggregates element rects for a range [S60]; `document.caretPositionFromPoint(x, y)` maps a point back to a DOM node + character offset [S65] (fallback `caretRangeFromPoint` in older Safari [S66]). This is enough to build both a line-snapping paginator and exact anchor↔page mapping.

### 2.2 Architecture comparison matrix

Legend: **L** = line-correct by construction; **R** = reflow/resize story; **T** = mobile touch integration; **M** = memory/perf for a long chapter; **S** = selection/footnotes/images/tables.

| # | Architecture | How page breaks are computed | Resize / reflow | Pros | Cons | T / M / S |
|---|---|---|---|---|---|---|
| A | **CSS multicol "column strip" + translate** (single DOM column, fixed height, `column-width`=page, `column-fill:auto`, clip + `transform: translateX(-page*W)`) | Browser fragmentation; breaks only between line boxes [S29]; page count from content inline size / page width | Re-layout on style/size change, then recompute page count + restore anchor; page edges stay line-correct | L by spec; tiny JS; native selection, find-in-page, tables/images; used by mature readers (epub.js/foliate-js) | Depends on browser fragmentation quality; known WebKit quirks around column-break offsets/RTL/vertical ([S16] comment); must re-measure after images/fonts | T: needs a pager gesture layer; M: one layout pass, same DOM; S: good (text stays in one DOM) |
| B | **CSS multicol + native horizontal scroll (`scrollLeft`) + scroll-snap** (epub.js style) | Same fragmentation; page index = `round(scrollLeft / pageWidth)`; epub.js also implements a manual `Snap` fallback because snapping predates CSS scroll-snap | Recompute layout width = pageCount×pageW, restore `scrollLeft` from anchor | Native momentum/rubber-band on touch; accessibility of scroll containers; little gesture code | iOS/Android momentum + snap interactions are browser-specific; `scrollLeft` fractional/rounding; snap can be skipped on fast flings (need `snap-stop`); horizontal scroll inside a vertical app shell can leak (needs overscroll containment) | T: mostly native but must test momentum; M: good; S: native |
| C | **Line-snapped transform pager over one column** (measure every line box, compute breaks, translate + clip) | Explicit: collect line-box tops/bottoms from `Range.getClientRects()`, add atomic boxes, choose last line bottom ≤ pageStart + pageHeight; engine computes breaks | Re-measure on every reflow trigger (resize, font, orientation, images, fonts.ready); anchor survives because it is content-based | L guaranteed and *verifiable*; deterministic, unit-testable in Rust; independent of browser fragmentation bugs; full control of page windows; works for RTL/vertical via logical axis; no dependency on `column-fill` | Line measurement must be implemented carefully (inline elements produce multiple rects per line — merge by `y`; late images/fonts must invalidate); needs clip container and custom gestures; more code than A | T: custom pager; M: O(lines) read-only measurement, one layout flush (~5–40 ms/chapter) + cached; S: good (all text in one DOM; selection across pages works) |
| D | **Per-page DOM slicing / cloning** (render page k's blocks into its own container) | Page breaks computed once, then blocks (or split paragraphs) are cloned into page containers | Full re-slice on every reflow; clones double DOM and lose text-node identity | Simple mental model; each page can be a `position: relative` box | Breaks mid-paragraph require splitting text nodes at measured offsets; selection/find-in-page/bookmarks break across page boundaries; expensive for long chapters; footnotes/images duplicated | T: easy; M: bad (DOM × 2, GC churn); S: poor for cross-page selection, duplicated IDs/links |
| E | **iframe-per-chapter with injected pagination** (foliate-js/some Readium navigators) | CSS injected into iframe document; same as A/B/C inside the frame; page size = iframe size | Iframe resize triggers inner re-layout; page count recomputed from content rect | Style/DOM isolation from app shell; CSS from the publication can be scoped/injected; easy to reset per chapter; mature prior art | Extra document/frame lifecycle, focus/selection/scroll bridging across iframe boundary, iOS iframe bugs (height/scroll), harder accessibility wiring, IPC overhead | T: works but event/gesture bridging; M: extra document, same content; S: selection inside iframe is native but app integration is harder |
| F | **Scroll-snap carousel of pre-separated pages** (page sections + `scroll-snap-type: x mandatory`) | Pages are separate DOM sections; breaks must be computed ahead of time by A/C/D logic | Reflow invalidates page sections → re-slice | Native snap/momentum, simple animation, page-level ARIA | Same slicing problems as D; snap skipped on fling unless `scroll-snap-stop: always`; viewport-dependent page sections must be regenerated | T: good; M: DOM duplication; S: cross-page selection poor |
| G | **Browser print / CSS Paged Media / GCPM** | Browser layout engine, only during print/print preview; no DOM API | N/A | Zero JS, perfect line breaking | Print only; no screen boxes/pages exposed; **[J]** margin boxes/leaders/footnotes are not shipped as screen layout; cannot drive a page-turn UI [S69][S31][S32] | T: N/A; M: N/A; S: N/A |
| H | **Native engine pagination** (KOReader/crengine, Readium native navigators, Thorium via Readium Desktop) | Engine lays out text itself and yields page boxes / xpointers | Engine re-paginates on settings change; positions are xpointers/Locators | Full control of typography and page model; very fast on e-ink | Requires owning the text layout engine; not reachable from a browser/JS/WASM-only client without reimplementing layout | T: native; M: excellent; S: engine-dependent |

**Judgement for Luthesca:** **A is the lowest-risk P0** (hours-to-days, no new gesture model, fixes cut lines immediately), **C is the right target architecture** (it makes pagination *deterministic and testable in Rust*, which is the project's existing strength, and removes dependence on the least-portable browser layout feature). I recommend shipping **A now** and **C as the spec'd replacement/fallback**, sharing one anchor⇄page mapping interface. B is viable but its momentum/snap edge cases on iOS/Android are exactly the class of "unreliable on mobile" bugs the user is reporting; if chosen, it must be paired with `scroll-snap-stop: always`, `overscroll-behavior-x: contain`, and programmatic page turns via `scrollTo({left, behavior:'instant'})`. D/F are not recommended for a prose reader. E is only worth it if publication CSS/HTML isolation becomes necessary (it currently is not, because the server sanitizes HTML and the reader already owns the DOM).

### 2.3 Systems survey (what to learn from each)

* **Readium (Readium Architecture + Readium CSS + navigators).** **[F]** Readium splits Client/Navigator from publication model; locators are the cross-platform position currency; a *positions list* service exposes a generated list of Locator Objects (`fragment` such as `partialcfi(...)`, `position`, `progression`) plus `total` [S5][S6][S9][S10]. **[F]** The Kotlin navigator guide states: "Readium does not have the concept of pages, as they are not useful when dealing with reflowable publications across different screen sizes. Instead, we use positions which remain stable even when the user changes the font size or device." It also documents `currentLocator`, `locations.totalProgression`, and a "progression slider" rather than page numbers [S13]. **[F]** Readium CSS provides "paged and scrolled views" via CSS custom properties [S11]. **Lesson:** pagination is a *view*, position is a *Locator*; expose a stable total-progression/position model and don't let page numbers leak into persistence.
* **epub.js.** **[F]** `Locations.generate(chars)` walks the book's text nodes and emits a CFI every N characters; `total = _locations.length - 1`; `percentageFromCfi` maps a CFI to a fraction via `location/total`; `cfiFromPercentage` maps back [S19]. **[F]** Its rendering manager paginates with CSS columns and drives pages by writing `container.scrollLeft`; it ships a custom `Snap` helper (`snapWidth = layout.pageWidth * layout.divisor`, `needsSnap()` when `left % snapWidth !== 0`) because CSS scroll snapping was not universally available [S21][S22]. **Lesson:** (a) generated "locations" are a cheap, viewport-independent whole-book position currency; (b) manual snap + `scrollLeft` is a proven, controllable mobile page-turn mechanism; (c) the iframe is an implementation detail, not the pagination itself.
* **foliate-js.** **[F]** In page mode it sets `column-width: <page width>`, `column-gap`, `column-fill: auto`, fixed height, `overflow: hidden` on the document element, then expands the iframe's width to `pageCount * pageSize` where `pageCount = ceil(contentSize / size)`; content size is read from a `Range.getBoundingClientRect()`; it resets `column-width:auto` for scrolled mode [S16]. Its comments acknowledge WebKit-only support for the "offset caused by column break at the start of the page" and RTL/vertical differences [S16]. **Lesson:** read the page width from a measured content range (never guess), expand the layout box to the full strip, and keep a separate scrolled mode.
* **Paged.js.** **[F]** A JavaScript library that "polyfill[s] the Paged Media and Generated Content CSS modules" and transforms HTML "into beautiful print-ready pdf" [S23][S24]. **Lesson:** it is a print-layout polyfill (chunker splits content into page boxes), not an on-screen pager; useful as a reference for break-measurement algorithms, not as a runtime dependency (and it would violate the zero-bundler constraint in spirit even if vendored).
* **KOReader / crengine.** **[F]** KOReader's rolling module documents three progress measures — page number, progress percentage, xpointer — and states that the first two are "not suitable for keeping a record of the real progress" across orientation/view-mode changes; it keeps the internal xpointer and only changes it on explicit page turns, using that xpointer for non-page-turning re-render [S26]. crengine is the underlying C++ DOM/CSS layout engine [S27]. **Lesson:** a *stable content pointer updated only on intentional navigation* is exactly the right semantics for Luthesca's debounced saves: reflow-induced re-layout must never change the saved anchor (today's resizer restores but the saved anchor derives from page top, which shifts on reflow).
* **Thorium Reader.** **[F]** A desktop EPUB app built on the Readium Desktop toolkit, with table-of-contents/page-list navigation, bookmarks and accessibility focus [S14]. **Lesson:** desktop readers expose both page-list (print pagination of the source) and reflow positions; the former is a *navigation aid* (EPUB `page-list` nav is defined as "a list of pages for a print or other statically paginated source" [S1]), not the runtime page model.
* **Browser print / GCPM.** See §2.1: no screen pagination API; `@page` is print-scoped; GCPM features (margin boxes, leaders, footnotes) are not shipped as screen layout. **Lesson:** do not chase `@page`/GCPM for the reader; the only legitimate browser-native fragmentation route is multicol (or regions, which are dead).

### 2.4 Recommended pagination path — algorithm sketch

The sketch below is the **line-boundary page map (architecture C)**, which doubles as the exactness oracle for architecture A and as the anchor⇄page mapper. It is deliberately split into *browser measurement* (JS, DOM) and *pure page math* (WASM/Rust, deterministic, unit-testable).

#### Inputs (measured geometry)

| Input | Source | Notes |
|---|---|---|
| `stage` content box `(w, h)` | `stage.getBoundingClientRect()` after chrome layout; `visualViewport.height` for mobile chrome collapse | Floats allowed; round to CSS px; `h` must be the *visible* reading height (excludes HUD/appbar/bottom nav, safe areas already consumed by CSS padding) |
| prose padding / border | `getComputedStyle(prose)` (`padding-top/bottom`, `border`) | Content-space origin = prose top + padding-top |
| `boxes[]` per top-level block | `blockNodes[i].getBoundingClientRect()` (already rendered, unbounded height) | Gives block top/bottom; block index must match the WASM tokenizer's `block_idx` |
| `lines[]` per block | `const r = document.createRange(); r.selectNodeContents(block); rects = r.getClientRects()`; normalize to content coords; group rects by `top` (±1 px), record `top,bottom` per line | Inline elements can produce several rects per line; grouping by `y` yields true line boxes. Read-only pass, one layout flush |
| `atomics[]` | `img, svg, video, table, pre, figure, hr` (`getBoundingClientRect()`), keyed to `block_idx` | Boxes with no valid break inside (multiplied by `break-inside: avoid` in CSS for A as belt-and-braces) |
| `block→text` map | existing `reader_novel_engine.js` UTF-8↔UTF-16 helpers + `rangeBetween()` | Needed for anchor↔DOM mapping |
| `font` metrics | `getComputedStyle(prose).fontSize`, `line-height` (px) | Fallback when a block yields no line rects (empty block) |

#### Algorithm (pure, in `luthesca-wasm`)

```text
// Rust-side, mirroring the existing paginate(geometry, viewport_height) shape.
// All coordinates are content-space CSS px, y grows down (block flow).
fn page_map(lines: &[Line], atomics: &[Atomic], content_height: f64,
            page_height: f64) -> PageMap {
    assert page_height > 0;
    let top = 0.0;                       // first line starts at 0; caller already stripped padding
    let mut pages = Vec::new();
    while top < content_height - 0.5 {
        let limit = top + page_height;
        // 1) candidate end = last line bottom <= limit (start >= top)
        let mut end = -inf;
        for line in lines where line.bottom <= limit + EPS && line.bottom > top + EPS {
            end = max(end, line.bottom);
        }
        // 2) atomic boxes that begin inside this page and fit must not be cut:
        for a in atomics where a.top >= top && a.bottom <= limit { end = max(end, a.bottom); }
        // 3) a taller-than-page atomic box: allow it to be clipped (flagged) rather than
        //    silently cutting a line; images/tables are scaled in CSS to max page height.
        if end <= top + EPS {
            // pathological: a single line taller than the page, or a huge atomic at top
            end = min(top + page_height, content_height);
        }
        // 4) never move backwards, never exceed content
        end = max(end, top + MIN_PAGE); end = min(end, content_height);
        pages.push(Page { idx: pages.len(), start: top, end });
        top = end;                        // next page starts exactly on the next line/atomic top
    }
    PageMap { pages, page_height, content_height }
}

// anchor -> page: anchor resolves (in WASM, as today) to a content-space y via
// block top + within_block * block height; refine with the DOM Range rect of the
// exact character (JS supplies char_y). page = last page whose start <= y.
fn page_for_y(map, y) -> usize { upper_bound(map.pages.map(|p| p.start), y) - 1 }

// page -> anchor: take the first line box whose top >= page.start, obtain its
// block_idx + first character via the JS text-node map (or caretPositionFromPoint
// at (page.left + 1, page.start + 1) as a fast path), then WASM anchor_at(block, char).
```

#### Rendering the page (no cut lines, no bleed)

```text
// Prevention of "next page content leaks into the blank bottom strip":
// one clip wrapper sized exactly to this page's content height, translate inner column.
pager.clip.style.height = page.end - page.start + "px";   // <= stage height
prose.style.transform  = `translate3d(0, ${-page.start}px, 0)`;
// stage keeps its full height for stable layout; the area below clip is stage background.

// Measurement invalidation (all of these must call scheduleMeasure()):
ResizeObserver(stage) · visualViewport.resize · window.orientationchange
document.fonts.ready · every img.decode()/load · typography change · chapter load
// Debounce 120–200 ms, capture anchor BEFORE re-measure, restore AFTER,
// and suppress progress saves while `restoring` (the current reader already has this flag).
```

**[J]** For architecture A, replace steps 1–2 with the browser's column fragmentation and read the page count/strip width from a measured content range (foliate-js approach [S16]); the anchor mapping (`page_for_y`, page→anchor) and all save/restore logic stay identical, which is why A and C can share the same interfaces.

---

## 3. Mobile page-turn UX

### 3.1 Patterns

| Pattern | How | Pros | Cons / risks | Verdict for Luthesca |
|---|---|---|---|---|
| **Tap zones** (left / centre / right) | `pointerup` with small movement threshold; left=prev, right=next, centre=toggle HUD | Discoverable, one-handed, no gesture conflict; matches M3 reader blueprint (§B.1.4) | Accidental taps while selecting/scrolling; needs mirroring for RTL; needs ≥24×24 CSS px targets (WCAG 2.5.8) [S41] and ~48 dp recommended for touch [S74] | **Primary** |
| **Horizontal swipe** | pointer events + `setPointerCapture`, threshold ~10–15% of width or velocity | Natural; works with momentum | Must not fire while selecting text or vertical-scrolling; iOS edge-swipe (back) conflicts — avoid starting zones near screen edges or call `preventDefault` cautiously; `touch-action` must permit it | **Primary** (paired with tap zones) |
| **CSS scroll-snap pager** | native horizontal scroller, `scroll-snap-type: x mandatory` + `scroll-snap-stop: always` | Native momentum and accessibility; simplest gesture code | Snap can be skipped on fast flings unless `snap-stop`; rubber-banding/overscroll chaining leaks to the page; RTL/vertical axes; position readout from `scrollLeft` is approximate | Fallback/experiment (architecture B) |
| **Vertical scroll (continuous)** | existing mode | Best for long-form reading; no page boundaries | Not "paginated"; progress mapping must use reading-line offset (already implemented) | Keep as a mode, not the paginated fix |

### 3.2 Touch and event handling

* **[F]** Pointer Events are the unified model for mouse/pen/touch and should be used instead of separate Touch Events [S61]. Use `pointerdown/move/up/cancel`, `setPointerCapture`, and ignore `pointercancel`.
* **[F]** `touch-action` controls whether the browser handles panning/zooming; values include `auto`, `none`, `pan-x/pan-y`, `pinch-zoom`, `manipulation` (pan + pinch, disables double-tap zoom); changing it *during* a gesture has no effect [S44]. **[J]** For the paged surface set `touch-action: none` (or `pan-y` only if a vertical gesture should pass through to the shell) and implement horizontal page turns in JS. Do not leave `touch-action: auto` on the pager: browser panning and the custom swipe will fight, and double-tap zoom will fight rapid tap zones.
* **[F]** `overscroll-behavior` controls what happens at a scroll container's edge (`contain` prevents scroll chaining, `none` also suppresses local overscroll effects); Safari only gained support in 16.0 [S45][S77]. **[J]** Apply `overscroll-behavior: contain/none` on the reader root and paged surface to stop the app shell from scrolling/rubber-banding when a page-turn gesture overshoots; treat it as progressive enhancement (older iOS ignores it) and additionally lock document scroll while paginated.
* **[J]** Selection vs swipe: only treat a gesture as a page turn if (a) horizontal travel > threshold, (b) `getSelection().isCollapsed` at `pointerup`, and (c) the pointer moved before long-press selection started. Never `preventDefault` on `pointerdown` (breaks long-press selection/accessibility); instead decide on `pointerup`.

### 3.3 iOS Safari specifics

* **[F]** Safe areas: iOS 11+ `viewport-fit=cover` plus `env(safe-area-inset-*)` is the sanctioned way to keep content off the notch/home indicator [S57][S76]. The HUD already uses `env(safe-area-inset-bottom)`; the stage must too, otherwise the last line sits under the home indicator.
* **[F]** Mobile browser chrome expands/retracts; `vh` is defined as the *large* viewport (`vh == lvh`), which can hide content under expanded browser UI; `svh`/`lvh`/`dvh` express small/large/dynamic viewports and `100dvh` tracks the current toolbar state [S58][S72]. `dvh` shipped in Safari 15.4/Chrome 108-era; default units still equal `lvh` [S72][S58].
* **[F]** `VisualViewport` exposes `height`, `offsetTop`, `pageTop`, `scale` and fires `resize`/`scroll`/`scrollend`; the visual viewport differs from the layout viewport when the URL bar collapses or the on-screen keyboard is up [S50]. **[J]** Re-measure on `visualViewport.resize`, not only `window.resize` (Safari sometimes misses/debounces the latter, and the URL-bar collapse is precisely the "paginated mode is unreliable on mobile" trigger). Also re-measure when `dvh` changes even if computed stage size changes: measured block geometry is stale.
* **[F]** `pageshow`/`pagehide` fire on bfcache restore/entry and carry `persisted`; `pageshow` fires on initial load, same-tab navigation, back/forward, frozen-page restore, background tab activation and prerender [S52][S53][S73]. **[J]** On `pageshow.persisted`, re-assert the saved anchor and re-measure (viewport/orientation may have changed while cached).
* **[F]** The Page Lifecycle API recommends reacting to `visibilitychange`/`pagehide` rather than `unload`, and browsers may freeze/discard background pages [S78][S54][S53]. **[J]** The reader's save-on-hide must use `pagehide` + `visibilitychange` (already present) and must be idempotent.
* **[J]** iOS quirks that cannot be fixed by spec alone and need device QA: momentum-vs-snap interaction, edge-swipe back gesture colliding with left tap zone, rubber-band on nested scrollers, dynamic-type/font-size changes from OS settings, and `caretPositionFromPoint` availability on older Safari (fall back to `caretRangeFromPoint` [S66]).

### 3.4 Viewport sizing and app-shell integration

* **[J]** Replace the magic constants (`100dvh − 176px` / `− 200px`) with measured chrome: have the shell publish `--reader-chrome-top` / `--reader-chrome-bottom` from `ResizeObserver` on the appbar/HUD/bottom-nav (they auto-hide, and "docked" vs "floating HUD" changes height), then `block-size: calc(100dvh - var(--reader-chrome-top) - var(--reader-chrome-bottom))`. A hard-coded subtraction is wrong on at least one device family at every font/OS-version change.
* **[J]** The reading surface should be the only thing that resizes when the HUD auto-hides; do not re-measure on HUD visibility changes if the stage size is unchanged (use a `ResizeObserver`, not a timer). If HUD show/hide *does* change stage size (docked toolbar), then re-measure + restore anchor, suppressing saves (existing `restoring` flag pattern).
* **[J]** Keep `contain: content` / `contain: layout paint` on the paged stage (MDN: containment isolates layout/paint [S63]) to reduce the cost of the long column and prevent layout bleed; the current CSS already has `contain: content`.

### 3.5 Accessibility, RTL, vertical writing, motion

* **[F]** WCAG 2.1.1 requires all functionality to be operable via keyboard [S43]; the existing key map (`h/l`, arrows, Space, `[`/`]`) already satisfies the page-turn path — keep it working when focus is on the stage and never trap it. **[F]** WCAG 1.4.10 Reflow requires no two-dimensional scrolling at 320 CSS px width [S39] and 1.4.4 requires text resize to 200% without loss [S40]; a horizontal pager must therefore expose *page* turns, not a wide 2D canvas.
* **[F]** Dynamic page state should be announced politely: `aria-live="polite"` on a status element is the standard mechanism for non-interactive live updates [S68]; the HUD already has `role="status"`/`aria-live` on the page label. **[J]** Announce "Page 3 of 11" after a turn, and keep the underlying paragraph text in the accessibility tree (all text present in one DOM), so screen readers can read continuously rather than being limited to the visual page.
* **[F]** WCAG 2.5.8 minimum target 24×24 CSS px [S41]; web.dev recommends ~48 dp touch targets on mobile [S74]. **[J]** Tap zones are invisible, so also ensure the visible HUD buttons keep the 48 dp minimum (already in `@media (pointer: coarse)`).
* **[F]** WCAG 2.3.3: motion animation triggered by interaction must be disableable [S42]; `prefers-reduced-motion` is the CSS hook [S62]. **[J]** Page-turn slide/flip animation must be `0ms` under reduced motion (current CSS already does this for transitions) and page changes should not animate when `behavior: 'instant'` is requested (e.g., restore after resize).
* **[F]** Writing mode = `writing-mode` + `direction` + `text-orientation`; the block-flow direction determines the fragmentation direction [S34][S70]. **[J]** Pagination math must consume a `flow_axis` (horizontal LTR/RTL, vertical RL) and mirror both the page direction and the tap zones. epub.js/foliate-js show RTL/vertical are separate code paths with WebKit-specific offsets [S16]; scope P0 to horizontal LTR, design the interface with an axis parameter, and defer vertical to P2. EPUB `page-progression-direction` from the package (server-side metadata) is the correct source for RTL/LTR page order [S2].
* **[J]** HUD integration: tap zones must exclude the HUD rectangle and the auto-hide gestures should not turn pages (center tap toggles chrome). Page label and progress bar update from the anchor, not from `page_idx × viewport`.

---

## 4. Reading-position model

### 4.1 Existing models

* **EPUB CFI (Canonical Fragment Identifier, IDPF 1.1, 2014).** **[F]** A CFI is an XPath-like path into the EPUB package/DOM: even step numbers reference child elements, odd numbers text nodes; `[id]` assertions add robustness; `!` is step indirection into a referenced document; `:` is a character offset; `~` temporal and `@` spatial offsets exist for media; example `book.epub#epubcfi(/6/4[chap01ref]!/4[body01]/10[para05]/3:10)` [S3]. **[F]** CFI character offsets count **UTF-16 code units**, not UTF-8 bytes [S3] — a concrete interoperability catch for Luthesca, whose saved `char_offset` is a UTF-8 byte offset; the two must never be mixed without an explicit conversion (the client already has `utf8ByteToUnit`/`scalarToUnit` helpers for exactly this [F]). **[F]** The spec itself notes the cost of assertions: "comparison (and sorting) of CFI strings can be performed only after logically stripping all bracketed substrings", and it defines "Intended Target Location Correction" for when the referenced location changed [S3]. **[J]** Pain points for Luthesca-scale storage: CFIs encode the *packaging* (`/6` spine item, `/4` body position), so any re-parse/re-generate that changes the OPF or sanitizer output can invalidate them; `partialcfi` is what Readium recommends only for highlights, not progression [S7]; CFIs are string-heavy to compare and are EPUB-format-specific, whereas Luthesca also serves FB2/TXT/DOCX through the same model.
* **Readium Web Publication Locator.** **[F]** A Locator is `{href, type, title?, locations?, text?}` where `locations` may contain `fragments`, `progression` (0..1 in resource), `position` (>0 index in publication), `totalProgression` (0..1 in publication), and `text` may contain `before`, `highlight`, `after`; the HTML extension adds `cssSelector`, `domRange`/`textNodeIndex`/`charOffset`, and the EPUB-oriented `partialCfi` [S5][S8]. **[F]** Readium's best practice for EPUB *progression* is: MUST have `href`, `type`, `progression`; SHOULD have `totalProgression`, `position`; MAY have a CSS Selector/DOM Range/CFI — i.e. **the CFI is optional, progression is mandatory** [S7]. **[F]** A positions list is a generated, media-agnostic list of Locator Objects with `total` + `positions[]` (typically fragment + position + progression) [S6][S12][S13].
* **epub.js locations.** **[F]** `Locations.generate(chars)` scans the book and emits a CFI every `chars` characters; the index of the CFI in that list is the "location"; percentage = `location / total`; `locationFromCfi`/`percentageFromCfi`/`cfiFromPercentage` convert [S19][S20]. **[J]** This is a *generated virtual pagination* independent of viewport: cheap, robust for a progress bar/slider, but coarse (~1 KB of text per position) and derived from character counts, so it says nothing about the actual rendered page.
* **KOReader/crengine xpointer.** **[F]** KOReader stores an `xpointer` into the document DOM (e.g. path + text offset); the rolling module documents that page number and percentage are unsuitable as the real progress record across orientation/view changes, so it keeps the internal xpointer and only updates it on explicit page turns [S26]. crengine is the layout engine that resolves xpointers to views [S27]. **[J]** xpointer and CFI share the same weakness profile (structure-dependent) and the same strength (exact content address); KOReader compensates by re-deriving the nearest xpointer for the new view and by not mutating the saved one during reflow.

### 4.2 Is `(chapter_idx, block_idx, char_offset, pct)` sufficient for Luthesca?

**Partly.** It has the right *shape* (content coordinates, not pixels) and is documented as UTF-8 byte offset with a character-fraction fallback (`anchor.rs`). Gaps:

1. **No whole-work progression.** `pct` is chapter-level; there is no `total_progression`, and the API only exposes chapter-level `pct`, so the library card, history and "Continue reading" cannot show an honest book percentage (a book at chapter 3/30 that is 5% through the current chapter would display ~5%, while true equal-weight whole-work progress is ≈6.8 % (`(2 + 0.05)/30`); the error grows with uneven chapter lengths).
2. **No chapter identity beyond ordinal.** `chapter_idx` is a 1-based position in the materialized chapter list; re-scanning/repairing a book can change it. The `chapters.href` column already provides a stable resource identity [F].
3. **No content fingerprint.** After a sanitizer/version change or file edit, `block_idx`/`char_offset` can silently point at different text; the current `pct` tolerance fallback is good but coarse and cannot detect *whether* the chapter changed when indices happen to line up.
4. **`char_offset` is UTF-8 bytes**, not characters — fine and efficient in Rust, but the wire contract must state it (comments already say "UTF-8 byte offset"; the JS side converts via `byteOffsetsToUnits`/`utf8ByteToUnit`) and all consumers (bookmarks, search, external sync) must agree. [F]
5. **No reading mode/device metadata**, so a device can overwrite a newer position from another device without any way to distinguish a real move from a stale tab.
6. **Anchor→visual line is not persisted** (correct), but restore currently lands at *page top*, not at the saved in-page line, because paginated `currentAnchor()` uses the page anchor [F] — this compounds perceived unreliability.

### 4.3 Target anchor design (schema v2)

Keep the numeric fields for ao3instance parity/compat; add a small, explicit envelope. Example (wire JSON; DB columns in §7):

```json
{
  "schema_version": 2,
  "work_id": "w_01J...",
  "chapter_idx": 12,
  "chapter_href": "OEBPS/text/ch0012.xhtml",
  "chapter_content_hash": "sha256:9f2c…",
  "chapter_chars": 18422,
  "block_idx": 57,
  "char_offset": 812,
  "block_fraction": 0.44,
  "chapter_progression": 0.5213,
  "total_progression": 0.3712,
  "position": 421,
  "position_total": 1180,
  "mode": "paginated",
  "completed": false,
  "finished_at": null,
  "updated_at": 1790000000000
}
```

Rules:

* **Reconstruction:** load chapter → tokenize → `resolve_anchor(block_idx, char_offset, chapter_progression)`. If the chapter hash matches, the block resolves exactly (`AnchorClamp::Aligned`); if not, fall back to `chapter_progression` within the same chapter; if the chapter is gone (`chapter_href` no longer present), fall back to `total_progression` and open the nearest chapter/block. This is exactly the ladder the current `resolve_anchor` implements at chapter scale, lifted to work scale. [F/J]
* **Invariance:** `chapter_progression`/`total_progression` are text-length fractions, so font size, line height, measure, orientation, device and browser do not affect the anchor; pages are recomputed from measured geometry and the anchor is mapped to a line at restore. Same property as Readium Locators/positions [S13] and KOReader xpointers [S26].
* **Font/size changes:** no anchor change; re-measure and re-derive page, then place the anchor's line at the reading line offset (e.g. 12% of viewport from the top) rather than page top. **[J]**
* **Content edits:** content hash mismatch → clamp by progression (with a small tolerance like the existing `PCT_TOLERANCE = 0.02`), never fail open to chapter start unless the chapter is empty. Report clamp reason in diagnostics (the engine already has `AnchorClamp`).
* **Multi-device:** server assigns `updated_at`; client sends a `session_id` + `client_seq` (monotonic per session) and the last `server_revision` it observed. Server rule: accept if `client_seq` is newer than the stored one for the same session, or if session differs and `updated_at` is newer; if a different device's row is much newer (`> 60 s`) and the incoming total_progression is behind by more than ~2%, require an explicit "resume from this device" decision (return `409` with both candidates) instead of silently regressing. **[J]** Minimum viable alternative: LWW by server time + front-of-book guard; document the tradeoff.
* **Migration of existing rows:** `schema_version = 1` rows are read as today (chapter `pct` is chapter progression, `total_progression` backfilled as `chapterProgress / chapter_count` until weights are available; better: backfill from `chapters.word_count` immediately because the table exists). `page_idx` is retained for the pages pipeline (manga/PDF) and as a debug hint for text rows, but reader logic for `render_pipeline = 'text'` must ignore it. **[F/J]**

### 4.4 Whole-work percentage and `completed`

* **[F]** Readium's model separates `progression` (in resource) from `totalProgression` (in publication) and provides generated positions with a `total` [S5][S6]. **[J]** Use the same split:
  * `chapter_progression = (chars_before_block + block_fraction × block_chars) / chapter_chars` (the engine already computes character-weighted `pct` exactly this way).
  * `total_progression = (chars_before_chapter + chapter_progression × chapter_chars) / work_chars`, with `work_chars = Σ chapter_chars` over **readable** chapters (`word_count > 0`; front/back-matter-only rows excluded, consistent with the reader's blank-row skipping).
  * `work_chars` denominators come from `chapters.word_count` today (already present, already exposed to the client for blank-row detection) and from a new `chapters.text_chars` computed at scan/materialization for accuracy. Do not use `Σ pct / chapter_count` — it overweights short chapters.
  * "Position N of M" (optional): generate positions every ~1,024 characters at scan time and store `chapters.position_start`; then `position` is a stable integer independent of device, like Readium's positions list [S6][S13]. This is nicer in the HUD than page numbers ("position 421 of 1,180").
* **`completed`:** **[J]** set it when the reader has reached the last line of the last readable chapter (`total_progression ≥ 0.995` **and** the anchor is in the final block) or when the user explicitly taps "Mark complete"; store `finished_at = now`. Do **not** clear it automatically by opening earlier content (reading apps traditionally preserve completion and show "Re-reading"/"Read again"); clear only on explicit "Mark unread"/"Restart". **[J — product decision]** this reverses the current recompute-on-every-save behaviour, so it needs sign-off (§9). If the publication changes (hash mismatch on the last chapter) or chapter count shrinks, recompute on next save rather than trusting the old flag.
* **Empty/one-chapter books:** `total_progression` must still be well-defined (`work_chars = 0` → derive from position list or emit `0`); completion requires `chapter_count ≥ 1` and a readable chapter [J].

---

## 5. History / progress semantics

### 5.1 Two different things

| Concern | Data | Update frequency | Used for | Retention |
|---|---|---|---|---|
| **Current position** (`reading_progress`) | one row per `(account, work)`: anchor v2 + `completed` + `updated_at` | throttled while reading, always on deliberate navigation/exit | resume, Continue-reading hero, progress bars, sync | forever (deleted with account/work) |
| **Reading history** (`read_history` / sessions) | append-only *sessions*: `work_id`, `opened_at`, `last_read_at`, `chapter_idx` (at last activity), maybe `pct_at_exit` | on open/session start + coalesced while reading | History screen, "recently read", stats | configurable (e.g. keep 12 months / 500 rows), user-deletable |

**[F]** The current backend updates the latest `read_history` row on *every* progress PUT, inserting a new row only when the latest row is a different work (`record_open` in `history.rs`; migration `0002_backfill_read_history.sql` backfills once). Consequences: history ordering is "last progress save" (so it moves every debounce tick while scrolling), repeated opens of the same book never create a new visible visit unless another book intervened, and the row carries no end/exit state. **[J]** Fix with session semantics:

* On reader mount (or first interaction) `POST /api/v1/reading/sessions` → opens or resumes a session: if the latest session for this `(account, work)` has `last_read_at - opened_at < SESSION_WINDOW` (recommend 30–60 min), update it in place (`last_read_at`, chapter); else insert a new row. This gives one row per "reading sitting" and makes Continue-reading ordering stable during a session.
* Update `last_read_at`/`chapter_idx` on the throttled progress saves (same transaction as the progress upsert). Keep `opened_at` immutable.
* On unload (`pagehide`)/explicit exit, flush final anchor; the session's `last_read_at` is enough — no separate "ended" write is needed because a new visit window creates a new row.
* History screen shows the latest session per work (dedupe for display), ordered by `last_read_at DESC`, with resume links; optional "all visits" detail. Completed works are excluded from Continue-reading but remain in history.
* **Coalescing rules (recommended):** same work + within session window → update; same work + after window → new row; different work → new row; identical consecutive payloads → skip write (dedupe by `(chapter, block, char, completed)`); page turns inside the same chapter do not create history rows (they only move the anchor).
* **What updates when:** scroll/page turn → throttled progress only; chapter change → progress immediately + session chapter update; open → session + progress if changed; mark complete → progress + `finished_at`; never on search/bookmark/preferences.
* **Deletion/privacy:** `DELETE /api/v1/history` (all), `DELETE /api/v1/history/{work_id}` (one), `DELETE /api/v1/progress/{work_id}` (forget position); account deletion cascades (`ON DELETE CASCADE` already in schema) [F]. Do not store device/user-agent strings in history by default; if multi-device labels are wanted, store an opaque `device_id` the user can reset (privacy/data-minimization judgement).

### 5.2 Save cadence and transport

* **[F]** `navigator.sendBeacon()` is a POST with a queued-data cap of 64 KiB (65,536 bytes), fires asynchronously without delaying unload, and cannot set custom headers [S55]. **[F]** `fetch(..., {keepalive: true})` lets a request outlive the page; the Fetch standard caps the sum of *all inflight keepalive request* bodies at 64 KiB and returns a network error beyond that [S38]; [S56] documents the keepalive flag itself. **[F]** `pagehide` fires when the page unloads *or* is about to enter bfcache; `pageshow` fires on restore with `persisted` [S52][S53]; the Page Lifecycle API recommends `visibilitychange`/`pagehide` over `unload` [S78][S54].
* **[J]** Recommended client protocol:
  1. Track `dirty` anchor in memory; page turn/scroll handler only updates `dirty` + last-activity time (no network).
  2. Timer: if dirty and visible, save at most every `SAVE_THROTTLE_MS` (5,000–10,000 ms) with a short debounce (existing 700 ms is fine for the *debounce*, but add the min-interval throttle so a scrolling reader does not write 1.4×/s).
  3. Force save on: chapter change, mode change, `visibilitychange → hidden`, `pagehide` (and `pagehide.persisted` still flushes), `destroy()`.
  4. Transport order: in-flight `PUT` if one is pending → coalesce into it (last-write-wins on the wire); if the document is being hidden/unloaded → `sendBeacon` with the CSRF token in the query string (the app already does exactly this because Beacon cannot set headers) [F]; fallback `fetch keepalive` if Beacon returns false. Payload is ~200–400 bytes, far under both 64 KiB caps [F].
  5. Offline/failed: enqueue in IndexedDB (`TextCache.enqueueProgress` already exists) and replay on `online`/next mount; keep the newest payload per work (drop older queued entries) and never replay an entry older than the server's `updated_at` unless it is ahead in `total_progression` [J].
  6. Server: single transaction = upsert `reading_progress` (+ `total_pct`, `completed`) + upsert session; bump write epoch (existing); return canonical row (server-assigned `updated_at`) so the client can update its "last observed revision" [F/J].
* **[J]** Do not use `beforeunload`/`unload` for saves (mobile browsers skip them and they block bfcache); do not rely on a final `sendBeacon` alone — the throttle + hidden flushes are what make position "saved reliably".

### 5.3 Presentation

* **Continue reading:** hero/section on Home ordered by `reading_progress.updated_at DESC` (not history row order), showing cover, title, "Chapter 12 · 37%" and a linear progress bar (M3 `4dp` determinate [F] §B.1.3); exclude `completed` unless the user taps "View finished". Clicking resumes the exact anchor.
* **History:** list ordered by session `last_read_at DESC`, one row per work (latest session), with "Ch. 12 · 37%" and a timestamp group ("Today", "This week"). A work can appear multiple times if the user explicitly requests "all visits"; default is deduped [J].
* **States:** in-progress (`0 < total < .995`), not-started (no row), completed (`completed = 1`), "re-reading" (completed but a newer session exists — optional, derived, not stored) [J].
* **Progress surfaces:** library card bar + percent from `total_progression`; chapter list ticks from `chapter_progression`/`completed` per chapter (requires per-chapter completion only if desired; not required for P0).

---

## 6. Browser history / deep links

* **[F]** `History.scrollRestoration` is `auto` (browser restores scroll) or `manual` (app restores) [S51]; `pushState`/`replaceState` add/replace history entries and the URL [S67]; the HTML standard defines the history API and scroll restoration behavior [S37].
* **[F]** `pagehide`/`pageshow` with `persisted` are the bfcache hooks [S52][S53][S73].
* Current app behavior [F]: `/reader/:id?chapter=N`; the view calls `history.replaceState({}, "", "/reader/:id?chapter=N")` on every chapter change (`web/js/views/reader.js`), i.e. chapter navigation never creates a back-stack entry; page index is not in the URL; no `scrollRestoration` handling was found in `web/js` (grep).
* **[J]** Recommended behavior:
  * Reader route mounts with `history.scrollRestoration = "manual"` (continuous mode restores from the anchor, so the browser must not restore a stale pixel scroll); restore the anchor after fonts/layout settle.
  * Keep `replaceState` for **page position** (never in the URL — noisy and viewport-dependent) and for chapter changes that happen as a consequence of page turns across a chapter boundary (so Back still exits the reader, matching most reading apps). If the product wants "Back returns to the previous chapter", use `pushState` *once per user-initiated TOC jump* and document it; do not push per page turn.
  * Deep link contract: `/reader/:id?chapter=12` (existing) plus optional `&anchor=<block>:<char>` for shared bookmarks/annotations/search results, resolved through the same anchor logic; unknown/invalid anchor → chapter start with a status message. Never encode a page index in a shareable URL.
  * On `pageshow.persisted`: re-measure, re-sync `pageIdx` from the anchor, and re-arm the save timer; on bfcache entry (`pagehide`, `persisted === true`) flush progress first.
  * On `popstate` to a different chapter URL, treat it as a chapter jump (load chapter + restore from URL anchor *if present*, else from server progress for that chapter if the chapter differs from the current anchor — decide and document; simplest: URL chapter wins, position comes from server progress only when the chapter matches the saved progress chapter).
  * URL canonicalization: if `?chapter=` is absent, `replaceState` to the resolved chapter after mount (already partially done via `onChapter`); if `?chapter=` is out of range, clamp and replace.
* **What to test:** direct load with `?chapter=`; load with invalid/out-of-range chapter; reload mid-chapter restores exact line; back/forward across entry/exit and chapter jumps; bfcache restore after app backgrounding (iOS); two tabs on the same book; offline load from TextCache; scroll restoration in continuous mode after Back from a chapter link; `replaceState` not breaking history length; share link + anchor.

---

## 7. Recommended target architecture for Luthesca

### 7.1 Components and interfaces

```
web/js/
  reader_novel.js               orchestrator: chapter lifecycle, chrome, search, save queue
  reader_novel_pager.js   NEW   paged surface: page map consumption, page turn (transform or scroll),
                                pointer/keyboard gestures, tap zones, animation, a11y announcements
  reader_novel_measure.js NEW   DOM measurement: block rects, line rects (Range.getClientRects),
                                atomics, text-node↔(block,byte) map, caret point mapping
  reader_novel_position.js NEW  anchor v2 <-> content y <-> page; server payload build/parse;
                                clamp/diagnostics; work-level progression helpers
  reader_novel_engine.js        unchanged shape: WASM load + JS fallback; extend session API
crates/luthesca-wasm/src/novel/
  paginate.rs            REPLACE with page_map.rs: LineGeometry/AtomicGeometry -> PageMap
                                (pure, deterministic, unit-tested); keep estimate_* as pre-measure fallback
  anchor.rs              EXTEND: anchor v2 fields (chapter_progression is already pct; add
                                total/position/hash plumbing at the JS-WASM boundary or keep in JS)
  tokenizer.rs           unchanged (parity with server block refs)
crates/luthesca-server/src/server/
  user_state.rs          progress PUT v2: validate anchor v2, compute/store total_pct,
                                completed/finished_at, session upsert in same tx
  user_state/history.rs  session model + continue-reading query
migrations_library/
  0003_reading_position_v2.sql  ADD COLUMNs on reading_progress/read_history/chapters
```

**WASM engine API changes (additive, keep the existing names where possible):**

```ts
// NovelEngine additions (wasm-bindgen exports)
setLineGeometry(flat: Float64Array): boolean   // stride 3: [top, bottom, block_idx] * n, content-space (lines are already sorted by top)
setAtomicGeometry(flat: Float64Array): boolean // stride 3: [top, bottom, block_idx] * n, same space; kind/flags packed in JS or a parallel Uint8Array
pageMap(): PageMap                             // { pageCount, contentHeight,
                                               //   pages: [{idx,start,end}] }
pageForContentY(y: number): u32                // exact: last page.start <= y
contentYForAnchor(blockIdx, charOffset, pct): f64
anchorForPage(page: u32): {blockIdx, charOffset, pct}   // refined in JS via DOM Range
// existing: setMetrics, setMeasuredGeometry (kept as coarse fallback), anchorAt*, resolve,
//           positionAt, pageAnchor, search
```

**[J]** Keep `setMeasuredGeometry`/`estimate_geometry` for the JS fallback path and unit tests; the new line map supersedes it for paginated mode, and continuous mode keeps using block geometry + reading-line offset.

**Server schema (migration sketch):**

```sql
ALTER TABLE reading_progress ADD COLUMN total_pct REAL NOT NULL DEFAULT 0.0;
ALTER TABLE reading_progress ADD COLUMN position INTEGER;            -- optional position-list index
ALTER TABLE reading_progress ADD COLUMN position_total INTEGER;
ALTER TABLE reading_progress ADD COLUMN chapter_hash TEXT;           -- sanitized-HTML hash observed at save
ALTER TABLE reading_progress ADD COLUMN schema_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE reading_progress ADD COLUMN finished_at INTEGER;
ALTER TABLE reading_progress ADD COLUMN session_id TEXT;             -- last writer session (conflict rule)
ALTER TABLE chapters ADD COLUMN text_chars INTEGER NOT NULL DEFAULT 0;   -- char weight for progression
ALTER TABLE chapters ADD COLUMN position_start INTEGER;                  -- optional positions list
-- reading mode must be stored too (F5): either `reading_progress.mode TEXT NOT NULL DEFAULT 'continuous'`
--   (per-work last mode) or account prefs `reader.mode`; the payload field must map to one of them. Pick one.
-- migrations are additive only: 0001_init.sql is checksum-immutable, so all of this goes in a new file.
-- Wire<->DB naming: chapter_progression <-> pct; total_progression <-> total_pct; chapter_hash <-> chapter_hash;
--   position/position_total <-> position/position_total; schema_version <-> schema_version.
-- history v2: sessions instead of coalesced progress ticks
CREATE TABLE reading_sessions (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  work_id TEXT NOT NULL REFERENCES works(id) ON DELETE CASCADE,
  opened_at INTEGER NOT NULL,
  last_read_at INTEGER NOT NULL,
  chapter_idx INTEGER NOT NULL,
  pct REAL NOT NULL DEFAULT 0.0,
  total_pct REAL NOT NULL DEFAULT 0.0,
  session_id TEXT
);
CREATE INDEX idx_sessions_account_last ON reading_sessions(account_id, last_read_at DESC);
```

**[J]** Migration from v1 rows: `total_pct = (Σ word_count of preceding chapters + pct × word_count(chapter)) / Σ word_count(readable chapters)`, computed in SQL/Rust once (chapters rows exist; fall back to `(chapter_idx - 1 + pct)/chapter_count` when all weights are 0). Backfill `reading_sessions` one row per `(account, work)` from `read_history` so History/Continue-reading are populated immediately (mirror of migration 0002's intent, but into the richer table).

**API changes (additive, versioned):**

* `PUT /api/v1/progress/{work_id}` accepts anchor v2 (`chapter_href`, `char_offset`, `chapter_progression`, `total_progression`, `chapter_hash`, `completed`, `mode`, `session_id`), keeps accepting v1 fields, returns the canonical v2 row + `server_updated_at` + `clamped` diagnostics.
* `POST /api/v1/reading/sessions` (open/heartbeat) and `PATCH`/implicit update on progress PUT; `GET /api/v1/reading/continue?limit=` for the Continue-reading rail; `GET /api/v1/history` returns deduped sessions; `DELETE` endpoints as in §5.1.
* `GET /api/v1/works/{id}` includes `progress.total_progression`, `position`, `completed`, `finished_at`, and chapter-level `word_count`/`text_chars` for the reader's own progression math. **It must also expose `chapters[].href` and a `content_hash`** — `ChapterView` currently selects only `idx,title,page_count,word_count` (`catalog/detail.rs:54-67,111`), so the client cannot emit `chapter_href`/`chapter_hash` until this is added.

### 7.2 Phased migration

| Phase | Goal | Scope | Exit criteria |
|---|---|---|---|
| **P0 — correctness** (1–3 days) | No cut lines, no drift, reliable save/restore | Architecture A on existing one-column DOM; measured page map (even coarsely); restore at anchor's line; correct page count; `ResizeObserver` + `visualViewport.resize` + fonts/images invalidation; save the *reading-line* anchor on page turn, not page top; page label from measured page map | Device QA: no page edge cuts or duplicated/missing lines at 320–430 px width, font 14–28 px, line-height 1.35–2.0; orientation change keeps the same text at the top; reload restores within the same paragraph; save happens on backgrounding |
| **P1 — mobile UX** | Page turns feel native; shell/chrome correct | Pointer-event pager (tap zones + swipe + keyboard), `touch-action`, `overscroll-behavior`, `dvh` + measured chrome vars + safe areas, reduced-motion animation, `aria-live` page announcement, RTL page order from EPUB `page-progression-direction`, HUD auto-hide interplay | QA matrix on iOS Safari + Android Chrome (portrait/landscape, notch, URL bar collapse, keyboard), no scroll leaks, no accidental turns while selecting, a11y pass with VoiceOver/TalkBack, keyboard-only pass |
| **P2 — file-wide progress & history** | Honest whole-book % , positions, History semantics | Schema v2 migration + backfill; server-side total progression/positions from `chapters.text_chars`/`word_count`; session-based history + Continue-reading; `completed`/`finished_at`; multi-device conflict rule; deep-link anchors; offline replay hardening | Existing accounts keep position after migration (±clamped); whole-book % monotonic for linear reads; Continue-reading stable during a session; History reflects visits; completion survives restart; cross-device sane |

**Risks:**

* **Measurement cost/thrash** on low-end phones (P0's biggest risk): O(lines) read-only measurement after each invalidation; mitigate by measuring once per layout epoch, debouncing resizes 120–200 ms, using `contain`, measuring only top-level blocks (not every inline), and by falling back to multicol page count (A) if line measurement exceeds a budget.
* **Late layout changes** (web fonts, lazy images) silently change geometry: must re-measure on `document.fonts.ready` and image load/decode; a page map built before images load will drift. This is the most likely source of "position not saved reliably" regressions if skipped.
* **Browser fragmentation quirks** (mobile Safari/WebKit, especially RTL/vertical) for architecture A; mitigated by the C fallback and by a browser matrix gate.
* **Anchor semantics change** (bytes→documented contract, chapter href identity, hash): must be versioned and dual-read during migration; bookmarks and any external sync (ao3instance parity) need the same envelope.
* **Write amplification**: progress PUT currently also writes history; session model + throttle keeps writes bounded, but the server must keep the transaction small and use WAL (already).
* **Conflict/regression**: a stale background tab can overwrite a newer position; mitigate with session/seq rule or at minimum "don't save when hidden and payload is behind".
* **Accessibility regressions** from custom pager (focus, screen-reader reading order, live announcements) — must be part of the definition of done, not deferred.
* **Double-page spreads / wider layouts** later will change page geometry; keep the pager one-page-per-view in the interface so spreads can be added as a layout mode.
* **Zero-bundler constraint**: all of this is plain ES modules + WASM changes; no new npm dependency needed. Paged.js/epub.js/foliate-js are reference implementations only, not dependencies.
* **Modularity gate (<800 LOC/file)**: `scripts/check-modularity.sh` enforces it and `web/js/reader_novel.js` is already at **797 lines**. The new modules in §7.1 are necessary, but the plan must first extract ~100–200 lines (search/settings/beacon or chapter lifecycle) out of `reader_novel.js`, and every new file must stay under the ceiling.
* **WASM size gate (<350 KiB gzip)**: the shipped artifact `crates/luthesca-wasm/pkg/luthesca_wasm_bg.wasm` is 263,795 B raw / **110,976 B gzip** (≈108 KiB vs 350 KiB budget) — ample headroom, but the page map must stay in Rust/WASM without adding new crates and must be measured after landing (`scripts/check-wasm-size.sh`).

### 7.3 Verification and test strategy

* **Rust unit tests (deterministic, no DOM):** page-map cases — empty chapter; one line per page; line exactly fitting; line straddling boundary (must not split); atomic image fitting/straddling/taller than page; table with `break-inside: avoid`; heading followed by paragraph; last page shorter than viewport; anchor at char boundary in multi-byte text; anchor→page and page→anchor round trip; content-hash change clamp; monotonic `total_progression`; positions list boundaries. Mirror the existing style in `paginate.rs` tests.
* **JS contract tests:** measurement → flat `Float64Array` shapes; invalidation triggers don't stack; save queue throttling/coalescing; offline queue replay order; URL/history state transitions. The repo has `tests/visual` fixtures and a `web/js` test-friendly module style; add DOM-level fixtures for measured geometry where possible.
* **Headless browser tests with the repo's existing zero-npm CDP harness** (`web/tests/audit-support.mjs` + `npx`-free Node, as used by `web/tests/reader_novel_e2e.mjs` / `scripts/ui-audit`); no Playwright/Puppeteer dependency is consistent with the project: layout-level assertions in Chromium — page count for a fixture chapter at fixed viewport/font; page start/end map invariants (no overlaps/gaps; every line fully inside exactly one page); no horizontal document overflow; keyboard turns; URL updates; restore after resize; `visibilitychange` flush (stubbed transport).
* **What headless cannot test** (must be real-device/manual QA): iOS Safari URL-bar collapse and `dvh`/`visualViewport` timing; rubber-banding and `overscroll-behavior` on iOS < 16; native momentum vs swipe thresholds; safe-area insets on notched devices; system Dynamic Type / OS font scaling; VoiceOver/TalkBack page announcements; bfcache on iOS; Android WebView variants; real font-loading latency; low-end CPU measurement cost. Headless emulation (device metrics override) validates *math and layout*, not *platform behavior* — state this in the QA plan.
* **Manual QA matrix:** {iPhone Safari, iPhone Chrome, iPad Safari, Android Chrome (mid + low-end), Firefox Android, desktop Chrome/Firefox/Safari} × {portrait, landscape} × {font 14/18/28, line-height 1.35/1.6/2.0, measure 50/68/80} × {plain prose, images, tables, `<pre>`, footnotes, RTL EPUB, long chapter 100k+ chars} × {online, offline, bfcache, reduced motion, screen reader}; plus a "resize torture" script (rapid orientation flips + URL bar toggles) asserting the anchor paragraph stays put.
* **Observability:** expose a debug handle (the reader already has `createReaderHandle`) with `pageMap`, `anchor`, `lastSave` state, and clamp reasons; log a warning when measurement budget or page count bounds are exceeded (existing `MAX_PAGES` guard should stay as a hostile-input bound).

---

## 8. Sources

All URLs verified with an HTTP 200 fetch on **2026-12-07** unless noted. Dead/incorrect candidates that were replaced: `https://idpf.org/epub/linking/cfi/epub-cfi-20140626.html` (404 → the current IDPF CFI page at `idpf.org/epub/linking/cfi/epub-cfi.html` works), `https://www.w3.org/TR/epub-cfi/` (404 → CFI is an IDPF publication, no W3C TR; use [S3]), `https://readium.org/architecture/providers/positions-list/` and `.../streamer/parser/positions.html` (404 → [S6]), `https://readium.org/readium-css/` (404 → [S11]), `https://webkit.org/blog/12465/viewport-units-in-safari/` (404 → [S58][S72]), `https://pagedjs.org/documentation/` (404 → [S23][S24]), `https://github.com/futurepress/epub.js/blob/master/documentation/README.md` (404 → [S20] is the current generated API doc).

| # | Source | URL | Supports |
|---|---|---|---|
| S1 | W3C, *EPUB 3.3* (REC, 13 Jan 2026) | https://www.w3.org/TR/epub-33/ | EPUB page-list nav = "list of pages for a print or other statically paginated source"; publication model |
| S2 | W3C, *EPUB Reading Systems 3.3* (REC, 17 Oct 2024) | https://www.w3.org/TR/epub-rs-33/ | reading-system requirements, page-progression-direction, content display area |
| S3 | IDPF, *EPUB Canonical Fragment Identifier (epubcfi) 1.1* | https://idpf.org/epub/linking/cfi/epub-cfi.html | CFI syntax (steps, `!`, `[id]`, `:` offsets), comparison/robustness tradeoff, target-location correction |
| S4 | Readium, *Web Publication Manifest* | https://readium.org/webpub-manifest/ | publication/reading-order model used by Readium locators |
| S5 | Readium, *Locators* | https://readium.org/architecture/models/locators/ | Locator object: href/type/locations{progression,position,totalProgression,fragments}/text |
| S6 | Readium, *Positions List* | https://readium.org/architecture/models/locators/positions/ | generated positions list (total + per-position fragment/position/progression) |
| S7 | Readium, *Best Practices for Locators per Format* | https://readium.org/architecture/models/locators/best-practices/format.html | EPUB progression MUST = href+type+progression; CFI/CSS selector/domRange optional |
| S8 | Readium, *Locator HTML Extension* | https://readium.org/architecture/models/locators/extensions/html.html | cssSelector/domRange/textNodeIndex/charOffset/partialCfi definitions |
| S9 | Readium, *Architecture* | https://readium.org/architecture/ | Streamer/Navigator split, models, positions service |
| S10 | Readium, *Navigator* | https://readium.org/architecture/navigator/ | navigator responsibilities incl. pagination, injection, display modes |
| S11 | Readium, *readium-css* (repo) | https://github.com/readium/readium-css | Readium CSS: paged and scrolled views |
| S12 | Readium, *kotlin-toolkit* (repo) | https://github.com/readium/kotlin-toolkit | official navigator implementation, pagination feature table |
| S13 | Readium, *Navigator guide* (raw docs) | https://raw.githubusercontent.com/readium/kotlin-toolkit/develop/docs/guides/navigator/navigator.md | "Readium does not have the concept of pages…", currentLocator, totalProgression, positions |
| S14 | EDRLab, *Thorium Reader* (repo) | https://github.com/edrlab/thorium-reader | Readium-based desktop reader, page-list/TOC/bookmarks/accessibility |
| S15 | *foliate-js* (repo) | https://github.com/johnfactotum/foliate-js | JS EPUB reader reference implementation |
| S16 | *foliate-js `paginator.js`* (raw) | https://raw.githubusercontent.com/johnfactotum/foliate-js/master/paginator.js | CSS column pagination (`column-width`, `column-fill:auto`), expanded iframe, pageCount from content range, WebKit column-break offset commentary |
| S17 | *foliate-js demo* | https://johnfactotum.github.io/foliate-js/ | live implementation check |
| S18 | *epub.js* (repo) | https://github.com/futurepress/epub.js | JS EPUB reader reference implementation |
| S19 | *epub.js `locations.js`* (raw source) | https://raw.githubusercontent.com/futurepress/epub.js/master/src/locations.js | generate positions from char chunks; locationFromCfi/percentageFromCfi/cfiFromPercentage |
| S20 | *epub.js API documentation* (raw generated doc) | https://raw.githubusercontent.com/futurepress/epub.js/master/documentation/md/API.md | public Locations/EpubCFI/rendition API |
| S21 | *epub.js default manager* (raw source) | https://raw.githubusercontent.com/futurepress/epub.js/master/src/managers/default/index.js | page turns via `container.scrollLeft`, page width/delta handling |
| S22 | *epub.js snap helper* (raw source) | https://raw.githubusercontent.com/futurepress/epub.js/master/src/managers/helpers/snap.js | manual page snapping when CSS snap unavailable; needsSnap/page width |
| S23 | *Paged.js* (site) | https://pagedjs.org/ | "transform HTML document into print-ready pdf" (print-only scope) |
| S24 | *Paged.js* (repo) | https://github.com/pagedjs/pagedjs | polyfill of Paged Media/Generated Content CSS modules; chunker |
| S25 | *KOReader* (repo) | https://github.com/koreader/koreader | e-ink reader implementation of reading position/history |
| S26 | *KOReader `readerrolling.lua`* (raw source) | https://raw.githubusercontent.com/koreader/koreader/master/frontend/apps/reader/modules/readerrolling.lua | three progress measures; xpointer kept across reflow, updated on explicit turns |
| S27 | *crengine* (repo) | https://github.com/koreader/crengine | DOM/CSS ebook layout engine behind KOReader |
| S28 | CSSWG, *CSS Multi-column Layout Level 1* (ED) | https://drafts.csswg.org/css-multicol-1/ | column boxes as fragmentation context; `column-fill` balance/sequential; multicol overflow |
| S29 | CSSWG, *CSS Fragmentation (Break) Level 3* (ED) | https://drafts.csswg.org/css-break-3/ | fragmentainers; break points incl. **between line boxes**; line boxes are monolithic; orphans/widows |
| S30 | CSSWG, *CSS Overflow Level 4* (ED) | https://drafts.csswg.org/css-overflow-4/ | overflow clipping/scrollable overflow semantics for the pager clip surface |
| S31 | CSSWG, *CSS Paged Media Level 3* (ED) | https://drafts.csswg.org/css-page-3/ | page model / page-margin boxes (print scope) |
| S32 | CSSWG, *CSS Generated Content for Paged Media Level 3* (ED) | https://drafts.csswg.org/css-gcpm-3/ | GCPM status/scope: paged media only |
| S33 | CSSWG, *CSS Scroll Snap Level 1* (ED) | https://drafts.csswg.org/css-scroll-snap-1/ | snap positions/areas, scroll-snap-stop (at-risk note) |
| S34 | CSSWG, *CSS Writing Modes Level 4* (ED) | https://drafts.csswg.org/css-writing-modes-4/ | inline base direction / block flow direction (pagination axis, RTL/vertical) |
| S35 | CSSWG, *CSS Containment Level 2* (ED) | https://drafts.csswg.org/css-contain-2/ | layout/paint containment for the paged stage |
| S36 | CSSWG, *CSSOM View* (ED) | https://drafts.csswg.org/cssom-view/ | `getClientRects` algorithm / geometry APIs |
| S37 | WHATWG, *HTML — Navigation and history APIs* | https://html.spec.whatwg.org/multipage/nav-history-apis.html | History API, `scrollRestoration` enum, push/replaceState |
| S38 | WHATWG, *Fetch Standard* | https://fetch.spec.whatwg.org/ | keepalive flag; 64 KiB total inflight keepalive limit for bodies |
| S39 | W3C WAI, *Understanding SC 1.4.10 Reflow* | https://www.w3.org/WAI/WCAG22/Understanding/reflow.html | 320 CSS px / no two-dimensional scrolling |
| S40 | W3C WAI, *Understanding SC 1.4.4 Resize Text* | https://www.w3.org/WAI/WCAG22/Understanding/resize-text.html | text resize to 200% without loss |
| S41 | W3C WAI, *Understanding SC 2.5.8 Target Size (Minimum)* | https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html | 24×24 CSS px minimum pointer target |
| S42 | W3C WAI, *Understanding SC 2.3.3 Animation from Interactions* | https://www.w3.org/WAI/WCAG22/Understanding/animation-from-interactions.html | interaction-triggered motion must be disableable |
| S43 | W3C WAI, *Understanding SC 2.1.1 Keyboard* | https://www.w3.org/WAI/WCAG22/Understanding/keyboard.html | all functionality operable via keyboard |
| S44 | MDN, *touch-action* | https://developer.mozilla.org/en-US/docs/Web/CSS/touch-action | pan/zoom gesture delegation values; gesture-in-progress immutability |
| S45 | MDN, *overscroll-behavior* | https://developer.mozilla.org/en-US/docs/Web/CSS/overscroll-behavior | scroll chaining control; compat caveat |
| S46 | MDN, *column-fill* | https://developer.mozilla.org/en-US/docs/Web/CSS/column-fill | `auto` sequential fill vs `balance`; fragmented-context behavior |
| S47 | MDN, *column-width* | https://developer.mozilla.org/en-US/docs/Web/CSS/column-width | column sizing used by the column pager |
| S48 | MDN, *scroll-snap-type* | https://developer.mozilla.org/en-US/docs/Web/CSS/scroll-snap-type | snap axis/strictness (`mandatory`/`proximity`); Baseline since April 2022 |
| S49 | MDN, *scroll-snap-stop* | https://developer.mozilla.org/en-US/docs/Web/CSS/scroll-snap-stop | preventing fast flings from skipping pages; Baseline since July 2022 |
| S50 | MDN, *VisualViewport* | https://developer.mozilla.org/en-US/docs/Web/API/VisualViewport | height/offsetTop/pageTop/scale; resize/scroll events |
| S51 | MDN, *History: scrollRestoration* | https://developer.mozilla.org/en-US/docs/Web/API/History/scrollRestoration | auto/manual scroll restoration |
| S52 | MDN, *Window: pageshow event* | https://developer.mozilla.org/en-US/docs/Web/API/Window/pageshow_event | bfcache restore, `persisted`, initial load |
| S53 | MDN, *Window: pagehide event* | https://developer.mozilla.org/en-US/docs/Web/API/Window/pagehide_event | unload/bfcache entry timing for save flush |
| S54 | MDN, *Document: visibilitychange event* | https://developer.mozilla.org/en-US/docs/Web/API/Document/visibilitychange_event | hidden/visible lifecycle hook |
| S55 | MDN, *Navigator.sendBeacon* | https://developer.mozilla.org/en-US/docs/Web/API/Navigator/sendBeacon | POST-only async beacon, 64 KiB queued cap, no headers |
| S56 | MDN, *Request: keepalive* | https://developer.mozilla.org/en-US/docs/Web/API/Request/keepalive | keeping fetches alive across unload |
| S57 | MDN, *env()* | https://developer.mozilla.org/en-US/docs/Web/CSS/env | safe-area-inset variables |
| S58 | MDN, *length* (viewport units) | https://developer.mozilla.org/en-US/docs/Web/CSS/length | `svh`/`lvh`/`dvh` definitions, `vh == lvh` |
| S59 | MDN, *Element.getClientRects* | https://developer.mozilla.org/en-US/docs/Web/API/Element/getClientRects | one rect per line box for multiline inlines |
| S60 | MDN, *Range.getClientRects* | https://developer.mozilla.org/en-US/docs/Web/API/Range/getClientRects | rect aggregation for a text range (line measurement primitive) |
| S61 | MDN, *Pointer events* | https://developer.mozilla.org/en-US/docs/Web/API/Pointer_events | unified mouse/pen/touch event model |
| S62 | MDN, *prefers-reduced-motion* | https://developer.mozilla.org/en-US/docs/Web/CSS/@media/prefers-reduced-motion | OS motion preference hook |
| S63 | MDN, *contain* | https://developer.mozilla.org/en-US/docs/Web/CSS/contain | layout/paint containment |
| S64 | MDN, *user-select* | https://developer.mozilla.org/en-US/docs/Web/CSS/user-select | selection behavior (accidental-selection control) |
| S65 | MDN, *Document.caretPositionFromPoint* | https://developer.mozilla.org/en-US/docs/Web/API/Document/caretPositionFromPoint | point→DOM node+offset (page→anchor fast path), Baseline 2025 |
| S66 | MDN, *Document.caretRangeFromPoint* | https://developer.mozilla.org/en-US/docs/Web/API/Document/caretRangeFromPoint | Safari/WebKit fallback for point→caret mapping |
| S67 | MDN, *History.pushState* | https://developer.mozilla.org/en-US/docs/Web/API/History/pushState | add/replace history entries and URL |
| S68 | MDN, *ARIA live regions* | https://developer.mozilla.org/en-US/docs/Web/Accessibility/ARIA/ARIA_Live_Regions | polite page-turn announcements |
| S69 | MDN, *@page* | https://developer.mozilla.org/en-US/docs/Web/CSS/@page | @page modifies printed pages (print scope, partial support) |
| S70 | MDN, *writing-mode* | https://developer.mozilla.org/en-US/docs/Web/CSS/writing-mode | vertical/horizontal writing modes |
| S71 | MDN, *direction* | https://developer.mozilla.org/en-US/docs/Web/CSS/direction | RTL/LTR inline base direction |
| S72 | web.dev, *The large, small, and dynamic viewport units* | https://web.dev/blog/viewport-units | dvh/svh/lvh semantics and browser support |
| S73 | web.dev, *Back/forward cache* | https://web.dev/articles/bfcache | pageshow/pagehide `persisted`, bfcache behavior |
| S74 | web.dev, *Accessible tap targets* | https://web.dev/articles/accessible-tap-targets | ~48 dp minimum touch target recommendation |
| S75 | web.dev, *Well-controlled scrolling with CSS Scroll Snap* | https://web.dev/articles/css-scroll-snap | paginated articles/carousels with CSS snap |
| S76 | WebKit blog, *Designing Websites for iPhone X* | https://webkit.org/blog/7929/designing-websites-for-iphone-x/ | viewport-fit=cover + safe-area insets |
| S77 | WebKit blog, *WebKit Features in Safari 16.0* | https://webkit.org/blog/13152/webkit-features-in-safari-16-0/ | overscroll-behavior support / scroll-chaining control in Safari |
| S78 | Chrome for Developers, *Page Lifecycle API* | https://developer.chrome.com/docs/web-platform/page-lifecycle-api | freeze/discard, visibilitychange/pagehide guidance |
| S79 | SQLite, *UPSERT* | https://sqlite.org/lang_upsert.html | upsert semantics for progress/session writes |

**Additional repo evidence (read, not fetched):** `crates/luthesca-wasm/src/novel/paginate.rs`, `anchor.rs`, `tokenizer.rs`, `wasm.rs`; `web/js/reader_novel.js`, `reader_novel_config.js`, `reader_novel_engine.js`, `reader_novel_chrome.js`, `web/js/views/reader.js`, `web/js/router.js`; `web/css/reader.css`; `crates/luthesca-server/src/server/user_state.rs`, `user_state/history.rs`; `migrations_library/0001_init.sql`, `0002_backfill_read_history.sql`; `InitialIMPL.md` §A.1.7, §B.1.2, §B.1.4.

### 8.1 Evidence table — what each fetched page directly established

| Claim used in this report | Evidence (source IDs) |
|---|---|
| Fragmentainer breaks happen between line boxes, line boxes have no internal break points | S29 (§2, §4.1; quoted) |
| Multicol fills sequentially with `column-fill:auto`; balancing is default | S28 §7; S46 |
| `@page`/GCPM are print-scoped; no screen pagination API pipes | S69, S31, S32 (scope); no CSSOM page API in S36 — [J] |
| Line measurement is possible via per-line client rects | S59, S60, S36 |
| Point→caret mapping for page→anchor | S65, S66 |
| Readium position model = Locator + progression/totalProgression/position; no pages | S5, S6, S7, S13 (quoted), S12 |
| Readium CFI optional; CFI structure/robustness tradeoff | S3 (quoted), S7 |
| epub.js paginates with columns+scrollLeft and generated CFI positions | S19, S21, S22, S20 |
| foliate-js column pager details and WebKit caveats | S16 |
| KOReader keeps xpointer across reflow; page/percent unsuitable | S26 (quoted), S27 |
| Paged.js is a print-layout polyfill | S23, S24 |
| EPUB page-list is print pagination, not runtime pages | S1 (quoted) |
| Touch-action semantics; pointer events unified model | S44, S61 |
| overscroll-behavior + Safari 16 support | S45, S77 |
| dvh/svh/lvh + URL-bar behavior | S58, S72, S50 |
| safe-area insets + viewport-fit | S57, S76 |
| beacon 64 KiB POST-only; keepalive 64 KiB total | S55; **S38** carries the 64 KiB aggregate keepalive cap (§ HTTP-network-or-cache fetch); S56 documents the keepalive flag only |
| pagehide/pageshow + bfcache + lifecycle guidance | S52, S53, S54, S73, S78 |
| scrollRestoration manual/auto; push/replaceState | S51, S67, S37 |
| WCAG reflow/target/keyboard/motion | S39, S40, S41, S42, S43 |
| scroll-snap mandatory/stop behavior | S33, S48, S49, S75 |
| writing modes/direction drive page axis | S34, S70, S71 |
| upsert for progress/session writes | S79 |
| Accessibility live announcements for page turns | S68 |

---

## 9. Open questions / not verified

1. **No in-repo verification of device behavior.** This research did not run the app or any device/browser test (task constraint: no server/build). Claims about iOS/Android behaviour are from cited platform docs/engineering judgement; the QA matrix in §7.3 must confirm them.
2. **Browser support of specific fragmentation features** (`break-inside: avoid` on images in multicol, WebKit column-break offset for RTL/vertical) is uneven; [S16] documents real-world workarounds but I did not empirically test current Safari/Chrome versions. Architecture A therefore needs the architecture-C fallback gate.
3. **CFI/W3C status:** EPUB CFI is an IDPF 1.1 spec [S3]; the older `w3.org/TR/epub-cfi/` URL does not exist. I did not find a W3C-`/TR/` CFI document, so the report treats the IDPF spec as canonical.
4. **Readium README/docs URLs for Readium CSS live docs** moved (`readium.org/readium-css/` 404); the repo [S11] is the stable reference. The Readium *positions-list* path was corrected to the locators/positions page [S6].
5. **`caretPositionFromPoint` Baseline 2025** [S65] implies older iOS Safari may lack it; the fallback [S66] is assumed available, but exact minimum versions were not verified per-device here.
6. **Measurements/perf numbers** (e.g. "5–40 ms per chapter") are estimates/judgement, not benchmarked in this repo.
7. **Multi-device conflict semantics** are a recommendation; the final rule needs product sign-off (silent LWW vs `409` with both candidates).
8. **No source found for a browser-native "page boxes on screen" API**; the negative claim is based on CSSOM View [S36] + print-scoped `@page` [S69] + GCPM scope [S32], and should be treated as [J] engineering conclusion, not a quoted spec sentence.
