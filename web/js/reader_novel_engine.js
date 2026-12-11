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
const LEAF_BLOCK_TAGS = new Set([
  "address", "blockquote", "dl", "figcaption", "figure", "h1", "h2", "h3", "h4", "h5", "h6",
  "ol", "p", "pre", "summary", "table", "ul",
]);
const CONTAINER_TAGS = new Set([
  "article", "aside", "details", "div", "fieldset", "footer", "form", "header", "hgroup",
  "main", "nav", "section",
]);
const VOID_TAGS = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);
const BLOCK_RE = /<\/?([a-z][a-z0-9]*)\b[^>]*>?/gi;
const isAnyBlockTag = (name) => LEAF_BLOCK_TAGS.has(name) || CONTAINER_TAGS.has(name);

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

/* Server-parity leaf-block scanner (same algorithm as the Rust tokenizer) used
 * only when the WASM package is unavailable; block text is filled from the DOM
 * (wrapper.textContent) after render, in `syncFallbackText()`. */
function jsTokenize(chapterIdx, html) {
  const raw = [];
  const containers = [];
  let leafDepth = 0;
  let openLeaf = null;
  BLOCK_RE.lastIndex = 0;
  let match;
  while ((match = BLOCK_RE.exec(html)) !== null) {
    const name = match[1].toLowerCase();
    const closing = match[0].startsWith("</");
    const selfClosing = /\/\s*>$/.test(match[0]);
    if (leafDepth > 0) {
      if (closing) {
        if (isAnyBlockTag(name)) {
          leafDepth -= 1;
          if (leafDepth === 0 && openLeaf) {
            openLeaf.end = BLOCK_RE.lastIndex;
            raw.push(openLeaf);
            openLeaf = null;
          }
        }
      } else if (!selfClosing && !VOID_TAGS.has(name) && isAnyBlockTag(name)) {
        leafDepth += 1;
      }
    } else if (closing) {
      if (CONTAINER_TAGS.has(name) && containers.length > 0) {
        const container = containers.pop();
        if (!container.hasChildBlock) {
          for (const parent of containers) parent.hasChildBlock = true;
          raw.push({ start: container.start, end: BLOCK_RE.lastIndex, tag: "div" });
        }
      }
    } else if (LEAF_BLOCK_TAGS.has(name)) {
      for (const parent of containers) parent.hasChildBlock = true;
      if (selfClosing || VOID_TAGS.has(name)) {
        raw.push({ start: match.index, end: BLOCK_RE.lastIndex, tag: name });
      } else {
        openLeaf = { start: match.index, end: html.length, tag: name };
        leafDepth = 1;
      }
    } else if (CONTAINER_TAGS.has(name) && !selfClosing && !VOID_TAGS.has(name)) {
      containers.push({ start: match.index, hasChildBlock: false });
    }
  }
  if (openLeaf) raw.push(openLeaf);
  while (containers.length > 0) {
    const container = containers.pop();
    if (!container.hasChildBlock) {
      for (const parent of containers) parent.hasChildBlock = true;
      raw.push({ start: container.start, end: html.length, tag: "div" });
    }
  }
  const blocks = raw.map((entry, idx) => ({
    block_idx: idx, html_start: entry.start, html_end: entry.end, char_offset: entry.start,
    text: "", text_bytes: 0, chars: 0, pct: 0, tag: entry.tag,
  }));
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
    return true;
  }

  blockTop(index) { return this.geometry[index]?.top ?? 0; }
  blockHeight(index) { return this.geometry[index]?.height ?? 0; }
  pageTop(page) {
    return clamp(page, 0, this.pageCount - 1) * this.metrics.viewportHeight;
  }

  pageEnd(page) {
    const top = this.pageTop(page);
    return Math.min(top + this.metrics.viewportHeight, Math.max(this.contentHeight, top));
  }

  pageAt(y) {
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

/** Intra-block UTF-16 index → UTF-8 byte offset inside the block text. */
export function utf16UnitToUtf8Byte(text, unitOffset) {
  if (!(unitOffset > 0) || !text) return 0;
  let bytes = 0;
  let units = 0;
  for (const char of text) {
    if (units >= unitOffset) break;
    bytes += utf8Length(char.codePointAt(0));
    units += char.length;
  }
  return bytes;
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
