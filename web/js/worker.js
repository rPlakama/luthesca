/**
 * Luthesca T5.2 — fixed-page reader Web Worker (`worker.js`).
 *
 * Off-main-thread pipeline (§A.1.7): predictive ring prefetcher `[p-1 ..= p+4]`,
 * `fetch` → `createImageBitmap`, OffscreenCanvas draw, `< 150 MiB` LRU
 * `bitmap.close()` accounting, WASM margin crop + warm-night LUT, and a
 * graceful main-thread `ImageBitmap` fallback when OffscreenCanvas is missing.
 *
 * Protocol: main → worker `init|seek|layout|set_mode|set_direction|
 * set_cover_alone|set_night|set_crop|render|evict|stats|debug|close`;
 * worker → main `ready|frame|status|ack|error|closed`. See the message
 * handlers at the bottom of this file for every field.
 */

import { FallbackRing } from "./worker_ring.js";

const DEFAULT_CEILING_BYTES = 150 * 1024 * 1024; // §A.1.7 strict ceiling
const EDGE_BUCKETS = [640, 1080, 1440, 1920, 2400];
const RING_BEHIND = 2;
const RING_AHEAD = 8;
const MAX_PARALLEL_DECODES = 4;
const MAX_FAILED_RETRY_MS = 5000;
const CROP_ANALYSIS_EDGE = 96;
const WASM_URL = new URL("../wasm/luthesca_wasm.js", import.meta.url).href;
function snapEdge(edge) {
  const target = Number(edge) || 1080;
  for (const bucket of EDGE_BUCKETS) {
    if (target <= bucket) return bucket;
  }
  return 2400;
}
const state = {
  workId: null,
  workVersion: null,
  apiBase: "/api/v1",
  pageCount: 0,
  page: 0,
  mode: 0,
  direction: 0,
  fitMode: 0,
  coverAlone: false,
  dpr: 1,
  width: 0,
  height: 0,
  canvas: null,
  ctx: null,
  offscreen: false,
  forceFallback: false,
  crop: false,
  night: { enabled: false, strength: 0.55, warmth: 0.6, lut: null, key: "" },
  wasm: null,
  ring: null,
  bitmaps: new Map(), // page -> {bitmap, bytes, width, height, crop}
  hdBitmaps: new Map(), // page -> ImageBitmap (2-slot crisp zoom cache)
  hdInFlight: new Set(),
  zoomHd: false,
  cropInsets: new Map(), // page -> [top,right,bottom,left]
  wideFlags: new Uint8Array(0),
  inFlight: new Map(), // page -> AbortController
  failed: new Map(), // page -> timestamp
  generation: 0,
  sessionEpoch: 0,
  activeEdgeBucket: 1080,
  decoded: 0,
  fetched: 0,
  evictions: 0,
  closedBitmaps: 0,
  closed: false,
  lastStatus: null,
  scratch: null,
  probeCanvas: null,
  stageColor: "#101014",
};
async function loadWasm(url) {
  try {
    const module = await import(url || WASM_URL);
    if (typeof module.default === "function") await module.default();
    if (typeof module.MangaRing !== "function") return null;
    return module;
  } catch (error) {
    console.info("[manga-worker] WASM unavailable, using JS fallback:", error?.message ?? error);
    return null;
  }
}
function createRing(pageCount, ceiling) {
  if (state.wasm) {
    try {
      return new state.wasm.MangaRing(pageCount, ceiling);
    } catch (error) {
      console.info("[manga-worker] MangaRing unavailable:", error?.message ?? error);
    }
  }
  return new FallbackRing(pageCount, ceiling, (candidate) => Boolean(state.wideFlags[candidate]));
}
function fallbackFit(bitmapWidth, bitmapHeight, viewportWidth, viewportHeight, fitMode, split) {
  const width = split ? Math.max(1, (viewportWidth - 8) / 2) : viewportWidth;
  if (!(bitmapWidth > 0 && bitmapHeight > 0)) return { x: 0, y: 0, width: 0, height: 0, scale: 0, deviceScale: 0 };
  let scale;
  if (fitMode === 1) scale = width / bitmapWidth;
  else if (fitMode === 2) scale = viewportHeight / bitmapHeight;
  else if (fitMode === 3) scale = 1 / Math.max(1, state.dpr);
  else scale = Math.min(width / bitmapWidth, viewportHeight / bitmapHeight);
  const cssWidth = bitmapWidth * scale;
  const cssHeight = bitmapHeight * scale;
  return { x: (width - cssWidth) / 2, y: (viewportHeight - cssHeight) / 2, width: cssWidth, height: cssHeight, scale, deviceScale: scale * state.dpr };
}
function fitFor(sourceWidth, sourceHeight, split) {
  if (state.fitMode === 0 && state.wasm && typeof state.wasm.manga_page_fit === "function") {
    const fit = split
      ? state.wasm.manga_spread_fit(sourceWidth, sourceHeight, state.width, state.height, state.dpr, 0)
      : state.wasm.manga_page_fit(sourceWidth, sourceHeight, state.width, state.height, state.dpr, 0);
    const result = { x: fit.x, y: fit.y, width: fit.width, height: fit.height, scale: fit.scale, deviceScale: fit.device_scale };
    if (typeof fit.free === "function") fit.free();
    return result;
  }
  return fallbackFit(sourceWidth, sourceHeight, state.width, state.height, state.fitMode, split);
}
function entrySource(entry) {
  // The auto-cropped source rect (or the full bitmap) is the art that must be
  // contain-fitted into the stage. Fitting the *uncropped* bitmap would shrink
  // and offset the artwork (review R1).
  const width = entry.width ?? entry.bitmap?.width ?? 1;
  const height = entry.height ?? entry.bitmap?.height ?? 1;
  return entry.crop ?? { sx: 0, sy: 0, sw: width, sh: height };
}
function layoutFor(page, entry) {
  const spread = state.ring.spread(state.page, state.wideFlags);
  const split = spread.length > 1;
  const paneWidth = split ? Math.max(1, (state.width - 8) / 2) : state.width;
  const slot = spread.indexOf(page);
  const visualSlot = state.direction === 1 ? (spread.length - 1 - slot) : slot;
  const paneX = split ? (visualSlot === 0 ? 0 : paneWidth + 8) : 0;
  const source = entrySource(entry);
  const fit = fitFor(source.sw, source.sh, split);
  const dest = { x: paneX + fit.x, y: fit.y, width: fit.width, height: fit.height };
  const sourceRect = { sx: source.sx, sy: source.sy, sw: source.sw, sh: source.sh };
  return { page, source: sourceRect, dest, bitmapWidth: entry.width ?? entry.bitmap?.width ?? 0, bitmapHeight: entry.height ?? entry.bitmap?.height ?? 0 };
}
function computeEdgeBucket() {
  const viewport = Math.max(state.width, state.height) * state.dpr;
  return snapEdge(viewport || 1080);
}
function pageUrl(page, edgeBucket = state.activeEdgeBucket) {
  const base = String(state.apiBase || "/api/v1").replace(/\/$/, "");
  const version = state.workVersion != null && state.workVersion !== "" ? `&v=${encodeURIComponent(String(state.workVersion))}` : "";
  return `${base}/works/${encodeURIComponent(String(state.workId))}/pages/${page}?max_edge=${edgeBucket}${version}`;
}
function closeRaw(bitmap) {
  try { bitmap.close(); } catch { return false; }
  state.closedBitmaps += 1;
  return true;
}
function closeBitmap(page) {
  const entry = state.bitmaps.get(page);
  if (!entry) return false;
  state.bitmaps.delete(page);
  state.cropInsets.delete(page);
  closeRaw(entry.bitmap);
  return true;
}
function applyEvictions(pages) {
  let closed = 0;
  for (const page of pages) {
    if (closeBitmap(page)) closed += 1;
    if (state.ring && state.ring.contains?.(page)) state.ring.remove(page);
  }
  state.evictions += closed;
  return closed;
}
function trackEvicted(evicted) {
  if (evicted && evicted.length) applyEvictions([...evicted]);
}
function setWide(page, bitmap) {
  const wide = bitmap.width > bitmap.height * 1.15 ? 1 : 0;
  if (state.wideFlags.length <= page) {
    const next = new Uint8Array(Math.max(page + 1, state.pageCount));
    next.set(state.wideFlags);
    state.wideFlags = next;
  }
  state.wideFlags[page] = wide;
}
/** Downsample the bitmap to a luma grid and ask WASM where the artwork starts. */
async function detectCrop(bitmap) {
  if (!state.crop || typeof OffscreenCanvas !== "function") return null;
  try {
    const edge = CROP_ANALYSIS_EDGE;
    const ratio = bitmap.width / Math.max(1, bitmap.height);
    const width = ratio >= 1 ? edge : Math.max(8, Math.round(edge * ratio));
    const height = ratio >= 1 ? Math.max(8, Math.round(edge / ratio)) : edge;
    if (!state.probeCanvas) state.probeCanvas = new OffscreenCanvas(width, height);
    const canvas = state.probeCanvas;
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return null;
    ctx.drawImage(bitmap, 0, 0, width, height);
    const { data } = ctx.getImageData(0, 0, width, height);
    const luma = new Uint8Array(width * height);
    for (let index = 0; index < luma.length; index += 1) {
      const offset = index * 4;
      luma[index] = Math.round(0.2126 * data[offset] + 0.7152 * data[offset + 1] + 0.0722 * data[offset + 2]);
    }
    let insets = [0, 0, 0, 0];
    if (state.wasm && typeof state.wasm.manga_crop_insets === "function") {
      insets = [...state.wasm.manga_crop_insets(luma, width, height, 235)];
    } else {
      insets = fallbackCrop(luma, width, height, 235);
    }
    if (!insets.some((value) => value > 0)) return null;
    const scaleX = bitmap.width / width;
    const scaleY = bitmap.height / height;
    return {
      sx: Math.round(insets[3] * scaleX),
      sy: Math.round(insets[0] * scaleY),
      sw: Math.max(1, bitmap.width - Math.round((insets[3] + insets[1]) * scaleX)),
      sh: Math.max(1, bitmap.height - Math.round((insets[0] + insets[2]) * scaleY)),
    };
  } catch {
    return null;
  }
}
/** Tiny JS crop fallback (same uniform-margin algorithm as the WASM core). */
function fallbackCrop(luma, width, height, threshold) {
  const blankRow = (row) => {
    for (let column = 0; column < width; column += 1) {
      if (luma[row * width + column] < threshold) return false;
    }
    return true;
  };
  const blankColumn = (column) => {
    for (let row = 0; row < height; row += 1) {
      if (luma[row * width + column] < threshold) return false;
    }
    return true;
  };
  let top = 0;
  while (top < height && blankRow(top)) top += 1;
  if (top === height) return [0, 0, 0, 0];
  let bottom = height;
  while (bottom > top && blankRow(bottom - 1)) bottom -= 1;
  let left = 0;
  while (left < width && blankColumn(left)) left += 1;
  let right = width;
  while (right > left && blankColumn(right - 1)) right -= 1;
  const clamp = (value, limit) => Math.min(value, Math.floor(limit / 2));
  return [clamp(top, height), clamp(width - right, width), clamp(height - bottom, height), clamp(left, width)];
}
function nightLut() {
  const { enabled, strength, warmth } = state.night;
  const key = enabled ? `${strength}:${warmth}` : "";
  if (state.night.key === key) return state.night.lut;
  state.night.key = key;
  try {
    if (state.night.lut && typeof state.night.lut.free === "function") state.night.lut.free();
  } catch { /* ignore */ }
  state.night.lut = null;
  if (!enabled || !state.wasm || typeof state.wasm.NightLut !== "function") return null;
  try {
    state.night.lut = new state.wasm.NightLut(strength, warmth);
    if (state.night.lut.is_identity()) {
      state.night.lut.free?.();
      state.night.lut = null;
    }
  } catch {
    state.night.lut = null;
  }
  return state.night.lut;
}
function scheduleCrop(page, bitmap, epoch, edgeBucket) {
  if (!state.crop || state.cropInsets.has(page)) return;
  setTimeout(async () => {
    if (state.closed || epoch !== state.sessionEpoch || edgeBucket !== state.activeEdgeBucket) return;
    const entry = state.bitmaps.get(page);
    if (!entry || entry.bitmap !== bitmap) return;
    const crop = await detectCrop(bitmap);
    if (state.closed || epoch !== state.sessionEpoch || edgeBucket !== state.activeEdgeBucket) return;
    const current = state.bitmaps.get(page);
    if (!current || current.bitmap !== bitmap) return;
    if (crop) {
      state.cropInsets.set(page, crop);
      current.crop = crop;
      if (spreadPages().includes(page)) void renderCurrent(false);
    }
  }, 0);
}
async function decodePage(page, epoch, edgeBucket) {
  const controller = new AbortController();
  state.inFlight.set(page, controller);
  try {
    const response = await fetch(pageUrl(page, edgeBucket), {
      credentials: "same-origin",
      headers: { Accept: "image/webp,image/png,image/jpeg;q=0.9,image/*;q=0.8" },
      signal: controller.signal,
    });
    if (!response.ok) throw new Error(`page ${page}: HTTP ${response.status}`);
    const blob = await response.blob();
    const bitmap = await createImageBitmap(blob);
    state.fetched += 1;
    if (!state.ring || state.closed || epoch !== state.sessionEpoch || edgeBucket !== state.activeEdgeBucket) {
      closeRaw(bitmap);
      return;
    }
    const bytes = bitmap.width * bitmap.height * 4;
    setWide(page, bitmap);
    const evicted = state.ring.insert(page, bytes);
    trackEvicted(evicted);
    if (!state.ring.contains(page)) {
      if (spreadPages().includes(page)) {
        if (state.offscreen && state.ctx) {
          const transient = { bitmap, width: bitmap.width, height: bitmap.height, crop: null };
          syncCanvasSize();
          state.ctx.clearRect(0, 0, state.width, state.height);
          state.ctx.fillStyle = state.stageColor;
          state.ctx.fillRect(0, 0, state.width, state.height);
          drawPage(page, transient, state.generation, true);
          postFrame(state.generation, [layoutFor(page, transient)]);
        } else {
          postFrameWithBitmaps(state.generation, [{ page, entry: { bitmap, width: bitmap.width, height: bitmap.height, crop: null } }]);
        }
      }
      closeRaw(bitmap);
      return;
    }
    const cachedCrop = state.crop ? (state.cropInsets.get(page) ?? null) : null;
    state.bitmaps.set(page, {
      bitmap,
      bytes,
      width: bitmap.width,
      height: bitmap.height,
      crop: cachedCrop,
    });
    state.decoded += 1;
    if (spreadPages().includes(page)) {
      await renderCurrent(false);
    }
    if (state.crop && !cachedCrop) {
      scheduleCrop(page, bitmap, epoch, edgeBucket);
    }
    startPrefetch();
    postStatus();
  } catch (error) {
    if (error?.name === "AbortError" || state.closed) return;
    state.failed.set(page, Date.now());
    post({ type: "error", message: String(error?.message ?? error), page });
  } finally {
    state.inFlight.delete(page);
    startPrefetch();
  }
}
function syncCanvasSize() {
  if (!state.ctx) return;
  const width = Math.max(1, Math.round(state.width * state.dpr));
  const height = Math.max(1, Math.round(state.height * state.dpr));
  if (state.canvas.width !== width) state.canvas.width = width;
  if (state.canvas.height !== height) state.canvas.height = height;
  state.ctx.setTransform(state.dpr, 0, 0, state.dpr, 0, 0);
}
function drawGraded(ctx, bitmap, source, dest, width, height) {
  ctx.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, dest.x, dest.y, width, height);
}
function clearHdBitmaps() {
  for (const bmp of state.hdBitmaps.values()) closeRaw(bmp);
  state.hdBitmaps.clear();
  state.hdInFlight.clear();
}
async function fetchHdBitmap(page, epoch) {
  if (state.closed || !state.zoomHd || state.hdBitmaps.has(page) || state.hdInFlight.has(page)) return;
  state.hdInFlight.add(page);
  try {
    const response = await fetch(pageUrl(page, "raw"), {
      credentials: "same-origin",
      headers: { Accept: "image/webp,image/png,image/jpeg;q=0.9,image/*;q=0.8" },
    });
    if (!response.ok) return;
    const blob = await response.blob();
    const bitmap = await createImageBitmap(blob);
    if (state.closed || !state.zoomHd || epoch !== state.sessionEpoch || !spreadPages().includes(page)) {
      closeRaw(bitmap);
      return;
    }
    if (state.hdBitmaps.size >= 2) {
      const oldest = state.hdBitmaps.keys().next().value;
      if (oldest !== undefined) {
        closeRaw(state.hdBitmaps.get(oldest));
        state.hdBitmaps.delete(oldest);
      }
    }
    state.hdBitmaps.set(page, bitmap);
    void renderCurrent(false);
  } catch { /* ignore */ } finally {
    state.hdInFlight.delete(page);
  }
}
function drawPage(page, entry, generation, transient = false) {
  const ctx = state.ctx;
  if (!ctx) return null;
  const layout = layoutFor(page, entry);
  const hd = state.zoomHd ? state.hdBitmaps.get(page) : null;
  const bmp = hd ?? entry.bitmap ?? entry;
  const src = hd && entry.bitmap
    ? {
        sx: Math.round((layout.source.sx / Math.max(1, entry.bitmap.width)) * hd.width),
        sy: Math.round((layout.source.sy / Math.max(1, entry.bitmap.height)) * hd.height),
        sw: Math.max(1, Math.round((layout.source.sw / Math.max(1, entry.bitmap.width)) * hd.width)),
        sh: Math.max(1, Math.round((layout.source.sh / Math.max(1, entry.bitmap.height)) * hd.height)),
      }
    : layout.source;
  drawGraded(ctx, bmp, src, layout.dest, layout.dest.width, layout.dest.height);
  return { ...layout, transient, generation };
}
async function renderCurrent(force) {
  if (state.closed || !state.ring) return;
  const spread = spreadPages();
  if (state.offscreen && state.ctx) {
    syncCanvasSize();
    state.ctx.clearRect(0, 0, state.width, state.height);
    state.ctx.fillStyle = state.stageColor;
    state.ctx.fillRect(0, 0, state.width, state.height);
    const layout = [];
    for (const page of spread) {
      const entry = state.bitmaps.get(page);
      if (!entry) continue;
      const drawn = drawPage(page, entry, state.generation);
      if (drawn) layout.push(drawn);
    }
    postFrame(state.generation, layout);
  } else {
    const available = spread
      .map((page) => state.bitmaps.get(page))
      .filter(Boolean);
    if (!available.length && !force) return;
    postFrameWithBitmaps(state.generation, spread.map((page) => ({ page, entry: state.bitmaps.get(page) })));
  }
  state.ring.touch?.(state.page);
}
function spreadPages() {
  if (!state.ring) return [state.page];
  const spread = state.ring.spread(state.page, state.wideFlags);
  return spread.length ? [...spread] : [state.page];
}
function startPrefetch() {
  if (state.closed || !state.ring) return;
  for (const page of [...state.inFlight.keys()]) {
    if (!state.ring.window().includes(page)) cancelFlight(page);
  }
  const window = state.ring.window();
  if (window.includes(state.page) && !state.bitmaps.has(state.page)) {
    maybeDecode(state.page);
  }
  for (const page of spreadPages()) maybeDecode(page);
  for (const page of state.ring.priority()) {
    if (state.inFlight.size >= MAX_PARALLEL_DECODES) break;
    maybeDecode(page);
  }
}
function maybeDecode(page) {
  if (state.closed || state.inFlight.has(page) || state.bitmaps.has(page)) return;
  const failedAt = state.failed.get(page);
  if (failedAt && Date.now() - failedAt < MAX_FAILED_RETRY_MS) return;
  state.failed.delete(page);
  void decodePage(page, state.sessionEpoch, state.activeEdgeBucket);
}
function cancelFlight(page) {
  const controller = state.inFlight.get(page);
  if (!controller) return;
  state.inFlight.delete(page);
  try { controller.abort(); } catch { /* ignore */ }
}
function post(message, transfer) {
  if (state.closed && message.type !== "closed") return;
  try {
    if (transfer && transfer.length) self.postMessage(message, transfer);
    else self.postMessage(message);
  } catch (error) {
    console.info("[manga-worker] postMessage failed:", error?.message ?? error);
  }
}
function statusSnapshot() {
  return {
    page: state.page,
    window: state.ring ? Array.from(state.ring.window()) : [],
    priority: state.ring ? Array.from(state.ring.priority()) : [],
    spread: spreadPages(),
    resident: state.ring ? Array.from(state.ring.resident()) : [],
    usedBytes: state.ring ? state.ring.bytes_used() : 0,
    ceilingBytes: state.ring ? state.ring.bytes_ceiling() : DEFAULT_CEILING_BYTES,
    evictions: state.evictions, closedBitmaps: state.closedBitmaps, decoded: state.decoded,
    fetched: state.fetched,
    inFlight: state.inFlight.size,
    wasm: Boolean(state.wasm),
    offscreen: state.offscreen,
    night: Boolean(nightLut()),
    crop: state.crop,
    pageCount: state.pageCount,
  };
}
function postStatus() {
  state.lastStatus = statusSnapshot();
  post({ type: "status", ...state.lastStatus });
}
function postFrame(generation, layout = []) {
  const spread = spreadPages();
  post({
    type: "frame",
    page: state.page,
    generation,
    offscreen: true,
    drawn: spread.every((page) => state.bitmaps.has(page)),
    spread: [...spread],
    layout,
    night: Boolean(nightLut()),
    status: state.lastStatus ?? statusSnapshot(),
  });
}
function postFrameWithBitmaps(generation, entries) {
  const spread = spreadPages();
  const layout = [];
  for (const candidate of entries) {
    const entry = candidate.entry;
    if (!entry) continue;
    // Structured-clone (not transfer): the worker keeps the cached bitmap.
    layout.push({ ...layoutFor(candidate.page, entry), bitmap: entry.bitmap });
  }
  post({
    type: "frame",
    page: state.page,
    generation,
    offscreen: false,
    drawn: layout.length > 0,
    spread: [...spread],
    layout,
    night: Boolean(nightLut()),
    status: state.lastStatus ?? statusSnapshot(),
  });
}
function seek(page, generation) {
  if (typeof generation === "number") state.generation = generation;
  if (state.pageCount === 0 || !state.ring) return;
  clearHdBitmaps();
  state.page = Math.max(0, Math.min(page, state.pageCount - 1));
  const evicted = state.ring ? state.ring.set_page(state.page) : [];
  trackEvicted(evicted);
  state.ring.touch?.(state.page);
  startPrefetch();
  void renderCurrent(true);
  const spread = spreadPages();
  for (const spreadPage of spread) {
    if (state.bitmaps.has(spreadPage)) continue;
    maybeDecode(spreadPage);
  }
  postStatus();
}
function layoutToState(message) {
  const width = Number(message.width);
  const height = Number(message.height);
  if (Number.isFinite(width) && width > 0) state.width = width;
  if (Number.isFinite(height) && height > 0) state.height = height;
  const dpr = Number(message.dpr);
  if (Number.isFinite(dpr) && dpr > 0) state.dpr = Math.min(8, Math.max(0.5, dpr));
  const nextBucket = computeEdgeBucket();
  if (nextBucket !== state.activeEdgeBucket) {
    state.activeEdgeBucket = nextBucket;
    state.sessionEpoch += 1;
  }
  if (state.ctx) syncCanvasSize();
}
async function init(message) {
  const canvas = message.canvas ?? null;
  state.workId = message.workId ?? null;
  state.workVersion = message.workVersion ?? null;
  state.sessionEpoch += 1;
  state.apiBase = message.apiBase ?? "/api/v1";
  state.pageCount = Math.max(0, Number(message.pageCount) || 0);
  state.page = Math.max(0, Math.min(Number(message.page) || 0, Math.max(0, state.pageCount - 1)));
  state.mode = Number(message.mode) || 0;
  state.direction = Number(message.direction) || 0;
  state.coverAlone = Boolean(message.coverAlone);
  state.crop = Boolean(message.crop);
  state.forceFallback = Boolean(message.forceFallback);
  if (typeof message.stageColor === "string" && message.stageColor) state.stageColor = message.stageColor;
  layoutToState(message);
  if (message.night && typeof message.night === "object") {
    state.night.enabled = Boolean(message.night.enabled);
    if (Number.isFinite(Number(message.night.strength))) state.night.strength = Number(message.night.strength);
    if (Number.isFinite(Number(message.night.warmth))) state.night.warmth = Number(message.night.warmth);
  }
  const ceiling = Number(message.ceilingBytes);
  state.wasm = await loadWasm(message.wasmUrl);
  state.ring = createRing(state.pageCount, Number.isFinite(ceiling) && ceiling > 0 ? ceiling : DEFAULT_CEILING_BYTES);
  state.ring.set_mode?.(state.mode);
  state.ring.set_direction?.(state.direction);
  state.ring.set_cover_alone?.(state.coverAlone);
  if (canvas && !state.forceFallback) {
    state.canvas = canvas;
    try {
      state.ctx = canvas.getContext("2d");
      state.offscreen = Boolean(state.ctx);
    } catch {
      state.offscreen = false;
    }
  }
  if (!state.offscreen) {
    state.canvas = null;
    state.ctx = null;
  }
  post({
    type: "ready",
    wasm: Boolean(state.wasm),
    offscreen: state.offscreen,
    pageCount: state.pageCount,
    ceilingBytes: state.ring.bytes_ceiling(),
  });
  seek(state.page, state.generation);
}
function handleMessage(event) {
  const message = event.data;
  if (!message || typeof message !== "object") return;
  if (state.closed) return;
  switch (message.type) {
    case "init":
      void init(message);
      return;
    case "seek":
      seek(Number(message.page) || 0, message.generation);
      return;
    case "layout":
      layoutToState(message);
      void renderCurrent(true);
      return;
    case "set_mode":
      state.mode = Number(message.mode) || 0;
      state.ring.set_mode?.(state.mode);
      void renderCurrent(true);
      postStatus();
      return;
    case "set_direction":
      state.direction = Number(message.direction) || 0;
      state.ring.set_direction?.(state.direction);
      void renderCurrent(true);
      postStatus();
      return;
    case "set_cover_alone":
      state.coverAlone = Boolean(message.coverAlone);
      state.ring.set_cover_alone?.(state.coverAlone);
      void renderCurrent(true);
      postStatus();
      return;
    case "set_fit_mode":
      state.fitMode = Math.max(0, Math.min(3, Number(message.fitMode) || 0));
      void renderCurrent(true);
      postStatus();
      return;
    case "set_manifest":
      if (Array.isArray(message.pages)) {
        const next = new Uint8Array(Math.max(message.pages.length, state.pageCount));
        for (const p of message.pages) {
          if (p && Number.isFinite(p.idx) && p.idx >= 0 && p.idx < next.length) {
            next[p.idx] = p.is_wide ? 1 : 0;
          }
        }
        state.wideFlags = next;
        void renderCurrent(true);
      }
      return;
    case "set_zoom_hd":
      state.zoomHd = Boolean(message.active);
      if (!state.zoomHd) {
        clearHdBitmaps();
        void renderCurrent(true);
      } else {
        for (const p of spreadPages()) void fetchHdBitmap(p, state.sessionEpoch);
      }
      return;
    case "set_night":
      state.night.enabled = Boolean(message.enabled);
      if (Number.isFinite(Number(message.strength))) state.night.strength = Number(message.strength);
      if (Number.isFinite(Number(message.warmth))) state.night.warmth = Number(message.warmth);
      void renderCurrent(true);
      postStatus();
      return;
    case "set_crop":
      state.crop = Boolean(message.enabled);
      void renderCurrent(true);
      postStatus();
      return;
    case "render":
      if (Number.isFinite(Number(message.page))) state.page = Math.max(0, Math.min(Number(message.page), state.pageCount - 1));
      void renderCurrent(true);
      return;
    case "prefetch": {
      const target = Number(message.page);
      const window = state.wasm && typeof state.wasm.manga_ring_window === "function" && Number.isFinite(target)
        ? Array.from(state.wasm.manga_ring_window(Math.max(0, Math.min(target, state.pageCount - 1)), state.pageCount))
        : (state.ring ? Array.from(state.ring.window()) : []);
      for (const page of window) { if (state.inFlight.size >= MAX_PARALLEL_DECODES) break; maybeDecode(page); }
      post({ type: "ack", command: "prefetch", requestId: message.requestId, window, status: statusSnapshot() });
      return;
    }
    case "evict": {
      const evicted = state.ring.evict ? state.ring.evict() : [];
      const closed = applyEvictions([...evicted]);
      post({ type: "ack", command: "evict", requestId: message.requestId, evicted: Array.from(evicted ?? []), closed, status: statusSnapshot() });
      return;
    }
    case "stats":
    case "debug": {
      const snapshot = statusSnapshot();
      if (message.type === "debug") {
        snapshot.bitmapPages = [...state.bitmaps.keys()];
        snapshot.failed = [...state.failed.keys()];
        snapshot.cropInsets = [...state.cropInsets.entries()];
        snapshot.wideFlags = [...state.wideFlags];
        snapshot.capabilities = {
          offscreenCanvas: typeof OffscreenCanvas === "function",
          createImageBitmap: typeof createImageBitmap === "function",
        };
      }
      post({ type: "ack", command: message.type, requestId: message.requestId, status: snapshot });
      return;
    }
    case "close":
      shutdown();
      return;
    default:
      post({ type: "error", message: `unknown message: ${String(message.type)}` });
  }
}
function shutdown() {
  if (state.closed) return;
  state.closed = true;
  for (const page of [...state.inFlight.keys()]) cancelFlight(page);
  clearHdBitmaps();
  for (const page of [...state.bitmaps.keys()]) closeBitmap(page);
  try { state.ring?.free?.(); } catch { /* ignore */ }
  try { state.night.lut?.free?.(); } catch { /* ignore */ }
  try { state.wasm = null; } catch { /* ignore */ }
  post({ type: "closed" });
  try { self.close(); } catch { /* ignore */ }
}
self.addEventListener("message", handleMessage, false);
post({ type: "boot" });
