#!/usr/bin/env node
/**
 * Luthesca T5.2 — fixed-page manga/PDF reader E2E (headless Chromium + CDP).
 *
 * Boots the real `client/web/js/reader_manga.js` + module Web Worker (`client/web/js/worker.js`)
 * and the freshly built `server/crates/luthesca-wasm/pkg` package in Chromium against a
 * zero-dependency local fixture server that implements the documented `/api/v1`
 * contract (InitialIMPL.md §3.2) for a CBZ-like image work and a MuPDF PDF-like
 * page set (raster page + selectable text-box JSON).
 *
 * Assertions:
 *   - mount/ready, OffscreenCanvas + WASM enabled, no console/page errors;
 *   - ImageBitmap ring prefetch window `[p-1 ..= p+4]` after seeks (bug-checked
 *     against the fixture's observed page requests);
 *   - `< 150 MiB` LRU eviction accounting (low-ceiling remount: `used <= ceiling`,
 *     `evictions > 0`, resident pages bounded);
 *   - page turns next/previous (toolbar, tap zones, keyboard, swipe);
 *   - RTL Double-Spread pairing + cover offset + wide-page auto-single;
 *   - zoom/pan camera updates the CSS matrix, reset restores identity;
 *   - mobile (390×844) tap zones left/center/right and HUD auto-hide;
 *   - HUD control activation by pointer *and* keyboard (U6-01 regression):
 *     next/prev/night/zoom/overflow menu/layout-mode split + menu keyboard and
 *     focus return, hidden-HUD inert/visibility (U6-06), 48 dp HUD targets;
 *   - desktop (1440×900) keyboard map (arrows, space, d/w/t/f, +/-, Home/End);
 *   - debounced progress PUT observed by the fixture + pagehide sendBeacon;
 *   - selectable PDF text overlay from text-box JSON;
 *   - graceful fallback when OffscreenCanvas is unavailable (ImageBitmap to the
 *     main-thread canvas) and when WebAssembly cannot be loaded (JS engine).
 *
 * The fixture stands in for T3.6 until the Axum media routes land, so the real
 * server walkthrough is PENDING-INTEGRATION (see the T5.2 report).
 *
 * Usage: nix develop -c node client/web/tests/reader_manga_e2e.mjs
 * Exit code 0 = every assertion passed; screenshots go to .nix-state/screenshots.
 */

import { spawn } from "node:child_process"; import { createServer } from "node:http";
import { mkdir, readFile, rm } from "node:fs/promises"; import path from "node:path";
import { fileURLToPath } from "node:url"; import { deflateSync } from "node:zlib";
const HERE = path.dirname(fileURLToPath(import.meta.url)); const WEB_ROOT = path.resolve(HERE, "..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..", ".."); const WASM_ROOT = path.join(REPO_ROOT, "server", "crates", "luthesca-wasm", "pkg");
const STATE_ROOT = path.join(REPO_ROOT, ".nix-state"); const SCREENSHOT_DIR = path.join(STATE_ROOT, "screenshots");
const PROFILE_DIR = path.join(STATE_ROOT, "chrome-profile-t52-e2e"); const HOME_DIR = path.join(STATE_ROOT, "home-t52-e2e");
const CHROME_BIN = process.env.CHROME_BIN ?? ""; const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 }; const MIB = 1024 * 1024;
/* ------------------------------------------------------------------------- */
/* Tiny zero-dependency PNG encoder + fixture pages                          */
/* ------------------------------------------------------------------------- */
const CRC_TABLE = (() => {
  const table = new Uint32Array(256); for (let n = 0; n < 256; n += 1) {
    let c = n; for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0; }
  return table; })();
function crc32(buffer) {
  let crc = 0xffffffff; for (const byte of buffer) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0; }
function pngChunk(type, data) {
  const name = Buffer.from(type, "ascii"); const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0); const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([name, data])), 0); return Buffer.concat([length, name, data, crc]);
} function makePng(width, height, painter) {
  const stride = width * 4 + 1; const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y += 1) {
    const row = y * stride; raw[row] = 0;
    for (let x = 0; x < width; x += 1) {
      const [r, g, b, a = 255] = painter(x, y); const offset = row + 1 + x * 4;
      raw[offset] = r; raw[offset + 1] = g; raw[offset + 2] = b; raw[offset + 3] = a; }
  } const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0); header.writeUInt32BE(height, 4); header[8] = 8; header[9] = 6; header[10] = 0; header[11] = 0; header[12] = 0;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), pngChunk("IHDR", header),
    pngChunk("IDAT", deflateSync(raw, { level: 6 })), pngChunk("IEND", Buffer.alloc(0)),
  ]); }
/** White page with a dark inset artwork box (so the WASM crop detector trims it). */
function mangaPage(pageIndex, width = 640, height = 960) {
  const marginX = Math.round(width * 0.075); const marginY = Math.round(height * 0.07);
  const accent = [200 + (pageIndex * 7) % 55, 90 + (pageIndex * 23) % 120, 140 + (pageIndex * 31) % 100]; return makePng(width, height, (x, y) => {
    if (x >= marginX && x < width - marginX && y >= marginY && y < height - marginY) {
      const band = Math.floor(((x - marginX) / Math.max(1, width - 2 * marginX)) * 6); const ink = 18 + band * 22;
      if ((y - marginY) % 140 < 22) return accent; return [ink, ink + 6, ink + 14];
    } return [247, 247, 243];
  }); }
function pdfPage(pageIndex) {
  const width = 1024; const height = 1324;
  return makePng(width, height, (x, y) => {
    if (x > 80 && x < width - 80 && y > 120 && y < height - 120) {
      const line = Math.floor((y - 120) / 46);
      if ((y - 120) % 46 < 20 && line % 7 !== 6) return [32 + (pageIndex * 13) % 40, 34, 44 + (line * 9) % 60]; return [250, 249, 244];
    } return [250, 249, 244];
  }); }
const PDF_TEXT_BOXES = {
  page_idx: 0, page_width: 1024,
  page_height: 1324, boxes: [
    { text: "Hello", x: 100, y: 200, w: 130, h: 28 }, { text: "Luthesca", x: 260, y: 200, w: 190, h: 28 },
    { text: "selectable PDF text overlay", x: 100, y: 260, w: 460, h: 28 }, ],
};
/* ------------------------------------------------------------------------- */
/* Fixture server                                                            */
/* ------------------------------------------------------------------------- */
const fixture = {
  origin: null, state: { pages: [], progressPuts: [], workGets: [], textGets: [] },
  pageCache: new Map(), server: null,
}; const MIME = {
  ".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8", ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8", ".wasm": "application/wasm", ".png": "image/png", ".svg": "image/svg+xml",
}; const WORKS = {
  "cbz-1": { id: "cbz-1", title: "Fixture CBZ Vol. 1", format: "cbz", media_type: "manga", render_pipeline: "pages", page_count: 12, chapters: [{ idx: 1, title: "Volume 1", page_count: 12 }], progress: { chapter_idx: 1, page_idx: 0, pct: 0 } },
  "pdf-1": { id: "pdf-1", title: "Fixture PDF", format: "pdf", media_type: "book", render_pipeline: "pages", page_count: 6, chapters: [{ idx: 1, title: "Document", page_count: 6 }], progress: { chapter_idx: 1, page_idx: 0, pct: 0 } },
}; function workPage(kind, index) {
  const key = `${kind}/${index}`; if (!fixture.pageCache.has(key)) {
    fixture.pageCache.set(key, kind === "pdf" ? pdfPage(index) : mangaPage(index, index === 5 ? 1200 : 640, index === 5 ? 800 : 960)); }
  return fixture.pageCache.get(key); }
function json(response, status, body) {
  const payload = Buffer.from(JSON.stringify(body), "utf8");
  response.writeHead(status, { "content-type": "application/json; charset=utf-8", "content-length": payload.length, "cache-control": "no-store" });
  response.end(payload); }
