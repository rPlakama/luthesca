/**
 * Luthesca T4.2 — audit support library (no npm dependencies).
 *
 * Minimal DevTools-protocol client over Node's built-in global WebSocket, a
 * tiny Node static server for the zero-bundler gallery (file:// would break ES
 * module imports), a headless Chromium launcher, the page driver helpers and
 * the browser-side audit helpers. Imported by components-audit.mjs.
 */

import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..", "..");
const STATE_ROOT = path.join(REPO_ROOT, ".nix-state");
const SCREENSHOT_DIR = path.join(STATE_ROOT, "screenshots");
const PROFILE_DIR = path.join(STATE_ROOT, "chrome-profile-t42-audit");
const HOME_DIR = path.join(STATE_ROOT, "home-t42-audit");
const CHROME_BIN = process.env.CHROME_BIN ?? "";
const MIME_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

class CdpSession {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 0;
    this.pending = new Map();
    this.listeners = new Map();
    this.closed = false;
    socket.addEventListener("message", (event) => this.#dispatch(event));
    socket.addEventListener("close", () => {
      this.closed = true;
      for (const entry of this.pending.values()) entry.reject(new Error("DevTools socket closed"));
      this.pending.clear();
    });
  }

  static async connect(url, timeoutMs = 20000) {
    if (typeof WebSocket !== "function") {
      throw new Error("Node.js global WebSocket is required (Node ≥ 22)");
    }
    const socket = new WebSocket(url);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("Timed out connecting to Chromium DevTools")), timeoutMs);
      socket.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
      socket.addEventListener("error", () => { clearTimeout(timer); reject(new Error("Chromium DevTools WebSocket error")); }, { once: true });
    });
    return new CdpSession(socket);
  }

  #dispatch(event) {
    let message;
    try { message = JSON.parse(event.data); } catch { return; }
    if (message.id !== undefined) {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      this.pending.delete(message.id);
      if (message.error) pending.reject(new Error(`${pending.method}: ${message.error.message} (code ${message.error.code})`));
      else pending.resolve(message.result);
      return;
    }
    if (!message.method) return;
    for (const handler of this.listeners.get(message.method) ?? []) {
      try { handler(message.params, message.sessionId); } catch { /* listeners must not break the audit */ }
    }
  }

  on(method, handler) {
    const handlers = this.listeners.get(method) ?? [];
    handlers.push(handler);
    this.listeners.set(method, handlers);
  }

  send(method, params = {}, sessionId, timeoutMs = 30000) {
    return new Promise((resolve, reject) => {
      if (this.closed) { reject(new Error(`DevTools socket closed before ${method}`)); return; }
      const id = ++this.nextId;
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`Timed out waiting for CDP ${method}`));
      }, timeoutMs);
      this.pending.set(id, {
        method,
        resolve: (value) => { clearTimeout(timer); resolve(value); },
        reject: (error) => { clearTimeout(timer); reject(error); },
      });
      this.socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }

  waitFor(method, predicate = () => true, timeoutMs = 15000) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`Timed out waiting for CDP event ${method}`)), timeoutMs);
      this.on(method, (params) => {
        if (!predicate(params)) return;
        clearTimeout(timer);
        resolve(params);
      });
    });
  }

  close() {
    this.closed = true;
    try { this.socket.close(); } catch { /* already closing */ }
  }
}

/* ------------------------------------------------------------------------- */
/* Static server + Chromium launcher                                         */
/* ------------------------------------------------------------------------- */
function startStaticServer() {
  const server = createServer(async (request, response) => {
    try {
      const requestUrl = new URL(request.url, "http://127.0.0.1");
      let pathname = decodeURIComponent(requestUrl.pathname);
      if (pathname === "/") pathname = "/gallery.html";
      const filePath = path.resolve(WEB_ROOT, `.${pathname}`);
      if (!filePath.startsWith(`${WEB_ROOT}${path.sep}`)) {
        response.writeHead(403, { "content-type": "text/plain" });
        response.end("Forbidden");
        return;
      }
      const body = await readFile(filePath);
      response.writeHead(200, {
        "content-type": MIME_TYPES[path.extname(filePath)] ?? "application/octet-stream",
        "cache-control": "no-store",
      });
      response.end(body);
    } catch {
      response.writeHead(404, { "content-type": "text/plain" });
      response.end("Not found");
    }
  });
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      resolve({ server, origin: `http://127.0.0.1:${server.address().port}` });
    });
  });
}

