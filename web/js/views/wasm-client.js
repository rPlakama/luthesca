/**
 * Luthesca — lazy zero-bundler WASM bridge (T4.1 `luthesca-wasm` package).
 *
 * The shell never blocks on WebAssembly: every helper resolves to `null` when
 * the package is unavailable (older server build, `file://` smoke tests) and
 * callers transparently use their JS fallbacks.
 *
 * URL contract (T4.1 asset embedder):
 *   /wasm/luthesca_wasm.js      — wasm-bindgen ES-module glue
 *   /wasm/luthesca_wasm_bg.wasm — resolved by the glue relative to its URL
 *
 * Exports:
 *   loadWasm()                     -> module | null (cached, single flight)
 *   createThemeEngine(mode)        -> WasmTheme | null
 *   applyWorkPalette(work, options)-> {destroy, mode} | null  (PaletteMotion)
 *   resetThemePalette(handle)      -> void
 *   gridLayout(...)                -> GridSlice-like object (WASM or JS fallback)
 *   defaultGridConfig(module)      -> number[6]
 */

const WASM_MODULE_URL = "/wasm/luthesca_wasm.js";
const PALETTE_MOTION_MS = 160; // §B.1.1 PaletteMotion crossfade

let wasmModulePromise = null;
let wasmModule = null;

