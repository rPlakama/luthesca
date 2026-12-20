#!/usr/bin/env node
/**
 * Headless Chromium E2E regression gate for novel reader illustrations:
 *   1. Paginated full-page illustration layout: no blank page before/after,
 *      no text overlapping the illustration (tested on mobile 390x844).
 *   2. TextCache persistence: safe EPUB `/resources/` <img> tags survive
 *      IndexedDB round-trip across reloads (cache-hit) and v1 -> v2 upgrade
 *      clears stale scrubbed chapters while keeping progress_queue.
 *   3. Reserved illustration slot: failed/offline image keeps its reserved
 *      page with "Image unavailable" + alt text + Retry button, and Retry
 *      loads the image cleanly once available.
 *   4. Small decorative ornament images automatically demote to inline flow.
 *
 * Usage: nix develop -c node client/web/tests/reader_novel_illustrations.test.mjs
 */

import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdir, readFile, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CdpSession, PageDriver, STATE_ROOT, sleep } from "./audit-support.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..", "..");
const WASM_ROOT = path.join(REPO_ROOT, "server", "crates", "luthesca-wasm", "pkg");
const PROFILE_DIR = path.join(STATE_ROOT, "chrome-profile-novel-illustrations");
const HOME_DIR = path.join(STATE_ROOT, "home-novel-illustrations");
const CHROME_BIN = process.env.CHROME_BIN || "chromium";
const WORK_ID = "novel-illustrations";
const MIME = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
};

const ILLUSTRATION_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="600" height="900" viewBox="0 0 600 900">
  <rect width="600" height="900" fill="#8c1d18"/>
  <circle cx="300" cy="450" r="180" fill="#f4ecd8"/>
</svg>`;

const ORNAMENT_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="160" height="24" viewBox="0 0 160 24">
  <line x1="10" y1="12" x2="150" y2="12" stroke="#cac4d0" stroke-width="2"/>
</svg>`;

function buildChapter1Html() {
  const before = Array.from({ length: 8 }, (_, i) =>
    `<p>Before paragraph ${i + 1}: Whether or not that was something that merited boasting was a matter of one's own sense of values, and Lamia narrowed her eyes.</p>`,
  ).join("");
  const insert = `<p><img src="/api/v1/works/${WORK_ID}/resources/images/ch28_insert.svg" alt="Priscilla and Lamia"></p>`;
  const ornament = `<p><img src="/api/v1/works/${WORK_ID}/resources/images/ornament.svg" alt="scene divider"></p>`;
  const after = Array.from({ length: 8 }, (_, i) =>
    `<p>After paragraph ${i + 1}: Priscilla replied calmly, and the corridor fell silent as the embers drifted away.</p>`,
  ).join("");
  return `<h2>Arc 8 Chapter 28</h2>${before}${insert}${after}${ornament}<p>Closing line after ornament.</p>`;
}

const CHAPTER_1_HTML = buildChapter1Html();
const CHAPTER_2_HTML = `<h2>Chapter 2</h2><p>Opening before flaky illustration.</p><p><img src="/api/v1/works/${WORK_ID}/resources/images/flaky.svg" alt="Flaky insert"></p><p>Closing after flaky illustration.</p>`;

