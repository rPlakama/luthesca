// Luthesca — Chromium/CDP and static-server plumbing for scripts/visual-audit.mjs.
//
// Node.js built-ins only: the DevTools Protocol is spoken over the global
// WebSocket (Node >= 22), so the gate needs neither npm nor playwright. The
// static server exists so the audit can render a built `web/` tree before the
// server task embeds it; the real gate points `--base-url` at the running app.

import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { access, mkdir, mkdtemp, readFile, rm, stat } from 'node:fs/promises';
import { constants as fsConstants, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { SkipError, sleep, withTimeout } from './audit-common.mjs';

// --- static server ---------------------------------------------------------
const MIME_TYPES = new Map([
  ['.html', 'text/html; charset=utf-8'],
  ['.js', 'text/javascript; charset=utf-8'],
  ['.mjs', 'text/javascript; charset=utf-8'],
  ['.css', 'text/css; charset=utf-8'],
  ['.json', 'application/json; charset=utf-8'],
  ['.map', 'application/json; charset=utf-8'],
  ['.wasm', 'application/wasm'],
  ['.svg', 'image/svg+xml'],
  ['.png', 'image/png'],
  ['.jpg', 'image/jpeg'],
  ['.jpeg', 'image/jpeg'],
  ['.webp', 'image/webp'],
  ['.avif', 'image/avif'],
  ['.gif', 'image/gif'],
  ['.ico', 'image/x-icon'],
  ['.woff', 'font/woff'],
  ['.woff2', 'font/woff2'],
  ['.txt', 'text/plain; charset=utf-8'],
]);

function contentTypeFor(filePath) {
  return MIME_TYPES.get(path.extname(filePath).toLowerCase()) || 'application/octet-stream';
}

export function startStaticServer(webRoot, host) {
  const rootDir = path.resolve(webRoot);
  const indexFile = path.join(rootDir, 'index.html');
  const sendFile = async (response, filePath, status = 200) => {
    const body = await readFile(filePath);
    response.writeHead(status, {
      'content-type': contentTypeFor(filePath),
      'content-length': body.length,
      'cache-control': 'no-store',
    });
    response.end(body);
  };
  const server = createServer(async (request, response) => {
    try {
      if (request.method !== 'GET' && request.method !== 'HEAD') {
        response.writeHead(405, { allow: 'GET, HEAD' });
        response.end('method not allowed');
        return;
      }
      let pathname;
      try {
        pathname = decodeURIComponent(new URL(request.url, 'http://127.0.0.1').pathname);
      } catch {
        response.writeHead(400);
        response.end('bad request');
        return;
      }
      const relative = pathname === '/' ? '/index.html' : pathname;
      const resolved = path.resolve(rootDir, `.${relative}`);
      if (resolved !== rootDir && !resolved.startsWith(`${rootDir}${path.sep}`)) {
        response.writeHead(403);
        response.end('forbidden');
        return;
      }
      let info = null;
      try {
        info = await stat(resolved);
      } catch {
        info = null;
      }
      if (info && info.isFile()) {
        await sendFile(response, resolved);
        return;
      }
      // SPA fallback: extensionless GETs render the shell; assets keep a 404.
      if (!path.extname(relative) && existsSync(indexFile)) {
        await sendFile(response, indexFile);
        return;
      }
      response.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
      response.end(`not found: ${pathname}`);
    } catch (error) {
      response.writeHead(500, { 'content-type': 'text/plain; charset=utf-8' });
      response.end(`static server error: ${error.message}`);
    }
  });
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, host, () => {
      const address = server.address();
      resolve({
        port: address.port,
        url: `http://${host}:${address.port}`,
        close: () => new Promise((done) => server.close(() => done())),
      });
    });
  });
}

