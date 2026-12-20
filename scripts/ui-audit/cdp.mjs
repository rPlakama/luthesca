#!/usr/bin/env node
// Luthesca UI deep-dive — DevTools Protocol driver for the niri screenshot
// harness (U0).
//
// The harness deliberately drives a *real* Chromium window spawned through
// `niri msg action spawn` (see capture.sh) and captures it with
// `niri msg action screenshot-window`. This small Node script is the in-page
// brain: it connects to the window's --remote-debugging-port over the built-in
// WebSocket, executes a declarative capture recipe (theme, navigate, login,
// open search/menu/dialog, wait for DOM markers), verifies the rendered route
// and document title, and prints a JSON result for the bash driver.
//
// No npm dependencies: Node >= 22 global fetch + WebSocket, exactly like the
// repo's T6.2 visual-audit harness.
//
// Usage:
//   node cdp.mjs ping --port 9300
//   node cdp.mjs run --port 9300 --matrix matrix.json --capture desktop-light-home \
//        [--result result.json] [--verbose]
//
// Exit codes: 0 ok, 1 recipe/verification failure, 2 transport/usage error.

import { readFileSync, writeFileSync } from "node:fs";

const DEFAULT_NAV_TIMEOUT_MS = 30000;
const DEFAULT_WAIT_TIMEOUT_MS = 15000;
/** M3 resting surface tokens (client/web/css/tokens.css) used to assert the theme. */
const RESTING_BACKGROUND = {
  light: "rgb(250, 248, 245)",
  dark: "rgb(20, 18, 24)",
};

function fail(message, code = 2) {
  const error = new Error(message);
  error.exitCode = code;
  throw error;
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function parseArgs(argv) {
  const mode = argv[0];
  const options = { mode, verbose: false };
  for (let index = 1; index < argv.length; index += 1) {
    const arg = argv[index];
    if (!arg.startsWith("--")) continue;
    const key = arg.slice(2);
    if (key === "verbose") {
      options.verbose = true;
      continue;
    }
    const value = argv[index + 1];
    if (value === undefined) fail(`missing value for --${key}`);
    options[key] = value;
    index += 1;
  }
  return options;
}

async function discoverPage(port, retries = 40) {
  const url = `http://127.0.0.1:${port}/json/list`;
  for (let attempt = 0; attempt < retries; attempt += 1) {
    try {
      const response = await fetch(url, { signal: AbortSignal.timeout(2000) });
      const targets = await response.json();
      const pages = targets.filter((target) => target.type === "page" && target.webSocketDebuggerUrl);
      if (pages.length > 0) return pages[0];
    } catch {
      /* Chromium is still starting. */
    }
    await sleep(250);
  }
  return null;
}

class CdpClient {
  constructor(webSocketUrl) {
    this.webSocketUrl = webSocketUrl;
    this.ws = null;
    this.nextId = 0;
    this.pending = new Map();
    this.closed = false;
  }

  async connect(timeoutMs = 15000) {
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("CDP WebSocket connect timed out")), timeoutMs);
      this.ws = new WebSocket(this.webSocketUrl);
      this.ws.addEventListener("open", () => {
        clearTimeout(timer);
        resolve();
      });
      this.ws.addEventListener("error", (event) => {
        clearTimeout(timer);
        reject(new Error(`CDP WebSocket error: ${event?.message ?? "unknown"}`));
      });
      this.ws.addEventListener("message", (event) => this.#onMessage(event));
      this.ws.addEventListener("close", () => {
        this.closed = true;
        for (const [, entry] of this.pending) entry.reject(new Error("CDP socket closed"));
        this.pending.clear();
      });
    });
  }

  #onMessage(event) {
    let message;
    try {
      message = JSON.parse(typeof event.data === "string" ? event.data : event.data.toString());
    } catch {
      return;
    }
    if (!message.id) return;
    const entry = this.pending.get(message.id);
    if (!entry) return;
    this.pending.delete(message.id);
    if (message.error) entry.reject(new Error(`${entry.method}: ${message.error.message}`));
    else entry.resolve(message.result ?? {});
  }

  send(method, params = {}, timeoutMs = 20000) {
    if (this.closed) return Promise.reject(new Error(`CDP socket closed (${method})`));
    const id = ++this.nextId;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`CDP command timed out: ${method}`));
      }, timeoutMs);
      this.pending.set(id, {
        method,
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    try {
      this.ws?.close();
    } catch {
      /* ignore */
    }
  }
}

