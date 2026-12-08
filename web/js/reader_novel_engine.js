/**
 * Luthesca — reflowable novel engine adapters (T5.3, §A.1.7).
 *
 * Compute-only companion to `reader_novel.js`: loads the WASM `NovelEngine`
 * (deterministic tokenizer + anchor resolver + pagination + search) and keeps a
 * compact DOM fallback with the **same contract** so the reader still works if
 * the WebAssembly package is unavailable (older server build, smoke tests).
 * It also owns the UTF-8 byte ↔ DOM UTF-16 mapping and Range construction used
 * to highlight search hits and restore exact content anchors.
 *
 * No bundler, no framework, no DOM writes here.
 */

import { clamp, nextFrame } from "./reader_novel_config.js";

const WASM_URL = "/wasm/luthesca_wasm.js";
const BLOCK_TAGS = new Set([
  "address", "article", "aside", "blockquote", "details", "div", "dl", "fieldset", "figcaption",
  "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "main", "nav",
  "ol", "p", "pre", "section", "summary", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
]);
const VOID_TAGS = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);
const BLOCK_RE = /<\/?([a-z][a-z0-9]*)\b[^>]*>?/gi;

/** Loads the deployed WASM package, or returns the JS fallback adapter. */
export async function loadNovelEngine(options = {}) {
  if (options.engine && typeof options.engine.then === "function") return await options.engine;
  if (options.engine) return options.engine;
  try {
    const module = await import(options.wasmUrl ?? WASM_URL);
    if (typeof module.default === "function") await module.default();
    if (typeof module.NovelEngine === "function" && typeof module.tokenizeNovelChapter === "function") {
      return { backend: "wasm", module };
    }
  } catch (error) {
    console.info("[novel] WASM engine unavailable, using DOM fallback:", error?.message ?? error);
  }
  return { backend: "js", module: null };
}

/** Creates the per-chapter session (`NovelEngine` shape) for an adapter. */
export function createSession(engine) {
  return engine.backend === "wasm" ? new engine.module.NovelEngine() : new FallbackSession();
}

/** Tokenizes a sanitized chapter into the uniform plain block model. */
export function tokenizeChapter(engine, chapterIdx, html) {
  if (engine.backend === "wasm") return normalizeWasmChapter(engine.module.tokenizeNovelChapter(chapterIdx, html));
  return jsTokenize(chapterIdx, html);
}

/** Copies the wasm class getters into a plain, uniform chapter model. */
function normalizeWasmChapter(tokenized) {
  try {
    const blocks = [];
    for (let index = 0; index < tokenized.blockCount; index += 1) {
      const htmlStart = tokenized.blockHtmlStart(index);
      blocks.push({
        block_idx: index,
        html_start: htmlStart,
        html_end: tokenized.blockHtmlEnd(index),
        char_offset: htmlStart, // server BlockRef parity (byte offset of opening tag)
        text: tokenized.blockText(index),
        text_bytes: tokenized.blockTextBytes(index),
        chars: tokenized.blockChars(index),
        pct: tokenized.blockPct(index),
        tag: tokenized.blockTag(index),
      });
    }
    return { chapter_idx: tokenized.chapterIdx, html_len: tokenized.htmlLength, total_chars: tokenized.totalChars, blocks };
  } finally {
    if (typeof tokenized?.free === "function") tokenized.free();
  }
}

/* Server-parity span scanner (same algorithm as the Rust tokenizer) used only
 * when the WASM package is unavailable; block text is filled from the DOM
 * (wrapper.textContent) after render, in `syncFallbackText()`. */
function jsTokenize(chapterIdx, html) {
  const stack = [];
  const blocks = [];
  let depth = 0;
  BLOCK_RE.lastIndex = 0;
  let match;
  while ((match = BLOCK_RE.exec(html)) !== null) {
    const name = match[1].toLowerCase();
    const closing = match[0].startsWith("</");
    const selfClosing = /\/\s*>$/.test(match[0]);
    if (closing) {
      if (depth > 0 && BLOCK_TAGS.has(name)) {
        depth -= 1;
        if (depth === 0 && stack.length > 0) stack.pop().end = BLOCK_RE.lastIndex;
      }
    } else if (BLOCK_TAGS.has(name)) {
      if (depth === 0) stack.push({ start: match.index, end: html.length, tag: name });
      if (selfClosing) { if (stack.length > 0) stack.pop().end = BLOCK_RE.lastIndex; }
      else if (!VOID_TAGS.has(name)) depth += 1;
    }
  }
  for (const raw of stack) {
    blocks.push({ block_idx: blocks.length, html_start: raw.start, html_end: raw.end, char_offset: raw.start, text: "", text_bytes: 0, chars: 0, pct: 0, tag: raw.tag });
  }
  if (blocks.length === 0 && html.trim() !== "") {
    blocks.push({ block_idx: 0, html_start: 0, html_end: html.length, char_offset: 0, text: "", text_bytes: 0, chars: 0, pct: 0, tag: "p" });
  }
  return { chapter_idx: chapterIdx, html_len: html.length, total_chars: 0, blocks };
}

