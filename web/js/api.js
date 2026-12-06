/**
 * Luthesca — single fetch layer for the `/api/v1` contract (T4.3, §3.2).
 *
 * All UI traffic funnels through here: same-origin cookies,
 * `X-Luthesca-CSRF` on unsafe methods (issued by login/me as `csrf_token`),
 * typed errors by status (401/403/404/410/429/5xx), ETag/`If-None-Match`
 * revalidation, `sendBeacon` progress writes (`?csrf_token=` fallback) and the
 * `/api/v1/events` SSE helper. Zero bundler/framework/inline scripts.
 */

const API_PREFIX = "/api/v1";
const CSRF_HEADER = "X-Luthesca-CSRF";
const SAFE_METHODS = new Set(["GET", "HEAD", "OPTIONS"]);
const JSON_MIME = "application/json";
const SSE_EVENT_NAMES = [
  "hello",
  "ready",
  "scan",
  "scan-start",
  "scan_start",
  "scan-progress",
  "scan_progress",
  "scan-update",
  "scan-complete",
  "scan_complete",
  "scan-done",
  "scan-error",
  "scan_error",
  "checkpoint",
  "flush",
  "shutdown",
  "progress",
  "message",
];

let csrfToken = null;

/** Typed API failure (`status` 0 = no HTTP response). */
export class ApiError extends Error {
  constructor(message, options = {}) {
    super(message);
    this.name = new.target.name;
    this.status = Number(options.status) || 0;
    this.code = options.code ?? null;
    this.details = options.details ?? null;
    this.retryAfterMs = Number.isFinite(options.retryAfterMs) ? options.retryAfterMs : null;
    this.url = options.url ?? null;
    this.method = options.method ?? null;
    if (options.cause !== undefined) this.cause = options.cause;
  }

  get isAuth() { return this.status === 401; }
  get isForbidden() { return this.status === 403; }
  get isRateLimited() { return this.status === 429; }
}


export class NetworkError extends ApiError {
  constructor(message = "network request failed", options = {}) {
    super(message, { ...options, status: 0 });
  }
}

/** Session valid but the account cannot touch the resource. */
export class ForbiddenError extends ApiError {}
export class UnauthenticatedError extends ApiError {}
export class GoneError extends ApiError {}
export class RateLimitedError extends ApiError {}

export function setCsrfToken(value) {
  csrfToken = typeof value === "string" && value !== "" ? value : null;
  return csrfToken;
}
export const getCsrfToken = () => csrfToken;

function emit(name, detail) {
  if (typeof window === "undefined" || typeof window.dispatchEvent !== "function") return;
  try {
    window.dispatchEvent(new CustomEvent(name, { detail }));
  } catch {
    /* never let telemetry break a request */
  }
}

function isAbsoluteUrl(path) {
  return /^[a-z][a-z0-9+.-]*:/i.test(path) || path.startsWith("//");
}

/** Build `/api/v1/...` URLs from prefixed or bare paths. */
export function apiUrl(path, query) {
  const raw = String(path ?? "");
  let url;
  if (isAbsoluteUrl(raw)) {
    url = new URL(raw);
  } else if (raw.startsWith(`${API_PREFIX}/`) || raw === API_PREFIX || raw.startsWith("/health")) {
    url = new URL(raw, location.origin);
  } else if (raw.startsWith("/")) {
    url = new URL(`${API_PREFIX}${raw}`, location.origin);
  } else {
    url = new URL(`${API_PREFIX}/${raw}`, location.origin);
  }
  if (query) {
    for (const [key, value] of Object.entries(query)) {
      if (value === undefined || value === null || value === "") continue;
      if (Array.isArray(value)) {
        for (const entry of value) url.searchParams.append(key, String(entry));
      } else {
        url.searchParams.set(key, String(value));
      }
    }
  }
  return url;
}

function retryAfterMs(response) {
  const header = response.headers?.get?.("retry-after");
  if (!header) return null;
  const seconds = Number(header);
  if (Number.isFinite(seconds) && seconds >= 0) return Math.round(seconds * 1000);
  const at = Date.parse(header);
  return Number.isFinite(at) ? Math.max(0, at - Date.now()) : null;
}

