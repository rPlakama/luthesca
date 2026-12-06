#!/usr/bin/env node
/**
 * Luthesca moontier baseline — real-reader verification in headless Chromium.
 *
 * Drives the live server (admin session cookie injected from the harness
 * session.json) through the real zero-bundler client over the DevTools
 * protocol, and records PASS/FAIL per capability plus PNG screenshots:
 *
 *   /library               catalog grid renders seeded work cards
 *   /works/{id}            work detail hero/metadata renders
 *   /reader/{manga cbz}    pages render in the WASM/OffscreenCanvas worker,
 *                          next/previous change pages, the debounced progress
 *                          PUT is observed, and the page survives a reload
 *   /reader/{novel epub}   sanitized chapter HTML renders, chapter next/prev
 *                          navigates, in-chapter `/` search finds matches,
 *                          progress anchor survives a reload
 *
 * Never fails the whole baseline: every capability is captured in the result
 * JSON and the process exits 0 (pass --strict to exit 1 on any FAIL).
 *
 * Usage:
 *   node scripts/moontier-test/readers.mjs --state DIR --origin URL \
 *     --session session.json --shots docs/moontier/shots --out readers.json
 */

import http from "node:http";
import { spawn } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";
import { inflateSync } from "node:zlib";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/* ------------------------------- args ---------------------------------- */
function parseArgs(argv) {
  const options = {
    state: ".", origin: "http://127.0.0.1:8910", session: "", chromeBin: "",
    shots: "docs/moontier/shots", out: "readers.json", strict: false,
    width: 1440, height: 1000,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--strict") { options.strict = true; continue; }
    if (!arg.startsWith("--")) continue;
    const key = arg.slice(2).replace(/-([a-z])/g, (_all, ch) => ch.toUpperCase());
    const value = argv[index + 1];
    if (value === undefined) throw new Error(`missing value for ${arg}`);
    options[key] = value;
    index += 1;
  }
  options.width = Number(options.width);
  options.height = Number(options.height);
  return options;
}

/* ---------------------------- raw HTTP JSON ----------------------------- */
function httpJson(origin, pathname, cookie, timeoutMs = 30000) {
  return new Promise((resolve, reject) => {
    const url = new URL(pathname, origin);
    const request = http.request({
      host: url.hostname, port: url.port, path: url.pathname + url.search,
      method: "GET", headers: { Cookie: cookie, Connection: "close" }, timeout: timeoutMs,
    }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const body = Buffer.concat(chunks).toString("utf8");
        if (response.statusCode >= 400) {
          reject(new Error(`GET ${pathname} -> HTTP ${response.statusCode}: ${body.slice(0, 200)}`));
          return;
        }
        try { resolve(JSON.parse(body)); } catch (error) { reject(new Error(`bad JSON ${pathname}: ${error}`)); }
      });
    });
    request.on("timeout", () => request.destroy(new Error(`GET ${pathname} timed out`)));
    request.on("error", reject);
    request.end();
  });
}

/** Same-origin JSON mutation with the session cookie + CSRF token. */
function httpMutation(origin, method, pathname, cookie, csrf, body) {
  return new Promise((resolve, reject) => {
    const url = new URL(pathname, origin);
    const payload = Buffer.from(JSON.stringify(body));
    const request = http.request({
      host: url.hostname, port: url.port, path: url.pathname + url.search,
      method,
      headers: {
        Cookie: cookie, "Content-Type": "application/json",
        "Content-Length": String(payload.length),
        Origin: origin, "Sec-Fetch-Site": "same-origin",
        "X-Luthesca-CSRF": csrf, Connection: "close",
      },
      timeout: 15000,
    }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        if (response.statusCode >= 400) {
          reject(new Error(`${method} ${pathname} -> HTTP ${response.statusCode}: ${text.slice(0, 200)}`));
          return;
        }
        try { resolve(JSON.parse(text)); } catch { resolve(text); }
      });
    });
    request.on("timeout", () => request.destroy(new Error(`${method} ${pathname} timed out`)));
    request.on("error", reject);
    request.end(payload);
  });
}

