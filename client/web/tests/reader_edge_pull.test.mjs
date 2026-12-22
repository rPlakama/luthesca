#!/usr/bin/env node
/**
 * Dependency-free Node unit gate for the FEAT-04/05 pure logic behind the
 * stretchy M3 chapter transition + ring prefetcher:
 *
 *   - `reader_edge_pull.js`: compact pill labels, rubber-band progress,
 *     arm/disarm hysteresis, muted boundary cap/resistance.
 *   - `reader_novel_pager.js` / `reader_novel_config.js`: target resolution,
 *     landing-anchor semantics (arrow pull = end of previous chapter/volume,
 *     explicit HUD/TOC jumps = start), blank-row skipping, multi-volume
 *     chaining, and AO3 staying intra-work.
 *   - `worker_ring.js`: JS fallback window `[p-1 ..= p+4]` + priority order
 *     matching `luthesca-wasm::manga::prefetch`, and LRU eviction accounting.
 *
 * No browser/CDP needed (the Chromium E2E covers DOM/pointer/wheel wiring):
 *   node client/web/tests/reader_edge_pull.test.mjs
 */

import assert from "node:assert/strict";
import { EDGE_PULL_LIMITS as L, compactPullLabel, pullProgressFor } from "../js/reader_edge_pull.js";
import {
  hasAdjacentNovelTarget, resolveNovelPullTargets, stepAdjacentNovelTarget,
} from "../js/reader_novel_pager.js";
import {
  chapterNavigation, lastReadableChapter, resolveChapterTarget, resolveOpeningChapter,
} from "../js/reader_novel_config.js";
import { DEFAULT_CEILING_BYTES, FallbackRing } from "../js/worker_ring.js";

const results = [];
function check(name, fn) {
  try {
    fn();
    results.push({ name, ok: true });
    console.log(`PASS  ${name}`);
  } catch (error) {
    results.push({ name, ok: false, detail: error?.message ?? String(error) });
    console.error(`FAIL  ${name}\n      ${error?.message ?? error}`);
  }
}

/* ---------------------------- pill labels -------------------------------- */
check("compactPullLabel prefers the numeric chapter cue", () => {
  assert.equal(compactPullLabel({ chapterIdx: 3, title: "The Glass Orchard" }), "Ch. 3");
  assert.equal(compactPullLabel({ chapterIdx: "12" }), "Ch. 12");
});
check("compactPullLabel truncates volume titles to 20 chars with an ellipsis", () => {
  const label = compactPullLabel({ title: "The extraordinarily long volume title" });
  assert.ok(label.length <= 20, `len=${label.length}`);
  assert.ok(label.endsWith("…"), label);
  assert.equal(compactPullLabel({ title: "Volume 2" }), "Volume 2");
  assert.equal(compactPullLabel({ fallback: "Next" }), "Next");
});