function errorFrom(status, body, response, method, url) {
  const envelope = body && typeof body === "object" ? (body.error ?? body) : null;
  const code =
    (envelope && typeof envelope === "object" && (envelope.code ?? envelope.error_code)) || null;
  const message =
    (envelope && typeof envelope === "object" && (envelope.message ?? envelope.detail)) ||
    (typeof body === "string" && body.trim() !== "" ? body.trim().slice(0, 300) : "") ||
    `${method} ${url.pathname} failed with HTTP ${status}`;
  const details =
    (envelope && typeof envelope === "object" && envelope.details) ||
    (body && typeof body === "object" ? body.details ?? null : null);
  const common = {
    status,
    code,
    details,
    retryAfterMs: status === 429 ? retryAfterMs(response) : null,
    url: url.pathname + url.search,
    method,
  };
  if (status === 401) return new UnauthenticatedError(message, { ...common, code: code ?? "unauthenticated" });
  if (status === 403) return new ForbiddenError(message, common);
  if (status === 410) return new GoneError(message, common);
  if (status === 429) return new RateLimitedError(message, common);
  return new ApiError(message, common);
}

async function readResponseBody(response) {
  if (response.status === 204 || response.status === 205 || response.status === 304) {
    return null;
  }
  let text = "";
  try {
    text = await response.text();
  } catch {
    return null;
  }
  if (text === "") return null;
  const contentType = response.headers?.get?.("content-type") ?? "";
  if (/json/i.test(contentType) || /^\s*[[{]/.test(text)) {
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  }
  return text;
}

/** Core request: resolves `{ status, data, etag, notModified, headers }`. */
export async function request(path, options = {}) {
  const method = String(options.method ?? "GET").toUpperCase();
  const url = apiUrl(path, options.query);
  const fetchImpl = options.fetchImpl ?? (typeof fetch === "function" ? fetch : null);
  if (!fetchImpl) throw new NetworkError("fetch() is unavailable", { url: url.pathname, method });
  const headers = {
    Accept: options.accept ?? "application/json, text/plain;q=0.9, */*;q=0.1",
    ...(options.headers ?? {}),
  };
  let body;
  if (options.body !== undefined && options.body !== null) {
    if (
      typeof FormData !== "undefined" && options.body instanceof FormData
    ) {
      body = options.body;
    } else if (typeof options.body === "string") {
      body = options.body;
      if (!headers["Content-Type"]) headers["Content-Type"] = "text/plain; charset=utf-8";
    } else {
      body = JSON.stringify(options.body);
      headers["Content-Type"] = JSON_MIME;
    }
  }
  if (options.ifNoneMatch) headers["If-None-Match"] = options.ifNoneMatch;
  if (!SAFE_METHODS.has(method) && csrfToken) headers[CSRF_HEADER] = csrfToken;

  let response;
  try {
    response = await fetchImpl(url.toString(), {
      method,
      headers,
      body,
      credentials: "same-origin",
      signal: options.signal,
      keepalive: options.keepalive === true,
      redirect: "follow",
    });
  } catch (error) {
    if (error && (error.name === "AbortError" || error.code === 20)) throw error;
    const failure = new NetworkError(`network request failed: ${error?.message ?? error}`, {
      cause: error,
      url: url.pathname + url.search,
      method,
    });
    emit("luthesca:network-error", { error: failure });
    throw failure;
  }

  const etag = response.headers?.get?.("etag") ?? null;
  if (response.status === 304) {
    return { status: 304, data: null, etag, notModified: true, headers: response.headers };
  }
  const data = await readResponseBody(response);
  if (!response.ok) {
    const error = errorFrom(response.status, data, response, method, url);
    if (error.status === 401) emit("luthesca:unauthorized", { error });
    if (error.status === 403) emit("luthesca:forbidden", { error });
    throw error;
  }
  return { status: response.status, data, etag, notModified: false, headers: response.headers };
}

/** Request + parsed body. */
export async function requestData(path, options = {}) {
  const { data } = await request(path, options);
  return data;
}

/** Raw Response passthrough (binary media/downloads). */
export async function requestRaw(path, options = {}) {
  const url = apiUrl(path, options.query);
  const fetchImpl = options.fetchImpl ?? fetch;
  const headers = { ...(options.headers ?? {}) };
  if (!SAFE_METHODS.has(String(options.method ?? "GET").toUpperCase()) && csrfToken) {
    headers[CSRF_HEADER] = csrfToken;
  }
  try {
    return await fetchImpl(url.toString(), {
      method: options.method ?? "GET",
      headers,
      credentials: "same-origin",
      signal: options.signal,
    });
  } catch (error) {
    throw new NetworkError(`network request failed: ${error?.message ?? error}`, {
      cause: error,
      url: url.pathname,
      method: options.method ?? "GET",
    });
  }
}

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

export function normalizeProgress(raw) {
  if (!raw || typeof raw !== "object") return null;
  return {
    chapterIdx: Number(raw.chapter_idx ?? raw.chapterIdx ?? 1) || 1,
    pageIdx: Number(raw.page_idx ?? raw.pageIdx ?? 0) || 0,
    blockIdx: Number(raw.block_idx ?? raw.blockIdx ?? 0) || 0,
    charOffset: Number(raw.char_offset ?? raw.charOffset ?? 0) || 0,
    pct: Number(raw.pct ?? 0) || 0,
    completed: Boolean(raw.completed),
    updatedAt: raw.updated_at ?? raw.updatedAt ?? null,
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

export const auth = {
  /** GET /api/v1/setup — `{ needs_setup, registration_enabled }` or 404/410 when locked. */
  async setupStatus(options = {}) {
    try {
      const data = await requestData("/setup", options);
      const needsSetup = data?.needs_setup ?? data?.needsSetup ?? data?.required ?? true;
      // REG-FE: registration_enabled = setup complete + operator enabled it.
      const registrationEnabled = Boolean(data?.registration_enabled ?? data?.registrationEnabled);
      return { needsSetup: Boolean(needsSetup), locked: false, registrationEnabled, data };
    } catch (error) {
      if (error.status === 404 || error.status === 410) return { needsSetup: false, locked: true, registrationEnabled: false };
      throw error;
    }
  },

  /** POST /api/v1/setup — one-time admin creation. */
  async setup({ username, displayName, password }, options = {}) {
    const body = { username, display_name: displayName ?? username, password };
    const data = await requestData("/setup", { ...options, method: "POST", body });
    return { account: normalizeAccount(data?.account ?? data), data };
  },

  /** POST /api/v1/auth/login — sets the session cookie + CSRF token. */
  async login({ username, password }, options = {}) {
    const data = await requestData("/auth/login", { ...options, method: "POST", body: { username, password } });
    return finishAuth(data);
  },

  /**
   * POST /api/v1/auth/register — config-gated signup (201); same envelope as
   * login (`{ account, csrf_token }` + HttpOnly cookie), so it reuses
   * `finishAuth()` and auto-signs the new role=user account in.
   */
  async register({ username, displayName, password }, options = {}) {
    const display = String(displayName ?? "").trim();
    const body = { username, password, ...(display !== "" ? { display_name: display } : {}) };
    const data = await requestData("/auth/register", { ...options, method: "POST", body });
    return finishAuth(data);
  },

  /** GET /api/v1/auth/me — profile, libraries, CSRF token. */
  async me(options = {}) {
    const data = await requestData("/auth/me", options);
    return finishAuth(data);
  },

  /** POST /api/v1/auth/logout — revokes the session + clears the cookie. */
  async logout(options = {}) {
    try {
      await request("/auth/logout", { ...options, method: "POST", body: {} });
    } finally {
      setCsrfToken(null);
    }
  },
};

function finishAuth(payload) {
  const account = normalizeAccount(payload?.account ?? payload?.user ?? payload);
  const token = payload?.csrf_token ?? payload?.csrfToken ?? payload?.csrf ?? null;
  if (token) setCsrfToken(token);
  const libraries = pickList(payload, ["libraries"]).map(normalizeLibrary).filter(Boolean);
  return {
    account,
    libraries: libraries.length > 0 ? libraries : account?.libraries ?? [],
    csrfToken: token ?? csrfToken,
    session: payload?.session ?? null,
    raw: payload,
  };
}

export const libraries = {
  async list(options = {}) {
    const data = await requestData("/libraries", options);
    return pickList(data, ["libraries", "roots", "items"]).map(normalizeLibrary).filter(Boolean);
  },
};

export function coverUrl(workId, size = "thumb", revision) {
  const params = new URLSearchParams({ size });
  if (revision) params.set("v", String(revision));
  return `${API_PREFIX}/works/${encodeURIComponent(String(workId))}/cover?${params.toString()}`;
}

export function pageUrl(workId, index, revision) {
  const suffix = revision ? `?v=${encodeURIComponent(String(revision))}` : "";
  return `${API_PREFIX}/works/${encodeURIComponent(String(workId))}/pages/${encodeURIComponent(String(index))}${suffix}`;
}

export function chapterUrl(workId, index) {
  return `${API_PREFIX}/works/${encodeURIComponent(String(workId))}/chapters/${encodeURIComponent(String(index))}`;
}

export const works = {
  /**
   * GET /api/v1/works — keyset paginated catalog list.
   * Contract query keys: library_id, media_type, tag, status, sort, cursor, limit.
   */
  async list(params = {}, options = {}) {
    const {
      libraryId, mediaType, tag, status, sort, cursor, limit, q, signal,
    } = params;
    // The Axum router accepts only `title|added|updated|series`; older call
    // sites used "recent" for the updated_at ordering (400 otherwise).
    const querySort = sort === "recent" ? "updated" : sort;
    const data = await requestData("/works", {
      ...options,
      signal: signal ?? options.signal,
      query: {
        library_id: libraryId,
        media_type: mediaType,
        tag,
        status,
        sort: querySort,
        cursor,
        limit,
        q,
      },
    });
    const items = pickList(data, ["works", "items"]);
    return {
      works: items.map(normalizeWork).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
      total: data?.total ?? null,
    };
  },

  /** GET /api/v1/works/{id} — metadata, chapters, cover palette, progress. */
  async get(workId, options = {}) {
    const data = await requestData(`/works/${encodeURIComponent(String(workId))}`, options);
    return normalizeWork(data?.work ?? data?.data ?? data);
  },

  /** GET chapter — sanitized HTML or `{ html | body }` JSON (TextCache accepts both). */
  async chapter(workId, idx, options = {}) {
    const { data, etag, status } = await request(chapterUrl(workId, idx), {
      ...options,
      headers: { Accept: "text/html, application/json;q=0.9, text/plain;q=0.8", ...(options.headers ?? {}) },
    });
    return { data, etag, status };
  },

  coverUrl,
  pageUrl,
};

export const progress = {
  /** PUT /api/v1/progress/{work_id} — WAL commit, zero fsync (batched). */
  async put(workId, payload, options = {}) {
    return requestData(`/progress/${encodeURIComponent(String(workId))}`, {
      ...options,
      method: "PUT",
      body: payload,
      keepalive: true,
    });
  },

  /** Progress arrives with GET /api/v1/works/{id} (no standalone GET in §3.2). */
  async get(workId, options = {}) {
    const work = await works.get(workId, options);
    return work?.progress ?? null;
  },
};

export const bookmarks = {
  async list(options = {}) {
    return pickList(await requestData("/bookmarks", options), ["bookmarks", "items"]);
  },
  async create(payload, options = {}) {
    return requestData("/bookmarks", { ...options, method: "POST", body: payload });
  },
  async remove(id, options = {}) {
    return requestData(`/bookmarks/${encodeURIComponent(String(id))}`, { ...options, method: "DELETE" });
  },
};

export const collections = {
  async list(options = {}) {
    const data = await requestData("/collections", options);
    return pickList(data, ["collections", "items"]);
  },
  async get(id, options = {}) {
    const data = await requestData(`/collections/${encodeURIComponent(String(id))}`, options);
    // Tolerant envelope: `{ collection, works }`, `{ collection, items }` or a bare row.
    if (data && typeof data === "object" && data.collection && typeof data.collection === "object") {
      return {
        ...data.collection,
        works: Array.isArray(data.works) ? data.works : data.collection.works,
        items: Array.isArray(data.items) ? data.items : data.collection.items,
      };
    }
    return data;
  },
  async create(payload, options = {}) {
    return requestData("/collections", { ...options, method: "POST", body: payload });
  },
  async patch(id, payload, options = {}) {
    return requestData(`/collections/${encodeURIComponent(String(id))}`, {
      ...options, method: "PATCH", body: payload,
    });
  },
  async remove(id, options = {}) {
    return requestData(`/collections/${encodeURIComponent(String(id))}`, { ...options, method: "DELETE" });
  },
  // NOTE: ordering updates go through `patch(id, { items: [workId…] })` —
  // the Axum router exposes no /collections/{id}/items sub-routes.
};

export const prefs = {
  /** PATCH /api/v1/prefs — theme, M3 color knobs, reader typography. */
  async patch(patch, options = {}) {
    return requestData("/prefs", { ...options, method: "PATCH", body: patch });
  },
};

export const search = {
  /** GET /api/v1/search?q=&engine=&limit= — hybrid nucleo + FTS5. */
  async query(q, params = {}, options = {}) {
    const { limit = 20, engine } = params;
    const data = await requestData("/search", {
      ...options,
      query: { q, engine, limit },
    });
    return normalizeSearchResults(data);
  },
};

export const admin = {
  async accounts(options = {}) {
    return pickList(await requestData("/admin/accounts", options), ["accounts", "users", "items"]);
  },
  async createAccount(payload, options = {}) {
    return requestData("/admin/accounts", { ...options, method: "POST", body: payload });
  },
  async patchAccount(id, payload, options = {}) {
    return requestData(`/admin/accounts/${encodeURIComponent(String(id))}`, {
      ...options, method: "PATCH", body: payload,
    });
  },
  async scan(payload = {}, options = {}) {
    const body = payload && payload.library_id ? { library_id: payload.library_id } : {};
    return requestData("/admin/scan", { ...options, method: "POST", body });
  },
  async flush(options = {}) {
    return requestData("/admin/flush", { ...options, method: "POST", body: {} });
  },
  async diagnostics(options = {}) {
    return requestData("/admin/diagnostics", options);
  },
};

/** Subscribe to `/api/v1/events`; native reconnect + capped backoff on CLOSED. */
export function connectEvents(handlers = {}) {
  const EventSourceImpl =
    handlers.EventSourceImpl ?? (typeof EventSource === "function" ? EventSource : null);
  if (!EventSourceImpl) {
    return { close() {}, source: null, status: "unsupported" };
  }
  let source = null;
  let closed = false;
  let attempt = 0;
  let retryTimer = 0;
  const baseRetry = Number.isFinite(handlers.retryMs) ? handlers.retryMs : 1500;

  const reportStatus = (status, detail) => {
    if (handlers.onStatus) handlers.onStatus(status, detail);
    emit("luthesca:sse-status", { status, ...detail });
  };

  const handle = (name) => (event) => {
    attempt = 0;
    let payload = null;
    try {
      payload = event?.data ? JSON.parse(event.data) : null;
    } catch {
      payload = event?.data ?? null;
    }
    const detail = { type: name, payload, lastEventId: event?.lastEventId ?? null };
    if (handlers.onEvent) handlers.onEvent(detail);
    emit("luthesca:sse-event", detail);
  };

  const open = () => {
    if (closed) return;
    try {
      source = new EventSourceImpl(`${API_PREFIX}/events`, { withCredentials: true });
    } catch (error) {
      reportStatus("error", { error: String(error?.message ?? error) });
      scheduleReconnect();
      return;
    }
    for (const name of SSE_EVENT_NAMES) {
      if (name === "message") continue;
      source.addEventListener(name, handle(name));
    }
    source.addEventListener("open", () => reportStatus("open", {}));
    source.addEventListener("message", handle("message"));
    source.addEventListener("error", () => {
      if (closed) return;
      if (source.readyState === 2) {
        reportStatus("error", { readyState: 2 });
        if (handlers.onError) handlers.onError(new Error("event stream closed"));
        scheduleReconnect();
      } else {
        reportStatus("reconnecting", { readyState: source.readyState });
      }
    });
  };

  const scheduleReconnect = () => {
    if (closed || retryTimer) return;
    attempt += 1;
    const delay = Math.min(baseRetry * 2 ** Math.min(attempt - 1, 5), 30000);
    retryTimer = setTimeout(() => {
      retryTimer = 0;
      try { source?.close(); } catch { /* already closed */ }
      open();
    }, delay);
  };

  open();
  return {
    close() {
      closed = true;
      clearTimeout(retryTimer);
      retryTimer = 0;
      try { source?.close(); } catch { /* already closed */ }
    },
    get source() { return source; },
    get status() { return source?.readyState === 1 ? "open" : closed ? "closed" : "connecting"; },
  };
}

/** Pagehide-safe progress flush: keepalive fetch, then `sendBeacon` fallback. */
export function sendProgressBeacon(workId, payload) {
  const base = `${API_PREFIX}/progress/${encodeURIComponent(String(workId))}`;
  const queryUrl = csrfToken ? `${base}?csrf_token=${encodeURIComponent(csrfToken)}` : base;
  const body = JSON.stringify(payload);
  if (typeof fetch === "function") {
    try {
      fetch(base, {
        method: "PUT",
        headers: { "Content-Type": JSON_MIME, ...(csrfToken ? { [CSRF_HEADER]: csrfToken } : {}) },
        body,
        credentials: "same-origin",
        keepalive: true,
      }).catch(() => {});
      return true;
    } catch {
      /* fall through to sendBeacon */
    }
  }
  if (typeof navigator !== "undefined" && typeof navigator.sendBeacon === "function") {
    try {
      // The server's CSRF guard accepts `?csrf_token=` for beacon writes.
      return navigator.sendBeacon(queryUrl, new Blob([body], { type: JSON_MIME }));
    } catch {
      return false;
    }
  }
  return false;
}

export const api = {
  request,
  requestData,
  requestRaw,
  setCsrfToken,
  getCsrfToken,
  auth,
  libraries,
  works,
  progress,
  bookmarks,
  collections,
  prefs,
  search,
  admin,
  connectEvents,
  sendProgressBeacon,
  coverUrl,
  pageUrl,
  chapterUrl,
  CSRF_HEADER,
  API_PREFIX,
};

export default api;
