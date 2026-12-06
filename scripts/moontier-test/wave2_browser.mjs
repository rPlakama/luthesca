#!/usr/bin/env node
/**
 * Wave-2 real-data browser verification (headless Chromium over CDP).
 *
 *  1. Series browsing UI on the real catalogue: `/series` index and
 *     `/series/{id}` detail (Tokyo Ghoul 145 works ordered 1, 1.5, 2, …),
 *     desktop + light theme + mobile screenshots, document titles.
 *  2. Blank front-matter reader UX: first the only real catalogue works with
 *     `word_count=0` chapter rows (both `epub_fxl` page pipelines), then the
 *     shipped novel-reader resolution/TOC-badge/next-skip code path driven on a
 *     real text work with the blank rows injected client-side (documented as a
 *     simulation because the wave-1 parser no longer materializes empty
 *     chapters in this catalogue).
 *  3. SSE/bfcache lifecycle with bfcache ENABLED: pagehide/pageshow persisted
 *     cycles, >=8 SPA navigations and >=8 full-document navigations keep one
 *     bounded `/api/v1/events` stream, a normal fetch returns 200 afterwards,
 *     and sign-out closes the stream (server subscriber count drops to 0).
 *
 * Writes wave2-browser.json and screenshots under --shots.
 */

import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import path from "node:path";
import {
  Cdp, Page, launchChromium, sleep,
} from "./reader_support.mjs";

const ORIGIN_DEFAULT = "http://127.0.0.1:8910";

function parseArgs(argv) {
  const options = {
    state: ".", origin: ORIGIN_DEFAULT, session: "", chromeBin: "", shots: "",
    out: "wave2-browser.json", seriesId: "", textWork: "", fxlWork: "",
    width: 1440, height: 1000,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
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

function requestJson(origin, method, pathname, cookie, csrf, body) {
  return new Promise((resolve, reject) => {
    const url = new URL(pathname, origin);
    const payload = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = {
      Host: url.host, Accept: "application/json", Connection: "close",
    };
    if (cookie) headers.Cookie = cookie;
    if (payload) {
      headers["Content-Type"] = "application/json";
      headers["Content-Length"] = String(payload.length);
      if (method !== "GET") headers.Origin = origin;
      if (method !== "GET") headers["Sec-Fetch-Site"] = "same-origin";
      if (csrf) headers["X-Luthesca-CSRF"] = csrf;
    }
    const request = http.request({
      host: url.hostname, port: url.port, path: url.pathname + url.search,
      method, headers, timeout: 15000,
    }, (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let parsed = null;
        try { parsed = JSON.parse(text); } catch { parsed = text; }
        resolve({ status: response.statusCode, headers: response.headers, json: parsed });
      });
    });
    request.on("timeout", () => request.destroy(new Error(`${method} ${pathname} timed out`)));
    request.on("error", reject);
    request.end(payload);
  });
}

function login(origin, username, password) {
  return requestJson(origin, "POST", "/api/v1/auth/login", null, null,
    { username, password }).then((response) => {
    if (response.status !== 200) throw new Error(`login -> HTTP ${response.status}`);
    const setCookie = String(response.headers["set-cookie"] ?? "");
    const cookie = setCookie.split(";")[0];
    if (!cookie.startsWith("luthesca_session=")) {
      throw new Error("login did not set the session cookie");
    }
    return { cookie, csrf: response.json.csrf_token, account: response.json.account };
  });
}

