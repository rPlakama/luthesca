/**
 * Luthesca — in-chapter search for the reflowable reader (`reader_novel`).
 *
 * Extracted from `reader_novel.js` to keep the orchestrator inside the
 * project's 800-LOC modularity ceiling. Functions operate on the live reader
 * instance (`reader.session`, `reader.search`, `reader.searchRefs`, page /
 * continuous geometry); no DOM writes happen here except the search bar state
 * and CSS Custom Highlights.
 */

import { TIMINGS } from "./reader_novel_config.js";
import { applySearchHighlights, clearSearchHighlights } from "./reader_novel_chrome.js";
import { rangeBetween, scalarToUnit } from "./reader_novel_engine.js";

/** Opens the in-chapter search bar and focuses the input. */
export function openReaderSearch(reader) {
  if (!reader.searchRefs) return null;
  reader.searchRefs.form.hidden = false;
  reader.search.open = true;
  reader.searchRefs.input.focus();
  reader.searchRefs.input.select();
  reader.setStatus("Type to search this chapter; Enter jumps to the next match, Escape closes.");
  return reader.search;
}

/** Closes the search bar and clears its state + highlights. */
export function closeReaderSearch(reader) {
  if (!reader.searchRefs) return;
  reader.searchRefs.form.hidden = true;
  Object.assign(reader.search, { open: false, query: "", hits: [], index: -1 });
  reader.searchRefs.input.value = "";
  reader.searchRefs.count.textContent = "0/0";
  clearReaderHighlights(reader);
  reader.setStatus("");
}

/** Debounced query scheduling. */
export function scheduleReaderSearch(reader) {
  clearTimeout(reader.timers.search);
  reader.timers.search = setTimeout(() => {
    reader.timers.search = 0;
    runReaderSearch(reader, reader.searchRefs?.input?.value ?? "");
  }, TIMINGS.search);
}

/** Runs a query, paints hits and jumps to the first match. */
export function runReaderSearch(reader, query) {
  reader.search.query = String(query ?? "");
  reader.search.hits = [];
  reader.search.index = -1;
  if (!reader.search.query.trim() || !reader.session) {
    updateSearchCount(reader);
    clearReaderHighlights(reader);
    return 0;
  }
  const hits = reader.session.search(reader.search.query, reader.opts.searchLimit);
  reader.search.hits = Array.isArray(hits) ? [...hits] : [];
  reader.search.index = reader.search.hits.length > 0 ? 0 : -1;
  updateSearchCount(reader);
  applyReaderHighlights(reader);
  if (reader.search.index >= 0) jumpToHit(reader, reader.search.hits[reader.search.index]);
  return reader.search.hits.length;
}

/** Moves to the next/previous hit. */
export function jumpReaderMatch(reader, delta) {
  const total = reader.search.hits.length;
  if (total === 0) return;
  reader.search.index = (reader.search.index + delta + total) % total;
  updateSearchCount(reader);
  applyReaderHighlights(reader);
  jumpToHit(reader, reader.search.hits[reader.search.index]);
}

/** Clears CSS Custom Highlight ranges. */
export function clearReaderHighlights(reader) {
  void reader;
  clearSearchHighlights(globalThis.CSS?.highlights);
}

/** Range of one search hit inside its rendered block. */
export function rangeForHit(reader, hit) {
  const block = reader.chapter?.blocks?.[hit.blockIdx];
  const node = reader.blockNodes[hit.blockIdx];
  if (!block || !node) return null;
  const from = reader.backend === "wasm" ? scalarToUnit(block.text, hit.charStart) : hit.charStart;
  const to = Math.max(from, reader.backend === "wasm" ? scalarToUnit(block.text, hit.charEnd) : hit.charEnd);
  return rangeBetween(node, from, to);
}

function updateSearchCount(reader) {
  const total = reader.search.hits.length;
  if (reader.searchRefs?.count) {
    reader.searchRefs.count.textContent = `${total === 0 ? 0 : reader.search.index + 1}/${total}`;
  }
}

function jumpToHit(reader, hit) {
  if (!hit) return;
  if (reader.mode === "paginated") {
    const resolved = reader.session.resolve(hit.blockIdx, hit.byteStart, hit.pct ?? 0);
    const contentY = reader.contentYForAnchor(resolved.blockIdx, resolved.charOffset);
    const page = reader.session.pageAt(contentY);
    reader.goToPage(page, { save: false });
    return;
  }
  const range = rangeForHit(reader, hit);
  if (!range) return;
  const top = range.getBoundingClientRect().top + window.scrollY - reader.readingOffset();
  window.scrollTo({ top: Math.max(0, Math.round(top)), left: 0, behavior: "instant" });
}

function applyReaderHighlights(reader) {
  const registry = globalThis.CSS?.highlights;
  if (!registry || typeof globalThis.Highlight !== "function") return;
  const ranges = reader.search.hits.map((hit) => rangeForHit(reader, hit)).filter(Boolean);
  const current = reader.search.index >= 0 ? rangeForHit(reader, reader.search.hits[reader.search.index]) : null;
  applySearchHighlights(registry, ranges, current);
}