// --- CDP client ------------------------------------------------------------
class CdpConnection {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 1;
    this.pending = new Map();
    this.handlers = new Map();
    this.closed = false;
    socket.addEventListener('message', (event) => this.dispatch(event));
    socket.addEventListener('close', () => this.failAll(new Error('CDP WebSocket closed')));
    socket.addEventListener('error', () => this.failAll(new Error('CDP WebSocket error')));
  }

  failAll(error) {
    this.closed = true;
    for (const pending of this.pending.values()) pending.reject(error);
    this.pending.clear();
  }

  dispatch(event) {
    let message;
    try {
      const raw = typeof event.data === 'string' ? event.data : Buffer.from(event.data).toString('utf8');
      message = JSON.parse(raw);
    } catch {
      return;
    }
    if (message.id !== undefined) {
      const pending = this.pending.get(message.id);
      if (!pending) return;
      this.pending.delete(message.id);
      if (message.error) {
        pending.reject(new Error(`${pending.method}: ${message.error.message} (code ${message.error.code})`));
      } else {
        pending.resolve(message.result || {});
      }
      return;
    }
    if (!message.method) return;
    const handlers = this.handlers.get(`${message.sessionId || ''}\u0000${message.method}`);
    if (!handlers) return;
    for (const handler of Array.from(handlers)) {
      try {
        handler(message.params || {});
      } catch {
        // A broken listener must never take down the audit.
      }
    }
  }

  on(method, handler, sessionId) {
    const key = `${sessionId || ''}\u0000${method}`;
    let handlers = this.handlers.get(key);
    if (!handlers) {
      handlers = new Set();
      this.handlers.set(key, handlers);
    }
    handlers.add(handler);
    return () => handlers.delete(handler);
  }

  send(method, params = {}, sessionId) {
    if (this.closed) return Promise.reject(new Error(`CDP session closed before ${method}`));
    return new Promise((resolve, reject) => {
      const id = this.nextId;
      this.nextId += 1;
      const message = { id, method, params };
      if (sessionId) message.sessionId = sessionId;
      this.pending.set(id, { method, resolve, reject });
      try {
        this.socket.send(JSON.stringify(message));
      } catch (error) {
        this.pending.delete(id);
        reject(error);
      }
    });
  }

  waitOpen(timeoutMs) {
    if (this.socket.readyState === WebSocket.OPEN) return Promise.resolve();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('CDP WebSocket connect timed out')), timeoutMs);
      this.socket.addEventListener(
        'open',
        () => {
          clearTimeout(timer);
          resolve();
        },
        { once: true },
      );
      this.socket.addEventListener(
        'error',
        () => {
          clearTimeout(timer);
          reject(new Error('CDP WebSocket connect failed'));
        },
        { once: true },
      );
    });
  }

  close() {
    try {
      this.socket.close();
    } catch {
      // already gone
    }
  }
}

// --- browser launch --------------------------------------------------------
export async function findOnPath(executable) {
  for (const entry of (process.env.PATH || '').split(path.delimiter)) {
    if (!entry) continue;
    const candidate = path.join(entry, executable);
    try {
      await access(candidate, fsConstants.X_OK);
      return candidate;
    } catch {
      // keep looking
    }
  }
  return null;
}

export async function resolveChromeBin(args, config) {
  const configured = args.chromeBin || config.browser.chromeBin || process.env.CHROME_BIN || process.env.CHROME_PATH;
  if (configured) {
    try {
      await access(configured, fsConstants.X_OK);
      return configured;
    } catch {
      throw new SkipError(`configured Chromium binary is not executable: ${configured}`);
    }
  }
  for (const name of ['chromium', 'chromium-browser', 'google-chrome', 'google-chrome-stable', 'chrome']) {
    const found = await findOnPath(name);
    if (found) return found;
  }
  return null;
}