/* --------------------------- painted-pixel check ------------------------ */
// The manga page is drawn by the reader Web Worker into a transferred
// OffscreenCanvas, so neither the DOM nor `canvas.toDataURL()` can prove paint.
// Decode the CDP screenshot (8-bit RGBA PNG) and measure the centre region: a
// blank stage is a near-uniform dark rectangle.
function decodePng(buffer) {
  if (buffer.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a") {
    throw new Error("screenshot is not a PNG");
  }
  let offset = 8;
  let width = 0;
  let height = 0;
  let colorType = 0;
  const idat = [];
  while (offset < buffer.length) {
    const length = buffer.readUInt32BE(offset);
    const type = buffer.subarray(offset + 4, offset + 8).toString("ascii");
    const data = buffer.subarray(offset + 8, offset + 8 + length);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      colorType = data[9];
    } else if (type === "IDAT") {
      idat.push(data);
    } else if (type === "IEND") {
      break;
    }
    offset += 12 + length;
  }
  if (colorType !== 6 && colorType !== 2) {
    throw new Error(`unsupported PNG color type ${colorType}`);
  }
  const raw = inflateSync(Buffer.concat(idat));
  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const pixels = Buffer.alloc(stride * height);
  let previous = Buffer.alloc(stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)];
    const line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    const out = pixels.subarray(y * stride, (y + 1) * stride);
    for (let x = 0; x < stride; x += 1) {
      const left = x >= bpp ? out[x - bpp] : 0;
      const up = previous[x];
      const upLeft = x >= bpp ? previous[x - bpp] : 0;
      let value = line[x];
      if (filter === 1) value += left;
      else if (filter === 2) value += up;
      else if (filter === 3) value += Math.floor((left + up) / 2);
      else if (filter === 4) {
        const p = left + up - upLeft;
        const pa = Math.abs(p - left);
        const pb = Math.abs(p - up);
        const pc = Math.abs(p - upLeft);
        value += (pa <= pb && pa <= pc) ? left : (pb <= pc ? up : upLeft);
      }
      out[x] = value & 0xff;
    }
    previous = out;
  }
  return { width, height, pixels, channels: bpp };
}

function paintStats(buffer) {
  const { width, height, pixels, channels } = decodePng(buffer);
  const x0 = Math.floor(width * 0.2);
  const x1 = Math.floor(width * 0.8);
  const y0 = Math.floor(height * 0.2);
  const y1 = Math.floor(height * 0.8);
  const buckets = new Set();
  let sum = 0;
  let sumSq = 0;
  let count = 0;
  for (let y = y0; y < y1; y += 3) {
    for (let x = x0; x < x1; x += 3) {
      const index = (y * width + x) * channels;
      const r = pixels[index];
      const g = pixels[index + 1];
      const b = pixels[index + 2];
      buckets.add(((r >> 4) << 8) | ((g >> 4) << 4) | (b >> 4));
      const luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
      sum += luma;
      sumSq += luma * luma;
      count += 1;
    }
  }
  const mean = sum / count;
  const variance = Math.max(0, sumSq / count - mean * mean);
  return { width, height, uniqueColorBuckets: buckets.size,
    meanLuma: Number(mean.toFixed(1)), lumaVariance: Number(variance.toFixed(1)) };
}

/* ------------------------------- chromium ------------------------------- */
function freePort() {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

async function waitJson(url, timeoutMs = 120000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(2000) });
      if (response.ok) return await response.json();
    } catch { /* chromium starting */ }
    await sleep(150);
  }
  throw new Error(`DevTools endpoint never answered: ${url}`);
}

async function launchChromium(options, profileDir) {
  const port = await freePort();
  const args = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage",
    "--hide-scrollbars", "--no-first-run", "--no-default-browser-check",
    "--disable-crash-reporter", "--disable-breakpad", "--disable-extensions",
    "--disable-background-networking", "--disable-component-update", "--disable-sync",
    "--metrics-recording-only", "--mute-audio",
    `--window-size=${options.width},${options.height}`,
    `--remote-debugging-port=${port}`, `--user-data-dir=${profileDir}`, "about:blank",
  ];
  rmSync(profileDir, { recursive: true, force: true });
  mkdirSync(profileDir, { recursive: true });
  const child = spawn(options.chromeBin, args, {
    stdio: ["ignore", "ignore", "pipe"],
    env: { ...process.env, HOME: profileDir },
  });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => { stderr = (stderr + chunk).slice(-32768); });
  const exit = new Promise((resolve) => child.once("exit", (code) => resolve(code)));
  // Prefer the page target's own WebSocket so no session plumbing is needed.
  const targets = await waitJson(`http://127.0.0.1:${port}/json/list`);
  const page = targets.find((target) => target.type === "page");
  if (!page?.webSocketDebuggerUrl) throw new Error(`no page target; stderr: ${stderr.slice(-2000)}`);
  return { child, exit, wsUrl: page.webSocketDebuggerUrl, port };
}

