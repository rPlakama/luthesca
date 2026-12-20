/**
 * Luthesca — response normalizers for the `/api/v1` contract (T4.3).
 *
 * Split out of `api.js` to keep every web module inside the project's 800-LOC
 * modularity ceiling. Pure data mapping: snake_case/camelCase tolerance for the
 * Axum responses, encoded JSON columns and the series summary projection.
 * `api.js` re-exports the public names so existing imports keep working.
 */

export function pickList(payload, keys = []) {
  if (Array.isArray(payload)) return payload;
  if (!payload || typeof payload !== "object") return [];
  for (const key of keys) if (Array.isArray(payload[key])) return payload[key];
  if (payload.data !== undefined) return pickList(payload.data, keys);
  return [];
}

function parseJsonString(value, fallback) {
  if (typeof value !== "string") return fallback;
  try { return JSON.parse(value); } catch { return fallback; }
}

export function normalizeAccount(raw) {
  if (!raw || typeof raw !== "object") return null;
  const id = raw.id ?? raw.account_id ?? raw.accountId;
  if (id === undefined || id === null || id === "") return null;
  const prefs = raw.prefs ?? parseJsonString(raw.prefs_json, {}) ?? {};
  return {
    id: String(id),
    username: String(raw.username ?? raw.name ?? ""),
    displayName: String(raw.display_name ?? raw.displayName ?? raw.username ?? ""),
    role: String(raw.role ?? "user"),
    active: raw.is_active === undefined ? true : Boolean(raw.is_active),
    prefs: prefs && typeof prefs === "object" ? prefs : {},
    createdAt: raw.created_at ?? null,
    libraries: Array.isArray(raw.libraries) ? raw.libraries.map(normalizeLibrary) : [],
  };
}

export function normalizeLibrary(raw) {
  if (!raw || typeof raw !== "object") return null;
  return {
    id: String(raw.id ?? raw.library_id ?? ""),
    name: String(raw.name ?? raw.title ?? "Library"),
    mediaType: String(raw.media_type ?? raw.mediaType ?? ""),
    enabled: raw.enabled === undefined ? true : Boolean(raw.enabled),
    paths: Array.isArray(raw.paths) ? raw.paths : parseJsonString(raw.paths_json, []),
    lastScanAt: raw.last_scan_at ?? null,
    lastScanMs: raw.last_scan_ms ?? null,
  };
}

/**
 * Authoritative whole-work fraction (`ProgressView.total_pct`, 0..1).
 *
 * Returns `null` when the field is absent so callers can fall back to the
 * legacy chapter-relative `pct` (older servers); malformed/out-of-range values
 * are clamped rather than trusted.
 */
function unitFraction(value) {
  if (value === undefined || value === null) return null;
  const number = Number(value);
  if (!Number.isFinite(number)) return null;
  return Math.max(0, Math.min(1, number));
}

export function normalizeProgress(raw) {
  if (!raw || typeof raw !== "object") return null;
  return {
    chapterIdx: Number(raw.chapter_idx ?? raw.chapterIdx ?? 1) || 1,
    pageIdx: Number(raw.page_idx ?? raw.pageIdx ?? 0) || 0,
    blockIdx: Number(raw.block_idx ?? raw.blockIdx ?? 0) || 0,
    charOffset: Number(raw.char_offset ?? raw.charOffset ?? 0) || 0,
    // `pct` stays chapter-relative (legacy contract); display code must use the
    // whole-work `totalPct` through `views/ui.js`'s `pct()` helper.
    pct: Number(raw.pct ?? 0) || 0,
    totalPct: unitFraction(raw.total_pct ?? raw.totalPct ?? null),
    finishedAt: raw.finished_at ?? raw.finishedAt ?? null,
    completed: Boolean(raw.completed),
    updatedAt: raw.updated_at ?? raw.updatedAt ?? null,
  };
}

export function normalizeWorkTranslation(raw) {
  if (!raw || typeof raw !== "object") return null;
  const targetLang = raw.target_lang ?? raw.targetLang ?? null;
  const title = raw.title ? String(raw.title) : null;
  const summaryHtml = raw.summary_html ?? raw.summaryHtml ?? null;
  const chaptersRaw = raw.translated_chapters ?? raw.translatedChapters ?? [];
  const translatedChapters = Array.isArray(chaptersRaw)
    ? chaptersRaw.map((n) => Number(n)).filter((n) => Number.isFinite(n) && n > 0)
    : [];
  if (!title && !summaryHtml && translatedChapters.length === 0) return null;
  return {
    targetLang: targetLang ? String(targetLang) : null,
    title,
    summaryHtml: summaryHtml ? String(summaryHtml) : null,
    translatedChapters,
  };
}