class Driver {
  constructor(client, options) {
    this.client = client;
    this.options = options;
    this.executed = [];
  }

  async evaluate(expression, { awaitPromise = false, label = "eval" } = {}) {
    const result = await this.client.send("Runtime.evaluate", {
      expression,
      awaitPromise,
      returnByValue: true,
      userGesture: true,
    });
    if (result.exceptionDetails) {
      const detail = result.exceptionDetails.exception?.description ?? result.exceptionDetails.text;
      throw new Error(`${label} threw: ${detail}`);
    }
    return result.result?.value;
  }

  async waitFor(expression, { timeoutMs = DEFAULT_WAIT_TIMEOUT_MS, label = "condition", pollMs = 120 } = {}) {
    const deadline = Date.now() + timeoutMs;
    let lastError = null;
    while (Date.now() < deadline) {
      try {
        const value = await this.evaluate(expression, { label });
        if (value) return value;
      } catch (error) {
        lastError = error;
      }
      await sleep(pollMs);
    }
    throw new Error(`waitFor(${label}) timed out after ${timeoutMs}ms${lastError ? `: ${lastError.message}` : ""}`);
  }

  async currentLocation() {
    return this.evaluate(
      "({ href: location.href, pathname: location.pathname, title: document.title, ready: document.readyState })",
      { label: "location" },
    );
  }

  async waitAppReady(timeoutMs = DEFAULT_NAV_TIMEOUT_MS, label = "app-ready") {
    await this.waitFor(
      "(() => { try { return !!(window.__luthesca && window.__luthesca.state && window.__luthesca.state.ready === true && document.readyState === 'complete'); } catch (error) { return false; } })()",
      { timeoutMs, label },
    );
  }

  async navigate(url, { timeoutMs = DEFAULT_NAV_TIMEOUT_MS } = {}) {
    const current = await this.currentLocation().catch(() => null);
    const same = current && (() => {
      try {
        const target = new URL(url);
        return target.origin + target.pathname === current.origin + current.pathname && target.search === current.search;
      } catch {
        return false;
      }
    })();
    if (same) {
      await this.client.send("Page.reload", { ignoreCache: false });
    } else {
      const result = await this.client.send("Page.navigate", { url });
      if (result.errorText) throw new Error(`navigate(${url}) failed: ${result.errorText}`);
    }
    await this.waitAppReady(timeoutMs, `app-ready ${url}`);
  }

