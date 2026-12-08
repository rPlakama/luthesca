#!/usr/bin/env node
/**
 * Current-state fault probe for the Luthesca reflowable (text) reader.
 *
 * Runs the REAL web app (web/index.html + app shell + history router) against
 * the REAL Axum server (scripts/ui-audit/demo.sh catalog) in headless Chromium
 * over CDP, and records:
 *
 *   A. resume/position persistence: window.scrollTo call order, PUT/POST
 *      /api/v1/progress payloads, server reading_progress/read_history before
 *      vs after reopening a book (desktop 1440x900 + mobile 390x844);
 *   B. pagination geometry: page-window rect vs appbar/bottom-nav/visual
 *      viewport, document scrollability in paginated mode, mode toggle while
 *      scrolled, line-box clipping at page boundaries (DOM measurement),
 *      touch-swipe no-op, mode persistence across reload;
 *   C. chapter-relative pct vs History view display, continue-link/chapter
 *      restore, SPA URL state (replaceState drops anchor) and browser
 *      back/forward position behaviour.
 *
 * Analysis-only: reads the app, writes only repro/probe_reader_cdp*.json|png.
 *
 * Usage (inside nix develop so CHROME_BIN exists):
 *   BASE_URL=http://127.0.0.1:8911 \
 *   WORK_ID=<long txt work id> \
 *   node docs/epub-reader-analysis/repro/probe_reader_cdp.mjs
 */

import { spawn } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CdpSession, PageDriver, sleep } from "../../../web/tests/audit-support.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..", "..");
const RUN_DIR = path.join(REPO_ROOT, ".nix-state", "reader-analysis");
const PROFILE_DIR = path.join(RUN_DIR, "chrome-profile-cdp");
const HOME_DIR = path.join(RUN_DIR, "chrome-home-cdp");
const CHROME_BIN = process.env.CHROME_BIN ?? "";
const BASE = process.env.BASE_URL ?? "http://127.0.0.1:8911";
const WORK_ID = process.env.WORK_ID ?? "";
const ADMIN_USER = process.env.ADMIN_USER ?? "admin";
const ADMIN_PASS = process.env.ADMIN_PASSWORD ?? "luthesca-dev";
const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };

if (!CHROME_BIN) throw new Error("CHROME_BIN is not set — run inside `nix develop`");
if (!WORK_ID) throw new Error("WORK_ID is required");

const results = { meta: {}, phases: {}, checks: [] };
const errors = [];
function record(area, name, data) { (results.phases[area] ??= {})[name] = data; }
function check(id, ok, detail) {
  results.checks.push({ id, ok: Boolean(ok), detail });
  console.log(`${ok ? "PASS" : "FAIL"}  ${id}${detail ? ` — ${typeof detail === "string" ? detail : JSON.stringify(detail)}` : ""}`);
}

/* ------------------------------------------------------------------------- */
/* Chromium                                                                    */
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
    child.once("exit", (code) => { clearTimeout(timer); reject(new Error(`Chromium exited before DevTools was ready (code ${code}).`)); });
    child.once("error", (error) => { clearTimeout(timer); reject(error); });
  });
  return { child, wsUrl };
}

/* ------------------------------------------------------------------------- */
/* API helpers executed INSIDE the browser page (same session as the app)     */
/* ------------------------------------------------------------------------- */
async function pageApi(method, pathname, body) {
  return page.evaluate(`(async () => {
    const me = await (await fetch("/api/v1/auth/me")).json();
    const csrf = me?.csrf_token ?? "";
    const response = await fetch(${JSON.stringify("/api/v1")} + ${JSON.stringify(pathname)}, {
      method: ${JSON.stringify(method)},
      headers: { "content-type": "application/json", "x-luthesca-csrf": csrf },
      body: ${body === undefined ? "undefined" : `JSON.stringify(${JSON.stringify(body)})`},
    });
    const text = await response.text();
    let payload = null;
    try { payload = JSON.parse(text); } catch { payload = text; }
    return { status: response.status, payload };
  })()`);
}
const seedProgress = (body) => pageApi("PUT", `/progress/${encodeURIComponent(WORK_ID)}`, body);
const getProgress = async () => (await pageApi("GET", `/works/${encodeURIComponent(WORK_ID)}`)).payload?.work?.progress ?? null;
const getHistory = async () => (await pageApi("GET", "/history?limit=10")).payload?.history ?? [];