export function normalizeWork(raw) {
  if (!raw || typeof raw !== "object") return null;
  const id = raw.id ?? raw.work_id;
  if (id === undefined || id === null) return null;
  const chapters = Array.isArray(raw.chapters) ? raw.chapters.map(normalizeChapter) : [];
  const palette = normalizePalette(raw.palette ?? raw.cover_palette ?? null);
  const seedValue = raw.cover_seed ?? raw.coverSeed ?? raw.seed ?? palette?.seed ?? null;
  return {
    id: String(id),
    libraryId: raw.library_id ?? null,
    seriesId: raw.series_id ?? null,
    seriesTitle: raw.series_title ?? null,
    seriesOrder: raw.series_order ?? null,
    mediaType: String(raw.media_type ?? raw.mediaType ?? "book"),
    format: String(raw.format ?? ""),
    renderPipeline: String(raw.render_pipeline ?? raw.renderPipeline ?? "text"),
    title: String(raw.title ?? "Untitled"),
    author: raw.author ?? null,
    summary: raw.summary ?? null,
    language: raw.language ?? null,
    coverUrl: raw.cover_url ?? raw.coverUrl ?? raw.cover?.thumb_url ?? raw.cover?.full_url ?? null,
    coverSeed: normalizeSeed(seedValue),
    colorfulness: Number(raw.colorfulness ?? raw.cover_colorfulness ?? palette?.colorfulness ?? 0) || 0,
    palette,
    pageCount: Number(raw.page_count ?? raw.pageCount ?? 0) || 0,
    chapterCount: Number(raw.chapter_count ?? raw.chapterCount ?? chapters.length ?? 0) || 0,
    tags: Array.isArray(raw.tags) ? raw.tags.map((tag) => (typeof tag === "string" ? tag : String(tag?.name ?? ""))).filter(Boolean) : [],
    addedAt: raw.added_at ?? raw.addedAt ?? null,
    updatedAt: raw.updated_at ?? raw.updatedAt ?? null,
    progress: normalizeProgress(raw.progress),
    chapters,
    translation: normalizeWorkTranslation(raw.translation),
  };
}

export function normalizeChapter(raw) {
  if (!raw || typeof raw !== "object") return null;
  return {
    idx: Number(raw.idx ?? raw.chapter_idx ?? raw.chapterIdx ?? 0) || 0,
    title: String(raw.title ?? `Chapter ${raw.idx ?? ""}`),
    href: raw.href ?? null,
    pageCount: Number(raw.page_count ?? raw.pageCount ?? 0) || 0,
    wordCount: Number(raw.word_count ?? raw.wordCount ?? 0) || 0,
  };
}

function normalizePalette(raw) {
  if (!raw || typeof raw !== "object") return null;
  const dark = raw.dark ?? raw.dark_json ?? null;
  const light = raw.light ?? raw.light_json ?? null;
  const parse = (value) => (typeof value === "string" ? parseJsonString(value, null) : value);
  const darkMap = parse(dark);
  const lightMap = parse(light);
  if (!darkMap && !lightMap) return null;
  return {
    dark: darkMap,
    light: lightMap,
    seed: raw.seed ?? null,
    colorfulness: Number(raw.colorfulness ?? 0) || 0,
    generator: raw.generator ?? null,
  };
}

/** Server palette seeds are ARGB u32/i32 numbers; accept hex strings too. */
function normalizeSeed(value) {
  if (typeof value === "string") return /^#[0-9a-f]{6}$/i.test(value) ? value : null;
  const numeric = Number(value);
  if (Number.isFinite(numeric) && numeric !== 0) {
    const rgb = (numeric >>> 0) & 0xffffff;
    return `#${rgb.toString(16).padStart(6, "0")}`;
  }
  return null;
}

export function normalizeSearchResults(payload) {
  if (!payload || typeof payload !== "object") {
    const list = Array.isArray(payload) ? payload : [];
    return { results: list.map(normalizeWork).filter(Boolean), total: list.length, engine: null, tookMs: null };
  }
  const list = pickList(payload, ["results", "works", "items", "hits"]);
  const engine = payload.engine
    ?? payload.backend
    ?? (payload.nucleo_used ? "nucleo" : null)
    ?? (payload.fts_used ? "fts5" : null);
  return {
    results: list.map(normalizeWork).filter(Boolean),
    total: Number(payload.total ?? payload.count ?? list.length) || 0,
    engine,
    tookMs: payload.took_ms ?? payload.tookMs ?? null,
  };
}

/** Series index/detail row (`GET /api/v1/series` + `/series/{id}`). */
export function normalizeSeries(raw) {
  if (!raw || typeof raw !== "object") return null;
  const id = raw.id ?? raw.series_id;
  if (id === undefined || id === null || id === "") return null;
  const coverWorkId = raw.cover_work_id ?? raw.coverWorkId ?? null;
  const listOf = (value) => (Array.isArray(value) ? value.map(String).filter(Boolean) : []);
  const coverUrl = raw.cover_url ?? raw.coverUrl
    ?? (coverWorkId ? `/api/v1/works/${encodeURIComponent(String(coverWorkId))}/cover?size=thumb` : null);
  return {
    id: String(id),
    libraryId: raw.library_id ?? raw.libraryId ?? null,
    title: String(raw.title ?? "Untitled series"),
    author: raw.author ?? null,
    summary: raw.summary ?? null,
    status: raw.status ?? null,
    releaseYear: raw.release_year ?? raw.releaseYear ?? null,
    metadataLocked: Boolean(raw.metadata_locked ?? raw.metadataLocked),
    lockedFields: listOf(raw.locked_fields ?? raw.lockedFields),
    matchStatus: raw.match_status ?? raw.matchStatus ?? "unmatched",
    matchProvider: raw.match_provider ?? raw.matchProvider ?? null,
    tags: listOf(raw.tags),
    externalIds: Array.isArray(raw.external_ids ?? raw.externalIds)
      ? (raw.external_ids ?? raw.externalIds)
      : [],
    palette: normalizePalette(raw.palette),
    workCount: Number(raw.work_count ?? raw.workCount ?? 0) || 0,
    coverWorkId: coverWorkId ? String(coverWorkId) : null,
    coverUrl,
    mediaTypes: listOf(raw.media_types ?? raw.mediaTypes),
    formats: listOf(raw.formats ?? raw.format),
    updatedAt: raw.updated_at ?? raw.updatedAt ?? null,
  };
}