/* ------------------------ rubber-band kinematics ------------------------- */
check("pull progress phases in from the 0..0.12 deadzone", () => {
  assert.equal(pullProgressFor({ deltaPx: 0 }).progress, 0);
  assert.ok(pullProgressFor({ deltaPx: 8 }).progress < L.DEADZONE_PROGRESS);
});
check("crossing the 92px threshold arms the pull exactly at >= 1.0", () => {
  assert.equal(pullProgressFor({ deltaPx: L.THRESHOLD_PX - 1 }).armed, false);
  const at = pullProgressFor({ deltaPx: L.THRESHOLD_PX });
  assert.equal(at.armed, true);
  assert.equal(at.progress, 1);
  assert.ok(at.offsetPx > 0 && at.offsetPx < L.MAX_OFFSET_PX);
});
check("hysteresis keeps an armed pull armed down to 0.85 and disarms below", () => {
  assert.equal(pullProgressFor({ deltaPx: 80, wasArmed: true }).armed, true); // 0.870 >= 0.85
  assert.equal(pullProgressFor({ deltaPx: 78, wasArmed: true }).armed, false); // 0.848 < 0.85
  assert.equal(pullProgressFor({ deltaPx: 78, wasArmed: false }).armed, false);
  assert.equal(pullProgressFor({ deltaPx: 80, wasArmed: false }).armed, false); // no re-arm below 1.0
});
check("muted boundary pill is higher-resistance, non-armable and capped", () => {
  const available = pullProgressFor({ deltaPx: 400, isAvailable: true });
  const muted = pullProgressFor({ deltaPx: 400, isAvailable: false });
  assert.equal(muted.armed, false);
  assert.ok(muted.rawPx < available.rawPx, `${muted.rawPx} < ${available.rawPx}`);
  assert.ok(muted.progress < available.progress);
  assert.ok(muted.progress <= L.MUTED_MAX_PROGRESS + 1e-9);
  assert.ok(muted.offsetPx < available.offsetPx);
  assert.equal(pullProgressFor({ deltaPx: 4000, isAvailable: false }).progress, L.MUTED_MAX_PROGRESS);
});
check("a muted target can never arm even past 1000px of pull", () => {
  for (const delta of [100, 400, 1200, 5000]) {
    assert.equal(pullProgressFor({ deltaPx: delta, isAvailable: false }).armed, false, `delta=${delta}`);
  }
});
check("incremental drag deltas accumulate through baseRawPx", () => {
  let raw = 0;
  let armed = false;
  for (let i = 0; i < 3; i += 1) {
    const step = pullProgressFor({ deltaPx: 32, baseRawPx: raw, wasArmed: armed });
    raw = step.rawPx;
    armed = step.armed;
  }
  assert.equal(raw, 96);
  assert.equal(armed, true);
});
check("rubber-band offset is monotonic and saturates below MAX_OFFSET_PX", () => {
  let prev = 0;
  for (const delta of [10, 40, 92, 200, 900, 5000]) {
    const offset = pullProgressFor({ deltaPx: delta }).offsetPx;
    assert.ok(offset >= prev, `offset must not shrink at ${delta}`);
    if (delta <= 200) assert.ok(offset > prev, `offset must grow at ${delta}`);
    assert.ok(offset <= L.MAX_OFFSET_PX, `offset ${offset} <= ${L.MAX_OFFSET_PX}`);
    prev = offset;
  }
  assert.ok(prev > 70, "large pulls approach the 74px offset cap");
});

/* ------------------------------ novel targets ---------------------------- */
const blankWork = {
  id: "blank",
  chapters: [
    { idx: 1, title: "Front matter", word_count: 0 },
    { idx: 2, title: "Rainfall", word_count: 420 },
    { idx: 3, title: "The Glass Orchard", word_count: 450 },
    { idx: 4, title: "Back matter", word_count: 0 },
  ],
};
check("blank-row helpers: last readable + navigation skip front/back matter", () => {
  assert.equal(lastReadableChapter(blankWork), 3);
  assert.deepEqual(chapterNavigation(blankWork, 2), { previous: null, next: 3 });
  assert.deepEqual(chapterNavigation(blankWork, 3), { previous: 2, next: null });
  assert.equal(resolveOpeningChapter(blankWork, 1, null), 2);
  assert.equal(resolveChapterTarget(blankWork, 4, -1), 3);
});
check("legacy rows without word_count stay navigable", () => {
  const legacy = { chapters: [{ idx: 1, title: "A" }, { idx: 2, title: "B" }] };
  assert.equal(lastReadableChapter(legacy), 2);
  assert.deepEqual(chapterNavigation(legacy, 1), { previous: null, next: 2 });
});

function novelReader({ chapterIdx = 2, neighbors = null, onNavigateWork = true, chapters = blankWork.chapters } = {}) {
  const reader = {
    chapterIdx,
    work: { id: "work", chapters },
    neighbors,
    opts: onNavigateWork ? { onNavigateWork() {} } : {},
    calls: [],
    flushBeacon() { this.calls.push(["beacon"]); },
    setChapter(idx, options) { this.calls.push(["setChapter", idx, options]); return Promise.resolve(idx); },
  };
  if (onNavigateWork) reader.opts.onNavigateWork = (id, state) => reader.calls.push(["navigateWork", id, state]);
  return reader;
}