/** Mirrors `NovelEngine` in plain JS (used only when WASM is unavailable). */
class FallbackSession {
  constructor() {
    this.metrics = { viewportHeight: 900, viewportWidth: 720, fontSize: 18, lineHeight: 1.6, measure: 68, columns: 1 };
    this.blocks = [];
    this.geometry = [];
    this.contentHeight = 0;
    this.pageCount = 1;
    this.measured = false;
    this.pageMap = null;
  }

  setMetrics(viewportHeight, viewportWidth, fontSize, lineHeight, measure, columns) {
    this.metrics = {
      viewportHeight: clamp(viewportHeight, 120, 8192),
      viewportWidth: clamp(viewportWidth, 160, 8192),
      fontSize: clamp(fontSize, 8, 96),
      lineHeight: clamp(lineHeight, 1, 3),
      measure: clamp(measure, 20, 200),
      columns: clamp(columns, 1, 3),
    };
    this.estimate();
  }

  loadChapter(chapterIdx, html) {
    this.blocks = jsTokenize(chapterIdx, html).blocks;
    this.measured = false;
    this.estimate();
  }

  setBlocks(blocks) {
    this.blocks = Array.isArray(blocks) ? blocks : [];
    this.measured = false;
    this.estimate();
  }

  estimate() {
    const { fontSize, lineHeight, measure, columns } = this.metrics;
    const line = fontSize * lineHeight;
    const charsPerLine = Math.max(8, (measure * 1.05) / columns);
    let top = 0;
    this.geometry = this.blocks.map((block) => {
      const lines = Math.max(1, Math.ceil((block.chars || 1) / charsPerLine));
      const height = lines * line * (/^h[1-6]$/.test(block.tag) ? 1.2 : 1) + fontSize * 0.55;
      const entry = { top, height };
      top += height;
      return entry;
    });
    this.contentHeight = top;
    this.pageCount = Math.max(1, Math.ceil(top / this.metrics.viewportHeight));
    this.pageMap = null;
  }

  setMeasuredGeometry(flat) {
    if (!flat || flat.length !== this.blocks.length * 2) return false;
    this.geometry = [];
    for (let index = 0; index < flat.length; index += 2) {
      this.geometry.push({ top: Math.max(0, flat[index]), height: Math.max(0, flat[index + 1]) });
    }
    this.contentHeight = this.geometry.reduce((height, entry) => Math.max(height, entry.top + entry.height), 0);
    this.pageCount = Math.max(1, Math.ceil(this.contentHeight / this.metrics.viewportHeight));
    this.measured = true;
    this.pageMap = null;
    return true;
  }

  /** Installs measured line/atomic geometry and builds the line-snapped map. */
  setPageGeometry(lines, atomics, contentHeight) {
    const decode = (flat) => {
      if (!flat || flat.length % 3 !== 0) return null;
      const boxes = [];
      for (let index = 0; index < flat.length; index += 3) {
        const top = Number(flat[index]);
        const bottom = Number(flat[index + 1]);
        if (!Number.isFinite(top) || !Number.isFinite(bottom) || bottom <= top) continue;
        boxes.push({ top: Math.max(0, top), bottom: Math.max(0, bottom), block: Number(flat[index + 2]) || 0 });
      }
      return boxes;
    };
    const decodedLines = decode(lines);
    const decodedAtomics = decode(atomics);
    if (!decodedLines || !decodedAtomics) return false;
    this.pageMap = buildFallbackPageMap(decodedLines, decodedAtomics, contentHeight, this.metrics.viewportHeight);
    this.pageCount = this.pageMap.pages.length;
    return true;
  }

  get pageMapped() { return this.pageMap !== null; }

  blockTop(index) { return this.geometry[index]?.top ?? 0; }
  blockHeight(index) { return this.geometry[index]?.height ?? 0; }
  pageTop(page) {
    if (this.pageMap) return this.pageMap.pages[clamp(page, 0, this.pageMap.pages.length - 1)]?.start ?? 0;
    return clamp(page, 0, this.pageCount - 1) * this.metrics.viewportHeight;
  }

  pageEnd(page) {
    if (this.pageMap) return this.pageMap.pages[clamp(page, 0, this.pageMap.pages.length - 1)]?.end ?? 0;
    const top = this.pageTop(page);
    return Math.min(top + this.metrics.viewportHeight, Math.max(this.contentHeight, top));
  }

