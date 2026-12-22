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

import { deterministicSeedHex } from "./generated_cover.js";
import { THEME_ROLE_PREFIX, declsToMap } from "./css_tokens.js";

const WASM_MODULE_URL = "/wasm/luthesca_wasm.js";
const PALETTE_MOTION_MS = 160; // §B.1.1 PaletteMotion crossfade

/**
 * Documented app event dispatched whenever the effective light/dark appearance
 * changes (theme preference toggle, or the OS scheme changing while the
 * preference is "system"). `detail` = `{ theme, preference, mode }` where
 * `theme` is the preference ("light" | "dark" | "auto"), `preference` is an
 * alias kept for readability and `mode` is the resolved scheme actually
 * painting ("light" | "dark"). View owners that apply a cover-adaptive palette
 * MUST re-derive it for `detail.mode`; this module also listens to the event
 * and repaints the derived roles of every active palette handle (U2-1).
 */
export const THEME_MODE_EVENT = "luthesca:thememodechange";
const OTHER_MODE = { dark: "light", light: "dark" };

/**
 * InitialIMPL §B.1.1 palette-engine default: cover-adaptive palettes are
 * generated with `Spec::Dms` and `contrast = 0.4`. The Settings page exposes
 * this as the "Product default (0.4)" contrast level so the displayed default
 * always equals what the engine actually does (U2-3).
 */
export const DEFAULT_PALETTE_CONTRAST = 0.4;

const KNOWN_VARIANTS = new Set(["smart", "vibrant", "tonal_spot", "neutral", "monochrome"]);
const KNOWN_SPECS = new Set(["dms", "2025", "2021"]);

/** User palette knobs mirrored from the account prefs (`prefs.m3`). */
let themePreferences = Object.freeze({
  contrast: null,
  saturation: null,
  variant: null,
  spec: null,
  seed: null,
});

function normalizeHexSeed(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim().toLowerCase();
  return /^#[0-9a-f]{6}$/.test(trimmed) ? trimmed : null;
}

function clampOption(value, min, max) {
  if (!Number.isFinite(value)) return null;
  return Math.min(max, Math.max(min, value));
}

/**
 * Feed the Settings palette knobs (account `prefs.m3`) into this module. The
 * knobs were previously persisted but never read by any palette consumer, so
 * the Settings controls were a no-op app-wide (U2-3). Passing `null`/`{}`
 * clears the overrides and restores the blueprint default (contrast 0.4).
 * @param {object|null} prefs
 * @returns {{contrast:number|null,saturation:number|null,variant:string|null,spec:string|null}}
 */
export function setThemePreferences(prefs) {
  const m3 = prefs && typeof prefs === "object" ? prefs : {};
  themePreferences = Object.freeze({
    // M3-C08 range: standard 0.0, medium 0.5, high 1.0 (never below standard).
    contrast: clampOption(Number(m3.contrast), 0, 1),
    saturation: clampOption(Number(m3.saturation), -1, 1),
    variant: KNOWN_VARIANTS.has(m3.variant) ? m3.variant : null,
    spec: KNOWN_SPECS.has(m3.spec) ? String(m3.spec) : null,
    seed: normalizeHexSeed(m3.seed),
  });
  void applyGlobalSeedPalette(themePreferences.seed, { animate: false });
  return { ...themePreferences };
}

export function getThemePreferences() {
  return { ...themePreferences };
}

function hasCustomThemePreferences() {
  return Object.values(themePreferences).some((value) => value !== null);
}

/** Apply the stored knobs to an engine before a seed is generated. */
function applyThemePreferences(theme) {
  const preferences = themePreferences;
  const now = nowMs();
  try {
    if (preferences.contrast !== null) theme.setContrast(preferences.contrast, now, false);
    if (preferences.saturation !== null) theme.setSaturation(preferences.saturation, now, false);
    if (preferences.variant !== null) theme.setVariant(preferences.variant, now, false);
    if (preferences.spec !== null) theme.setSpec(preferences.spec, now, false);
  } catch (error) {
    console.info("[wasm] palette preference rejected:", error?.message ?? error);
  }
}

/** Resolve the appearance actually painting right now (auto ⇒ OS scheme). */
export function resolvedAppearanceMode() {
  const attribute = document.documentElement?.dataset?.theme;
  if (attribute === "light" || attribute === "dark") return attribute;
  return prefersLightScheme() ? "light" : "dark";
}

function prefersLightScheme() {
  return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: light)").matches;
}


let wasmModulePromise = null;
let wasmModule = null;

/* ------------------------------------------------------------------------- */
/* Reduced-motion detection (single API for every JS owner — U6-09)          */
/* ------------------------------------------------------------------------- */
const reduceMotionListeners = new Set();
const liveThemeEngines = [];
let reduceMotionQuery = null;
let reduceMotionBound = false;