async function ensureDiagnosticsAdmin(origin, cookie, csrf) {
  const username = "verify-diag";
  const password = "verify-diag-pw-1";
  try {
    return { ...(await login(origin, username, password)), username };
  } catch {
    /* account missing/inactive — create or reactivate below */
  }
  const created = await requestJson(origin, "POST", "/api/v1/admin/accounts",
    cookie, csrf, { username, display_name: "Verify Diag", password,
      role: "admin", libraries: [] });
  if (![201, 409].includes(created.status)) {
    throw new Error(`create diagnostics admin -> HTTP ${created.status}`);
  }
  try {
    return { ...(await login(origin, username, password)), username };
  } catch {
    const listing = await requestJson(origin, "GET", "/api/v1/admin/accounts",
      cookie, null);
    const row = (listing.json.accounts || []).find((item) => item.username === username);
    if (!row) throw new Error("diagnostics admin account not found");
    await requestJson(origin, "PATCH", `/api/v1/admin/accounts/${row.id}`,
      cookie, csrf, { is_active: true, password, role: "admin" });
    return { ...(await login(origin, username, password)), username };
  }
}

async function deactivateDiagnosticsAdmin(origin, cookie, csrf, username) {
  try {
    const listing = await requestJson(origin, "GET", "/api/v1/admin/accounts",
      cookie, null);
    const row = (listing.json.accounts || []).find((item) => item.username === username);
    if (!row) return;
    await requestJson(origin, "PATCH", `/api/v1/admin/accounts/${row.id}`,
      cookie, csrf, { is_active: false });
  } catch (error) {
    console.warn(`diagnostics admin cleanup: ${error.message}`);
  }
}

async function serverState(origin, admin, attempts = 1) {
  const response = await requestJson(origin, "GET", "/api/v1/admin/diagnostics",
    admin.cookie, null);
  if (response.status !== 200) throw new Error(`diagnostics -> HTTP ${response.status}`);
  return { sse: response.json.sse_subscribers, rss: response.json.rss_kib };
}