const HARNESS_HTML = `<!doctype html>
<html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<title>Novel illustrations harness</title>
<link rel="stylesheet" href="/css/tokens.css" />
<link rel="stylesheet" href="/css/reader.css" />
<link rel="stylesheet" href="/css/reader_paged.css" />
<link rel="stylesheet" href="/css/views_extra.css" />
<style>html,body{margin:0;min-height:100%;background:#000;color:#e6e0e9}#root{min-height:100dvh}</style>
</head><body><div id="root"></div>
<script type="module">
import { TextCache, TEXT_CACHE_DB_NAME, TEXT_CACHE_DB_VERSION } from "/js/text_cache.js";
import { mountNovelReader } from "/js/reader_novel.js";
window.__harness = {
  TextCache, TEXT_CACHE_DB_NAME, TEXT_CACHE_DB_VERSION,
  handle: null,
  async mount({ chapterIdx = 1, mode = "paginated", dbName = TEXT_CACHE_DB_NAME } = {}) {
    if (this.handle) { try { this.handle.destroy(); } catch {} this.handle = null; }
    const cache = new TextCache({ dbName, autoPrefetch: 0, autoReplay: false });
    this.handle = await mountNovelReader({
      root: document.getElementById("root"),
      apiBase: "/api/v1",
      workId: "${WORK_ID}",
      accountId: "acct-img",
      chapterIdx,
      mode,
      cache,
      wasmUrl: "/wasm/luthesca_wasm.js",
    });
    return this.handle.state;
  },
};
</script></body></html>`;

let failFlakyImage = true;
const resourceHits = [];

function startServer() {
  const server = createServer((req, res) => {
    const url = new URL(req.url, "http://127.0.0.1");
    const pathname = decodeURIComponent(url.pathname);
    if (pathname === "/harness.html") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" });
      return res.end(HARNESS_HTML);
    }
    if (pathname === `/api/v1/works/${WORK_ID}`) {
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({
        work: {
          id: WORK_ID, title: "Illustration Regression Novel", format: "epub",
          render_pipeline: "text", fs_mtime_ns: 1001,
          chapters: [
            { chapter_idx: 1, title: "Arc 8 Chapter 28", readable: true, word_count: 400 },
            { chapter_idx: 2, title: "Chapter 2", readable: true, word_count: 100 },
          ],
        },
      }));
    }
    if (pathname === `/api/v1/works/${WORK_ID}/chapters/1`) {
      res.writeHead(200, { "content-type": "application/json", etag: '"ch1-v1"' });
      return res.end(JSON.stringify({ chapter: { chapter_idx: 1, title: "Arc 8 Chapter 28", html: CHAPTER_1_HTML } }));
    }
    if (pathname === `/api/v1/works/${WORK_ID}/chapters/2`) {
      res.writeHead(200, { "content-type": "application/json", etag: '"ch2-v1"' });
      return res.end(JSON.stringify({ chapter: { chapter_idx: 2, title: "Chapter 2", html: CHAPTER_2_HTML } }));
    }
    if (pathname === `/api/v1/works/${WORK_ID}/resources/images/ch28_insert.svg`) {
      resourceHits.push(pathname);
      res.writeHead(200, { "content-type": "image/svg+xml", "cache-control": "no-store" });
      return res.end(ILLUSTRATION_SVG);
    }
    if (pathname === `/api/v1/works/${WORK_ID}/resources/images/ornament.svg`) {
      resourceHits.push(pathname);
      res.writeHead(200, { "content-type": "image/svg+xml", "cache-control": "no-store" });
      return res.end(ORNAMENT_SVG);
    }
    if (pathname === `/api/v1/works/${WORK_ID}/resources/images/flaky.svg`) {
      resourceHits.push(`${pathname}:${failFlakyImage ? "503" : "200"}`);
      if (failFlakyImage) {
        res.writeHead(503, { "content-type": "text/plain", "cache-control": "no-store" });
        return res.end("unavailable");
      }
      res.writeHead(200, { "content-type": "image/svg+xml", "cache-control": "no-store" });
      return res.end(ILLUSTRATION_SVG);
    }
    if (pathname.startsWith("/api/v1/progress/")) {
      res.writeHead(200, { "content-type": "application/json" });
      return res.end('{"ok":true}');
    }
    const staticRoot = pathname.startsWith("/wasm/") ? WASM_ROOT : WEB_ROOT;
    const rel = pathname.startsWith("/wasm/") ? pathname.slice("/wasm/".length) : pathname.slice(1);
    const full = path.join(staticRoot, rel);
    readFile(full).then((data) => {
      res.writeHead(200, { "content-type": MIME[path.extname(full)] || "application/octet-stream", "cache-control": "no-store" });
      res.end(data);
    }).catch(() => {
      res.writeHead(404).end("not found");
    });
  });
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve({ server, origin: `http://127.0.0.1:${server.address().port}` }));
  });
}

