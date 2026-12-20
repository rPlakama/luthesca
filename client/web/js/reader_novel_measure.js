/**
 * Luthesca — CSS Multi-Column geometry & DOM Range visibility anchoring.
 *
 * Replaces the legacy `Range.getClientRects()` vertical line-slicing engine:
 *  - `measureColumnLayout()` configures exact integer CSS column width/gap on
 *    `.novel-prose` and derives `pageStride` and `pageCount` directly from the
 *    browser's own multi-column layout (`prose.scrollWidth`).
 *  - `sampleVisibleAnchor()` inspects the live DOM to find the exact first
 *    visible `(blockIdx, charOffset)` in either Paginated (horizontal columns)
 *    or Continuous (internal vertical scroll pane) mode, using binary search
 *    over `Range` rects instead of linear block-height interpolation.
 *  - `locateAnchorPosition()` resolves a saved `(blockIdx, charOffset)` back
 *    to its exact page index (transform-invariant horizontal offset) or
 *    internal scrollTop.
 *  - `waitForImages()` waits for chapter images to settle (bounded timeout)
 *    before finalizing layout and unlocking progress saves.
 */

import { clamp } from "./reader_novel_config.js";
import { rangeBetween, utf16UnitToUtf8Byte, utf8ByteToUnit } from "./reader_novel_engine.js";

const WIDE_SPREAD_MIN_WIDTH = 760;

/** Reading-line offset from the top of the continuous scroll pane (CSS px). */
export function continuousReadingOffset(stage) {
  const height = Number(stage?.clientHeight) || 600;
  return Math.round(Math.min(72, Math.max(12, height * 0.08)));
}

/**
 * Configures CSS Multi-Column properties on `prose` and measures the resulting
 * page count and horizontal stride.
 */
export function measureColumnLayout({ clip, prose, spread = 1 } = {}) {
  if (!clip || !prose) {
    return {
      clipWidth: 600, clipHeight: 600, colWidth: 600, colGap: 48,
      colStride: 648, pageStride: 648, columns: 1, totalColumns: 1, pageCount: 1,
    };
  }
  const clipWidth = Math.max(160, Math.floor(clip.clientWidth || prose.clientWidth || 600));
  const clipHeight = Math.max(160, Math.floor(clip.clientHeight || prose.clientHeight || 600));
  const columns = spread === 2 && clipWidth >= WIDE_SPREAD_MIN_WIDTH ? 2 : 1;
  const colGap = clipWidth < 520 ? 28 : 48;
  const colWidth = columns === 2 ? Math.max(160, Math.floor((clipWidth - colGap) / 2)) : clipWidth;
  const colStride = colWidth + colGap;
  const pageStride = colStride * columns;

  prose.style.setProperty("--novel-col-width", `${colWidth}px`);
  prose.style.setProperty("--novel-col-height", `${clipHeight}px`);
  prose.style.setProperty("--novel-col-gap", `${colGap}px`);
  clip.style.setProperty("--novel-col-gap", `${colGap}px`);

  // Force synchronous layout read after updating column custom properties.
  const scrollWidth = Math.max(colWidth, prose.scrollWidth || colWidth);
  const totalColumns = Math.max(1, Math.round((scrollWidth + colGap) / colStride));
  const pageCount = Math.max(1, Math.ceil(totalColumns / columns));

  return {
    clipWidth, clipHeight, colWidth, colGap,
    colStride, pageStride, columns, totalColumns, pageCount,
  };
}

/**
 * Samples the exact first visible `(blockIdx, charOffset)` in the active
 * reading viewport using DOM `Range` geometry.
 */
export function sampleVisibleAnchor({ mode, stage, clip, blockNodes, blocks } = {}) {
  if (!Array.isArray(blockNodes) || blockNodes.length === 0) return null;
  if (mode === "paginated") {
    return samplePaginatedAnchor({ clip, blockNodes, blocks });
  }
  return sampleContinuousAnchor({ stage, blockNodes, blocks });
}

function samplePaginatedAnchor({ clip, blockNodes, blocks }) {
  if (!clip) return null;
  const clipRect = clip.getBoundingClientRect();
  if (!(clipRect.width > 0) || !(clipRect.height > 0)) return null;
  const leftBound = clipRect.left + 2;
  const rightBound = clipRect.right - 2;
  const topBound = clipRect.top + 2;

  // O(log N) binary search for the first block whose right edge reaches into
  // the visible page clip (blocks flow monotonically left-to-right across columns).
  const count = blockNodes.length;
  let lo = 0;
  let hi = count;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const node = blockNodes[mid];
    const rect = node?.getBoundingClientRect?.();
    if (rect && rect.right > leftBound) hi = mid;
    else lo = mid + 1;
  }

  for (let index = Math.max(0, lo - 1); index < count; index += 1) {
    const node = blockNodes[index];
    if (!node || typeof node.getBoundingClientRect !== "function") continue;
    const rect = node.getBoundingClientRect();
    if (!(rect.width > 0 || rect.height > 0)) continue;
    if (rect.right <= leftBound) continue;
    if (rect.left >= rightBound) {
      return { blockIdx: Math.max(0, index - 1), charOffset: 0 };
    }
    const block = blocks?.[index];
    const text = block?.text ?? node.textContent ?? "";
    if (rect.left >= leftBound - 4 && rect.top >= topBound - 4) {
      return { blockIdx: index, charOffset: 0 };
    }
    if (text.length > 0) {
      const unit = findFirstVisibleUnit(node, text.length, (r) => (
        r.right > leftBound && r.left < rightBound && r.bottom > topBound
      ));
      if (unit !== null) {
        return { blockIdx: index, charOffset: utf16UnitToUtf8Byte(text, unit) };
      }
    }
    return { blockIdx: index, charOffset: 0 };
  }
  return { blockIdx: count - 1, charOffset: 0 };
}

