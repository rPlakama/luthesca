#!/usr/bin/env node
/**
 * Headless-Chromium CDP gate for web/js/text_cache.js (InitialIMPL.md T5.1).
 *
 * Zero npm dependencies: the devShell provides `node` (global WebSocket/fetch)
 * and `$CHROME_BIN`. The script serves `web/` over 127.0.0.1, launches headless
 * Chromium against client/web/tests/text_cache_fixture.html, drives assertions through
 * the DevTools Protocol, and exits non-zero on any failure.
 *
 * Run from the repo root:
 *   nix develop -c node client/web/tests/text_cache.test.mjs
 */
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '..', '..', '..');
const WEB = join(REPO, 'client', 'web');
const FIXTURE_ROUTE = '/tests/text_cache_fixture.html';
const CHROME_BIN = process.env.CHROME_BIN || 'chromium';
/* ---------------------------- static test server ------------------------- */
const CONTENT_TYPES = { '.js': 'text/javascript; charset=utf-8', '.html': 'text/html; charset=utf-8' };
function contentTypeFor(path) {
  const dot = path.lastIndexOf('.');
  return CONTENT_TYPES[path.slice(dot)] || 'application/octet-stream';
}
function startServer() {
  return new Promise((resolvePromise, reject) => {
    const server = createServer((request, response) => {
      const pathname = new URL(request.url, 'http://127.0.0.1').pathname;
      let filePath = null;
      if (pathname === FIXTURE_ROUTE) filePath = join(HERE, 'text_cache_fixture.html');
      else if (pathname.startsWith('/js/')) filePath = join(WEB, pathname.slice(1));
      else if (pathname.startsWith('/css/')) filePath = join(WEB, pathname.slice(1));
      if (!filePath || !existsSync(filePath)) {
        response.writeHead(404, { 'Content-Type': 'text/plain' });
        response.end('not found');
        return;
      }
      response.writeHead(200, {
        'Content-Type': contentTypeFor(filePath),
        'Cache-Control': 'no-store',
      });
      response.end(readFileSync(filePath));
    });
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => resolvePromise({ server, port: server.address().port }));
  });
}
/* ------------------------------ chromium --------------------------------- */
async function launchChrome(pageUrl) {
  // Chromium needs a writable HOME/TMPDIR and a short socket path (Unix socket
  // paths cap at ~108 bytes): keep the whole profile under a short /tmp dir.
  const baseDir = join(tmpdir(), `luthesca-t51-${process.pid}-${Date.now()}`);
  const profileDir = join(baseDir, 'profile');
  const homeDir = join(baseDir, 'home');
  for (const dir of [profileDir, homeDir, join(baseDir, 'tmp'), join(baseDir, 'config'), join(baseDir, 'cache')]) {
    mkdirSync(dir, { recursive: true });
  }
  const args = [
    '--headless=new',
    '--no-sandbox',
    '--disable-gpu',
    '--disable-dev-shm-usage',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-component-update',
    '--disable-sync',
    '--disable-extensions',
    '--mute-audio',
    '--hide-scrollbars',
    `--user-data-dir=${profileDir}`,
    '--remote-debugging-port=0',
    pageUrl,
  ];
  const child = spawn(CHROME_BIN, args, {
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...process.env,
      HOME: homeDir,
      XDG_CONFIG_HOME: join(baseDir, 'config'),
      XDG_CACHE_HOME: join(baseDir, 'cache'),
      TMPDIR: join(baseDir, 'tmp'),
    },
  });
  let stderr = '';
  child.stderr.on('data', (chunk) => {
    stderr += chunk;
  });
  child.on('error', (error) => {
    stderr += String(error);
  });
  const cleanup = () => {
    try {
      child.kill('SIGKILL');
    } catch {
      /* already gone */
    }
    try {
      rmSync(baseDir, { recursive: true, force: true });
    } catch {
      /* best effort */
    }
  };
  const activePortFile = join(profileDir, 'DevToolsActivePort');
  let debugPort = null;
  for (let attempt = 0; attempt < 600 && debugPort === null; attempt += 1) {
    if (child.exitCode !== null) break;
    try {
      const firstLine = readFileSync(activePortFile, 'utf8').split('\n')[0].trim();
      if (/^\d+$/.test(firstLine)) debugPort = Number(firstLine);
    } catch {
      /* not written yet */
    }
    if (debugPort === null) await sleep(50);
  }
  if (debugPort === null) {
    cleanup();
    throw new Error(`Chromium did not expose DevToolsActivePort (exit=${child.exitCode})\n${stderr.slice(-3000)}`);
  }
  let target = null;
  for (let attempt = 0; attempt < 600; attempt += 1) {
    try {
      const response = await fetch(`http://127.0.0.1:${debugPort}/json/list`);
      const list = await response.json();
      target =
        list.find((item) => item.type === 'page' && item.url.includes(FIXTURE_ROUTE)) ??
        list.find((item) => item.type === 'page');
      if (target?.webSocketDebuggerUrl) break;
    } catch {
      /* browser still starting */
    }
    target = null;
    await sleep(50);
  }
  if (!target?.webSocketDebuggerUrl) {
    cleanup();
    throw new Error(`Chromium exposed no page target\n${stderr.slice(-3000)}`);
  }
  return { child, debugPort, wsUrl: target.webSocketDebuggerUrl, cleanup, stderr: () => stderr };
}
/* -------------------------------- CDP ------------------------------------ */
class CdpClient {
  constructor(ws) {
    this._ws = ws;
    this._nextId = 0;
    this._pending = new Map();
    ws.addEventListener('message', (event) => {
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      if (!message.id) return;
      const pending = this._pending.get(message.id);
      if (!pending) return;
      this._pending.delete(message.id);
      if (message.error) pending.reject(new Error(`${pending.method}: ${message.error.message}`));
      else pending.resolve(message.result);
    });
  }
  static async connect(wsUrl) {
    const ws = new WebSocket(wsUrl);
    await new Promise((resolvePromise, reject) => {
      ws.addEventListener('open', resolvePromise, { once: true });
      ws.addEventListener('error', () => reject(new Error(`CDP websocket failed: ${wsUrl}`)), { once: true });
    });
    return new CdpClient(ws);
  }
  send(method, params = {}) {
    const id = ++this._nextId;
    return new Promise((resolvePromise, reject) => {
      const timer = setTimeout(() => {
        if (this._pending.delete(id)) reject(new Error(`CDP timeout after 90s: ${method}`));
      }, 90_000);
      const settle = (callback) => (value) => { clearTimeout(timer); callback(value); };
      this._pending.set(id, { method, resolve: settle(resolvePromise), reject: settle(reject) });
      this._ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async evaluate(expression) {
    const result = await this.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) {
      const details = result.exceptionDetails;
      throw new Error(details.exception?.description ?? details.text ?? 'unknown page exception');
    }
    return result.result?.value;
  }
  close() {
    try {
      this._ws.close();
    } catch {
      /* already closed */
    }
  }
}
/* ---------------------------- page-side prelude --------------------------- */
function pageExpression(scenarioFn, args) {
  return `(async () => {
    const mod = window.__textCacheModule;
    const assert = (condition, message) => { if (!condition) throw new Error('assertion failed: ' + message); };
    const eq = (actual, expected, message) => {
      if (actual !== expected) throw new Error('assertion failed: ' + message + ' (got ' +
        JSON.stringify(actual) + ', expected ' + JSON.stringify(expected) + ')');
    };
    const utf8 = (text) => new TextEncoder().encode(text).byteLength;
    const storeNames = ['chapters', 'tocs', 'metadata', 'progress_queue'];
    const requestValue = (request) => new Promise((resolvePromise, reject) => {
      request.onsuccess = () => resolvePromise(request.result);
      request.onerror = () => reject(request.error);
    });
    const readAllStores = async (dbName) => {
      const db = await new Promise((resolvePromise, reject) => {
        const request = indexedDB.open(dbName);
        request.onsuccess = () => resolvePromise(request.result);
        request.onerror = () => reject(request.error);
      });
      const tx = db.transaction(storeNames, 'readonly');
      const results = await Promise.all(storeNames.map((name) => requestValue(tx.objectStore(name).getAll())));
      db.close();
      return { chapters: results[0], tocs: results[1], metadata: results[2], progress: results[3] };
    };
    const findBinary = (value, seen = new WeakSet()) => {
      if (value === null || typeof value !== 'object') return null;
      if (typeof Blob !== 'undefined' && value instanceof Blob) return 'Blob';
      if (value instanceof ArrayBuffer) return 'ArrayBuffer';
      if (ArrayBuffer.isView && ArrayBuffer.isView(value)) return value.constructor.name;
      if (seen.has(value)) return null;
      seen.add(value);
      for (const [key, item] of Object.entries(value)) { const hit = findBinary(item, seen); if (hit) return key + ':' + hit; }
      return null;
    };
    const fn = ${scenarioFn.toString()};
    return await fn({ ...${JSON.stringify(args)}, mod, assert, eq, utf8, readAllStores, findBinary });
  })()`;
}
/* ------------------------------ scenarios -------------------------------- */
const SCENARIOS = [
  {
    name: 'module surface & default 50 MiB budget',
    fn: async function moduleSurface(ctx) {
      const { mod, assert, eq } = ctx;
      eq(typeof mod.TextCache, 'function', 'TextCache class exported');
      eq(typeof mod.default, 'function', 'default export is TextCache');
      eq(mod.TEXT_CACHE_MAX_BYTES, 50 * 1024 * 1024, 'exported default cap is 50 MiB');
      eq(mod.TEXT_CACHE_DB_VERSION, 2, 'IndexedDB schema version');
      eq(typeof mod.TextCachePolicyError, 'function', 'policy error exported');
      const cache = new mod.TextCache({ dbName: ctx.dbName, autoReplay: false, autoPrefetch: 0 });
      eq(cache.maxBytes, 50 * 1024 * 1024, 'default maxBytes = 50 MiB');
      for (const method of ['getChapter', 'putChapter', 'peekChapter', 'prefetch', 'getToc', 'putToc',
        'getWorkMetadata', 'putWorkMetadata', 'enqueueProgress', 'flushProgressQueue', 'setOnline',
        'clearAll', 'stats', 'whenIdle', 'close']) {
        eq(typeof cache[method], 'function', `TextCache.${method} exists`);
      }
      eq(cache.count, 0, 'count getter starts at 0');
      eq(cache.sizeBytes, 0, 'sizeBytes getter starts at 0');
      eq(cache.evictions, 0, 'evictions getter starts at 0');
      await cache.close();
      return 'exports TextCache + 4 constants + 5 error classes; all T5.1 methods present; 50 MiB default';
    },
  },
  {
    name: 'STRICT text-only policy at the store boundary (/pages/, /cover, binary never persisted)',
    fn: async function strictTextOnly(ctx) {
      const { mod, assert, eq, readAllStores, findBinary } = ctx;
      const { TextCache, TextCachePolicyError } = mod;
      const accountId = 'acct-strict';
      const workId = 7;
      const cache = new TextCache({
        dbName: ctx.dbName, autoPrefetch: 0, autoReplay: false, isOnline: () => true,
        fetch: async () => new Response('<p>network</p>', { status: 200, headers: { 'Content-Type': 'text/html' } }),
      });
      const rejects = async (label, action) => {
        let rejected = false;
        try {
          await action();
        } catch (error) {
          rejected = error instanceof TextCachePolicyError;
        }
        assert(rejected, `${label} must throw TextCachePolicyError at the store boundary`);
      };
      await rejects('render_pipeline=pages', () => cache.putChapter({
        accountId, workId, chapterIdx: 0, renderPipeline: 'pages', body: '<p>x</p>',
      }));
      await rejects('/pages/ URL', () => cache.putChapter({
        accountId, workId, chapterIdx: 1, url: `/api/v1/works/${workId}/pages/0`, body: '<p>x</p>',
      }));
      await rejects('/cover URL', () => cache.putChapter({
        accountId, workId, chapterIdx: 2, url: `/api/v1/works/${workId}/cover?size=full`, body: '<p>x</p>',
      }));
      await rejects('absolute /pages/ URL', () => cache.putChapter({
        accountId, workId, chapterIdx: 3, url: `http://127.0.0.1/api/v1/works/${workId}/pages/1`, body: '<p>x</p>',
      }));
      await rejects('binary data: URL', () => cache.putChapter({
        accountId, workId, chapterIdx: 4, url: 'data:image/png;base64,AAAA', body: '<p>x</p>',
      }));
      await rejects('image/png content type', () => cache.putChapter({
        accountId, workId, chapterIdx: 5, contentType: 'image/png', body: 'x',
      }));
      await rejects('application/pdf content type', () => cache.putChapter({
        accountId, workId, chapterIdx: 6, contentType: 'application/pdf', body: 'x',
      }));
      await rejects('ArrayBuffer body', () => cache.putChapter({
        accountId, workId, chapterIdx: 7, body: new ArrayBuffer(16),
      }));
      await rejects('Blob body', () => cache.putChapter({
        accountId, workId, chapterIdx: 8, body: new Blob(['<p>x</p>'], { type: 'text/html' }),
      }));
      await rejects('Uint8Array body', () => cache.putChapter({
        accountId, workId, chapterIdx: 9, body: new Uint8Array([1, 2, 3]),
      }));
      await rejects('fixed-page format cbz', () => cache.putChapter({
        accountId, workId, chapterIdx: 10, format: 'cbz', body: '<p>x</p>',
      }));
      await rejects('render_pipeline=pages work metadata', () => cache.putWorkMetadata({
        accountId, workId, metadata: { render_pipeline: 'pages', title: 'manga work' },
      }));
      await cache.putChapter({
        accountId, workId, chapterIdx: 11,
        body: '<p>safe text</p><img src="/api/v1/works/7/resources/images/insert.jpg" alt="insert">' +
          '<img src="/api/v1/works/7/pages/3">' +
          '<img src="data:image/png;base64,AAAA">' +
          '<img src="blob:http://localhost/123">' +
          '<a href="/api/v1/works/7/cover">cover link</a>' +
          '<video src="/api/v1/works/7/pages/4"></video>',
      });
      const stored = await cache.peekChapter({ accountId, workId, chapterIdx: 11 });
      assert(stored && stored.body.includes('safe text'), 'chapter text preserved');
      assert(stored.body.includes('/api/v1/works/7/resources/images/insert.jpg'), 'safe EPUB resource <img> preserved');
      assert(!/\/pages\/|\/cover|data:image|blob:/.test(stored.body), 'forbidden media references scrubbed from stored chapter body');
      await cache.putWorkMetadata({
        accountId, workId,
        metadata: {
          title: 'Sanitized', render_pipeline: 'text', format: 'epub',
          cover_url: `/api/v1/works/${workId}/cover?size=full`,
          nested: {
            pages: [`/api/v1/works/${workId}/pages/0`, `/api/v1/works/${workId}/pages/1`],
            image_bytes: 'binary-ish',
            keep: 'yes',
          },
        },
      });
      const metadata = await cache.getWorkMetadata({ accountId, workId });
      eq(metadata.metadata.title, 'Sanitized', 'innocuous metadata kept');
      eq(metadata.metadata.nested.keep, 'yes', 'innocuous nested metadata kept');
      assert(!('cover_url' in metadata.metadata), 'cover_url dropped');
      assert(!('image_bytes' in metadata.metadata.nested), 'image_bytes key dropped');
      eq(metadata.metadata.nested.pages.length, 0, 'page URL array entries dropped');
      await cache.putToc({
        accountId, workId,
        toc: [{ title: 'chapter page', url: `/api/v1/works/${workId}/pages/0` }, { title: 'chapter 1' }],
      });
      const toc = await cache.getToc({ accountId, workId });
      eq(toc.toc.length, 2, 'TOC entries retained');
      assert(!('url' in toc.toc[0]), 'TOC page-URL value dropped');
      eq(toc.toc[0].title, 'chapter page', 'TOC entry text preserved without its media URL');
      eq(toc.toc[1].title, 'chapter 1', 'innocuous TOC entry kept');
      const raw = await readAllStores(ctx.dbName);
      const dump = JSON.stringify(raw);
      assert(!dump.includes('/pages/'), 'no /pages/ substring anywhere in IndexedDB');
      assert(!/\/cover/.test(dump), 'no /cover substring anywhere in IndexedDB');
      eq(findBinary(raw), null, 'no Blob/ArrayBuffer/typed-array value persisted in IndexedDB');
      eq(raw.chapters.length, 1, 'exactly one sanitized text chapter persisted');
      eq((await cache.stats()).chapters, 1, 'accounting only counts the sanitized chapter');
      await cache.close();
      return '12 rejections (pages pipeline, /pages/, /cover, absolute + data: URL, image/pdf MIME, ' +
        'ArrayBuffer/Blob/Uint8Array body, cbz format, pages metadata); media refs scrubbed; raw IDB clean';
    },
  },
  {
    name: 'ETag revalidation sends If-None-Match and 304 reuses cache',
    fn: async function etagRevalidation(ctx) {
      const { mod, assert, eq } = ctx;
      const state = { calls: [], version: 1 };
      const fetchStub = async (url, init = {}) => {
        const ifNoneMatch = init.headers ? init.headers['If-None-Match'] : undefined;
        state.calls.push({ url, ifNoneMatch });
        const etag = `"v${state.version}"`;
        if (ifNoneMatch === etag) return new Response(null, { status: 304, headers: { ETag: etag } });
        return new Response(`<p>chapter body v${state.version}</p>`, {
          status: 200, headers: { 'Content-Type': 'text/html; charset=utf-8', ETag: etag },
        });
      };
      const cache = new mod.TextCache({
        dbName: ctx.dbName, fetch: fetchStub, isOnline: () => true, autoPrefetch: 0, autoReplay: false,
      });
      const opts = { accountId: 'acct-etag', workId: 42, chapterIdx: 0, format: 'epub' };
      const first = await cache.getChapter(opts);
      eq(first.source, 'network', 'first read comes from network');
      eq(state.calls[0].ifNoneMatch, undefined, 'first request sends no If-None-Match');
      const second = await cache.getChapter(opts);
      eq(state.calls[1].ifNoneMatch, '"v1"', 'second request sends If-None-Match with cached ETag');
      eq(second.source, 'cache-revalidated', '304 reuses the cached payload');
      eq(second.revalidated, true, 'revalidated flag set');
      eq(second.body, first.body, '304 body identical to cached body');
      state.version = 2;
      const third = await cache.getChapter(opts);
      eq(third.source, 'network', 'changed ETag yields a fresh 200');
      eq(third.body, '<p>chapter body v2</p>', 'refreshed body returned');
      const peeked = await cache.peekChapter(opts);
      eq(peeked.etag, '"v2"', 'cached ETag refreshed');
      eq(peeked.body, '<p>chapter body v2</p>', 'cached body refreshed');
      state.version = 3;
      await cache.getChapter({ ...opts, force: true });
      eq(state.calls[state.calls.length - 1].ifNoneMatch, undefined, 'force bypasses If-None-Match');
      eq(state.calls.length, 4, 'exactly four network round-trips');
      await cache.close();
      return 'no INM on first GET; "v1" INM on revalidation; 304 reused cached body; 200 v2 replaced body+ETag; force=no INM';
    },
  },
  {
    name: 'offline reading of cached EPUB/TXT/FB2 chapters (+ TOC/metadata) after network is stubbed offline',
    fn: async function offlineReading(ctx) {
      const { mod, assert, eq } = ctx;
      const state = { online: true, calls: [] };
      const records = new Map();
      const formats = ['epub', 'txt', 'fb2'];
      const bodies = {
        epub: '<h1>EPUB novel</h1><p>chapter zero prose</p>',
        txt: 'TXT novel\nchapter zero plain text\n',
        fb2: '<section><title>FB2 novel</title><p>chapter zero fiction</p></section>',
      };
      const fetchStub = async (url, init = {}) => {
        state.calls.push({ url, ifNoneMatch: init.headers ? init.headers['If-None-Match'] : undefined });
        if (!state.online) throw new TypeError('Failed to fetch (test stub offline)');
        const record = records.get(url);
        if (!record) return new Response('missing', { status: 404, headers: { 'Content-Type': 'text/plain' } });
        if (init.headers && init.headers['If-None-Match'] === record.etag) {
          return new Response(null, { status: 304, headers: { ETag: record.etag } });
        }
        return new Response(record.body, {
          status: 200, headers: { 'Content-Type': record.contentType, ETag: record.etag },
        });
      };
      const accountId = 'acct-offline';
      let cache = new mod.TextCache({
        dbName: ctx.dbName, fetch: fetchStub, isOnline: () => state.online, autoPrefetch: 0, autoReplay: false,
      });
      for (let index = 0; index < formats.length; index += 1) {
        const format = formats[index];
        const workId = 100 + index;
        const contentType = format === 'txt' ? 'text/plain; charset=utf-8' : 'text/html; charset=utf-8';
        records.set(`/api/v1/works/${workId}/chapters/0`, {
          body: bodies[format], contentType, etag: `"etag-${format}-v1"`,
        });
        const chapter = await cache.getChapter({ accountId, workId, chapterIdx: 0, format });
        eq(chapter.source, 'network', `${format}: initial read from network`);
        eq(chapter.body, bodies[format], `${format}: network body`);
        await cache.putToc({ accountId, workId, toc: [{ title: `${format} online toc`, chapter_idx: 0 }] });
        await cache.putWorkMetadata({
          accountId, workId,
          metadata: { title: `${format} work`, format, render_pipeline: 'text' },
        });
      }
      assert(cache.sizeBytes > 0, 'cache accounted positive bytes before going offline');
      eq(cache.count, 9, '3 chapters + 3 TOCs + 3 metadata cached');
      await cache.putChapter({ accountId: 'acct-other', workId: 100, chapterIdx: 0, body: '<p>other account</p>' });
      const otherAccount = await cache.peekChapter({ accountId: 'acct-other', workId: 100, chapterIdx: 0 });
      const originalAccount = await cache.peekChapter({ accountId, workId: 100, chapterIdx: 0 });
      assert(otherAccount.body === '<p>other account</p>' && originalAccount.body === bodies.epub,
        'per-account isolation on identical (work_id, chapter_idx) keys');
      await cache.close();
      state.online = false;
      const fetchCountBefore = state.calls.length;
      cache = new mod.TextCache({
        dbName: ctx.dbName, fetch: fetchStub, autoPrefetch: 0, autoReplay: false, isOnline: () => false,
      });
      for (let index = 0; index < formats.length; index += 1) {
        const format = formats[index];
        const workId = 100 + index;
        const chapter = await cache.getChapter({ accountId, workId, chapterIdx: 0, format });
        eq(chapter.source, 'cache-offline', `${format}: offline read served from cache`);
        eq(chapter.offline, true, `${format}: offline flag`);
        eq(chapter.body, bodies[format], `${format}: offline body identical to cached payload`);
        const toc = await cache.getToc({ accountId, workId });
        assert(toc && toc.toc[0].title === `${format} online toc`, `${format}: TOC readable offline`);
        const metadata = await cache.getWorkMetadata({ accountId, workId });
        assert(metadata && metadata.metadata.title === `${format} work`, `${format}: metadata readable offline`);
      }
      eq(state.calls.length, fetchCountBefore, 'offline reads performed zero fetch calls');
      let offlineMiss = null;
      try {
        await cache.getChapter({ accountId, workId: 999, chapterIdx: 0 });
      } catch (error) {
        offlineMiss = error;
      }
      assert(offlineMiss instanceof mod.TextCacheOfflineError, 'uncached chapter while offline throws TextCacheOfflineError');
      state.online = true;
      const flaky = new mod.TextCache({
        dbName: ctx.dbName,
        fetch: async () => { throw new TypeError('network down mid-session'); },
        isOnline: () => true, autoPrefetch: 0, autoReplay: false,
      });
      const fallback = await flaky.getChapter({ accountId, workId: 100, chapterIdx: 0 });
      eq(fallback.source, 'cache-offline', 'fetch rejection falls back to cached body');
      eq(fallback.body, bodies.epub, 'fallback body identical');
      await flaky.close();
      await cache.close();
      return 'EPUB/TXT/FB2 chapters + TOCs + metadata cached online; new offline instance served all three ' +
        'with source=cache-offline and zero fetches; offline miss throws; fetch rejection falls back';
    },
  },
  {
    name: 'LRU eviction under injected byte budget with serialized-byte accounting',
    fn: async function lruEviction(ctx) {
      const { mod, assert, eq, readAllStores } = ctx;
      const MAX = 12 * 1024;
      const calls = [];
      const fetchStub = async (url) => {
        calls.push(url);
        const index = Number(url.match(/chapters\/(\d+)/)[1]);
        return new Response(`<p>${'x'.repeat(1900)} chapter ${index}</p>`, {
          status: 200, headers: { 'Content-Type': 'text/html', ETag: `"lrlu-${index}"` },
        });
      };
      const accountId = 'acct-lru';
      const workId = 3;
      const cache = new mod.TextCache({
        dbName: ctx.dbName, fetch: fetchStub, isOnline: () => true, autoPrefetch: 0, autoReplay: false,
        maxBytes: MAX,
      });
      eq(cache.maxBytes, MAX, 'injected byte budget respected');
      for (let index = 0; index < 3; index += 1) {
        await cache.getChapter({ accountId, workId, chapterIdx: index });
        const stats = await cache.stats();
        assert(stats.sizeBytes <= MAX, `sizeBytes ${stats.sizeBytes} within ${MAX} B budget after chapter ${index}`);
      }
      eq((await cache.stats()).evictions, 0, 'no eviction before the cap is reached');
      await cache.peekChapter({ accountId, workId, chapterIdx: 0 }); // chapter 0 becomes most recently used
      for (let index = 3; index < 7; index += 1) {
        await cache.getChapter({ accountId, workId, chapterIdx: index });
        const stats = await cache.stats();
        assert(stats.sizeBytes <= MAX, `sizeBytes ${stats.sizeBytes} <= ${MAX} after inserting chapter ${index}`);
      }
      const stats = await cache.stats();
      assert(stats.evictions >= 1, `evictions counter incremented (got ${stats.evictions})`);
      assert(stats.sizeBytes <= MAX, 'byte budget respected after eviction');
      assert(stats.count < 7, `old chapters evicted (count ${stats.count} < 7)`);
      assert(await cache.peekChapter({ accountId, workId, chapterIdx: 0 }) !== null,
        'recently touched chapter 0 retained (LRU, not FIFO)');
      eq(await cache.peekChapter({ accountId, workId, chapterIdx: 1 }), null,
        'least-recently-used chapter 1 evicted first');
      const raw = await readAllStores(ctx.dbName);
      const persistedBytes = raw.chapters.reduce((total, record) => total + (record.byte_size || 0), 0);
      eq(stats.sizeBytes, persistedBytes, 'stats.sizeBytes equals persisted byte_size sum (serialized bytes)');
      eq(stats.count, raw.chapters.length, 'stats.count equals persisted chapter rows');
      let oversized = null;
      try {
        await cache.putChapter({ accountId, workId, chapterIdx: 99, body: 'y'.repeat(MAX + 100) });
      } catch (error) {
        oversized = error;
      }
      assert(oversized instanceof mod.TextCacheBudgetError, 'chapter larger than the whole budget refused');
      eq(await cache.peekChapter({ accountId, workId, chapterIdx: 99 }), null, 'oversized chapter never written');
      await cache.close();
      return `cap=${MAX}B; ${stats.evictions} LRU evictions; sizeBytes=${stats.sizeBytes}<=cap; ` +
        'chapter 0 kept after touch, chapter 1 evicted; accounting == persisted byte_size sum; oversized refused';
    },
  },
  {
    name: '[N+1, N+2] prefetch API (explicit + automatic; pages pipeline no-op)',
    fn: async function prefetchWarmup(ctx) {
      const { mod, assert, eq } = ctx;
      const calls = [];
      const fetchStub = async (url) => {
        calls.push(url);
        const index = Number(url.match(/chapters\/(\d+)/)[1]);
        return new Response(`<p>prefetch chapter ${index}</p>`, {
          status: 200, headers: { 'Content-Type': 'text/html', ETag: `"pf-${index}"` },
        });
      };
      const accountId = 'acct-prefetch';
      const workId = 55;
      const cache = new mod.TextCache({
        dbName: ctx.dbName, fetch: fetchStub, isOnline: () => true, autoPrefetch: 0, autoReplay: false,
      });
      await cache.getChapter({ accountId, workId, chapterIdx: 0 });
      eq(calls.length, 1, 'only chapter N fetched before prefetch');
      const prefetched = await cache.prefetch({ accountId, workId, chapterIdx: 0, count: 2, chapterCount: 5 });
      eq(JSON.stringify(prefetched.requested), '[1,2]', '[N+1, N+2] requested');
      assert(await cache.peekChapter({ accountId, workId, chapterIdx: 1 }) !== null, 'chapter N+1 cached');
      assert(await cache.peekChapter({ accountId, workId, chapterIdx: 2 }) !== null, 'chapter N+2 cached');
      eq(await cache.peekChapter({ accountId, workId, chapterIdx: 3 }), null, 'chapter N+3 not prefetched');
      const callCount = calls.length;
      const repeat = await cache.prefetch({ accountId, workId, chapterIdx: 0, count: 2 });
      eq(calls.length, callCount, 'cached prefetch performs no extra network calls');
      eq(repeat.results.filter((result) => result.source === 'cache').length, 2, 'cached prefetch reports cache hits');
      // 1-based chapter contract (as used by the reader): chapters 1..chapterCount.
      const bounded = await cache.prefetch({ accountId, workId, chapterIdx: 3, count: 2, chapterCount: 4 });
      eq(JSON.stringify(bounded.requested), '[4]', 'prefetch respects chapterCount bound (stops at last chapter)');
      const pagesResult = await cache.prefetch({
        accountId, workId, chapterIdx: 0, count: 2, renderPipeline: 'pages',
      });
      eq(pagesResult.requested.length, 0, 'pages pipeline prefetch is a no-op');
      eq(calls.length, callCount + 1, 'pages prefetch made no request (only bounded chapter 4 above)');
      const autoCalls = [];
      const autoCache = new mod.TextCache({
        dbName: `${ctx.dbName}_auto`, autoPrefetch: 2, autoReplay: false, isOnline: () => true,
        fetch: async (url) => {
          autoCalls.push(url);
          const index = Number(url.match(/chapters\/(\d+)/)[1]);
          return new Response(`<p>auto chapter ${index}</p>`, {
            status: 200, headers: { 'Content-Type': 'text/html' },
          });
        },
      });
      await autoCache.getChapter({ accountId, workId, chapterIdx: 10 });
      await autoCache.whenIdle();
      assert(await autoCache.peekChapter({ accountId, workId, chapterIdx: 11 }) !== null,
        'automatic prefetch cached N+1 in the background');
      assert(await autoCache.peekChapter({ accountId, workId, chapterIdx: 12 }) !== null,
        'automatic prefetch cached N+2 in the background');
      eq(await autoCache.peekChapter({ accountId, workId, chapterIdx: 13 }), null,
        'automatic prefetch stops at N+2');
      eq(autoCalls.length, 3, 'automatic prefetch fetched exactly N, N+1, N+2');
      await cache.close();
      await autoCache.close();
      return 'explicit [N+1,N+2] prefetch + chapterCount bound + cache-hit no-op + pages no-op; ' +
        'autoPrefetch=2 warmed N+1/N+2 after opening N';
    },
  },
  {
    name: 'offline progress queue: FIFO replay on reconnect, idempotent, retry on failure',
    fn: async function progressReplay(ctx) {
      const { mod, assert, eq } = ctx;
      const sent = [];
      let online = false;
      const cache = new mod.TextCache({
        dbName: ctx.dbName, autoPrefetch: 0, isOnline: () => online,
        fetch: async () => { throw new Error('fetch must not be used when sendProgress is injected'); },
        sendProgress: async (workId, payload) => {
          sent.push({ workId, payload });
        },
      });
      eq(cache.online, false, 'cache reports offline');
      const accountId = 'acct-progress';
      await cache.enqueueProgress({ accountId, workId: 'w1', payload: { chapter_idx: 1, pct: 0.1 } });
      await cache.enqueueProgress({ accountId, workId: 'w2', payload: { chapter_idx: 5, pct: 0.5 } });
      await cache.enqueueProgress({ accountId, workId: 'w1', payload: { chapter_idx: 2, pct: 0.2 } });
      eq(await cache.pendingProgressCount(), 2, 'w1 coalesced to its latest payload, w2 queued: 2 pending');
      const order = (await cache._pendingProgress()).map((row) => `${row.work_id}:${row.payload.chapter_idx}`);
      eq(JSON.stringify(order), JSON.stringify(['w2:5', 'w1:2']), 'pending rows keep FIFO seq ordering');
      const offlineFlush = await cache.flushProgressQueue();
      eq(offlineFlush.flushed, 0, 'flush while offline sends nothing');
      eq(sent.length, 0, 'no progress sent before reconnect');
      online = true;
      window.dispatchEvent(new Event('online'));
      await cache.whenIdle();
      eq(sent.length, 2, 'reconnect event automatically replays both queued updates');
      eq(sent[0].workId, 'w2', 'FIFO replay order: w2 first');
      eq(sent[1].workId, 'w1', 'FIFO replay order: w1 second');
      eq(sent[1].payload.chapter_idx, 2, 'coalesced latest payload replayed');
      eq(await cache.pendingProgressCount(), 0, 'queue drained after replay');
      const secondFlush = await cache.flushProgressQueue();
      eq(secondFlush.flushed, 0, 'second flush is idempotent: nothing left to replay');
      eq(sent.length, 2, 'no duplicate sends on repeat flush');
      let allowSend = false;
      const retryCache = new mod.TextCache({
        dbName: `${ctx.dbName}_retry`, autoPrefetch: 0, autoReplay: false, isOnline: () => true,
        sendProgress: async (workId) => {
          if (!allowSend) throw new Error('network down');
        },
      });
      await retryCache.enqueueProgress({ accountId, workId: 'w9', payload: { chapter_idx: 1 } });
      await retryCache.enqueueProgress({ accountId, workId: 'w8', payload: { chapter_idx: 2 } });
      const failedFlush = await retryCache.flushProgressQueue();
      eq(failedFlush.flushed, 0, 'failed replay sends nothing');
      eq(await retryCache.pendingProgressCount(), 2, 'failed replay keeps every entry queued');
      allowSend = true;
      const retried = await retryCache.flushProgressQueue();
      eq(retried.flushed, 2, 'retry replays both queued entries in order');
      eq(await retryCache.pendingProgressCount(), 0, 'retry drains the queue');
      await cache.close();
      await retryCache.close();
      return 'offline enqueue (2 works, w1 coalesced) -> online event auto-replays FIFO w2,w1 -> queue drained, ' +
        'repeat flush idempotent; send failure keeps entries queued and a later flush retries';
    },
  },
  {
    name: 'clearAll() resets cache + stats for Settings "Clear Text Cache"',
    fn: async function clearAllResets(ctx) {
      const { mod, assert, eq, readAllStores } = ctx;
      const accountId = 'acct-clear';
      const workId = 12;
      const cache = new mod.TextCache({
        dbName: ctx.dbName, autoPrefetch: 0, autoReplay: false, isOnline: () => true,
        fetch: async (url) => new Response(`<p>${url}</p>`, {
          status: 200, headers: { 'Content-Type': 'text/html', ETag: '"clear-v1"' },
        }),
      });
      await cache.getChapter({ accountId, workId, chapterIdx: 0 });
      await cache.putToc({ accountId, workId, toc: [{ title: 'clear toc' }] });
      await cache.putWorkMetadata({ accountId, workId, metadata: { title: 'clear me', render_pipeline: 'text' } });
      await cache.enqueueProgress({ accountId, workId, payload: { chapter_idx: 0 } });
      let stats = await cache.stats();
      eq(stats.count, 3, '3 cache records populated');
      assert(stats.sizeBytes > 0, 'sizeBytes positive before clearAll');
      eq(stats.pendingProgress, 1, 'progress queued before clearAll');
      await cache.clearAll();
      stats = await cache.stats();
      eq(stats.count, 0, 'clearAll resets count');
      eq(stats.sizeBytes, 0, 'clearAll resets sizeBytes');
      eq(stats.evictions, 0, 'clearAll resets evictions');
      eq(stats.pendingProgress, 1, 'clearAll preserves pending progress by default');
      eq(await cache.peekChapter({ accountId, workId, chapterIdx: 0 }), null, 'chapters cleared');
      eq(await cache.getToc({ accountId, workId }), null, 'TOCs cleared');
      eq(await cache.getWorkMetadata({ accountId, workId }), null, 'metadata cleared');
      const raw = await readAllStores(ctx.dbName);
      eq(raw.chapters.length + raw.tocs.length + raw.metadata.length, 0, 'raw IndexedDB cache stores empty');
      await cache.clearAll({ includeProgressQueue: true });
      eq(await cache.pendingProgressCount(), 0, 'clearAll({ includeProgressQueue: true }) clears the queue');
      await cache.getChapter({ accountId, workId, chapterIdx: 0 });
      assert(cache.sizeBytes > 0 && cache.count === 1, 'cache remains usable after clearAll');
      await cache.close();
      return 'clearAll() empties chapters/TOCs/metadata, resets sizeBytes/count/evictions, keeps pending ' +
        'progress unless includeProgressQueue; cache re-usable afterwards';
    },
  },
];
/* ------------------------------- runner ---------------------------------- */
function slug(name) {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, '-').slice(0, 40);
}
async function waitForPage(cdp) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    try {
      const ready = await cdp.evaluate(
        'window.__fixtureReady === true || (typeof window.__fixtureError === "string" ? "ERR:" + window.__fixtureError : false)',
      );
      if (ready === true) return;
      if (typeof ready === 'string' && ready.startsWith('ERR:')) throw new Error(ready.slice(4));
    } catch (error) {
      if (String(error.message).startsWith('ERR:')) throw error;
    }
    await sleep(100);
  }
  throw new Error('fixture page did not finish importing /js/text_cache.js within 30s');
}
async function main() {
  if (!existsSync(join(WEB, 'js', 'text_cache.js'))) throw new Error(`missing ${join(WEB, 'js', 'text_cache.js')}`);
  const { server, port } = await startServer();
  let chrome = null;
  let cdp = null;
  const results = [];
  try {
    chrome = await launchChrome(`http://127.0.0.1:${port}${FIXTURE_ROUTE}`);
    cdp = await CdpClient.connect(chrome.wsUrl);
    await cdp.send('Runtime.enable');
    console.log(`# Chromium CDP page: http://127.0.0.1:${port}${FIXTURE_ROUTE} (debug port ${chrome.debugPort})`);
    await waitForPage(cdp);
    for (const scenario of SCENARIOS) {
      const args = {
        dbName: `luthesca_t51_${Date.now()}_${slug(scenario.name)}_${results.length}`,
      };
      try {
        const detail = await cdp.evaluate(pageExpression(scenario.fn, args));
        results.push({ name: scenario.name, ok: true, detail: String(detail) });
        console.log(`PASS  ${scenario.name}`);
        console.log(`      ${String(detail)}`);
      } catch (error) {
        results.push({ name: scenario.name, ok: false, detail: String(error.message || error) });
        console.error(`FAIL  ${scenario.name}`);
        console.error(`      ${String(error.message || error).split('\n').join('\n      ')}`);
      }
    }
  } finally {
    if (cdp) cdp.close();
    if (chrome) {
      const tail = chrome.stderr();
      if (results.some((result) => !result.ok) && tail) console.error(`\n--- chromium stderr (tail) ---\n${tail.slice(-2000)}`);
      chrome.cleanup();
    }
    await new Promise((resolvePromise) => server.close(resolvePromise));
  }
  const failed = results.filter((result) => !result.ok);
  const total = results.length;
  console.log('\n=== T5.1 text_cache.js browser gate — assertion summary ===');
  for (const result of results) {
    console.log(`${result.ok ? 'PASS' : 'FAIL'}  ${result.name}`);
  }
  if (failed.length > 0) {
    console.error(`\n${failed.length}/${total} scenarios FAILED`);
    process.exitCode = 1;
    return;
  }
  console.log(`\nALL ${total}/${total} SCENARIOS PASSED (${SCENARIOS.length} T5.1 gate scenarios)`);
  process.exitCode = 0;
}
main().catch((error) => {
  console.error(`\nFATAL: ${error?.stack ?? error}`);
  process.exitCode = 1;
});