/* ------------------------------------------------------------------------- */
/* Page-side instrumentation installed before every document                 */
/* ------------------------------------------------------------------------- */
function installProbe() {
  const rec = { scrollCalls: [], fetches: [], beacons: [], nav: [] };
  window.__probe = rec;
  const safeParse = (body) => {
    try { return typeof body === "string" ? JSON.parse(body) : (body instanceof Blob ? "<blob>" : String(body)); }
    catch { return String(body); }
  };
  const describe = () => (new Error()).stack.split("\n").slice(2, 5).map((line) => line.trim()).join(" <= ");
  const originalScrollTo = window.scrollTo.bind(window);
  window.scrollTo = function scrollTo(...args) {
    const first = args[0];
    const top = first && typeof first === "object" ? first.top : (typeof first === "number" ? args[1] : null);
    rec.scrollCalls.push({ t: Math.round(performance.now()), top, left: first && typeof first === "object" ? first.left : first, stack: describe() });
    return originalScrollTo.apply(null, args);
  };
  const originalFetch = window.fetch.bind(window);
  window.fetch = function probeFetch(input, init) {
    const url = typeof input === "string" ? input : (input?.url ?? String(input));
    const method = String(init?.method ?? input?.method ?? "GET").toUpperCase();
    let entry = null;
    if (/\/api\/v1\/(progress|prefs|history)/.test(url)) {
      entry = { t: Math.round(performance.now()), method, url: url.replace(location.origin, ""), body: safeParse(init?.body ?? null) };
      rec.fetches.push(entry);
    }
    const promise = originalFetch(input, init);
    if (entry) promise.then((response) => { entry.status = response.status; entry.doneAt = Math.round(performance.now()); }, (error) => { entry.error = String(error); });
    return promise;
  };
  if (typeof navigator.sendBeacon === "function") {
    const originalBeacon = navigator.sendBeacon.bind(navigator);
    navigator.sendBeacon = function probeBeacon(url, data) {
      rec.beacons.push({ t: Math.round(performance.now()), url: String(url).replace(location.origin, ""), kind: data instanceof Blob ? `blob:${data.size}B` : String(data).slice(0, 200) });
      return originalBeacon(url, data);
    };
  }
  const wrapHistory = (name) => {
    const original = history[name].bind(history);
    history[name] = function probeHistory(state, title, url) {
      rec.nav.push({ t: Math.round(performance.now()), kind: name, target: url === undefined ? null : String(url), href: location.pathname + location.search });
      return original(state, title, url);
    };
  };
  wrapHistory("pushState");
  wrapHistory("replaceState");
}
const PROBE_EXPRESSION = `(${installProbe.toString()})()`;

/* ------------------------------------------------------------------------- */
/* Page helpers                                                              */
/* ------------------------------------------------------------------------- */
let client = null;
let chromeChild = null;
let page = null;

async function setViewport({ width, height }, mobile) {
  await page.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile, screenWidth: width, screenHeight: height });
  await page.send("Emulation.setTouchEmulationEnabled", { enabled: mobile, maxTouchPoints: mobile ? 5 : 1 });
  await sleep(300);
}

async function openPath(pathname, waitMs = 3200, expectReader = true) {
  await page.send("Page.navigate", { url: `${BASE}${pathname}` });
  await page.waitFor("!!window.__probe", 20000, "probe bootstrap");
  if (expectReader) {
    await page.waitFor("!!document.querySelector('.novel-reader')", 20000, "reader");
    await page.waitFor("document.querySelectorAll('.novel-block').length > 0", 20000, "novel blocks");
  } else {
    await page.waitFor("!!document.querySelector('.view-root .view')", 20000, "view root");
  }
  await sleep(waitMs);
}

async function browserLogin() {
  await page.send("Page.navigate", { url: `${BASE}/login` });
  await page.waitFor("!!window.__probe", 20000, "probe bootstrap");
  await sleep(400);
  const outcome = await page.evaluate(`(async () => {
    const response = await fetch("/api/v1/auth/login", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ username: ${JSON.stringify(ADMIN_USER)}, password: ${JSON.stringify(ADMIN_PASS)} }),
    });
    return { status: response.status, ok: response.ok };
  })()`);
  await sleep(200);
  return outcome;
}