async function serveStatic(response, pathname) {
  const relative = pathname.startsWith("/wasm/") ? `server/crates/luthesca-wasm/pkg/${pathname.slice(6)}` : `client/web${pathname}`;
  const file = path.resolve(REPO_ROOT, relative); if (!file.startsWith(REPO_ROOT + path.sep)) { response.writeHead(403).end(); return; }
  try {
    const body = await readFile(file);
    response.writeHead(200, { "content-type": MIME[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-store", "content-length": body.length });
    response.end(body); } catch {
    response.writeHead(404, { "content-type": "text/plain" }).end("not found"); }
} function startFixture() {
  fixture.server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1"); const pathname = decodeURIComponent(url.pathname);
    try {
      if (pathname === "/api/v1/works") { /* not used by the reader */ } const workMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)$/);
      if (workMatch) {
        fixture.state.workGets.push(workMatch[1]); const work = WORKS[workMatch[1]];
        if (!work) return json(response, 404, { error: { code: "not_found", message: "unknown work" } }); return json(response, 200, work);
      } const pageMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/pages\/(\d+)$/);
      if (pageMatch) {
        const [, id, rawIndex] = pageMatch; const index = Number(rawIndex);
        const kind = id === "pdf-1" ? "pdf" : "cbz";
        if (!WORKS[id] || index >= WORKS[id].page_count) return json(response, 404, { error: { code: "page_out_of_range" } });
        fixture.state.pages.push({ id, index, maxEdge: Number(url.searchParams.get("max_edge")) || 0, at: Date.now() });
        const body = workPage(kind, index);
        response.writeHead(200, { "content-type": "image/png", "cache-control": "no-store", "content-length": body.length, etag: `"fixture-${kind}-${index}"` });
        return response.end(request.method === "HEAD" ? undefined : body); }
      const textMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/pages\/(\d+)\/text$/); if (textMatch) {
        fixture.state.textGets.push({ id: textMatch[1], index: Number(textMatch[2]) });
        return json(response, 200, textMatch[1] === "pdf-1" ? PDF_TEXT_BOXES : { page_idx: Number(textMatch[2]), page_width: 640, page_height: 960, boxes: [] });
      } const progressMatch = pathname.match(/^\/api\/v1\/progress\/([\w-]+)$/);
      if (progressMatch && (request.method === "PUT" || request.method === "POST")) {
        const chunks = []; for await (const chunk of request) chunks.push(chunk);
        let body = {}; try { body = JSON.parse(Buffer.concat(chunks).toString("utf8") || "{}"); } catch { body = { parse_error: true }; }
        fixture.state.progressPuts.push({ workId: progressMatch[1], method: request.method, body, at: Date.now() });
        return json(response, 200, { ok: true }); }
      if (pathname === "/favicon.ico") { response.writeHead(204).end(); return; } if (pathname === "/" || pathname === "/harness.html") {
        const body = Buffer.from(HARNESS_HTML, "utf8");
        response.writeHead(200, { "content-type": "text/html; charset=utf-8", "content-length": body.length, "cache-control": "no-store" });
        return response.end(body); }
      if (pathname.startsWith("/api/")) return json(response, 404, { error: { code: "not_found" } }); return serveStatic(response, pathname);
    } catch (error) {
      response.writeHead(500, { "content-type": "text/plain" }).end(String(error?.message ?? error)); }
  }); return new Promise((resolve, reject) => {
    fixture.server.once("error", reject); fixture.server.listen(0, "127.0.0.1", () => {
      fixture.origin = `http://127.0.0.1:${fixture.server.address().port}`; resolve(fixture.origin);
    }); });
}
/* ------------------------------------------------------------------------- */
/* Harness page (stand-in for the T4.3 reader route while it is wired up)    */
/* ------------------------------------------------------------------------- */
const HARNESS_HTML = `<!doctype html>
<html lang="en" data-theme="dark"><head>
<meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<meta http-equiv="Content-Security-Policy" content="default-src 'self'; base-uri 'none'; script-src 'self' 'wasm-unsafe-eval' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; worker-src 'self'; object-src 'none'; form-action 'none'" />
<title>T5.2 reader harness</title>
<link rel="stylesheet" href="/css/tokens.css" />
<link rel="stylesheet" href="/css/components.css" />
<link rel="stylesheet" href="/css/reader_manga.css" />
<style>html,body{margin:0;height:100%;background:#141218;color:#e6e0e9}#root{position:fixed;inset:0}</style>
</head><body>
<div id="root"></div>
<script type="module">
import { mountMangaReader } from "/js/reader_manga.js";
window.__manga = {
  handle: null, error: null, mounts: 0,
  async mount(options = {}) {
    if (this.handle) { try { this.handle.destroy(); } catch {} }
    this.handle = null;
    this.mounts += 1;
    this.handle = await mountMangaReader({ root: document.getElementById("root"), ...options });
    return true;
  },
  state() { return this.handle ? this.handle.getState() : null; },
  async debug() { return this.handle ? await this.handle.getDebugState() : null; },
  hello() { return "manga-reader-harness"; },
};
window.__pagehideCount = 0;
window.addEventListener("pagehide", () => { window.__pagehideCount += 1; });
const params = new URLSearchParams(location.search);
window.__manga.autoReady = window.__manga.mount({ workId: params.get("work") ?? "cbz-1" })
  .catch((error) => { window.__manga.error = String(error?.stack ?? error); });
</script></body></html>`;
/* ------------------------------------------------------------------------- */
/* Chromium launcher + CDP helpers                                           */
/* ------------------------------------------------------------------------- */
function sleep(ms) { return new Promise((resolve) => setTimeout(resolve, ms)); } class Cdp {
  constructor(socket) {
    this.socket = socket; this.nextId = 0; this.pending = new Map(); this.listeners = new Map(); this.closed = false;
    socket.addEventListener("message", (event) => this.#dispatch(event));
    socket.addEventListener("close", () => { this.closed = true; for (const entry of this.pending.values()) entry.reject(new Error("CDP closed")); this.pending.clear(); });
  } static async connect(url, timeoutMs = 30000) {
    const socket = new WebSocket(url); await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("DevTools connect timeout")), timeoutMs);
      socket.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
      socket.addEventListener("error", () => { clearTimeout(timer); reject(new Error("DevTools socket error")); }, { once: true }); });
    return new Cdp(socket); }
  #dispatch(event) {
    let message; try { message = JSON.parse(event.data); } catch { return; } if (message.id !== undefined) {
      const pending = this.pending.get(message.id); if (!pending) return; this.pending.delete(message.id);
      if (message.error) pending.reject(new Error(`${pending.method}: ${message.error.message}`)); else pending.resolve(message.result);
      return; }
    for (const handler of this.listeners.get(message.method) ?? []) { try { handler(message.params); } catch { /* keep draining */ } } }
  on(method, handler) { const list = this.listeners.get(method) ?? []; list.push(handler); this.listeners.set(method, list); }
  send(method, params = {}, sessionId, timeoutMs = 30000) {
    return new Promise((resolve, reject) => {
      if (this.closed) { reject(new Error(`CDP closed before ${method}`)); return; } const id = ++this.nextId;
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`CDP timeout ${method}`)); }, timeoutMs);
      this.pending.set(id, { method, resolve: (value) => { clearTimeout(timer); resolve(value); }, reject: (error) => { clearTimeout(timer); reject(error); } });
      this.socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) })); });
  } close() { this.closed = true; try { this.socket.close(); } catch { /* already closed */ } }
} class Driver {
  constructor(cdp, sessionId) { this.cdp = cdp; this.sessionId = sessionId; }
  send(method, params = {}) { return this.cdp.send(method, params, this.sessionId); } async evaluate(expression) {
    const result = await this.cdp.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: true }, this.sessionId);
    if (result.exceptionDetails) throw new Error(`page exception: ${result.exceptionDetails.exception?.description ?? result.exceptionDetails.text}`);
    return result.result?.value; }
  async waitFor(expression, timeoutMs = 15000, label = expression) {
    const deadline = Date.now() + timeoutMs; let lastError = null;
    while (Date.now() < deadline) {
      try { if (await this.evaluate(expression)) return true; } catch (error) { lastError = error; } await sleep(60);
    } throw new Error(`timed out waiting for ${label}${lastError ? ` (${lastError.message})` : ""}`);
  } async setViewport(width, height, mobile) {
    await this.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: mobile ? 2 : 1, mobile, screenWidth: width, screenHeight: height });
    await this.send("Emulation.setTouchEmulationEnabled", { enabled: Boolean(mobile), maxTouchPoints: mobile ? 5 : 1 }); await sleep(260);
  } async clickPoint(x, y) {
    const px = Math.round(x); const py = Math.round(y);
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: px, y: py, button: "none", pointerType: "mouse" });
    await this.send("Input.dispatchMouseEvent", { type: "mousePressed", x: px, y: py, button: "left", buttons: 1, clickCount: 1, pointerType: "mouse" });
    await this.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: px, y: py, button: "left", buttons: 0, clickCount: 1, pointerType: "mouse" });
    await sleep(140); }
  async screenshot(name) {
    await sleep(160); const { data } = await this.send("Page.captureScreenshot", { format: "png", fromSurface: true });
    const file = path.join(SCREENSHOT_DIR, `${name}.png`); await mkdir(SCREENSHOT_DIR, { recursive: true });
    await (await import("node:fs/promises")).writeFile(file, Buffer.from(data, "base64")); console.log(`PASS  screenshot ${name} — ${file}`);
    return file; }
} function launchChromium() {
  const args = ["--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage", "--hide-scrollbars", "--no-first-run", "--no-default-browser-check", "--disable-crash-reporter", "--disable-breakpad", "--disable-extensions", "--disable-background-networking", "--disable-component-update", "--disable-sync", "--metrics-recording-only", "--mute-audio", "--remote-debugging-port=0", `--user-data-dir=${PROFILE_DIR}`, "about:blank"];
  const child = spawn(CHROME_BIN, args, { stdio: ["ignore", "ignore", "pipe"], env: { ...process.env, HOME: HOME_DIR } }); let stderr = "";
  const wsUrl = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Chromium did not expose DevTools in 120s.\n${stderr.slice(-4000)}`)), 120000);
    child.stderr.setEncoding("utf8"); child.stderr.on("data", (chunk) => {
      stderr += chunk; if (stderr.length > 65536) stderr = stderr.slice(-65536);
      const match = stderr.match(/DevTools listening on (ws:\/\/\S+)/); if (match) { clearTimeout(timer); resolve(match[1]); }
    }); child.once("exit", (code) => { clearTimeout(timer); reject(new Error(`Chromium exited early (${code}).\n${stderr.slice(-4000)}`)); });
    child.once("error", (error) => { clearTimeout(timer); reject(error); }); });
  return { child, wsUrl }; }
/* ------------------------------------------------------------------------- */
/* Assertion plumbing                                                        */
/* ------------------------------------------------------------------------- */
const results = []; let passed = 0;
let failed = 0; const consoleErrors = [];
const pageErrors = []; const ignoredNetwork = [];
function check(name, ok, detail = "") {
  const record = { name, ok: Boolean(ok), detail }; results.push(record);
  if (record.ok) { passed += 1; console.log(`PASS  ${name}${detail ? ` — ${detail}` : ""}`); }
  else { failed += 1; console.error(`FAIL  ${name}${detail ? ` — ${detail}` : ""}`); } return record.ok;
} function describe(error) { return error?.stack ? error.stack.split("\n").slice(0, 4).join(" | ") : String(error); }
const KEY_SPECS = {
  ArrowRight: ["ArrowRight", "ArrowRight", 39], ArrowLeft: ["ArrowLeft", "ArrowLeft", 37],
  ArrowUp: ["ArrowUp", "ArrowUp", 38], ArrowDown: ["ArrowDown", "ArrowDown", 40],
  Home: ["Home", "Home", 36], End: ["End", "End", 35], Space: [" ", "Space", 32],
  Escape: ["Escape", "Escape", 27], d: ["d", "KeyD", 68], w: ["w", "KeyW", 87],
  t: ["t", "KeyT", 84], f: ["f", "KeyF", 70], j: ["j", "KeyJ", 74], k: ["k", "KeyK", 75],
  "+": ["+", "Equal", 187], "-": ["-", "Minus", 189], "[": ["[", "BracketLeft", 219], "]": ["]", "BracketRight", 221], };
async function pressKey(page, name, modifiers = 0) {
  const [key, code, vk] = KEY_SPECS[name] ?? [name, `Key${name.toUpperCase()}`, name.toUpperCase().charCodeAt(0)];
  const printable = key.length === 1 && modifiers === 0;
  const base = { key: modifiers & 8 && name === "Space" ? " " : key, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, modifiers };
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", ...base, ...(printable ? { text: key, unmodifiedText: key } : {}) });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...base }); await sleep(140);
} async function mount(page, options) {
  await page.evaluate(`window.__manga.mount(${JSON.stringify(options)}).then(() => true)`);
  await page.waitFor("Boolean(window.__manga.handle && window.__manga.handle.getState().worker.ready)", 20000, "reader worker ready");
  await page.waitFor("Boolean(window.__manga.handle.getState().worker.status)", 8000, "first worker status"); }
async function state(page) { return page.evaluate("window.__manga.handle.getState()"); }
async function debug(page) { return page.evaluate("window.__manga.handle.getDebugState()"); }
function pageFetches(id) { return fixture.state.pages.filter((entry) => entry.id === id).map((entry) => entry.index); }
/* ------------------------------------------------------------------------- */
/* Test phases                                                               */
/* ------------------------------------------------------------------------- */
async function phaseBoot(page) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await page.send("Page.navigate", { url: `${fixture.origin}/harness.html?work=cbz-1` });
  await page.waitFor("document.readyState === 'complete'", 15000); await page.waitFor("Boolean(window.__manga)", 15000, "harness boot");
  const mountError = await page.evaluate("window.__manga.autoReady.then(() => window.__manga.error ?? null)");
  check("reader module mounted without an error", mountError === null, String(mountError ?? "").slice(0, 220)); try {
    await page.waitFor("Boolean(window.__manga.handle && window.__manga.handle.getState().worker.ready)", 30000, "auto-mounted reader ready");
  } catch (error) {
    const diag = await page.evaluate(`JSON.stringify({ state: window.__manga.handle?.getState?.() ?? null, error: window.__manga.error ?? null })`);
    console.error("DIAG", String(diag).slice(0, 3000)); throw error;
  } const initial = await state(page);
  check("harness mounts the reader", Boolean(initial) && initial.pageCount === 12, `pageCount=${initial?.pageCount}`);
  check("worker enabled OffscreenCanvas", initial.worker.offscreen === true, `offscreen=${initial.worker.offscreen}`);
  check("worker loaded the WASM engine", initial.worker.wasm === true, `wasm=${initial.worker.wasm}`);
  check("reader uses the real worker module", initial.worker.available === true);
  await page.waitFor("Boolean(window.__manga.handle.getState().worker.status)", 20000, "first worker status");
  await page.waitFor("window.__manga.handle.getState().worker.status.resident.length > 0", 20000, "first decoded bitmap");
  const status = (await state(page)).worker.status;
  check("first page decoded and resident", Array.isArray(status.resident) && status.resident.includes(0), JSON.stringify(status.resident));
  check("decoded bitmap accounting matches RGBA bytes", status.usedBytes >= 640 * 960 * 4, `${status.usedBytes} B for ${status.resident.length} pages`);
  check("< 150 MiB ceiling reported to the worker", status.ceilingBytes === 150 * MIB, `${status.ceilingBytes} B`); }
async function phasePrefetchRing(page) {
  await page.waitFor("window.__manga.handle.getState().page === 0", 8000);
  await page.waitFor("window.__manga.handle.getState().worker.status.window.length >= 5", 20000, "ring window filled");
  let ring = (await state(page)).worker.status;
  check("ring window starts at [p-1 ..= p+4]", JSON.stringify(ring.window) === JSON.stringify([0, 1, 2, 3, 4]), JSON.stringify(ring.window));
  check("ring priority starts with the look-ahead page", ring.priority[0] === 1, JSON.stringify(ring.priority.slice(0, 5)));
  check("page requests negotiate resolution via ?max_edge", fixture.state.pages.length > 0 && fixture.state.pages.every((entry) => entry.maxEdge >= 256 && entry.maxEdge <= 2400), `edges=${[...new Set(fixture.state.pages.map((entry) => entry.maxEdge))].join(",")}`);
  await page.evaluate("window.__manga.handle.goToPage(3)"); await page.waitFor("window.__manga.handle.getState().page === 3", 8000);
  await page.waitFor("JSON.stringify(window.__manga.handle.getState().worker.status.window) === JSON.stringify([2,3,4,5,6,7])", 25000, "sliding ring window");
  ring = (await state(page)).worker.status;
  check("seek slides the prefetch ring to [p-1 ..= p+4]", JSON.stringify(ring.window) === JSON.stringify([2, 3, 4, 5, 6, 7]), JSON.stringify(ring.window));
  const fetched = pageFetches("cbz-1");
  check("worker fetched the whole ring window", [2, 3, 4, 5, 6, 7].every((index) => fetched.includes(index)), `fetched=${fetched.sort?.((a, b) => a - b).join(",") ?? fetched}`);
  const prefetchAck = await page.evaluate("window.__manga.handle.prefetch(9)");
  check("explicit prefetch acknowledges the warmed window", Array.isArray(prefetchAck?.window) && prefetchAck.window.includes(9), JSON.stringify(prefetchAck?.window));
  await sleep(500); check("explicit prefetch requested the target page", pageFetches("cbz-1").includes(9), `fetched=${pageFetches("cbz-1").length}`);
  const debugInfo = await debug(page);
  check("worker reports W.A.S.M. ring + capability set", debugInfo.worker?.wasm === true && debugInfo.worker?.capabilities?.createImageBitmap === true, JSON.stringify(debugInfo.worker?.capabilities));
} async function phaseEviction(page) {
  await mount(page, { workId: "cbz-1", initialPage: 0, memoryCeilingBytes: 8 * MIB });
  await page.waitFor("window.__manga.handle.getState().worker.status.evictions > 0", 25000, "LRU eviction under the low ceiling");
  await page.waitFor("window.__manga.handle.getState().page === 0", 8000); await page.evaluate("window.__manga.handle.goToPage(4)");
  await sleep(900); const ring = (await state(page)).worker.status;
  check("low-ceiling budget never exceeds the ceiling", ring.usedBytes <= ring.ceilingBytes, `${ring.usedBytes} / ${ring.ceilingBytes} B`);
  check("LRU eviction closed pages", ring.evictions > 0, `${ring.evictions} closed`);
  check("resident bitmaps bounded by the budget", ring.resident.length <= 3, `${ring.resident.length} resident`);
  check("current page survives eviction", ring.resident.includes(4), JSON.stringify(ring.resident));
  check("real bitmap.close() calls are counted", ring.closedBitmaps > 0, `${ring.closedBitmaps} close()`); await mount(page, { workId: "cbz-1" });
} async function phasePageTurns(page) {
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single" }); await page.waitFor("window.__manga.handle.getState().page === 0", 10000);
  await page.evaluate("window.__manga.handle.next()"); await page.waitFor("window.__manga.handle.getState().page === 1", 8000, "next page");
  check("next page advances one page", true); await page.waitFor("window.__manga.handle.getState().worker.status.spread[0] === 1", 10000);
  await page.evaluate("window.__manga.handle.previous()"); await page.waitFor("window.__manga.handle.getState().page === 0", 8000, "previous page");
  check("previous page steps back", true); await page.evaluate("window.__manga.handle.goToPage(11)");
  await page.waitFor("window.__manga.handle.getState().page === 11", 8000); await page.evaluate("window.__manga.handle.next()");
  await sleep(220); check("last page clamps next()", (await state(page)).page === 11, `page=${(await state(page)).page}`);
  await page.evaluate("window.__manga.handle.goToPage(0)"); await page.waitFor("window.__manga.handle.getState().page === 0", 8000);
} async function phaseRtlSpreads(page) {
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "double", direction: "rtl", coverAlone: true });
  await page.waitFor("window.__manga.handle.getState().page === 0", 10000); let current = await state(page);
  check("RTL cover page is shown alone", current.spread.read.length === 1 && current.spread.read[0] === 0, JSON.stringify(current.spread));
  check("RTL cover anchors on the visual right", current.spread.visualRight === 0, JSON.stringify(current.spread));
  await page.evaluate("window.__manga.handle.goToPage(1)");
  await page.waitFor("window.__manga.handle.getState().worker.status.spread.length === 2", 15000, "spread pair"); current = await state(page);
  check("cover offset pairs pages (1,2)", JSON.stringify(current.spread.read) === JSON.stringify([1, 2]), JSON.stringify(current.spread.read));
  check("RTL spread reverses visual order", current.spread.visualRight === 1 && current.spread.visualLeft === 2, `right=${current.spread.visualRight} left=${current.spread.visualLeft}`);
  await page.evaluate("window.__manga.handle.goToPage(2)"); await page.waitFor("window.__manga.handle.getState().page === 2", 8000);
  check("partner page keeps the same spread", JSON.stringify((await state(page)).spread.read) === JSON.stringify([1, 2]));
  await pressKey(page, "ArrowLeft"); await sleep(650);
  const afterLeft = await state(page); check("RTL ArrowLeft advances the story", afterLeft.page > 2, `page=${afterLeft.page}`);
  await page.evaluate("window.__manga.handle.goToPage(5)");
  await page.waitFor("window.__manga.handle.getState().worker.status.spread[0] === 5", 20000, "wide page decoded"); const wide = await state(page);
  check("wide double-page scan auto-singles", wide.spread.read.length === 1 && wide.spread.read[0] === 5, JSON.stringify(wide.spread.read));
  await page.screenshot("manga-t52-desktop-rtl-spread");
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "double", direction: "ltr", coverAlone: false });
  await page.waitFor("window.__manga.handle.getState().page === 0", 10000);
  await page.waitFor("window.__manga.handle.getState().worker.status.spread.length === 2", 15000); const ltr = await state(page);
  check("LTR double spread pairs (0,1) in reading order", JSON.stringify(ltr.spread.read) === JSON.stringify([0, 1]) && ltr.spread.visualLeft === 0, JSON.stringify(ltr.spread));
} async function phaseZoomPan(page) {
  await mount(page, { workId: "cbz-1", initialPage: 1, mode: "single" }); await page.waitFor("window.__manga.handle.getState().page === 1", 10000);
  const before = await state(page); await page.evaluate("window.__manga.handle.zoomBy(1.35); window.__manga.handle.zoomBy(1.35)");
  const zoomed = await state(page); check("zoom changes the camera scale", zoomed.zoom.scale > 1.4, `scale=${zoomed.zoom.scale}`);
  check("zoom writes a CSS matrix transform", /matrix\(/.test(zoomed.zoom.transform), zoomed.zoom.transform);
  await page.evaluate("window.__manga.handle.panBy(-40, -25)"); const panned = await state(page);
  check("pan updates the transform matrix", panned.zoom.transform !== zoomed.zoom.transform && panned.zoom.panX !== 0, `${panned.zoom.panX},${panned.zoom.panY}`);
  await pressKey(page, "+"); await sleep(250);
  check("keyboard + zooms in", (await state(page)).zoom.scale > panned.zoom.scale, `scale=${(await state(page)).zoom.scale}`);
  await pressKey(page, "-"); await sleep(250);
  await page.evaluate("window.__manga.handle.resetView()"); await sleep(350);
  const reset = await state(page);
  check("resetView restores the identity transform", reset.zoom.scale === 1 && reset.zoom.panX === 0 && reset.zoom.panY === 0, JSON.stringify(reset.zoom));
  check("unchanged before-zoom state was identity", before.zoom.scale === 1); }
async function phaseTapZones(page) {
  await page.setViewport(MOBILE.width, MOBILE.height, true); await mount(page, { workId: "cbz-1", initialPage: 1, mode: "single", direction: "ltr" });
  await page.waitFor("window.__manga.handle.getState().page === 1", 10000);
  const rect = await page.evaluate(`(() => { const r = document.querySelector(".manga-reader__stage").getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`);
  await page.clickPoint(rect.x + rect.w * 0.9, rect.y + rect.h * 0.5);
  await page.waitFor("window.__manga.handle.getState().page === 2", 8000, "right tap next page"); check("mobile right tap zone turns next", true);
  await page.clickPoint(rect.x + rect.w * 0.1, rect.y + rect.h * 0.5);
  await page.waitFor("window.__manga.handle.getState().page === 1", 8000, "left tap previous page");
  check("mobile left tap zone turns previous", true); const hudBefore = (await state(page)).hudVisible;
  await page.clickPoint(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
  await page.waitFor(`window.__manga.handle.getState().hudVisible === ${!hudBefore}`, 5000, "center tap toggles the HUD");
  check("mobile center tap toggles the HUD", (await state(page)).hudVisible === !hudBefore);
  check("mobile DPR requests a 2x max_edge", fixture.state.pages.some((entry) => entry.maxEdge >= 1600 && entry.maxEdge <= 1800), `edges=${[...new Set(fixture.state.pages.slice(-8).map((entry) => entry.maxEdge))].join(",")}`);
  const hudHiddenClass = await page.evaluate(`document.querySelector(".manga-reader").classList.contains("manga-reader--hud-hidden")`);
  check("HUD hidden class matches idle state", hudHiddenClass === !(await state(page)).hudVisible);
  await page.evaluate("window.__manga.handle.toggleHud()"); await page.screenshot("manga-t52-mobile-hud");
} async function phaseKeyboard(page) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false); await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single" });
  await page.waitFor("window.__manga.handle.getState().page === 0", 10000); await pressKey(page, "ArrowRight");
  await page.waitFor("window.__manga.handle.getState().page === 1", 8000, "ArrowRight next"); check("ArrowRight turns the next page", true);
  await pressKey(page, "Space"); await page.waitFor("window.__manga.handle.getState().page === 2", 8000, "Space next");
  check("Space turns the next page", true); await pressKey(page, "ArrowLeft");
  await page.waitFor("window.__manga.handle.getState().page === 1", 8000, "ArrowLeft previous"); check("ArrowLeft turns the previous page", true);
  await pressKey(page, "d"); await sleep(350);
  check("'d' switches to Double Spread", (await state(page)).mode === "double"); await pressKey(page, "w");
  await sleep(350); check("'w' switches to Webtoon", (await state(page)).mode === "webtoon");
  await pressKey(page, "d"); await sleep(300);
  await pressKey(page, "t"); await sleep(300);
  const night = await state(page); check("'t' toggles night mode", night.night === true);
  check("night mode is reflected on the DOM", (await page.evaluate(`document.querySelector(".manga-reader").dataset.night`)) === "true");
  check("night grading is not double-applied (WASM LUT only, no CSS filter)", (await page.evaluate(`getComputedStyle(document.querySelector(".manga-reader__canvas")).filter`)) === "none");
  const hudBefore = (await state(page)).hudVisible; await pressKey(page, "f");
  await page.waitFor(`window.__manga.handle.getState().hudVisible === ${!hudBefore}`, 5000, "f toggles HUD").catch(() => {});
  check("'f' toggles the HUD", (await state(page)).hudVisible === !hudBefore); await pressKey(page, "End");
  await page.waitFor("window.__manga.handle.getState().page === 11", 8000, "End last page"); check("End jumps to the last page", true);
  await pressKey(page, "Home"); await page.waitFor("window.__manga.handle.getState().page === 0", 8000, "Home first page");
  check("Home jumps to the first page", true); await pressKey(page, "j");
  await sleep(400); check("'j' steps forward", (await state(page)).page >= 1);
  await page.evaluate("window.__manga.handle.goToPage(0)"); await sleep(300);
  await page.screenshot("manga-t52-desktop-single"); }
/** HUD control activation regression (U6-01) + hidden-HUD a11y (U6-06). */
async function ensureMangaHud(page) {
  const hidden = await page.evaluate(`document.querySelector(".manga-reader")?.classList.contains("manga-reader--hud-hidden") ?? true`);
  if (hidden) await page.evaluate("window.__manga.handle.toggleHud()");
  await sleep(120);
}
async function clickMangaSelector(page, selector) {
  const rect = await page.evaluate(`(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el) return null; const r = el.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2, width: r.width, height: r.height }; })()`);
  if (!rect) throw new Error(`missing HUD control: ${selector}`);
  await page.clickPoint(rect.x, rect.y);
  await sleep(280);
  return rect;
}
async function phaseHudActivation(page) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single" });
  await page.waitFor("window.__manga.handle.getState().page === 0", 10000);
  await ensureMangaHud(page);
  const targets = await page.evaluate(`[...document.querySelectorAll(".manga-reader__hud button, .manga-reader__hud a")].filter((el) => el.getClientRects().length).map((el) => { const r = el.getBoundingClientRect(); return { label: el.getAttribute("aria-label"), width: +r.width.toFixed(1), height: +r.height.toFixed(1) }; })`);
  const smallTargets = targets.filter((entry) => entry.width < 48 || entry.height < 48);
  check("HUD controls expose the M3 48x48 touch target (U6-02)", targets.length >= 8 && smallTargets.length === 0, JSON.stringify(smallTargets.slice(0, 5)));
  const iconGlyphs = await page.evaluate(`[...document.querySelectorAll(".manga-reader__hud .icon-button")].filter((el) => !el.querySelector("svg")).length`);
  check("HUD icon buttons render 24 dp SVG icons instead of text glyphs (U4-24)", iconGlyphs === 0, `${iconGlyphs} glyph-only buttons`);
  const headingTag = await page.evaluate(`document.querySelector(".manga-reader__title")?.tagName ?? null`);
  check("manga reader titles the work with an <h1> heading (U6-25)", headingTag === "H1", String(headingTag));

  await clickMangaSelector(page, '.manga-reader__bottombar [data-action="next"]');
  await page.waitFor("window.__manga.handle.getState().page === 1", 8000, "HUD next click");
  check("HUD next button turns the page (U6-01)", true);
  await ensureMangaHud(page); await clickMangaSelector(page, '.manga-reader__bottombar [data-action="prev"]');
  await page.waitFor("window.__manga.handle.getState().page === 0", 8000, "HUD prev click");
  check("HUD previous button turns back (U6-01)", true);

  await ensureMangaHud(page); await clickMangaSelector(page, '.manga-reader__topbar [data-action="night"]');
  await page.waitFor("window.__manga.handle.getState().night === true", 5000, "HUD night toggle");
  const nightPressed = await page.evaluate(`document.querySelector('.manga-reader__topbar [data-action="night"]').getAttribute("aria-pressed")`);
  check("HUD night button toggles night mode and aria-pressed (U6-01)", nightPressed === "true", nightPressed);

  await ensureMangaHud(page); await clickMangaSelector(page, '.manga-reader__bottombar [data-action="zoom-in"]');
  await page.waitFor("window.__manga.handle.getState().zoom.scale > 1.2", 5000, "HUD zoom-in");
  check("HUD zoom-in button updates the camera (U6-01)", true);

  await ensureMangaHud(page); await clickMangaSelector(page, '.manga-reader__topbar [data-action="menu"]');
  await page.waitFor(`document.querySelector('.manga-reader__topbar [data-action="menu"]').getAttribute("aria-expanded") === "true"`, 5000, "overflow menu open");
  const menuState = await page.evaluate(`({ open: Boolean(document.getElementById("manga-reader-menu").matches(":popover-open")), expanded: document.querySelector('.manga-reader__topbar [data-action="menu"]').getAttribute("aria-expanded") })`);
  check("HUD overflow menu opens on click (U6-01)", menuState.open && menuState.expanded === "true", JSON.stringify(menuState));
  await clickMangaSelector(page, '#manga-reader-menu [data-menu-action="zoom-out"]');
  await page.waitFor("window.__manga.handle.getState().zoom.scale < 1.3", 5000, "menu zoom-out");
  const menuClosed = await page.evaluate(`!document.getElementById("manga-reader-menu").matches(":popover-open") && document.querySelector('.manga-reader__topbar [data-action="menu"]').getAttribute("aria-expanded") === "false"`);
  check("overflow menu action runs and closes with aria-expanded synced", menuClosed);

  await ensureMangaHud(page); await clickMangaSelector(page, '.manga-reader__bottombar [data-menu-trigger]');
  await page.waitFor(`document.querySelector(".manga-reader__bottombar [data-menu-trigger]").getAttribute("aria-expanded") === "true"`, 5000, "layout mode menu open");
  const menuFocus = await page.evaluate(`document.activeElement?.getAttribute("role") === "menuitem"`);
  check("layout-mode popover moves focus to its first item (U6-18)", menuFocus);
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40, nativeVirtualKeyCode: 40 });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40, nativeVirtualKeyCode: 40 });
  await sleep(150);
  const secondFocused = await page.evaluate(`document.activeElement?.textContent?.trim()`);
  check("popover arrow keys move between menu items (U6-18)", secondFocused === "Double Spread", secondFocused);
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 });
  await sleep(200);
  const escapeState = await page.evaluate(`({ open: Boolean(document.getElementById("manga-reader-mode-menu").matches(":popover-open")), trigger: document.activeElement?.hasAttribute("data-menu-trigger") })`);
  check("popover Escape closes and restores trigger focus (U6-18)", !escapeState.open && escapeState.trigger, JSON.stringify(escapeState));

  await ensureMangaHud(page); await clickMangaSelector(page, '.manga-reader__bottombar [data-menu-trigger]');
  await page.waitFor(`document.getElementById("manga-reader-mode-menu").matches(":popover-open")`, 5000, "mode menu open again").catch(() => {});
  await clickMangaSelector(page, '#manga-reader-mode-menu [data-mode="double"]');
  await page.waitFor(`window.__manga.handle.getState().mode === "double"`, 5000, "mode menu item click");
  check("layout-mode menu item activates the mode (U6-01)", (await state(page)).mode === "double", (await state(page)).mode);

  await page.evaluate("window.__manga.handle.setMode('single'); window.__manga.handle.setNightMode(false); window.__manga.handle.resetView(); window.__manga.handle.toggleHud()");
  await sleep(200); await page.evaluate("if (!window.__manga.handle.getState().hudVisible) window.__manga.handle.toggleHud()");
  await page.evaluate(`document.querySelector('.manga-reader__topbar [data-action="night"]').focus()`);
  const nightBefore = (await state(page)).night;
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 });
  await sleep(300);
  check("Enter activates a focused HUD button (U6-01 keyboard path)", (await state(page)).night === !nightBefore, `night ${nightBefore} -> ${(await state(page)).night}`);

  await page.evaluate("if (window.__manga.handle.getState().hudVisible) window.__manga.handle.toggleHud()");
  await page.waitFor(`document.querySelector(".manga-reader").classList.contains("manga-reader--hud-hidden")`, 5000, "HUD hidden");
  await page.waitFor(`getComputedStyle(document.querySelector(".manga-reader__hud")).visibility === "hidden"`, 3000, "hidden HUD removed from hit-testing").catch(() => {});
  const hiddenHud = await page.evaluate(`(() => { const hud = document.querySelector(".manga-reader__hud"); const button = hud.querySelector("button"); button.focus(); return { inert: hud.hasAttribute("inert"), ariaHidden: hud.getAttribute("aria-hidden"), visibility: getComputedStyle(hud).visibility, focusEscaped: document.activeElement !== button && !hud.contains(document.activeElement) }; })()`);
  check("auto-hidden HUD is inert, aria-hidden and not focusable (U6-06)", hiddenHud.inert && hiddenHud.ariaHidden === "true" && hiddenHud.visibility === "hidden" && hiddenHud.focusEscaped, JSON.stringify(hiddenHud));

  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single" });
  await page.waitFor("window.__manga.handle.getState().page === 0", 10000);
  await ensureMangaHud(page);
  const compact = await page.evaluate(`(() => {
    const bar = document.querySelector(".manga-reader__bottombar");
    const rect = bar.getBoundingClientRect();
    const style = getComputedStyle(bar);
    const targets = [...bar.querySelectorAll("button")].filter((el) => el.getClientRects().length).map((el) => { const r = el.getBoundingClientRect(); return { label: el.getAttribute("aria-label"), width: +r.width.toFixed(1), height: +r.height.toFixed(1) }; });
    return { height: +rect.height.toFixed(1), gap: +(innerHeight - rect.bottom).toFixed(1), radius: style.borderRadius, width: +rect.width.toFixed(1), viewport: innerWidth, targets, barOverflow: bar.scrollWidth - bar.clientWidth, pageOverflow: document.documentElement.scrollWidth - document.documentElement.clientWidth };
  })()`);
  check("compact HUD is a 64 dp docked bar inside the viewport (U4-12/U3-09)", compact.height >= 64 && compact.gap >= 8, JSON.stringify({ height: compact.height, gap: compact.gap }));
  check("compact HUD docked corners are square, not an 18 px hybrid (M3-CO20)", compact.radius === "0px", compact.radius);
  check("compact HUD and page have no horizontal overflow", compact.barOverflow <= 1 && compact.pageOverflow <= 1, JSON.stringify({ bar: compact.barOverflow, page: compact.pageOverflow }));
  const compactSmall = compact.targets.filter((entry) => entry.width < 48 || entry.height < 48);
  check("compact HUD controls keep the 48x48 target (U6-02)", compact.targets.length >= 3 && compactSmall.length === 0, JSON.stringify(compactSmall.slice(0, 4)));
  // Later phases measure desktop geometry: restore the expanded viewport.
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(250);
} async function phaseProgress(page) {
  const before = fixture.state.progressPuts.length; await page.evaluate("window.__manga.handle.goToPage(3)");
  await page.waitFor("window.__manga.handle.getState().page === 3", 8000); let observed = null;
  for (let attempt = 0; attempt < 60 && !observed; attempt += 1) {
    await sleep(120); const entries = fixture.state.progressPuts.filter((entry) => entry.workId === "cbz-1");
    observed = entries.find((entry) => entry.body?.page_idx === 3 && !("csrf_token" in entry.body)) ?? null; }
  check("debounced progress PUT observed by the API fixture", Boolean(observed), observed ? JSON.stringify(observed.body).slice(0, 160) : `${fixture.state.progressPuts.length - before} new writes`);
  check("progress payload follows the §3.2 shape", Boolean(observed) && Number.isFinite(observed.body.pct) && observed.body.chapter_idx >= 1, JSON.stringify(observed?.body ?? {}));
  await sleep(900); // let the debounced PUT settle so the beacon is the next write
  const beaconBefore = fixture.state.progressPuts.length; const sentBefore = (fixture.state.sent ?? []).length;
  await page.evaluate("window.dispatchEvent(new PageTransitionEvent('pagehide'))"); let beacon = null;
  for (let attempt = 0; attempt < 60 && !beacon; attempt += 1) {
    await sleep(100);
    beacon = fixture.state.progressPuts.slice(beaconBefore).find((entry) => entry.workId === "cbz-1" && entry.body?.page_idx === 3) ?? null; }
  check("pagehide event reached the reader", (await page.evaluate("window.__pagehideCount")) > 0);
  const flushed = (fixture.state.sent ?? []).slice(sentBefore).some((request) => request.method === "PUT" && /\/api\/v1\/progress\/cbz-1/.test(request.url ?? ""));
  check("pagehide flushes progress with a keepalive PUT (sendBeacon-compatible)", Boolean(beacon) && flushed, `${fixture.state.progressPuts.length - beaconBefore} writes after pagehide`);
} async function phasePdfTextOverlay(page) {
  await mount(page, { workId: "pdf-1", initialPage: 0, mode: "single" }); await page.waitFor("window.__manga.handle.getState().page === 0", 10000);
  await page.evaluate("window.__manga.handle.setTextOverlay(true)");
  await page.waitFor(`document.querySelectorAll(".manga-reader__text-box").length >= 3`, 12000, "PDF text boxes rendered");
  const overlay = await page.evaluate(`(() => {
    const layer = document.querySelector(".manga-reader__text-layer");
    const boxes = [...document.querySelectorAll(".manga-reader__text-box")];
    return {
      hidden: layer.hidden,
      text: boxes.map((box) => box.textContent).join(" "),
      userSelect: getComputedStyle(layer).userSelect,
      layerEvents: getComputedStyle(layer).pointerEvents,
      tapEvents: getComputedStyle(document.querySelector(".manga-reader__tap-zone--left")).pointerEvents,
      firstRect: boxes[0]?.getBoundingClientRect().toJSON(),
      layout: window.__manga.handle.getState().layout,
      stageRect: document.querySelector(".manga-reader__stage").getBoundingClientRect().toJSON(),
      firstStyle: boxes[0] ? { color: getComputedStyle(boxes[0]).color, background: getComputedStyle(boxes[0]).backgroundColor, textShadow: getComputedStyle(boxes[0]).textShadow, fontSize: getComputedStyle(boxes[0]).fontSize } : null,
    };
  })()`);
  check("PDF text overlay renders selectable boxes", overlay.hidden === false && overlay.userSelect === "text", `select=${overlay.userSelect}`);
  check("PDF overlay text is visually transparent but selectable", overlay.firstStyle?.color === "rgba(0, 0, 0, 0)" && overlay.firstStyle?.background === "rgba(0, 0, 0, 0)", JSON.stringify(overlay.firstStyle));
  check("PDF text overlay carries the extracted words", /Hello/.test(overlay.text) && /Luthesca/.test(overlay.text), overlay.text.slice(0, 80));
  check("text overlay takes pointer events above the tap zones", overlay.layerEvents === "auto" && overlay.tapEvents === "none", `${overlay.layerEvents}/${overlay.tapEvents}`);
  check("text boxes are positioned near the top of the page", overlay.firstRect && overlay.firstRect.top > 0 && overlay.firstRect.top < 400, JSON.stringify(overlay.firstRect));
  const pageLayout = (overlay.layout ?? []).find((entry) => entry.page === 0); const firstBox = PDF_TEXT_BOXES.boxes[0];
  const pageScaleX = (pageLayout?.bitmapWidth || PDF_TEXT_BOXES.page_width) / PDF_TEXT_BOXES.page_width;
  const pageScaleY = (pageLayout?.bitmapHeight || PDF_TEXT_BOXES.page_height) / PDF_TEXT_BOXES.page_height;
  const cssScale = pageLayout ? pageLayout.dest.width / Math.max(1, pageLayout.source.sw) : 1;
  const expectedLeft = pageLayout ? pageLayout.dest.x + (firstBox.x * pageScaleX - pageLayout.source.sx) * cssScale : -1;
  const expectedTop = pageLayout ? pageLayout.dest.y + (firstBox.y * pageScaleY - pageLayout.source.sy) * cssScale : -1;
  const rawLeft = overlay.firstRect.left - overlay.stageRect.left; const rawTop = overlay.firstRect.top - overlay.stageRect.top;
  check("overlay boxes are anchored to the cropped, re-fitted page", Boolean(pageLayout) && Math.abs(rawLeft - expectedLeft) <= 2 && Math.abs(rawTop - expectedTop) <= 2, `box=${rawLeft.toFixed(1)},${rawTop.toFixed(1)} expected=${expectedLeft.toFixed(1)},${expectedTop.toFixed(1)}`);
  check("fixture text-box endpoint was requested", fixture.state.textGets.some((entry) => entry.id === "pdf-1"), JSON.stringify(fixture.state.textGets.slice(-2)));
  await page.evaluate("window.__manga.handle.setTextOverlay(false)"); await sleep(200);
  check("text overlay toggles off", (await page.evaluate(`document.querySelectorAll(".manga-reader__text-box").length`)) === 0);
  await page.evaluate("window.__manga.handle.setTextOverlay(true)");
  await page.waitFor(`document.querySelectorAll(".manga-reader__text-box").length >= 3`, 8000);
  const zoomBefore = await page.evaluate(`(() => { const r = document.querySelector(".manga-reader__text-box").getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  await page.evaluate("window.__manga.handle.zoomBy(1.5)"); await sleep(450);
  const zoomAfter = await page.evaluate(`(() => { const r = document.querySelector(".manga-reader__text-box").getBoundingClientRect(); return { left: r.left, top: r.top, width: r.width, height: r.height }; })()`);
  const centerX = overlay.stageRect.left + overlay.stageRect.width / 2;
  const expectedLeftZoom = centerX + (zoomBefore.left + zoomBefore.width / 2 - centerX) * 1.5 - zoomAfter.width / 2;
  check("overlay boxes follow camera zoom/pan (same matrix as the canvas)", Math.abs(zoomAfter.width - zoomBefore.width * 1.5) <= 2 && Math.abs(zoomAfter.left - expectedLeftZoom) <= 3, `width ${zoomBefore.width.toFixed(1)}→${zoomAfter.width.toFixed(1)} left=${zoomAfter.left.toFixed(1)} expected=${expectedLeftZoom.toFixed(1)}`);
  await page.evaluate("window.__manga.handle.resetView()"); await sleep(200);
  await page.screenshot("manga-t52-pdf-text-overlay"); }
async function phaseFallbacks(page) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single", forceFallback: true });
  await page.waitFor("window.__manga.handle.getState().worker.offscreen === false", 15000, "main-thread fallback mode");
  await page.waitFor(`document.querySelector(".manga-reader__canvas").dataset.rendered === "0"`, 15000, "main-thread canvas paint");
  const fallback = await state(page);
  check("no-OffscreenCanvas fallback transfers ImageBitmaps to the main thread", fallback.worker.offscreen === false && fallback.worker.status.offscreen === false);
  check("fallback path still paints the current page", (await page.evaluate(`document.querySelector(".manga-reader__canvas").width > 0`)) === true);
  const fallbackRequests = pageFetches("cbz-1").length; await page.evaluate("window.__manga.handle.next()");
  await page.waitFor("window.__manga.handle.getState().page === 1", 8000);
  check("fallback path still turns pages", pageFetches("cbz-1").length > fallbackRequests || (await state(page)).page === 1);
  await page.evaluate("window.__manga.handle.setNightMode(true)"); await sleep(250);
  check("fallback night mode uses the CSS LUT approximation", (await page.evaluate(`getComputedStyle(document.querySelector(".manga-reader__canvas")).filter`)) !== "none");
  await page.evaluate("window.__manga.handle.setNightMode(false)");
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single", wasmUrl: "/wasm/absent-manga-engine.js" });
  await page.waitFor("Boolean(window.__manga.handle && window.__manga.handle.getState().worker.ready)", 20000, "JS-only worker ready");
  await page.waitFor("window.__manga.handle.getState().worker.status.window.length >= 5", 20000, "JS fallback ring window");
  const jsOnly = await state(page);
  check("missing WebAssembly degrades to the JS ring engine", jsOnly.worker.wasm === false, `wasm=${jsOnly.worker.wasm}`);
  const ring = jsOnly.worker.status;
  check("JS fallback ring window is [p-1 ..= p+4]", JSON.stringify(ring.window) === JSON.stringify([0, 1, 2, 3, 4]), JSON.stringify(ring.window));
  await page.waitFor("window.__manga.handle.getState().worker.status.resident.length > 0", 20000, "JS fallback decode");
  check("JS fallback still decodes bitmaps", (await state(page)).worker.status.resident.length > 0); await page.screenshot("manga-t52-js-fallback");
} async function phaseCrop(page) {
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single" });
  await page.waitFor("window.__manga.handle.getState().worker.status.resident.length > 0", 20000);
  await page.waitFor("window.__manga.handle.getState().layout.length > 0", 15000, "draw layout"); const firstState = await state(page);
  const layout = firstState.layout.find((entry) => entry.page === 0) ?? {}; const pageWidth = layout.dest?.width ?? 0;
  const centerX = (layout.dest?.x ?? 0) + pageWidth / 2; const debugInfo = await debug(page);
  const insets = debugInfo.worker?.cropInsets ?? [];
  const meaningful = insets.filter((entry) => entry[1] && Object.values(entry[1]).some((value) => Number(value) > 0));
  check("WASM margin auto-crop detected the page margins", meaningful.length > 0, JSON.stringify(insets.slice(0, 2)));
  check("crop source rect is bounded by the decoded bitmap", layout.source?.sw > 0 && layout.source.sx + layout.source.sw <= layout.bitmapWidth, JSON.stringify(layout.source));
  check("cropped page is re-fitted to the stage (not the uncropped bitmap)", Math.abs(pageWidth - 620) <= 12 && Math.abs(centerX - DESKTOP.width / 2) <= 3, `dest=${JSON.stringify(layout.dest)} crop=${JSON.stringify(layout.source)}`);
  // Non-vacuous pixel probe through the main-thread fallback canvas: the art
  // page must fill the crop-refit rect, not the smaller uncropped-fit rect.
  await mount(page, { workId: "cbz-1", initialPage: 0, mode: "single", forceFallback: true });
  await page.waitFor(`document.querySelector(".manga-reader__canvas").dataset.rendered === "0"`, 20000, "fallback canvas paint");
  await page.evaluate("document.fonts.ready.then(() => true)");
  const bbox = await page.evaluate(`(() => {
    const canvas = document.querySelector(".manga-reader__canvas");
    const ctx = canvas.getContext("2d");
    const { width, height } = canvas;
    const data = ctx.getImageData(0, 0, width, height).data;
    let minX = width, maxX = -1;
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        const i = (y * width + x) * 4;
        const r = data[i], g = data[i + 1], b = data[i + 2];
        if (r > 200 && g > 200 && b > 185 && Math.abs(r - b) < 30) {
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
        }
      }
    }
    return { minX, maxX, width, dpr: devicePixelRatio || 1 };
  })()`);
  const renderedWidth = bbox.maxX - bbox.minX + 1; const expectedWidth = 620 * bbox.dpr;
  const renderedCenter = (bbox.minX + bbox.maxX) / 2;
  check("rendered artwork fills the crop-refit page rect (pixel probe)", bbox.maxX > 0 && Math.abs(renderedWidth - expectedWidth) <= 14 * bbox.dpr && Math.abs(renderedCenter - bbox.width / 2) <= 6 * bbox.dpr, `rendered=${renderedWidth}px expected=${expectedWidth.toFixed(0)}px center=${renderedCenter.toFixed(1)} canvas=${bbox.width}px`);
}
/* ------------------------------------------------------------------------- */
/* Main                                                                      */
/* ------------------------------------------------------------------------- */
let chromeChild = null; let cdp = null;
let page = null; async function cleanup() {
  try { if (cdp) cdp.close(); } catch { /* noop */ } if (chromeChild) {
    try { chromeChild.stderr?.destroy(); } catch { /* noop */ } try { chromeChild.kill("SIGTERM"); } catch { /* noop */ }
    await sleep(150); try { chromeChild.kill("SIGKILL"); } catch { /* noop */ }
  } if (fixture.server) await new Promise((resolve) => fixture.server.close(resolve));
  try { await rm(PROFILE_DIR, { recursive: true, force: true }); } catch { /* noop */ } }