function reduceMotionMediaQuery() {
  if (reduceMotionQuery === null && typeof matchMedia === "function") {
    reduceMotionQuery = matchMedia("(prefers-reduced-motion: reduce)");
  }
  return reduceMotionQuery;
}

/** True when the user asked the OS/browser for reduced motion. */
export function prefersReducedMotion() {
  const query = reduceMotionMediaQuery();
  return Boolean(query && query.matches);
}

function notifyReducedMotion() {
  const reduce = prefersReducedMotion();
  for (const notify of [...reduceMotionListeners]) {
    try { notify(reduce); } catch { /* never break the UI */ }
  }
  // U6-N2: engines created before the OS setting changed must snap too.
  for (let index = liveThemeEngines.length - 1; index >= 0; index -= 1) {
    const engine = liveThemeEngines[index].deref();
    if (!engine) {
      liveThemeEngines.splice(index, 1);
      continue;
    }
    try { engine.setReduceMotion(reduce); } catch { /* older engine */ }
  }
}

function ensureReducedMotionBound() {
  if (reduceMotionBound) return;
  reduceMotionBound = true;
  const query = reduceMotionMediaQuery();
  if (query && typeof query.addEventListener === "function") {
    query.addEventListener("change", notifyReducedMotion);
  }
}

/**
 * Single reduced-motion detection API for every JS owner (U6-09): manga camera
 * physics and virtual-grid focus scrolling must gate on this instead of each
 * calling `matchMedia` ad hoc. The callback is invoked immediately with the
 * current value, then on every OS setting change.
 * @param {(reduce: boolean) => void} callback
 * @returns {() => void} unsubscribe
 */
export function onReducedMotionChange(callback) {
  if (typeof callback !== "function") return () => {};
  ensureReducedMotionBound();
  const listener = (reduce) => {
    try { callback(reduce); } catch { /* never break the UI */ }
  };
  reduceMotionListeners.add(listener);
  listener(prefersReducedMotion());
  return () => reduceMotionListeners.delete(listener);
}

/** Keep a live engine's reduced-motion snap flag in sync with the OS. */
function followReducedMotion(theme) {
  if (!theme || typeof theme.setReduceMotion !== "function") return;
  ensureReducedMotionBound();
  try { theme.setReduceMotion(prefersReducedMotion()); } catch { /* older engine */ }
  const ref = typeof WeakRef === "function" ? new WeakRef(theme) : { deref: () => theme };
  liveThemeEngines.push(ref);
  if (liveThemeEngines.length > 48) {
    // Prune dead engines so long sessions do not accumulate entries.
    for (let index = liveThemeEngines.length - 1; index >= 0; index -= 1) {
      if (!liveThemeEngines[index].deref()) liveThemeEngines.splice(index, 1);
    }
  }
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
      // Clear the cached promise on failure so a transient boot error (dev
      // server reload mid-import, offline first paint) does not permanently
      // disable the WASM engine for the rest of the session.
      wasmModulePromise = null;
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
    followReducedMotion(theme);
    return theme;
  } catch (error) {
    console.info("[wasm] theme engine unavailable:", error?.message ?? error);
    return null;
  }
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
  try {
    const canvas = document.createElement("canvas");
    canvas.width = 112;
    canvas.height = 112;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return null;
    context.drawImage(bitmap, 0, 0, 112, 112);
    const imageData = context.getImageData(0, 0, 112, 112);
    return new Uint8Array(imageData.data.buffer, imageData.data.byteOffset, imageData.data.byteLength);
  } finally {
    // Release the decoded full-resolution cover even when 2D canvas creation
    // fails or drawImage throws — otherwise the ImageBitmap leaks until GC.
    if (typeof bitmap.close === "function") bitmap.close();
  }
}

/** Convert `--md-sys-color-primary: #hex;` declarations to `{ primary: "#hex" }`. */
function roleMapFromCss(css) {
  const map = {};
  for (const [name, value] of Object.entries(declsToMap(css))) {
    map[name.slice(THEME_ROLE_PREFIX.length).replaceAll("-", "_")] = value;
  }
  return map;
}

/**
 * Read the engine's settled role maps for both schemes. The Rust engine keeps
 * both palettes for whichever source was applied and `targetCss()` reports the
 * active mode; flipping `setMode` (without painting) reads the other one.
 */
function readEngineRoleMaps(theme, mode) {
  const otherMode = OTHER_MODE[mode];
  const maps = {};
  try {
    maps[mode] = roleMapFromCss(theme.targetCss());
    if (typeof theme.setMode === "function") {
      theme.setMode(otherMode, nowMs(), false);
      maps[otherMode] = roleMapFromCss(theme.targetCss());
      theme.setMode(mode, nowMs(), false);
    }
  } catch (error) {
    console.info("[wasm] could not read both palette schemes:", error?.message ?? error);
  }
  return maps;
}

