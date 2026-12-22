/**
 * Luthesca — warm-night LUT grading for the fixed-page reader worker.
 *
 * Extracted from `worker.js` to keep the worker under the `< 800` LOC
 * modularity budget. The worker grades each page once through the WASM
 * `NightLut` (off-screen canvas path). The main-thread fallback keeps the CSS
 * filter approximation in `reader_manga.js`, so grading is never doubled.
 *
 * `cache` is the worker state object; it owns the reusable `gradeCanvas`
 * scratch buffer (released on shutdown).
 */

/** Draws `bitmap` (cropped to `source`) into `dest`, graded through `lut` when present. */
export function drawGraded(ctx, bitmap, source, dest, width, height, lut, dpr, cache) {
  const raw = () =>
    ctx.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, dest.x, dest.y, width, height);
  if (!lut || typeof OffscreenCanvas !== "function") {
    raw();
    return;
  }
  try {
    const pixelWidth = Math.max(1, Math.round(width * dpr));
    const pixelHeight = Math.max(1, Math.round(height * dpr));
    if (!cache.gradeCanvas) cache.gradeCanvas = new OffscreenCanvas(pixelWidth, pixelHeight);
    const canvas = cache.gradeCanvas;
    if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
    if (canvas.height !== pixelHeight) canvas.height = pixelHeight;
    const gctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!gctx) throw new Error("2D context unavailable for night grading");
    gctx.clearRect(0, 0, pixelWidth, pixelHeight);
    gctx.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, 0, 0, pixelWidth, pixelHeight);
    const image = gctx.getImageData(0, 0, pixelWidth, pixelHeight);
    const pixels = new Uint8Array(image.data.buffer, image.data.byteOffset, image.data.byteLength);
    image.data.set(lut.apply(pixels));
    gctx.putImageData(image, 0, 0);
    ctx.drawImage(canvas, 0, 0, pixelWidth, pixelHeight, dest.x, dest.y, width, height);
  } catch {
    // A grading failure must never drop the page art; fall back to the raw draw.
    raw();
  }
}

export default drawGraded;