async function snapshot(extra = "") {
  return page.evaluate(`(() => {
    const rect = (selector) => {
      const element = document.querySelector(selector);
      if (!element) return null;
      const box = element.getBoundingClientRect();
      return { top: +box.top.toFixed(1), bottom: +box.bottom.toFixed(1), left: +box.left.toFixed(1), right: +box.right.toFixed(1), width: +box.width.toFixed(1), height: +box.height.toFixed(1) };
    };
    const probe = window.__probe ?? { scrollCalls: [], fetches: [], beacons: [], nav: [] };
    return {
      url: location.pathname + location.search,
      scrollY: +window.scrollY.toFixed(1),
      innerHeight: window.innerHeight,
      innerWidth: window.innerWidth,
      docHeight: document.documentElement.scrollHeight,
      docClientHeight: document.documentElement.clientHeight,
      readerMode: document.querySelector(".novel-reader")?.dataset.mode ?? null,
      stageClass: document.querySelector(".novel-stage")?.className ?? null,
      hudPage: document.querySelector("#novel-page-label")?.textContent ?? null,
      hudPercent: document.querySelector("#novel-percent")?.textContent ?? null,
      proseTransform: document.getElementById("novel-prose")?.style.transform ?? "",
      rects: {
        appbar: rect(".app-shell__appbar"),
        bottomNav: rect(".app-shell__bottom-nav"),
        readerChrome: rect(".novel-reader__chrome"),
        stage: rect(".novel-stage"),
        hud: rect(".novel-hud"),
        mount: rect(".reader-mount--text"),
        prose: rect("#novel-prose"),
        modeButton: rect('[data-novel-action="mode"]'),
      },
      scrollCalls: probe.scrollCalls.slice(-14),
      fetches: probe.fetches.slice(-14),
      beacons: probe.beacons.slice(-6),
      nav: probe.nav.slice(-6),
      ${extra}
    };
  })()`);
}

/** DOM line-box clipping analysis at every flipped page boundary. */
const CLIP_EXPRESSION = `(() => {
  const stage = document.querySelector(".novel-stage");
  const prose = document.getElementById("novel-prose");
  if (!stage || !prose) return { error: "no stage" };
  const previousTransition = prose.style.transition;
  prose.style.transition = "none";
  const viewport = stage.clientHeight;
  const label = document.querySelector("#novel-page-label")?.textContent ?? "";
  const match = /(\\d+)\\s*\\/\\s*(\\d+)/.exec(label);
  const pageCount = match ? Number(match[2]) : 1;
  const style = getComputedStyle(prose);
  const lineHeight = parseFloat(style.lineHeight);
  const originalTransform = prose.style.transform;
  const out = { viewport, pageCount, lineHeight, fontPx: parseFloat(style.fontSize), paragraphSpacing: style.getPropertyValue("--reading-paragraph-spacing"), pages: [], clippedTopBoundaries: 0, clippedBottomBoundaries: 0, totalPagesSampled: 0 };
  const limit = Math.min(pageCount, 40);
  for (let index = 0; index < limit; index += 1) {
    prose.style.transform = "translate3d(0, " + (-index * viewport) + "px, 0)";
    void prose.offsetHeight;
    const stageRect = stage.getBoundingClientRect();
    const topEdge = stageRect.top;
    const bottomEdge = stageRect.top + viewport;
    const hits = { top: [], bottom: [] };
    const walker = document.createTreeWalker(prose, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node) {
      if (node.textContent.trim()) {
        const range = document.createRange();
        range.selectNodeContents(node);
        for (const box of range.getClientRects()) {
          if (box.height <= 0) continue;
          if (box.top < topEdge - 0.5 && box.bottom > topEdge + 0.5) hits.top.push({ cut: +(topEdge - box.top).toFixed(2), lineHeight: +box.height.toFixed(2), text: node.textContent.trim().slice(0, 38) });
          if (box.top < bottomEdge - 0.5 && box.bottom > bottomEdge + 0.5) hits.bottom.push({ cut: +(box.bottom - bottomEdge).toFixed(2), lineHeight: +box.height.toFixed(2), text: node.textContent.trim().slice(0, 38) });
        }
      }
      node = walker.nextNode();
    }
    if (index > 0 && hits.top.length > 0) out.clippedTopBoundaries += 1;
    if (index < pageCount - 1 && hits.bottom.length > 0) out.clippedBottomBoundaries += 1;
    out.pages.push({ page: index, top: hits.top.slice(0, 2), bottom: hits.bottom.slice(0, 2) });
    out.totalPagesSampled += 1;
  }
  prose.style.transform = originalTransform;
  prose.style.transition = previousTransition;
  return out;
})()`;