const activePalettes = new Set();
let globalSeedHandle = null;
let themeModeListenerBound = false;

/**
 * Applies (or clears) the user's chosen global Material 3 seed color on the
 * resting app shell whenever no per-work cover palette is active.
 */
export async function applyGlobalSeedPalette(seedHex, { animate = false } = {}) {
  const normalized = normalizeHexSeed(seedHex);
  if (!normalized) {
    if (globalSeedHandle) {
      try { globalSeedHandle.cancel?.(); } catch { /* noop */ }
      try { globalSeedHandle.theme?.free?.(); } catch { /* noop */ }
      globalSeedHandle = null;
    }
    if (activePalettes.size === 0) clearThemeOverrides();
    return null;
  }
  const mode = resolvedAppearanceMode();
  const module = await loadWasm();
  if (!module) return null;
  const theme = await createThemeEngine(mode);
  if (!theme || typeof theme.applySeedHex !== "function") {
    theme?.free?.();
    return null;
  }
  if (globalSeedHandle) {
    try { globalSeedHandle.cancel?.(); } catch { /* noop */ }
    try { globalSeedHandle.theme?.free?.(); } catch { /* noop */ }
    globalSeedHandle = null;
  }
  const doAnimate = animate && !prefersReducedMotion();
  applyThemePreferences(theme);
  theme.applySeedHex(normalized, 42, nowMs(), doAnimate);
  const roleMaps = readEngineRoleMaps(theme, mode);
  const cancel = activePalettes.size === 0 ? runCrossfade(theme, { animate: doAnimate }) : () => {};
  globalSeedHandle = { mode, seed: normalized, theme, roleMaps, cancel };
  bindThemeModeListener();
  if (activePalettes.size === 0) paintDerivedPaletteRoles(globalSeedHandle, mode);
  return globalSeedHandle;
}

/**
 * U2-6 interim fix (MINOR): the 32-role dynamic schema is the blueprint
 * contract (T3.1), so the dynamic path cannot emit the optional inverse/fixed
 * roles. It did, however, leak the *static* resting `inverse-primary` into a
 * dynamic page (snackbar action stayed plum #6750a4 next to a dynamic
 * inverse-surface). Derive that one role from the palette's own opposite-mode
 * primary — the M3 definition of inverse-primary — instead of expanding the
 * schema. Fixed/surface-dim/bright stay on their documented resting fallbacks.
 */
function paintDerivedPaletteRoles(handle, mode) {
  const otherMap = handle.roleMaps?.[OTHER_MODE[mode]];
  const primary = otherMap?.primary;
  if (!primary) return;
  document.documentElement.style.setProperty(`${THEME_ROLE_PREFIX}inverse-primary`, primary);
}

/** Central U2-1 safety net: refresh active palettes when the mode changes. */
function handleThemeModeChange(event) {
  const detailMode = event?.detail?.mode;
  const mode = detailMode === "light" || detailMode === "dark" ? detailMode : resolvedAppearanceMode();
  const targets = activePalettes.size > 0 ? [...activePalettes] : (globalSeedHandle ? [globalSeedHandle] : []);
  for (const handle of targets) {
    try {
      if (handle.mode !== mode && handle.theme && typeof handle.theme.setMode === "function") {
        // Idempotent when the owning view already switched modes: setMode on
        // the same mode reports `false` and the extra paint is harmless.
        handle.theme.setMode(mode, nowMs(), true);
        paintThemeNow(handle.theme, { animate: true });
        handle.mode = mode;
      }
    } catch (error) {
      console.info("[wasm] palette mode refresh failed:", error?.message ?? error);
    }
    paintDerivedPaletteRoles(handle, mode);
  }
}

function bindThemeModeListener() {
  if (themeModeListenerBound || typeof window === "undefined") return;
  themeModeListenerBound = true;
  window.addEventListener(THEME_MODE_EVENT, handleThemeModeChange);
}

/** True while a cover-adaptive palette is painted on the document root. */
export function hasActivePalette() {
  return activePalettes.size > 0;
}

/**
 * Apply a work's cover-adaptive palette to the document root with the
 * PaletteMotion crossfade (§B.1.1). Prefers the server-cached `dark_json` /
 * `light_json` role maps, then falls back to the seed hex, then to sampling
 * the cover bitmap client-side. Returns a handle usable as a view disposer.
 *
 * U2-3: the Settings palette knobs are applied through `setThemePreferences`
 * before the seed is generated. Cached role maps were generated server-side at
 * the blueprint default contrast (0.4), so when the user customised a knob the
 * cover seed path is preferred so the preference is actually honoured.
 */
