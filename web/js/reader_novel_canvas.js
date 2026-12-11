/**
 * Luthesca — WebAssembly Canvas2D page renderer glue (`reader_novel`).
 *
 * Bridges the reader's Reading Preset CSS tokens and `<canvas>` surface to
 * `NovelEngine.layoutCanvasPages()` and `NovelEngine.renderCanvasPage()` in
 * `luthesca-wasm` so every paginated page is laid out and painted directly
 * in client WebAssembly (< 1 ms per page turn, zero DOM reflow).
 */

import { clamp } from "./reader_novel_config.js";
import { measureColumnLayout } from "./reader_novel_measure.js";

const WIDE_SPREAD_MIN_WIDTH = 760;

/** Reads resolved Reading Preset colors + font stacks from the reader shell. */
export function readCanvasPalette(shell) {
  const style = shell ? getComputedStyle(shell) : null;
  const get = (prop, fallback) => {
    const val = style?.getPropertyValue(prop)?.trim();
    return val || fallback;
  };
  return {
    bg: get("--reading-bg", "#faf8f5"),
    fg: get("--reading-fg", "#2a241d"),
    muted: get("--reading-muted", "#6a5f52"),
    accent: get("--reading-accent", "#7d5260"),
    border: get("--reading-border", "#e0dbd2"),
    fontFamily: get("--reading-font-family", "Georgia, serif"),
    monoFamily: get("--md-sys-typescale-font-family-mono", "ui-monospace, monospace"),
  };
}

/**
 * Sizes the DPR-aware `<canvas>` to `.novel-page-clip` and runs WASM page
 * layout for the active chapter. Returns `{ width, height, dpr, pageCount, palette }`.
 */
export function layoutWasmCanvas({ session, canvas, ctx, clip, shell, typography }) {
  if (!session || !canvas || !ctx || !clip || typeof session.layoutCanvasPages !== "function") {
    return null;
  }
  const width = Math.max(160, Math.floor(clip.clientWidth || 640));
  const height = Math.max(160, Math.floor(clip.clientHeight || 640));
  const dpr = Math.min(4, Math.max(1, Number(window.devicePixelRatio) || 1));
  const pixelW = Math.round(width * dpr);
  const pixelH = Math.round(height * dpr);
  if (canvas.width !== pixelW) canvas.width = pixelW;
  if (canvas.height !== pixelH) canvas.height = pixelH;

  const palette = readCanvasPalette(shell);
  const columns = typography.spread === 2 && width >= WIDE_SPREAD_MIN_WIDTH ? 2 : 1;
  const colGap = width < 520 ? 28 : 48;
  const pageCount = session.layoutCanvasPages(
    ctx,
    width,
    height,
    typography.font_size,
    typography.line_height,
    colGap,
    columns,
    palette.fontFamily,
    palette.monoFamily,
  );
  return { width, height, dpr, columns, colGap, pageCount: Math.max(1, pageCount), palette };
}

/** Paints `pageIdx` directly from WASM onto the `<canvas>` (< 0.5 ms). */
export function paintWasmCanvasPage({ session, ctx, pageIdx, layout, palette, highlight = null }) {
  if (!session || !ctx || !layout || typeof session.renderCanvasPage !== "function") return false;
  const colors = palette ?? layout.palette;
  const hlBlock = highlight ? Number(highlight.blockIdx) : -1;
  const hlStart = highlight ? Number(highlight.byteStart) || 0 : 0;
  const hlEnd = highlight ? Number(highlight.byteEnd) || 0 : 0;
  return Boolean(session.renderCanvasPage(
    ctx,
    pageIdx,
    layout.dpr,
    colors.bg,
    colors.fg,
    colors.muted,
    colors.accent,
    colors.border,
    hlBlock,
    hlStart,
    hlEnd,
  ));
}

/** Runs paginated WASM canvas layout (or CSS fallback) / continuous block measure. */
export function measureReaderSurface(reader) {
  if (reader.mode === "paginated") {
    const wasmLayout = layoutWasmCanvas({
      session: reader.session, canvas: reader.canvas, ctx: reader.canvasCtx,
      clip: reader.clip, shell: reader.shell, typography: reader.typography,
    });
    if (wasmLayout) {
      reader.canvasActive = true;
      reader.canvasLayout = wasmLayout;
      reader.columnLayout = null;
      reader.shell.classList.add("novel-reader--canvas");
      reader.pageCount = wasmLayout.pageCount;
      reader.pageIdx = clamp(reader.pageIdx, 0, Math.max(0, reader.pageCount - 1));
      reader.measured = true;
      reader.repaintCanvasPage();
      return;
    }
    reader.canvasActive = false;
    reader.canvasLayout = null;
    reader.shell.classList.remove("novel-reader--canvas");
    reader.columnLayout = measureColumnLayout({ clip: reader.clip, prose: reader.prose, spread: reader.typography.spread });
    reader.pageCount = reader.columnLayout.pageCount;
    reader.pageIdx = clamp(reader.pageIdx, 0, Math.max(0, reader.pageCount - 1));
    reader.measured = true;
    return;
  }
  reader.canvasActive = false;
  reader.canvasLayout = null;
  reader.shell.classList.remove("novel-reader--canvas");
  reader.columnLayout = null;
  reader.prose.style.removeProperty("--novel-col-width");
  reader.prose.style.removeProperty("--novel-col-gap");
  reader.prose.style.transform = "";
  const flat = new Float64Array(reader.chapter.blocks.length * 2);
  for (let index = 0; index < reader.chapter.blocks.length; index += 1) {
    const node = reader.blockNodes[index];
    flat[index * 2] = node ? node.offsetTop : 0;
    flat[index * 2 + 1] = node ? node.offsetHeight : 0;
  }
  reader.measured = Boolean(reader.session.setMeasuredGeometry(flat));
  reader.pageCount = 1;
  reader.pageIdx = 0;
}