export async function launchChromium(chromeBin, config) {
  const userDataDir = await mkdtemp(path.join(tmpdir(), 'luthesca-visual-'));
  const args = [
    '--headless',
    '--no-sandbox',
    '--disable-dev-shm-usage',
    '--disable-gpu',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-sync',
    '--disable-extensions',
    '--disable-component-update',
    '--metrics-recording-only',
    '--mute-audio',
    '--hide-crash-restore-bubble',
    '--disable-crash-reporter',
    `--user-data-dir=${userDataDir}`,
    '--remote-debugging-port=0',
    '--window-size=1440,900',
    'about:blank',
  ];
  // Chromium writes crashpad/DConf state under $HOME. Sandboxed CI and the
  // nix dev shell can expose a read-only or unwritable home, which makes
  // crashpad abort before the DevTools port is written — keep every bit of
  // browser state inside the throw-away profile instead.
  const homeDir = path.join(userDataDir, 'home');
  await mkdir(homeDir, { recursive: true });
  const child = spawn(chromeBin, args, {
    stdio: ['ignore', 'ignore', 'pipe'],
    env: {
      ...process.env,
      HOME: homeDir,
      XDG_CONFIG_HOME: path.join(homeDir, '.config'),
      XDG_CACHE_HOME: path.join(homeDir, '.cache'),
    },
  });
  let stderr = '';
  child.stderr.on('data', (chunk) => {
    stderr = (stderr + chunk.toString()).slice(-20000);
  });
  const portFile = path.join(userDataDir, 'DevToolsActivePort');
  const deadline = Date.now() + config.browser.launchTimeoutMs;
  for (;;) {
    if (child.exitCode !== null) {
      await rm(userDataDir, { recursive: true, force: true }).catch(() => {});
      const tail = stderr.trim().split('\n').slice(-4).join(' | ');
      throw new SkipError(`chromium exited before CDP was ready (code ${child.exitCode}): ${tail}`);
    }
    try {
      const text = await readFile(portFile, 'utf8');
      const [portLine, wsPathLine] = text.split('\n');
      const port = Number.parseInt(portLine, 10);
      const wsPath = (wsPathLine || '').trim();
      if (Number.isInteger(port) && port > 0 && wsPath.startsWith('/devtools/')) {
        const socket = new WebSocket(`ws://127.0.0.1:${port}${wsPath}`);
        const cdp = new CdpConnection(socket);
        await cdp.waitOpen(10000);
        return { child, cdp, userDataDir };
      }
    } catch (error) {
      if (error instanceof SkipError) throw error;
      // DevToolsActivePort not written yet
    }
    if (Date.now() > deadline) {
      child.kill('SIGKILL');
      await rm(userDataDir, { recursive: true, force: true }).catch(() => {});
      throw new SkipError(`timed out waiting for Chromium DevTools port after ${config.browser.launchTimeoutMs} ms`);
    }
    await sleep(100);
  }
}

export async function closeChromium(handle, keepProfile) {
  if (!handle) return;
  try {
    await withTimeout(handle.cdp.send('Browser.close'), 3000, 'Browser.close');
  } catch {
    // fall through to SIGKILL
  }
  handle.cdp.close();
  if (handle.child.exitCode === null) {
    handle.child.kill('SIGKILL');
    await Promise.race([new Promise((resolve) => handle.child.once('exit', resolve)), sleep(2000)]);
  }
  if (!keepProfile) await rm(handle.userDataDir, { recursive: true, force: true }).catch(() => {});
}

// --- page helpers ----------------------------------------------------------
export function waitForEvent(cdp, method, sessionId, timeoutMs) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      off();
      reject(new Error(`timed out waiting for ${method} after ${timeoutMs} ms`));
    }, timeoutMs);
    const off = cdp.on(
      method,
      (params) => {
        clearTimeout(timer);
        off();
        resolve(params);
      },
      sessionId,
    );
  });
}

export async function evaluate(cdp, sessionId, expression, { awaitPromise = false, timeoutMs = 15000 } = {}) {
  const response = await withTimeout(
    cdp.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise, userGesture: false }, sessionId),
    timeoutMs,
    'Runtime.evaluate',
  );
  if (response.exceptionDetails) {
    const detail = response.exceptionDetails.exception?.description || response.exceptionDetails.text || 'unknown page error';
    throw new Error(`page JavaScript error: ${String(detail).split('\n')[0]}`);
  }
  return response.result ? response.result.value : undefined;
}

export async function navigate(cdp, sessionId, url, timing) {
  const loaded = waitForEvent(cdp, 'Page.loadEventFired', sessionId, timing.navigationTimeoutMs);
  const navigation = await cdp.send('Page.navigate', { url }, sessionId);
  if (navigation.errorText) throw new Error(`navigation failed: ${navigation.errorText}`);
  await loaded;
  // A client-side redirect (e.g. / -> /setup) can replace the document right
  // after the first load event; wait for a stable `complete` state.
  const deadline = Date.now() + timing.navigationTimeoutMs;
  let stable = 0;
  for (;;) {
    try {
      const readyState = await evaluate(cdp, sessionId, 'document.readyState', { timeoutMs: 5000 });
      if (readyState === 'complete') {
        stable += 1;
        if (stable >= 2) break;
      } else {
        stable = 0;
      }
    } catch {
      stable = 0;
    }
    if (Date.now() > deadline) throw new Error(`timed out waiting for a stable document after ${url}`);
    await sleep(150);
  }
  try {
    await evaluate(
      cdp,
      sessionId,
      'Promise.race([document.fonts.ready.then(() => true), new Promise((resolve) => setTimeout(() => resolve(false), 3000))])',
      { awaitPromise: true, timeoutMs: 6000 },
    );
  } catch {
    // fonts.ready is best effort; the screenshot still works without it.
  }
  if (timing.settleMs > 0) await sleep(timing.settleMs);
}