export async function applyWorkPalette(work, options = {}) {
  if (!work) return null;
  // Prefer an explicit per-view mode; otherwise follow what is actually
  // painting (the stored light/dark preference or the OS scheme under "auto")
  // instead of assuming dark and flashing the wrong scheme on light themes.
  const mode = options.mode === "light" || options.mode === "dark" ? options.mode : resolvedAppearanceMode();
  const module = await loadWasm();
  if (!module) return null;
  const theme = await createThemeEngine(mode);
  if (!theme) return null;
  const animate = options.animate !== false && !prefersReducedMotion();
  applyThemePreferences(theme);
  try {
    const palettes = work.palette;
    const roles = typeof module.roleNames === "function" ? module.roleNames() : [];
    const complete = (map) => Boolean(map) && roles.length > 0 && roles.every((role) => typeof map[role] === "string");
    const cachedComplete = complete(palettes?.dark) && complete(palettes?.light);
    const preferSeed = hasCustomThemePreferences() && Boolean(work.coverSeed);
    let source = "none";
    if (cachedComplete && !preferSeed) {
      theme.applyArgbs(
        argbArray(palettes.dark, roles),
        argbArray(palettes.light, roles),
        nowMs(),
        animate,
      );
      source = "cache";
    } else if (work.coverSeed && typeof theme.applySeedHex === "function") {
      theme.applySeedHex(work.coverSeed, Number(work.colorfulness) || 0, nowMs(), animate);
      source = "seed";
    } else if (cachedComplete) {
      theme.applyArgbs(
        argbArray(palettes.dark, roles),
        argbArray(palettes.light, roles),
        nowMs(),
        animate,
      );
      source = "cache";
    } else {
      const cover = work.coverUrl ?? (typeof options.coverUrl === "string" ? options.coverUrl : null);
      const rgba = cover ? await sampleCoverRgba(cover).catch(() => null) : null;
      if (rgba) {
        theme.applySeedRgba(rgba, nowMs(), animate);
        source = "rgba";
      } else if (typeof theme.applySeedHex === "function") {
        theme.applySeedHex(deterministicSeedHex(work.id ?? work.title ?? "luthesca"), 42, nowMs(), animate);
        source = "generated";
      } else {
        theme.free?.();
        return null;
      }
    }
    const roleMaps = readEngineRoleMaps(theme, mode);
    const cancel = runCrossfade(theme, { animate });
    document.documentElement.classList.add("palette-motion");
    let freed = false;
    const handle = {
      mode,
      theme,
      source,
      roleMaps,
      destroy() {
        cancel();
        activePalettes.delete(handle);
        if (activePalettes.size === 0) {
          if (themePreferences.seed) {
            void applyGlobalSeedPalette(themePreferences.seed, { animate: false });
          } else {
            clearThemeOverrides();
          }
          // Keep `palette-motion` while any cover palette (e.g. a stacked
          // route or the series hero) still owns the root; only the last
          // palette release restores the resting shell.
          document.documentElement.classList.remove("palette-motion");
        }
        if (!freed) { freed = true; try { theme.free?.(); } catch { /* already freed */ } }
      },
    };
    activePalettes.add(handle);
    bindThemeModeListener();
    paintDerivedPaletteRoles(handle, mode);
    return handle;
  } catch (error) {
    try { theme.free?.(); } catch { /* already freed */ }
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
  followReducedMotion(theme);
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

let cachedGridCalc = null;
let cachedGridKey = "";

function getGridCalculator(module, config) {
  const key = `${config.minCardWidth}:${config.cardAspect}:${config.gap}:${config.padding}:${config.overscanRows}:${config.maxColumns}`;
  if (cachedGridCalc && cachedGridKey === key) return cachedGridCalc;
  if (cachedGridCalc && typeof cachedGridCalc.free === "function") {
    try { cachedGridCalc.free(); } catch { /* already freed */ }
  }
  cachedGridCalc = new module.GridCalculator(
    config.minCardWidth,
    config.cardAspect,
    config.gap,
    config.padding,
    config.overscanRows,
    config.maxColumns,
  );
  cachedGridKey = key;
  return cachedGridCalc;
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
      const calculator = getGridCalculator(module, config);
      let slice = null;
      try {
        slice = calculator.layout(totalItems, viewportWidth, viewportHeight, scrollTop);
        const positions = slice.positions();
        return {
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
      } finally {
        if (typeof slice?.free === "function") slice.free();
      }
    } catch (error) {
      if (cachedGridCalc && typeof cachedGridCalc.free === "function") {
        try { cachedGridCalc.free(); } catch { /* already freed */ }
      }
      cachedGridCalc = null;
      cachedGridKey = "";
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

export { nowMs, PALETTE_MOTION_MS, FALLBACK_CONFIG };
