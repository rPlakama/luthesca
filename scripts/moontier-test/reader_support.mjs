/**
 * Luthesca moontier reader harness support (no npm dependencies).
 *
 * HTTP/JSON helpers, the headless-Chromium launcher, a minimal DevTools
 * protocol client + page driver, and the screenshot pixel analysis used to
 * prove the manga canvas actually painted (the page is drawn by a Web Worker
 * into a transferred OffscreenCanvas, so DOM state alone is not paint proof).
 *
 * Extracted from readers.mjs to keep both files inside the <800 LOC ceiling.
 */

import http from "node:http";
import { spawn } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";
import { inflateSync } from "node:zlib";

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/* ---------------------------- raw HTTP JSON ----------------------------- */
export function httpJson(origin, pathname, cookie, timeoutMs = 30000) {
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
export function httpMutation(origin, method, pathname, cookie, csrf, body) {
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

export function paintStats(buffer) {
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

export async function launchChromium(options, profileDir) {
  const port = await freePort();
  const args = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage",
    "--hide-scrollbars", "--no-first-run", "--no-default-browser-check",
    "--disable-crash-reporter", "--disable-breakpad", "--disable-extensions",
    // Back/forward-cache keeps prior SPA documents (and their EventSource
    // connections) alive across navigations; the regular baseline runs disable
    // it for determinism. Wave-2 SSE verification sets `bfcache: true` on the
    // launch options to exercise the app's pagehide/pageshow lifecycle instead.
    ...(options.bfcache === true ? [] : ["--disable-features=BackForwardCache"]),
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
    // Own process group so the harness can kill the whole browser tree; a bare
    // child.kill() leaves renderer/network processes (and their SSE sockets)
    // orphaned between runs.
    detached: true,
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
export class Cdp {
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
export class Page {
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
    const target = new URL(url);
    const before = await this.evaluate("performance.timeOrigin").catch(() => null);
    const result = await this.cdp.send("Page.navigate", { url });
    if (result.errorText) throw new Error(`Page.navigate(${url}): ${result.errorText}`);
    // Wait for the *new* document: a bare app-ready check can match the old
    // document before the navigation commits, leaving the caller reading a
    // half-swapped DOM (seen as a transient "view failed" under fast nav).
    const originChanged = before === null ? "true" : `performance.timeOrigin !== ${JSON.stringify(before)}`;
    await this.waitFor(
      `document.readyState === 'complete' && location.pathname === ${JSON.stringify(target.pathname)} && (${originChanged}) && window.__luthesca && window.__luthesca.state && window.__luthesca.state.ready === true`,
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