  async runStep(step) {
    const op = step.op;
    switch (op) {
      case "theme": {
        const value = String(step.value ?? "auto");
        const script =
          value === "auto"
            ? "localStorage.removeItem('luthesca.theme')"
            : `localStorage.setItem('luthesca.theme', ${JSON.stringify(value)})`;
        await this.evaluate(script, { label: "set-theme" });
        return `theme:${value}`;
      }
      case "applyTheme": {
        // Account prefs (server-side `prefs.theme`) are re-applied by the app
        // right after session restore, overriding the boot-time localStorage
        // hint. Apply the capture theme through the app's own supported API
        // *after* navigation so the rendered palette is deterministic.
        const value = String(step.value ?? "light");
        await this.evaluate(
          `(() => {
            const shell = window.__luthesca && window.__luthesca.shell;
            if (!shell || typeof shell.applyTheme !== "function") throw new Error("shell.applyTheme missing");
            return shell.applyTheme(${JSON.stringify(value)}, { notify: false });
          })()`,
          { label: `apply-theme:${value}` },
        );
        // Only the data-theme attribute is asserted here: work/series detail
        // views deliberately repaint the surface with the cover-adaptive
        // palette, so the body background is recorded and asserted later
        // (RESTING_BACKGROUND) only for resting-palette captures.
        await this.waitFor(
          `document.documentElement.dataset.theme === ${JSON.stringify(value)}`,
          { label: `theme-attribute ${value}`, timeoutMs: 12000 },
        );
        return `applyTheme:${value}`;
      }
      case "rerender": {
        await this.evaluate("window.__luthesca.rerender()", { awaitPromise: true, label: "rerender" });
        await sleep(250);
        return "rerender";
      }
      case "navigate": {
        const base = this.options.baseUrl ?? this.matrix.base_url;
        const url = new URL(step.path, base).toString();
        await this.navigate(url);
        return `navigate:${step.path}`;
      }
      case "reload": {
        await this.client.send("Page.reload", { ignoreCache: false });
        await this.waitAppReady();
        return "reload";
      }
      case "login": {
        return await this.submitLogin(step);
      }
      case "ensureAuth": {
        const already = await this.evaluate(
          "(() => { try { return !!(window.__luthesca && window.__luthesca.state && window.__luthesca.state.account); } catch (error) { return false; } })()",
          { label: "auth-check" },
        );
        if (already) return "ensureAuth:already-signed-in";
        // Authenticate with a same-origin fetch instead of submitting the
        // visible form: Chromium's password manager only offers its "Save
        // password?" bubble for password-field form submissions, and that
        // bubble would contaminate every screenshot. The /login screen is
        // captured *before* this runs.
        const status = await this.evaluate(
          `(async () => {
            try {
              const response = await fetch("/api/v1/auth/login", {
                method: "POST",
                credentials: "same-origin",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify({ username: ${JSON.stringify(step.username)}, password: ${JSON.stringify(step.password)} }),
              });
              return response.status;
            } catch (error) {
              return "error:" + (error && error.message ? error.message : String(error));
            }
          })()`,
          { awaitPromise: true, label: "fetch-login" },
        );
        if (status !== 200) throw new Error(`fetch login failed: ${status}`);
        await this.client.send("Page.reload", { ignoreCache: false });
        await this.waitAppReady();
        await this.waitFor(
          "(() => { try { const l = window.__luthesca; return !!(l && l.state && l.state.account && l.state.account.username && l.state.ready === true); } catch (error) { return false; } })()",
          { label: "authenticated", timeoutMs: DEFAULT_NAV_TIMEOUT_MS },
        );
        await this.waitFor("!document.getElementById('boot-splash')", { label: "boot-splash-dismissed", timeoutMs: 8000 }).catch(() => {});
        return "ensureAuth:fetch-login";
      }
      case "openSearch": {
        const query = JSON.stringify(String(step.query ?? ""));
        await this.evaluate(`window.__luthesca.openSearch(${query})`, { label: "open-search" });
        await this.waitFor("(document.getElementById('search-dialog') || {}).open === true", {
          label: "search-dialog-open",
        });
        await this.waitFor(
          "(() => { const dialog = document.getElementById('search-dialog'); if (!dialog || !dialog.open) return false; const results = document.querySelectorAll('#search-results .search-result, #search-results li').length; const status = (document.getElementById('search-status')?.textContent || '').trim(); return results > 0 || status.length > 0; })()",
          { label: "search-results", timeoutMs: 20000 },
        );
        return "openSearch";
      }
      case "openAccountMenu": {
        await this.evaluate(
          "(() => { const button = document.getElementById('account-button'); if (!button) throw new Error('missing account button'); button.click(); return true; })()",
          { label: "account-menu-click" },
        );
        await this.waitFor(
          "(() => { const menu = document.getElementById('menu-account'); try { return !!menu && menu.matches(':popover-open'); } catch (error) { return !!menu && menu.getAttribute('popover') !== null && getComputedStyle(menu).display !== 'none'; } })()",
          { label: "account-menu-open" },
        );
        return "openAccountMenu";
      }
      case "openAccountDialog": {
        await this.evaluate(
          "(() => { const shell = window.__luthesca?.shell; if (!shell || typeof shell.openAccountSwitcher !== 'function') throw new Error('shell.openAccountSwitcher missing'); shell.openAccountSwitcher(); return true; })()",
          { label: "open-account-dialog" },
        );
        await this.waitFor("(() => { const dialog = document.getElementById('account-switch-dialog'); return !!dialog && dialog.open; })()", {
          label: "account-dialog-open",
        });
        return "openAccountDialog";
      }
      case "closeDialog": {
        await this.evaluate(
          "(() => { const dialog = document.querySelector('dialog[open]'); if (dialog) dialog.close(); return true; })()",
          { label: "close-dialog" },
        );
        return "closeDialog";
      }
      case "click": {
        await this.evaluate(
          `(() => { const element = document.querySelector(${JSON.stringify(step.selector)}); if (!element) throw new Error('missing ' + ${JSON.stringify(step.selector)}); element.click(); return true; })()`,
          { label: `click:${step.selector}` },
        );
        return `click:${step.selector}`;
      }
      case "wait": {
        await this.waitFor(String(step.expr), {
          timeoutMs: Number(step.timeoutMs) || DEFAULT_WAIT_TIMEOUT_MS,
          label: String(step.label ?? "custom-wait"),
        });
        return `wait:${step.label ?? "custom"}`;
      }
      case "sleep": {
        await sleep(Number(step.ms) || 250);
        return `sleep:${step.ms ?? 250}`;
      }
      case "eval": {
        await this.evaluate(String(step.expr), { awaitPromise: Boolean(step.awaitPromise), label: "eval" });
        return "eval";
      }
      default:
        throw new Error(`unknown step op: ${op}`);
    }
  }

