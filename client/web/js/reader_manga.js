/**
 * Luthesca T5.2 — fixed-page manga / archive / MuPDF reader (`reader_manga.js`).
 *
 * T4.3 mount API (InitialIMPL.md §B.1.3/B.1.4):
 *   const reader = await mountMangaReader({ root, apiBase, workId, work?,
 *     initialPage?, mode: "single"|"double"|"webtoon", direction: "ltr"|"rtl",
 *     coverAlone?, night?, memoryCeilingBytes?, workerUrl?, wasmUrl?,
 *     forceFallback?, onProgress? });
 *   return () => reader.destroy();
 *
 * Rendering (OffscreenCanvas, ring prefetcher, LRU bitmap.close(), WASM crop /
 * night LUT) lives in `worker.js`; this module owns the DOM surface: modes,
 * RTL/LTR + cover offset, 60/120fps pan/pinch-zoom (WASM `PageCamera`),
 * selectable PDF text overlay, mobile tap zones, auto-hiding HUD, desktop
 * keyboard and debounced progress PUT + pagehide sendBeacon.
 */
import { api } from "./api.js";
import { WebtoonScroller } from "./reader_manga_webtoon.js";
import { createMangaNeighborController } from "./reader_manga_nav.js";
import { openJumpToPageDialog } from "./reader_jump.js";
const DEFAULT_CEILING_BYTES = 150 * 1024 * 1024; // §A.1.7 strict ceiling
const HUD_IDLE_MS = 2800; const PROGRESS_DEBOUNCE_MS = 700;
/** U6-09: honour the OS reduced-motion preference in the JS camera physics. */
const prefersReducedMotion = () => typeof matchMedia === "function"
  && matchMedia("(prefers-reduced-motion: reduce)").matches;
const SWIPE_THRESHOLD_PX = 42; const PINCH_SENSITIVITY = 0.012;
const ZOOM_MIN = 1; const ZOOM_MAX = 8;
/** Reader layout modes exposed to the split-button / T4.3. */
export const READER_MODES = Object.freeze([
  { id: "single", value: 0, label: "Single Page" }, { id: "double", value: 1, label: "Double Spread" },
  { id: "webtoon", value: 2, label: "Webtoon Vertical" }, ]);

/** Tap zone identifiers (left / center / right of the stage). */
export const TAP_ZONES = Object.freeze(["left", "center", "right"]);

const MODE_BY_ID = new Map(READER_MODES.map((mode) => [mode.id, mode]));
const MODE_BY_VALUE = new Map(READER_MODES.map((mode) => [mode.value, mode]));

function modeValue(mode) {
  if (typeof mode === "number") return Number.isFinite(mode) ? Math.max(0, Math.min(2, Math.trunc(mode))) : 0;
  return MODE_BY_ID.get(String(mode))?.value ?? 0; }

function directionValue(direction) {
  if (typeof direction === "number") return Math.max(0, Math.min(1, Math.trunc(direction) || 0));
  return String(direction).toLowerCase() === "rtl" ? 1 : 0; }

function clamp(value, minimum, maximum) {
  return Math.min(maximum, Math.max(minimum, value)); }

/** Pure-JS mirror of the WASM `PageCamera` for the no-WASM fallback path. */
class JsCamera {
  constructor() {
    this.zoom = 1; this.panX = 0;
    this.panY = 0; this.velocityX = 0;
    this.velocityY = 0; }
  set_zoom(zoom) { this.zoom = clamp(Number(zoom) || 1, ZOOM_MIN, ZOOM_MAX); }
  set_pan(x, y) { this.panX = Number(x) || 0; this.panY = Number(y) || 0; }
  pan_by(dx, dy) { this.panX += Number(dx) || 0; this.panY += Number(dy) || 0; }
  fling(vx, vy) { this.velocityX = clamp(Number(vx) || 0, -8000, 8000); this.velocityY = clamp(Number(vy) || 0, -8000, 8000); }
  zoom_at(factor, anchorX, anchorY) {
    const next = clamp(this.zoom * clamp(Number(factor) || 1, 0.2, 5), ZOOM_MIN, ZOOM_MAX); if (next === this.zoom) return;
    const worldX = (anchorX - this.panX) / this.zoom; const worldY = (anchorY - this.panY) / this.zoom;
    this.zoom = next; this.panX = anchorX - worldX * next; this.panY = anchorY - worldY * next; this.velocityX = 0; this.velocityY = 0;
  } clamp(contentWidth, contentHeight, viewportWidth, viewportHeight) {
    const limitX = Math.max(0, (contentWidth * this.zoom - viewportWidth) / 2);
    const limitY = Math.max(0, (contentHeight * this.zoom - viewportHeight) / 2);
    this.panX = clamp(this.panX, -limitX, limitX); this.panY = clamp(this.panY, -limitY, limitY); }
  step(dtMs) {
    const dt = clamp(Number(dtMs) / 1000 || 0, 0, 0.1); if (dt <= 0) return false;
    this.panX += this.velocityX * dt; this.panY += this.velocityY * dt; const decay = Math.exp(-12 * dt);
    this.velocityX *= decay; this.velocityY *= decay; if (Math.abs(this.velocityX) < 8) this.velocityX = 0;
    if (Math.abs(this.velocityY) < 8) this.velocityY = 0; return this.velocityX !== 0 || this.velocityY !== 0;
  } matrix() { return [this.zoom, 0, 0, this.zoom, this.panX, this.panY]; }
  reset() { this.zoom = 1; this.panX = 0; this.panY = 0; this.velocityX = 0; this.velocityY = 0; } free() { /* pure JS: nothing to release */ }
}

async function loadWasmModule(url) {
  try {
    const module = await import(url); if (typeof module.default === "function") await module.default();
    return typeof module.PageCamera === "function" ? module : null; } catch (error) {
    console.info("[manga-reader] WASM unavailable, using JS fallbacks:", error?.message ?? error); return null;
  } }

/**
 * 24 dp M3 icons for the reader chrome (U4-24: the HUD used text glyphs such as
 * `‹ › − + ⛶` at 16 px instead of icon-button icons). Rendered as inline SVG so
 * the worker/reader keeps its zero-dependency contract.
 */
