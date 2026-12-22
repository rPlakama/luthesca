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
  preset: "warm-paper", font_family: "serif", font_size: 18, line_height: 1.6, measure: 68, spread: 1,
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
/** Reads the persisted reading-mode preference ("continuous" | "paginated"). */
export function readerModeFromPrefs(prefs) {
  const reading = prefs && typeof prefs === "object" ? prefs : {};
  const reader = reading.reader && typeof reading.reader === "object" ? reading.reader : {};
  const mode = reader.mode ?? reading.reader_mode;
  return NOVEL_MODES.includes(mode) ? mode : "continuous";
}

/**
 * Whole-work progression from chapter word weights (0..1).
 *
 * Mirrors the server-side computation so the HUD can react immediately while
 * the authoritative value is persisted by `PUT /progress`. `chapterPct` is the
 * chapter-relative character fraction. Falls back to an equal-chapter estimate
 * when the chapter list carries no weights.
 */
export function workProgression(chapters, chapterIdx, chapterPct) {
  const rows = Array.isArray(chapters) ? chapters : [];
  const count = rows.length > 0 ? rows.length : Math.max(1, Number(chapters?.length ?? 1) || 1);
  const pct = clamp(Number(chapterPct ?? 0), 0, 1);
  const weights = rows.map((row) => {
    const raw = row?.wordCount ?? row?.word_count;
    const value = Number(raw);
    return Number.isFinite(value) && value > 0 ? value : 0;
  });
  const totalWeight = weights.reduce((sum, weight) => sum + weight, 0);
  const position = Math.max(1, Math.floor(Number(chapterIdx) || 1));
  if (totalWeight <= 0 || rows.length === 0) {
    return clamp((position - 1 + pct) / count, 0, 1);
  }
  const before = weights.slice(0, Math.min(position - 1, weights.length)).reduce((sum, weight) => sum + weight, 0);
  const current = weights[Math.min(position - 1, weights.length - 1)] ?? 0;
  if (totalWeight <= 0) return clamp((position - 1 + pct) / count, 0, 1);
  return clamp((before + pct * current) / totalWeight, 0, 1);
}

