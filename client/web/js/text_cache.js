/**
 * Luthesca — client text-only cache (InitialIMPL.md T5.1, §A.1.7, decision #4).
 * Zero-bundler ES module; T4.3/T5.3 import `TextCache` directly. IndexedDB is
 * per browser profile, every key account-prefixed `(account_id, work_id, chapter_idx)`.
 * STRICT text-only policy at the store boundary: only `render_pipeline === 'text'`,
 * no `/pages/`, `/cover`, blob:/binary data: URIs or binary MIME types, no
 * Blob/ArrayBuffer bodies; TOC/metadata objects are scrubbed before persistence.
 * API: getChapter (If-None-Match revalidation + offline fallback), prefetch
 * `[N+1, N+2]`, enqueueProgress + online-event replay, stats()/sizeBytes/count/
 * evictions, clearAll() for the Settings "Clear Text Cache" action.
 */
export const TEXT_CACHE_DB_NAME = 'luthesca_text_cache';
export const TEXT_CACHE_DB_VERSION = 2;
export const TEXT_CACHE_MAX_BYTES = 50 * 1024 * 1024; // ui.client_text_cache_mib = 50
export const TEXT_CACHE_RENDER_PIPELINE = 'text';
const S = { chapters: 'chapters', tocs: 'tocs', metadata: 'metadata', progress: 'progress_queue' };
const CACHE_STORES = [S.chapters, S.tocs, S.metadata];
const PIPE = TEXT_CACHE_RENDER_PIPELINE;
const CHAPTER_PATH_RE = /^\/api\/v1\/works\/[^/]+\/chapters\/[^/]+$/;
const WORK_PATH_RE = /^\/api\/v1\/works\/[^/]+$/;
// Matched against URL paths only (rooted or absolute), never bare prose that
// merely contains "/pages/" or "/cover": a chapter may quote either word.
const FORBIDDEN_PATH_RE = /^\s*(?:(?:https?:)?\/\/[^/\s]+)?\/(?:.*\/)?(?:pages\/|cover(?:[/?"'\s)\],;]|$))/i;
const FORBIDDEN_BINARY_RE =
  /(?:data:(?:image|video|audio|font|application\/(?:pdf|zip|x-rar|x-7z|x-tar|octet-stream))|blob:)/i;
const BINARY_MIME_RE =
  /^(?:image\/|video\/|audio\/|font\/|application\/(?:pdf|zip|x-rar|x-7z|x-tar|octet-stream|vnd\.rar))/i;
const TEXT_MIME_RE = /^(?:text\/[a-z0-9.+-]+|application\/(?:json|xml|xhtml\+xml|[a-z0-9.+-]+\+json))$/i;
const FIXED_PAGE_FORMATS = new Set([
  'cbz', 'cbr', 'cb7', 'cbt', 'pdf', 'xps', 'oxps', 'djvu', 'djv', 'img_dir', 'imgdir', 'epub_fxl',
  'image', 'images', 'zip', 'rar', '7z', 'tar', 'comic',
]);
const BINARY_KEY_RE =
  /^(?:blob|bytes|base64|data_?url|data_?uri|array_?buffer|image_?bytes|cover_?bytes|page_?bytes|raw_?bytes|image_?blob|cover_?blob)$/i;
const MEDIA_BLOCK_RE = /<(video|audio|iframe|object|embed)\b[\s\S]*?<\/\1>/gi;
const MEDIA_TAG_RE = /<(?:source|track|input)\b[^>]*>/gi;
const IMG_TAG_RE = /<img\b[^>]*>/gi;
const URL_ATTR_RE = /\b(?:src|srcset|poster|data-src|background|href)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi;
const CSS_URL_RE = /url\(\s*(['"]?)([^'")]*)\1\s*\)/gi;
const ACCEPT = 'text/html, application/xhtml+xml, application/json;q=0.9, text/plain;q=0.8';
const SKIP = Symbol('text-cache-skip');
const ENCODER = typeof TextEncoder === 'function' ? new TextEncoder() : null;
export class TextCacheError extends Error {
  constructor(message, options = {}) {
    super(message);
    this.name = new.target.name;
    if (options.cause !== undefined) this.cause = options.cause;
  }
}
export class TextCachePolicyError extends TextCacheError {} // strict text-only rejection
export class TextCacheUnavailableError extends TextCacheError {} // no IndexedDB
export class TextCacheOfflineError extends TextCacheError {} // miss while offline
export class TextCacheBudgetError extends TextCacheError {} // one record > whole budget
export class TextCacheProtocolError extends TextCacheError {} // unexpected HTTP/body shape
const utf8Length = (text) => {
  if (!ENCODER) throw new TextCacheUnavailableError('TextEncoder unavailable; cannot account cache bytes');
  return ENCODER.encode(text).byteLength;
};
const byteSize = (value) => utf8Length(JSON.stringify(value));
function jsonOf(value, label) {
  let text;
  try {
    text = JSON.stringify(value);
  } catch (error) {
    throw new TextCachePolicyError(`${label}: value is not JSON serializable`, { cause: error });
  }
  if (typeof text !== 'string') throw new TextCachePolicyError(`${label}: value is not JSON serializable`);
  return text;
}
// `srcset` carries comma-separated URL candidates; only slash-rooted values
// are split, so large prose bodies never allocate substrings.
const containsForbidden = (value) => typeof value === 'string' && (FORBIDDEN_BINARY_RE.test(value) ||
  FORBIDDEN_PATH_RE.test(value) || (value.includes(',') && /^\s*\//.test(value) &&
    value.split(',').some((part) => FORBIDDEN_PATH_RE.test(part.trim()))));
function idOf(value, label) {
  if (value === undefined || value === null || value === '') throw new TypeError(`TextCache: ${label} is required`);
  if (typeof value !== 'string' && typeof value !== 'number') {
    throw new TypeError(`TextCache: ${label} must be a string or number`);
  }
  if (typeof value === 'number' && !Number.isFinite(value)) throw new TypeError(`TextCache: ${label} must be finite`);
  return value;
}
const idxOf = (value, label = 'chapterIdx') => {
  if (!Number.isInteger(value) || value < 0) throw new TypeError(`TextCache: ${label} must be a non-negative integer`);
  return value;
};
const chapterUrl = (workId, chapterIdx) => `/api/v1/works/${encodeURIComponent(String(workId))}/chapters/${chapterIdx}`;
const workUrl = (workId) => `/api/v1/works/${encodeURIComponent(String(workId))}`;
const entryKey = (kind, accountId, workId, chapterIdx) =>
  `${kind}\u0000${String(accountId)}\u0000${String(workId)}\u0000${chapterIdx === undefined ? '' : String(chapterIdx)}`;
function normalizeFormat(format) {
  if (format === undefined || format === null || format === '') return null;
  if (typeof format !== 'string') throw new TextCachePolicyError('format must be a string');
  const clean = format.trim().toLowerCase().replace(/^\./, '');
  if (clean === '') return null;
  if (clean === 'fb2.zip') return 'fb2';
  if (FIXED_PAGE_FORMATS.has(clean)) throw new TextCachePolicyError(`fixed-page format '${clean}' is never cached`);
  return clean;
}
function assertMime(value) {
  if (value === undefined || value === null || value === '') return 'text/html';
  if (typeof value !== 'string') throw new TextCachePolicyError('contentType must be a string');
  const mime = value.split(';')[0].trim().toLowerCase();
  if (mime === '') return 'text/html';
  if (BINARY_MIME_RE.test(mime)) throw new TextCachePolicyError(`binary MIME type '${mime}' is never cached`);
  if (!TEXT_MIME_RE.test(mime)) throw new TextCachePolicyError(`non-text MIME type '${mime}' is never cached`);
  return value;
}
function assertEtag(value) {
  if (value === undefined || value === null || value === '') return null;
  if (typeof value !== 'string') throw new TextCachePolicyError('etag must be a string');
  if (value.length > 512) throw new TextCachePolicyError('etag is unreasonably long');
  return value;
}
function assertUrl(value, kind, label) {
  if (typeof value !== 'string' || value.trim() === '') {
    throw new TextCachePolicyError(`${label}: url must be a non-empty string`);
  }
  const raw = value.trim();
  if (/^blob:|^data:/i.test(raw) || FORBIDDEN_BINARY_RE.test(raw.split(/[?#]/, 1)[0])) {
    throw new TextCachePolicyError(`${label}: binary/data/blob URLs are never cached in IndexedDB`);
  }
  let pathname;
  if (/^https?:\/\//i.test(raw) || raw.startsWith('//')) {
    try {
      pathname = new URL(raw, 'http://localhost').pathname;
    } catch (error) {
      throw new TextCachePolicyError(`${label}: unparseable URL '${raw}'`, { cause: error });
    }
  } else {
    if (!raw.startsWith('/')) throw new TextCachePolicyError(`${label}: URL must be a same-origin absolute path`);
    pathname = raw.split(/[?#]/, 1)[0];
  }
  if (FORBIDDEN_PATH_RE.test(pathname)) {
    throw new TextCachePolicyError(`${label}: fixed-page/cover URL is never cached in IndexedDB: '${raw}'`);
  }
  if (!(kind === 'chapter' ? CHAPTER_PATH_RE : WORK_PATH_RE).test(pathname)) {
    throw new TextCachePolicyError(`${label}: not a textual API URL: '${raw}'`);
  }
  return raw;
}
function normalizeBody(body) {
  if (typeof body === 'string') return body;
  const isBinary =
    (typeof Blob !== 'undefined' && body instanceof Blob) ||
    (typeof ArrayBuffer !== 'undefined' &&
      (body instanceof ArrayBuffer || (ArrayBuffer.isView && ArrayBuffer.isView(body)) ||
        (body && typeof body === 'object' && typeof body.arrayBuffer === 'function')));
  if (isBinary) throw new TextCachePolicyError('binary payloads are never cached in IndexedDB');
  throw new TypeError('TextCache: chapter body must be a string');
}
function scrubBody(body) {
  let out = body.replace(MEDIA_BLOCK_RE, '').replace(MEDIA_TAG_RE, '')
    .replace(IMG_TAG_RE, (tag) => (containsForbidden(tag) ? '' : tag));
  out = out.replace(URL_ATTR_RE, (match, dq, sq, bare) => (containsForbidden(dq ?? sq ?? bare ?? '') ? '' : match));
  out = out.replace(CSS_URL_RE, (match, quote, value) => (containsForbidden(value) ? '' : match));
  if (containsForbidden(out)) {
    throw new TextCachePolicyError('chapter body still references non-text media; refusing to cache it');
  }
  return out;
}
function sanitizeJson(value, label, depth = 0, seen = new WeakSet()) {
  if (depth > 32) throw new TextCachePolicyError(`${label}: object nesting is too deep`);
  if (value === null || typeof value === 'number' || typeof value === 'boolean') return value;
  if (typeof value === 'string') return containsForbidden(value) ? SKIP : value;
  if (Array.isArray(value)) {
    return value.map((item) => sanitizeJson(item, label, depth + 1, seen)).filter((item) => item !== SKIP);
  }
  if (typeof value === 'object') {
    if (seen.has(value)) return SKIP;
    seen.add(value);
    const out = {};
    for (const [key, item] of Object.entries(value)) {
      if (BINARY_KEY_RE.test(key)) continue;
      const clean = sanitizeJson(item, label, depth + 1, seen);
      if (clean !== SKIP) out[key] = clean;
    }
    seen.delete(value);
    return out;
  }
  return SKIP; // functions, symbols and bigints never reach IndexedDB
}
function sanitizeForStorage(value, label) {
  const clean = sanitizeJson(value, label);
  if (clean === SKIP) throw new TextCachePolicyError(`${label}: nothing textual left to cache`);
  if (containsForbidden(jsonOf(clean, label))) {
    throw new TextCachePolicyError(`${label}: forbidden media reference survived scrubbing`);
  }
  return clean;
}
function assertNoBinary(value, label, depth = 0, seen = new WeakSet()) {
  if (value === null || typeof value !== 'object' || depth > 32) return;
  if (typeof Blob !== 'undefined' && value instanceof Blob) {
    throw new TextCachePolicyError(`${label}: Blob value at the IndexedDB boundary`);
  }
  if (typeof ArrayBuffer !== 'undefined' &&
      (value instanceof ArrayBuffer || (ArrayBuffer.isView && ArrayBuffer.isView(value)))) {
    throw new TextCachePolicyError(`${label}: binary buffer value at the IndexedDB boundary`);
  }
  if (seen.has(value)) return;
  seen.add(value);
  for (const item of Array.isArray(value) ? value : Object.values(value)) assertNoBinary(item, label, depth + 1, seen);
}
function assertStorable(record, kind) {
  if (!record || typeof record !== 'object') throw new TextCachePolicyError(`${kind} record must be an object`);
  idOf(record.account_id, 'account_id');
  idOf(record.work_id, 'work_id');
  if (kind === 'chapter') {
    if (record.render_pipeline !== PIPE) {
      throw new TextCachePolicyError(
        `only render_pipeline='${PIPE}' records may be stored (got '${record.render_pipeline}')`,
      );
    }
    idxOf(record.chapter_idx, 'chapter_idx');
    assertUrl(record.url, 'chapter', 'chapter record');
    assertMime(record.content_type);
    if (typeof record.body !== 'string' || containsForbidden(record.body)) {
      throw new TextCachePolicyError('chapter record body must be clean text');
    }
  } else if (kind !== 'progress') {
    assertUrl(record.url, 'work', `${kind} record`);
  }
  assertNoBinary(record, `${kind} record`);
  if (containsForbidden(jsonOf(record, kind))) {
    throw new TextCachePolicyError(`${kind} record references forbidden media at the IndexedDB boundary`);
  }
}
const requestPromise = (request) =>
  new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new TextCacheError('IndexedDB request failed'));
  });
function upgradeDatabase(db, oldVersion = 0, tx = null) {
  if (!db.objectStoreNames.contains(S.chapters)) {
    db.createObjectStore(S.chapters, { keyPath: ['account_id', 'work_id', 'chapter_idx'] });
  } else if (oldVersion > 0 && oldVersion < 2 && tx) {
    tx.objectStore(S.chapters).clear();
  }
  if (!db.objectStoreNames.contains(S.tocs)) db.createObjectStore(S.tocs, { keyPath: ['account_id', 'work_id'] });
  if (!db.objectStoreNames.contains(S.metadata)) {
    db.createObjectStore(S.metadata, { keyPath: ['account_id', 'work_id'] });
  }
  if (!db.objectStoreNames.contains(S.progress)) {
    const store = db.createObjectStore(S.progress, { keyPath: 'seq', autoIncrement: true });
    store.createIndex('by_work', ['account_id', 'work_id'], { unique: false });
  }
}
function headerValue(response, name) {
  const headers = response && response.headers;
  if (!headers) return null;
  if (typeof headers.get === 'function') {
    const value = headers.get(name);
    return typeof value === 'string' ? value : null;
  }
  const lower = name.toLowerCase();
  for (const key of Object.keys(headers)) {
    if (key.toLowerCase() === lower && typeof headers[key] === 'string') return headers[key];
  }
  return null;
}
const okResponse = (response) =>
  !!response && typeof response.status === 'number' &&
  (typeof response.ok === 'boolean' ? response.ok : response.status >= 200 && response.status < 300);
async function parseChapterResponse(response) {
  let raw;
  if (typeof response.text === 'function') raw = await response.text();
  else if (typeof response.body === 'string') raw = response.body;
  else throw new TextCacheProtocolError('chapter response has no textual body');
  if (typeof raw !== 'string') throw new TextCacheProtocolError('chapter response body is not a string');
  const contentType = headerValue(response, 'content-type') ?? '';
  if (!/json/i.test(contentType) && !/^\s*[\[{]/.test(raw)) return raw;
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return raw; // HTML that merely starts with a brace stays text
  }
  const chapter = parsed && typeof parsed === 'object' && parsed.chapter !== null && typeof parsed.chapter === 'object' ? parsed.chapter : parsed; // D2 envelope (null `chapter` falls back to flat)
  const body = chapter?.html ?? chapter?.body ?? chapter?.content ?? chapter?.text;
  if (typeof body !== 'string') throw new TextCacheProtocolError('JSON chapter response has no html/body/content');
  return body;
}
/** IndexedDB text-only cache. Options: `{ dbName, maxBytes=50 MiB, fetch, isOnline, autoPrefetch=2,
 * sendProgress(workId,payload), autoReplay=true, indexedDB }`. Default fetch is the global
 * same-origin `fetch`; violations throw `TextCachePolicyError` at the store boundary. */
export class TextCache {
  constructor(options = {}) {
    if (options === null || typeof options !== 'object') throw new TypeError('TextCache: options must be an object');
    const maxBytes = options.maxBytes === undefined ? TEXT_CACHE_MAX_BYTES : options.maxBytes;
    if (!Number.isFinite(maxBytes) || maxBytes <= 0) throw new RangeError('TextCache: maxBytes must be positive');
    this._dbName = typeof options.dbName === 'string' && options.dbName ? options.dbName : TEXT_CACHE_DB_NAME;
    this._maxBytes = Math.floor(maxBytes);
    this._idb = options.indexedDB ?? (typeof indexedDB !== 'undefined' ? indexedDB : null);
    this._fetch = typeof options.fetch === 'function' ? options.fetch
      : (typeof fetch === 'function' ? fetch.bind(globalThis) : null);
    this._isOnlineFn = typeof options.isOnline === 'function'
      ? options.isOnline
      : () => (typeof navigator === 'undefined' ? true : navigator.onLine !== false);
    this._forcedOnline = null;
    this._autoPrefetch = options.autoPrefetch === undefined ? 2 : Math.max(0, Math.floor(Number(options.autoPrefetch) || 0));
    this._sendProgressFn = typeof options.sendProgress === 'function' ? options.sendProgress : null;
    this._db = null;
    this._openPromise = null;
    this._entries = new Map();
    this._seq = 0;
    this._sizeBytes = 0;
    this._evictions = 0;
    this._background = new Set();
    this._backgroundError = null;
    this._flushing = null;
    this._replayStarted = false;
    this._onOnline = () => { if (this._isOnline()) this._trackBackground(this.flushProgressQueue()); };
    this._onOffline = () => {};
    if (options.autoReplay !== false) this.startProgressReplay();
  }
  get maxBytes() { return this._maxBytes; }
  get sizeBytes() { return this._sizeBytes; }
  get count() { return this._entries.size; }
  get evictions() { return this._evictions; }
  get online() { return this._isOnline(); }
  _isOnline() {
    if (this._forcedOnline !== null) return this._forcedOnline;
    try { return this._isOnlineFn() !== false; } catch { return true; }
  }
  _nextSeq() {
    const now = Date.now();
    this._seq = now > this._seq ? now : this._seq + 1;
    return this._seq;
  }
  _trackBackground(promise) {
    const tracked = Promise.resolve(promise).catch((error) => { this._backgroundError = error; return null; });
    this._background.add(tracked);
    tracked.then(() => this._background.delete(tracked), () => this._background.delete(tracked));
    return tracked;
  }
  async whenIdle() {
    for (let guard = 0; guard < 128 && this._background.size > 0; guard += 1) await Promise.allSettled([...this._background]);
    const error = this._backgroundError;
    return { error: error ? String(error.message ?? error) : null };
  }
  async open() {
    if (this._db) return this._db;
    if (this._openPromise) return this._openPromise;
    if (!this._idb) throw new TextCacheUnavailableError('IndexedDB is unavailable in this environment');
    this._openPromise = new Promise((resolve, reject) => {
      let request;
      try { request = this._idb.open(this._dbName, TEXT_CACHE_DB_VERSION); } catch (error) {
        reject(new TextCacheUnavailableError('IndexedDB open() threw', { cause: error })); return;
      }
      request.onupgradeneeded = (event) => upgradeDatabase(request.result, event.oldVersion, request.transaction);
      request.onblocked = () => reject(new TextCacheUnavailableError('IndexedDB open blocked by another connection'));
      request.onerror = () => reject(new TextCacheUnavailableError('IndexedDB open failed', { cause: request.error }));
      request.onsuccess = () => {
        const db = request.result;
        db.onversionchange = () => {
          try {
            db.close();
          } catch {}
          this._db = null;
          this._openPromise = null;
        };
        resolve(db);
      };
    });
    try {
      this._db = await this._openPromise;
      await this._loadStats();
      return this._db;
    } catch (error) {
      this._openPromise = null;
      throw error;
    }
  }
  async close() {
    this.stopProgressReplay();
    await this.whenIdle();
    if (this._flushing) { try { await this._flushing; } catch {} }
    if (this._db) { try { this._db.close(); } catch {} }
    this._db = null;
    this._openPromise = null;
  }
  async stats() {
    await this.open();
    let chapters = 0; let tocs = 0; let metadata = 0;
    for (const entry of this._entries.values()) {
      if (entry.kind === 'chapter') chapters += 1; else if (entry.kind === 'toc') tocs += 1; else metadata += 1;
    }
    return {
      sizeBytes: this._sizeBytes, maxBytes: this._maxBytes, count: this._entries.size, chapters, tocs, metadata,
      evictions: this._evictions, pendingProgress: (await this._pendingProgress()).length,
    };
  }
  async clearAll({ includeProgressQueue = false } = {}) {
    await this.open();
    const stores = includeProgressQueue ? [...CACHE_STORES, S.progress] : [...CACHE_STORES];
    await this._tx(stores, 'readwrite', async (objectStores) => {
      for (const name of stores) await requestPromise(objectStores[name].clear());
    });
    this._entries.clear(); this._sizeBytes = 0; this._evictions = 0; this._backgroundError = null;
    return true;
  }
  async _loadStats() {
    // Cursor-walk each store and copy only accounting fields into the entry
    // map: `getAll()` would materialize the whole 50 MiB chapter cache in RAM.
    this._entries.clear(); this._sizeBytes = 0; this._evictions = 0;
    let maxSeq = 0;
    await this._tx(CACHE_STORES, 'readonly', (stores) => Promise.all(CACHE_STORES.map((name) =>
      new Promise((resolve, reject) => {
        const request = stores[name].openCursor();
        request.onerror = () => reject(request.error ?? new TextCacheError('IndexedDB cursor failed'));
        request.onsuccess = () => {
          const cursor = request.result;
          if (!cursor) { resolve(); return; }
          const record = cursor.value;
          const kind = name === S.chapters ? 'chapter' : name === S.tocs ? 'toc' : 'metadata';
          const seq = Number(record.last_access_seq) || 0;
          maxSeq = Math.max(maxSeq, seq);
          const primaryKey = kind === 'chapter'
            ? [record.account_id, record.work_id, record.chapter_idx] : [record.account_id, record.work_id];
          const key = kind === 'chapter'
            ? entryKey(kind, record.account_id, record.work_id, record.chapter_idx)
            : entryKey(kind, record.account_id, record.work_id);
          this._remember({ kind, store: name, primaryKey, size: Number(record.byte_size) || 0, seq }, key);
          cursor.continue();
        };
      }))));
    this._seq = Math.max(this._seq, Date.now(), maxSeq);
    await this._enforceBudget(null);
  }
  _remember(entry, key) {
    const previous = this._entries.get(key);
    if (previous) this._sizeBytes -= previous.size;
    this._entries.set(key, entry);
    this._sizeBytes += entry.size;
  }
  _forget(key) {
    const entry = this._entries.get(key);
    if (!entry) return;
    this._entries.delete(key); this._sizeBytes = Math.max(0, this._sizeBytes - entry.size);
  }
  async _evictLru(protectedKey) {
    let victimKey = null;
    let victim = null;
    for (const [key, entry] of this._entries) {
      if (key === protectedKey) continue;
      if (!victim || entry.seq < victim.seq) { victimKey = key; victim = entry; }
    }
    if (!victim) return false;
    await this._tx(victim.store, 'readwrite',
      (stores) => requestPromise(stores[victim.store].delete(victim.primaryKey)));
    this._forget(victimKey);
    this._evictions += 1; return true;
  }
  async _enforceBudget(protectedKey) {
    let evicted = 0;
    while (this._sizeBytes > this._maxBytes && (await this._evictLru(protectedKey))) evicted += 1;
    return evicted;
  }
  async _tx(storeNames, mode, action) {
    const db = await this.open();
    const names = Array.isArray(storeNames) ? storeNames : [storeNames];
    return new Promise((resolve, reject) => {
      let tx;
      try {
        tx = db.transaction(names, mode);
      } catch (error) {
        reject(error);
        return;
      }
      const objectStores = {};
      for (const name of names) objectStores[name] = tx.objectStore(name);
      let result;
      let failure = null;
      Promise.resolve()
        .then(() => action(objectStores, tx))
        .then((value) => { result = value; }, (error) => {
          failure = error;
          try {
            tx.abort();
          } catch {}
        });
      tx.oncomplete = () => (failure ? reject(failure) : resolve(result));
      tx.onerror = () => reject(failure ?? tx.error ?? new TextCacheError('IndexedDB transaction failed'));
      tx.onabort = () => reject(failure ?? tx.error ?? new TextCacheError('IndexedDB transaction aborted'));
    });
  }
  async _readChapter(accountId, workId, chapterIdx) {
    await this.open();
    return this._tx(S.chapters, 'readonly',
      (stores) => requestPromise(stores[S.chapters].get([accountId, workId, chapterIdx])));
  }
  async _touch(store, record, kind, index) {
    record.last_access = Date.now(); record.last_access_seq = this._nextSeq();
    await this._tx(store, 'readwrite', (stores) => requestPromise(stores[store].put(record)));
    const entry = this._entries.get(entryKey(kind, record.account_id, record.work_id, index));
    if (entry) entry.seq = record.last_access_seq;
  }
  _publicChapter(record) {
    return {
      accountId: record.account_id, workId: record.work_id, chapterIdx: record.chapter_idx,
      renderPipeline: record.render_pipeline, format: record.format ?? null, body: record.body,
      etag: record.etag ?? null, contentType: record.content_type ?? null, url: record.url,
      byteSize: Number(record.byte_size) || 0, createdAt: record.created_at ?? null, lastAccessSeq: Number(record.last_access_seq) || 0 };
  }
  _cachedResult(record, source, extra = {}) {
    return { ...this._publicChapter(record), source, cached: true, revalidated: source === 'cache-revalidated', offline: source === 'cache-offline' || source === 'cache-stale', ...extra };
  }
  async peekChapter({ accountId, workId, chapterIdx, touch = true } = {}) {
    const record = await this._readChapter(idOf(accountId, 'accountId'), idOf(workId, 'workId'), idxOf(chapterIdx));
    if (!record) return null;
    if (touch) await this._touch(S.chapters, record, 'chapter', record.chapter_idx);
    return this._publicChapter(record);
  }
  async putChapter(input = {}) {
    if (input === null || typeof input !== 'object') throw new TypeError('TextCache: putChapter expects an object');
    const account = idOf(input.accountId, 'accountId');
    const work = idOf(input.workId, 'workId');
    const index = idxOf(input.chapterIdx, 'chapterIdx');
    if (input.renderPipeline !== undefined && input.renderPipeline !== PIPE) {
      throw new TextCachePolicyError(`only render_pipeline='${PIPE}' payloads may be cached`);
    }
    const format = normalizeFormat(input.format);
    const body = scrubBody(normalizeBody(input.body));
    const contentType = assertMime(input.contentType ?? 'text/html');
    const etag = assertEtag(input.etag);
    const url = assertUrl(input.url ?? chapterUrl(work, index), 'chapter', 'chapter');
    const seq = this._nextSeq();
    const now = Date.now();
    const record = { account_id: account, work_id: work, chapter_idx: index, render_pipeline: PIPE,
      format, body, content_type: contentType, etag, url, created_at: now, last_access: now, last_access_seq: seq };
    record.byte_size = byteSize(record);
    if (record.byte_size > this._maxBytes) {
      throw new TextCacheBudgetError(`chapter payload (${record.byte_size} B) exceeds the ${this._maxBytes} B budget`);
    }
    assertStorable(record, 'chapter');
    await this._tx(S.chapters, 'readwrite', (stores) => requestPromise(stores[S.chapters].put(record)));
    const key = entryKey('chapter', account, work, index);
    this._remember(
      { kind: 'chapter', store: S.chapters, primaryKey: [account, work, index], size: record.byte_size, seq }, key,
    );
    const evicted = await this._enforceBudget(key);
    return { accountId: account, workId: work, chapterIdx: index, byteSize: record.byte_size, etag, url, evicted };
  }
  async getChapter(options = {}) {
    if (options === null || typeof options !== 'object') throw new TypeError('TextCache: getChapter expects an object');
    const account = idOf(options.accountId, 'accountId');
    const work = idOf(options.workId, 'workId');
    const index = idxOf(options.chapterIdx, 'chapterIdx');
    if (options.renderPipeline !== undefined && options.renderPipeline !== PIPE) {
      throw new TextCachePolicyError(`only render_pipeline='${PIPE}' chapters may be read from the text cache`);
    }
    const format = normalizeFormat(options.format);
    const url = assertUrl(options.url ?? chapterUrl(work, index), 'chapter', 'chapter');
    await this.open();
    const cached = await this._readChapter(account, work, index);
    if (!this._isOnline()) {
      if (!cached) throw new TextCacheOfflineError(`offline and chapter ${index} of work ${work} is not cached`);
      await this._touch(S.chapters, cached, 'chapter', index);
      return this._cachedResult(cached, 'cache-offline', { error: 'offline' });
    }
    if (cached && options.cacheFirst === true && options.force !== true) {
      await this._touch(S.chapters, cached, 'chapter', index);
      if (this._autoPrefetch > 0 && options.prefetchNext !== false) {
        this._trackBackground(this.prefetch({ accountId: account, workId: work, chapterIdx: index, count: this._autoPrefetch, format, chapterCount: options.chapterCount }));
      }
      return this._cachedResult(cached, 'cache-hit');
    }
    const headers = { Accept: ACCEPT };
    if (cached?.etag && options.force !== true) headers['If-None-Match'] = cached.etag;
    let response;
    try {
      response = await this._fetch(url, { method: 'GET', headers, credentials: 'same-origin' });
    } catch (error) {
      if (!cached) throw new TextCacheOfflineError(`network failed and chapter ${index} of work ${work} is not cached`, { cause: error });
      await this._touch(S.chapters, cached, 'chapter', index);
      return this._cachedResult(cached, 'cache-offline', { error: String(error?.message ?? error) });
    }
    if (!response || typeof response.status !== 'number') throw new TextCacheProtocolError('chapter fetch returned no HTTP response');
    if (response.status === 304) {
      if (!cached) throw new TextCacheProtocolError('server returned 304 but no cached chapter exists');
      await this._touch(S.chapters, cached, 'chapter', index);
      return this._cachedResult(cached, 'cache-revalidated', { revalidated: true });
    }
    if (response.status >= 500 && cached) {
      await this._touch(S.chapters, cached, 'chapter', index);
      return this._cachedResult(cached, 'cache-stale', { error: `HTTP ${response.status}` });
    }
    if (!okResponse(response)) throw new TextCacheProtocolError(`chapter request failed with HTTP ${response.status}`);
    const contentType = headerValue(response, 'content-type') ?? options.contentType ?? 'text/html';
    const etag = assertEtag(headerValue(response, 'etag') ?? options.etag);
    const body = await parseChapterResponse(response);
    const stored = await this.putChapter({ accountId: account, workId: work, chapterIdx: index, renderPipeline: PIPE, format, body, etag, contentType, url });
    if (this._autoPrefetch > 0 && options.prefetchNext !== false) {
      this._trackBackground(this.prefetch({ accountId: account, workId: work, chapterIdx: index, count: this._autoPrefetch, format, chapterCount: options.chapterCount }));
    }
    return {
      ...this._publicChapter({
        account_id: account, work_id: work, chapter_idx: index, render_pipeline: PIPE,
        format, body, etag, content_type: contentType, url, byte_size: stored.byteSize,
      }),
      source: 'network', cached: true, revalidated: false, offline: false,
    };
  }
  async prefetch({ accountId, workId, chapterIdx, count, renderPipeline, format, chapterCount } = {}) {
    const account = idOf(accountId, 'accountId');
    const work = idOf(workId, 'workId');
    const index = idxOf(chapterIdx);
    if (renderPipeline !== undefined && renderPipeline !== PIPE) return { requested: [], results: [], skipped: PIPE };
    const safeFormat = normalizeFormat(format);
    const fanOut = count === undefined ? this._autoPrefetch : Math.max(0, Math.floor(Number(count) || 0));
    const requested = [];
    for (let step = 1; step <= fanOut; step += 1) {
      const next = index + step;
      if (chapterCount !== undefined && chapterCount !== null && next > chapterCount) break;
      requested.push(next);
    }
    const results = [];
    for (const next of requested) {
      if (await this._readChapter(account, work, next)) {
        results.push({ chapterIdx: next, ok: true, source: 'cache' });
        continue;
      }
      try {
        const chapter = await this.getChapter({
          accountId: account, workId: work, chapterIdx: next, renderPipeline: PIPE,
          format: safeFormat ?? undefined, prefetchNext: false,
        });
        results.push({ chapterIdx: next, ok: true, source: chapter.source });
      } catch (error) {
        results.push({ chapterIdx: next, ok: false, error: String(error?.name ?? error) });
      }
    }
    return { requested, results };
  }
  async _putTextRecord(store, kind, valueKey, input = {}) {
    const { accountId, workId, etag, url } = input;
    const value = input[valueKey];
    const account = idOf(accountId, 'accountId');
    const work = idOf(workId, 'workId');
    const clean = sanitizeForStorage(value, kind);
    const recordEtag = assertEtag(etag);
    const recordUrl = assertUrl(url ?? workUrl(work), 'work', kind);
    const seq = this._nextSeq();
    const now = Date.now();
    const record = {
      account_id: account, work_id: work, [valueKey]: clean, etag: recordEtag, url: recordUrl,
      created_at: now, last_access: now, last_access_seq: seq,
    };
    record.byte_size = byteSize(record);
    if (record.byte_size > this._maxBytes) {
      throw new TextCacheBudgetError(`${kind} payload (${record.byte_size} B) exceeds the ${this._maxBytes} B budget`);
    }
    assertStorable(record, kind);
    await this._tx(store, 'readwrite', (stores) => requestPromise(stores[store].put(record)));
    this._remember(
      { kind, store, primaryKey: [account, work], size: record.byte_size, seq }, entryKey(kind, account, work),
    );
    const evicted = await this._enforceBudget(entryKey(kind, account, work));
    return { accountId: account, workId: work, byteSize: record.byte_size, etag: recordEtag, url: recordUrl, evicted };
  }
  async _getTextRecord(store, kind, valueKey, { accountId, workId } = {}) {
    const account = idOf(accountId, 'accountId');
    const work = idOf(workId, 'workId');
    await this.open();
    const record = await this._tx(store, 'readonly', (stores) => requestPromise(stores[store].get([account, work])));
    if (!record) return null;
    await this._touch(store, record, kind, undefined);
    return {
      accountId: record.account_id, workId: record.work_id, [valueKey]: record[valueKey],
      etag: record.etag ?? null, url: record.url, byteSize: Number(record.byte_size) || 0,
      createdAt: record.created_at ?? null,
    };
  }
  async putToc(input = {}) {
    return this._putTextRecord(S.tocs, 'toc', 'toc', input);
  }
  async getToc({ accountId, workId } = {}) {
    return this._getTextRecord(S.tocs, 'toc', 'toc', { accountId, workId });
  }
  async putWorkMetadata(input = {}) {
    const metadata = input.metadata;
    if (metadata && typeof metadata === 'object') {
      const pipeline = metadata.render_pipeline ?? metadata.renderPipeline ?? metadata.pipeline;
      if (pipeline !== undefined && pipeline !== PIPE) {
        throw new TextCachePolicyError(`only render_pipeline='${PIPE}' work metadata may be cached`);
      }
      if (typeof metadata.format === 'string') normalizeFormat(metadata.format);
    }
    return this._putTextRecord(S.metadata, 'metadata', 'metadata', input);
  }
  async getWorkMetadata({ accountId, workId } = {}) {
    return this._getTextRecord(S.metadata, 'metadata', 'metadata', { accountId, workId });
  }
  _progressRecord(account, work, payload) {
    const record = {
      account_id: account, work_id: work, payload: sanitizeForStorage(payload, 'progress payload'),
      queued_at: Date.now(),
    };
    assertStorable(record, 'progress');
    return record;
  }
  async enqueueProgress({ accountId, workId, payload } = {}) {
    const account = idOf(accountId, 'accountId');
    const work = idOf(workId, 'workId');
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) {
      throw new TypeError('TextCache: progress payload must be a plain object');
    }
    const record = this._progressRecord(account, work, payload);
    await this.open();
    await this._tx(S.progress, 'readwrite', async (stores) => {
      const store = stores[S.progress];
      for (const item of await requestPromise(store.index('by_work').getAll([account, work]))) {
        await requestPromise(store.delete(item.seq));
      }
      await requestPromise(store.add(record));
    });
    return { queued: true, pending: (await this._pendingProgress()).length };
  }
  _sendProgress(workId, payload) {
    if (this._sendProgressFn) return Promise.resolve(this._sendProgressFn(workId, payload));
    if (!this._fetch) return Promise.reject(new TextCacheUnavailableError('no fetch/sendProgress for replay'));
    return Promise.resolve(this._fetch(`/api/v1/progress/${encodeURIComponent(String(workId))}`, {
      method: 'PUT', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload), credentials: 'same-origin', keepalive: true,
    })).then((response) => {
      if (!response || response.ok === false) {
        throw new TextCacheError(`progress replay HTTP ${response?.status ?? 'error'}`);
      }
      return true;
    });
  }
  async _pendingProgress() {
    await this.open();
    return this._tx(S.progress, 'readonly', (stores) => requestPromise(stores[S.progress].getAll()));
  }
  async pendingProgressCount(accountId) {
    const pending = await this._pendingProgress();
    if (accountId === undefined) return pending.length;
    return pending.filter((record) => String(record.account_id) === String(accountId)).length;
  }
  async flushProgressQueue(accountId) {
    if (this._flushing) return this._flushing;
    this._flushing = (async () => {
      await this.open();
      const pending = await this._pendingProgress();
      // Optionally scope the replay to one account so a queue holding rows from
      // another account never blocks (or leaks) the active account's rows.
      const rows = accountId === undefined ? pending
        : pending.filter((record) => String(record.account_id) === String(accountId));
      if (!this._isOnline()) return { flushed: 0, remaining: rows.length, offline: true };
      let flushed = 0;
      let error = null;
      for (const item of rows) {
        if (!this._isOnline()) {
          error = 'offline';
          break;
        }
        try {
          await this._sendProgress(item.work_id, item.payload);
        } catch (sendError) {
          error = String(sendError?.message ?? sendError);
          break;
        }
        await this._tx(S.progress, 'readwrite', (stores) => requestPromise(stores[S.progress].delete(item.seq)));
        flushed += 1;
      }
      return { flushed, remaining: rows.length - flushed, offline: !this._isOnline(), error };
    })();
    try {
      return await this._flushing;
    } finally {
      this._flushing = null;
    }
  }
  async setOnline(value) {
    const online = value !== false;
    const wasOnline = this._isOnline();
    this._forcedOnline = online;
    if (online) return this._trackBackground(this.flushProgressQueue());
    return { flushed: 0, remaining: (await this._pendingProgress()).length, offline: true, wasOnline };
  }
  startProgressReplay() {
    if (this._replayStarted) return;
    this._replayStarted = true;
    if (typeof globalThis.addEventListener !== 'function') return;
    globalThis.addEventListener('online', this._onOnline);
    globalThis.addEventListener('offline', this._onOffline);
  }
  stopProgressReplay() {
    if (!this._replayStarted) return;
    this._replayStarted = false;
    if (typeof globalThis.removeEventListener !== 'function') return;
    globalThis.removeEventListener('online', this._onOnline);
    globalThis.removeEventListener('offline', this._onOffline);
  }
}
export default TextCache;