function sampleContinuousAnchor({ stage, blockNodes, blocks }) {
  if (!stage) return null;
  const stageRect = stage.getBoundingClientRect();
  const targetY = stageRect.top + continuousReadingOffset(stage);

  // O(log N) binary search for the first block whose bottom crosses targetY.
  const count = blockNodes.length;
  let lo = 0;
  let hi = count;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const node = blockNodes[mid];
    const rect = node?.getBoundingClientRect?.();
    if (rect && rect.bottom > targetY) hi = mid;
    else lo = mid + 1;
  }

  for (let index = Math.max(0, lo - 1); index < count; index += 1) {
    const node = blockNodes[index];
    if (!node || typeof node.getBoundingClientRect !== "function") continue;
    const rect = node.getBoundingClientRect();
    if (!(rect.width > 0 || rect.height > 0)) continue;
    if (rect.bottom <= targetY) continue;
    if (rect.top >= targetY - 2) {
      return { blockIdx: index, charOffset: 0 };
    }
    const block = blocks?.[index];
    const text = block?.text ?? node.textContent ?? "";
    if (text.length > 0) {
      const unit = findFirstVisibleUnit(node, text.length, (r) => r.bottom > targetY);
      if (unit !== null) {
        return { blockIdx: index, charOffset: utf16UnitToUtf8Byte(text, unit) };
      }
    }
    return { blockIdx: index, charOffset: 0 };
  }
  return { blockIdx: count - 1, charOffset: 0 };
}

/**
 * Binary-searches UTF-16 unit offsets `[0, length)` inside `node` for the
 * smallest offset whose character rect satisfies `isVisible(rect)`.
 */
function findFirstVisibleUnit(node, length, isVisible) {
  let lo = 0;
  let hi = length;
  let found = null;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const rect = charRectAt(node, mid, length);
    if (rect && isVisible(rect)) {
      found = mid;
      hi = mid;
    } else {
      lo = mid + 1;
    }
  }
  return found;
}

function charRectAt(node, unit, length) {
  try {
    const end = Math.min(length, unit + 1);
    const range = rangeBetween(node, unit, end);
    const rects = range.getClientRects();
    for (const rect of rects) {
      if (rect.width > 0 || rect.height > 0) return rect;
    }
    const box = range.getBoundingClientRect();
    return (box.width > 0 || box.height > 0) ? box : null;
  } catch {
    return null;
  }
}

/**
 * Computes the exact page index (paginated) or `scrollTop` (continuous) for a
 * resolved `(blockIdx, charOffset)` anchor. Transform-invariant in both modes.
 */
export function locateAnchorPosition({
  mode, stage, prose, blockNodes, blocks, blockIdx, charOffset, columnLayout,
} = {}) {
  const node = blockNodes?.[blockIdx];
  const block = blocks?.[blockIdx];
  let rect = null;
  if (node) {
    if (block?.text && charOffset > 0) {
      const unit = utf8ByteToUnit(block.text, charOffset);
      rect = charRectAt(node, unit, block.text.length);
    }
    if (!rect) {
      const box = node.getBoundingClientRect();
      if (box && (box.width > 0 || box.height > 0)) rect = box;
    }
  }

  if (mode === "paginated") {
    const proseRect = prose?.getBoundingClientRect();
    const stride = columnLayout?.pageStride || 648;
    const maxPage = Math.max(0, (columnLayout?.pageCount || 1) - 1);
    if (!rect || !proseRect) return { pageIdx: 0 };
    const contentX = Math.max(0, rect.left - proseRect.left);
    const pageIdx = clamp(Math.floor((contentX + 2) / stride), 0, maxPage);
    return { pageIdx };
  }

  if (!stage || !rect) return { scrollTop: 0 };
  const stageRect = stage.getBoundingClientRect();
  const offset = continuousReadingOffset(stage);
  const scrollTop = Math.max(0, Math.round(stage.scrollTop + (rect.top - stageRect.top) - offset));
  return { scrollTop };
}

/**
 * Waits for incomplete `<img>` descendants of `prose` to load or error,
 * bounded by `timeoutMs` so a broken image can never stall layout.
 */
export function waitForImages(prose, timeoutMs = 1200) {
  if (!prose || typeof prose.querySelectorAll !== "function") return Promise.resolve();
  const pending = [...prose.querySelectorAll("img")].filter((img) => !img.complete);
  if (pending.length === 0) return Promise.resolve();
  const allLoaded = Promise.all(pending.map((img) => new Promise((resolve) => {
    const done = () => {
      img.removeEventListener("load", done);
      img.removeEventListener("error", done);
      resolve();
    };
    img.addEventListener("load", done, { once: true });
    img.addEventListener("error", done, { once: true });
  })));
  return Promise.race([allLoaded, new Promise((resolve) => setTimeout(resolve, timeoutMs))]);
}
