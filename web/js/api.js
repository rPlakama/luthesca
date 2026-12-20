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
  "hello", "ready", "scan", "scan-start", "scan_start", "scan-progress",
  "scan_progress", "scan-update", "scan-complete", "scan_complete", "scan-done",
  "scan-error", "scan_error", "checkpoint", "flush", "shutdown", "progress",
  "external_config_changed", "ao3_translation", "message",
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
        for (const entry of value) {
          if (entry === undefined || entry === null || entry === "") continue;
          url.searchParams.append(key, String(entry));
        }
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

import {
  normalizeAccount, normalizeChapter, normalizeLibrary, normalizeProgress,
  normalizeSearchResults, normalizeSeries, normalizeWork, normalizeWorkTranslation, pickList,
} from "./api_normalize.js";
// Admin client extracted to respect the 800-LOC ceiling; re-exported with `external.ao3`.
import { admin as adminBase } from "./api_admin.js";

export const admin = {
  ...adminBase,
  external: {
    ao3: {
      get: (options = {}) => requestData("/admin/external/ao3", options),
      patch: (body, options = {}) => requestData("/admin/external/ao3", { ...options, method: "PATCH", body }),
      pingFlaresolverr: (port, options = {}) => requestData("/admin/external/ao3/flaresolverr/ping", {
        ...options,
        method: "POST",
        body: port ? { port: Number(port) } : {},
      }),
      pingTranslation: (payload = {}, options = {}) => requestData("/admin/external/ao3/translation/ping", {
        ...options,
        method: "POST",
        body: payload,
      }),
    },
  },
};

export function normalizeFeatures(raw) {
  const f = raw && typeof raw === "object" ? raw : {};
  return {
    ao3Enabled: Boolean(f.ao3_enabled ?? f.ao3Enabled),
    ao3WritesEnabled: Boolean(f.ao3_writes_enabled ?? f.ao3WritesEnabled),
    ao3TranslationEnabled: Boolean(f.ao3_translation_enabled ?? f.ao3TranslationEnabled),
  };
}

// Re-exported for the views that imported them from `api.js` before the split.
export {
  normalizeAccount, normalizeChapter, normalizeLibrary, normalizeProgress,
  normalizeSearchResults, normalizeSeries, normalizeWork, normalizeWorkTranslation, pickList,
};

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
    teardownEventStream("logout"); // sign-out closes the shared SSE socket now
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
    features: normalizeFeatures(payload?.features),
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