check("hasAdjacent: intra-work first, sibling series volume only when chaining is wired", () => {
  const reader = novelReader({ chapterIdx: 3, neighbors: { prev_work_id: "vol-1", next_work_id: "vol-3" } });
  assert.equal(hasAdjacentNovelTarget(reader, 1), true); // next volume at last readable chapter
  assert.equal(hasAdjacentNovelTarget(reader, -1), true); // intra-work prev
  const ao3 = novelReader({ chapterIdx: 3, neighbors: { prev_work_id: "vol-1", next_work_id: "vol-3" }, onNavigateWork: false });
  assert.equal(hasAdjacentNovelTarget(ao3, 1), false, "AO3 never chains works");
  assert.equal(hasAdjacentNovelTarget(ao3, -1), true, "AO3 stays intra-work");
});
check("stepAdjacent forward lands on the START of the next chapter", () => {
  const reader = novelReader({ chapterIdx: 2 });
  assert.equal(stepAdjacentNovelTarget(reader, 1, { landAtEndOnPrev: true }), true);
  assert.deepEqual(reader.calls[0], ["setChapter", 3, { position: "start" }]);
});
check("stepAdjacent backward lands on the END (landing-anchor spec)", () => {
  const reader = novelReader({ chapterIdx: 3 });
  assert.equal(stepAdjacentNovelTarget(reader, -1, { landAtEndOnPrev: true }), true);
  assert.deepEqual(reader.calls[0], ["setChapter", 2, { position: "end" }]);
});
check("explicit HUD/TOC chapter jumps land at the START", () => {
  const reader = novelReader({ chapterIdx: 3 });
  assert.equal(stepAdjacentNovelTarget(reader, -1, { landAtEndOnPrev: false }), true);
  assert.deepEqual(reader.calls[0], ["setChapter", 2, { position: "start" }]);
});
check("forward chaining past the last readable chapter opens next volume at START", () => {
  const reader = novelReader({
    chapterIdx: 3,
    neighbors: { prev_work_id: "vol-1", prev_title: "Volume 1", next_work_id: "vol-3", next_title: "Volume 3" },
  });
  assert.equal(stepAdjacentNovelTarget(reader, 1, { landAtEndOnPrev: true }), true);
  const nav = reader.calls.find((entry) => entry[0] === "navigateWork");
  assert.deepEqual(nav, ["navigateWork", "vol-3", { position: "start" }]);
  assert.ok(reader.calls.some((entry) => entry[0] === "beacon"), "flushes progress before volume change");
});
check("backward chaining before the first readable chapter opens prev volume at END", () => {
  const reader = novelReader({
    chapterIdx: 2,
    neighbors: { prev_work_id: "vol-1", prev_title: "Volume 1", next_work_id: "vol-3", next_title: "Volume 3" },
  });
  assert.equal(stepAdjacentNovelTarget(reader, -1, { landAtEndOnPrev: true }), true);
  assert.deepEqual(reader.calls.find((entry) => entry[0] === "navigateWork"), ["navigateWork", "vol-1", { position: "end" }]);
});
check("no target at the real boundary: returns false and never loops", () => {
  const reader = novelReader({ chapterIdx: 3 });
  assert.equal(stepAdjacentNovelTarget(reader, 1, { landAtEndOnPrev: true }), false);
  const first = novelReader({ chapterIdx: 2 });
  assert.equal(stepAdjacentNovelTarget(first, -1, { landAtEndOnPrev: true }), false);
  assert.equal(first.calls.length, 0);
});
check("pull targets: chapter hint, volume title, and muted Start/Finished boundary pills", () => {
  const readable = [
    { idx: 1, title: "One", word_count: 10 }, { idx: 2, title: "Two", word_count: 10 },
    { idx: 3, title: "The Glass Orchard", word_count: 10 }, { idx: 4, title: "Four", word_count: 10 },
  ];
  const interior = novelReader({ chapterIdx: 2, chapters: readable });
  assert.deepEqual(resolveNovelPullTargets(interior), {
    prevTarget: { label: "Ch. 1", isAvailable: true },
    nextTarget: { label: "Ch. 3", isAvailable: true },
  });
  const first = resolveNovelPullTargets(novelReader({ chapterIdx: 1, chapters: readable })).prevTarget;
  assert.deepEqual(first, { label: "Start", isAvailable: false });
  const last = resolveNovelPullTargets(novelReader({ chapterIdx: 4, chapters: readable })).nextTarget;
  assert.deepEqual(last, { label: "Finished", isAvailable: false });
  const boundary = novelReader({ chapterIdx: 3 });
  const { prevTarget, nextTarget } = resolveNovelPullTargets(boundary);
  assert.equal(nextTarget.isAvailable, false);
  assert.equal(nextTarget.label, "Finished");
  assert.deepEqual(prevTarget, { label: "Ch. 2", isAvailable: true });
  const firstBoundary = resolveNovelPullTargets(novelReader({ chapterIdx: 2 })).prevTarget;
  assert.deepEqual(firstBoundary, { label: "Start", isAvailable: false });
  const onlyChapter = novelReader({ chapterIdx: 1, chapters: [{ idx: 1, title: "Only", word_count: 5 }] });
  const solo = resolveNovelPullTargets(onlyChapter);
  assert.deepEqual(solo.prevTarget, { label: "Start", isAvailable: false });
  assert.deepEqual(solo.nextTarget, { label: "Finished", isAvailable: false });
});
check("pull targets at a volume boundary expose the sibling volume title", () => {
  const reader = novelReader({
    chapterIdx: 3,
    neighbors: { prev_work_id: "vol-1", prev_title: "Volume 1", next_work_id: "vol-3", next_title: "Volume 3" },
  });
  const { prevTarget, nextTarget } = resolveNovelPullTargets(reader);
  assert.deepEqual(prevTarget, { label: "Ch. 2", isAvailable: true });
  assert.deepEqual(nextTarget, { label: "Volume 3", isAvailable: true });
  const ao3 = resolveNovelPullTargets(novelReader({
    chapterIdx: 3,
    neighbors: { prev_work_id: "vol-1", next_work_id: "vol-3", next_title: "Volume 3" },
    onNavigateWork: false,
  }));
  assert.equal(ao3.nextTarget.isAvailable, false);
  assert.equal(ao3.nextTarget.label, "Finished");
});

