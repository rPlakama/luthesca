/**
 * Luthesca — reflowable reader DOM measurement (`reader_novel`, §A.1.7).
 *
 * Two measurements that must agree with the WASM page engine:
 *
 *  - `measureReadingBand()` — the *visible* reading height available to the
 *    paginated page window: viewport minus the sticky appbar, the fixed compact
 *    bottom navigation, the floating HUD and (implicitly) safe-area padding.
 *    Hard-coded `100dvh - 176px` constants are deliberately avoided: the shell
 *    chrome is measured live and re-measured on every layout invalidation.
 *  - `measurePageGeometry()` — content-space line boxes (`Range.getClientRects()`
 *    per top-level block, grouped by `y`) plus atomic boxes for replaced
 *    content, handed to `NovelEngine.setPageGeometry()` so page boundaries snap
 *    to lines instead of arbitrary `k * viewport` slices.
 *
 * No DOM writes here (only reads + Range rects); the caller owns transforms and
 * reflow timing.
 */

/** Blocks whose whole box is atomic for pagination (never split if it fits). */
const ATOMIC_TAGS = new Set([
  "table", "pre", "figure", "hr", "video", "iframe", "svg", "img", "object", "embed",
]);

/** Replaced descendants that make an otherwise textless block atomic. */
const REPLACED_SELECTOR = "img, svg, video, iframe, table, pre, figure, hr, object, embed";

/** Lines that are closer than this are the same rendered line box. */
const LINE_TOP_TOLERANCE = 1.25;

/**
 * Measures the visible reading band for paginated mode.
 *
 * Returns viewport-relative numbers: the sticky appbar bottom, the floating HUD
 * top, the fixed compact navigation top and the resulting page height. When the
 * reader is not inside the app shell (standalone harness) the shell elements are
 * simply absent and the viewport minus the HUD is used.
 */
export function measureReadingBand({ shell, viewportHeight = null } = {}) {
  const doc = shell?.ownerDocument ?? (typeof document !== "undefined" ? document : null);
  const win = doc?.defaultView ?? null;
  const fallbackViewport = Number(win?.innerHeight) || 0;
  const visual = Number(win?.visualViewport?.height) || 0;
  const viewport = Math.max(240, Math.round(Number(viewportHeight) || visual || fallbackViewport || 900));

  const appbar = doc?.querySelector?.(".app-shell__appbar") ?? null;
  const appbarBottom = appbar ? clampRound(appbar.getBoundingClientRect().bottom, 0, viewport) : 0;

  let navTop = viewport;
  const nav = doc?.querySelector?.(".app-shell__bottom-nav") ?? null;
  if (nav) {
    const rect = nav.getBoundingClientRect();
    const position = win?.getComputedStyle ? win.getComputedStyle(nav).position : "static";
    const overlays = position === "fixed" || position === "sticky";
    if (overlays && rect.height > 0 && rect.top >= appbarBottom) navTop = clampRound(rect.top, appbarBottom, viewport);
  }

  const hud = shell?.querySelector?.(".novel-hud") ?? null;
  let hudTop = null;
  if (hud) {
    const rect = hud.getBoundingClientRect();
    const position = win?.getComputedStyle ? win.getComputedStyle(hud).position : "static";
    if (rect.height > 0 && position === "fixed") hudTop = clampRound(rect.top, appbarBottom, navTop);
  }
  if (hudTop === null) hudTop = Math.max(appbarBottom + 240, navTop - 72);

  const pageHeight = Math.max(240, Math.round(hudTop - appbarBottom));
  return {
    viewportHeight: viewport,
    appbarBottom,
    hudTop,
    navTop,
    pageHeight,
    /** Document scroll position that aligns the page window under the appbar. */
    stageTopTarget: appbarBottom,
  };
}

/**
 * Measures line/atomic geometry in content space for the current reflow.
 *
 * Content space is the prose border-box top (`getBoundingClientRect()` with the
 * page transform neutralized by the caller), matching the WASM engine's
 * `offsetTop`/`translate3d` origin. Returns flat stride-3 arrays
 * `[top, bottom, blockIdx, …]` plus the measured content height.
 */