async function screenshot(name) {
  try {
    const { data } = await page.send("Page.captureScreenshot", { format: "png", fromSurface: true });
    const file = path.join(HERE, `${name}.png`);
    await writeFile(file, Buffer.from(data, "base64"));
    return file;
  } catch (error) {
    return `screenshot failed: ${error.message}`;
  }
}

async function touchSwipe(fromX, fromY, toX, toY, steps = 6) {
  await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: fromX, y: fromY, radiusX: 4, radiusY: 4, force: 1 }] });
  for (let step = 1; step <= steps; step += 1) {
    await page.send("Input.dispatchTouchEvent", {
      type: "touchMove",
      touchPoints: [{ x: Math.round(fromX + ((toX - fromX) * step) / steps), y: Math.round(fromY + ((toY - fromY) * step) / steps), radiusX: 4, radiusY: 4, force: 1 }],
    });
    await sleep(16);
  }
  await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await sleep(400);
}

/* ------------------------------------------------------------------------- */
/* Phase A — resume / position persistence                                   */
/* ------------------------------------------------------------------------- */
async function park() {
  await openPath("/history", 900, false);
  await sleep(1500);
}

async function phaseResume(label, viewport, mobile) {
  await setViewport(viewport, mobile);
  await park();
  const seeded = await seedProgress({ chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0.72, completed: false });
  const historyBefore = await getHistory();
  await openPath(`/reader/${encodeURIComponent(WORK_ID)}`);
  const first = await snapshot();
  await sleep(1600);
  const later = await snapshot();
  const progressAfter = await getProgress();
  const historyAfter = (await getHistory()).find((entry) => entry.work_id === WORK_ID) ?? null;
  const putBodies = [...first.fetches, ...later.fetches].filter((entry) => entry.method === "PUT" && entry.url.includes("/progress/")).map((entry) => entry.body);
  const postBodies = [...first.fetches, ...later.fetches].filter((entry) => entry.method === "POST" && entry.url.includes("/progress/")).map((entry) => entry.body);
  const data = {
    viewport, seededStatus: seeded.status, seeded, first: { scrollY: first.scrollY, readerMode: first.readerMode, hudPage: first.hudPage, hudPercent: first.hudPercent, rects: first.rects, scrollCalls: first.scrollCalls },
    later: { scrollY: later.scrollY, hudPercent: later.hudPercent, hudPage: later.hudPage, fetches: later.fetches, beacons: later.beacons },
    progressAfter, historyBefore: historyBefore.find((entry) => entry.work_id === WORK_ID) ?? null, historyAfter,
    putBodies, postBodies,
  };
  record("resume", label, data);
  const allScrollCalls = [...first.scrollCalls, ...later.scrollCalls];
  const restoredCall = allScrollCalls.find((call) => typeof call.top === "number" && call.top > 300);
  const zeroCall = allScrollCalls.find((call) => call.top === 0 && (!restoredCall || call.t >= restoredCall.t));
  const overwritten = progressAfter && Number(progressAfter.pct) < 0.05 && Number(progressAfter.block_idx) <= 1;
  check(`A-${label}: restoring scrollTo(target>400) ran before framework scrollTo(0)`, Boolean(restoredCall) && Boolean(zeroCall) && zeroCall.t >= restoredCall.t,
    `calls=${JSON.stringify(allScrollCalls.map((call) => ({ top: call.top, t: call.t, stack: call.stack.slice(0, 110) })))}`);
  check(`A-${label}: server progress after reopen regressed to chapter start (pct≈0, block 0)`, overwritten,
    `saved pct=0.72 block=0 -> after pct=${progressAfter?.pct} block=${progressAfter?.block_idx}`);
  const lastPut = putBodies.at(-1);
  check(`A-${label}: last progress write after reopen carries the top-of-chapter anchor (not 0.72)`, Boolean(lastPut) && Number(lastPut.pct) < 0.05 && Number(lastPut.block_idx) <= 1,
    JSON.stringify(lastPut));
  check(`A-${label}: window.scrollY after mount is 0 (restored position destroyed)`, first.scrollY === 0, `scrollY=${first.scrollY}`);
  await screenshot(`probe-${label}-reopen`);
  return data;
}