function prefersReducedMotion() {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function nowMs() {
  if (typeof performance !== "undefined" && typeof performance.now === "function") {
    return performance.now();
  }
  return Date.now();
}

/**
 * Dynamic-import + instantiate the wasm-bindgen package.
 * @returns {Promise<object|null>} resolved module exports or null.
 */
export function loadWasm() {
  if (wasmModule) return Promise.resolve(wasmModule);
  if (wasmModulePromise) return wasmModulePromise;
  wasmModulePromise = (async () => {
    try {
      const module = await import(WASM_MODULE_URL);
      if (typeof module.default === "function") await module.default();
      wasmModule = module;
      return module;
    } catch (error) {
      // Graceful degradation is a feature (§A.1.7 "fallback cleanly"): the
      // shell must stay fully usable when the package is not deployed yet.
      console.info("[wasm] luthesca-wasm unavailable, using JS fallbacks:", error?.message ?? error);
      return null;
    }
  })();
  return wasmModulePromise;
}

/* ------------------------------------------------------------------------- */
/* Dynamic M3 theme engine (WasmTheme)                                       */
/* ------------------------------------------------------------------------- */
export async function createThemeEngine(mode = "dark") {
  const module = await loadWasm();
  if (!module || typeof module.WasmTheme !== "function") return null;
  try {
    const theme = new module.WasmTheme(mode === "light" ? "light" : "dark");
    if (typeof theme.setReduceMotion === "function") theme.setReduceMotion(prefersReducedMotion());
    return theme;
  } catch (error) {
    console.info("[wasm] theme engine unavailable:", error?.message ?? error);
    return null;
  }
}

/** Parse the `--md-sys-color-*: #hex;` declarations emitted by the engine. */
function declsToMap(css) {
  const map = {};
  if (typeof css !== "string") return map;
  for (const chunk of css.split(";")) {
    const index = chunk.indexOf(":");
    if (index < 0) continue;
    const name = chunk.slice(0, index).trim();
    const value = chunk.slice(index + 1).trim();
    if (name.startsWith("--md-sys-color-") && value) map[name] = value;
  }
  return map;
}

function paintDeclarations(theme, timestamp) {
  const root = document.documentElement;
  let css = "";
  try {
    css = theme.css(timestamp);
  } catch {
    return false;
  }
  const decls = declsToMap(css);
  for (const [name, value] of Object.entries(decls)) {
    root.style.setProperty(name, value);
  }
  return true;
}

/** Drive the 160ms PaletteMotion crossfade with requestAnimationFrame. */
function runCrossfade(theme, { animate = true, onDone = null } = {}) {
  const reduce = prefersReducedMotion();
  let frame = 0;
  const started = nowMs();
  const tick = () => {
    const timestamp = nowMs();
    paintDeclarations(theme, timestamp);
    let animating = false;
    try {
      animating = animate && !reduce && theme.isAnimating(timestamp);
    } catch {
      animating = false;
    }
    if (animating && timestamp - started < PALETTE_MOTION_MS + 120) {
      frame = requestAnimationFrame(tick);
    } else {
      paintDeclarations(theme, started + PALETTE_MOTION_MS + 1);
      if (onDone) onDone();
    }
  };
  frame = requestAnimationFrame(tick);
  return () => cancelAnimationFrame(frame);
}

/** Clear inline `--md-sys-color-*` overrides, restoring tokens.css defaults. */
export function clearThemeOverrides() {
  const root = document.documentElement;
  for (const name of Object.keys(declsToMap(root.style.cssText ?? ""))) {
    root.style.removeProperty(name);
  }
  // cssText parsing above is unreliable for custom properties; sweep roles.
  for (let index = root.style.length - 1; index >= 0; index -= 1) {
    const name = root.style.item(index);
    if (name.startsWith("--md-sys-color-")) root.style.removeProperty(name);
  }
  return true;
}

function argbArray(roleMap, roleNames) {
  const values = new Uint32Array(roleNames.length);
  for (let index = 0; index < roleNames.length; index += 1) {
    const name = roleNames[index];
    const value = roleMap?.[name];
    const hex = typeof value === "string" ? value.replace(/^#/, "") : "";
    const rgb = /^[0-9a-f]{6}$/i.test(hex) ? parseInt(hex, 16) : 0;
    values[index] = (0xff000000 | rgb) >>> 0;
  }
  return values;
}

/** Sample a cover into the 112px RGBA bitmap the WASM seed extractor wants. */
async function sampleCoverRgba(url) {
  if (typeof createImageBitmap !== "function") return null;
  const response = await fetch(url, { credentials: "same-origin" });
  if (!response.ok) return null;
  const blob = await response.blob();
  const bitmap = await createImageBitmap(blob);
  const canvas = document.createElement("canvas");
  canvas.width = 112;
  canvas.height = 112;
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return null;
  context.drawImage(bitmap, 0, 0, 112, 112);
  if (typeof bitmap.close === "function") bitmap.close();
  const imageData = context.getImageData(0, 0, 112, 112);
  return new Uint8Array(imageData.data.buffer, imageData.data.byteOffset, imageData.data.byteLength);
}

/**
 * Apply a work's cover-adaptive palette to the document root with the
 * PaletteMotion crossfade (§B.1.1). Prefers the server-cached `dark_json` /
 * `light_json` role maps, then falls back to the seed hex, then to sampling
 * the cover bitmap client-side. Returns a handle usable as a view disposer.
 */
export async function applyWorkPalette(work, options = {}) {
  if (!work) return null;
  const mode = options.mode === "light" ? "light" : "dark";
  const module = await loadWasm();
  if (!module) return null;
  const theme = await createThemeEngine(mode);
  if (!theme) return null;
  const animate = options.animate !== false && !prefersReducedMotion();
  try {
    const palettes = work.palette;
    const roles = typeof module.roleNames === "function" ? module.roleNames() : [];
    const complete = (map) => Boolean(map) && roles.length > 0 && roles.every((role) => typeof map[role] === "string");
    if (complete(palettes?.dark) && complete(palettes?.light)) {
      theme.applyArgbs(
        argbArray(palettes.dark, roles),
        argbArray(palettes.light, roles),
        nowMs(),
        animate,
      );
    } else if (work.coverSeed && typeof theme.applySeedHex === "function") {
      theme.applySeedHex(work.coverSeed, Number(work.colorfulness) || 0, nowMs(), animate);
    } else {
      const cover = work.coverUrl ?? (typeof options.coverUrl === "string" ? options.coverUrl : null);
      if (!cover) return null;
      const rgba = await sampleCoverRgba(cover);
      if (!rgba) return null;
      theme.applySeedRgba(rgba, nowMs(), animate);
    }
    const cancel = runCrossfade(theme, { animate });
    document.documentElement.classList.add("palette-motion");
    return {
      mode,
      theme,
      destroy() {
        cancel();
        clearThemeOverrides();
        document.documentElement.classList.remove("palette-motion");
      },
    };
  } catch (error) {
    console.info("[wasm] palette application failed:", error?.message ?? error);
    return null;
  }
}

/** Reset to the resting palette (e.g. when leaving a series detail view). */
export async function resetThemePalette(handle) {
  if (handle && typeof handle.destroy === "function") {
    handle.destroy();
    return true;
  }
  clearThemeOverrides();
  return true;
}

/**
 * Paint the current engine state once (no expensive rAF loop unless the
 * crossfade is actually running). Settings knobs call this after each change.
 */
export function paintThemeNow(theme, { animate = false } = {}) {
  if (!theme) return false;
  if (animate) {
    const cancel = runCrossfade(theme, { animate: true });
    return cancel;
  }
  paintDeclarations(theme, nowMs());
  return true;
}

/* ------------------------------------------------------------------------- */
/* Virtualized library grid                                                  */
/* ------------------------------------------------------------------------- */
const FALLBACK_CONFIG = Object.freeze({
  minCardWidth: 168,
  cardAspect: 1.5,
  gap: 12,
  padding: 16,
  overscanRows: 2,
  maxColumns: 8,
});

export function normalizeGridConfig(values) {
  if (!Array.isArray(values) || values.length < 6) return { ...FALLBACK_CONFIG };
  const [minCardWidth, cardAspect, gap, padding, overscanRows, maxColumns] = values.map(Number);
  return {
    minCardWidth: clampNumber(minCardWidth, FALLBACK_CONFIG.minCardWidth, 48, 1024),
    cardAspect: clampNumber(cardAspect, FALLBACK_CONFIG.cardAspect, 0.5, 4),
    gap: clampNumber(gap, FALLBACK_CONFIG.gap, 0, 128),
    padding: clampNumber(padding, FALLBACK_CONFIG.padding, 0, 256),
    overscanRows: clampNumber(overscanRows, FALLBACK_CONFIG.overscanRows, 0, 64),
    maxColumns: clampNumber(maxColumns, FALLBACK_CONFIG.maxColumns, 1, 24),
  };
}

function clampNumber(value, fallback, min, max) {
  if (!Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, value));
}

/** Pure-JS mirror of `luthesca_wasm::grid::layout` (identical arithmetic). */
export function fallbackGridLayout(config, totalItems, viewportWidth, viewportHeight, scrollTop) {
  const c = config ?? FALLBACK_CONFIG;
  if (totalItems <= 0) {
    return {
      start: 0, end: 0, length: 0, columns: 1, rows: 0,
      cardWidth: 0, cardHeight: 0, totalHeight: 0, positions: [],
    };
  }
  const width = Math.max(0, Number(viewportWidth) || 0);
  const height = Math.max(0, Number(viewportHeight) || 0);
  const top = Math.max(0, Number(scrollTop) || 0);
  const usable = Math.max(0, width - 2 * c.padding);
  const stride = c.minCardWidth + c.gap;
  const fitted = stride > 0 ? Math.floor((usable + c.gap) / stride) : c.maxColumns;
  const columns = Math.min(c.maxColumns, Math.max(1, fitted >= 1 ? fitted : 1));
  const rows = Math.ceil(totalItems / columns);
  const gaps = c.gap * (columns - 1);
  const cardWidth = Math.max(0, (usable - gaps) / columns);
  const cardHeight = cardWidth * c.cardAspect;
  const rowHeight = cardHeight + c.gap;
  const totalHeight = 2 * c.padding + rows * cardHeight + (rows - 1) * c.gap;
  const lastRow = rows - 1;
  const firstVisible = Math.min(lastRow, Math.floor(Math.max(0, top - c.padding) / rowHeight));
  const lastVisible = Math.min(lastRow, Math.max(firstVisible, Math.floor(Math.max(0, top + height - c.padding) / rowHeight)));
  const startRow = Math.max(0, firstVisible - c.overscanRows);
  const endRow = Math.min(lastRow, lastVisible + c.overscanRows);
  const start = startRow * columns;
  const end = Math.min(totalItems, (endRow + 1) * columns);
  const positions = [];
  for (let index = start; index < end; index += 1) {
    const row = Math.floor(index / columns);
    const column = index % columns;
    positions.push(c.padding + column * (cardWidth + c.gap), c.padding + row * rowHeight);
  }
  return { start, end, length: end - start, columns, rows, cardWidth, cardHeight, totalHeight, positions };
}

/**
 * Compute one mounted grid window. Uses `GridCalculator` when WASM is ready,
 * otherwise the arithmetic-identical JS mirror. Returns a stable shape.
 */
export async function gridLayout(totalItems, viewportWidth, viewportHeight, scrollTop, options = {}) {
  const module = await loadWasm();
  const config = options.config ?? FALLBACK_CONFIG;
  if (module && typeof module.GridCalculator === "function") {
    try {
      const calculator = new module.GridCalculator(
        config.minCardWidth,
        config.cardAspect,
        config.gap,
        config.padding,
        config.overscanRows,
        config.maxColumns,
      );
      const slice = calculator.layout(totalItems, viewportWidth, viewportHeight, scrollTop);
      const positions = Array.from(slice.positions());
      const result = {
        start: slice.start,
        end: slice.end,
        length: slice.length,
        columns: slice.columns,
        rows: slice.rows,
        cardWidth: slice.cardWidth,
        cardHeight: slice.cardHeight,
        totalHeight: slice.totalHeight,
        positions,
        source: "wasm",
      };
      if (typeof slice.free === "function") slice.free();
      return result;
    } catch (error) {
      console.info("[wasm] grid layout failed, using JS fallback:", error?.message ?? error);
    }
  }
  return { ...fallbackGridLayout(config, totalItems, viewportWidth, viewportHeight, scrollTop), source: "js" };
}

/** Default grid knobs from Rust (T4.1) or the mirrored JS constants. */
export async function defaultGridConfig() {
  const module = await loadWasm();
  if (module && typeof module.defaultGridConfig === "function") {
    try {
      return normalizeGridConfig(Array.from(module.defaultGridConfig()));
    } catch {
      /* fall through */
    }
  }
  return { ...FALLBACK_CONFIG };
}

/** True once the wasm package has been successfully instantiated. */
export function wasmReady() {
  return wasmModule !== null;
}

/** crate/package version string for the settings diagnostics card. */
export async function wasmVersion() {
  const module = await loadWasm();
  try {
    return module && typeof module.crateVersion === "function" ? module.crateVersion() : null;
  } catch {
    return null;
  }
}

export { prefersReducedMotion, nowMs, PALETTE_MOTION_MS, FALLBACK_CONFIG };
