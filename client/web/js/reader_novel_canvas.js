/**
 * Luthesca — Unified Native DOM CSS Multi-Column surface measurement (`reader_novel`).
 *
 * Replaces the retired WASM `<canvas>` paginated renderer with native DOM CSS
 * Multi-Column pagination (`measureColumnLayout`) so text selection, kerning,
 * CJK/BiDi, images, tables, footnotes, and highlights work uniformly.
 */

import { clamp } from "./reader_novel_config.js";
import { measureColumnLayout } from "./reader_novel_measure.js";

/** Measures CSS Multi-Column paginated geometry or resets column vars in continuous mode. */
export function measureReaderSurface(reader) {
  reader.canvasActive = false;
  reader.canvasLayout = null;
  reader.shell.classList.remove("novel-reader--canvas");
  if (reader.mode === "paginated") {
    reader.columnLayout = measureColumnLayout({
      clip: reader.clip,
      prose: reader.prose,
      spread: reader.typography.spread,
    });
    reader.pageCount = reader.columnLayout.pageCount;
    reader.pageIdx = clamp(reader.pageIdx, 0, Math.max(0, reader.pageCount - 1));
    reader.measured = true;
    return;
  }
  reader.columnLayout = null;
  reader.prose.style.removeProperty("--novel-col-width");
  reader.prose.style.removeProperty("--novel-col-height");
  reader.prose.style.removeProperty("--novel-col-gap");
  const flat = new Float64Array(reader.blockNodes.length * 2);
  let cursor = 0;
  for (let index = 0; index < reader.blockNodes.length; index += 1) {
    const node = reader.blockNodes[index];
    const top = Number(node?.offsetTop);
    const height = Number(node?.offsetHeight);
    const safeTop = Number.isFinite(top) ? top : cursor;
    const safeHeight = Math.max(18, Number.isFinite(height) && height > 0 ? height : 36);
    flat[index * 2] = safeTop;
    flat[index * 2 + 1] = safeHeight;
    cursor = safeTop + safeHeight;
  }
  const applied = reader.session.setMeasuredGeometry(flat);
  reader.measured = Boolean(applied);
  reader.pageCount = Math.max(1, reader.session.pageCount);
  reader.pageIdx = clamp(reader.pageIdx, 0, Math.max(0, reader.pageCount - 1));
}