function launchChrome() {
  const args = [
    "--headless=new",
    "--no-sandbox",
    "--disable-gpu",
    "--disable-dev-shm-usage",
    "--hide-scrollbars",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-crash-reporter",
    "--disable-breakpad",
    "--disable-extensions",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--metrics-recording-only",
    "--mute-audio",
    "--remote-debugging-port=0",
    `--user-data-dir=${PROFILE_DIR}`,
    "about:blank",
  ];
  const child = spawn(CHROME_BIN, args, {
    stdio: ["ignore", "ignore", "pipe"],
    env: { ...process.env, HOME: HOME_DIR },
  });
  let stderr = "";
  const wsUrl = new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`Chromium did not expose a DevTools endpoint in 120s.\n${stderr.slice(-4000)}`)),
      120000,
    );
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
      if (stderr.length > 65536) stderr = stderr.slice(-65536);
      const match = stderr.match(/DevTools listening on (ws:\/\/\S+)/);
      if (!match) return;
      clearTimeout(timer);
      resolve(match[1]);
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Chromium exited before DevTools was ready (code ${code}).\n${stderr.slice(-4000)}`));
    });
    child.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
  });
  return { child, wsUrl };
}

/* ------------------------------------------------------------------------- */
/* Page driver                                                               */
/* ------------------------------------------------------------------------- */
class PageDriver {
  constructor(cdp, sessionId) {
    this.cdp = cdp;
    this.sessionId = sessionId;
  }

  send(method, params = {}) {
    return this.cdp.send(method, params, this.sessionId);
  }

  async evaluate(expression) {
    const result = await this.cdp.send(
      "Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise: true, userGesture: true },
      this.sessionId,
    );
    if (result.exceptionDetails) {
      const description = result.exceptionDetails.exception?.description ?? result.exceptionDetails.text;
      throw new Error(`Page exception: ${description}\nExpression: ${expression.slice(0, 500)}`);
    }
    return result.result?.value;
  }

  async waitFor(expression, timeoutMs = 8000, label = expression) {
    const deadline = Date.now() + timeoutMs;
    let lastError = null;
    while (Date.now() < deadline) {
      try {
        if (await this.evaluate(expression)) return true;
      } catch (error) {
        lastError = error;
      }
      await sleep(60);
    }
    throw new Error(`Timed out waiting for page condition: ${label}${lastError ? ` (${lastError.message})` : ""}`);
  }

  async setViewport(width, height, mobile) {
    await this.send("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      deviceScaleFactor: 1,
      mobile,
      screenWidth: width,
      screenHeight: height,
    });
    await this.send("Emulation.setTouchEmulationEnabled", {
      enabled: mobile,
      maxTouchPoints: mobile ? 5 : 1,
    });
    await sleep(250);
    await this.evaluate("window.scrollTo(0, 0)");
  }

  async scrollTo(selector) {
    await this.evaluate(`(() => {
      const el = document.querySelector(${JSON.stringify(selector)});
      if (!el) throw new Error("Missing element: " + ${JSON.stringify(selector)});
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      return true;
    })()`);
    await sleep(60);
  }

  async rect(selector) {
    return this.evaluate(`__audit.rect(${JSON.stringify(selector)})`);
  }

  async click(selector) {
    await this.scrollTo(selector);
    const rect = await this.rect(selector);
    if (!rect) throw new Error(`Cannot click missing element: ${selector}`);
    await this.clickPoint(rect.cx, rect.cy);
    await sleep(100);
  }

  async clickPoint(x, y) {
    const px = Math.round(x);
    const py = Math.round(y);
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: px, y: py, button: "none", pointerType: "mouse" });
    await this.send("Input.dispatchMouseEvent", { type: "mousePressed", x: px, y: py, button: "left", buttons: 1, clickCount: 1, pointerType: "mouse" });
    await this.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: px, y: py, button: "left", buttons: 0, clickCount: 1, pointerType: "mouse" });
    await sleep(80);
  }

  async hover(selector) {
    await this.scrollTo(selector);
    const rect = await this.rect(selector);
    await this.send("Input.dispatchMouseEvent", {
      type: "mouseMoved", x: Math.round(rect.cx), y: Math.round(rect.cy), button: "none", pointerType: "mouse",
    });
    await sleep(280);
  }

  async pressKey(key) {
    const specs = {
      Escape: ["Escape", 27, undefined],
      ArrowDown: ["ArrowDown", 40, undefined],
      ArrowUp: ["ArrowUp", 38, undefined],
      Enter: ["Enter", 13, undefined],
      Tab: ["Tab", 9, undefined],
      Home: ["Home", 36, undefined],
      End: ["End", 35, undefined],
      j: ["KeyJ", 74, "j"],
      k: ["KeyK", 75, "k"],
    };
    const [code, windowsVirtualKeyCode, text] = specs[key] ?? [key, key.charCodeAt(0), undefined];
    const base = { key, code, windowsVirtualKeyCode, nativeVirtualKeyCode: windowsVirtualKeyCode };
    await this.send("Input.dispatchKeyEvent", { type: "keyDown", ...base, ...(text ? { text, unmodifiedText: text } : {}) });
    await this.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
    await sleep(90);
  }

  async screenshot(name, options = {}) {
    if (options.resetScroll !== false) await this.evaluate("window.scrollTo(0, 0)");
    await sleep(140);
    const { data } = await this.send("Page.captureScreenshot", { format: "png", fromSurface: true });
    const file = path.join(SCREENSHOT_DIR, `${name}.png`);
    await writeFile(file, Buffer.from(data, "base64"));
    console.log(`PASS  screenshot ${name} — ${file}`);
    return file;
  }
}

/* ------------------------------------------------------------------------- */
/* Injected page-side helpers                                                */
/* ------------------------------------------------------------------------- */
function installAuditHelpers() {
  const walkRules = (callback) => {
    const visit = (rules) => {
      for (const rule of rules) {
        callback(rule);
        if (rule.cssRules) visit(rule.cssRules);
      }
    };
    for (const sheet of document.styleSheets) {
      try { visit(sheet.cssRules); } catch { /* cross-origin sheet (none here) */ }
    }
  };
  const resolve = (token) => {
    const probe = document.createElement("span");
    probe.style.color = `var(${token})`;
    probe.style.display = "none";
    document.body.append(probe);
    const value = getComputedStyle(probe).color;
    probe.remove();
    return value;
  };
  window.__audit = {
    rect(selector) {
      const element = document.querySelector(selector);
      if (!element) return null;
      const rect = element.getBoundingClientRect();
      return {
        left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom,
        width: rect.width, height: rect.height,
        cx: rect.left + rect.width / 2, cy: rect.top + rect.height / 2,
      };
    },
    style(selector, property) {
      const element = document.querySelector(selector);
      return element ? getComputedStyle(element).getPropertyValue(property) : null;
    },
    resolve,
    tokenCount(prefix) {
      const seen = new Set();
      walkRules((rule) => {
        if (!rule.style) return;
        for (let index = 0; index < rule.style.length; index += 1) {
          const name = rule.style.item(index);
          if (name && name.startsWith(prefix)) seen.add(name);
        }
      });
      return [...seen];
    },
    hasSelector(needle) {
      let found = false;
      walkRules((rule) => {
        if (rule.selectorText && rule.selectorText.includes(needle)) found = true;
      });
      return found;
    },
    mediaConditions() {
      const conditions = new Set();
      walkRules((rule) => { if (rule.conditionText) conditions.add(rule.conditionText); });
      return [...conditions];
    },
    cssRuleCount() {
      let count = 0;
      walkRules(() => { count += 1; });
      return count;
    },
    coarseTouchRules() {
      const found = [];
      walkRules((rule) => {
        if (!rule.media || !/pointer:\s*coarse/.test(rule.conditionText ?? "")) return;
        let text = "";
        for (const inner of rule.cssRules) text += inner.cssText;
        found.push(text);
      });
      return found.join("\n");
    },
    overflow() {
      const viewportWidth = document.documentElement.clientWidth;
      const viewportHeight = document.documentElement.clientHeight;
      const overflowing = [];
      for (const element of document.querySelectorAll("body *")) {
        const style = getComputedStyle(element);
        if (style.display === "none" || style.visibility === "hidden") continue;
        if (element.closest("[popover]:not(:popover-open)")) continue;
        let clippedByAncestor = false;
        for (let node = element.parentElement; node && node !== document.body; node = node.parentElement) {
          const nodeStyle = getComputedStyle(node);
          if (["hidden", "clip", "auto", "scroll"].includes(nodeStyle.overflowX) || ["hidden", "clip", "auto", "scroll"].includes(nodeStyle.overflowY)) {
            clippedByAncestor = true;
            break;
          }
        }
        if (clippedByAncestor) continue;
        const rect = element.getBoundingClientRect();
        if (rect.width <= 0 && rect.height <= 0) continue;
        if (rect.right > viewportWidth + 1 || rect.left < -1) {
          overflowing.push({
            tag: element.tagName.toLowerCase(),
            id: element.id,
            cls: String(element.className ?? "").slice(0, 60),
            left: Math.round(rect.left),
            right: Math.round(rect.right),
          });
        }
      }
      return {
        viewportWidth,
        viewportHeight,
        scrollWidth: document.documentElement.scrollWidth,
        bodyScrollWidth: document.body.scrollWidth,
        overflowing: overflowing.slice(0, 10),
      };
    },
    activeText() {
      return (document.activeElement?.textContent ?? "").trim().replace(/\s+/g, " ");
    },
    activeItem() {
      const element = document.activeElement;
      if (!element) return null;
      return {
        tag: element.tagName,
        id: element.id || null,
        role: element.getAttribute("role"),
        text: (element.textContent ?? "").trim().replace(/\s+/g, " "),
      };
    },
    activeId() {
      return document.activeElement?.id || null;
    },
  };
  return true;
}
const HELPERS_EXPRESSION = `(${installAuditHelpers.toString()})()`;

export {
  sleep,
  CdpSession,
  startStaticServer,
  launchChrome,
  PageDriver,
  HELPERS_EXPRESSION,
  SCREENSHOT_DIR,
  STATE_ROOT,
  WEB_ROOT,
  PROFILE_DIR,
  HOME_DIR,
  CHROME_BIN,
};