/* --------------------------------- CDP ---------------------------------- */
class Cdp {
  constructor(wsUrl) {
    this.wsUrl = wsUrl;
    this.nextId = 0;
    this.pending = new Map();
    this.listeners = new Map();
    this.closed = false;
    this.events = [];
  }

  static async connect(wsUrl) {
    const client = new Cdp(wsUrl);
    client.socket = new WebSocket(wsUrl);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("CDP connect timeout")), 20000);
      client.socket.addEventListener("open", () => { clearTimeout(timer); resolve(); });
      client.socket.addEventListener("error", () => { clearTimeout(timer); reject(new Error("CDP socket error")); });
      client.socket.addEventListener("message", (event) => client.#onMessage(event));
    });
    return client;
  }

  #onMessage(event) {
    let message;
    try { message = JSON.parse(event.data); } catch { return; }
    if (message.id !== undefined) {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      this.pending.delete(message.id);
      if (message.error) pending.reject(new Error(`${pending.method}: ${message.error.message}`));
      else pending.resolve(message.result ?? {});
      return;
    }
    if (message.method) {
      this.events.push({ method: message.method, params: message.params, t: Date.now() });
      if (this.events.length > 4000) this.events.splice(0, 2000);
      for (const handler of this.listeners.get(message.method) ?? []) {
        try { handler(message.params); } catch { /* listeners must not throw */ }
      }
    }
  }

  on(method, handler) {
    const handlers = this.listeners.get(method) ?? [];
    handlers.push(handler);
    this.listeners.set(method, handlers);
  }

  send(method, params = {}, timeoutMs = 45000) {
    if (this.closed) return Promise.reject(new Error(`CDP closed before ${method}`));
    const id = ++this.nextId;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP timeout: ${method}`));
      }, timeoutMs);
      this.pending.set(id, {
        method,
        resolve: (value) => { clearTimeout(timer); resolve(value); },
        reject: (error) => { clearTimeout(timer); reject(error); },
      });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    this.closed = true;
    try { this.socket.close(); } catch { /* already closed */ }
  }
}

/* ------------------------------ page driver ----------------------------- */
class Page {
  constructor(cdp, options) {
    this.cdp = cdp;
    this.options = options;
    this.requests = [];
    cdp.on("Network.requestWillBeSent", (params) => {
      this.requests.push({ id: params.requestId, method: params.request.method,
        url: params.request.url, status: null, t: Date.now(),
        postData: params.request.postData ?? null });
      if (this.requests.length > 3000) this.requests.splice(0, 1500);
    });
    cdp.on("Network.responseReceived", (params) => {
      const entry = this.requests.find((row) => row.id === params.requestId);
      if (entry) entry.status = params.response.status;
    });
    this.console = [];
    cdp.on("Runtime.consoleAPICalled", (params) => {
      const text = (params.args ?? []).map((arg) =>
        arg.value ?? arg.description ?? arg.type).join(" ");
      this.console.push(`${params.type}: ${text}`.slice(0, 300));
      if (this.console.length > 200) this.console.splice(0, 100);
    });
    cdp.on("Runtime.exceptionThrown", (params) => {
      const text = params.exceptionDetails?.exception?.description
        ?? params.exceptionDetails?.text ?? "exception";
      this.console.push(`exception: ${String(text).slice(0, 300)}`);
    });
  }

  async evaluate(expression, { awaitPromise = true } = {}) {
    const result = await this.cdp.send("Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise, userGesture: true });
    if (result.exceptionDetails) {
      const text = result.exceptionDetails.exception?.description ?? result.exceptionDetails.text;
      throw new Error(`page exception: ${text}\n${expression.slice(0, 400)}`);
    }
    return result.result?.value;
  }

  async waitFor(expression, { timeoutMs = 30000, label = expression, pollMs = 100 } = {}) {
    const deadline = Date.now() + timeoutMs;
    let last = null;
    while (Date.now() < deadline) {
      try { if (await this.evaluate(expression)) return true; } catch (error) { last = error; }
      await sleep(pollMs);
    }
    throw new Error(`timeout waiting for ${label}${last ? ` (${last.message})` : ""}`);
  }

  async navigate(url) {
    const result = await this.cdp.send("Page.navigate", { url });
    if (result.errorText) throw new Error(`Page.navigate(${url}): ${result.errorText}`);
    await this.waitFor(
      "window.__luthesca && window.__luthesca.state && window.__luthesca.state.ready === true && document.readyState === 'complete'",
      { label: `app ready at ${url}`, timeoutMs: 45000 });
  }

  async screenshot(file) {
    const { data } = await this.cdp.send("Page.captureScreenshot", { format: "png", fromSurface: true });
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, Buffer.from(data, "base64"));
    return file;
  }

  async click(selector) {
    const clicked = await this.evaluate(`(() => {
      const element = document.querySelector(${JSON.stringify(selector)});
      if (!element) return false;
      element.scrollIntoView({ block: "center", behavior: "instant" });
      element.click();
      return true;
    })()`);
    if (!clicked) throw new Error(`cannot click missing element: ${selector}`);
  }

  async dispatchKey(key, code = key) {
    await this.evaluate(`document.dispatchEvent(new KeyboardEvent('keydown',
      { key: ${JSON.stringify(key)}, code: ${JSON.stringify(code)}, bubbles: true, cancelable: true }))`);
  }

  waitForRequest(predicate, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    return new Promise((resolve, reject) => {
      const tick = () => {
        const match = this.requests.find(predicate);
        if (match) { resolve(match); return; }
        if (Date.now() > deadline) { reject(new Error("timed out waiting for network request")); return; }
        setTimeout(tick, 80);
      };
      tick();
    });
  }

  waitForQuiet(ms = 500) { return sleep(ms); }
}

/* -------------------------------- checks -------------------------------- */
function makeRecorder() {
  const checks = [];
  return {
    checks,
    record(name, status, detail, evidence) {
      checks.push({ name, status, detail, evidence: evidence ?? null });
      console.log(`  [${status}] ${name}${detail ? ` — ${detail}` : ""}`);
    },
  };
}

let activePage = null;

async function diagnose(page) {
  if (!page) return "";
  try {
    const state = await page.evaluate(`(() => ({
      href: location.href,
      ready: Boolean(window.__luthesca?.state?.ready),
      pipeline: document.documentElement.dataset.readerPipeline ?? null,
      manga: Boolean(document.querySelector(".manga-reader")),
      novel: Boolean(document.querySelector(".novel-reader")),
      page: document.querySelector(".manga-reader")?.dataset.page ?? null,
      chapter: document.querySelector(".novel-reader")?.dataset.chapter ?? null,
      counter: document.querySelector(".manga-reader__counter")?.textContent?.trim() ?? null,
      proseLen: (document.querySelector("#novel-prose")?.textContent ?? "").trim().length,
      blocks: document.querySelectorAll(".novel-block").length,
      status: document.querySelector(".novel-status")?.textContent ?? null,
      errorText: (document.querySelector(".error-state")?.textContent
        ?? document.querySelector("[role=alert]")?.textContent ?? "").slice(0, 160),
    }))()`);
    const consoleTail = (page.console ?? []).slice(-5);
    return `${JSON.stringify(state)} console=${JSON.stringify(consoleTail)}`;
  } catch (error) {
    return `diagnostics failed: ${error.message}`;
  }
}

async function safeCheck(recorder, name, run) {
  try {
    const detail = await run();
    recorder.record(name, "PASS", typeof detail === "string" ? detail : JSON.stringify(detail ?? ""));
    return true;
  } catch (error) {
    const details = await diagnose(activePage);
    recorder.record(name, "FAIL", `${error.message}${details ? ` | ${details}` : ""}`);
    return false;
  }
}

async function chapterOneTextLength(origin, cookie, workId) {
  try {
    const payload = await httpJson(origin, `/api/v1/works/${workId}/chapters/1`, cookie);
    const html = payload.chapter?.html ?? "";
    return html.replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim().length;
  } catch { return 0; }
}

async function pickWorks(origin, cookie) {
  const manga = await httpJson(origin, "/api/v1/works?limit=500&media_type=manga", cookie);
  const novels = await httpJson(origin, "/api/v1/works?limit=500&media_type=novel", cookie);
  const cbz = (manga.items ?? []).filter((work) =>
    work.format === "cbz" && work.page_count >= 30 && work.page_count <= 160);
  const epub = (novels.items ?? []).filter((work) =>
    work.format === "epub" && work.chapter_count >= 5 && work.chapter_count <= 150);
  if (cbz.length === 0) throw new Error("no usable manga CBZ work (page_count 20..300)");
  if (epub.length === 0) throw new Error("no usable novel EPUB work (chapter_count >= 5)");
  const idealPages = (work) => Math.abs(work.page_count - 90);
  const idealChapters = (work) => Math.abs(work.chapter_count - 20);
  cbz.sort((left, right) => (idealPages(left) - idealPages(right))
    || left.title.localeCompare(right.title));
  epub.sort((left, right) => (idealChapters(left) - idealChapters(right))
    || left.title.localeCompare(right.title));
  const chosen = { manga: cbz.find((work) => work.cover_id) ?? cbz[0], novel: null };
  // Prefer a novel whose *first* chapter is real prose: many EPUBs put a
  // cover/title page in spine item 1, which renders as an empty chapter.
  for (const candidate of epub) {
    if (await chapterOneTextLength(origin, cookie, candidate.id) >= 600) {
      chosen.novel = candidate;
      break;
    }
  }
  if (!chosen.novel) throw new Error("no novel EPUB with prose in chapter 1");
  return chosen;
}

/* --------------------------------- main --------------------------------- */
async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (!options.chromeBin) throw new Error("--chrome-bin is required");
  const session = JSON.parse(readFileSync(options.session, "utf8"));
  const cookie = session.cookie;
  const profileDir = path.join(options.state, "chrome-profile");
  mkdirSync(options.shots, { recursive: true });

  const recorder = makeRecorder();
  const result = { origin: options.origin, startedAt: new Date().toISOString(),
    chosen: null, checks: recorder.checks, screenshots: [], errors: [] };
  const chromium = await launchChromium(options, profileDir);
  const cdp = await Cdp.connect(chromium.wsUrl);
  const page = new Page(cdp, options);
  activePage = page;
  let failed = false;
  try {
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Network.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: options.width, height: options.height, deviceScaleFactor: 1, mobile: false,
      screenWidth: options.width, screenHeight: options.height,
    });
    const cookieValue = cookie.split(";")[0];
    const cookieName = cookieValue.split("=")[0];
    const cookieBody = cookieValue.slice(cookieName.length + 1);
    const setCookie = await cdp.send("Network.setCookie", {
      name: cookieName, value: cookieBody, url: options.origin,
      path: "/", httpOnly: true, sameSite: "Lax",
    });
    if (!setCookie.success) throw new Error("Network.setCookie rejected the session cookie");

    const chosen = await pickWorks(options.origin, cookie);
    // Deterministic starting point: clear any progress this harness persisted
    // during an earlier run, so page/chapter expectations are stable.
    const csrf = session.csrf;
    await httpMutation(options.origin, "PUT", `/api/v1/progress/${chosen.manga.id}`,
      cookie, csrf, { chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0 });
    await httpMutation(options.origin, "PUT", `/api/v1/progress/${chosen.novel.id}`,
      cookie, csrf, { chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0 });
    result.chosen = {
      manga: { id: chosen.manga.id, title: chosen.manga.title,
        page_count: chosen.manga.page_count, format: chosen.manga.format,
        library: chosen.manga.library_id },
      novel: { id: chosen.novel.id, title: chosen.novel.title,
        chapter_count: chosen.novel.chapter_count, format: chosen.novel.format,
        library: chosen.novel.library_id },
    };
    console.log(`chosen manga: ${chosen.manga.title} [${chosen.manga.id}] `
      + `${chosen.manga.page_count}p; novel: ${chosen.novel.title} `
      + `[${chosen.novel.id}] ${chosen.novel.chapter_count}ch`);

    /* ---- library grid ---- */
    await page.navigate(`${options.origin}/library`);
    const gridOk = await safeCheck(recorder, "library grid renders work cards", async () => {
      await page.waitFor("document.querySelectorAll('.work-card').length > 0",
        { label: "work cards", timeoutMs: 30000 });
      const count = await page.evaluate("document.querySelectorAll('.work-card').length");
      const libraries = await httpJson(options.origin, "/api/v1/libraries", cookie);
      const total = (libraries.libraries ?? []).reduce((sum, row) => sum + row.work_count, 0);
      if (total === 0) throw new Error("catalog is empty");
      result.screenshots.push(await page.screenshot(path.join(options.shots, "01-library-grid.png")));
      return `${count} mounted cards, ${libraries.libraries.length} libraries, ${total} works total`;
    });
    failed = failed || !gridOk;

    /* ---- work detail ---- */
    const detailOk = await safeCheck(recorder, "work detail hero + metadata renders", async () => {
      await page.navigate(`${options.origin}/works/${chosen.manga.id}`);
      await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
        { label: "series hero", timeoutMs: 30000 });
      const title = await page.evaluate("document.querySelector('.series-hero__title').textContent.trim()");
      const rows = await page.evaluate("document.querySelectorAll('.info-grid dt').length");
      if (!title) throw new Error("empty detail title");
      result.screenshots.push(await page.screenshot(path.join(options.shots, "02-work-detail.png")));
      return `title=${JSON.stringify(title)} metadata_rows=${rows}`;
    });
    failed = failed || !detailOk;

    /* ---- manga reader ---- */
    let mangaChecksFailed = false;
    const manga = chosen.manga;
    await page.navigate(`${options.origin}/reader/${manga.id}`);
    mangaChecksFailed = !(await safeCheck(recorder, "manga reader mounts + renders page 1", async () => {
      await page.waitFor("!!document.querySelector('.manga-reader')",
        { label: "manga reader root", timeoutMs: 30000 });
      // The worker path transfers the canvas (OffscreenCanvas); it does not set
      // canvas.dataset.rendered (only the JS fallback draw does). Render
      // evidence: page state at 0, engine reported ready, a 200 /pages/0 fetch
      // and a non-empty HUD counter.
      await page.waitFor("document.querySelector('.manga-reader')?.dataset.page === '0'",
        { label: "reader page state 0", timeoutMs: 45000 });
      await page.waitFor("['true','false'].includes(document.querySelector('.manga-reader')?.dataset.wasm ?? '')",
        { label: "engine ready", timeoutMs: 45000 });
      // Page bytes are fetched *inside the reader Web Worker*, so the page
      // target's Network domain does not observe them; DOM state + a painted
      // screenshot are the render evidence here (next check proves page turns).
      await page.waitFor("(() => { const c = document.querySelector('.manga-reader__counter')?.textContent?.trim() ?? ''; return /^\\d+ \\/ \\d+$/.test(c) && !c.startsWith('1 / 1 '); })()",
        { label: "HUD page counter", timeoutMs: 45000 });
      const info = await page.evaluate(`(() => {
        const reader = document.querySelector('.manga-reader');
        const counter = document.querySelector('.manga-reader__counter')?.textContent?.trim() ?? '';
        return { page: reader?.dataset.page, wasm: reader?.dataset.wasm,
          offscreen: reader?.dataset.offscreen, counter,
          canvasWidth: document.querySelector('.manga-reader__canvas')?.width ?? 0 };
      })()`);
      if (info.page !== "0") throw new Error(`expected page 0, got ${info.page}`);
      const parsed = /^(\d+) \/ (\d+)$/.exec(info.counter);
      if (!parsed) throw new Error(`HUD counter looks wrong: ${JSON.stringify(info.counter)}`);
      if (Number(parsed[2]) !== Number(manga.page_count)) {
        throw new Error(`counter page count ${parsed[2]} != work page_count ${manga.page_count}`);
      }
      // The worker renders asynchronously; wait until it reports resident
      // prefetched pages, then let the frame present before proving paint from
      // the screenshot pixels.
      await page.waitFor(
        "/Prefetch ([1-9]\\d*) pages/.test(document.querySelector('.manga-reader__prefetch')?.textContent ?? '')",
        { label: "worker prefetch resident pages", timeoutMs: 45000 });
      await sleep(900);
      const screenshot = path.join(options.shots, "03-manga-reader.png");
      await page.screenshot(screenshot);
      result.screenshots.push(screenshot);
      const painted = paintStats(readFileSync(screenshot));
      if (painted.uniqueColorBuckets < 12 || painted.lumaVariance < 40) {
        throw new Error(`manga stage looks blank: ${JSON.stringify(painted)}`);
      }
      return `counter=${JSON.stringify(info.counter)} wasm=${info.wasm} `
        + `offscreen=${info.offscreen} paint=${JSON.stringify(painted)}`;
    })) || mangaChecksFailed;

    mangaChecksFailed = !(await safeCheck(recorder, "manga reader next page + HUD counter", async () => {
      await page.click('[data-action="next"]');
      await page.waitFor("document.querySelector('.manga-reader')?.dataset.page === '1'",
        { label: "page 1", timeoutMs: 30000 });
      const counter = await page.evaluate("document.querySelector('.manga-reader__counter').textContent.trim()");
      return `advanced to page 2; counter=${JSON.stringify(counter)}`;
    })) || mangaChecksFailed;

    mangaChecksFailed = !(await safeCheck(recorder, "manga reader progress PUT observed", async () => {
      const request = await page.waitForRequest((row) => {
        if (row.method !== "PUT" || !row.url.includes("/api/v1/progress/")) return false;
        if (!row.postData) return false;
        try { const body = JSON.parse(row.postData); return Number(body.page_idx) === 1; }
        catch { return false; }
      }, 25000);
      await sleep(400);
      const detail = await httpJson(options.origin, `/api/v1/works/${manga.id}`, cookie);
      const progress = detail.work?.progress;
      if (!progress) throw new Error("server has no progress row after the PUT");
      if (Number(progress.page_idx) !== 1) throw new Error(`persisted page_idx=${progress.page_idx}, want 1`);
      return `PUT ${request.url.replace(options.origin, "")} status=${request.status}; persisted page_idx=1 pct=${progress.pct}`;
    })) || mangaChecksFailed;

    mangaChecksFailed = !(await safeCheck(recorder, "manga progress restores after reload", async () => {
      await cdp.send("Page.reload", { ignoreCache: false });
      await page.waitFor("window.__luthesca?.state?.ready === true",
        { label: "app ready after reload", timeoutMs: 45000 });
      await page.waitFor("document.querySelector('.manga-reader')?.dataset.page === '1'",
        { label: "restored page 1", timeoutMs: 30000 });
      const counter = await page.evaluate("document.querySelector('.manga-reader__counter').textContent.trim()");
      return `restored to page 2; counter=${JSON.stringify(counter)}`;
    })) || mangaChecksFailed;
    failed = failed || mangaChecksFailed;

    /* ---- novel reader ---- */
    let novelChecksFailed = false;
    const novel = chosen.novel;
    await page.navigate(`${options.origin}/reader/${novel.id}`);
    novelChecksFailed = !(await safeCheck(recorder, "novel reader renders sanitized chapter HTML", async () => {
      await page.waitFor("!!document.querySelector('#novel-prose')",
        { label: "novel prose", timeoutMs: 30000 });
      await page.waitFor("(document.querySelector('#novel-prose')?.textContent ?? '').trim().length > 200",
        { label: "prose text", timeoutMs: 45000 });
      const info = await page.evaluate(`(() => {
        const prose = document.querySelector('#novel-prose');
        return {
          chars: prose.textContent.trim().length,
          scripts: prose.querySelectorAll('script').length,
          chapter: document.querySelector('.novel-reader')?.dataset.chapter,
          title: document.querySelector('.novel-reader__chapter')?.textContent ?? '',
          blocks: prose.querySelectorAll('.novel-block').length,
        };
      })()`);
      if (info.scripts !== 0) throw new Error("sanitized chapter contains <script>");
      if (info.blocks === 0) throw new Error("chapter rendered no block nodes");
      if (info.chapter !== "1") throw new Error(`expected chapter 1, got ${info.chapter}`);
      result.screenshots.push(await page.screenshot(path.join(options.shots, "04-novel-reader.png")));
      return `chapter=${info.chapter} chars=${info.chars} blocks=${info.blocks} title=${JSON.stringify(info.title.trim().slice(0, 60))}`;
    })) || novelChecksFailed;

    novelChecksFailed = !(await safeCheck(recorder, "novel chapter navigation (next chapter)", async () => {
      await page.click(".novel-chapter-nav button:last-of-type");
      await page.waitFor("document.querySelector('.novel-reader')?.dataset.chapter === '2'",
        { label: "chapter 2", timeoutMs: 30000 });
      await page.waitFor("(document.querySelector('#novel-prose')?.textContent ?? '').trim().length > 100",
        { label: "chapter 2 body", timeoutMs: 30000 });
      const title = await page.evaluate("document.querySelector('.novel-reader__chapter')?.textContent?.trim() ?? ''");
      return `advanced to chapter 2 (title=${JSON.stringify(title.slice(0, 60))})`;
    })) || novelChecksFailed;

    novelChecksFailed = !(await safeCheck(recorder, "novel in-chapter '/' search finds matches", async () => {
      await page.dispatchKey("/", "Slash");
      await page.waitFor("!document.querySelector('.novel-search')?.hidden",
        { label: "search bar", timeoutMs: 15000 });
      const word = await page.evaluate(`(() => {
        const prose = document.querySelector('#novel-prose');
        const matches = (prose.textContent.match(/\\b[A-Za-z]{6,}\\b/g) ?? []);
        return matches[0] ?? "chapter";
      })()`);
      await page.evaluate(`(() => {
        const input = document.querySelector('.novel-search__input');
        input.value = ${JSON.stringify(word)};
        input.dispatchEvent(new Event('input', { bubbles: true }));
      })()`);
      await page.waitFor("document.querySelector('.novel-search__count')?.textContent?.trim() !== '0/0'",
        { label: "search hits", timeoutMs: 15000 });
      const count = await page.evaluate("document.querySelector('.novel-search__count').textContent.trim()");
      result.screenshots.push(await page.screenshot(path.join(options.shots, "05-novel-search.png")));
      await page.evaluate("document.querySelector('.novel-search__input')?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
      return `query=${JSON.stringify(word)} hits=${count}`;
    })) || novelChecksFailed;

    novelChecksFailed = !(await safeCheck(recorder, "novel progress anchor persists + restores after reload", async () => {
      const request = await page.waitForRequest((row) => {
        if (row.method !== "PUT" || !row.url.includes("/api/v1/progress/")) return false;
        if (!row.postData) return false;
        try { const body = JSON.parse(row.postData); return Number(body.chapter_idx) === 2; }
        catch { return false; }
      }, 25000);
      await sleep(400);
      const detail = await httpJson(options.origin, `/api/v1/works/${novel.id}`, cookie);
      const progress = detail.work?.progress;
      if (!progress) throw new Error("server has no progress row after the PUT");
      if (Number(progress.chapter_idx) !== 2) throw new Error(`persisted chapter_idx=${progress.chapter_idx}, want 2`);
      await cdp.send("Page.reload", { ignoreCache: false });
      await page.waitFor("window.__luthesca?.state?.ready === true",
        { label: "app ready after reload", timeoutMs: 45000 });
      await page.waitFor("document.querySelector('.novel-reader')?.dataset.chapter === '2'",
        { label: "restored chapter 2", timeoutMs: 30000 });
      return `PUT status=${request.status}; persisted chapter_idx=2 pct=${progress.pct}; restored after reload`;
    })) || novelChecksFailed;
    failed = failed || novelChecksFailed;
  } catch (error) {
    result.errors.push(error.stack ?? String(error));
    console.error(`reader run error: ${error.message}`);
    failed = true;
  } finally {
    cdp.close();
    try { chromium.child.kill("SIGKILL"); } catch { /* already gone */ }
    await Promise.race([chromium.exit, sleep(5000)]).catch(() => {});
  }
  result.finishedAt = new Date().toISOString();
  result.pass = !failed;
  writeFileSync(options.out, JSON.stringify(result, null, 1));
  const passed = recorder.checks.filter((check) => check.status === "PASS").length;
  console.log(`readers: ${passed}/${recorder.checks.length} checks PASS, `
    + `${result.screenshots.length} screenshots -> ${options.shots}`);
  if (failed && options.strict) process.exit(1);
  return 0;
}

main().then(() => process.exit(0)).catch((error) => {
  console.error(`readers: fatal: ${error.stack ?? error}`);
  process.exit(2);
});
