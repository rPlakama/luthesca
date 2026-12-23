/**
 * Luthesca — single fetch layer for the `/api/v1` contract (T4.3, §3.2).
 *
 * All UI traffic funnels through here: same-origin cookies,
 * `X-Luthesca-CSRF` on unsafe methods (issued by login/me as `csrf_token`),
 * typed errors by status (401/403/404/410/429/5xx), ETag/`If-None-Match`
 * revalidation, `sendBeacon` progress writes (`?csrf_token=` fallback) and the
 * `/api/v1/events` SSE helper. Zero bundler/framework/inline scripts.
 *
 * This module owns the transport (URL building, CSRF, typed errors, raw
 * requests), auth/libraries, SSE and beacons. Catalog/likes/search live in
 * `api_catalog.js`, AO3 in `api_ao3.js`, admin in `api_admin.js`; everything
 * is re-exported here so `import { api } from "./api.js"` stays the single
 * public surface.
 */

export const API_PREFIX = "/api/v1";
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
      (typeof FormData !== "undefined" && options.body instanceof FormData) ||
      (typeof Blob !== "undefined" && options.body instanceof Blob) ||
      options.body instanceof ArrayBuffer ||
      ArrayBuffer.isView(options.body)
    ) {
      body = options.body;
      if (
        !(typeof FormData !== "undefined" && options.body instanceof FormData) &&
        !headers["Content-Type"]
      ) {
        headers["Content-Type"] = "application/octet-stream";
      }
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
import { ao3 } from "./api_ao3.js";
import {
  bookmarks, chapterUrl, collections, coverUrl, history, likes, pageUrl, prefs,
  progress, search, series, works,
} from "./api_catalog.js";

/** Encode one path segment for `/api/v1/...` URLs. */
const enc = (value) => encodeURIComponent(String(value));
/** JSON POST/PATCH/DELETE helpers shared with the catalog/AO3 submodules. */
const post = (path, body = {}, options = {}) => requestData(path, { ...options, method: "POST", body });
const patch = (path, body = {}, options = {}) => requestData(path, { ...options, method: "PATCH", body });
const del = (path, options = {}) => requestData(path, { ...options, method: "DELETE" });
// Internal request helpers imported by api_catalog.js / api_ao3.js.
export { enc, post, patch, del };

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
      knownTagsExportUrl: () => apiUrl("/admin/external/ao3/known-tags/export").toString(),
      importKnownTags: (file, options = {}) => requestData("/admin/external/ao3/known-tags/import", {
        ...options,
        method: "POST",
        body: file,
        headers: { "Content-Type": "application/vnd.sqlite3" },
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

// Catalog/likes/search and AO3 clients live in sibling modules for the
// 800-LOC ceiling; re-exported here so every `from "./api.js"` import works.
export {
  series, coverUrl, pageUrl, chapterUrl, likes, works, progress, bookmarks,
  collections, history, prefs, search,
} from "./api_catalog.js";
export { ao3 } from "./api_ao3.js";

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

/**
 * Pagehide-safe progress flush: keepalive `fetch` first, `sendBeacon` fallback.
 *
 * W0-W1: `fetch()` failures surface asynchronously (a rejected promise, or a
 * non-2xx response on an aborted/expired session) — the old code swallowed the
 * rejection and returned `true`, so the `sendBeacon` branch was unreachable.
 * Now a rejection or non-ok response re-sends through `navigator.sendBeacon`
 * (which the server accepts with `?csrf_token=` for progress writes).
 */
export function sendProgressBeacon(workId, payload) {
  const base = `${API_PREFIX}/progress/${encodeURIComponent(String(workId))}`;
  const queryUrl = csrfToken ? `${base}?csrf_token=${encodeURIComponent(csrfToken)}` : base;
  const body = JSON.stringify(payload);
  const viaSendBeacon = () => {
    if (typeof navigator === "undefined" || typeof navigator.sendBeacon !== "function") return false;
    try {
      // The server's CSRF guard accepts `?csrf_token=` for beacon writes.
      return navigator.sendBeacon(queryUrl, new Blob([body], { type: JSON_MIME }));
    } catch {
      return false;
    }
  };
  if (typeof fetch === "function") {
    try {
      const pending = fetch(base, {
        method: "PUT",
        headers: { "Content-Type": JSON_MIME, ...(csrfToken ? { [CSRF_HEADER]: csrfToken } : {}) },
        body,
        credentials: "same-origin",
        keepalive: true,
      });
      pending
        .then((response) => {
          if (response && typeof response.ok === "boolean" && !response.ok) viaSendBeacon();
        })
        .catch(() => { viaSendBeacon(); });
      return true;
    } catch {
      /* synchronous throw (bad fetch impl) — fall through to sendBeacon */
    }
  }
  return viaSendBeacon();
}

export const api = {
  request, requestData, requestRaw, setCsrfToken, getCsrfToken,
  auth, libraries, admin,
  // Getters keep this aggregate safe even if a submodule imports `api.js`
  // first: the binding is read on property access, after every module body
  // has evaluated.
  get series() { return series; },
  get likes() { return likes; },
  get works() { return works; },
  get progress() { return progress; },
  get bookmarks() { return bookmarks; },
  get collections() { return collections; },
  get history() { return history; },
  get prefs() { return prefs; },
  get search() { return search; },
  get ao3() { return ao3; },
  connectEvents, eventStreamState, sendProgressBeacon,
  get coverUrl() { return coverUrl; },
  get pageUrl() { return pageUrl; },
  get chapterUrl() { return chapterUrl; },
  CSRF_HEADER, API_PREFIX,
};

export default api;