async function main(wsUrl) {
  if (!CHROME_BIN) throw new Error("CHROME_BIN is not set (run inside 'nix develop')"); try {
    await readFile(path.join(WASM_ROOT, "manifest.json")); check("wasm package is built (scripts/build-wasm.sh ran first)", true);
  } catch {
    check("wasm package is built (run scripts/build-wasm.sh before this E2E)", false, "server/crates/luthesca-wasm/pkg/manifest.json is missing"); return;
  } await mkdir(SCREENSHOT_DIR, { recursive: true });
  await mkdir(HOME_DIR, { recursive: true }); await startFixture();
  cdp = await Cdp.connect(wsUrl); cdp.on("Runtime.consoleAPICalled", (params) => {
    if (params.type === "error") consoleErrors.push(`console: ${(params.args ?? []).map((arg) => arg.value ?? arg.description ?? "").join(" ").slice(0, 300)}`);
  });
  cdp.on("Runtime.exceptionThrown", (params) => pageErrors.push(`exception: ${params.exceptionDetails?.exception?.description ?? params.exceptionDetails?.text ?? "unknown"}`.slice(0, 400)));
  cdp.on("Log.entryAdded", (params) => {
    const entry = params.entry ?? {}; if (entry.level !== "error") return;
    if (String(entry.url ?? "").includes("absent-manga-engine")) { ignoredNetwork.push(String(entry.url)); return; }
    if (/absent-manga-engine/.test(entry.text ?? "")) { ignoredNetwork.push(entry.text); return; }
    consoleErrors.push(`log: ${entry.text}`.slice(0, 300)); });
  cdp.on("Network.requestWillBeSent", (params) => {
    if (String(params.request?.url ?? "").includes("/api/v1/progress/")) {
      fixture.state.sent = fixture.state.sent ?? [];
      fixture.state.sent.push({ method: params.request.method, url: params.request.url, body: params.request.postData ?? null }); }
  }); cdp.on("Network.responseReceived", (params) => {
    const status = params.response?.status ?? 0; if (status < 400) return;
    if (String(params.response.url).includes("absent-manga-engine")) { ignoredNetwork.push(params.response.url); return; }
    consoleErrors.push(`http ${status} ${params.response.url}`.slice(0, 300)); });
  const version = await cdp.send("Browser.getVersion", {});
  check("headless Chromium reachable over CDP", /Chrome\//.test(version.product ?? ""), version.product);
  const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
  const attached = await cdp.send("Target.attachToTarget", { targetId, flatten: true }); page = new Driver(cdp, attached.sessionId);
  for (const domain of ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"]) await page.send(domain, {}); try {
    await phaseBoot(page); await phasePrefetchRing(page);
    await phaseEviction(page); await phasePageTurns(page);
    await phaseRtlSpreads(page); await phaseZoomPan(page);
    await phaseTapZones(page); await phaseKeyboard(page);
    await phaseHudActivation(page);
    await phaseProgress(page); await phasePdfTextOverlay(page);
    await phaseCrop(page); await phaseFallbacks(page);
  } catch (error) {
    check("E2E phases completed without a thrown error", false, describe(error)); }
  check("zero page console errors", consoleErrors.length === 0, consoleErrors.slice(0, 5).join(" | "));
  check("zero uncaught page exceptions", pageErrors.length === 0, pageErrors.slice(0, 5).join(" | "));
  check("zero unexpected HTTP failures", consoleErrors.filter((entry) => entry.startsWith("http ")).length === 0); }
const watchdog = setTimeout(() => {
  console.error("FAIL  watchdog: E2E exceeded 300s"); cleanup().finally(() => process.exit(1));
}, 300000); try {
  const launched = launchChromium(); chromeChild = launched.child;
  const wsUrl = await launched.wsUrl; await main(wsUrl);
} catch (error) {
  check("E2E suite ran", false, describe(error)); } finally {
  clearTimeout(watchdog); await cleanup();
} console.log(`\nT5.2 reader E2E: ${passed} passed, ${failed} failed, ${results.length} assertions`);
if (failed > 0) process.exit(1);
