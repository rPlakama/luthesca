/**
 * Luthesca — shared novel-reader configuration (T5.3).
 *
 * Reading presets/families (§B.1.2), typography defaults and limits, mount
 * option normalization and the account-prefs → typography/progress normalizers.
 * Kept separate so `reader_novel.js`, `reader_novel_chrome.js` and tests share
 * exactly one source of truth for the public option/prefs contract.
 */

export const NOVEL_MODES = Object.freeze(["continuous", "paginated"]);
export const READING_PRESETS = Object.freeze([
  { value: "warm-paper", label: "Warm Paper" },
  { value: "sepia", label: "Sepia" },
  { value: "soft-sage", label: "Soft Sage" },
  { value: "deep-slate", label: "Deep Slate" },
  { value: "oled-black", label: "OLED Black" },
]);
export const READING_FAMILIES = Object.freeze([
  { value: "serif", label: "Serif" },
  { value: "sans", label: "Sans" },
  { value: "mono", label: "Mono" },
  { value: "dyslexic", label: "Dyslexic" },
]);
export const DEFAULT_TYPOGRAPHY = Object.freeze({
  preset: "warm-paper", font_family: "serif", font_size: 18, line_height: 1.6, measure: 68,
});
export const TYPOGRAPHY_LIMITS = Object.freeze({
  font_size: Object.freeze([14, 28]),
  line_height: Object.freeze([1.35, 2]),
  measure: Object.freeze([50, 80]),
});
/** F1: T5.1 prefetch stays at `[N+1, N+2]`. */
export const TEXT_CACHE_AUTO_PREFETCH = 2;

export const clamp = (value, min, max) => Math.min(max, Math.max(min, Number.isFinite(value) ? value : min));
export const nextFrame = () => new Promise((resolve) => requestAnimationFrame(() => resolve()));

export function debounceFrame(fn) {
  let frame = 0;
  return () => {
    if (frame) return;
    frame = requestAnimationFrame(() => { frame = 0; fn(); });
  };
}

/** Parses `ctx.account.prefs` (or a mount override) into reader typography. */
export function typographyFromPrefs(prefs) {
  const reading = prefs && typeof prefs === "object" ? prefs : {};
  const reader = reading.reader && typeof reading.reader === "object" ? reading.reader : {};
  const preset = READING_PRESETS.some((entry) => entry.value === (reading.reading_preset ?? reader.preset))
    ? (reading.reading_preset ?? reader.preset) : DEFAULT_TYPOGRAPHY.preset;
  const family = READING_FAMILIES.some((entry) => entry.value === (reader.font_family ?? reading.reader_font_family))
    ? (reader.font_family ?? reading.reader_font_family) : DEFAULT_TYPOGRAPHY.font_family;
  return {
    preset,
    font_family: family,
    font_size: clamp(Number(reader.font_size ?? reading.reader_font_size ?? DEFAULT_TYPOGRAPHY.font_size), ...TYPOGRAPHY_LIMITS.font_size),
    line_height: clamp(Number(reader.line_height ?? reading.reader_line_height ?? DEFAULT_TYPOGRAPHY.line_height), ...TYPOGRAPHY_LIMITS.line_height),
    measure: clamp(Number(reader.measure ?? reading.reader_measure ?? DEFAULT_TYPOGRAPHY.measure), ...TYPOGRAPHY_LIMITS.measure),
  };
}

/** Normalizes a saved `reading_progress` row into the engine anchor shape. */
export function progressAnchorOf(progress) {
  if (!progress || typeof progress !== "object") return null;
  return {
    block_idx: Math.max(0, Number(progress.block_idx ?? progress.blockIdx ?? 0) || 0),
    char_offset: Math.max(0, Number(progress.char_offset ?? progress.charOffset ?? 0) || 0),
    pct: clamp(Number(progress.pct ?? 0), 0, 1),
  };
}

const CSRF_HEADER = "X-Luthesca-CSRF";
const PROGRESS_DEBOUNCE_MS = 700;
const PREFS_DEBOUNCE_MS = 600;
const SEARCH_DEBOUNCE_MS = 120;
const RESIZE_DEBOUNCE_MS = 180;
const FONT_WAIT_MS = 4000;

export const TIMINGS = Object.freeze({
  progress: PROGRESS_DEBOUNCE_MS,
  prefs: PREFS_DEBOUNCE_MS,
  search: SEARCH_DEBOUNCE_MS,
  resize: RESIZE_DEBOUNCE_MS,
  fonts: FONT_WAIT_MS,
});
export { CSRF_HEADER };

/** Validates and fills the public `mountNovelReader(options)` contract. */
export function normalizeOptions(options) {
  if (!options || typeof options !== "object") throw new TypeError("mountNovelReader: an options object is required");
  const root = options.root;
  if (!root || typeof root.appendChild !== "function") throw new TypeError("mountNovelReader: options.root must be an element");
  const workId = options.workId ?? options.work?.id;
  if (workId === undefined || workId === null || workId === "") throw new TypeError("mountNovelReader: options.workId is required");
  const fetchImpl = typeof options.fetch === "function" ? options.fetch : (typeof fetch === "function" ? fetch.bind(globalThis) : null);
  return {
    root,
    workId: String(workId),
    apiBase: String(options.apiBase ?? "/api/v1").replace(/\/+$/, ""),
    chapterIdx: Math.max(1, Math.floor(Number(options.chapterIdx ?? 1)) || 1),
    accountId: options.accountId ?? null,
    cache: options.cache,
    csrfToken: options.csrfToken ?? (typeof options.getCsrfToken === "function" ? options.getCsrfToken() : null),
    fetch: fetchImpl,
    engine: options.engine ?? null,
    wasmUrl: options.wasmUrl ?? "/wasm/luthesca_wasm.js",
    mode: NOVEL_MODES.includes(options.mode) ? options.mode : "continuous",
    work: options.work ?? null,
    prefs: options.prefs ?? null,
    progress: options.progress ?? null,
    typography: options.typography ?? null,
    signal: options.signal ?? null,
    searchLimit: Math.max(1, Math.floor(Number(options.searchLimit ?? 500)) || 500),
    autoPrefetch: Number.isFinite(Number(options.autoPrefetch)) ? Math.max(0, Number(options.autoPrefetch)) : TEXT_CACHE_AUTO_PREFETCH,
    onProgress: typeof options.onProgress === "function" ? options.onProgress : null,
    onStatus: typeof options.onStatus === "function" ? options.onStatus : null,
    onChapter: typeof options.onChapter === "function" ? options.onChapter : null,
    onPrefs: typeof options.onPrefs === "function" ? options.onPrefs : null,
    isOnline: typeof options.isOnline === "function" ? options.isOnline : () => (typeof navigator === "undefined" ? true : navigator.onLine !== false),
  };
}