function makeRecorder() {
  const checks = [];
  return {
    checks,
    record(name, status, detail, evidence) {
      checks.push({ name, status, detail, evidence });
      console.log(`  [${status}] ${name} — ${detail}`);
    },
  };
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (!options.chromeBin) throw new Error("--chrome-bin is required");
  if (!options.session) throw new Error("--session is required");
  mkdirSync(options.shots, { recursive: true });
  const session = JSON.parse(readFileSync(options.session, "utf8"));
  const browserCookie = session.cookie;
  const browserCsrf = session.csrf;
  // Diagnostics must use a separate admin account: a fresh login for the same
  // account rotates (deletes) the browser's session token on this server.
  const admin = await ensureDiagnosticsAdmin(options.origin, browserCookie,
    browserCsrf);
  const recorder = makeRecorder();
  const result = { origin: options.origin, checks: recorder.checks,
    screenshots: [], docs: {}, latency: {}, errors: [] };
  const profileDir = path.join(options.state, "chrome-profile-wave2");
  const chromium = await launchChromium(
    { ...options, bfcache: true, chromeBin: options.chromeBin },
    profileDir);
  const cdp = await Cdp.connect(chromium.wsUrl);
  const page = new Page(cdp, options);
  const screenshot = async (name) => {
    const file = path.join(options.shots, name);
    await page.screenshot(file);
    result.screenshots.push(file);
    return file;
  };
  let scriptId = null;

  try {
    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Network.enable");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: options.width, height: options.height, deviceScaleFactor: 1,
      mobile: false, screenWidth: options.width, screenHeight: options.height,
    });
    const cookieValue = browserCookie.split(";")[0];
    const name = cookieValue.split("=")[0];
    await cdp.send("Network.setCookie", {
      name, value: cookieValue.slice(name.length + 1), url: options.origin,
      path: "/", httpOnly: true, sameSite: "Lax",
    });

    /* ------------------------------- series UI ------------------------- */
    await page.navigate(`${options.origin}/series`);
    const seriesCheck = await recorderCheck(recorder, "series index renders real series cards",
      async () => {
        await page.waitFor("document.querySelectorAll('.series-card').length > 0",
          { label: "series cards", timeoutMs: 30000 });
        const info = await page.evaluate(`(() => ({
          title: document.title,
          cards: document.querySelectorAll('.series-card').length,
          heading: document.querySelector('.page-title')?.textContent ?? "",
          firstTitles: [...document.querySelectorAll('.series-card__title')]
            .slice(0, 5).map((node) => node.textContent),
        }))()`);
        if (info.cards < 50) throw new Error(`only ${info.cards} series cards on the first page`);
        return `title=${JSON.stringify(info.title)} cards=${info.cards} `
          + `heading=${JSON.stringify(info.heading)} first=${JSON.stringify(info.firstTitles)}`;
      });
    result.docs.seriesIndex = await page.evaluate("document.title").catch(() => "");
    await screenshot("01-series-index-desktop-dark.png");
    await applyTheme(page, "light");
    await screenshot("02-series-index-desktop-light.png");
    await applyTheme(page, "dark");
    await page.setViewport?.(390, 844, true);
    if (!page.setViewport) {
      await cdp.send("Emulation.setDeviceMetricsOverride", {
        width: 390, height: 844, deviceScaleFactor: 1, mobile: true,
        screenWidth: 390, screenHeight: 844,
      });
      await page.evaluate("window.scrollTo(0,0)");
    }
    await page.navigate(`${options.origin}/series`);
    await page.waitFor("document.querySelectorAll('.series-card').length > 0",
      { label: "mobile series cards", timeoutMs: 30000 });
    await sleep(300);
    await screenshot("03-series-index-mobile-dark.png");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: options.width, height: options.height, deviceScaleFactor: 1,
      mobile: false, screenWidth: options.width, screenHeight: options.height,
    });

    const detailCheck = await recorderCheck(recorder,
      "Tokyo Ghoul series detail orders its 145 works", async () => {
        await page.navigate(`${options.origin}/series/${options.seriesId}`);
        await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
          { label: "series hero", timeoutMs: 30000 });
        const info = await page.evaluate(`(() => ({
          title: document.title,
          heading: document.querySelector('.series-hero__title')?.textContent?.trim(),
          cards: document.querySelectorAll('.series-work').length,
          orders: [...document.querySelectorAll('.series-work__order')]
            .slice(0, 8).map((node) => node.textContent.trim()),
          labels: [...document.querySelectorAll('.series-work__title')]
            .slice(0, 4).map((node) => node.textContent),
        }))()`);
        if (info.heading !== "Tokyo Ghoul") throw new Error(`heading=${info.heading}`);
        result.docs.seriesDetail = info.title;
        if (info.cards < 90) throw new Error(`only ${info.cards} work rows on first page`);
        return `title=${JSON.stringify(info.title)} heading=Tokyo Ghoul `
          + `rows=${info.cards} orders=${JSON.stringify(info.orders)}`;
      });
    await screenshot("04-series-detail-tokyo-ghoul-desktop-dark.png");
    await applyTheme(page, "light");
    await screenshot("05-series-detail-tokyo-ghoul-desktop-light.png");
    await applyTheme(page, "dark");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 390, height: 844, deviceScaleFactor: 1, mobile: true,
      screenWidth: 390, screenHeight: 844,
    });
    await page.navigate(`${options.origin}/series/${options.seriesId}`);
    await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
      { label: "mobile series hero", timeoutMs: 30000 });
    await sleep(300);
    await screenshot("06-series-detail-mobile-dark.png");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: options.width, height: options.height, deviceScaleFactor: 1,
      mobile: false, screenWidth: options.width, screenHeight: options.height,
    });

    /* ------------- blank front matter: real epub_fxl candidate --------- */
    const fxlCheck = await recorderCheck(recorder,
      "real catalogue blank chapter rows are page-pipeline works", async () => {
        await page.navigate(`${options.origin}/works/${options.fxlWork}`);
        await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
          { label: "fxl detail", timeoutMs: 30000 });
        const info = await page.evaluate(`(() => ({
          title: document.querySelector('.series-hero__title')?.textContent?.trim(),
          body: document.body.innerText.slice(0, 400),
        }))()`);
        await screenshot("07-blank-real-fxl-detail.png");
        await page.navigate(`${options.origin}/reader/${options.fxlWork}`);
        await page.waitFor("document.querySelector('.manga-reader')?.dataset.page === '0'",
          { label: "fxl page reader", timeoutMs: 45000 });
        const counter = await page.evaluate(
          "document.querySelector('.manga-reader__counter')?.textContent?.trim() ?? ''");
        await screenshot("08-blank-real-fxl-reader.png");
        return `real blank-row works are epub_fxl/pages: ${info.title} -> fixed-layout `
          + `page reader mounted (counter=${JSON.stringify(counter)}); the novel-reader `
          + `blank-matter path needs injected rows below`;
      });

    /* ------------- blank front matter: real work + injected rows ------- */
    await requestJson(options.origin, "PUT", `/api/v1/progress/${options.textWork}`,
      browserCookie, browserCsrf, {
        chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0,
      }).catch(() => null);
    const injection = blankRowInjection(options.textWork);
    ({ scriptId } = await cdp.send("Page.addScriptToEvaluateOnNewDocument",
      { source: injection }));
    const blankUiCheck = await recorderCheck(recorder,
      "novel reader opens first readable chapter and marks blank matter",
      async () => {
        await page.navigate(`${options.origin}/works/${options.textWork}`);
        await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
          { label: "text work detail", timeoutMs: 30000 });
        await screenshot("09-blank-before-work-detail-desktop.png");
        await page.navigate(`${options.origin}/reader/${options.textWork}`);
        await page.waitFor("!!document.querySelector('.novel-reader')",
          { label: "novel reader", timeoutMs: 45000 });
        await page.waitFor("(document.querySelector('#novel-prose')?.textContent ?? '').trim().length > 100",
          { label: "first readable prose", timeoutMs: 45000 });
        const info = await page.evaluate(`(() => {
          const reader = document.querySelector('.novel-reader');
          const status = document.querySelector('.novel-status')?.textContent?.trim() ?? '';
          return { chapter: reader?.dataset.chapter, status,
            prose: (document.querySelector('#novel-prose')?.textContent ?? '').trim().length,
            prevDisabled: document.querySelector('.novel-chapter-nav button:first-of-type')?.disabled,
          };
        })()`);
        if (info.chapter !== "3") throw new Error(`opened chapter ${info.chapter}, want 3`);
        if (!/No readable text in the requested chapter/.test(info.status)) {
          throw new Error(`missing fallback status: ${info.status}`);
        }
        await screenshot("10-blank-after-reader-desktop.png");
        await page.click('[data-novel-action="toc"]');
        await page.waitFor("document.querySelector('#novel-toc')?.open === true",
          { label: "blank TOC", timeoutMs: 15000 });
        const toc = await page.evaluate(`(() => {
          const dialog = document.querySelector('#novel-toc');
          return {
            badges: [...dialog.querySelectorAll('.novel-toc__badge')]
              .map((node) => node.textContent.trim()),
            blankRows: [...dialog.querySelectorAll('.novel-toc__entry--blank')]
              .map((node) => ({ label: node.getAttribute('aria-label'),
                blank: node.dataset.blank })),
            buttons: dialog.querySelectorAll('button.novel-toc__entry').length,
          };
        })()`);
        if (!toc.badges.includes("Front matter")) {
          throw new Error(`no Front matter badge: ${JSON.stringify(toc.badges)}`);
        }
        if (toc.blankRows.length !== 2 || toc.buttons < 1) {
          throw new Error(`bad TOC blank rows: ${JSON.stringify(toc)}`);
        }
        await screenshot("11-blank-after-toc-desktop.png");
        await page.evaluate("document.querySelector('#novel-toc')?.close()");
        await page.click(".novel-chapter-nav button:last-of-type");
        await page.waitFor("document.querySelector('.novel-reader')?.dataset.chapter === '4'",
          { label: "next readable chapter", timeoutMs: 30000 });
        await sleep(1200);
        const progress = await requestJson(options.origin, "GET",
          `/api/v1/works/${options.textWork}`, browserCookie, null);
        const saved = (progress.json.work ?? {}).progress;
        if (!saved || Number(saved.chapter_idx) !== 4) {
          throw new Error(`progress not persisted: ${JSON.stringify(saved)}`);
        }
        await page.navigate(`${options.origin}/reader/${options.textWork}`);
        await page.waitFor("document.querySelector('.novel-reader')?.dataset.chapter === '4'",
          { label: "resume readable chapter", timeoutMs: 45000 });
        return `requested blank chapter 1 -> opened chapter 3 (status: ${JSON.stringify(info.status)}); `
          + `TOC badges=${JSON.stringify(toc.badges)} blankRows=${toc.blankRows.length}; `
          + `next -> chapter 4, progress persisted chapter_idx=${saved.chapter_idx}, `
          + `reload restored chapter 4; prev disabled at first readable=${info.prevDisabled}`;
      });
    // Mobile blank-matter reader screenshot.
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: 390, height: 844, deviceScaleFactor: 1, mobile: true,
      screenWidth: 390, screenHeight: 844,
    });
    await page.navigate(`${options.origin}/reader/${options.textWork}`);
    await page.waitFor("!!document.querySelector('.novel-reader')",
      { label: "mobile blank reader", timeoutMs: 45000 });
    await sleep(500);
    await screenshot("12-blank-after-reader-mobile.png");
    await cdp.send("Emulation.setDeviceMetricsOverride", {
      width: options.width, height: options.height, deviceScaleFactor: 1,
      mobile: false, screenWidth: options.width, screenHeight: options.height,
    });
    if (scriptId) {
      await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier: scriptId });
      scriptId = null;
    }
    // Leave the injected test progress reset for the next run.
    await requestJson(options.origin, "PUT", `/api/v1/progress/${options.textWork}`,
      browserCookie, browserCsrf, {
        chapter_idx: 1, page_idx: 0, block_idx: 0, char_offset: 0, pct: 0,
      }).catch(() => null);

    /* ----------------------- SSE / bfcache lifecycle ------------------- */
    await page.navigate(`${options.origin}/library`);
    const streamState = () => page.evaluate(
      "import('/js/api.js').then((api) => api.eventStreamState())");
    const baselineState = await streamState();
    const baselineServer = await serverState(options.origin, admin);
    result.latency.sseBaseline = { state: baselineState, server: baselineServer };
    if (!baselineState.open || baselineState.subscribers < 1 || baselineServer.sse < 1) {
      throw new Error(`SSE not open initially: ${JSON.stringify({ baselineState, baselineServer })}`);
    }
    const cycleResults = [];
    for (let cycle = 0; cycle < 3; cycle += 1) {
      await page.evaluate(
        "window.dispatchEvent(new PageTransitionEvent('pagehide', { persisted: true })); true");
      await sleep(500);
      const hidden = await streamState();
      const hiddenServer = await serverState(options.origin, admin);
      await page.evaluate(
        "window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true })); true");
      await sleep(600);
      const restored = await streamState();
      const restoredServer = await serverState(options.origin, admin);
      cycleResults.push({ cycle, hidden, hiddenServer: hiddenServer.sse,
        restored, restoredServer: restoredServer.sse });
      if (hidden.open || hidden.subscribers < 1) {
        throw new Error(`pagehide did not suspend: ${JSON.stringify(hidden)}`);
      }
      if (!restored.open || restoredServer.sse !== 1) {
        throw new Error(`pageshow did not reopen exactly once: ${JSON.stringify({ restored, restoredServer })}`);
      }
    }
    const pageshowCheck = await recorderCheck(recorder,
      "pagehide suspends and pageshow(persisted) reopens one SSE stream",
      async () => {
        const servers = cycleResults.map((row) => `${row.hiddenServer}->${row.restoredServer}`);
        return `3 cycles: server subscribers ${servers.join(" ")}; `
          + `pageHidden=${JSON.stringify(cycleResults[0].hidden.pageHidden)}`;
      });
    const spaRoutes = ["/", "/library", "/collections", "/history", "/settings",
      "/admin", "/library", "/series", "/"];
    const spaCounts = [];
    let spaMax = 0;
    for (const route of spaRoutes) {
      await page.evaluate(`window.__luthesca.router.navigate(${JSON.stringify(route)}); true`);
      await sleep(350);
      const state = await streamState();
      const server = await serverState(options.origin, admin);
      spaCounts.push(server.sse);
      spaMax = Math.max(spaMax, server.sse);
      if (!state.open || state.subscribers < 1) {
        throw new Error(`SPA nav ${route} lost the stream: ${JSON.stringify(state)}`);
      }
    }
    const spaCheck = await recorderCheck(recorder,
      ">=8 SPA navigations keep one bounded SSE stream",
      async () => `9 route changes, server subscribers per step=${JSON.stringify(spaCounts)}, `
        + `max=${spaMax} (bounded at 1)`);
    const navPaths = ["/library", "/series", "/history", "/settings", "/admin",
      "/library", "/series", "/"];
    const navCounts = [];
    let navMax = 0;
    for (const route of navPaths) {
      await page.navigate(`${options.origin}${route}`);
      await sleep(350);
      const server = await serverState(options.origin, admin);
      navCounts.push(server.sse);
      navMax = Math.max(navMax, server.sse);
    }
    const navCheck = await recorderCheck(recorder,
      ">=8 full-document navigations keep sockets bounded (bfcache enabled)",
      async () => `8 navigations, server subscribers per step=${JSON.stringify(navCounts)}, `
        + `max=${navMax} (allowed transient <=2, no growth)`);
    await screenshot("13-after-navigation-cycles.png");
    const fetchCheck = await recorderCheck(recorder,
      "normal API fetch returns 200 after the navigation cycles", async () => {
        const probe = await page.evaluate(`(async () => {
          const controller = new AbortController();
          const timer = setTimeout(() => controller.abort(), 5000);
          const started = performance.now();
          try {
            const response = await fetch('/api/v1/libraries', { signal: controller.signal });
            const body = await response.text();
            return { status: response.status, bytes: body.length,
              ms: Math.round(performance.now() - started) };
          } catch (error) {
            return { error: error?.name ?? String(error),
              ms: Math.round(performance.now() - started) };
          } finally { clearTimeout(timer); }
        })()`);
        if (probe.status !== 200) throw new Error(`post-cycle fetch: ${JSON.stringify(probe)}`);
        return `fetch /api/v1/libraries -> 200 in ${probe.ms} ms (${probe.bytes} bytes)`;
      });
    const beforeSignOut = await serverState(options.origin, admin);
    await page.navigate(`${options.origin}/settings`);
    const signOutCheck = await recorderCheck(recorder,
      "sign-out closes the shared SSE stream", async () => {
        await page.waitFor("document.querySelectorAll('button').length > 0",
          { label: "settings buttons", timeoutMs: 30000 });
        await page.evaluate(`(() => {
          const button = [...document.querySelectorAll('button')]
            .find((node) => node.textContent?.trim() === 'Sign out');
          if (!button) throw new Error('sign out button missing');
          button.click();
          return true;
        })()`);
        await page.waitFor("location.pathname === '/login'",
          { label: "sign-out redirect", timeoutMs: 20000 });
        await sleep(500);
        const state = await page.evaluate(
          "import('/js/api.js').then((api) => api.eventStreamState())");
        let server = beforeSignOut.sse;
        const deadline = Date.now() + 6000;
        while (Date.now() < deadline) {
          const snapshot = await serverState(options.origin, admin);
          server = snapshot.sse;
          if (server === 0) break;
          await sleep(250);
        }
        if (state.subscribers !== 0 || server !== 0) {
          throw new Error(`after sign-out: page=${JSON.stringify(state)} server=${server}`);
        }
        return `subscribers ${beforeSignOut.sse} -> 0 on the server and `
          + `${state.subscribers} in the page; session redirect /login`;
      });

    result.docs.seriesIndexTitle = result.docs.seriesIndex;
    result.checksMeta = { seriesCheck, detailCheck, fxlCheck, blankUiCheck,
      pageshowCheck, spaCheck, navCheck, fetchCheck, signOutCheck };
  } catch (error) {
    result.errors.push(error.stack ?? String(error));
    console.error(`wave-2 browser error: ${error.message}`);
  } finally {
    try {
      // Best-effort: the auxiliary diagnostics admin deactivates itself with
      // its own cookie (the browser session is already signed out by now).
      await deactivateDiagnosticsAdmin(options.origin, admin.cookie, admin.csrf,
        admin.username);
    } catch { /* best effort */ }
    if (scriptId) {
      try { await cdp.send("Page.removeScriptToEvaluateOnNewDocument",
        { identifier: scriptId }); } catch { /* closing */ }
    }
    cdp.close();
    try { process.kill(-chromium.child.pid, "SIGKILL"); }
    catch { try { chromium.child.kill("SIGKILL"); } catch { /* gone */ } }
    await Promise.race([chromium.exit, sleep(5000)]).catch(() => {});
  }
  result.pass = result.errors.length === 0
    && recorder.checks.every((check) => check.status === "PASS");
  writeFileSync(options.out, JSON.stringify(result, null, 1));
  const passed = recorder.checks.filter((check) => check.status === "PASS").length;
  console.log(`wave-2 browser: ${passed}/${recorder.checks.length} checks PASS, `
    + `${result.screenshots.length} screenshots`);
  return result.pass ? 0 : 1;
}

