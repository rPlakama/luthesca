#!/usr/bin/env node
/**
 * Luthesca T5.3 — reflowable novel reader E2E (headless Chromium + CDP).
 *
 * Boots the real `client/web/js/reader_novel.js` (+ WASM `NovelEngine` from
 * `server/crates/luthesca-wasm/pkg`) in Chromium against a zero-dependency local
 * fixture server that implements the documented `/api/v1` contract
 * (InitialIMPL.md §3.2) for a reflowable EPUB-like work with deterministic
 * sanitized chapter fixtures. The fixture computes server-side `BlockRef`
 * anchors with the same algorithm as `luthesca-server`, so the browser test
 * cross-checks tokenizer parity over real HTML (UTF-8 byte offsets included).
 *
 * Assertions:
 *   - continuous scroll: render, block/anchor parity with the server fixtures,
 *     scroll-to-anchor geometry, debounced progress PUT, pagehide sendBeacon;
 *   - exact block/scroll restore across a simulated tab close & reopen
 *     (reload, server-held `reading_progress`, fresh page load);
 *   - column paginated mode: page count/offsets, keyboard page turns,
 *     anchor restore after viewport reflow (resize clamp), mobile layout;
 *   - in-chapter `/` search with `[i/N]` navigation, ordered case-insensitive
 *     hits, CSS Custom Highlight ranges, jump geometry, Escape close;
 *   - Reading Presets (computed colors), font family/size/line-height/measure
 *     controls and the debounced `PATCH /api/v1/prefs`;
 *   - T5.1 `TextCache`: `[N+1, N+2]` prefetch, offline reading from IndexedDB,
 *     offline progress queue + automatic replay on reconnect;
 *   - zero console errors / page errors / unexpected network failures.
 *
 * Local fixture only: real-server E2E is PENDING-INTEGRATION until T3.6's Axum
 * chapter/progress/prefs handlers are runnable (see the T5.3 report).
 *
 * Usage: nix develop -c node client/web/tests/reader_novel_e2e.mjs
 * Exit code 0 = every assertion passed; screenshots go to .nix-state/screenshots.
 */

import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdir, readFile, rm } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  CdpSession, HELPERS_EXPRESSION, PageDriver, SCREENSHOT_DIR, STATE_ROOT, sleep,
} from "./audit-support.mjs";
import { phaseBlankFrontMatter, BLANK_WORK_ID, blankChapterPayload, blankWorkDetail } from "./reader_novel_blank_front_matter.mjs";
import { phaseNovelEdgePull } from "./reader_edge_pull_novel_phase.mjs";
import { phaseChapterEnvelope } from "./reader_novel_envelope_phase.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..", "..");
const WASM_ROOT = path.join(REPO_ROOT, "server", "crates", "luthesca-wasm", "pkg");
const PROFILE_DIR = path.join(STATE_ROOT, "chrome-profile-t53-e2e");
const HOME_DIR = path.join(STATE_ROOT, "home-t53-e2e");
const CHROME_BIN = process.env.CHROME_BIN ?? "";
const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };
const WORK_ID = "novel-1";
const SECOND_WORK_ID = "novel-2";
const CHAPTER_IDX = 1;
const CHAPTER_TITLES = ["Harbor Lights", "Rainfall", "The Glass Orchard", "Night Crossing"];
const FILLER = [
  "The rain did not stop that evening.", "Salt clung to the windows.", "The harbor bell counted the hours.",
  "Gulls wheeled above the pier.", "A lamp burned in the customs house.", "The tide drew back and returned.",
  "Letters waited under the door.", "The orchard smelled of wet glass.",
];
const MIME = { ".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8", ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8", ".json": "application/json; charset=utf-8", ".wasm": "application/wasm",
  ".svg": "image/svg+xml", ".png": "image/png" };

/* ------------------------------------------------------------------------- */
/* Deterministic server-side chapter fixtures + BlockRef parity scanner      */
/* ------------------------------------------------------------------------- */
const BLOCK_TAGS = new Set([
  "address", "article", "aside", "blockquote", "details", "div", "dl", "fieldset", "figcaption", "figure",
  "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "main", "nav", "ol", "p", "pre",
  "section", "summary", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
]);
const VOID_TAGS = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);
const BLOCK_RE = /<\/?([a-z][a-z0-9]*)\b[^>]*>?/gi;
const utf8Len = (cp) => (cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4);

function paragraphText(chapter, index) {
  if (index === 6) return "The lantern glowed above the tide, and the keeper wrote the hour in his book.";
  if (index === 11) return "A second lantern answered from the pier, then went dark again.";
  if (index === 17) return "Café éclair, crème brûlée — the menu was unreadable in the rain. こんにちは世界.";
  if (index === 20) return "ΑΘΗΝΑ ΟΔΟΣ — the Greek letters blurred behind the glass.";
  if (index === 24) return "The lantern keeper counted the lanterns twice, then locked the door.";
  if (index === 26) return Array.from({ length: 14 }, (_, k) => `Long paragraph ${k + 1}: ${FILLER[(k + chapter) % FILLER.length]}`).join(" ");
  if (index === 28) return "A small star 🌟 floated in the margin of the ledger.";
  return `${FILLER[(index + chapter) % FILLER.length]} ${FILLER[(index * 3 + chapter) % FILLER.length]}`;
}

function chapterHtml(chapterIdx) {
  const parts = [`<h2>Chapter ${chapterIdx}: ${CHAPTER_TITLES[chapterIdx - 1]}</h2>`];
  for (let index = 1; index <= 30; index += 1) parts.push(`<p>${paragraphText(chapterIdx, index)}</p>`);
  parts.push("<blockquote><p>The harbor bell rang once, then twice.</p></blockquote>");
  parts.push("<ul><li>salt</li><li>wind</li><li>lantern light</li></ul>");
  parts.push("<pre>const tide = await sea();</pre>");
  return parts.join("");
}

/** Byte offsets for UTF-16 indices (the server reports UTF-8 byte offsets). */
function byteOffsetsFor(html, unitIndices) {
  const sorted = [...new Set(unitIndices)].sort((left, right) => left - right);
  const map = new Map();
  let bytes = 0;
  let unit = 0;
  let index = 0;
  while (index < sorted.length) {
    const target = sorted[index];
    if (target <= unit || unit >= html.length) { map.set(target, bytes); index += 1; continue; }
    const codePoint = html.codePointAt(unit);
    bytes += utf8Len(codePoint);
    unit += codePoint > 0xffff ? 2 : 1;
  }
  return map;
}