  async submitLogin(step) {
    await this.waitFor("!!document.querySelector('#login-username')", {
      label: "login form",
      timeoutMs: DEFAULT_NAV_TIMEOUT_MS,
    });
    await this.evaluate(
      `(() => {
        const set = (selector, value) => {
          const input = document.querySelector(selector);
          if (!input) throw new Error('missing ' + selector);
          input.value = value;
          input.dispatchEvent(new Event('input', { bubbles: true }));
          input.dispatchEvent(new Event('change', { bubbles: true }));
        };
        set('#login-username', ${JSON.stringify(step.username)});
        set('#login-password', ${JSON.stringify(step.password)});
        const submit = document.querySelector('.auth-form button[type="submit"]');
        if (!submit) throw new Error('missing submit button');
        submit.click();
        return true;
      })()`,
      { label: "login-submit" },
    );
    await this.waitFor(
      "(() => { try { const l = window.__luthesca; return !!(l && l.state && l.state.account && l.state.account.username && l.state.ready === true); } catch (error) { return false; } })()",
      { label: "authenticated", timeoutMs: DEFAULT_NAV_TIMEOUT_MS },
    );
    await this.waitFor("!document.getElementById('boot-splash')", { label: "boot-splash-dismissed", timeoutMs: 8000 }).catch(() => {});
    await sleep(350);
    return "login";
  }