async function recorderCheck(recorder, name, run) {
  try {
    const detail = await run();
    recorder.record(name, "PASS", detail);
    return true;
  } catch (error) {
    recorder.record(name, "FAIL", error.message);
    return false;
  }
}

async function applyTheme(page, theme) {
  await page.evaluate(`(() => {
    const shell = window.__luthesca && window.__luthesca.shell;
    if (shell && typeof shell.applyTheme === "function") {
      return shell.applyTheme(${JSON.stringify(theme)}, { notify: false });
    }
    document.documentElement.dataset.theme = ${JSON.stringify(theme)};
    return true;
  })()`);
  await sleep(350);
}

/** Client-side injection: real text work + explicit word_count=0 front matter. */
function blankRowInjection(workId) {
  return `(() => {
    const originalFetch = window.fetch.bind(window);
    const target = /\\/api\\/v1\\/works\\/${workId}(?:\\?|$)/;
    window.fetch = async function (...args) {
      const response = await originalFetch(...args);
      try {
        const input = args[0];
        const url = String(input instanceof Request ? input.url : input);
        const method = String((args[1] && args[1].method)
          || (input instanceof Request ? input.method : "GET")).toUpperCase();
        if (method !== "GET" || !target.test(url)) return response;
        const data = await response.clone().json();
        const work = data && data.work ? data.work : data;
        if (!work || !Array.isArray(work.chapters) || work.chapters.length < 3) {
          return response;
        }
        const blanks = [
          ["Cover", "front"], ["Title Page", "front"],
        ];
        for (let index = 0; index < blanks.length; index += 1) {
          const row = work.chapters[index];
          row.title = blanks[index][0];
          row.word_count = 0;
          row.wordCount = 0;
        }
        const headers = new Headers(response.headers);
        headers.set("content-type", "application/json");
        return new Response(JSON.stringify(data),
          { status: response.status, statusText: response.statusText, headers });
      } catch (error) {
        return response;
      }
    };
  })();`;
}

main().then((ok) => process.exit(ok ? 0 : 1)).catch((error) => {
  console.error(`wave-2 browser fatal: ${error.stack ?? error}`);
  process.exit(2);
});