/** Port of `luthesca-server::formats::markup::block_refs` (contract fixture). */
function serverBlockRefs(html) {
  const raw = [];
  const open = [];
  let depth = 0;
  BLOCK_RE.lastIndex = 0;
  let match;
  while ((match = BLOCK_RE.exec(html)) !== null) {
    const name = match[1].toLowerCase();
    const closing = match[0].startsWith("</");
    const selfClosing = /\/\s*>$/.test(match[0]);
    if (closing) {
      if (depth > 0 && BLOCK_TAGS.has(name)) {
        depth -= 1;
        if (depth === 0 && open.length > 0) raw[open.pop()].end = BLOCK_RE.lastIndex;
      }
    } else if (BLOCK_TAGS.has(name)) {
      if (depth === 0) { raw.push({ start: match.index, end: html.length }); open.push(raw.length - 1); }
      if (selfClosing) { if (open.length > 0) raw[open.pop()].end = BLOCK_RE.lastIndex; }
      else if (!VOID_TAGS.has(name)) depth += 1;
    }
  }
  if (raw.length === 0 && html.trim() !== "") raw.push({ start: 0, end: html.length });
  const offsets = byteOffsetsFor(html, raw.flatMap((block) => [block.start, block.end]));
  return raw.map((block, index) => ({
    block_idx: index,
    char_offset: offsets.get(block.start) ?? 0,
    html_end: offsets.get(block.end) ?? html.length,
  }));
}

const CHAPTERS = new Map(CHAPTER_TITLES.map((_, offset) => {
  const idx = offset + 1;
  const html = chapterHtml(idx);
  const blocks = serverBlockRefs(html);
  return [idx, { chapter_idx: idx, title: `Chapter ${idx}: ${CHAPTER_TITLES[offset]}`, html, blocks, etag: `"novel-1-c${idx}-v1"` }];
}));
const EXPECTED_LANTERN_HITS = [...CHAPTERS.get(CHAPTER_IDX).html.matchAll(/lantern/gi)].length;

/* ------------------------------------------------------------------------- */
/* Zero-dependency fixture HTTP server (stand-in for T3.6 Axum handlers)     */
/* ------------------------------------------------------------------------- */
const fixture = { server: null, origin: "", state: null };
function newState() {
  return { progress: new Map(), progressPuts: [], prefsPatches: [], chapterGets: [], workGets: [], requests: [] };
}
function json(response, status, body) {
  const payload = Buffer.from(JSON.stringify(body), "utf8");
  response.writeHead(status, { "content-type": "application/json; charset=utf-8", "content-length": payload.length, "cache-control": "no-store" });
  response.end(payload);
}
async function readBody(request) {
  const chunks = [];
  for await (const chunk of request) chunks.push(chunk);
  try { return JSON.parse(Buffer.concat(chunks).toString("utf8") || "{}"); } catch { return {}; }
}
function workDetail(workId = WORK_ID) {
  const second = workId === SECOND_WORK_ID;
  return {
    id: workId, title: second ? "Second Lantern" : "The Lantern Sea", author: "E2E Fixture", format: "epub",
    media_type: "novel", render_pipeline: "text", chapter_count: CHAPTER_TITLES.length,
    chapters: CHAPTER_TITLES.map((title, offset) => ({ idx: offset + 1, title: `Chapter ${offset + 1}: ${title}` })),
    progress: fixture.state.progress.get(workId) ?? null,
  };
}
async function serveStatic(response, pathname) {
  const relative = pathname.startsWith("/wasm/") ? path.join("server", "crates", "luthesca-wasm", "pkg", pathname.slice(6)) : path.join("client", "web", pathname);
  const file = path.resolve(REPO_ROOT, relative);
  if (!file.startsWith(REPO_ROOT + path.sep)) { response.writeHead(403).end(); return; }
  try {
    const body = await readFile(file);
    response.writeHead(200, { "content-type": MIME[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-store", "content-length": body.length });
    response.end(body);
  } catch {
    response.writeHead(404, { "content-type": "text/plain" }).end("not found");
  }
}
function startFixtureServer() {
  fixture.state = newState();
  fixture.server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1");
    const pathname = decodeURIComponent(url.pathname);
    fixture.state.requests.push({ path: pathname, method: request.method, at: Date.now() });
    try {
      if (pathname === "/api/v1/auth/me") return json(response, 200, { account: { id: "acct-e2e", username: "e2e", prefs: {} }, csrf_token: "e2e-csrf" });
      const workMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)$/);
      if (workMatch) {
        fixture.state.workGets.push(workMatch[1]);
        const detail = workMatch[1] === BLANK_WORK_ID ? blankWorkDetail(fixture.state.progress.get(BLANK_WORK_ID) ?? null) : workDetail(workMatch[1]);
        return json(response, 200, detail);
      }
      const chapterMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/chapters\/(\d+)$/);
      if (chapterMatch) {
        if (chapterMatch[1] === BLANK_WORK_ID) {
          const blankPayload = blankChapterPayload(Number(chapterMatch[2]));
          if (!blankPayload) return json(response, 404, { error: "chapter_not_found" });
          fixture.state.chapterGets.push({ work_id: chapterMatch[1], chapter_idx: blankPayload.chapter_idx, at: Date.now() });
          return json(response, 200, blankPayload);
        }
        const chapter = CHAPTERS.get(Number(chapterMatch[2]));
        if (!chapter) return json(response, 404, { error: "chapter_not_found" });
        fixture.state.chapterGets.push({ work_id: chapterMatch[1], chapter_idx: chapter.chapter_idx, at: Date.now() });
        const payload = {
          chapter_idx: chapter.chapter_idx, title: chapter.title, html: chapter.html,
          blocks: chapter.blocks.map((block) => ({ block_idx: block.block_idx, char_offset: block.char_offset })),
        };
        // Server envelope variants: flat block (novel-1) vs `{chapter:{...}}` (novel-2).
        return json(response, 200, chapterMatch[1] === SECOND_WORK_ID ? { chapter: payload } : payload);
      }
      const progressMatch = pathname.match(/^\/api\/v1\/progress\/([\w-]+)$/);
      if (progressMatch && (request.method === "PUT" || request.method === "POST")) {
        const body = await readBody(request);
        const entry = { workId: progressMatch[1], method: request.method, body, at: Date.now(), csrfQuery: url.searchParams.get("csrf_token"), csrfHeader: request.headers["x-luthesca-csrf"] ?? null };
        fixture.state.progressPuts.push(entry);
        fixture.state.progress.set(progressMatch[1], { ...body, updated_at: Date.now() });
        return json(response, 200, { ok: true, updated_at: Date.now() });
      }
      if (pathname === "/api/v1/prefs" && request.method === "PATCH") {
        const body = await readBody(request);
        fixture.state.prefsPatches.push(body);
        return json(response, 200, { ok: true, prefs: body });
      }
      if (/^\/api\/v1\/works\/[\w-]+\/annotations$/.test(pathname)) {
        return json(response, 200, { annotations: [] });
      }
      if (pathname === "/favicon.ico") { response.writeHead(204).end(); return; }
      if (pathname === "/reader-harness.html") {
        const body = Buffer.from(HARNESS_HTML, "utf8");
        response.writeHead(200, { "content-type": "text/html; charset=utf-8", "content-length": body.length, "cache-control": "no-store" });
        return response.end(body);
      }
      if (pathname.startsWith("/api/")) return json(response, 404, { error: "not_found" });
      return serveStatic(response, pathname);
    } catch (error) {
      response.writeHead(500, { "content-type": "text/plain" }).end(String(error?.message ?? error));
    }
  });
  return new Promise((resolve, reject) => {
    fixture.server.once("error", reject);
    fixture.server.listen(0, "127.0.0.1", () => {
      fixture.origin = `http://127.0.0.1:${fixture.server.address().port}`;
      resolve(fixture);
    });
  });
}