  async runCapture(capture) {
    const steps = Array.isArray(capture.steps) ? capture.steps : [];
    for (const step of steps) {
      this.executed.push(await this.runStep(step));
    }
    // Verify the rendered route + document title after the recipe.
    const expectPath = capture.expect_path ?? null;
    const expectTitle = capture.expect_title ?? null;
    if (expectPath) {
      await this.waitFor(
        `location.pathname === ${JSON.stringify(expectPath)}`,
        { label: `route ${expectPath}`, timeoutMs: DEFAULT_NAV_TIMEOUT_MS },
      );
    }
    if (expectTitle) {
      await this.waitFor(
        `document.title.startsWith(${JSON.stringify(expectTitle)})`,
        { label: `title ${expectTitle}`, timeoutMs: DEFAULT_NAV_TIMEOUT_MS },
      );
    }
    for (const wait of capture.waits ?? []) {
      await this.waitFor(String(wait.expr), {
        timeoutMs: Number(wait.timeoutMs) || DEFAULT_WAIT_TIMEOUT_MS,
        label: String(wait.label ?? "capture-wait"),
      });
    }
    if (capture.wait_images !== false) {
      // Covers are <img loading="lazy">: force eager loading, wait for every
      // visible image to decode, then let the compositor paint two frames so
      // the screenshot never shows only the CSS placeholder.
      await this.evaluate(
        "(() => { for (const image of document.images) { try { image.loading = 'eager'; } catch (error) { /* ignore */ } } return true; })()",
        { label: "images-eager" },
      );
      await this.waitFor(
        `(() => {
          const images = Array.from(document.images).filter((image) => image.getClientRects().length > 0);
          if (images.length === 0) return true;
          return images.every((image) => image.complete && image.naturalWidth > 0);
        })()`,
        { label: "visible-images", timeoutMs: 10000 },
      ).catch(() => {});
      await this.waitFor(
        `Array.from(document.images).filter((image) => image.getClientRects().length > 0 && !image.complete).length === 0
          ? true
          : new Promise((resolve) => setTimeout(() => resolve(true), 250))`,
        { label: "images-settled", timeoutMs: 6000 },
      ).catch(() => {});
      await this.evaluate(
        "new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))",
        { awaitPromise: true, label: "paint-frames" },
      );
    }
    // Optional extra settle window (fonts / palette crossfade / images).
    const settleMs = Number(this.options.settleMs ?? capture.settle_ms ?? 0);
    if (settleMs > 0) await sleep(settleMs);

    const final = await this.evaluate(
      `(() => {
        const root = document.documentElement;
        const style = root.style;
        const paletteRoles = ['--md-sys-color-primary', '--md-sys-color-surface', '--md-sys-color-on-surface'];
        const inlinePalette = paletteRoles.some((role) => (style.getPropertyValue(role) || '').trim().length > 0);
        const main = document.querySelector('main, [role="main"], #main');
        const bodyText = (document.body?.innerText || '').replace(/\\s+/g, ' ').trim();
        const bodyBackground = getComputedStyle(document.body).backgroundColor;
        return {
          href: location.href,
          pathname: location.pathname,
          title: document.title,
          readyState: document.readyState,
          themeAttr: root.dataset.theme ?? null,
          bodyBackground,
          authAttr: root.dataset.auth ?? null,
          readerPipeline: root.dataset.readerPipeline ?? null,
          paletteMotion: root.classList.contains('palette-motion'),
          inlinePalette,
          signedIn: !!window.__luthesca?.state?.account,
          innerWidth: window.innerWidth,
          innerHeight: window.innerHeight,
          devicePixelRatio: window.devicePixelRatio,
          mainChars: (main?.innerText ?? bodyText).length,
          bodyChars: bodyText.length,
          bodyExcerpt: bodyText.slice(0, 180),
          dialogs: Array.from(document.querySelectorAll('dialog[open]')).map((d) => d.id || d.className),
          menus: Array.from(document.querySelectorAll('.rounded-menu')).filter((m) => { try { return m.matches(':popover-open'); } catch { return false; } }).map((m) => m.id),
          workCards: document.querySelectorAll('.work-card').length,
          errorVisible: !!document.querySelector('.error-state, [data-state="error"]'),
          overlays: Array.from(document.querySelectorAll('dialog[open]')).map((d) => d.id || String(d.className)).concat(
            Array.from(document.querySelectorAll('.rounded-menu')).filter((m) => { try { return m.matches(':popover-open'); } catch { return false; } }).map((m) => m.id)
          ),
        };
      })()`,
      { label: "final-check" },
    );
    const mismatches = [];
    const expectedTheme = capture.expect_theme || null;
    const expectedBackground = expectedTheme ? RESTING_BACKGROUND[expectedTheme] ?? null : null;
    const assertBackground =
      Boolean(expectedTheme) && capture.assert_background !== false && capture.palette !== "cover-adaptive";
    const backgroundOk = !assertBackground || final.bodyBackground === expectedBackground;
    let adaptiveOk = null;
    if (expectPath && final.pathname !== expectPath) mismatches.push(`path ${final.pathname} != ${expectPath}`);
    if (expectTitle && !final.title.startsWith(expectTitle)) mismatches.push(`title ${final.title} !startswith ${expectTitle}`);
    if (expectedTheme && final.themeAttr !== expectedTheme) {
      mismatches.push(`theme ${final.themeAttr} != ${expectedTheme}`);
    }
    if (!backgroundOk) {
      mismatches.push(`body background ${final.bodyBackground} != ${expectedBackground} (${expectedTheme})`);
    }
    if (final.readyState !== "complete") mismatches.push(`readyState ${final.readyState}`);
    if (final.bodyChars < 40) mismatches.push(`body too short (${final.bodyChars} chars)`);
    if (final.errorVisible) mismatches.push("error state visible");
    if (capture.palette === "cover-adaptive") {
      // Cover-adaptive theming must actually repaint the surface away from the
      // resting palette (inline role overrides + PaletteMotion class).
      adaptiveOk = Boolean(final.paletteMotion && final.inlinePalette);
      if (!adaptiveOk) mismatches.push("cover-adaptive palette not applied");
      if (expectedBackground && final.bodyBackground === expectedBackground) {
        mismatches.push("cover-adaptive palette did not change the surface colour");
      }
    }
    if (!capture.overlay) {
      const open = Array.isArray(final.overlays) ? final.overlays.filter(Boolean) : [];
      const allowed = capture.allowed_overlays ?? [];
      const unexpected = open.filter((name) => !allowed.includes(name));
      if (unexpected.length > 0) mismatches.push(`unexpected overlays open: ${unexpected.join(",")}`);
    }
    final.expectedBackground = expectedBackground;
    final.backgroundOk = backgroundOk;
    final.adaptiveOk = adaptiveOk;
    return { ok: mismatches.length === 0, mismatches, final };
  }
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (!options.mode || !["ping", "run"].includes(options.mode)) {
    fail("usage: cdp.mjs <ping|run> --port <port> [--matrix file --capture name --result file]");
  }
  const port = Number(options.port);
  if (!Number.isFinite(port) || port <= 0) fail("--port is required");