function launchChromium() {
  const args = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage",
    "--no-first-run", "--no-default-browser-check", "--mute-audio",
    `--user-data-dir=${PROFILE_DIR}`, "--remote-debugging-port=0", "about:blank",
  ];
  const child = spawn(CHROME_BIN, args, {
    env: { ...process.env, HOME: HOME_DIR },
    stdio: ["ignore", "ignore", "pipe"],
  });
  const wsUrl = new Promise((resolve, reject) => {
    let buf = "";
    const timer = setTimeout(() => reject(new Error("Chromium DevTools did not start")), 15000);
    child.stderr.on("data", (chunk) => {
      buf += chunk.toString("utf8");
      const m = buf.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (m) { clearTimeout(timer); resolve(m[1]); }
    });
    child.once("exit", (code) => { clearTimeout(timer); reject(new Error(`Chromium exited ${code}`)); });
  });
  return { child, wsUrl };
}

const checks = [];
function check(name, ok, detail = "") {
  checks.push({ name, ok: Boolean(ok), detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${detail ? ` — ${detail}` : ""}`);
}

let serverObj = null;
let chromeChild = null;
let client = null;
try {
  await rm(PROFILE_DIR, { recursive: true, force: true });
  await mkdir(PROFILE_DIR, { recursive: true });
  await mkdir(HOME_DIR, { recursive: true });
  serverObj = await startServer();
  const { child, wsUrl } = launchChromium();
  chromeChild = child;
  client = await CdpSession.connect(await wsUrl);
  const { targetId } = await client.send("Target.createTarget", { url: "about:blank" });
  const attached = await client.send("Target.attachToTarget", { targetId, flatten: true });
  const page = new PageDriver(client, attached.sessionId);
  await page.send("Page.enable", {});
  await page.send("Runtime.enable", {});
  await page.setViewport(390, 844, true);
  await page.send("Page.navigate", { url: `${serverObj.origin}/harness.html` });
  await page.waitFor("Boolean(window.__harness)", 8000, "harness loaded");

  // 1. Paginated layout + ornament demotion
  const mount1 = await page.evaluate(`window.__harness.mount({ chapterIdx: 1, mode: "paginated" })`);
  await sleep(400);
  const layoutInfo = await page.evaluate(`(() => {
    const h = window.__harness.handle;
    const clip = document.querySelector(".novel-page-clip");
    const clipRect = clip.getBoundingClientRect();
    const insertImg = document.querySelector('img[alt="Priscilla and Lamia"]');
    const insertBlock = insertImg?.closest(".novel-block");
    const ornamentImg = document.querySelector('img[alt="scene divider"]');
    const ornamentBlock = ornamentImg?.closest(".novel-block");
    const total = h.state.pageCount;
    const prose = document.querySelector(".novel-prose");
    prose.classList.add("novel-prose--instant");
    const pages = [];
    for (let p = 0; p < total; p++) {
      h.goToPage(p);
      void prose.offsetWidth;
      const c = clip.getBoundingClientRect();
      const blocks = [...document.querySelectorAll(".novel-block")];
      const visibleText = [];
      let hasInsert = false;
      let overlap = false;
      const ir = insertImg?.getBoundingClientRect();
      const insertVisible = ir && ir.width > 20 && ir.height > 20 && ir.right > c.left + 4 && ir.left < c.right - 4;
      if (insertVisible) hasInsert = true;
      for (const b of blocks) {
        if (b === insertBlock) continue;
        const r = b.getBoundingClientRect();
        if (!(r.width > 0 && r.height > 0)) continue;
        if (r.right <= c.left + 4 || r.left >= c.right - 4) continue;
        const txt = (b.textContent || "").trim();
        if (txt) visibleText.push(txt.slice(0, 32));
        if (insertVisible) {
          const xOverlap = Math.min(r.right, ir.right) - Math.max(r.left, ir.left);
          const yOverlap = Math.min(r.bottom, ir.bottom) - Math.max(r.top, ir.top);
          if (xOverlap > 4 && yOverlap > 4) overlap = true;
        }
      }
      pages.push({ page: p, hasInsert, visibleTextCount: visibleText.length, overlap });
    }
    return {
      total,
      insertState: insertBlock?.dataset.imgState ?? null,
      insertIsIllustration: insertBlock?.classList.contains("novel-block--illustration") ?? false,
      insertLoaded: Boolean(insertImg && insertImg.complete && insertImg.naturalWidth === 600),
      ornamentIsIllustration: ornamentBlock?.classList.contains("novel-block--illustration") ?? false,
      ornamentLoaded: Boolean(ornamentImg && ornamentImg.complete && ornamentImg.naturalWidth === 160),
      pages,
    };
  })()`);

  check("illustration block marked and loaded", layoutInfo.insertIsIllustration && layoutInfo.insertState === "loaded" && layoutInfo.insertLoaded, JSON.stringify({ state: layoutInfo.insertState, loaded: layoutInfo.insertLoaded }));
  check("small decorative ornament demoted to inline flow", !layoutInfo.ornamentIsIllustration && layoutInfo.ornamentLoaded, JSON.stringify({ isIllus: layoutInfo.ornamentIsIllustration, loaded: layoutInfo.ornamentLoaded }));
  const insertPages = layoutInfo.pages.filter((p) => p.hasInsert);
  const blankPages = layoutInfo.pages.filter((p) => !p.hasInsert && p.visibleTextCount === 0);
  const overlapPages = layoutInfo.pages.filter((p) => p.overlap);
  check("illustration occupies exactly 1 dedicated page with no text", insertPages.length === 1 && insertPages[0].visibleTextCount === 0, JSON.stringify(insertPages));
  check("zero blank pages around illustration", blankPages.length === 0, JSON.stringify(layoutInfo.pages));
  check("zero text/image overlap on any page", overlapPages.length === 0, JSON.stringify(overlapPages));

  // 2. Reload / cache-hit preserves <img> tag in IndexedDB TextCache
  const mount2 = await page.evaluate(`window.__harness.mount({ chapterIdx: 1, mode: "paginated" })`);
  await sleep(300);
  const cacheHitInfo = await page.evaluate(`(() => {
    const img = document.querySelector('img[alt="Priscilla and Lamia"]');
    return {
      source: window.__harness.handle.state.source,
      present: Boolean(img),
      loaded: Boolean(img && img.complete && img.naturalWidth === 600),
    };
  })()`);
  check("TextCache cache-hit preserves <img> and loads it cleanly", cacheHitInfo.source === "cache-hit" && cacheHitInfo.present && cacheHitInfo.loaded, JSON.stringify(cacheHitInfo));

  // 3. DB v1 -> v2 upgrade clears stale scrubbed chapters while preserving progress_queue
  const upgradeInfo = await page.evaluate(`(async () => {
    const dbName = "luthesca_upgrade_test_" + Date.now();
    await new Promise((resolve, reject) => {
      const req = indexedDB.open(dbName, 1);
      req.onupgradeneeded = () => {
        const db = req.result;
        db.createObjectStore("chapters", { keyPath: ["account_id", "work_id", "chapter_idx"] });
        db.createObjectStore("tocs", { keyPath: ["account_id", "work_id"] });
        db.createObjectStore("metadata", { keyPath: ["account_id", "work_id"] });
        const pq = db.createObjectStore("progress_queue", { keyPath: "seq", autoIncrement: true });
        pq.createIndex("by_work", ["account_id", "work_id"], { unique: false });
      };
      req.onsuccess = () => {
        const db = req.result;
        const tx = db.transaction(["chapters", "progress_queue"], "readwrite");
        tx.objectStore("chapters").put({
          account_id: "acct-img", work_id: "${WORK_ID}", chapter_idx: 1,
          render_pipeline: "text", body: "<p>stale scrubbed without img</p>",
          url: "/api/v1/works/${WORK_ID}/chapters/1", content_type: "text/html", byte_size: 120,
        });
        tx.objectStore("progress_queue").add({ account_id: "acct-img", work_id: "${WORK_ID}", payload: { chapter_idx: 1 } });
        tx.oncomplete = () => { db.close(); resolve(); };
        tx.onerror = () => reject(tx.error);
      };
      req.onerror = () => reject(req.error);
    });
    const cache = new window.__harness.TextCache({ dbName, autoPrefetch: 0, autoReplay: false });
    const stale = await cache.peekChapter({ accountId: "acct-img", workId: "${WORK_ID}", chapterIdx: 1 });
    const stats = await cache.stats();
    await cache.close();
    return { staleChapterCleared: stale === null, pendingProgressKept: stats.pendingProgress === 1 };
  })()`);
  check("TextCache v1 -> v2 upgrade clears stale scrubbed chapters and keeps progress queue", upgradeInfo.staleChapterCleared && upgradeInfo.pendingProgressKept, JSON.stringify(upgradeInfo));

  // 4. Failed/offline illustration reserves slot + Retry loads it
  await page.evaluate(`window.__harness.mount({ chapterIdx: 2, mode: "paginated" })`);
  await sleep(400);
  const errorInfo = await page.evaluate(`(() => {
    const img = document.querySelector('img[alt="Flaky insert"]');
    const block = img?.closest(".novel-block");
    const label = block?.querySelector(".novel-illustration-fallback__label")?.textContent ?? "";
    const alt = block?.querySelector(".novel-illustration-fallback__alt")?.textContent ?? "";
    const retry = block?.querySelector(".novel-illustration-fallback__retry");
    return {
      isIllus: Boolean(block?.classList.contains("novel-block--illustration")),
      state: block?.dataset.imgState ?? null,
      label, alt, hasRetry: Boolean(retry),
    };
  })()`);
  check("failed illustration reserves page with fallback notice + alt + Retry button", errorInfo.isIllus && errorInfo.state === "error" && /unavailable/i.test(errorInfo.label) && errorInfo.alt === "Flaky insert" && errorInfo.hasRetry, JSON.stringify(errorInfo));

  failFlakyImage = false;
  await page.evaluate(`document.querySelector(".novel-illustration-fallback__retry")?.click()`);
  await sleep(400);
  const retryInfo = await page.evaluate(`(() => {
    const img = document.querySelector('img[alt="Flaky insert"]');
    const block = img?.closest(".novel-block");
    return {
      state: block?.dataset.imgState ?? null,
      loaded: Boolean(img && img.complete && img.naturalWidth === 600),
      fallbackGone: !block?.querySelector(".novel-illustration-fallback"),
    };
  })()`);
  check("clicking Retry loads the illustration and removes fallback", retryInfo.state === "loaded" && retryInfo.loaded && retryInfo.fallbackGone, JSON.stringify(retryInfo));
} finally {
  try { client?.close(); } catch {}
  if (chromeChild) { try { chromeChild.kill("SIGKILL"); } catch {} }
  if (serverObj) { try { await new Promise((r) => serverObj.server.close(r)); } catch {} }
  try { await rm(PROFILE_DIR, { recursive: true, force: true }); } catch {}
}

const failed = checks.filter((c) => !c.ok);
console.log(`\nnovel illustrations E2E: ${checks.length} checks · ${checks.length - failed.length} passed · ${failed.length} failed`);
process.exit(failed.length > 0 ? 1 : 0);