/* ------------------------------------------------------------------------- */
/* Harness page: mounts the real reader module (stand-in for T4.3 route)     */
/* ------------------------------------------------------------------------- */
const HARNESS_HTML = `<!doctype html>
<html lang="en"><head>
<meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<title>T5.3 novel reader harness</title>
<link rel="stylesheet" href="/css/tokens.css" />
<link rel="stylesheet" href="/css/reader.css" />
<link rel="stylesheet" href="/css/reader_paged.css" />
<link rel="stylesheet" href="/css/reader_edge_pull.css" />
<style>html,body{margin:0;min-height:100%;background:#141218;color:#e6e0e9}#root{min-height:100dvh}</style>
</head><body><div id="root"></div>
<script type="module">
import { TextCache } from "/js/text_cache.js";
import { mountNovelReader } from "/js/reader_novel.js";
const WORK_ID = "novel-1";
window.__netOnline = localStorage.getItem("novel-e2e-offline") !== "1";
const netFetch = (url, options) => window.__netOnline ? fetch(url, options) : Promise.reject(new TypeError("simulated offline"));
const harness = { handle: null, cache: null, error: null, ready: false, initCount: 0 };
harness.init = async (options) => {
  options = options || {};
  if (harness.handle) { try { harness.handle.destroy(); } catch (error) {} }
  harness.handle = null; harness.ready = false; harness.error = null; window.__nav = null;
  const workId = options.workId || WORK_ID;
  const offline = !window.__netOnline;
  let work = null;
  let progress = null;
  try { progress = JSON.parse(localStorage.getItem("novel-e2e-progress") || "null"); } catch (error) { progress = null; }
  // One live TextCache at a time: stale instances share the IndexedDB queue (duplicate replay).
  if (harness.cache) {
    try { harness.cache.stopProgressReplay(); } catch (error) {}
    try { harness.cache.close(); } catch (error) {}
  }
  harness.cache = null;
  if (!options.networkOnly && !options.ownedCache) {
    try {
      harness.cache = new TextCache({ autoPrefetch: 2, fetch: netFetch, isOnline: () => window.__netOnline });
    } catch (error) { harness.cache = null; }
  }
  if (!offline) {
    try {
      const response = await fetch("/api/v1/works/" + workId);
      work = await response.json();
    } catch (error) { work = null; }
    if (work && work.progress) progress = work.progress;
  }
  try {
    harness.handle = await mountNovelReader({
      root: document.getElementById("root"), apiBase: "/api/v1", workId: workId,
      chapterIdx: options.chapterIdx || 1, accountId: "acct-e2e",
      cache: options.networkOnly ? null : (options.ownedCache ? undefined : harness.cache),
      work: work || undefined, progress: progress, prefs: options.prefs || null,
      mode: options.mode || "continuous", csrfToken: "e2e-csrf", fetch: netFetch,
      neighbors: options.neighbors || null, initialPosition: options.initialPosition || "start", onNavigateWork: (targetWorkId, navState) => { window.__nav = { targetWorkId, ...navState }; },
      isOnline: () => window.__netOnline,
      onProgress: (payload) => { try { localStorage.setItem("novel-e2e-progress", JSON.stringify(payload)); } catch (error) {} },
    });
    window.__handle = harness.handle;
    if (options.ownedCache && typeof harness.handle.cache === "function") harness.cache = harness.handle.cache();
    harness.ready = true; harness.initCount += 1;
    return true;
  } catch (error) {
    harness.error = String((error && error.stack) || error);
    harness.ready = true;
    throw error;
  }
};
harness.state = () => (window.__handle ? window.__handle.state : null);
window.__novelHarness = harness;
window.__cache = () => harness.cache;
harness.init().catch(() => {});
</script></body></html>`;