export function measurePageGeometry({ prose, blockNodes, blocks = [] } = {}) {
  const empty = { lines: new Float64Array(0), atomics: new Float64Array(0), contentHeight: 0, lineCount: 0 };
  if (!prose || !Array.isArray(blockNodes) || blockNodes.length === 0) return empty;
  const doc = prose.ownerDocument;
  if (!doc) return empty;
  const range = doc.createRange();
  const proseRect = prose.getBoundingClientRect();
  const originTop = proseRect.top;
  const lines = [];
  const atomics = [];
  let contentHeight = 0;

  for (let index = 0; index < blockNodes.length; index += 1) {
    const node = blockNodes[index];
    if (!node || typeof node.getBoundingClientRect !== "function") continue;
    const block = blocks[index] ?? null;
    const tag = String(block?.tag ?? node.tagName ?? "").toLowerCase();
    const text = String(block?.text ?? node.textContent ?? "").trim();
    const replaced = typeof node.querySelector === "function" ? node.querySelector(REPLACED_SELECTOR) : null;
    const atomic = ATOMIC_TAGS.has(tag) || (replaced !== null && text === "");
    if (atomic) {
      const rect = node.getBoundingClientRect();
      const top = rect.top - originTop;
      const bottom = rect.bottom - originTop;
      if (bottom > top + 0.01) {
        atomics.push(top, bottom, index);
        contentHeight = Math.max(contentHeight, bottom);
      }
      continue;
    }
    const measured = measureBlockLines({ doc, range, node, originTop, blockIndex: index });
    if (measured.length === 0) {
      const rect = node.getBoundingClientRect();
      const top = rect.top - originTop;
      const bottom = rect.bottom - originTop;
      if (bottom > top + 0.01) {
        atomics.push(top, bottom, index);
        contentHeight = Math.max(contentHeight, bottom);
      }
      continue;
    }
    for (const line of measured) {
      lines.push(line.top, line.bottom, index);
      contentHeight = Math.max(contentHeight, line.bottom);
    }
  }

  return {
    lines: new Float64Array(lines),
    atomics: new Float64Array(atomics),
    contentHeight,
    lineCount: lines.length / 3,
  };
}

/** Returns the grouped rendered line boxes of one block, in content space. */
function measureBlockLines({ doc, range, node, originTop, blockIndex }) {
  const groups = [];
  let rects = null;
  try {
    range.selectNodeContents(node);
    rects = range.getClientRects();
  } catch {
    return [];
  }
  for (const rect of rects ?? []) {
    if (!(rect.width > 0) || !(rect.height > 0) || rect.height > 400) continue;
    const top = rect.top - originTop;
    const bottom = rect.bottom - originTop;
    if (!Number.isFinite(top) || !Number.isFinite(bottom) || bottom <= top) continue;
    const group = groups.find((entry) => Math.abs(entry.top - top) <= LINE_TOP_TOLERANCE);
    if (group) {
      group.top = Math.min(group.top, top);
      group.bottom = Math.max(group.bottom, bottom);
    } else {
      groups.push({ top, bottom });
    }
  }
  groups.sort((left, right) => left.top - right.top);
  // Keep the line grid monotonic even when a floating inline rect overlaps.
  for (let index = 0; index < groups.length; index += 1) {
    const previous = groups[index - 1];
    if (previous && groups[index].top < previous.bottom - 0.5) groups[index].top = previous.bottom;
    if (groups[index].bottom <= groups[index].top) groups[index].bottom = groups[index].top + 0.5;
  }
  return groups.map((group) => ({ top: group.top, bottom: group.bottom, blockIndex }));
}

/** Rounds and clamps a viewport coordinate. */
function clampRound(value, min, max) {
  const number = Number(value);
  if (!Number.isFinite(number)) return min;
  return Math.min(max, Math.max(min, Math.round(number)));
}