/* ------------------------------------------------------------------------- */
/* Phase B — pagination geometry, line clipping, mode toggle, touch, reload  */
/* ------------------------------------------------------------------------- */
async function phasePaginated(label, viewport, mobile) {
  await setViewport(viewport, mobile);
  await park();
  await seedProgress({ chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0.6, completed: false });
  await openPath(`/reader/${encodeURIComponent(WORK_ID)}`, 2600);
  const continuous = await snapshot();
  await page.evaluate("window.scrollTo({ top: 2600, left: 0, behavior: 'instant' }); true");
  await sleep(1300);
  const scrolled = await snapshot();
  const progressBeforeToggle = await getProgress();
  // Toggle via the floating HUD button exactly like a mobile user would.
  const clicked = await page.evaluate(`(() => { const button = document.querySelector('[data-novel-action="mode"]'); if (!button) return false; button.click(); return true; })()`);
  await sleep(1100);
  const paged = await snapshot();
  const clip = await page.evaluate(CLIP_EXPRESSION);
  const fitStage = await page.evaluate(`(() => {
    const stage = document.querySelector(".novel-stage");
    const appbar = document.querySelector(".app-shell__appbar");
    const bottomNav = document.querySelector(".app-shell__bottom-nav");
    const stageRect = stage.getBoundingClientRect();
    const appbarRect = appbar?.getBoundingClientRect() ?? null;
    const navRect = bottomNav?.getBoundingClientRect() ?? null;
    const top = stageRect.top, bottom = stageRect.bottom;
    const viewportTop = 0, viewportBottom = window.innerHeight;
    const usableTop = appbarRect ? appbarRect.bottom : 0;
    const usableBottom = navRect ? navRect.top : window.innerHeight;
    return {
      scrollY: window.scrollY,
      innerHeight: window.innerHeight,
      appbarBottom: appbarRect ? +appbarRect.bottom.toFixed(1) : null,
      bottomNavTop: navRect ? +navRect.top.toFixed(1) : null,
      stage: { top: +top.toFixed(1), bottom: +bottom.toFixed(1), height: +stageRect.height.toFixed(1) },
      visibleViewportPx: +Math.max(0, Math.min(bottom, viewportBottom) - Math.max(top, viewportTop)).toFixed(1),
      visibleBetweenChromePx: +Math.max(0, Math.min(bottom, usableBottom) - Math.max(top, usableTop)).toFixed(1),
      hiddenUnderBottomNavPx: +Math.max(0, bottom - usableBottom).toFixed(1),
      hiddenUnderAppbarPx: +Math.max(0, usableTop - top).toFixed(1),
      documentScrollable: document.documentElement.scrollHeight > document.documentElement.clientHeight + 1,
      documentScrollHeight: document.documentElement.scrollHeight,
      docClientHeight: document.documentElement.clientHeight,
      maxDocumentScrollY: document.documentElement.scrollHeight - window.innerHeight,
    };
  })()`);
  await screenshot(`probe-${label}-paged-while-scrolled`);
  // Move the document so the page window is visible, as a mobile user must.
  const fitted = await page.evaluate(`(() => {
    const stage = document.querySelector(".novel-stage");
    const hud = document.querySelector(".novel-hud");
    const stageRect = stage.getBoundingClientRect();
    const target = Math.round(window.scrollY + stageRect.top - (document.querySelector(".app-shell__appbar")?.getBoundingClientRect().bottom ?? 0));
    window.scrollTo({ top: Math.max(0, target), left: 0, behavior: "instant" });
    return { target, scrollY: window.scrollY };
  })()`);
  await sleep(500);
  const fittedSnap = await snapshot();
  const fittedGeometry = await page.evaluate(`(() => {
    const stage = document.querySelector(".novel-stage");
    const appbar = document.querySelector(".app-shell__appbar");
    const nav = document.querySelector(".app-shell__bottom-nav");
    const stageRect = stage.getBoundingClientRect();
    const top = stageRect.top, bottom = stageRect.bottom;
    const usableTop = appbar ? appbar.getBoundingClientRect().bottom : 0;
    const usableBottom = nav ? nav.getBoundingClientRect().top : window.innerHeight;
    return {
      scrollY: window.scrollY,
      stage: { top: +top.toFixed(1), bottom: +bottom.toFixed(1), height: +stageRect.height.toFixed(1) },
      visibleBetweenChromePx: +Math.max(0, Math.min(bottom, usableBottom) - Math.max(top, usableTop)).toFixed(1),
      hiddenUnderBottomNavPx: +Math.max(0, bottom - usableBottom).toFixed(1),
      hiddenUnderAppbarPx: +Math.max(0, usableTop - top).toFixed(1),
      maxDocumentScrollY: document.documentElement.scrollHeight - window.innerHeight,
      hitMaxScroll: Math.abs(window.scrollY - (document.documentElement.scrollHeight - window.innerHeight)) < 2,
    };
  })()`);
  await screenshot(`probe-${label}-paged-fitted`);
  // Touch swipe on the prose: mobile users expect page turns; record whether anything happens.
  const beforeSwipe = await snapshot();
  await touchSwipe(320, 620, 70, 620);
  const afterSwipe = await snapshot();
  // Keyboard ArrowRight is the documented desktop page turn.
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", key: "ArrowRight", code: "ArrowRight", windowsVirtualKeyCode: 39, nativeVirtualKeyCode: 39 });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: "ArrowRight", code: "ArrowRight", windowsVirtualKeyCode: 39, nativeVirtualKeyCode: 39 });
  await sleep(600);
  const afterKey = await snapshot();
  // Mode persistence across a full reload.
  await page.send("Page.reload", { ignoreCache: false });
  await page.waitFor("!!window.__probe", 20000, "probe after reload");
  await page.waitFor("!!document.querySelector('.novel-reader')", 20000, "reader after reload");
  await page.waitFor("document.querySelectorAll('.novel-block').length > 0", 20000, "blocks after reload");
  await sleep(2200);
  const afterReload = await snapshot();
  const data = {
    viewport, mobile, clicked, continuous: { scrollY: continuous.scrollY, stageClass: continuous.stageClass, mode: continuous.readerMode },
    scrolled: { scrollY: scrolled.scrollY, mode: scrolled.readerMode, hudPercent: scrolled.hudPercent, progressBeforeToggle },
    paged: { scrollY: paged.scrollY, mode: paged.readerMode, stageClass: paged.stageClass, hudPage: paged.hudPage, proseTransform: paged.proseTransform, rects: paged.rects, docHeight: paged.docHeight },
    clip, fitStage, fitted, fittedSnap: { scrollY: fittedSnap.scrollY, rects: fittedSnap.rects }, fittedGeometry,
    touch: { beforePage: beforeSwipe.hudPage, afterPage: afterSwipe.hudPage, pageChanged: beforeSwipe.hudPage !== afterSwipe.hudPage, scrollYBefore: beforeSwipe.scrollY, scrollYAfter: afterSwipe.scrollY },
    keyboard: { beforePage: afterSwipe.hudPage, afterPage: afterKey.hudPage, pageChanged: afterSwipe.hudPage !== afterKey.hudPage },
    reload: { mode: afterReload.readerMode, stageClass: afterReload.stageClass, hudPage: afterReload.hudPage, url: afterReload.url },
  };
  record("pagination", label, data);
  check(`B-${label}: HUD toggle exposes the fixed page window`, String(outOr(paged.stageClass)).includes("novel-stage--paged"), paged.stageClass);
  check(`B-${label}: mode toggle while scrolled deep leaves the page window scrolled out under the appbar`, paged.rects.stage !== null && paged.rects.appbar !== null && paged.rects.stage.top < paged.rects.appbar.bottom, `scrollY before=${scrolled.scrollY} -> after toggle=${paged.scrollY} (document re-clamp), stage.top=${paged.rects.stage?.top} appbar.bottom=${paged.rects.appbar?.bottom}`);
  check(`B-${label}: page window taller than the chrome-free visual viewport (hidden px > 0)`, (fitStage.hiddenUnderBottomNavPx + fitStage.hiddenUnderAppbarPx + (fitStage.visibleViewportPx < fitStage.stage.height ? fitStage.stage.height - fitStage.visibleViewportPx : 0)) > 0,
    `stage=${fitStage.stage.height}px visible=${fitStage.visibleViewportPx}px under-nav=${fitStage.hiddenUnderBottomNavPx}px under-appbar=${fitStage.hiddenUnderAppbarPx}px`);
  check(`B-${label}: document still scrolls in paginated mode`, fitStage.documentScrollable === true,
    `scrollHeight=${fitStage.documentScrollHeight} clientHeight=${fitStage.docClientHeight}`);
  check(`B-${label}: page boundaries cut text lines (clipped line count > 0)`, (clip.clippedTopBoundaries ?? 0) > 0,
    `${clip.clippedTopBoundaries}/${clip.totalPagesSampled} top boundaries, ${clip.clippedBottomBoundaries} bottom, lineHeight=${clip.lineHeight}px viewport=${clip.viewport}px first=${JSON.stringify(clip.pages?.find((entry) => entry.top.length)?.top?.[0] ?? null)}`);
  check(`B-${label}: touch swipe does not turn the page`, data.touch.pageChanged === false, `page ${data.touch.beforePage} -> ${data.touch.afterPage}`);
  check(`B-${label}: keyboard ArrowRight turns the page (only HUD/keys work)`, data.keyboard.pageChanged === true, `page ${data.keyboard.beforePage} -> ${data.keyboard.afterPage}`);
  check(`B-${label}: reader mode does not survive reload (never persisted)`, afterReload.readerMode === "continuous", `mode after reload=${afterReload.readerMode}`);
  return data;
}

