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

import {
  normalizeAccount,
  normalizeChapter,
  normalizeLibrary,
  normalizeProgress,
  normalizeSearchResults,
  normalizeSeries,
  normalizeWork,
  pickList,
} from "./api_normalize.js";

// Re-exported for the views that imported them from `api.js` before the split.
export {
  normalizeAccount,
  normalizeChapter,
  normalizeLibrary,
  normalizeProgress,
  normalizeSearchResults,
  normalizeSeries,
  normalizeWork,
  pickList,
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
  /**
   * GET /api/v1/series — keyset-paginated series index ordered by sort title.
   * Items carry visible-only `work_count`, `cover_work_id`/`cover_url` and the
   * distinct `media_types`/`formats` of the account's readable works.
   */
  async list(params = {}, options = {}) {
    const { cursor, limit = 60, signal } = params;
    const data = await requestData("/series", {
      ...options,
      signal: signal ?? options.signal,
      query: { cursor, limit },
    });
    return {
      series: pickList(data, ["series", "items"]).map(normalizeSeries).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
    };
  },

  /**
   * GET /api/v1/series/{id} — series hero plus the first page of its works,
   * ordered by `series_order` (NULLs last) then title. Unknown/invisible
   * series is a typed 404 (`ApiError.status === 404`).
   */
  async get(seriesId, params = {}, options = {}) {
    const { cursor, limit = 60, signal } = params;
    const data = await requestData(`/series/${encodeURIComponent(String(seriesId))}`, {
      ...options,
      signal: signal ?? options.signal,
      query: { cursor, limit },
    });
    return {
      series: normalizeSeries(data?.series ?? data),
      works: pickList(data, ["works", "items"]).map(normalizeWork).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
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

/* ------------------------------------------------------------------------- */
/* Shared `/api/v1/events` stream (bfcache-safe, ref-counted)                */
/* ------------------------------------------------------------------------- */
/**
 * One EventSource per document, shared by every subscriber. A stream per
 * `connectEvents()` call that only closed on unload left a live SSE socket
 * (one of the six HTTP/1.1 per-origin sockets) in every document Chromium's
 * back/forward cache retained, so ~6 full navigations exhausted the pool and
 * later fetches hung. The stream is ref-counted (first subscriber opens, last
 * `close()` closes), closes on `pagehide` before bfcache can retain it,
 * reopens exactly once on `pageshow` (incl. `event.persisted`) while
 * subscribers remain, and is torn down on logout/`luthesca:unauthorized`.
 * CLOSED errors keep the capped-backoff reconnect; injected
 * `handlers.EventSourceImpl`/`retryMs`/callbacks keep their old contract.
 */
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
  request,
  requestData,
  requestRaw,
  setCsrfToken,
  getCsrfToken,
  auth,
  libraries,
  series,
  works,
  progress,
  bookmarks,
  collections,
  prefs,
  search,
  admin,
  connectEvents,
  eventStreamState,
  sendProgressBeacon,
  coverUrl,
  pageUrl,
  chapterUrl,
  CSRF_HEADER,
  API_PREFIX,
};

export default api;