/* ------------------------------------------------------------------------- */
/* Chromium launcher + CDP plumbing                                          */
/* ------------------------------------------------------------------------- */
function launchChromium() {
  const args = [
    "--headless=new", "--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage", "--hide-scrollbars",
    "--no-first-run", "--no-default-browser-check", "--disable-crash-reporter", "--disable-breakpad",
    "--disable-extensions", "--disable-background-networking", "--disable-component-update", "--disable-sync",
    "--metrics-recording-only", "--mute-audio", "--remote-debugging-port=0", `--user-data-dir=${PROFILE_DIR}`, "about:blank",
  ];
  const child = spawn(CHROME_BIN, args, { stdio: ["ignore", "ignore", "pipe"], env: { ...process.env, HOME: HOME_DIR } });
  let stderr = "";
  const wsUrl = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Chromium did not expose DevTools in 120s.\n${stderr.slice(-4000)}`)), 120000);
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
      if (stderr.length > 65536) stderr = stderr.slice(-65536);
      const match = stderr.match(/DevTools listening on (ws:\/\/\S+)/);
      if (match) { clearTimeout(timer); resolve(match[1]); }
    });
    child.once("exit", (code) => { clearTimeout(timer); reject(new Error(`Chromium exited before DevTools was ready (code ${code})`)); });
    child.once("error", (error) => { clearTimeout(timer); reject(error); });
  });
  return { child, wsUrl };
}

/* ------------------------------------------------------------------------- */
/* Assertion report + page helpers                                           */
/* ------------------------------------------------------------------------- */
const results = [];
let passed = 0;
let failed = 0;
const consoleErrors = [];
const pageErrors = [];
const networkFailures = [];
let client = null;
let chromeChild = null;
let page = null;

function check(name, ok, detail = "") {
  const record = { name, ok: Boolean(ok), detail };
  results.push(record);
  if (record.ok) { passed += 1; console.log(`PASS  ${name}${detail ? ` — ${detail}` : ""}`); }
  else { failed += 1; console.error(`FAIL  ${name}${detail ? ` — ${detail}` : ""}`); }
  return record.ok;
}
const describeError = (error) => (error?.stack ? error.stack.split("\n").slice(0, 2).join(" | ") : String(error));

async function waitForNode(fn, timeoutMs = 10000, label = "node condition") {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try { if (await fn()) return true; } catch (error) { lastError = error; }
    await sleep(80);
  }
  throw new Error(`Timed out waiting for ${label}${lastError ? ` (${lastError.message})` : ""}`);
}

const KEY_SPECS = {
  ArrowRight: ["ArrowRight", 39], ArrowLeft: ["ArrowLeft", 37], ArrowDown: ["ArrowDown", 40], ArrowUp: ["ArrowUp", 38],
  Enter: ["Enter", 13], Escape: ["Escape", 27], Home: ["Home", 36], End: ["End", 35],
  " ": ["Space", 32], "]": ["BracketRight", 221], "[": ["BracketLeft", 219], m: ["KeyM", 77], f: ["KeyF", 70],
};
async function pressKey(key, modifiers = 0) {
  const [code, virtualKeyCode] = KEY_SPECS[key] ?? ["Slash", 191];
  const text = key === "/" ? "/" : undefined;
  await page.send("Input.dispatchKeyEvent", {
    type: "keyDown", key, code, windowsVirtualKeyCode: virtualKeyCode, nativeVirtualKeyCode: virtualKeyCode,
    modifiers, ...(text ? { text, unmodifiedText: text } : {}),
  });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode: virtualKeyCode, nativeVirtualKeyCode: virtualKeyCode, modifiers });
  await sleep(90);
}
const stateOf = () => page.evaluate("window.__novelHarness.state()");
const blockMeta = () => page.evaluate("window.__handle.blockMeta()");
const blockRectTop = (blockIdx) => page.evaluate(`(() => {
  const node = document.querySelector('.novel-block[data-block-idx="${blockIdx}"]');
  return node ? node.getBoundingClientRect().top : null;
})()`);
const scrollY = () => page.evaluate("document.querySelector('.novel-stage')?.scrollTop ?? window.scrollY");
const $click = (selector) => page.evaluate(`(() => { const node = document.querySelector(${JSON.stringify(selector)}); if (!node) return false; node.click(); return true; })()`);
const $text = (selector) => page.evaluate(`(() => { const node = document.querySelector(${JSON.stringify(selector)}); return node ? node.textContent.trim() : null; })()`);
function anchorFor(meta, blockIdx, charOffset = 0) {
  const block = meta[blockIdx];
  return { block_idx: blockIdx, char_offset: charOffset, pct: block.pct };
}
async function navigateHarness() {
  await page.send("Page.navigate", { url: fixture.origin + "/reader-harness.html" });
  await sleep(320);
  await page.waitFor("Boolean(window.__novelHarness) && window.__novelHarness.ready === true", 30000, "reader harness ready");
  const harnessError = await page.evaluate("window.__novelHarness?.error ?? null");
  if (harnessError) throw new Error(`reader harness mount failed: ${harnessError.slice(0, 600)}`);
  await page.waitFor("Boolean(window.__handle)", 10000, "reader handle");
}
async function reloadHarness() {
  await page.send("Page.reload", { ignoreCache: false });
  await sleep(320);
  await page.waitFor("Boolean(window.__novelHarness) && window.__novelHarness.ready === true", 30000, "reader harness ready after reload");
  await page.waitFor("Boolean(window.__handle)", 10000, "reader handle after reload");
}

/* ------------------------------------------------------------------------- */
/* Phases                                                                    */
/* ------------------------------------------------------------------------- */
async function phaseContinuous() {
  const state = await stateOf();
  check("novel reader mounts and reports ready", state !== null && state.blockCount > 0, `${state?.blockCount ?? 0} blocks`);
  check("WASM novel engine is used in the browser", state.backend === "wasm", state.backend);
  const meta = await blockMeta();
  const serverBlocks = CHAPTERS.get(CHAPTER_IDX).blocks;
  check("client tokenizer block count matches server BlockRef count", meta.length === serverBlocks.length, `${meta.length} vs ${serverBlocks.length}`);
  const mismatches = meta.filter((block, index) => block.html_start !== serverBlocks[index].char_offset);
  check("client tokenizer UTF-8 block offsets match server BlockRef anchors", mismatches.length === 0, `${mismatches.length} mismatches`);
  const engineRendered = await page.evaluate("document.querySelectorAll('.novel-block[data-block-idx]').length");
  check("reader renders one measured wrapper per deterministic block", engineRendered === meta.length, `${engineRendered} wrappers`);
  check("sanitized prose paragraphs are rendered", (await page.evaluate("document.querySelectorAll('.novel-prose p').length")) >= 30);
  const preset = await page.evaluate("document.querySelector('.novel-reader').dataset.readingPreset");
  check("default Reading Preset is Warm Paper", preset === "warm-paper", preset);
  const proseBackground = await page.evaluate("getComputedStyle(document.getElementById('novel-prose')).backgroundColor");
  check("Warm Paper surface color is applied to the prose", proseBackground === "rgb(250, 248, 245)", proseBackground);
  const anchor = anchorFor(meta, 8);
  await page.evaluate(`window.__handle.scrollToAnchor(${JSON.stringify(anchor)})`);
  await sleep(400);
  const top = await blockRectTop(8);
  check("continuous scroll restores the exact block at the reading line", top !== null && top > -30 && top < 260, `block top ${Math.round(top ?? -1)}px`);
  const before = fixture.state.progressPuts.length;
  await waitForNode(() => fixture.state.progressPuts.length > before, 6000, "debounced progress PUT");
  const saved = fixture.state.progressPuts.at(-1);
  check("debounced progress PUT persists the content anchor", saved?.body?.chapter_idx === CHAPTER_IDX && saved.body.block_idx === 8 && Number.isFinite(saved.body.char_offset), JSON.stringify({ chapter: saved?.body?.chapter_idx, block: saved?.body?.block_idx, offset: saved?.body?.char_offset, pct: saved?.body?.pct }));
  check("progress pct is chapter-relative 0..1", saved?.body?.pct >= 0 && saved.body.pct <= 1, String(saved?.body?.pct));
  const savedScrollY = await scrollY();
  const savedAnchor = { block_idx: saved.body.block_idx, char_offset: saved.body.char_offset, pct: saved.body.pct };
  // Simulated tab close: `pagehide` must flush through `navigator.sendBeacon` (POST).
  const beaconCount = fixture.state.progressPuts.length;
  await page.evaluate("window.dispatchEvent(new Event('pagehide')); true");
  await waitForNode(() => fixture.state.progressPuts.length > beaconCount, 6000, "pagehide sendBeacon");
  const beacon = fixture.state.progressPuts.at(-1);
  check("pagehide flushes progress via sendBeacon (POST + ?csrf_token= query)", beacon.method === "POST" && beacon.csrfQuery === "e2e-csrf", `${beacon.method} csrfQuery=${beacon.csrfQuery}`);
  check("beacon payload keeps the same block anchor", beacon.body.block_idx === savedAnchor.block_idx, `${beacon.body.block_idx}`);
  // Reopen: clear client-side fallback so the server's saved progress is the source.
  await page.evaluate("localStorage.removeItem('novel-e2e-progress'); localStorage.removeItem('luthesca:novel-progress:v1:acct-e2e:novel-1'); true");
  await reloadHarness();
  await sleep(600);
  const reopened = await stateOf();
  check("reopen restores the saved block from server progress", reopened.anchor?.block_idx === savedAnchor.block_idx, `${reopened.anchor?.block_idx}`);
  const reopenedScroll = await scrollY();
  const reopenedTop = await blockRectTop(savedAnchor.block_idx);
  const expectedTop = await page.evaluate("(() => { const s = document.querySelector('.novel-stage'); const r = s.getBoundingClientRect(); return Math.round(r.top + Math.min(72, Math.max(12, s.clientHeight * 0.08))); })()");
  check("reopen restores the exact scroll position (<=8px drift)", Math.abs(reopenedScroll - savedScrollY) <= 8, `${Math.round(reopenedScroll)}px vs ${Math.round(savedScrollY)}px`);
  check("reopened block is aligned to the reading line (<=8px drift)", reopenedTop !== null && Math.abs(reopenedTop - expectedTop) <= 8, `block top ${Math.round(reopenedTop ?? -1)}px vs ${expectedTop}px`);
  await page.screenshot("novel-t53-continuous-desktop");
}

async function phasePaginated() {
  await page.evaluate("window.__handle.setMode('paginated')");
  await page.waitFor("window.__novelHarness.state().mode === 'paginated'", 10000, "paginated mode");
  const state = await stateOf();
  check("column paginated mode computes a real page count", state.pageCount > 1, `${state.pageCount} pages`);
  check("paginated stage is a fixed page window", await page.evaluate("document.querySelector('.novel-stage').classList.contains('novel-stage--paged')"));
  const pagedInfo = await page.evaluate(`(() => { const prose = document.getElementById('novel-prose'); const st = getComputedStyle(prose); return { canvas: Boolean(window.__novelHarness.state()?.canvasRendered), fill: st.columnFill, width: st.columnWidth, gap: st.columnGap, paged: document.querySelector('.novel-stage')?.classList.contains('novel-stage--paged') ?? false, pages: window.__novelHarness.state()?.pageCount ?? 0 }; })()`);
  check("paginated pages use native CSS Multi-Column (retired WASM Canvas2D)", !pagedInfo.canvas && pagedInfo.paged && pagedInfo.fill === "auto" && pagedInfo.width !== "auto" && pagedInfo.pages > 1, JSON.stringify(pagedInfo));
  await page.evaluate("window.__handle.goToPage(0)");
  await sleep(200);
  await pressKey("ArrowRight");
  await sleep(250);
  const afterNext = await stateOf();
  check("ArrowRight flips to the next page", afterNext.pageIdx === 1, String(afterNext.pageIdx));
  check("HUD page label reports [page / count]", (await $text("#novel-page-label")) === `2 / ${afterNext.pageCount}`, await $text("#novel-page-label"));
  await pressKey("ArrowLeft");
  await sleep(200);
  check("ArrowLeft flips back a page", (await stateOf()).pageIdx === 0);
  await page.evaluate("window.__handle.goToPage(0)");
  await sleep(120);
  await pressKey(" ");
  await sleep(220);
  check("Space flips the page forward (§B.1.4 keyboard map)", (await stateOf()).pageIdx === 1, String((await stateOf()).pageIdx));
  await pressKey("m");
  await page.waitFor("window.__novelHarness.state().mode === 'continuous'", 8000, "`m` toggles to continuous");
  await pressKey("m");
  await page.waitFor("window.__novelHarness.state().mode === 'paginated'", 8000, "`m` toggles to paginated");
  check("`m` toggles reader mode (§B.1.4 keyboard map)", (await stateOf()).mode === "paginated");
  await pressKey("]");
  await page.waitFor("window.__novelHarness.state().chapterIdx === 2", 10000, "`]` next chapter");
  await pressKey("[");
  await page.waitFor("window.__novelHarness.state().chapterIdx === 1", 10000, "`[` previous chapter");
  check("`[`/`]` navigate chapters (§B.1.4 keyboard map)", (await stateOf()).chapterIdx === 1);
  await page.evaluate("window.__handle.goToPage(0)");
  await sleep(150);
  const before = (await stateOf()).pageIdx;
  await pressKey("End");
  await sleep(250);
  check("End jumps to the last page", (await stateOf()).pageIdx === afterNext.pageCount - 1);
  await page.evaluate("window.__handle.goToPage(0)");
  await sleep(150);
  // Reflow: shrink the viewport; the engine must re-paginate and clamp/restore the anchor.
  const anchorBefore = (await stateOf()).anchor;
  await page.send("Emulation.setDeviceMetricsOverride", { width: 1024, height: 780, deviceScaleFactor: 1, mobile: false, screenWidth: 1024, screenHeight: 780 });
  await sleep(900);
  const resized = await stateOf();
  check("viewport resize triggers re-measure and re-pagination", resized.measured === true && resized.pageCount >= 1, `${resized.pageCount} pages`);
  check("anchor survives reflow (same block, clamped if needed)", Math.abs((resized.anchor?.block_idx ?? 0) - (anchorBefore?.block_idx ?? 0)) <= 1, `${anchorBefore?.block_idx} -> ${resized.anchor?.block_idx}`);
  await page.send("Emulation.setDeviceMetricsOverride", { width: DESKTOP.width, height: DESKTOP.height, deviceScaleFactor: 1, mobile: false, screenWidth: DESKTOP.width, screenHeight: DESKTOP.height });
  await sleep(700);
  await page.screenshot("novel-t53-paginated-desktop");
  // Mobile page window.
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await page.evaluate("window.__handle.setMode('paginated')");
  await sleep(800);
  const mobile = await stateOf();
  const overflow = await page.evaluate(`(() => ({
    viewport: document.documentElement.clientWidth,
    scrollWidth: document.documentElement.scrollWidth,
  }))()`);
  check("mobile paginated mode keeps a multi-page window", mobile.pageCount > 1, `${mobile.pageCount} pages`);
  check("mobile paginated mode has zero horizontal overflow", overflow.scrollWidth <= overflow.viewport + 1, JSON.stringify(overflow));
  await page.screenshot("novel-t53-paginated-mobile");
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await page.evaluate("window.__handle.setMode('continuous')");
  await page.waitFor("window.__novelHarness.state().mode === 'continuous'", 10000, "continuous mode restored");
}

async function phaseSearch() {
  await page.evaluate("document.querySelector('.novel-stage')?.scrollTo(0, 0); window.__handle.setMode('continuous')");
  await sleep(250);
  await pressKey("/");
  const focused = await page.evaluate("document.activeElement === document.querySelector('.novel-search__input')");
  check("`/` opens the in-chapter search and focuses the field", await page.evaluate("!document.querySelector('.novel-search').hidden") && focused);
  await page.send("Input.insertText", { text: "lantern" });
  await waitForNode(async () => (await $text("#novel-search-count")) !== "0/0", 5000, "search results");
  const countText = await $text("#novel-search-count");
  check("search counts ordered [i/N] hits", countText === `1/${EXPECTED_LANTERN_HITS}`, `${countText} (expected 1/${EXPECTED_LANTERN_HITS})`);
  const highlightSizes = await page.evaluate("(() => { const all = CSS.highlights.get('novel-search'); const current = CSS.highlights.get('novel-search-current'); return { all: all ? all.size : 0, current: current ? current.size : 0 }; })()");
  check("CSS Custom Highlight ranges mark every hit", highlightSizes.all === EXPECTED_LANTERN_HITS && highlightSizes.current === 1, JSON.stringify(highlightSizes));
  const scrollBefore = await scrollY();
  await pressKey("Enter");
  await sleep(350);
  check("Enter jumps to the next match", (await $text("#novel-search-count")) === `2/${EXPECTED_LANTERN_HITS}`, await $text("#novel-search-count"));
  check("match jump scrolls the prose to the hit", (await scrollY()) !== scrollBefore);
  const visible = await page.evaluate(`(() => {
    const highlight = CSS.highlights.get('novel-search-current');
    if (!highlight || highlight.size === 0) return null;
    const range = [...highlight][0];
    const rect = range.getBoundingClientRect();
    return { top: rect.top, bottom: rect.bottom, height: rect.height, viewport: window.innerHeight };
  })()`);
  check("scroll-to-result geometry places the hit inside the viewport", visible !== null && visible.bottom >= 0 && visible.top <= visible.viewport, JSON.stringify(visible));
  await pressKey("Enter", 8); // Shift+Enter -> previous match
  await sleep(300);
  check("Shift+Enter returns to the previous match", (await $text("#novel-search-count")) === `1/${EXPECTED_LANTERN_HITS}`, await $text("#novel-search-count"));
  await page.screenshot("novel-t53-search");
  await pressKey("Escape");
  await sleep(200);
  check("Escape closes search and clears highlights", await page.evaluate("document.querySelector('.novel-search').hidden && !CSS.highlights.get('novel-search')"));
  // Paginated search jumps between pages of the same chapter.
  await page.evaluate("window.__handle.setMode('paginated')");
  await sleep(600);
  await page.evaluate("window.__handle.goToPage(0)");
  const hitCount = await page.evaluate("window.__handle.search('lantern')");
  check("paginated in-chapter search finds the same hits", hitCount === EXPECTED_LANTERN_HITS, String(hitCount));
  await page.evaluate("window.__handle.goToPage(0); window.__handle.nextMatch(); window.__handle.nextMatch()");
  await sleep(300);
  check("paginated match navigation flips to the hit page", (await stateOf()).pageIdx > 0, String((await stateOf()).pageIdx));
  await page.evaluate("window.__handle.setMode('continuous')");
  await sleep(500);
}

async function phasePreferences() {
  await $click('[data-novel-action="settings"]');
  await page.waitFor("document.querySelector('#novel-settings').open === true", 5000, "settings sheet");
  await $click('[data-preset="sepia"]');
  await sleep(150);
  const sepia = await page.evaluate(`(() => ({
    preset: document.querySelector('.novel-reader').dataset.readingPreset,
    background: getComputedStyle(document.getElementById('novel-prose')).backgroundColor,
  }))()`);
  check("Reading Preset switch applies the Sepia surface tokens", sepia.preset === "sepia" && sepia.background === "rgb(244, 236, 216)", JSON.stringify(sepia));
  const prefsBefore = fixture.state.prefsPatches.length;
  await waitForNode(() => fixture.state.prefsPatches.length > prefsBefore, 6000, "debounced prefs PATCH");
  check("preset choice is persisted via PATCH /api/v1/prefs", fixture.state.prefsPatches.at(-1)?.reading_preset === "sepia", JSON.stringify(fixture.state.prefsPatches.at(-1)?.reading_preset));
  const setSlider = (id, value) => page.evaluate(`(() => {
    const input = document.getElementById(${JSON.stringify(id)});
    input.value = ${JSON.stringify(String(value))};
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new Event('change', { bubbles: true }));
    return true;
  })()`);
  await setSlider("novel-font-size", 24);
  await setSlider("novel-line-height", 1.9);
  await setSlider("novel-measure", 60);
  await page.evaluate(`(() => {
    const select = document.getElementById('novel-font-family');
    select.value = 'sans';
    select.dispatchEvent(new Event('change', { bubbles: true }));
    return true;
  })()`);
  await sleep(250);
  const typography = await page.evaluate(`(() => {
    const style = getComputedStyle(document.getElementById('novel-prose'));
    return { fontSize: style.fontSize, lineHeight: style.lineHeight, maxWidth: style.maxWidth, fontFamily: style.fontFamily };
  })()`);
  check("font-size control resizes the prose (24px)", typography.fontSize === "24px", typography.fontSize);
  check("line-height control updates the prose (1.9)", Math.abs(Number.parseFloat(typography.lineHeight) - 45.6) < 1.5, typography.lineHeight);
  check("measure control narrows the column (60ch)", typography.maxWidth !== "none" && Number.parseFloat(typography.maxWidth) > 0, typography.maxWidth);
  check("font family control selects the sans stack", /system-ui|Inter|sans-serif/i.test(typography.fontFamily), typography.fontFamily.slice(0, 60));
  const prefsAfter = fixture.state.prefsPatches.length;
  await waitForNode(() => fixture.state.prefsPatches.length > prefsAfter, 6000, "typography PATCH");
  const lastPrefs = fixture.state.prefsPatches.at(-1);
  check("typography prefs are persisted (font_size/line_height/measure)", lastPrefs?.reader?.font_size === 24 && lastPrefs.reader.line_height === 1.9 && lastPrefs.reader.measure === 60, JSON.stringify(lastPrefs?.reader));
  await page.screenshot("novel-t53-settings-sepia");
  await page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await page.evaluate("window.__handle.setMode('paginated')");
  await sleep(500);
  const reduced = await page.evaluate(`(() => ({
    matches: matchMedia('(prefers-reduced-motion: reduce)').matches,
    transition: getComputedStyle(document.getElementById('novel-prose')).transitionDuration,
  }))()`);
  check("reduced motion disables the page-flip transition", reduced.matches === true && /^0s/.test(reduced.transition), JSON.stringify(reduced));
  await page.send("Emulation.setEmulatedMedia", { features: [] });
  await page.evaluate("document.querySelector('#novel-settings').close(); window.__handle.setMode('continuous')");
  await sleep(500);
}

async function phaseOfflineCache() {
  const stats = await page.evaluate("window.__cache().stats()");
  check("TextCache cached the opened chapter", stats.chapters >= 1, `${stats.chapters} chapters`);
  check("TextCache prefetched [N+1, N+2] chapters", fixture.state.chapterGets.some((entry) => entry.chapter_idx === CHAPTER_IDX + 1) && fixture.state.chapterGets.some((entry) => entry.chapter_idx === CHAPTER_IDX + 2), fixture.state.chapterGets.map((entry) => entry.chapter_idx).join(","));
  check("TextCache kept stored bytes inside the 50 MiB budget", stats.sizeBytes > 0 && stats.sizeBytes <= stats.maxBytes);
  const anchor = { block_idx: 12, char_offset: 0, pct: (await blockMeta())[12].pct };
  // Simulated offline tab reopen: reload with the network unavailable.
  await page.evaluate("localStorage.setItem('novel-e2e-offline', '1'); true");
  await reloadHarness();
  await sleep(600);
  const offlineState = await stateOf();
  check("offline reopen reads the cached chapter from IndexedDB", offlineState !== null && offlineState.blockCount > 0, `${offlineState?.blockCount ?? 0} blocks`);
  check("offline reading is reported as cache-offline", /cache/i.test(offlineState.source) && offlineState.offline === true, `${offlineState.source} offline=${offlineState.offline}`);
  check("offline status is announced to the reader", /offline/i.test(await $text(".novel-status")), await $text(".novel-status"));
  await page.evaluate(`window.__handle.scrollToAnchor(${JSON.stringify(anchor)})`);
  await sleep(400);
  await waitForNode(async () => (await page.evaluate("window.__cache().pendingProgressCount()")) > 0, 8000, "offline progress queue");
  check("offline progress is queued in IndexedDB", (await page.evaluate("window.__cache().pendingProgressCount()")) >= 1, String(await page.evaluate("window.__cache().pendingProgressCount()")));
  await page.screenshot("novel-t53-offline");
  const replayBefore = fixture.state.progressPuts.length;
  await page.evaluate(`(() => {
    window.__netOnline = true;
    localStorage.removeItem('novel-e2e-offline');
    window.dispatchEvent(new Event('online'));
    return true;
  })()`);
  await waitForNode(() => fixture.state.progressPuts.length > replayBefore, 10000, "offline progress replay");
  await waitForNode(async () => (await page.evaluate("window.__cache().pendingProgressCount()")) === 0, 10000, "offline queue drained");
  const replayed = fixture.state.progressPuts.filter((entry) => entry.workId === WORK_ID && entry.body.chapter_idx === CHAPTER_IDX && entry.body.block_idx === anchor.block_idx);
  check("host-provided TextCache replay sends CSRF (X-Luthesca-CSRF) and correct work URL", replayed.length >= 1 && replayed.at(-1).csrfHeader === "e2e-csrf", JSON.stringify({ chapter: replayed.at(-1)?.body.chapter_idx, block: replayed.at(-1)?.body.block_idx, csrfHeader: replayed.at(-1)?.csrfHeader }));
  // Multi-work offline replay: a reader-owned TextCache must target each queued row's work.
  await page.evaluate("window.__novelHarness.init({ ownedCache: true, chapterIdx: 1 })");
  await sleep(300);
  const ownedAnchor = { block_idx: 6, char_offset: 0, pct: (await blockMeta())[6].pct };
  await page.evaluate(`window.__netOnline = false; window.__handle.scrollToAnchor(${JSON.stringify(ownedAnchor)}); true`);
  await waitForNode(async () => (await page.evaluate("window.__cache().pendingProgressCount()")) >= 1, 8000, "owned-cache progress queue");
  await page.evaluate(`window.__cache().enqueueProgress({ accountId: "acct-e2e", workId: "${SECOND_WORK_ID}", payload: { chapter_idx: 3, page_idx: 0, block_idx: 4, char_offset: 9, pct: 0.42, completed: false } })`);
  const multiBefore = fixture.state.progressPuts.length;
  await page.evaluate("window.__netOnline = true; window.dispatchEvent(new Event('online')); true");
  await waitForNode(() => fixture.state.progressPuts.length > multiBefore, 10000, "multi-work replay");
  await waitForNode(async () => (await page.evaluate("window.__cache().pendingProgressCount()")) === 0, 10000, "multi-work queue drained");
  const otherWork = fixture.state.progressPuts.filter((entry) => entry.workId === SECOND_WORK_ID);
  const mountedWork = fixture.state.progressPuts.filter((entry) => entry.workId === WORK_ID);
  check("multi-work offline replay targets each queued row's work (+ CSRF)", otherWork.length === 1 && otherWork[0].body.chapter_idx === 3 && otherWork[0].body.pct === 0.42 && otherWork[0].csrfHeader === "e2e-csrf" && !mountedWork.some((entry) => entry.body.chapter_idx === 3 && entry.body.pct === 0.42), JSON.stringify(otherWork.map((entry) => ({ work: entry.workId, chapter: entry.body.chapter_idx, csrf: entry.csrfHeader }))));
  // Uncached chapter while offline keeps the dedicated T5.1 message, not a generic network error.
  await page.evaluate(`window.__cache()?.clearAll().then(() => window.__cache()?.putWorkMetadata({ accountId: "acct-e2e", workId: "${WORK_ID}", metadata: { id: "${WORK_ID}", title: "The Lantern Sea", format: "epub", chapter_count: 4, chapters: [1,2,3,4].map((idx) => ({ idx, title: "Chapter " + idx })) } }))`);
  await page.evaluate("window.__netOnline = false; true");
  await page.evaluate("window.__novelHarness.init({ chapterIdx: 4 }).catch(() => true)");
  const offlineMiss = await page.evaluate(`(() => ({ status: document.querySelector('.novel-status')?.textContent ?? '', error: window.__novelHarness.error ?? '' }))()`);
  check("uncached offline chapter reports the dedicated not-cached message", /not cached yet and you are offline/i.test(offlineMiss.status + " " + offlineMiss.error), (offlineMiss.status || offlineMiss.error).slice(0, 110));
  await page.evaluate("window.__netOnline = true; window.__novelHarness.init({ chapterIdx: 1 }).catch(() => true)");
}

/* ------------------------------------------------------------------------- */
/* Runner                                                                    */
/* ------------------------------------------------------------------------- */
async function main() {
  await mkdir(SCREENSHOT_DIR, { recursive: true });
  await mkdir(PROFILE_DIR, { recursive: true });
  await mkdir(HOME_DIR, { recursive: true });
  await startFixtureServer();
  console.log(`fixture API: ${fixture.origin} (real-server E2E is PENDING-INTEGRATION)`);
  const { child, wsUrl } = launchChromium();
  chromeChild = child;
  client = await CdpSession.connect(await wsUrl);
  const { targetId } = await client.send("Target.createTarget", { url: "about:blank" });
  const attached = await client.send("Target.attachToTarget", { targetId, flatten: true });
  page = new PageDriver(client, attached.sessionId);
  for (const domain of ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"]) await page.send(domain, {});
  client.on("Runtime.exceptionThrown", (params) => {
    const text = params.exceptionDetails?.exception?.description ?? params.exceptionDetails?.text ?? "exception";
    pageErrors.push(text.split("\n")[0]);
  });
  client.on("Runtime.consoleAPICalled", (params) => {
    if (params.type !== "error") return;
    consoleErrors.push((params.args ?? []).map((arg) => arg.value ?? arg.description ?? "").join(" ").slice(0, 300));
  });
  client.on("Log.entryAdded", (params) => {
    const entry = params.entry ?? {};
    if (entry.level === "error") consoleErrors.push(`${entry.source ?? "log"}: ${entry.text ?? ""}`.slice(0, 300));
  });
  client.on("Network.responseReceived", (params) => {
    const response = params.response ?? {};
    if (response.status >= 500) networkFailures.push(`${response.status} ${response.url ?? ""}`);
  });
  client.on("Network.loadingFailed", (params) => {
    if (params.canceled || (params.errorText ?? "").includes("ERR_ABORTED")) return;
    networkFailures.push(`${params.errorText ?? "network failure"} ${params.requestId ?? ""}`);
  });
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await navigateHarness();
  await page.evaluate(HELPERS_EXPRESSION);
  await phaseContinuous();
  await phasePaginated();
  await phaseSearch();
  await phasePreferences();
  await phaseChapterEnvelope({ page, check, stateOf, sleep, chapters: CHAPTERS, workId: SECOND_WORK_ID, expectedTitle: "Second Lantern" });
  await phaseOfflineCache();
  await phaseBlankFrontMatter({ page, check, fixture, stateOf, waitForNode, sleep, $text, reloadHarness });
  await phaseNovelEdgePull({ page, check, evaluate: (expression) => page.evaluate(expression), sleep });
  check("fixture served work/chapter/progress/prefs API traffic", fixture.state.workGets.length > 0 && fixture.state.chapterGets.length > 0 && fixture.state.progressPuts.length > 0 && fixture.state.prefsPatches.length > 0, JSON.stringify({ work: fixture.state.workGets.length, chapters: fixture.state.chapterGets.length, progress: fixture.state.progressPuts.length, prefs: fixture.state.prefsPatches.length }));
  check("zero console errors", consoleErrors.length === 0, consoleErrors.slice(0, 4).join(" | "));
  check("zero page errors (uncaught exceptions)", pageErrors.length === 0, pageErrors.slice(0, 4).join(" | "));
  check("zero unexpected network failures", networkFailures.length === 0, networkFailures.slice(0, 4).join(" | "));
}

let watchdog = null;
try {
  const timeout = new Promise((_, reject) => {
    watchdog = setTimeout(() => reject(new Error("novel reader E2E timed out after 300s")), 300000);
  });
  await Promise.race([main(), timeout]);
} catch (error) {
  check("E2E driver completed without throwing", false, describeError(error));
} finally {
  if (watchdog) clearTimeout(watchdog);
  try { client?.close(); } catch { /* noop */ }
  if (chromeChild) {
    try { chromeChild.stderr?.destroy(); } catch { /* noop */ }
    try { chromeChild.kill("SIGTERM"); } catch { /* noop */ }
    await sleep(150);
    try { chromeChild.kill("SIGKILL"); } catch { /* noop */ }
  }
  try { await new Promise((resolve) => fixture.server.close(resolve)); } catch { /* noop */ }
  try { await rm(PROFILE_DIR, { recursive: true, force: true }); } catch { /* noop */ }
}

console.log("\n" + "=".repeat(72));
console.log(`novel reader E2E: ${results.length} checks · ${passed} passed · ${failed} failed`);
console.log(`screenshots: ${SCREENSHOT_DIR}`);
if (failed > 0) {
  console.error("\nFAILED CHECKS");
  for (const record of results.filter((entry) => !entry.ok)) console.error(`  ✗ ${record.name}${record.detail ? ` — ${record.detail}` : ""}`);
  console.log("RESULT: FAIL");
  process.exit(1);
}
console.log("RESULT: PASS (fixture; real-server E2E pending integration)");
process.exit(0);