function outOr(value) { return value ?? ""; }

/* ------------------------------------------------------------------------- */
/* Phase C — pct semantics, History view, continue link, back/forward        */
/* ------------------------------------------------------------------------- */
async function phaseHistory() {
  await setViewport(DESKTOP, false);
  await park();
  const seeded = await seedProgress({ chapter_idx: 2, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0.75, completed: false });
  const progress = await getProgress();
  const history = await getHistory();
  const entry = history.find((item) => item.work_id === WORK_ID) ?? null;
  await page.send("Page.reload", { ignoreCache: false });
  await page.waitFor("!!window.__probe", 20000, "probe after history reload");
  await page.waitFor("!!document.querySelector('.view-root .view')", 20000, "history view");
  await sleep(1500);
  const historyView = await page.evaluate(`(() => {
    const rows = [...document.querySelectorAll(".settings-card")];
    const first = rows[0] ?? null;
    const bar = first?.querySelector(".progress-linear");
    const link = first?.querySelector("a");
    const actions = first ? [...first.querySelectorAll("button")].map((button) => button.textContent.trim()) : [];
    return {
      rowCount: rows.length,
      firstTitle: link?.textContent?.trim() ?? null,
      firstHref: link?.getAttribute("href") ?? null,
      progressValue: bar?.getAttribute("aria-valuenow") ?? null,
      actions,
      continueLabel: actions.find((label) => /Continue/.test(label)) ?? null,
      bodyText: first ? first.textContent.replace(/\\s+/g, " ").trim().slice(0, 220) : null,
    };
  })()`);
  await screenshot("probe-history-view");
  // Continue from the History view: only ?chapter= is carried in the URL.
  const continueHref = `/reader/${encodeURIComponent(WORK_ID)}?chapter=${entry?.chapter_idx ?? 1}`;
  await openPath(continueHref, 2800);
  const continued = await snapshot();
  const progressAfterContinue = await getProgress();
  // Browser back to History, then forward: position must not be restored.
  await page.evaluate("history.back(); true");
  await sleep(1600);
  const afterBack = await snapshot();
  await page.evaluate("history.forward(); true");
  await sleep(3000);
  const afterForward = await snapshot();
  const progressAfterForward = await getProgress();
  const data = {
    seededStatus: seeded.status, progress, entry, historyView, continueHref,
    continued: { url: continued.url, scrollY: continued.scrollY, hudPercent: continued.hudPercent, scrollCalls: continued.scrollCalls, nav: continued.nav, fetches: continued.fetches },
    progressAfterContinue,
    afterBack: { url: afterBack.url, hasHistoryView: await page.evaluate("!!document.querySelector('.settings-card') || !!document.querySelector('.page-title')") },
    afterForward: { url: afterForward.url, scrollY: afterForward.scrollY, hudPercent: afterForward.hudPercent, readerMode: afterForward.readerMode },
    progressAfterForward,
    continueLabel: historyView.continueLabel,
    chapterRelativeMath: {
      pctStored: entry?.pct, workChapterCount: entry?.work?.chapter_count,
      wholeWorkProgress: entry && entry.work?.chapter_count ? (entry.chapter_idx - 1 + entry.pct) / entry.work.chapter_count : null,
      historyBarPercent: historyView.progressValue,
    },
  };
  record("history", "phase", data);
  check("C: stored pct is chapter-relative but History bar renders it as whole-work progress",
    Number(entry?.pct) > 0.7 && Number(historyView.progressValue) > 70 && data.chapterRelativeMath.wholeWorkProgress < 0.5,
    `stored pct=${entry?.pct} chapter=${entry?.chapter_idx}/${entry?.work?.chapter_count} bar=${historyView.progressValue}% true whole-work≈${(data.chapterRelativeMath.wholeWorkProgress * 100).toFixed(1)}%`);
  check("C: History continue link carries only ?chapter= (no anchor/mode/page)", !/block|pct|anchor|mode|page=/.test(data.continueHref), data.continueHref);
  check("C: continuing from History lands at the chapter top after reopen (position lost)", Number(progressAfterContinue?.pct) < 0.05,
    `pct before=0.75 after=${progressAfterContinue?.pct}`);
  check("C: browser forward returns to the reader but at the top (scroll position not restored)", afterForward.scrollY === 0,
    `scrollY=${afterForward.scrollY} url=${afterForward.url}`);
  return data;
}