const ICON_PATHS = {
  back: ["M15 5l-7 7 7 7"], previous: ["M15 5l-7 7 7 7"], next: ["M9 5l7 7-7 7"],
  zoomOut: ["M5 12h14"], zoomIn: ["M5 12h14", "M12 5v14"], caret: ["M7 10l5 5 5-5"],
  moon: ["M20 14.5A8.5 8.5 0 0 1 9.5 4 8.5 8.5 0 1 0 20 14.5z"],
  text: ["M8 5h8", "M12 5v14", "M9 19h6"],
  fullscreen: ["M4 9V4h5", "M20 9V4h-5", "M4 15v5h5", "M20 15v5h-5"],
  more: ["M6 12h.01", "M12 12h.01", "M18 12h.01"],
};
function svgMarkup(name) {
  const paths = ICON_PATHS[name] ?? [];
  return `<svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">${paths.map((data) => `<path d="${data}"></path>`).join("")}</svg>`;
}
const TEMPLATE = `
<div class="manga-reader" data-mode="single" data-direction="ltr" data-night="false">
  <div class="manga-reader__stage" role="region" aria-label="Page viewer" tabindex="0">
    <div class="manga-reader__layer"><canvas class="manga-reader__canvas" aria-label="Manga page"></canvas><div class="manga-reader__text-layer" hidden></div></div>
    <div class="manga-reader__tap-zone manga-reader__tap-zone--left" data-tap="left" aria-hidden="true"></div>
    <div class="manga-reader__tap-zone manga-reader__tap-zone--right" data-tap="right" aria-hidden="true"></div>
    <div class="manga-reader__tap-zone manga-reader__tap-zone--center" data-tap="center" aria-hidden="true"></div>
    <div class="manga-reader__status" role="status" aria-live="polite"><span class="manga-reader__prefetch" hidden>Prefetching…</span></div>
    <div class="manga-reader__hud">
      <header class="manga-reader__topbar">
        <a class="icon-button manga-reader__back" href="#" data-action="back" aria-label="Back to title" data-tooltip="Back to title">${svgMarkup("back")}</a>
        <h1 class="manga-reader__title">Reading</h1><span class="manga-reader__spacer"></span>
        <button class="icon-button" type="button" data-action="text-overlay" aria-pressed="false" aria-label="Toggle selectable text" data-tooltip="Selectable text">${svgMarkup("text")}</button>
        <button class="icon-button" type="button" data-action="night" aria-pressed="false" aria-label="Toggle night mode" data-tooltip="Night mode">${svgMarkup("moon")}</button>
        <button class="icon-button" type="button" data-action="menu" aria-label="Reading options" aria-haspopup="menu" aria-expanded="false" aria-controls="manga-reader-menu" data-tooltip="Reading options">${svgMarkup("more")}</button>
        <div class="rounded-menu manga-reader__menu" id="manga-reader-menu" popover role="menu" aria-label="Reading options">
          <button role="menuitem" type="button" data-menu-action="direction-ltr">Direction: Left to Right</button>
          <button role="menuitem" type="button" data-menu-action="direction-rtl">Direction: Right to Left</button>
          <button role="menuitem" type="button" data-menu-action="toggle-cover">Cover page alone</button>
          <button role="menuitem" type="button" data-menu-action="fit-0">Fit: Screen</button>
          <button role="menuitem" type="button" data-menu-action="fit-1">Fit: Width</button>
          <button role="menuitem" type="button" data-menu-action="fit-2">Fit: Height</button>
          <button role="menuitem" type="button" data-menu-action="fit-3">Fit: Original (1:1)</button>
          <button role="menuitem" type="button" data-menu-action="zoom-in">Zoom in</button>
          <button role="menuitem" type="button" data-menu-action="zoom-out">Zoom out</button>
          <button role="menuitem" type="button" data-menu-action="reset-view">Reset zoom</button>
          <button role="menuitem" type="button" data-menu-action="fullscreen">Fullscreen</button>
        </div>
      </header>
      <footer class="manga-reader__bottombar toolbar toolbar--vibrant" role="toolbar" aria-label="Reader controls">
        <button class="icon-button" type="button" data-action="prev" aria-label="Previous page" data-tooltip="Previous page">${svgMarkup("previous")}</button>
        <div class="manga-reader__progress"><input class="manga-reader__scrubber" type="range" min="0" max="0" step="1" value="0" aria-label="Page scrubber" /><button class="manga-reader__counter" type="button" data-action="jump-page" role="status" aria-live="polite" aria-atomic="true" aria-label="Jump to page" data-tooltip="Jump to page">1 / 1</button></div>
        <button class="icon-button" type="button" data-action="next" aria-label="Next page" data-tooltip="Next page">${svgMarkup("next")}</button>
        <div class="manga-reader__mode menu-owner"><div class="split-button split-button--tonal" data-size="s"><button class="split-button__main" type="button" data-action="mode-next"><span class="split-button__label">Single Page</span></button><button class="split-button__trigger" type="button" data-menu-trigger aria-expanded="false" aria-haspopup="menu" aria-controls="manga-reader-mode-menu" aria-label="Choose layout mode" data-tooltip="Choose layout mode">${svgMarkup("caret")}</button></div><div class="rounded-menu" id="manga-reader-mode-menu" popover role="menu" aria-label="Layout mode"><button role="menuitem" type="button" data-mode="single">Single Page</button><button role="menuitem" type="button" data-mode="double">Double Spread</button><button role="menuitem" type="button" data-mode="webtoon">Webtoon Vertical</button></div></div>
        <button class="icon-button" type="button" data-action="zoom-out" aria-label="Zoom out" data-tooltip="Zoom out">${svgMarkup("zoomOut")}</button>
        <button class="icon-button" type="button" data-action="zoom-in" aria-label="Zoom in" data-tooltip="Zoom in">${svgMarkup("zoomIn")}</button>
        <button class="icon-button" type="button" data-action="fullscreen" aria-label="Toggle fullscreen" data-tooltip="Toggle fullscreen">${svgMarkup("fullscreen")}</button>
      </footer>
    </div>
  </div>
</div>`;
/**
 * Mounts the fixed-page reader inside `options.root`.
 *
 * @param {{root: HTMLElement, workId: string|number, apiBase?: string,
 *   work?: object, initialPage?: number, mode?: string|number,
 *   direction?: string|number, coverAlone?: boolean, night?: boolean,
 *   memoryCeilingBytes?: number, workerUrl?: string|URL, wasmUrl?: string,
 *   forceFallback?: boolean, noWasm?: boolean, pageCount?: number,
 *   onProgress?: Function, keyboard?: boolean, signal?: AbortSignal}} options
 * `apiBase` addresses the media/text routes; work metadata and progress go
 * through the shared `api.js` layer (`/api/v1`) like the rest of the shell.
 * @returns {Promise<object>} controller with `destroy()`
 */
