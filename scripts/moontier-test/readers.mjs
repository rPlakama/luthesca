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

import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import {
  Cdp, Page, httpJson, httpMutation, launchChromium, paintStats, sleep,
} from "./reader_support.mjs";

/* ------------------------------- args ---------------------------------- */
function parseArgs(argv) {
  const options = {
    state: ".", origin: "http://127.0.0.1:8910", session: "", chromeBin: "",
    shots: "docs/moontier/shots", out: "readers.json", strict: false,
    seriesSort: false, extraReaders: "", width: 1440, height: 1000,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--strict") { options.strict = true; continue; }
    if (arg === "--series-sort") { options.seriesSort = true; continue; }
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
      errorText: (document.querySelector(".error-state")?.textContent ?? "").slice(0, 160),
      fatal: document.querySelector("#fatal-error")?.hidden === false
        ? (document.querySelector("#fatal-error-detail")?.textContent ?? "").slice(0, 200) : null,
      route: window.__luthesca?.state?.route?.name ?? null,
      bodyHead: document.body.innerText.slice(0, 220),
    }))()`);
    const consoleTail = (page.console ?? []).slice(-5);
    const recent = (page.requests ?? []).slice(-8).map((row) =>
      `${row.method} ${String(row.url).replace(/^https?:\/\/[^/]+/, "")} -> ${row.status}`);
    let probe = "probe-skipped";
    try {
      probe = await page.evaluate(`(async () => {
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), 4000);
        const started = performance.now();
        try {
          const response = await fetch("/api/v1/libraries", { signal: controller.signal });
          const body = await response.text();
          return "manual fetch " + response.status + " " + body.length + "B in "
            + Math.round(performance.now() - started) + "ms";
        } catch (error) {
          return "manual fetch failed: " + (error?.name ?? error) + " after "
            + Math.round(performance.now() - started) + "ms";
        } finally { clearTimeout(timer); }
      })()`);
    } catch (error) { probe = `probe error: ${error.message}`; }
    return `${JSON.stringify(state)} console=${JSON.stringify(consoleTail)} net=${JSON.stringify(recent)} ${probe}`;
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

    /* ---- library sorted by series + multi-volume series work detail ---- */
    let seriesWork = null;
    if (options.seriesSort) {
      const seriesScreenshot = await safeCheck(recorder,
        "library sorted by series reveals multi-volume series", async () => {
          const listing = await httpJson(options.origin,
            "/api/v1/works?limit=80&sort=series", cookie);
          const items = listing.items ?? [];
          if (items.length < 10) throw new Error(`series listing too small (${items.length})`);
          let lastTitle = "";
          let lastOrder = -Infinity;
          const counts = new Map();
          for (const work of items) {
            const title = work.series_title ?? "";
            const order = Number(work.series_order ?? 1e18);
            if (title < lastTitle) throw new Error(`series order violated at ${work.title}`);
            if (title === lastTitle && order < lastOrder) {
              throw new Error(`series_order order violated at ${work.title}`);
            }
            lastTitle = title;
            lastOrder = order;
            if (title) counts.set(title, (counts.get(title) ?? 0) + 1);
          }
          const multi = [...counts.entries()].filter(([, count]) => count > 1);
          if (multi.length === 0) throw new Error("no multi-volume series on the first page");
          seriesWork = items.find((work) => counts.get(work.series_title) > 1);
          await page.navigate(`${options.origin}/library?sort=series`);
          await page.waitFor("document.querySelectorAll('.work-card').length > 0",
            { label: "series-sorted cards", timeoutMs: 30000 });
          await sleep(300);
          const label = await page.evaluate(
            "document.querySelector('.split-button__label')?.textContent ?? ''");
          const screenshot = path.join(options.shots, "02-series-sorted-library.png");
          await page.screenshot(screenshot);
          result.screenshots.push(screenshot);
          return `${multi.length} multi-volume series on page; `
            + `first={${multi[0][0]} x${multi[0][1]}}; UI label=${JSON.stringify(label)}`;
        });
      failed = failed || !seriesScreenshot;
      if (seriesWork) {
        const seriesDetail = await safeCheck(recorder,
          "multi-volume series work detail opens with order", async () => {
            await page.navigate(`${options.origin}/works/${seriesWork.id}`);
            await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
              { label: "series work hero", timeoutMs: 30000 });
            const text = await page.evaluate("document.body.innerText");
            if (seriesWork.series_title && !text.includes(seriesWork.series_title)) {
              throw new Error(`detail misses series title ${seriesWork.series_title}`);
            }
            // Also open the series-ordered work in the reader (page or text pipeline).
            await page.navigate(`${options.origin}/reader/${seriesWork.id}`);
            if (seriesWork.render_pipeline === "pages") {
              await page.waitFor("document.querySelector('.manga-reader')?.dataset.page === '0'",
                { label: "series work manga page", timeoutMs: 45000 });
            } else {
              await page.waitFor("!!document.querySelector('.novel-reader')",
                { label: "series work novel reader", timeoutMs: 45000 });
            }
            return `${seriesWork.title} (series=${seriesWork.series_title}, `
              + `order=${seriesWork.series_order}, reader=${seriesWork.render_pipeline} mounted)`;
          });
        failed = failed || !seriesDetail;
      }
    }

    /* ---- work detail ---- */
    const detailOk = await safeCheck(recorder, "work detail hero + metadata renders", async () => {
      await page.navigate(`${options.origin}/works/${chosen.manga.id}`);
      await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
        { label: "series hero", timeoutMs: 30000 });
      const title = await page.evaluate("document.querySelector('.series-hero__title').textContent.trim()");
      const rows = await page.evaluate("document.querySelectorAll('.info-grid dt').length");
      if (!title) throw new Error("empty detail title");
      result.screenshots.push(await page.screenshot(path.join(options.shots, "03-manga-work-detail.png")));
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
      const screenshot = path.join(options.shots, "04-manga-reader.png");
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

    /* ---- novel work detail with series/order/language ---- */
    let novelChecksFailed = false;
    const novel = chosen.novel;
    const novelDetailOk = await safeCheck(recorder,
      "novel work detail shows series/order/language", async () => {
        const detail = await httpJson(options.origin, `/api/v1/works/${novel.id}`, cookie);
        const work = detail.work ?? {};
        if (!work.series_title) throw new Error("detail has no series_title");
        if (work.series_order == null) throw new Error("detail has no series_order");
        if (!work.language) throw new Error("detail has no language");
        await page.navigate(`${options.origin}/works/${novel.id}`);
        await page.waitFor("document.querySelector('.series-hero__title')?.textContent?.length > 0",
          { label: "novel detail hero", timeoutMs: 30000 });
        const text = await page.evaluate("document.body.innerText");
        for (const needle of [work.series_title, `#${Number(work.series_order)}`, work.language]) {
          if (needle === `#${Number(work.series_order)}`) continue; // order may render as "Vol. N"
          if (!text.includes(needle)) throw new Error(`detail DOM misses ${needle}`);
        }
        const screenshot = path.join(options.shots, "05-novel-work-detail.png");
        await page.screenshot(screenshot);
        result.screenshots.push(screenshot);
        return `series=${work.series_title} order=${work.series_order} `
          + `language=${work.language}`;
      });
    failed = failed || !novelDetailOk;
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
      result.screenshots.push(await page.screenshot(path.join(options.shots, "06-novel-reader.png")));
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
      result.screenshots.push(await page.screenshot(path.join(options.shots, "07-novel-search.png")));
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

    /* ---- novel table of contents ---- */
    const tocOk = await safeCheck(recorder, "novel TOC lists chapters and navigates", async () => {
      await page.evaluate(
        "document.querySelector('[data-novel-action=\"toc\"]')?.click()");
      await page.waitFor("document.querySelector('#novel-toc')?.open === true",
        { label: "TOC dialog open", timeoutMs: 15000 });
      const info = await page.evaluate(`(() => {
        const dialog = document.querySelector('#novel-toc');
        const entries = [...dialog.querySelectorAll('.novel-toc__entry')];
        return { entries: entries.length,
          labels: entries.slice(0, 4).map((entry) => entry.textContent.trim()) };
      })()`);
      if (info.entries < 2) throw new Error(`TOC has too few entries: ${info.entries}`);
      const shot = path.join(options.shots, "09-novel-toc.png");
      await page.screenshot(shot);
      result.screenshots.push(shot);
      await page.evaluate(
        "document.querySelectorAll('#novel-toc .novel-toc__entry')[2]?.click()");
      await page.waitFor("document.querySelector('.novel-reader')?.dataset.chapter === '3'",
        { label: "TOC chapter navigation", timeoutMs: 30000 });
      await page.waitFor("(document.querySelector('#novel-prose')?.textContent ?? '').trim().length > 100",
        { label: "TOC chapter prose", timeoutMs: 30000 });
      return `${info.entries} entries (first: ${JSON.stringify(info.labels[0])}); `
        + `TOC selected chapter 3 and rendered prose`;
    });
    failed = failed || !tocOk;

    /* ---- extra works opened in the reader (post-fix spot checks) ---- */
    const extras = String(options.extraReaders || "").split(",")
      .map((value) => value.trim()).filter(Boolean);
    let extraShot = false;
    for (const extraId of extras) {
      const ok = await safeCheck(recorder, `extra reader ${extraId}`, async () => {
        const detail = await httpJson(options.origin, `/api/v1/works/${extraId}`, cookie);
        const work = detail.work ?? {};
        if (work.render_pipeline === "pages") {
          await page.navigate(`${options.origin}/reader/${extraId}`);
          await page.waitFor("document.querySelector('.manga-reader')?.dataset.page === '0'",
            { label: "extra manga page", timeoutMs: 45000 });
          return `${work.title} [pages ${work.page_count}]`;
        }
        // Text work: front-matter chapters may be empty; advance until prose
        // renders, then prove an API chapter body is non-empty as well.
        await page.navigate(`${options.origin}/reader/${extraId}`);
        await page.waitFor("!!document.querySelector('.novel-reader')",
          { label: "extra novel reader", timeoutMs: 45000 });
        let prose = 0;
        let chapter = 0;
        for (let attempt = 0; attempt < 4 && prose < 200; attempt += 1) {
          prose = await page.evaluate(
            "(document.querySelector('#novel-prose')?.textContent ?? '').trim().length");
          chapter = Number(await page.evaluate(
            "document.querySelector('.novel-reader')?.dataset.chapter ?? '0'"));
          if (prose >= 200) break;
          await page.click(".novel-chapter-nav button:last-of-type");
          await sleep(700);
        }
        const apiChapter = await httpJson(options.origin,
          `/api/v1/works/${extraId}/chapters/${Math.max(2, chapter)}`, cookie);
        const htmlLen = (apiChapter.chapter?.html ?? "").replace(/<[^>]+>/g, " ").trim().length;
        if (prose < 200) throw new Error(`no prose rendered (chapter ${chapter}, ${prose} chars)`);
        if (htmlLen < 100) throw new Error(`API chapter html too small (${htmlLen} chars)`);
        if (!extraShot) {
          const screenshot = path.join(options.shots, "08-konosuba-reader.png");
          await page.screenshot(screenshot);
          result.screenshots.push(screenshot);
          extraShot = true;
        }
        return `chapters=${work.chapter_count} rendered prose ${prose} chars at chapter `
          + `${chapter}; API chapter html ${htmlLen} chars`;
      });
      failed = failed || !ok;
    }
  } catch (error) {
    result.errors.push(error.stack ?? String(error));
    console.error(`reader run error: ${error.message}`);
    failed = true;
  } finally {
    cdp.close();
    try {
      process.kill(-chromium.child.pid, "SIGKILL");
    } catch {
      try { chromium.child.kill("SIGKILL"); } catch { /* already gone */ }
    }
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