/* --------------------------- ring fallback ------------------------------- */
check("FallbackRing window matches WASM [p-1 ..= p+4]", () => {
  const ring = new FallbackRing(12, DEFAULT_CEILING_BYTES, () => false);
  ring.set_page(0);
  assert.deepEqual(ring.window(), [0, 1, 2, 3, 4]);
  ring.set_page(3);
  assert.deepEqual(ring.window(), [2, 3, 4, 5, 6, 7]);
  ring.set_page(10);
  assert.deepEqual(ring.window(), [9, 10, 11]);
  ring.set_page(11);
  assert.deepEqual(ring.window(), [10, 11]);
});
check("FallbackRing priority: p+1, p+2, p-1 safety buffer, then p+3..p+4", () => {
  const ring = new FallbackRing(12, DEFAULT_CEILING_BYTES, () => false);
  ring.set_page(0);
  assert.deepEqual(ring.priority(), [1, 2, 3, 4]);
  ring.set_page(3);
  assert.deepEqual(ring.priority(), [4, 5, 2, 6, 7]);
  ring.set_page(11);
  assert.deepEqual(ring.priority(), [10]);
});
check("FallbackRing LRU eviction accounts every byte under the ceiling", () => {
  // Out-of-window pages are evicted before the protected ring window.
  const ring = new FallbackRing(12, 10_000, () => false);
  ring.set_page(5);
  assert.deepEqual(ring.insert(5, 4_000), []);
  assert.deepEqual(ring.insert(6, 4_000), []);
  assert.equal(ring.bytes_used(), 8_000);
  assert.deepEqual(ring.insert(1, 4_000), [1]);
  assert.equal(ring.bytes_used(), 8_000);
  // Inside the protected window, the page farthest from the current page is
  // evicted first (then LRU), sparing the visible current page.
  const lru = new FallbackRing(12, 8_000, () => false);
  lru.set_page(5);
  lru.insert(5, 4_000);
  lru.insert(6, 4_000);
  assert.deepEqual(lru.insert(7, 4_000), [7]);
  assert.deepEqual(lru.resident().sort((a, b) => a - b), [5, 6]);
  assert.ok(lru.bytes_used() <= 8_000);
});
check("FallbackRing honours a shrunken ceiling (HD cache budget) via set_ceiling + evict", () => {
  const ring = new FallbackRing(12, 20_000, () => false);
  ring.insert(0, 6_000);
  ring.insert(1, 6_000);
  ring.insert(2, 6_000);
  assert.equal(ring.bytes_used(), 18_000);
  ring.set_ceiling(10_000);
  const evicted = ring.evict();
  assert.ok(evicted.length >= 1, "evicts ring slots down to the reduced ceiling");
  assert.ok(ring.bytes_used() <= 10_000, `${ring.bytes_used()} <= 10000`);
  ring.set_ceiling(DEFAULT_CEILING_BYTES);
  assert.equal(ring.bytes_ceiling(), DEFAULT_CEILING_BYTES);
});

const failed = results.filter((entry) => !entry.ok);
console.log(`\n=== reader_edge_pull pure unit gate: ${results.length - failed.length}/${results.length} passed ===`);
if (failed.length > 0) process.exitCode = 1;