  pageAt(y) {
    if (this.pageMap) return fallbackPageAt(this.pageMap, y);
    return clamp(Math.floor(Math.max(0, y) / this.metrics.viewportHeight), 0, this.pageCount - 1);
  }

  positionAt(contentY) {
    const y = Math.max(0, Number.isFinite(contentY) ? contentY : 0);
    let chosen = 0;
    for (let index = 0; index < this.geometry.length; index += 1) {
      chosen = index;
      if (y < this.geometry[index].top + this.geometry[index].height) break;
    }
    const entry = this.geometry[chosen] ?? { top: 0, height: 0 };
    const within = entry.height > 0 ? clamp((y - entry.top) / entry.height, 0, 1) : 0;
    const block = this.blocks[chosen];
    const anchor = block ? this.anchorAt(chosen, Math.round((block.text_bytes || 0) * within)) : { blockIdx: 0, charOffset: 0, pct: 0 };
    return { ...anchor, withinBlock: within, contentY: y, pageIdx: this.pageAt(y) };
  }

  anchorAt(blockIdx, charOffset) {
    const block = this.blocks[blockIdx];
    if (!block) return null;
    const offset = Math.min(charOffset, block.text_bytes || 0);
    const within = block.text_bytes > 0 ? offset / block.text_bytes : 0;
    const end = this.blocks[blockIdx + 1]?.pct ?? 1;
    return { blockIdx, charOffset: offset, pct: block.pct + within * (end - block.pct) };
  }

  anchorAtFraction(blockIdx, fraction) {
    const block = this.blocks[blockIdx];
    return block ? this.anchorAt(blockIdx, Math.round((block.text_bytes || 0) * clamp(fraction, 0, 1))) : null;
  }

  nearestBlock(pct) {
    let index = this.blocks.findIndex((candidate) => candidate.pct > pct) - 1;
    if (index < 0) index = Math.max(0, this.blocks.length - 1);
    return index;
  }

  resolve(blockIdx, charOffset, pct) {
    let index = blockIdx;
    let offset = Math.max(0, charOffset);
    let reason = "aligned";
    const block = this.blocks[index];
    const end = this.blocks[index + 1]?.pct ?? 1;
    if (!block || pct < block.pct - 0.02 || pct > end + 0.02) {
      index = this.nearestBlock(pct);
      offset = 0;
      reason = block ? "content-changed" : "block-missing";
    }
    const target = this.blocks[index];
    const targetEnd = this.blocks[index + 1]?.pct ?? 1;
    const within = target && target.text_bytes > 0 ? clamp(offset / target.text_bytes, 0, 1) : 0;
    const contentY = (this.geometry[index]?.top ?? 0) + within * (this.geometry[index]?.height ?? 0);
    return {
      blockIdx: index, charOffset: offset, withinBlock: within,
      pct: (target?.pct ?? 0) + within * (targetEnd - (target?.pct ?? 0)),
      contentY: Math.min(contentY, Math.max(0, this.contentHeight - this.metrics.viewportHeight)),
      pageIdx: this.pageAt(contentY), pageCount: this.pageCount,
      exact: reason === "aligned", clamped: reason !== "aligned", reason,
    };
  }

  pageAnchor(page) { return this.positionAt(this.pageTop(page)); }

  search(query, limit = 500) {
    const needle = String(query).trim().toLowerCase();
    if (!needle) return [];
    const encoder = new TextEncoder();
    const hits = [];
    for (const block of this.blocks) {
      const text = block.text.toLowerCase();
      let from = 0;
      while (hits.length < limit) {
        const found = text.indexOf(needle, from);
        if (found < 0) break;
        const end = found + needle.length;
        hits.push({
          blockIdx: block.block_idx, charStart: found, charEnd: end,
          byteStart: encoder.encode(block.text.slice(0, found)).length,
          byteEnd: encoder.encode(block.text.slice(0, end)).length,
          pct: block.pct,
        });
        from = end;
      }
    }
    return hits;
  }
}

/* --------------- line-boundary fallback page map (WASM parity) ------------ */