/* ------------------------------------------------------------------------- */
/* Runner                                                                    */
/* ------------------------------------------------------------------------- */
async function main() {
  await mkdir(HERE, { recursive: true });
  await mkdir(RUN_DIR, { recursive: true });
  await mkdir(PROFILE_DIR, { recursive: true });
  await mkdir(HOME_DIR, { recursive: true });
  const { child, wsUrl } = launchChromium();
  chromeChild = child;
  client = await CdpSession.connect(await wsUrl);
  const { targetId } = await client.send("Target.createTarget", { url: "about:blank" });
  const attached = await client.send("Target.attachToTarget", { targetId, flatten: true });
  page = new PageDriver(client, attached.sessionId);
  for (const domain of ["Page.enable", "Runtime.enable", "Log.enable"]) await page.send(domain, {});
  client.on("Runtime.exceptionThrown", (params) => errors.push(params.exceptionDetails?.exception?.description?.split("\n")[0] ?? params.exceptionDetails?.text ?? "exception"));
  await page.send("Page.addScriptToEvaluateOnNewDocument", { source: PROBE_EXPRESSION });
  const login = await browserLogin();
  console.log(`browser login: ${JSON.stringify(login)}`);
  const work = (await pageApi("GET", `/works/${encodeURIComponent(WORK_ID)}`)).payload?.work ?? {};
  results.meta = {
    startedAt: new Date().toISOString(), baseUrl: BASE, workId: WORK_ID, workTitle: work.title, format: work.format,
    renderPipeline: work.render_pipeline, chapterCount: work.chapter_count,
    chapters: (work.chapters ?? []).map((chapter) => ({ idx: chapter.idx, title: chapter.title, wordCount: chapter.word_count })),
  };
  try {
    await phaseResume("desktop", DESKTOP, false);
    await phaseResume("mobile", MOBILE, true);
    await phasePaginated("mobile", MOBILE, true);
    await phasePaginated("desktop", DESKTOP, false);
    await phaseHistory();
  } finally {
    results.meta.finishedAt = new Date().toISOString();
    results.meta.pageErrors = errors.slice(0, 10);
    const ok = results.checks.filter((entry) => entry.ok).length;
    results.meta.summary = `${ok}/${results.checks.length} checks passed`;
    await writeFile(path.join(HERE, "probe_reader_cdp.json"), JSON.stringify(results, null, 2));
    console.log(`\n${results.meta.summary}`);
    console.log(`results -> ${path.join(HERE, "probe_reader_cdp.json")}`);
    if (client) client.close();
    if (chromeChild) { try { chromeChild.kill("SIGTERM"); } catch { /* already gone */ } }
  }
}

main().catch(async (error) => {
  console.error("PROBE ERROR", error?.stack ?? error);
  try { await writeFile(path.join(HERE, "probe_reader_cdp.error.json"), JSON.stringify({ error: String(error?.stack ?? error), results }, null, 2)); } catch { /* ignore */ }
  if (client) client.close();
  if (chromeChild) { try { chromeChild.kill("SIGTERM"); } catch { /* ignore */ } }
  process.exitCode = 1;
});