export const series = {
  /** GET /api/v1/series — keyset-paginated series index (optional library, media_type, sort). */
  async list(params = {}, options = {}) {
    const { cursor, limit = 60, libraryId, library_id, mediaType, media_type, sort, signal } = params;
    const query = { cursor, limit, library_id: libraryId ?? library_id, media_type: mediaType ?? media_type, sort };
    const data = await requestData("/series", { ...options, signal: signal ?? options.signal, query });
    return {
      series: pickList(data, ["series", "items"]).map(normalizeSeries).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
    };
  },

  /** GET /api/v1/series/{id} — series hero plus the first page of its works. */
  async get(seriesId, params = {}, options = {}) {
    const { cursor, limit = 60, signal } = params;
    const data = await requestData(`/series/${enc(seriesId)}`, { ...options, signal: signal ?? options.signal, query: { cursor, limit } });
    return {
      series: normalizeSeries(data?.series ?? data),
      works: pickList(data, ["works", "items"]).map(normalizeWork).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
      continueWork: normalizeWork(data?.continue_work ?? data?.continueWork ?? null),
    };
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
  /** GET /api/v1/works — keyset paginated catalog list. */
  async list(params = {}, options = {}) {
    const { libraryId, mediaType, tag, status, sort, cursor, limit, q, signal } = params;
    const querySort = sort === "recent" ? "updated" : sort;
    const data = await requestData("/works", {
      ...options,
      signal: signal ?? options.signal,
      query: { library_id: libraryId, media_type: mediaType, tag, status, sort: querySort, cursor, limit, q },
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

  coverUrl, pageUrl,
  translate: (workId, payload = {}, opts = {}) => post(`/works/${enc(workId)}/translate`, payload, opts),
  cancelTranslation: (workId, opts = {}) => del(`/works/${enc(workId)}/translate`, opts),
  translateChapter: (workId, idx, payload = {}, opts = {}) => post(`/works/${enc(workId)}/chapters/${enc(idx)}/translate`, payload, opts),
  cancelChapterTranslation: (workId, idx, opts = {}) => del(`/works/${enc(workId)}/chapters/${enc(idx)}/translate`, opts),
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

  /** DELETE /api/v1/progress/{work_id} — clear progress / mark unread. */
  async clear(workId, options = {}) {
    return requestData(`/progress/${encodeURIComponent(String(workId))}`, {
      ...options,
      method: "DELETE",
    });
  },

  /** Progress arrives with GET /api/v1/works/{id} (no standalone GET in §3.2). */
  async get(workId, options = {}) {
    const work = await works.get(workId, options);
    return work?.progress ?? null;
  },
};

export const bookmarks = {
  list: async (opts = {}) => pickList(await requestData("/bookmarks", opts), ["bookmarks", "items"]),
  create: (payload, opts = {}) => post("/bookmarks", payload, opts),
  remove: (id, opts = {}) => del(`/bookmarks/${enc(id)}`, opts),
};

export const collections = {
  list: async (opts = {}) => pickList(await requestData("/collections", opts), ["collections", "items"]),
  async get(id, opts = {}) {
    const data = await requestData(`/collections/${enc(id)}`, opts);
    if (data && typeof data === "object" && data.collection && typeof data.collection === "object") {
      return {
        ...data.collection,
        works: Array.isArray(data.works) ? data.works : data.collection.works,
        items: Array.isArray(data.items) ? data.items : data.collection.items,
      };
    }
    return data;
  },
  create: (payload, opts = {}) => post("/collections", payload, opts),
  patch: (id, payload, opts = {}) => patch(`/collections/${enc(id)}`, payload, opts),
  remove: (id, opts = {}) => del(`/collections/${enc(id)}`, opts),
};

export const history = {
  list: (params = {}, opts = {}) => requestData("/history", { ...opts, query: { limit: params.limit } }),
  async continueReading(params = {}, opts = {}) {
    const data = await requestData("/history/continue", { ...opts, query: { limit: params.limit, library_id: params.libraryId } });
    return {
      works: pickList(data, ["works", "items"]).map(normalizeWork).filter(Boolean),
    };
  },
  clear: (opts = {}) => del("/history", opts),
  remove: (workId, opts = {}) => del(`/history/${enc(workId)}`, opts),
};

export const prefs = {
  patch: (body, opts = {}) => patch("/prefs", body, opts),
};

const enc = (value) => encodeURIComponent(String(value));

function normalizeSearchHit(raw) {
  if (!raw || typeof raw !== "object") return null;
  const ao3WorkId = raw.ao3_work_id ?? raw.ao3WorkId ?? null;
  const seriesId = raw.series_id ?? raw.seriesId ?? null;
  const rawKind = String(raw.kind ?? "").toLowerCase();
  const kind = rawKind === "series" || rawKind === "ao3" || rawKind === "work"
    ? rawKind
    : ao3WorkId ? "ao3" : (seriesId && raw.work_id == null && raw.id == null ? "series" : "work");
  const base = normalizeWork(raw) ?? {
    id: String(raw.id ?? seriesId ?? ao3WorkId ?? ""),
    title: String(raw.title ?? "Untitled"),
    author: raw.author ?? (Array.isArray(raw.authors) ? raw.authors.join(", ") : null),
    mediaType: String(raw.media_type ?? raw.mediaType ?? (kind === "ao3" ? "novel" : "book")),
    format: String(raw.format ?? ""),
    coverUrl: raw.cover_url ?? raw.coverUrl ?? null,
    updatedAt: raw.updated_at ?? raw.updatedAt ?? null,
  };
  if (!base.id) return null;
  return {
    ...base,
    kind,
    seriesId: seriesId != null ? String(seriesId) : (kind === "series" ? base.id : null),
    ao3WorkId: ao3WorkId != null ? String(ao3WorkId) : (kind === "ao3" ? base.id : null),
    fandoms: Array.isArray(raw.fandoms) ? raw.fandoms.map(String).filter(Boolean) : [],
    workCount: Number(raw.work_count ?? raw.workCount ?? 0) || 0,
    rating: raw.rating ?? null,
    wordCount: Number(raw.word_count ?? raw.wordCount ?? 0) || 0,
  };
}

export const search = {
  /** GET /api/v1/search?q=&engine=&limit=&scope= — hybrid nucleo + FTS5 + AO3. */
  async query(q, params = {}, options = {}) {
    const { limit = 20, engine, scope } = params;
    const data = await requestData("/search", {
      ...options,
      query: { q, engine, limit, scope },
    });
    const list = Array.isArray(data) ? data : pickList(data, ["results", "works", "items", "hits"]);
    const base = normalizeSearchResults(data);
    return {
      ...base,
      results: list.map(normalizeSearchHit).filter(Boolean),
    };
  },
};

const post = (path, body = {}, options = {}) => requestData(path, { ...options, method: "POST", body });
const patch = (path, body = {}, options = {}) => requestData(path, { ...options, method: "PATCH", body });
const del = (path, options = {}) => requestData(path, { ...options, method: "DELETE" });

export const ao3 = {
  session: {
    get: (opts = {}) => requestData("/ao3/session", opts),
    importCookies: (payload, opts = {}) => post("/ao3/session/cookies", payload, opts),
    handoff: (payload, opts = {}) => post("/ao3/session/handoff", payload, opts),
    login: (payload, opts = {}) => post("/ao3/session/login", payload, opts),
    logout: (opts = {}) => post("/ao3/session/logout", {}, opts),
    ping: (opts = {}) => post("/ao3/session/ping", {}, opts),
    refreshToken: (opts = {}) => post("/ao3/session/token", {}, opts),
  },
  cached: (query = {}, opts = {}) => requestData("/ao3/cached", { ...opts, query }),
  continueReading: (query = {}, opts = {}) => requestData("/ao3/continue", { ...opts, query }),
  search: (query = {}, opts = {}) => requestData("/ao3/search", { ...opts, query }),
  tagWorks: (tag, query = {}, opts = {}) => requestData(`/ao3/tags/${enc(tag)}/works`, { ...opts, query }),
  tags: (query = {}, opts = {}) => requestData("/ao3/tags", { ...opts, query }),
  fandoms: (medium, opts = {}) => requestData("/ao3/fandoms", { ...opts, query: typeof medium === "string" ? { medium } : medium }),
  autocomplete: (kind, term, opts = {}) => requestData("/ao3/autocomplete", { ...opts, query: { kind, term } }),
  list: (kind, query = {}, opts = {}) => requestData(`/ao3/lists/${enc(kind)}`, { ...opts, query }),
  work: (workId, opts = {}) => requestData(`/ao3/works/${enc(workId)}`, opts),
  chapter: (workId, idx, opts = {}) => requestData(`/ao3/works/${enc(workId)}/chapters/${enc(idx)}`, opts),
  fetchImage: (workId, url, opts = {}) => post("/ao3/images/fetch", { work_id: workId, url }, opts),
  saveProgress: (workId, payload, opts = {}) => requestData(`/ao3/works/${enc(workId)}/progress`, { ...opts, method: "PUT", body: payload, keepalive: true }),
  comments: (workId, query = {}, opts = {}) => requestData(`/ao3/works/${enc(workId)}/comments`, { ...opts, query }),
  postComment: (workId, payload, opts = {}) => post(`/ao3/works/${enc(workId)}/comments`, payload, opts),
  updateComment: (commentId, payload, opts = {}) => patch(`/ao3/comments/${enc(commentId)}`, payload, opts),
  deleteComment: (commentId, opts = {}) => del(`/ao3/comments/${enc(commentId)}`, opts),
  kudos: (workId, opts = {}) => post(`/ao3/works/${enc(workId)}/kudos`, {}, opts),
  subscribe: (workId, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/subscribe`, payload, opts),
  unsubscribe: (workId, opts = {}) => del(`/ao3/works/${enc(workId)}/subscribe`, opts),
  markForLater: (workId, opts = {}) => post(`/ao3/works/${enc(workId)}/mark-for-later`, {}, opts),
  markAsRead: (workId, opts = {}) => del(`/ao3/works/${enc(workId)}/mark-for-later`, opts),
  bookmark: (workId, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/bookmark`, payload, opts),
  updateBookmark: (bookmarkId, payload, opts = {}) => patch(`/ao3/bookmarks/${enc(bookmarkId)}`, payload, opts),
  deleteBookmark: (bookmarkId, opts = {}) => del(`/ao3/bookmarks/${enc(bookmarkId)}`, opts),
  audit: (query = {}, opts = {}) => requestData("/ao3/audit", { ...opts, query }),
  translation: {
    getPrefs: (opts = {}) => requestData("/ao3/translation/prefs", opts),
    patchPrefs: (payload, opts = {}) => patch("/ao3/translation/prefs", payload, opts),
    jobs: (query = {}, opts = {}) => requestData("/ao3/translation/jobs", { ...opts, query }),
    cancelActive: (opts = {}) => del("/ao3/translation/jobs", opts),
    translateWork: (workId, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/translate`, payload, opts),
    cancelWork: (workId, opts = {}) => del(`/ao3/works/${enc(workId)}/translate`, opts),
    start: (workId, idx, payload = {}, opts = {}) => post(`/ao3/works/${enc(workId)}/chapters/${enc(idx)}/translate`, payload, opts),
    cancel: (workId, idx, opts = {}) => del(`/ao3/works/${enc(workId)}/chapters/${enc(idx)}/translate`, opts),
  },
};

/* Shared `/api/v1/events` stream (bfcache-safe, ref-counted). */
const eventStream = {
  subscribers: new Set(), source: null, impl: null, retryMs: 1500, attempt: 0,
  retryTimer: 0, generation: 0, pageHidden: false, listening: false,
};
function streamFanOut(name, ...args) {
  for (const sub of eventStream.subscribers) {
    try { sub.handlers[name]?.(...args); } catch { /* isolate subscribers */ }
  }
}
function streamReport(status, detail = {}) {
  streamFanOut("onStatus", status, detail);
  emit("luthesca:sse-status", { status, ...detail });
}
function streamDispatch(detail) {
  streamFanOut("onEvent", detail);
  emit("luthesca:sse-event", detail);
}
/** Close the socket (idempotent) without touching subscribers/listeners. */
function streamCloseSource() {
  eventStream.generation += 1;
  clearTimeout(eventStream.retryTimer);
  eventStream.retryTimer = 0;
  const source = eventStream.source;
  eventStream.source = null;
  try { source?.close(); } catch { /* already closed */ }
}
function streamReconnect() {
  if (eventStream.pageHidden || eventStream.subscribers.size === 0 || eventStream.retryTimer) return;
  eventStream.attempt = Math.min(eventStream.attempt + 1, 6);
  const delay = Math.min(eventStream.retryMs * 2 ** (eventStream.attempt - 1), 30000);
  eventStream.retryTimer = setTimeout(() => {
    eventStream.retryTimer = 0;
    streamCloseSource();
    streamOpen();
  }, delay);
}
function streamOpen() {
  if (eventStream.source || eventStream.pageHidden || eventStream.subscribers.size === 0) return;
  if (typeof window === "undefined") return;
  const impl = eventStream.impl ?? (typeof EventSource === "function" ? EventSource : null);
  if (!impl) return;
  const generation = ++eventStream.generation;
  let source;
  try {
    source = new impl(`${API_PREFIX}/events`, { withCredentials: true });
  } catch (error) {
    streamReport("error", { error: String(error?.message ?? error) });
    return streamReconnect();
  }
  eventStream.source = source;
  const dispatch = (name) => (event) => {
    if (generation !== eventStream.generation) return;
    eventStream.attempt = 0;
    let payload = null;
    try { payload = event?.data ? JSON.parse(event.data) : null; } catch { payload = event?.data ?? null; }
    streamDispatch({ type: name, payload, lastEventId: event?.lastEventId ?? null });
  };
  for (const name of SSE_EVENT_NAMES) {
    if (name !== "message") source.addEventListener(name, dispatch(name));
  }
  source.addEventListener("message", dispatch("message"));
  source.addEventListener("open", () => {
    if (generation !== eventStream.generation) return;
    eventStream.attempt = 0;
    streamReport("open", {});
  });
  source.addEventListener("error", () => {
    if (generation !== eventStream.generation) return;
    if (source.readyState !== 2) return streamReport("reconnecting", { readyState: source.readyState });
    streamReport("error", { readyState: 2 });
    streamFanOut("onError", new Error("event stream closed"));
    streamReconnect();
  });
}
function streamOnPageHide() {
  eventStream.pageHidden = true;
  if (eventStream.source) streamCloseSource();
  streamReport("suspended", { hidden: true });
}
function streamOnPageShow() {
  eventStream.pageHidden = false;
  if (eventStream.subscribers.size === 0) return;
  if (eventStream.source && eventStream.source.readyState !== 2) return;
  streamCloseSource(); // drop a CLOSED handle before reopening — no duplicates
  streamOpen();
}
const streamLifecycle = [
  ["pagehide", streamOnPageHide],
  ["pageshow", streamOnPageShow],
  ["luthesca:unauthorized", () => teardownEventStream("unauthorized")],
];
function streamListen(active) {
  if (eventStream.listening === active || typeof window === "undefined") return;
  eventStream.listening = active;
  const method = active ? "addEventListener" : "removeEventListener"; // same handler refs
  for (const [type, handler] of streamLifecycle) window[method](type, handler);
}
/** Hard teardown for logout/401: close the socket and drop every subscriber. */
function teardownEventStream(reason = null) {
  streamCloseSource();
  Object.assign(eventStream, { pageHidden: false, attempt: 0, impl: null, retryMs: 1500 });
  for (const sub of eventStream.subscribers) sub.closed = true;
  eventStream.subscribers.clear();
  streamListen(false);
  if (reason) emit("luthesca:sse-status", { status: "disconnected", reason });
}
/** Subscribe to the shared stream; the returned handle's `close()` is ref-counted. */
export function connectEvents(handlers = {}) {
  if (!(handlers.EventSourceImpl ?? (typeof EventSource === "function" ? EventSource : null))) {
    return { close() {}, source: null, status: "unsupported" };
  }
  const subscription = {
    handlers,
    closed: false,
    close() {
      if (subscription.closed) return;
      subscription.closed = true;
      eventStream.subscribers.delete(subscription);
      if (eventStream.subscribers.size === 0) teardownEventStream();
    },
    get source() { return subscription.closed ? null : eventStream.source; },
    get status() {
      if (subscription.closed) return "closed";
      if (eventStream.source?.readyState === 1) return "open";
      return eventStream.pageHidden ? "suspended" : "connecting";
    },
  };
  if (handlers.EventSourceImpl) eventStream.impl = handlers.EventSourceImpl;
  if (Number.isFinite(handlers.retryMs)) eventStream.retryMs = handlers.retryMs;
  eventStream.subscribers.add(subscription);
  streamListen(true);
  streamOpen();
  return subscription;
}
/** Debug/test surface: observable shared-stream state (the UI never reads it). */
export function eventStreamState() {
  const source = eventStream.source;
  return {
    subscribers: eventStream.subscribers.size,
    open: Boolean(source && source.readyState !== 2),
    pageHidden: eventStream.pageHidden,
    listenerAttached: eventStream.listening,
    retryScheduled: Boolean(eventStream.retryTimer),
    generation: eventStream.generation,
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
  request, requestData, requestRaw, setCsrfToken, getCsrfToken,
  auth, libraries, series, works, progress, bookmarks, collections,
  history, prefs, search, admin, ao3,
  connectEvents, eventStreamState, sendProgressBeacon,
  coverUrl, pageUrl, chapterUrl, CSRF_HEADER, API_PREFIX,
};

export default api;
