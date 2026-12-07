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

const DEFAULT_CEILING_BYTES = 150 * 1024 * 1024; // §A.1.7 strict ceiling
const RING_BEHIND = 1;
const RING_AHEAD = 4;
const MAX_PARALLEL_DECODES = 5;
const MAX_FAILED_RETRY_MS = 5000;
const CROP_ANALYSIS_EDGE = 96;
const WASM_URL = new URL("../wasm/luthesca_wasm.js", import.meta.url).href;
const state = {
  workId: null,
  apiBase: "/api/v1",
  pageCount: 0,
  page: 0,
  mode: 0,
  direction: 0,
  coverAlone: false,
  dpr: 1,
  width: 0,
  height: 0,
  canvas: null,
  ctx: null,
  offscreen: false,
  forceFallback: false,
  crop: true,
  night: { enabled: false, strength: 0.55, warmth: 0.6, lut: null, key: "" },
  wasm: null,
  ring: null,
  bitmaps: new Map(), // page -> {bitmap, bytes, width, height, wide}
  cropInsets: new Map(), // page -> [top,right,bottom,left]
  wideFlags: new Uint8Array(0),
  inFlight: new Map(), // page -> AbortController
  failed: new Map(), // page -> timestamp
  generation: 0,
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
/** Pure-JS mirror of the WASM `MangaRing` used when WebAssembly is missing. */
class FallbackRing {
  constructor(pageCount, ceilingBytes) {
    this.pageCount = pageCount;
    this.ceiling = ceilingBytes > 0 ? ceilingBytes : DEFAULT_CEILING_BYTES;
    this.current = 0;
    this.mode = 0;
    this.direction = 0;
    this.coverAlone = false;
    this.used = 0;
    this.clock = 0;
    this.records = new Map(); // page -> {bytes, lastUsed}
  }
  set_page_count(count) {
    this.pageCount = count;
    this.current = count === 0 ? 0 : Math.min(this.current, count - 1);
  }
  set_mode(mode) { this.mode = mode; }
  set_direction(direction) { this.direction = direction; }
  set_cover_alone(flag) { this.coverAlone = Boolean(flag); }
  set_ceiling(bytes) { if (bytes > 0) this.ceiling = bytes; }
  _ringWindow(page = this.current) {
    const count = this.pageCount;
    if (!count) return [];
    const current = Math.max(0, Math.min(page, count - 1));
    const start = Math.max(0, current - RING_BEHIND);
    const end = Math.min(count - 1, current + RING_AHEAD);
    const pages = [];
    for (let index = start; index <= end; index += 1) pages.push(index);
    return pages;
  }
  window() { return this._ringWindow(); }
  priority() {
    const window = this._ringWindow();
    if (!window.length) return [];
    const current = this.current;
    const priority = [];
    const push = (page) => {
      if (page >= 0 && page < this.pageCount && page !== current && !priority.includes(page)) {
        priority.push(page);
      }
    };
    push(Math.max(0, current - RING_BEHIND));
    let nextStart = current + 1;
    if (this.mode === 1) {
      const spread = this.spread(current);
      nextStart = spread.length ? spread[spread.length - 1] + 1 : current + 1;
    }
    for (let offset = 0; offset <= RING_AHEAD; offset += 1) {
      const candidate = nextStart + offset;
      if (window.includes(candidate)) push(candidate);
    }
    for (const page of window) push(page);
    return priority;
  }
  spread(page) {
    const count = this.pageCount;
    if (!count) return [];
    const current = Math.max(0, Math.min(page, count - 1));
    if (this.mode !== 1 || this.direction === 2) return [current];
    if (this.coverAlone && current === 0) return [current];
    const offset = this.coverAlone ? 1 : 0;
    if (current < offset) return [current];
    const pairStart = offset + Math.floor((current - offset) / 2) * 2;
    const partner = pairStart + 1;
    if (partner >= count) return [current];
    const wide = (candidate) => Boolean(state.wideFlags[candidate]);
    if (wide(pairStart) || wide(partner)) return [current];
    return [pairStart, partner];
  }
  set_page(page) {
    this.current = this.pageCount === 0 ? 0 : Math.max(0, Math.min(page, this.pageCount - 1));
    const window = this._ringWindow();
    const evicted = [];
    for (const [candidate, record] of this.records) {
      if (!window.includes(candidate)) {
        this.used -= record.bytes;
        this.records.delete(candidate);
        evicted.push(candidate);
      }
    }
    return evicted;
  }
  _evict(protectedPages, keep) {
    if (this.used <= this.ceiling) return [];
    const candidates = [...this.records.entries()]
      .filter(([page]) => page !== keep)
      .sort((a, b) => {
        const rankA = protectedPages.includes(a[0]) ? 1 : 0;
        const rankB = protectedPages.includes(b[0]) ? 1 : 0;
        return rankA - rankB || a[1].lastUsed - b[1].lastUsed;
      });
    const evicted = [];
    for (const [page, record] of candidates) {
      if (this.used <= this.ceiling) break;
      this.used -= record.bytes;
      this.records.delete(page);
      evicted.push(page);
    }
    return evicted;
  }
  insert(page, bytes) {
    if (bytes > this.ceiling) return [];
    this.clock += 1;
    const existing = this.records.get(page);
    if (existing) {
      this.used += bytes - existing.bytes;
      existing.bytes = bytes;
      existing.lastUsed = this.clock;
    } else {
      this.records.set(page, { bytes, lastUsed: this.clock });
      this.used += bytes;
    }
    return this._evict(this._ringWindow(), this.current);
  }
  evict() { return this._evict(this._ringWindow(), this.current); }
  evict_outside() { return this.set_page(this.current); }
  touch(page) {
    this.clock += 1;
    const record = this.records.get(page);
    if (record) record.lastUsed = this.clock;
  }
  remove(page) {
    const record = this.records.get(page);
    if (!record) return false;
    this.used -= record.bytes;
    this.records.delete(page);
    return true;
  }
  contains(page) { return this.records.has(page); }
  bytes_used() { return this.used; }
  bytes_ceiling() { return this.ceiling; }
  resident() { return [...this.records.keys()]; }
  free() { /* nothing native to release */ }
}
function createRing(pageCount, ceiling) {
  if (state.wasm) {
    try {
      return new state.wasm.MangaRing(pageCount, ceiling);
    } catch (error) {
      console.info("[manga-worker] MangaRing unavailable:", error?.message ?? error);
    }
  }
  return new FallbackRing(pageCount, ceiling);
}
function fallbackFit(bitmapWidth, bitmapHeight, viewportWidth, viewportHeight, mode, split) {
  const width = split ? Math.max(1, (viewportWidth - 8) / 2) : viewportWidth;
  if (!(bitmapWidth > 0 && bitmapHeight > 0)) return { x: 0, y: 0, width: 0, height: 0, scale: 0, deviceScale: 0 };
  const scale = Math.min(width / bitmapWidth, viewportHeight / bitmapHeight);
  const cssWidth = bitmapWidth * scale;
  const cssHeight = bitmapHeight * scale;
  return { x: (width - cssWidth) / 2, y: (viewportHeight - cssHeight) / 2, width: cssWidth, height: cssHeight, scale, deviceScale: scale * state.dpr };
}
function fitFor(sourceWidth, sourceHeight, split) {
  // Reader FitMode "contain": zooming is applied by the main-thread camera.
  if (state.wasm && typeof state.wasm.manga_page_fit === "function") {
    const fit = split
      ? state.wasm.manga_spread_fit(sourceWidth, sourceHeight, state.width, state.height, state.dpr, 0)
      : state.wasm.manga_page_fit(sourceWidth, sourceHeight, state.width, state.height, state.dpr, 0);
    const result = { x: fit.x, y: fit.y, width: fit.width, height: fit.height, scale: fit.scale, deviceScale: fit.device_scale };
    if (typeof fit.free === "function") fit.free();
    return result;
  }
  return fallbackFit(sourceWidth, sourceHeight, state.width, state.height, 0, split);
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
function pageUrl(page) {
  const base = String(state.apiBase || "/api/v1").replace(/\/$/, "");
  const viewport = Math.max(state.width, state.height) * state.dpr;
  const maxEdge = Math.max(256, Math.min(2400, Math.round(viewport || 1080)));
  return `${base}/works/${encodeURIComponent(String(state.workId))}/pages/${page}?max_edge=${maxEdge}`;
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
async function decodePage(page, generation) {
  const controller = new AbortController();
  state.inFlight.set(page, controller);
  try {
    const response = await fetch(pageUrl(page), {
      credentials: "same-origin",
      headers: { Accept: "image/webp,image/png,image/jpeg;q=0.9,image/*;q=0.8" },
      signal: controller.signal,
    });
    if (!response.ok) throw new Error(`page ${page}: HTTP ${response.status}`);
    const blob = await response.blob();
    const bitmap = await createImageBitmap(blob);
    state.fetched += 1;
    if (!state.ring) { closeRaw(bitmap); return; }
    if (state.closed || generation !== state.generation) {
      closeRaw(bitmap);
      return;
    }
    const bytes = bitmap.width * bitmap.height * 4;
    setWide(page, bitmap);
    const evicted = state.ring.insert(page, bytes);
    trackEvicted(evicted);
    if (!state.ring.contains(page)) {
      // A single page larger than the whole budget: render transiently then
      // drop it, exactly like the native controller.
      if (generation === state.generation) {
        if (state.offscreen && state.ctx) {
          const transient = { bitmap, width: bitmap.width, height: bitmap.height, crop: null };
          syncCanvasSize();
          state.ctx.clearRect(0, 0, state.width, state.height);
          state.ctx.fillStyle = state.stageColor;
          state.ctx.fillRect(0, 0, state.width, state.height);
          drawPage(page, transient, generation, true);
          postFrame(generation, [layoutFor(page, transient)]);
        } else {
          postFrameWithBitmaps(generation, [{ page, entry: { bitmap, width: bitmap.width, height: bitmap.height, crop: null } }]);
        }
      }
      closeRaw(bitmap);
      return;
    }
    const crop = await detectCrop(bitmap);
    if (state.closed || generation !== state.generation || !state.ring.contains(page)) {
      closeRaw(bitmap);
      return;
    }
    if (crop) state.cropInsets.set(page, crop);
    if (crop && bitmap.width * bitmap.height > 0) {
      state.bitmaps.set(page, {
        bitmap,
        bytes,
        width: bitmap.width,
        height: bitmap.height,
        crop,
      });
    } else {
      state.bitmaps.set(page, {
        bitmap,
        bytes,
        width: bitmap.width,
        height: bitmap.height,
        crop: null,
      });
    }
    state.decoded += 1;
    await renderCurrent(false);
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
  const lut = nightLut();
  if (!lut) {
    ctx.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, dest.x, dest.y, width, height);
    return;
  }
  const pixelWidth = Math.max(1, Math.round(width));
  const pixelHeight = Math.max(1, Math.round(height));
  if (!state.scratch) state.scratch = new OffscreenCanvas(pixelWidth, pixelHeight);
  state.scratch.width = pixelWidth;
  state.scratch.height = pixelHeight;
  const scratch = state.scratch.getContext("2d", { willReadFrequently: true });
  if (!scratch) {
    ctx.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, dest.x, dest.y, width, height);
    return;
  }
  scratch.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, 0, 0, pixelWidth, pixelHeight);
  try {
    const image = scratch.getImageData(0, 0, pixelWidth, pixelHeight);
    const graded = lut.apply(new Uint8Array(image.data.buffer));
    image.data.set(graded);
    scratch.putImageData(image, 0, 0);
    ctx.drawImage(state.scratch, dest.x, dest.y, width, height);
  } catch {
    ctx.drawImage(bitmap, source.sx, source.sy, source.sw, source.sh, dest.x, dest.y, width, height);
  }
}
function drawPage(page, entry, generation, transient = false) {
  const ctx = state.ctx;
  if (!ctx) return null;
  const layout = layoutFor(page, entry);
  drawGraded(ctx, entry.bitmap ?? entry, layout.source, layout.dest, layout.dest.width, layout.dest.height);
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
  void decodePage(page, state.generation);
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
  state.page = Math.max(0, Math.min(page, state.pageCount - 1));
  const evicted = state.ring ? state.ring.set_page(state.page) : [];
  trackEvicted(evicted);
  for (const pageIndex of [...state.bitmaps.keys()]) {
    if (!state.ring.window().includes(pageIndex)) closeBitmap(pageIndex);
  }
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
  if (state.ctx) syncCanvasSize();
}
async function init(message) {
  const canvas = message.canvas ?? null;
  state.workId = message.workId ?? null;
  state.apiBase = message.apiBase ?? "/api/v1";
  state.pageCount = Math.max(0, Number(message.pageCount) || 0);
  state.page = Math.max(0, Math.min(Number(message.page) || 0, Math.max(0, state.pageCount - 1)));
  state.mode = Number(message.mode) || 0;
  state.direction = Number(message.direction) || 0;
  state.coverAlone = Boolean(message.coverAlone);
  state.crop = message.crop !== false;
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
  for (const page of [...state.bitmaps.keys()]) closeBitmap(page);
  try { state.ring?.free?.(); } catch { /* ignore */ }
  try { state.night.lut?.free?.(); } catch { /* ignore */ }
  try { state.wasm = null; } catch { /* ignore */ }
  post({ type: "closed" });
  try { self.close(); } catch { /* ignore */ }
}
self.addEventListener("message", handleMessage, false);
post({ type: "boot" });