export function typographyFromPrefs(prefs) {
  const reading = prefs && typeof prefs === "object" ? prefs : {};
  const reader = reading.reader && typeof reading.reader === "object" ? reading.reader : {};
  const preset = READING_PRESETS.some((entry) => entry.value === (reading.reading_preset ?? reader.preset))
    ? (reading.reading_preset ?? reader.preset) : DEFAULT_TYPOGRAPHY.preset;
  const family = READING_FAMILIES.some((entry) => entry.value === (reader.font_family ?? reading.reader_font_family))
    ? (reader.font_family ?? reading.reader_font_family) : DEFAULT_TYPOGRAPHY.font_family;
  const rawSpread = Number(reader.spread ?? reading.reader_spread ?? DEFAULT_TYPOGRAPHY.spread);
  return {
    preset,
    font_family: family,
    font_size: clamp(Number(reader.font_size ?? reading.reader_font_size ?? DEFAULT_TYPOGRAPHY.font_size), ...TYPOGRAPHY_LIMITS.font_size),
    line_height: clamp(Number(reader.line_height ?? reading.reader_line_height ?? DEFAULT_TYPOGRAPHY.line_height), ...TYPOGRAPHY_LIMITS.line_height),
    measure: clamp(Number(reader.measure ?? reading.reader_measure ?? DEFAULT_TYPOGRAPHY.measure), ...TYPOGRAPHY_LIMITS.measure),
    spread: rawSpread === 2 ? 2 : 1,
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

/* ----------------------- chapter readability model ------------------------ */
/* The API exposes `idx`, `title`, `page_count` and `word_count` for every
 * materialized chapter row (reflowable pipeline). Image-only/blank spine items
 * (EPUB front/back matter, covers) remain in the chapter list with
 * `word_count: 0`, but they are never a reading target: open skips to the first
 * readable row, next/prev skip blank rows and a blank saved position falls back
 * to a readable chapter. The helpers are pure and accept either a work object or
 * a raw chapters array, so the reader and the chapter-list chrome share one
 * source of truth. */

function rowIdxOf(row, position) {
  const value = Number(row?.idx ?? row?.chapter_idx ?? row?.chapterIdx);
  return Number.isFinite(value) && value >= 1 ? Math.floor(value) : position + 1;
}

function rowsOf(source) {
  if (Array.isArray(source)) return source.filter((row) => row && typeof row === "object");
  return Array.isArray(source?.chapters) ? source.chapters.filter((row) => row && typeof row === "object") : [];
}

function positionOf(rows, chapterIdx) {
  const declared = rows.findIndex((row, position) => rowIdxOf(row, position) === chapterIdx);
  if (declared >= 0) return declared;
  const fallback = Math.floor(Number(chapterIdx));
  return Number.isFinite(fallback) && fallback >= 1 && fallback <= rows.length ? fallback - 1 : -1;
}

/** Declared word count for a chapter row, or `null` when the field is absent. */
export function chapterWordCount(row) {
  const raw = row?.wordCount ?? row?.word_count;
  if (raw === undefined || raw === null || raw === "") return null;
  const value = Number(raw);
  return Number.isFinite(value) ? Math.max(0, value) : null;
}

/** Only an explicit `word_count === 0` marks a row as blank (unknown = readable). */
export function isReadableChapter(row) {
  const words = chapterWordCount(row);
  return words === null ? true : words > 0;
}

/* A work only opts into blank-row skipping when at least one row reports a
 * positive word count; a chapter list whose counts are all absent/zero (older
 * server build, minimal fixture) keeps the legacy "every row is readable"
 * behavior instead of hiding the whole book. */
function hasReadableEvidence(rows) {
  return rows.some((row) => (chapterWordCount(row) ?? 0) > 0);
}

/** Materialized chapter-row count (falls back to the raw `chapter_count`). */
export function chapterCountOf(work) {
  const rows = rowsOf(work);
  if (rows.length > 0) return rows.length;
  return Math.max(1, Number(work?.chapter_count ?? work?.chapterCount ?? 1) || 1);
}

export function chapterMetaOf(work, chapterIdx) {
  const rows = rowsOf(work);
  const position = positionOf(rows, chapterIdx);
  return position < 0 ? null : rows[position];
}

export function isReadableChapterAt(source, chapterIdx) {
  const rows = rowsOf(source);
  if (rows.length === 0 || !hasReadableEvidence(rows)) return true;
  const position = positionOf(rows, chapterIdx);
  return position < 0 ? false : isReadableChapter(rows[position]);
}

/** First readable chapter idx (1-based), or `null` when every row is blank. */
export function firstReadableChapter(source) {
  const rows = rowsOf(source);
  if (rows.length > 0 && !hasReadableEvidence(rows)) return rowIdxOf(rows[0], 0);
  for (let position = 0; position < rows.length; position += 1) {
    if (isReadableChapter(rows[position])) return rowIdxOf(rows[position], position);
  }
  return null;
}

/** Last readable chapter idx (1-based), or `null` when every row is blank. */
export function lastReadableChapter(source) {
  const rows = rowsOf(source);
  if (rows.length === 0) return chapterCountOf(source);
  if (!hasReadableEvidence(rows)) return rowIdxOf(rows[rows.length - 1], rows.length - 1);
  for (let position = rows.length - 1; position >= 0; position -= 1) {
    if (isReadableChapter(rows[position])) return rowIdxOf(rows[position], position);
  }
  return null;
}

/** "front" | "blank" | "back" for a blank row, or `null` for a readable row. */
export function chapterMatterKind(source, chapterIdx) {
  const rows = rowsOf(source);
  const position = positionOf(rows, chapterIdx);
  if (rows.length === 0 || position < 0 || isReadableChapter(rows[position])) return null;
  if (!hasReadableEvidence(rows)) return null;
  let readableBefore = false;
  let readableAfter = false;
  for (let index = 0; index < rows.length; index += 1) {
    if (!isReadableChapter(rows[index])) continue;
    if (index < position) readableBefore = true;
    else readableAfter = true;
  }
  if (!readableBefore) return "front";
  if (!readableAfter) return "back";
  return "blank";
}

/** Nearest readable row in `direction`, or `null` at that end of the work. */
export function adjacentReadableChapter(source, chapterIdx, direction) {
  const rows = rowsOf(source);
  const position = positionOf(rows, chapterIdx);
  if (position < 0) return null;
  const step = direction < 0 ? -1 : 1;
  if (!hasReadableEvidence(rows)) {
    const neighbor = position + step;
    return neighbor >= 0 && neighbor < rows.length ? rowIdxOf(rows[neighbor], neighbor) : null;
  }
  for (let index = position + step; index >= 0 && index < rows.length; index += step) {
    if (isReadableChapter(rows[index])) return rowIdxOf(rows[index], index);
  }
  return null;
}

/** Readable previous/next targets for the chapter navigation bar (`null` = end). */
export function chapterNavigation(source, chapterIdx) {
  const rows = rowsOf(source);
  if (rows.length === 0) {
    const count = chapterCountOf(source);
    return { previous: chapterIdx > 1 ? chapterIdx - 1 : null, next: chapterIdx < count ? chapterIdx + 1 : null };
  }
  return { previous: adjacentReadableChapter(source, chapterIdx, -1), next: adjacentReadableChapter(source, chapterIdx, 1) };
}

/** Opening target: readable request, else readable saved row, else first readable. */
export function resolveOpeningChapter(source, requested, progress) {
  const rows = rowsOf(source);
  const wanted = Math.max(1, Math.floor(Number(requested) || 1));
  if (rows.length === 0) return wanted;
  const clamped = Math.min(wanted, rows.length);
  const savedRaw = Number(progress?.chapterIdx ?? progress?.chapter_idx);
  const saved = Number.isFinite(savedRaw) && savedRaw >= 1 ? Math.floor(savedRaw) : null;
  if (isReadableChapterAt(source, clamped)) return clamped;
  if (saved !== null && isReadableChapterAt(source, saved)) return saved;
  return firstReadableChapter(source) ?? clamped;
}

/** Jump/step target: skips blank rows in the travel direction (null = no target). */
export function resolveChapterTarget(source, requested, direction = 1) {
  const rows = rowsOf(source);
  const wanted = Math.max(1, Math.floor(Number(requested) || 1));
  if (rows.length === 0) return Math.min(wanted, chapterCountOf(source));
  const clamped = Math.min(wanted, rows.length);
  if (isReadableChapterAt(source, clamped)) return clamped;
  const step = direction < 0 ? -1 : 1;
  const ahead = adjacentReadableChapter(source, clamped, step);
  if (ahead !== null) return ahead;
  return adjacentReadableChapter(source, clamped, -step);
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

/** Normalizes an optional deep-link anchor (`{blockIdx, charOffset}`). */
export function normalizeAnchorOption(anchor) {
  if (!anchor || typeof anchor !== "object") return null;
  const block = Math.floor(Number(anchor.blockIdx ?? anchor.block_idx));
  const offset = Math.floor(Number(anchor.charOffset ?? anchor.char_offset));
  if (!Number.isFinite(block) || block < 0) return null;
  return { blockIdx: block, charOffset: Number.isFinite(offset) && offset > 0 ? offset : 0 };
}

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
    neighbors: options.neighbors ?? null,
    initialPosition: options.initialPosition === "end" ? "end" : "start",
    prefs: options.prefs ?? null,
    progress: options.progress ?? null,
    initialAnchor: normalizeAnchorOption(options.initialAnchor ?? options.anchor),
    typography: options.typography ?? null,
    signal: options.signal ?? null,
    searchLimit: Math.max(1, Math.floor(Number(options.searchLimit ?? 500)) || 500),
    autoPrefetch: Number.isFinite(Number(options.autoPrefetch)) ? Math.max(0, Number(options.autoPrefetch)) : TEXT_CACHE_AUTO_PREFETCH,
    onProgress: typeof options.onProgress === "function" ? options.onProgress : null,
    onStatus: typeof options.onStatus === "function" ? options.onStatus : null,
    onChapter: typeof options.onChapter === "function" ? options.onChapter : null,
    onNavigateWork: typeof options.onNavigateWork === "function" ? options.onNavigateWork : null,
    onPrefs: typeof options.onPrefs === "function" ? options.onPrefs : null,
    onBack: typeof options.onBack === "function" ? options.onBack : null,
    onFetchImage: typeof options.onFetchImage === "function" ? options.onFetchImage : null,
    isOnline: typeof options.isOnline === "function" ? options.isOnline : () => (typeof navigator === "undefined" ? true : navigator.onLine !== false),
  };
}