  if (options.mode === "ping") {
    const page = await discoverPage(port, 80);
    if (!page) fail(`no CDP page target on 127.0.0.1:${port}`, 2);
    const client = new CdpClient(page.webSocketDebuggerUrl);
    await client.connect();
    const probe = new Driver(client, options);
    const info = await probe.evaluate(
      "({ href: location.href, title: document.title, innerWidth, innerHeight, devicePixelRatio, readyState: document.readyState, booted: !!window.__luthesca })",
      { label: "ping" },
    );
    client.close();
    process.stdout.write(JSON.stringify({ ok: true, mode: "ping", target: page.url, info }) + "\n");
    return;
  }

  if (!options.matrix) fail("--matrix is required for run");
  if (!options.capture) fail("--capture is required for run");
  const matrix = JSON.parse(readFileSync(options.matrix, "utf8"));
  options.baseUrl = options.baseUrl ?? matrix.base_url;
  const capture = matrix.captures?.[options.capture];
  if (!capture) fail(`capture not found in matrix: ${options.capture}`);

  const page = await discoverPage(port, 40);
  if (!page) fail(`no CDP page target on 127.0.0.1:${port}`);
  const client = new CdpClient(page.webSocketDebuggerUrl);
  await client.connect();
  const driver = new Driver(client, options);
  driver.matrix = matrix;

  let result;
  try {
    await client.send("Page.enable");
    await client.send("Runtime.enable");
    const outcome = await driver.runCapture(capture);
    result = {
      ok: outcome.ok,
      mode: "run",
      capture: options.capture,
      executed: driver.executed,
      mismatches: outcome.mismatches,
      final: outcome.final,
    };
  } catch (error) {
    let snapshot = null;
    try {
      snapshot = await driver.evaluate(
        "JSON.stringify({ href: location.href, title: document.title, signedIn: !!(window.__luthesca && window.__luthesca.state && window.__luthesca.state.account), ready: !!(window.__luthesca && window.__luthesca.state && window.__luthesca.state.ready) })",
        { label: "failure-snapshot" },
      );
    } catch {
      /* page may be mid-navigation */
    }
    result = {
      ok: false,
      mode: "run",
      capture: options.capture,
      executed: driver.executed,
      error: error.message,
      snapshot: snapshot ? JSON.parse(snapshot) : null,
    };
  } finally {
    client.close();
  }
  const payload = JSON.stringify(result, null, 2);
  if (options.result) writeFileSync(options.result, payload + "\n", "utf8");
  process.stdout.write(payload + "\n");
  if (!result.ok) process.exitCode = 1;
}

main().catch((error) => {
  process.stderr.write(`cdp.mjs: ${error.message}\n`);
  process.exit(error.exitCode ?? 1);
});