export async function mountMangaReader(options = {}) {
  const root = options.root; if (!(root instanceof Element)) throw new TypeError("mountMangaReader: root element is required");
  const workId = options.workId ?? options.work?.id; if (workId === undefined || workId === null || workId === "") {
    throw new TypeError("mountMangaReader: workId is required"); }
  const apiBase = String(options.apiBase ?? "/api/v1"); const work = options.work ?? (await api.works.get(workId, { signal: options.signal }));
  if (!work) throw new Error("mountMangaReader: work not found"); const pageCount = Math.max(1, Number(options.pageCount ?? work.pageCount) || 1);
  const rawInitial = options.initialPage === "last" ? pageCount - 1 : (options.initialPage ?? work.progress?.pageIdx ?? 0);
  const initial = clamp(Number(rawInitial) || 0, 0, pageCount - 1);
  const template = document.createElement("template"); template.innerHTML = TEMPLATE.trim();
  const element = template.content.firstElementChild; if (!element) throw new Error("mountMangaReader: template failed");
  root.replaceChildren(element); const $ = (selector) => element.querySelector(selector);
  const stage = $(".manga-reader__stage"); const layer = $(".manga-reader__layer");
  const canvas = $(".manga-reader__canvas"); const textLayer = $(".manga-reader__text-layer");
  const scrubber = $(".manga-reader__scrubber"); const counter = $(".manga-reader__counter");
  const title = $(".manga-reader__title"); const prefetchBadge = $(".manga-reader__prefetch");
  const modeLabel = $(".split-button__label"); const modeMainButton = $(".split-button__main"); title.textContent = work.title ?? "Reader";
  const backLink = $(".manga-reader__back"); backLink.href = `/works/${encodeURIComponent(String(workId))}`;
  const view = {
    page: initial, pageCount, mode: modeValue(options.mode ?? "single"),
    direction: directionValue(options.direction ?? (work.format === "pdf" ? "ltr" : "ltr")), coverAlone: Boolean(options.coverAlone),
    night: Boolean(options.night), hudVisible: true, textOverlay: false, zoom: 1,
    panX: 0, panY: 0, spread: { read: [initial], visualLeft: initial, visualRight: null }, worker: {
      ready: false, offscreen: false, wasm: false, status: null,
      error: null, }, generation: 0, destroyed: false,
    progressTimer: 0, hudTimer: 0, lastProgressKey: "", prefetchedPages: [],
    frameLayout: [], layoutByPage: new Map(), textPayload: null,
    progressDirty: false, progressRetryTimer: 0,
  }; let wasm = options.noWasm ? null : await loadWasmModule(options.wasmUrl ?? "/wasm/luthesca_wasm.js");
  let camera = null; const ensureCamera = () => {
    if (!camera) {
      try {
        camera = wasm?.PageCamera ? new wasm.PageCamera() : new JsCamera(); } catch {
        camera = new JsCamera(); }
    } return camera;
  }; const workerUrl = options.workerUrl ?? new URL("./worker.js", import.meta.url).href;
  let worker = null; const pendingAcks = new Map();
  let ackSequence = 0; let mainContext = null;
  const send = (type, payload = {}, transfer) => {
    if (!worker) return false; try {
      worker.postMessage({ type, ...payload }, transfer ?? []); return true;
    } catch (error) {
      console.warn("[manga-reader] postMessage failed:", error?.message ?? error); return false; }
  }; const requestWorker = (type, payload = {}) => {
    if (!worker) return Promise.resolve(null); ackSequence += 1;
    const requestId = ackSequence; return new Promise((resolve) => {
      const timer = setTimeout(() => {
        pendingAcks.delete(requestId); resolve(null);
      }, 2500); pendingAcks.set(requestId, (message) => {
        clearTimeout(timer); resolve(message);
      }); send(type, { ...payload, requestId });
    }); };
  const drawFallbackFrame = (message) => {
    if (view.worker.offscreen) return; if (!mainContext) {
      mainContext = canvas.getContext("2d"); if (!mainContext) return;
    } const width = Math.max(1, Math.round(stage.clientWidth * devicePixelRatio));
    const height = Math.max(1, Math.round(stage.clientHeight * devicePixelRatio)); if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height; mainContext.setTransform(devicePixelRatio, 0, 0, devicePixelRatio, 0, 0);
    mainContext.clearRect(0, 0, stage.clientWidth, stage.clientHeight);
    mainContext.fillStyle = getComputedStyle(stage).getPropertyValue("--manga-stage-bg") || "#101014";
    mainContext.fillRect(0, 0, stage.clientWidth, stage.clientHeight); for (const entry of message.layout ?? []) {
      if (!entry.bitmap) continue; const { source, dest } = entry;
      mainContext.drawImage(entry.bitmap, source.sx, source.sy, source.sw, source.sh, dest.x, dest.y, dest.width, dest.height);
      try { entry.bitmap.close(); } catch { /* clone already closed */ }
    } canvas.dataset.rendered = String(message.page);
  }; const onWorkerMessage = (event) => {
    const message = event.data; if (!message || typeof message !== "object") return;
    if (message.requestId && pendingAcks.has(message.requestId)) {
      const resolve = pendingAcks.get(message.requestId); pendingAcks.delete(message.requestId);
      resolve(message); }
    switch (message.type) {
      case "ready":
        view.worker.ready = true; view.worker.offscreen = Boolean(message.offscreen);
        view.worker.wasm = Boolean(message.wasm); element.dataset.offscreen = String(Boolean(message.offscreen));
        element.dataset.wasm = String(Boolean(message.wasm)); updateNightEffect(); applyCameraTransform();
        break; case "frame":
        if (message.generation !== undefined && message.generation < view.generation) return; view.worker.offscreen = Boolean(message.offscreen);
        if (Array.isArray(message.layout) && message.layout.length) {
          view.frameLayout = message.layout.map(({ bitmap, ...rest }) => rest);
          view.layoutByPage = new Map(view.frameLayout.map((entry) => [entry.page, entry]));
          positionTextOverlay(); }
        if (Number.isFinite(message.page)) view.page = message.page; if (Array.isArray(message.spread) && message.spread.length) {
          view.spread = normalizeSpread(message.spread); }
        if (!message.offscreen) drawFallbackFrame(message); updateHud();
        applyCameraTransform(); void maybeLoadTextOverlay();
        break; case "status":
        view.worker.status = message; view.prefetchedPages = Array.isArray(message.resident) ? message.resident.slice() : [];
        updatePrefetchBadge(); break;
      case "error":
        view.worker.error = message.message ?? "worker error"; console.warn("[manga-reader] worker:", view.worker.error);
        break; default:
        break; }
  }; const startWorker = () => {
    try {
      worker = new Worker(workerUrl, { type: "module" }); } catch (error) {
      console.warn("[manga-reader] Web Worker unavailable:", error?.message ?? error); worker = null;
      return; }
    worker.addEventListener("message", onWorkerMessage); worker.addEventListener("error", (error) => {
      view.worker.error = error?.message ?? "worker crashed"; console.warn("[manga-reader] worker error:", view.worker.error);
    }); const useOffscreen = !options.forceFallback &&
      typeof canvas.transferControlToOffscreen === "function" &&
      typeof OffscreenCanvas === "function"; let offscreen = null;
    if (useOffscreen) {
      try {
        offscreen = canvas.transferControlToOffscreen(); } catch {
        offscreen = null; }
    } view.worker.offscreen = Boolean(offscreen);
    send("init", {
      workId, workVersion: work.fsMtimeNs ?? work.fs_mtime_ns ?? null, apiBase,
      pageCount, page: view.page, mode: view.mode, direction: view.direction,
      coverAlone: view.coverAlone, dpr: devicePixelRatio || 1,
      width: stage.clientWidth || window.innerWidth, height: stage.clientHeight || window.innerHeight,
      canvas: offscreen, ceilingBytes: Number(options.memoryCeilingBytes) > 0 ? Number(options.memoryCeilingBytes) : DEFAULT_CEILING_BYTES,
      night: { enabled: view.night, strength: 0.55, warmth: 0.6 }, crop: Boolean(options.crop),
      forceFallback: Boolean(options.forceFallback), stageColor: getComputedStyle(stage).getPropertyValue("--manga-stage-bg").trim() || "#101014",
      wasmUrl: options.wasmUrl ?? "/wasm/luthesca_wasm.js", }, offscreen ? [offscreen] : []);
  }; const progressPayload = () => ({
    chapter_idx: 1, page_idx: view.page, block_idx: 0, char_offset: 0,
    pct: (view.page + 1) / Math.max(1, view.pageCount), completed: view.page >= view.pageCount - 1, });
  const scheduleProgressRetry = () => {
    if (view.progressRetryTimer) return;
    view.progressRetryTimer = setTimeout(() => {
      view.progressRetryTimer = 0; if (view.progressDirty && !view.destroyed) void flushProgress(false);
    }, 5000);
  };
  const flushProgress = async (beacon = false) => {
    const payload = progressPayload(); const key = JSON.stringify(payload);
    view.lastProgressKey = key; if (beacon) {
      try { api.sendProgressBeacon(workId, payload); } catch { /* best effort */ } return;
    } try {
      await api.progress.put(workId, payload); view.progressDirty = false;
      if (typeof options.onProgress === "function") options.onProgress(payload);
    } catch (error) {
      if (error?.status === 401) { view.progressDirty = false; return; }
      view.progressDirty = true; scheduleProgressRetry();
      console.info("[manga-reader] progress not saved:", error?.message ?? error);
    } };
  const queueProgress = () => {
    view.progressDirty = true; clearTimeout(view.progressTimer); view.progressTimer = setTimeout(() => {
      view.progressTimer = 0; if (JSON.stringify(progressPayload()) === view.lastProgressKey) return;
      void flushProgress(false); }, PROGRESS_DEBOUNCE_MS);
  }; const hudElement = $(".manga-reader__hud");
  /**
   * U6-06: the auto-hidden HUD was opacity-only, leaving 11 controls tabbable
   * and exposed to assistive tech. Mirror visibility into `inert` +
   * `aria-hidden` so hidden chrome leaves both the tab order and the AX tree.
   */
  const syncHudInert = () => {
    const hidden = !view.hudVisible;
    element.classList.toggle("manga-reader--hud-hidden", hidden);
    if (!hudElement) return;
    hudElement.toggleAttribute("inert", hidden);
    hudElement.setAttribute("aria-hidden", String(hidden));
    if (hidden && hudElement.contains(document.activeElement)) stage.focus();
  };
  const updateHud = () => {
    element.dataset.mode = MODE_BY_VALUE.get(view.mode)?.id ?? "single"; element.dataset.direction = view.direction === 1 ? "rtl" : "ltr";
    element.dataset.coverAlone = String(view.coverAlone); element.dataset.night = String(view.night);
    element.dataset.page = String(view.page); syncHudInert();
    const mode = MODE_BY_VALUE.get(view.mode) ?? READER_MODES[0]; modeLabel.textContent = mode.label;
    modeMainButton.setAttribute("aria-label", `Layout mode: ${mode.label}. Activate to cycle.`);
    counter.textContent = `${view.page + 1} / ${view.pageCount}`; scrubber.max = String(Math.max(0, view.pageCount - 1));
    scrubber.value = String(view.page); scrubber.setAttribute("aria-valuetext", `Page ${view.page + 1} of ${view.pageCount}`);
    canvas.setAttribute("aria-label", `Page ${view.page + 1} of ${view.pageCount}`); const nightButton = $('[data-action="night"]');
    nightButton.setAttribute("aria-pressed", String(view.night)); const textButton = $('[data-action="text-overlay"]');
    textButton.setAttribute("aria-pressed", String(view.textOverlay)); title.textContent = work.title ?? "Reader";
    backLink.href = `/works/${encodeURIComponent(String(workId))}`; element.classList.toggle("manga-reader--rtl", view.direction === 1);
  }; const updatePrefetchBadge = () => {
    const status = view.worker.status; if (!status || !view.worker.ready) {
      prefetchBadge.hidden = true; return;
    } const used = Number(status.usedBytes) || 0;
    const resident = Array.isArray(status.resident) ? status.resident.length : 0; prefetchBadge.hidden = false;
    prefetchBadge.textContent = `Prefetch ${resident} pages · ${(used / (1024 * 1024)).toFixed(1)} MiB`;
    prefetchBadge.title = `Ring window ${(status.window ?? []).join(", ")}`; };
  const showHud = (visible) => {
    view.hudVisible = Boolean(visible); syncHudInert();
    if (view.hudVisible) armHudIdle(); };
  const armHudIdle = () => {
    clearTimeout(view.hudTimer); view.hudTimer = setTimeout(() => {
      if (view.hudVisible) showHud(false); }, HUD_IDLE_MS);
  }; const stageRect = () => stage.getBoundingClientRect();
  let zoomHdTimer = 0;
  let zoomHdActive = false;
  const scheduleZoomHd = (scale) => {
    clearTimeout(zoomHdTimer);
    if (scale <= 1.05) {
      if (zoomHdActive) {
        zoomHdActive = false;
        send("set_zoom_hd", { active: false });
      }
      return;
    }
    if (scale > 1.35) {
      zoomHdTimer = setTimeout(() => {
        if (!view.destroyed && view.zoom > 1.35) {
          zoomHdActive = true;
          send("set_zoom_hd", { active: true, zoom: view.zoom });
        }
      }, 150);
    }
  };
  const applyCameraTransform = () => {
    const currentCamera = ensureCamera(); const rect = stageRect();
    currentCamera.clamp(rect.width || 1, rect.height || 1, rect.width || 1, rect.height || 1); const matrix = currentCamera.matrix();
    const scale = matrix[0]; layer.style.transform = `matrix(${matrix[0]}, ${matrix[1]}, ${matrix[2]}, ${matrix[3]}, ${matrix[4]}, ${matrix[5]})`;
    layer.classList.toggle("manga-reader__layer--zoomed", scale > 1.001); element.dataset.zoom = scale.toFixed(2);
    view.zoom = scale; view.panX = matrix[4];
    view.panY = matrix[5];
    scheduleZoomHd(scale);
  };
  let animationFrame = 0; const animateCamera = () => {
    if (view.destroyed) return; const currentCamera = ensureCamera();
    const animating = currentCamera.step(1000 / 60); applyCameraTransform();
    if (animating) animationFrame = requestAnimationFrame(animateCamera); else animationFrame = 0;
  }; const kickCamera = () => {
    if (!animationFrame) animationFrame = requestAnimationFrame(animateCamera); };
  const zoomBy = (factor) => {
    const rect = stageRect(); ensureCamera().zoom_at(factor, 0, 0);
    applyCameraTransform(); if (rect.width) kickCamera();
  }; const normalizeSpread = (pages) => {
    const read = [...pages].map(Number).filter((page) => Number.isFinite(page)); const rtl = view.direction === 1;
    if (read.length > 1) {
      return rtl
        ? { read, visualLeft: read[1], visualRight: read[0] } : { read, visualLeft: read[0], visualRight: read[1] };
    } const solo = read[0] ?? view.page;
    return rtl
      ? { read: [solo], visualLeft: null, visualRight: solo } : { read: [solo], visualLeft: solo, visualRight: null };
  }; const isRtl = () => view.direction === 1;
  const goToPage = (page, { silent = false } = {}) => {
    if (view.destroyed) return false; const next = clamp(Math.trunc(Number(page) || 0), 0, view.pageCount - 1);
    view.page = next; view.generation += 1;
    const mode = MODE_BY_VALUE.get(view.mode) ?? READER_MODES[0];
    send("seek", { page: view.page, generation: view.generation, mode, direction: view.direction, coverAlone: view.coverAlone });
    const fallback = normalizeSpread(
      view.mode === 1
        ? spreadPair(view.page) : [view.page], );
    view.spread = fallback; updateHud();
    if (view.textOverlay) {
      clearTextOverlay(); void maybeLoadTextOverlay();
    } queueProgress(); neighborNav?.maybePrefetchNextWork();
    if (!silent) armHudIdle(); return true;
  }; const spreadPair = (page) => {
    const count = view.pageCount; if (view.mode !== 1 || view.direction === 2) return [page];
    if (view.coverAlone && page === 0) return [0]; const offset = view.coverAlone ? 1 : 0;
    if (page < offset) return [page]; const pairStart = offset + Math.floor((page - offset) / 2) * 2;
    const partner = pairStart + 1; return partner < count ? [pairStart, partner] : [page];
  }; const nextPage = () => {
    const pages = view.spread.read?.length ? view.spread.read : [view.page];
    const maxPage = Math.max(...pages);
    if (maxPage >= view.pageCount - 1) {
      if (neighborNav?.hasNext()) return neighborNav.navigate(1);
      return goToPage(view.pageCount - 1);
    }
    if (view.mode === 2 && webtoon) { webtoon.scrollToPage(maxPage + 1); return true; }
    return goToPage(Math.min(view.pageCount - 1, maxPage + 1)); };
  const previousPage = () => {
    const pages = view.spread.read?.length ? view.spread.read : [view.page];
    const minPage = Math.min(...pages);
    if (minPage <= 0) return neighborNav?.hasPrev() ? neighborNav.navigate(-1, { fromEnd: true }) : goToPage(0);
    if (view.mode === 2 && webtoon && minPage > 0) { webtoon.scrollToPage(minPage - 1); return true; }
    return goToPage(Math.max(0, minPage - 1)); };
  let overlayRequest = 0; let overlayLoadedPage = -1;
  const textUrl = (page) => `${apiBase.replace(/\/$/, "")}/works/${encodeURIComponent(String(workId))}/pages/${page}/text`;
  const clearTextOverlay = () => {
    textLayer.replaceChildren(); textLayer.hidden = true; view.textPayload = null;
    overlayLoadedPage = -1; element.classList.remove("manga-reader--text-overlay");
  };
  const positionTextOverlay = () => {
    const payload = view.textPayload;
    if (!payload) return;
    const entry = view.layoutByPage.get(payload.page);
    if (!entry || !entry.source || !entry.dest) { textLayer.hidden = true; return; }
    const pageWidth = payload.pageWidth || 1;
    const pageHeight = payload.pageHeight || 1;
    const bitmapScaleX = (entry.bitmapWidth || pageWidth) / pageWidth;
    const bitmapScaleY = (entry.bitmapHeight || pageHeight) / pageHeight;
    const cssScale = entry.dest.width / Math.max(1, entry.source.sw);
    const offsetX = entry.dest.x - entry.source.sx * cssScale;
    const offsetY = entry.dest.y - entry.source.sy * cssScale;
    for (const span of textLayer.children) {
      const box = payload.boxes[Number(span.dataset.index)];
      if (!box) continue;
      const left = offsetX + (Number(box.x) || 0) * bitmapScaleX * cssScale;
      const top = offsetY + (Number(box.y) || 0) * bitmapScaleY * cssScale;
      const width = Math.max(1, (Number(box.w) || 0) * bitmapScaleX * cssScale);
      const height = Math.max(1, (Number(box.h) || 0) * bitmapScaleY * cssScale);
      span.style.left = `${left}px`; span.style.top = `${top}px`;
      span.style.width = `${width}px`; span.style.height = `${height}px`;
      span.style.fontSize = `${Math.max(8, height)}px`;
    }
    textLayer.hidden = false;
  };
  const maybeLoadTextOverlay = async () => {
    if (!view.textOverlay || view.page === overlayLoadedPage) return; const page = view.page;
    const request = ++overlayRequest; try {
      const response = await fetch(textUrl(page), { credentials: "same-origin", headers: { Accept: "application/json" } });
      if (!response.ok) { textLayer.hidden = true; return; }
      const payload = await response.json();
      if (request !== overlayRequest || view.destroyed || view.page !== page) return;
      const boxes = Array.isArray(payload?.boxes) ? payload.boxes : [];
      if (!boxes.length) { textLayer.hidden = true; return; }
      view.textPayload = { page, pageWidth: Number(payload?.page_width) || 1, pageHeight: Number(payload?.page_height) || 1, boxes };
      const fragment = document.createDocumentFragment();
      boxes.forEach((box, index) => {
        const span = document.createElement("span");
        span.className = "manga-reader__text-box"; span.dataset.index = String(index);
        span.textContent = String(box.text ?? ""); fragment.append(span);
      });
      textLayer.replaceChildren(fragment);
      overlayLoadedPage = page; element.classList.add("manga-reader--text-overlay");
      positionTextOverlay();
    } catch (error) {
      console.info("[manga-reader] text overlay unavailable:", error?.message ?? error); textLayer.hidden = true;
    } };
  const setTextOverlay = (visible) => {
    view.textOverlay = Boolean(visible); if (!view.textOverlay) clearTextOverlay();
    updateHud(); if (view.textOverlay) void maybeLoadTextOverlay();
  };
  let webtoon = null;
  let manifestPages = [];
  let neighborNav = null;
  const syncWebtoonMode = () => {
    const isWebtoon = view.mode === 2;
    element.classList.toggle("manga-reader--webtoon", isWebtoon);
    if (isWebtoon && !webtoon) {
      webtoon = new WebtoonScroller({
        stage, apiBase, workId, workVersion: work.fsMtimeNs ?? work.fs_mtime_ns ?? null,
        pageCount: view.pageCount, pages: manifestPages, initialPage: view.page,
        onPageChange: (idx) => {
          view.page = idx; updateHud(); queueProgress();
          neighborNav?.maybePrefetchNextWork(); neighborNav?.syncWebtoonBottom();
        },
        onScroll: () => neighborNav?.syncWebtoonBottom(),
      });
    } else if (!isWebtoon && webtoon) {
      webtoon.destroy(); webtoon = null;
    }
  };
  const setMode = (mode) => {
    view.mode = modeValue(mode); send("set_mode", { mode: view.mode });
    syncWebtoonMode();
    view.spread = normalizeSpread(spreadPair(view.page)); updateHud();
    send("render", { page: view.page }); return view.mode;
  }; const setDirection = (direction) => {
    view.direction = directionValue(direction); send("set_direction", { direction: view.direction });
    view.spread = normalizeSpread(spreadPair(view.page)); updateHud();
    send("render", { page: view.page }); };
  const setCoverAlone = (flag) => {
    view.coverAlone = Boolean(flag); send("set_cover_alone", { coverAlone: view.coverAlone });
    view.spread = normalizeSpread(spreadPair(view.page)); updateHud();
    send("render", { page: view.page }); };
  const updateNightEffect = () => {
    // The worker grades pages with the WASM NightLut when it renders offscreen;
    // the CSS filter is only the fallback approximation (main-thread canvas or
    // a missing WASM engine), so night grading is never applied twice.
    const cssFilter = view.night && (!view.worker.offscreen || !view.worker.wasm);
    layer.classList.toggle("manga-reader__layer--night", cssFilter);
    canvas.classList.toggle("manga-reader__canvas--night", cssFilter);
  };
  const setNightMode = (enabled) => {
    view.night = Boolean(enabled); send("set_night", { enabled: view.night, strength: 0.55, warmth: 0.6 });
    updateNightEffect(); updateHud();
  }; const resetView = () => {
    ensureCamera().reset(); applyCameraTransform();
  }; const toggleFullscreen = async () => {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await (element.requestFullscreen?.({ navigationUI: "hide" }) ?? Promise.resolve()); } catch {
      showHud(!view.hudVisible); }
  }; const toggleHud = () => showHud(!view.hudVisible);
  /** Resolves the control that owns a popover (`aria-controls`), for focus return. */
  const menuTriggerOf = (menu) => menu ? element.querySelector(`[aria-controls="${menu.id}"]`) : null;
  const syncMenuExpanded = (menu, expanded) => {
    const trigger = menuTriggerOf(menu);
    if (trigger) trigger.setAttribute("aria-expanded", String(expanded));
  };
  const closeMenus = ({ restoreFocus = false } = {}) => {
    for (const menu of element.querySelectorAll(".rounded-menu")) {
      const trigger = menuTriggerOf(menu);
      if (menu.matches(":popover-open")) {
        try { menu.hidePopover?.(); } catch { /* not open */ }
        if (restoreFocus && trigger) trigger.focus();
      }
      syncMenuExpanded(menu, false);
    }
  };
  /**
   * U6-18: the manga popovers used to open with focus left on the trigger and
   * no arrow navigation. Move focus into the menu, support Up/Down/Home/End +
   * j/k, and return focus to the trigger on Escape/selection.
   */
  const openMenu = (trigger, menu) => {
    if (!menu) return; try { menu.showPopover?.(); } catch { /* older engine */ }
    syncMenuExpanded(menu, true); armHudIdle();
    const items = [...menu.querySelectorAll('[role="menuitem"]')].filter((item) => !item.disabled);
    requestAnimationFrame(() => items[0]?.focus());
  };
  const onMenuKeyDown = (event) => {
    const menu = event.currentTarget; const trigger = menuTriggerOf(menu);
    const items = [...menu.querySelectorAll('[role="menuitem"]')].filter((item) => !item.disabled);
    if (!items.length) return;
    const index = items.indexOf(document.activeElement);
    const focus = (next) => { event.preventDefault(); event.stopPropagation(); items[next]?.focus(); };
    if (event.key === "ArrowDown" || event.key === "j") return focus((index + 1 + items.length) % items.length);
    if (event.key === "ArrowUp" || event.key === "k") return focus((index - 1 + items.length) % items.length);
    if (event.key === "Home") return focus(0);
    if (event.key === "End") return focus(items.length - 1);
    if (event.key === "Escape") {
      event.preventDefault(); event.stopPropagation();
      try { menu.hidePopover?.(); } catch { /* already closed */ }
      syncMenuExpanded(menu, false); trigger?.focus(); armHudIdle();
    }
  };
  const wireMenus = () => {
    for (const menu of element.querySelectorAll(".rounded-menu")) {
      menu.addEventListener("keydown", onMenuKeyDown);
      menu.addEventListener("toggle", (event) => syncMenuExpanded(menu, event.newState === "open"));
    }
  };
  const selectMenuAction = (action) => {
    if (action === "direction-ltr") setDirection(0);
    if (action === "direction-rtl") setDirection(1);
    if (action === "toggle-cover") setCoverAlone(!view.coverAlone);
    if (action === "fit-0") send("set_fit_mode", { fitMode: 0 });
    if (action === "fit-1") send("set_fit_mode", { fitMode: 1 });
    if (action === "fit-2") send("set_fit_mode", { fitMode: 2 });
    if (action === "fit-3") send("set_fit_mode", { fitMode: 3 });
    if (action === "zoom-in") zoomBy(1.35);
    if (action === "zoom-out") zoomBy(1 / 1.35);
    if (action === "reset-view") resetView();
    if (action === "fullscreen") void toggleFullscreen();
  };
  const handleTapZone = (zone) => {
    if (zone === "center") toggleHud();
    else if (zone === "left" || zone === "right") {
      const forward = (zone === "right") !== isRtl();
      if (forward) nextPage(); else previousPage();
    }
    armHudIdle();
  };
  const onRootClick = (event) => {
    const target = event.target instanceof Element ? event.target : null; if (!target) return;
    const menuItem = target.closest("[data-menu-action]"); if (menuItem) {
      event.preventDefault(); selectMenuAction(menuItem.dataset.menuAction); closeMenus(); return; }
    // U6-01: `[data-mode]` must only match the mode-menu options — the reader
    // root itself carries `data-mode` and used to swallow every HUD click.
    const modeItem = target.closest(".rounded-menu button[data-mode]"); if (modeItem) {
      event.preventDefault(); setMode(modeItem.dataset.mode);
      closeMenus(); return;
    } const tapZone = target.closest("[data-tap]") ??
      (target.closest(".manga-reader__tap-zone") ? { dataset: { tap: target.closest(".manga-reader__tap-zone").dataset.tap } } : null);
    if (tapZone && !target.closest(".manga-reader__hud")) {
      if (performance.now() < suppressTapClickUntil) return; event.preventDefault();
      handleTapZone(tapZone.dataset?.tap); return;
    } const trigger = target.closest("[data-menu-trigger]");
    if (trigger) {
      event.preventDefault();
      const menu = document.getElementById(trigger.getAttribute("aria-controls"));
      if (trigger.getAttribute("aria-expanded") === "true") closeMenus({ restoreFocus: true });
      else openMenu(trigger, menu);
      return;
    } const action = target.closest("[data-action]");
    if (!action || action.dataset.action === "back") return;
    event.preventDefault();
    switch (action.dataset.action) {
      case "prev": previousPage(); break; case "next": nextPage(); break;
      case "jump-page": openJumpToPageDialog({ currentPage: view.page + 1, pageCount: view.pageCount, onJump: (p) => { if (view.mode === 2 && webtoon) webtoon.scrollToPage(p - 1); else goToPage(p - 1); } }); break;
      case "night": setNightMode(!view.night); break; case "text-overlay": setTextOverlay(!view.textOverlay); break;
      case "mode-next": setMode((view.mode + 1) % 3); break; case "zoom-in": zoomBy(1.35); break;
      case "zoom-out": zoomBy(1 / 1.35); break; case "fullscreen": void toggleFullscreen(); break;
      case "menu": {
        const menu = document.getElementById("manga-reader-menu");
        const triggerButton = element.querySelector('[data-action="menu"]');
        if (triggerButton.getAttribute("aria-expanded") === "true") { closeMenus({ restoreFocus: true }); break; } openMenu(triggerButton, menu);
        break; }
      case "back": break; // anchor navigates normally
      default: break; }
    armHudIdle(); };
  const onScrubberInput = () => {
    const page = clamp(Number(scrubber.value) || 0, 0, view.pageCount - 1); if (page !== view.page) goToPage(page);
  }; const onKeyDown = (event) => {
    if (event.defaultPrevented || event.altKey || event.metaKey || event.ctrlKey) return; const target = event.target;
    if (target instanceof HTMLElement && (target.matches("input, textarea, select, [contenteditable]") || target.closest(".rounded-menu"))) {
      if (!["Escape"].includes(event.key)) return; }
    const key = event.key; const handled = (fn) => {
      event.preventDefault(); fn();
      armHudIdle(); };
    if (key === "ArrowRight") return handled(() => (isRtl() ? previousPage() : nextPage()));
    if (key === "ArrowLeft") return handled(() => (isRtl() ? nextPage() : previousPage()));
    if (key === "l" || key === "ArrowDown" || key === "j") return handled(nextPage);
    if (key === "h" || key === "ArrowUp" || key === "k") return handled(previousPage);
    if (key === " ") return handled(() => (event.shiftKey ? previousPage() : nextPage()));
    if (key === "d" || key === "D") return handled(() => setMode(view.mode === 1 ? "single" : "double"));
    if (key === "w" || key === "W") return handled(() => setMode(view.mode === 2 ? "single" : "webtoon"));
    if (key === "t" || key === "T") return handled(() => setNightMode(!view.night)); if (key === "f" || key === "F") return handled(toggleHud);
    if (key === "+" || key === "=") return handled(() => zoomBy(1.35)); if (key === "-" || key === "_") return handled(() => zoomBy(1 / 1.35));
    if (key === "0") return handled(resetView); if (key === "Home") return handled(() => goToPage(0));
    if (key === "End") return handled(() => goToPage(view.pageCount - 1));
    if (key === "Escape") {
      return handled(() => {
        const openMenuElement = element.querySelector(".rounded-menu:popover-open");
        if (openMenuElement) { closeMenus({ restoreFocus: true }); return; }
        showHud(false);
      });
    } if (key === "[" || key === "]") {
      return handled(() => neighborNav?.navigate(key === "[" ? -1 : 1));
    } };
  const onPageHide = () => {
    if (view.progressTimer) { clearTimeout(view.progressTimer); view.progressTimer = 0; } void flushProgress(true);
  }; const onResize = () => {
    send("layout", { width: Math.max(1, Math.round(stage.clientWidth || window.innerWidth)), height: Math.max(1, Math.round(stage.clientHeight || window.innerHeight)), dpr: devicePixelRatio || 1 });
    if (view.textOverlay) void maybeLoadTextOverlay(); applyCameraTransform();
  }; const onVisibility = () => {
    if (document.visibilityState === "hidden") onPageHide(); };
  const pointers = new Map(); let panStart = null;
  let pinchStart = null; let suppressTapClickUntil = 0;
  const pointerDistance = () => {
    const values = [...pointers.values()]; if (values.length < 2) return 0;
    return Math.hypot(values[0].x - values[1].x, values[0].y - values[1].y); };
  const onPointerDown = (event) => {
    if (event.target instanceof Element && event.target.closest(".manga-reader__hud")) return;
    if (view.textOverlay && event.target instanceof Element && event.target.closest(".manga-reader__text-box")) return;
    pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pointers.size === 2) { neighborNav?.handlePointerCancel(); pinchStart = { distance: pointerDistance(), zoom: ensureCamera().zoom }; }
    if (pointers.size === 1) { neighborNav?.handlePointerDown(event); panStart = { x: event.clientX, y: event.clientY, panX: view.panX, panY: view.panY, moved: false, tap: event.target instanceof Element ? (event.target.closest("[data-tap]")?.dataset?.tap ?? null) : null }; } };
  const onPointerMove = (event) => {
    if (!pointers.has(event.pointerId)) return; pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
    if (pointers.size >= 2 && pinchStart) {
      const distance = pointerDistance(); if (pinchStart.distance > 0 && distance > 0) {
        const factor = 1 + (distance - pinchStart.distance) * PINCH_SENSITIVITY / pinchStart.zoom; ensureCamera().set_zoom(pinchStart.zoom);
        ensureCamera().zoom_at(factor, 0, 0); applyCameraTransform();
      } return;
    } if (!panStart) return;
    if (neighborNav?.handlePointerMove(event, { isUnzoomed: ensureCamera().zoom <= 1.001 })) { panStart.moved = true; return; }
    const dx = event.clientX - panStart.x; const dy = event.clientY - panStart.y;
    if (Math.abs(dx) + Math.abs(dy) > 3) panStart.moved = true; ensureCamera().set_pan(panStart.panX + dx, panStart.panY + dy);
    applyCameraTransform(); };
  const onPointerUp = (event) => {
    const wasPan = panStart; pointers.delete(event.pointerId);
    if (pointers.size < 2) pinchStart = null; if (!wasPan) return;
    panStart = null;
    if (event.type === "pointercancel") { neighborNav?.handlePointerCancel(); return; }
    if (neighborNav?.handlePointerUp(event)) { suppressTapClickUntil = performance.now() + 350; return; }
    const dx = event.clientX - wasPan.x; const dy = event.clientY - wasPan.y;
    if (ensureCamera().zoom <= 1.001 && Math.abs(dx) > SWIPE_THRESHOLD_PX && Math.abs(dx) > Math.abs(dy)) {
      suppressTapClickUntil = performance.now() + 350; const forward = (dx < 0) !== isRtl();
      if (forward) nextPage(); else previousPage();
      return; }
    if (Math.abs(dx) + Math.abs(dy) > 3) {
      suppressTapClickUntil = performance.now() + 350;
      if (!prefersReducedMotion()) { ensureCamera().fling(dx * 8, dy * 8); kickCamera(); }
      return; }
    if (wasPan.tap) {
      suppressTapClickUntil = performance.now() + 350; handleTapZone(wasPan.tap); return; }
  }; const onWheel = (event) => {
    if (!event.ctrlKey && ensureCamera().zoom <= 1.001) {
      if (neighborNav?.handleUnzoomedWheel(event)) armHudIdle();
      return;
    } event.preventDefault();
    if (event.ctrlKey) {
      ensureCamera().zoom_at(1 - clamp(event.deltaY, -120, 120) * 0.002, 0, 0); } else {
      ensureCamera().pan_by(-event.deltaX, -event.deltaY); }
    applyCameraTransform(); };
  const onDoubleClick = () => {
    if (ensureCamera().zoom > 1.001) resetView(); else { ensureCamera().set_zoom(2); applyCameraTransform(); }
  }; element.addEventListener("click", onRootClick);
  scrubber.addEventListener("input", onScrubberInput); stage.addEventListener("pointerdown", onPointerDown);
  stage.addEventListener("pointermove", onPointerMove); stage.addEventListener("pointerup", onPointerUp);
  stage.addEventListener("pointercancel", onPointerUp); stage.addEventListener("wheel", onWheel, { passive: false });
  stage.addEventListener("dblclick", onDoubleClick); window.addEventListener("resize", onResize);
  const stageObserver = typeof ResizeObserver === "function" ? new ResizeObserver(onResize) : null;
  stageObserver?.observe(stage); window.visualViewport?.addEventListener("resize", onResize);
  if (root.classList.contains("reader-mount--pages")) document.documentElement.classList.add("manga-reader-open");
  const onOnline = () => { if (view.progressDirty && !view.destroyed) void flushProgress(false); };
  window.addEventListener("online", onOnline); window.addEventListener("pagehide", onPageHide); document.addEventListener("visibilitychange", onVisibility);
  wireMenus();
  if (options.keyboard !== false) document.addEventListener("keydown", onKeyDown); updateHud();
  updatePrefetchBadge(); ensureCamera();
  applyCameraTransform(); startWorker();
  const manifestUrl = `${apiBase.replace(/\/$/, "")}/works/${encodeURIComponent(String(workId))}/page-manifest`;
  void fetch(manifestUrl, { credentials: "same-origin", signal: options.signal })
    .then((resp) => (resp.ok ? resp.json() : null))
    .then((manifest) => {
      if (!manifest || view.destroyed) return;
      if (Array.isArray(manifest.pages)) {
        manifestPages = manifest.pages;
        send("set_manifest", { pages: manifest.pages });
      }
      if (!options.direction && manifest.reading_direction === "rtl" && view.direction !== 1) {
        setDirection(1);
      }
    })
    .catch(() => { /* manifest optional */ });
  neighborNav = createMangaNeighborController({
    apiBase, workId, element, stage, signal: options.signal,
    getView: () => view, getModeId: () => MODE_BY_VALUE.get(view.mode)?.id ?? "single",
    flushProgress: () => { if (view.progressTimer) { clearTimeout(view.progressTimer); view.progressTimer = 0; } void flushProgress(true); },
    onNavigateWork: options.onNavigateWork, nextPage, previousPage,
  });
  syncWebtoonMode();
  queueProgress(); const controller = {
    element, root,
    work, workId,
    get page() { return view.page; }, get pageCount() { return view.pageCount; },
    destroy, next: nextPage, previous: previousPage,
    goToPage, setMode,
    setDirection, setCoverAlone,
    setNightMode, setTextOverlay,
    zoomBy, panBy: (dx, dy) => { ensureCamera().pan_by(dx, dy); applyCameraTransform(); }, resetView,
    toggleHud, toggleFullscreen,
    getState, async getDebugState() {
      const ack = await requestWorker("debug"); return { ...getState(), worker: ack?.status ?? null, workerError: view.worker.error };
    }, prefetch: (page) => requestWorker("prefetch", { page }), async refresh() {
      send("layout", { width: stage.clientWidth, height: stage.clientHeight, dpr: devicePixelRatio || 1 }); send("render", { page: view.page });
    }, }; function getState() {
    return {
      page: view.page, pageCount: view.pageCount, mode: MODE_BY_VALUE.get(view.mode)?.id ?? "single", modeValue: view.mode,
      direction: view.direction === 1 ? "rtl" : "ltr", directionValue: view.direction, coverAlone: view.coverAlone, night: view.night,
      hudVisible: view.hudVisible, textOverlay: view.textOverlay,
      neighbors: neighborNav?.neighbors ?? null,
      spread: { ...view.spread }, zoom: { scale: view.zoom, panX: view.panX, panY: view.panY, transform: layer.style.transform || "none" }, worker: {
        available: Boolean(worker), ready: view.worker.ready, offscreen: view.worker.offscreen, wasm: view.worker.wasm,
        error: view.worker.error, prefetchedPages: view.prefetchedPages.slice(), status: view.worker.status ? { ...view.worker.status } : null, },
      layout: view.frameLayout.map((entry) => ({ ...entry })),
      textBoxes: view.textOverlay ? textLayer.querySelectorAll(".manga-reader__text-box").length : 0, }; }
  function destroy() {
    if (view.destroyed) return; view.destroyed = true;
    clearTimeout(view.progressTimer); clearTimeout(view.hudTimer); clearTimeout(view.progressRetryTimer);
    if (view.progressDirty) { view.progressTimer = 0; void flushProgress(true); }
    webtoon?.destroy(); webtoon = null; neighborNav?.destroy(); neighborNav = null;
    cancelAnimationFrame(animationFrame); window.removeEventListener("resize", onResize);
    stageObserver?.disconnect(); window.visualViewport?.removeEventListener("resize", onResize);
    document.documentElement.classList.remove("manga-reader-open");
    window.removeEventListener("online", onOnline); window.removeEventListener("pagehide", onPageHide); document.removeEventListener("visibilitychange", onVisibility);
    document.removeEventListener("keydown", onKeyDown); for (const pointerId of [...pointers.keys()]) {
      try { stage.releasePointerCapture?.(pointerId); } catch { /* released */ } }
    pointers.clear(); if (worker) {
      send("close"); try { worker.terminate(); } catch { /* already gone */ }
      worker = null; }
    try { camera?.free?.(); } catch { /* ignore */ } camera = null;
    wasm = null; root.replaceChildren();
    view.spread = { read: [], visualLeft: null, visualRight: null }; }
  requestAnimationFrame(() => { if (!view.destroyed) onResize(); }); return controller;
} export default mountMangaReader;