/** JS mirror of `novel::page_map` (used only when WASM is unavailable). */
function buildFallbackPageMap(lines, atomics, contentHeight, pageHeight) {
  const viewport = clamp(Number(pageHeight) || 900, 120, 8192);
  const sortedLines = [...lines].sort((left, right) => left.top - right.top || left.bottom - right.bottom);
  const sortedAtomics = [...atomics].sort((left, right) => left.top - right.top || left.bottom - right.bottom);
  const measured = [...sortedLines, ...sortedAtomics].reduce((height, entry) => Math.max(height, entry.bottom), 0);
  const content = Math.max(0, Number(contentHeight) || 0, measured);
  if (content <= 0) return { pages: [{ idx: 0, start: 0, end: 0 }], pageHeight: viewport, contentHeight: 0, clipped: false };
  const pages = [];
  const EPS = 0.5;
  let cursor = 0;
  let clipped = false;
  while (cursor < content - EPS && pages.length < 100_000) {
    const limit = cursor + viewport;
    let end = cursor;
    for (const line of sortedLines) {
      if (line.bottom <= cursor + EPS) continue;
      if (line.top >= limit - EPS && line.bottom > limit + EPS) break;
      if (line.bottom <= limit + EPS) end = Math.max(end, line.bottom);
      else break;
    }
    for (const atomic of sortedAtomics) {
      if (atomic.bottom <= cursor + EPS || atomic.top >= limit - EPS) continue;
      if (atomic.bottom <= limit + EPS) end = Math.max(end, atomic.bottom);
    }
    if (end <= cursor + EPS) {
      const candidates = [...sortedLines, ...sortedAtomics].filter((entry) => entry.bottom > cursor + EPS);
      candidates.sort((left, right) => left.top - right.top);
      const next = candidates[0];
      if (!next) end = content;
      else if (next.top > limit) end = Math.min(limit, content);
      else {
        if (next.bottom - next.top > limit - cursor + EPS) clipped = true;
        end = Math.min(next.bottom, content);
      }
    }
    end = Math.min(content, Math.max(end, cursor + 0.5));
    pages.push({ idx: pages.length, start: cursor, end });
    cursor = end;
  }
  if (pages.length === 0) pages.push({ idx: 0, start: 0, end: content });
  return { pages, pageHeight: viewport, contentHeight: content, clipped };
}

function fallbackPageAt(map, contentY) {
  const y = Math.max(0, Number(contentY) || 0);
  let page = 0;
  for (let index = 0; index < map.pages.length; index += 1) {
    if (map.pages[index].start <= y + 0.01) page = index;
    else break;
  }
  return clamp(page, 0, map.pages.length - 1);
}

/* ---------------------- UTF-8 byte ↔ DOM UTF-16 mapping ------------------- */
function utf8Length(codePoint) {
  if (codePoint < 0x80) return 1;
  if (codePoint < 0x800) return 2;
  if (codePoint < 0x10000) return 3;
  return 4;
}

/** Maps sorted UTF-8 byte offsets into the chapter HTML to UTF-16 indices. */
export function byteOffsetsToUnits(html, offsets) {
  const sorted = [...new Set(offsets)].sort((left, right) => left - right);
  const units = new Map();
  let byte = 0;
  let unit = 0;
  let index = 0;
  while (index < sorted.length) {
    const target = sorted[index];
    if (target <= byte || unit >= html.length) { units.set(target, unit); index += 1; continue; }
    const codePoint = html.codePointAt(unit);
    byte += utf8Length(codePoint);
    unit += codePoint > 0xffff ? 2 : 1;
  }
  return units;
}

/** Intra-block UTF-8 byte offset → UTF-16 index inside the block text. */
export function utf8ByteToUnit(text, byteOffset) {
  if (!(byteOffset > 0)) return 0;
  let bytes = 0;
  let units = 0;
  for (const char of text) {
    if (bytes >= byteOffset) break;
    bytes += utf8Length(char.codePointAt(0));
    units += char.length;
  }
  return units;
}

/** Unicode scalar index (WASM search hits) → UTF-16 index. */
export function scalarToUnit(text, scalarIndex) {
  if (!(scalarIndex > 0)) return 0;
  let scalar = 0;
  let units = 0;
  for (const char of text) {
    if (scalar >= scalarIndex) break;
    scalar += 1;
    units += char.length;
  }
  return units;
}

/** DOM Range between two UTF-16 indices inside a block wrapper. */
export function rangeBetween(node, fromUnit, toUnit) {
  const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  let consumed = 0;
  let started = false;
  let cursor = walker.nextNode();
  while (cursor) {
    const length = cursor.data.length;
    if (!started && fromUnit <= consumed + length) {
      range.setStart(cursor, Math.max(0, fromUnit - consumed));
      started = true;
    }
    if (started && toUnit <= consumed + length) {
      range.setEnd(cursor, Math.max(0, toUnit - consumed));
      return range;
    }
    consumed += length;
    cursor = walker.nextNode();
  }
  if (started) range.setEnd(node, node.childNodes.length);
  else { range.selectNodeContents(node); range.collapse(false); }
  return range;
}

export default loadNovelEngine;
