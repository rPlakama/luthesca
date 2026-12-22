/**
 * Luthesca — reader regression phases for the real app shell (T5.3 fixes).
 *
 * Extracted from `e2e-phases.mjs` (both files are at the <800 LOC ceiling) and
 * extended with the regressions the reader deep-analysis found:
 *
 *  - F1: the app shell must not undo the reader's restored content anchor after
 *    `render()`, and a reopen must not persist the chapter top over it;
 *  - F2: the narrowed URL-path cache policy keeps safe prose; paginated pages
 *    are line-aligned (no clipped text lines);
 *  - F3: paginated mode locks the document scroll in an immersive fixed
 *    reader shell, and the page window reserves the measured floating HUD
 *    chrome (fits between the reader top bar and the HUD);
 *  - F4: touch swipe turns pages on mobile;
 *  - F5: the reading mode survives a reload (persisted to prefs).
 *
 * Runs against the real SPA (fixture or external server); helpers are injected
 * by `runShellPhases`.
 */

import { HELPERS_EXPRESSION, sleep } from "./audit-support.mjs";

const POLICY_WORK = "w0005";

let selectedNovelWork = "";

/** Navigates through the SPA router and waits for the route to settle. */
async function navigateTo(page, navigate, target) {
  await navigate(page, target);
  await sleep(200);
}

/** Waits for the novel reader to paint blocks. */
async function waitNovel(page) {
  await page.waitFor("document.querySelector('.novel-reader') !== null", 20000, "novel reader mounted");
  await page.waitFor("document.querySelectorAll('.novel-block').length > 0", 20000, "novel blocks painted");
  await sleep(700);
}

/**
 * Picks a novel whose first chapter is long enough to scroll/paginate in both
 * the fixture catalog (synthetic 1.2k–5k-word chapters) and the real server's
 * seeded catalog (short EPUBs vs long TXT novels). Falls back to `w0002`.
 */
async function pickLongNovel(page) {
  if (selectedNovelWork) return selectedNovelWork;
  const candidates = await page.evaluate(`(async () => {
    const payload = await fetch("/api/v1/works?media_type=novel&limit=40", { credentials: "same-origin" })
      .then((response) => response.json()).catch(() => null);
    return (payload?.works ?? payload?.items ?? []).map((work) => ({ id: work.id, pipeline: work.render_pipeline ?? work.renderPipeline ?? "text" }));
  })()`).catch(() => []);
  for (const candidate of candidates) {
    if (candidate.pipeline !== "text") continue;
    const weights = await page.evaluate(`fetch("/api/v1/works/" + ${JSON.stringify(candidate.id)}, { credentials: "same-origin" })
      .then((response) => response.json()).catch(() => null)
      .then((payload) => ((payload?.work ?? payload)?.chapters ?? []).map((chapter) => Number(chapter.word_count ?? chapter.wordCount ?? 0)))`).catch(() => []);
    if (Math.max(0, ...weights) >= 900) { selectedNovelWork = candidate.id; return selectedNovelWork; }
  }
  // Metadata-poor catalogs (or a chapter whose word_count is not populated):
  // probe until a chapter actually scrolls and has enough blocks for page turns.
  let best = { id: "", score: 0 };
  for (const candidate of candidates.slice(0, 8)) {
    if (candidate.pipeline !== "text") continue;
    await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(`/reader/${candidate.id}?chapter=1`)}).then(() => true)`).catch(() => {});
    try {
      await page.waitFor("document.querySelectorAll('.novel-block[data-block-idx]').length > 0", 6000, `probe reader ${candidate.id}`);
    } catch {
      continue;
    }
    await sleep(700);
    // The immersive reader scrolls its own `.novel-stage` pane (html is
    // scroll-locked by `novel-reader-open`), so probe the stage, not the window.
    const size = await page.evaluate(`(() => {
      const stage = document.querySelector(".novel-stage");
      return {
        blocks: document.querySelectorAll(".novel-block[data-block-idx]").length,
        scroll: stage ? stage.scrollHeight - stage.clientHeight : 0,
      };
    })()`).catch(() => null);
    if (!size) continue;
    const score = size.scroll * Math.min(size.blocks, 40);
    if (score > best.score) best = { id: candidate.id, score };
    if (size.blocks >= 15 && size.scroll >= 800) { selectedNovelWork = candidate.id; return selectedNovelWork; }
  }
  selectedNovelWork = best.id || "w0002";
  return selectedNovelWork;
}

/** Moved verbatim from `e2e-phases.mjs` (F2 policy trap chapter). */
export async function checkReaderF2(page, { check, navigate, checkOverflow }) {
  await navigate(page, `/reader/${POLICY_WORK}?chapter=1`);
  await page.waitFor("document.querySelectorAll('.novel-block').length > 0", 15000, "F2 novel blocks");
  const f2 = await page.evaluate(`(async () => {
    const account = window.__luthesca.account;
    const cached = await window.__luthesca.cache.peekChapter({ accountId: account.id, workId: "w0005", chapterIdx: 1 });
    return {
      text: document.querySelector(".novel-prose")?.textContent ?? "",
      cached: cached !== null,
      cachedBody: cached?.body ?? "",
      source: document.querySelector(".novel-reader")?.dataset.mode ?? "",
    };
  })()`);
  check("F2: chapter prose with literal '/pages/17' and '/cover' renders intact", /\/pages\/17/.test(f2.text) && /\/cover/.test(f2.text), `${f2.text.length} chars`);
  // W1-W2 narrowed FORBIDDEN_PATH_RE to URL paths (rooted/absolute) instead of
  // arbitrary prose, so a chapter that merely *mentions* `/pages/17` is safe
  // cacheable text; strict URL-attribute rejection + scrubbing is covered by
  // `text_cache.test.mjs` ("STRICT text-only policy..."). Assert the new
  // contract: the normalized prose chapter is persisted as text with its
  // content intact.
  check(
    "F2: narrowed URL-path policy persists prose chapters that merely mention /pages/ (not a URL attribute)",
    f2.cached === true && /deliberately mentions \/pages\/17/.test(f2.cachedBody),
    JSON.stringify({ cached: f2.cached, cachedChars: f2.cachedBody.length, rendered: f2.text.length }),
  );
  await checkOverflow(page, "/reader F2 desktop");
}

/**
 * F1 regression: reopen restores the saved anchor through the real app shell
 * and does not overwrite it with the chapter top.
 */
export async function checkReaderResume(page, { check, fixture, navigate }) {
  await page.setViewport(390, 844, true);
  const work = await pickLongNovel(page);
  check("reader regression fixture: a long-chapter novel is available", Boolean(work), String(work));
  await navigateTo(page, navigate, `/reader/${work}?chapter=1`);
  await waitNovel(page);
  // Continuous mode scrolls `.novel-stage` inside the fixed reader shell.
  await page.evaluate(`(() => {
    const stage = document.querySelector(".novel-stage");
    if (!stage) return false;
    stage.scrollTop = Math.round((stage.scrollHeight - stage.clientHeight) * 0.55);
    stage.dispatchEvent(new Event("scroll", { bubbles: true }));
    return true;
  })()`);
  await sleep(3800); // client save throttle (3 s) + debounce
  const readWorkProgress = () => page.evaluate(`(async () => {
    const work = await fetch("/api/v1/works/${work}", { credentials: "same-origin" }).then((response) => response.json()).catch(() => null);
    return work?.work?.progress ?? work?.progress ?? null;
  })()`);
  const fixturePut = fixture
    ? fixture.state.progressPuts.filter((entry) => entry.workId === work).at(-1)
    : null;
  const before = fixturePut?.payload ?? await readWorkProgress();
  const saved = before
    ? { chapter: Number(before.chapter_idx ?? 0), block: Number(before.block_idx ?? 0), char: Number(before.char_offset ?? 0), pct: Number(before.pct ?? 0) }
    : null;
  const scrolled = await page.evaluate(`(() => {
    const stage = document.querySelector(".novel-stage");
    return { y: Math.round(stage?.scrollTop ?? 0), max: Math.round((stage?.scrollHeight ?? 0) - (stage?.clientHeight ?? 0)) };
  })()`);
  check(
    "F1: scrolling in the real app shell persists a deep content anchor",
    saved !== null && saved.block > 0,
    saved ? JSON.stringify({ work, ...saved, scroll: scrolled }) : "no progress captured",
  );
  if (!saved) return;
  const baseline = fixture ? fixture.state.progressPuts.length : 0;
  await navigateTo(page, navigate, "/library");
  await waitNovelBack(page);
  await navigateTo(page, navigate, `/reader/${work}?chapter=${saved.chapter}`);
  await waitNovel(page);
  await sleep(900);
  const resumed = await page.evaluate(`(async () => {
    const work = await fetch("/api/v1/works/${work}", { credentials: "same-origin" }).then((response) => response.json()).catch(() => null);
    const progress = work?.work?.progress ?? work?.progress ?? null;
    const prose = document.querySelector(".novel-prose");
    const nodes = [...document.querySelectorAll(".novel-block[data-block-idx]")];
    const rect = prose ? prose.getBoundingClientRect() : null;
    const offset = Math.round(Math.min(120, Math.max(12, window.innerHeight * 0.12)));
    const contentY = rect ? offset - rect.top : -1;
    let derivedBlock = -1;
    const atLine = [];
    if (contentY >= 0) {
      for (const entry of nodes) {
        const top = entry.offsetTop;
        const height = entry.offsetHeight;
        if (contentY >= top - 1 && contentY < top + height + 1) {
          derivedBlock = Number(entry.dataset.blockIdx);
          atLine.push({ idx: derivedBlock, top: Math.round(top), height: Math.round(height) });
        }
      }
    }
    return {
      stageScrollTop: Math.round(document.querySelector(".novel-stage")?.scrollTop ?? 0),
      block: Number(progress?.block_idx ?? -1),
      pct: Number(progress?.pct ?? -1),
      chapter: Number(progress?.chapter_idx ?? 0),
      pagedDoc: document.documentElement.classList.contains("novel-paged"),
      derivedBlock,
    };
  })()`);
  check(
    "F5: the app shell leaves the restored anchor intact after mount (no scroll reset)",
    resumed.stageScrollTop > 60,
    `stage.scrollTop=${resumed.stageScrollTop}px`,
  );
  const writesAfter = fixture
    ? fixture.state.progressPuts.slice(baseline)
      .filter((entry) => entry.workId === work)
      .map((entry) => ({ chapter: entry.payload?.chapter_idx, block: entry.payload?.block_idx, char: entry.payload?.char_offset, pct: entry.payload?.pct, at: entry.at }))
    : [];
  check(
    "F1: reopen restores the saved block at the reading line",
    Math.abs(resumed.derivedBlock - saved.block) <= 1 && resumed.chapter === saved.chapter,
    JSON.stringify({ saved, resumed, writesAfter }),
  );
  const clobbered = fixture
    ? writesAfter.some((entry) => entry.block === 0 && entry.pct === 0)
    : resumed.block === 0 && resumed.pct === 0;
  check(
    "F1: reopen does not persist the chapter top over the saved position",
    clobbered === false,
    fixture ? `${fixture.state.progressPuts.length - baseline} writes after reopen` : JSON.stringify({ block: resumed.block, pct: resumed.pct }),
  );

  // P2.5: shareable in-chapter anchor must land on the exact block/line.
  await navigateTo(page, navigate, `/reader/${work}?chapter=1&anchor=4:0`);
  await waitNovel(page);
  const deep = await page.evaluate(`(() => {
    const block = document.querySelector('.novel-block[data-block-idx="4"]');
    const offset = Math.round(Math.min(120, Math.max(12, window.innerHeight * 0.12)));
    return { top: block ? Math.round(block.getBoundingClientRect().top) : null, offset };
  })()`);
  check(
    "P2.5: ?anchor=<block>:<char> deep link restores the exact block at the reading line",
    deep.top !== null && Math.abs(deep.top - deep.offset) <= 60,
    JSON.stringify(deep),
  );
  await navigateTo(page, navigate, "/library");
  await page.setViewport(1440, 900, false);
}

/** Waits for a non-reader route after leaving the reader. */
async function waitNovelBack(page) {
  await page.waitFor("location.pathname === '/library'", 10000, "left the reader");
  await sleep(300);
}

/**
 * F2/F3/F4/F5 regressions in paginated mode, on the mobile viewport.
 */
export async function checkReaderPaginated(page, { check, fixture, navigate }) {
  await page.setViewport(390, 844, true);
  const work = await pickLongNovel(page);
  await navigateTo(page, navigate, `/reader/${work}?chapter=1`);
  await waitNovel(page);
  await page.click('[data-novel-action="mode"]');
  await page.waitFor("document.querySelector('.novel-stage--paged') !== null", 10000, "paginated mode");
  await sleep(700);

  const layout = await page.evaluate(`(() => {
    const rect = (selector) => {
      const node = document.querySelector(selector);
      return node ? node.getBoundingClientRect().toJSON() : null;
    };
    const stage = document.querySelector(".novel-stage--paged");
    const stageStyle = stage ? getComputedStyle(stage) : null;
    return {
      reader: rect(".novel-reader"),
      topbar: rect(".novel-reader__chrome"),
      stage: rect(".novel-stage--paged"),
      clip: rect(".novel-page-clip"),
      appbar: rect(".app-shell__appbar"),
      hud: rect(".novel-hud"),
      stagePaddingBottom: stageStyle ? parseFloat(stageStyle.paddingBottom) || 0 : 0,
      stageOverflow: stageStyle?.overflowY ?? "",
      stageScrollHeight: Math.round(stage?.scrollHeight ?? 0),
      stageClientHeight: Math.round(stage?.clientHeight ?? 0),
      readerOpen: document.documentElement.classList.contains("novel-reader-open"),
      htmlClass: document.documentElement.className,
      scrollY: Math.round(window.scrollY),
      viewport: window.innerHeight,
    };
  })()`);
  // The immersive reader shell is a fixed 100dvh surface (html is scroll-locked
  // by `novel-reader-open`); the page window is sized from the measured shell
  // chrome: it starts below the reader top bar and reserves the floating HUD's
  // height + bottom gap + 16px padding so no text hides behind the toolbar.
  const hudReserve = layout.hud
    ? Math.round(layout.hud.height + (layout.viewport - layout.hud.bottom) + 16)
    : 0;
  check(
    "F3: the page window is sized from measured shell chrome, not a magic 100dvh offset",
    layout.reader !== null && Math.abs(layout.reader.height - layout.viewport) <= 1
      && layout.clip !== null && layout.hud !== null
      && Math.round(layout.stagePaddingBottom) === hudReserve
      && layout.clip.bottom <= layout.hud.top - 8,
    JSON.stringify({ reader: Math.round(layout.reader?.height ?? 0), viewport: layout.viewport, reserve: Math.round(layout.stagePaddingBottom), hudReserve, clipBottom: Math.round(layout.clip?.bottom ?? 0), hudTop: Math.round(layout.hud?.top ?? 0) }),
  );
  check(
    "F3: the page window is parked between the reader top bar and the floating HUD",
    layout.reader !== null && layout.topbar !== null && layout.stage !== null
      && layout.clip !== null && layout.hud !== null
      && layout.reader.top <= 0 && layout.reader.bottom >= layout.viewport - 1
      && layout.clip.top >= layout.topbar.bottom - 1
      && layout.clip.bottom <= layout.hud.top - 8
      && layout.clip.left >= 0 && layout.clip.right <= layout.viewport,
    JSON.stringify({ reader: [Math.round(layout.reader?.top ?? 0), Math.round(layout.reader?.bottom ?? 0)], topbar: Math.round(layout.topbar?.bottom ?? 0), clip: [Math.round(layout.clip?.top ?? 0), Math.round(layout.clip?.bottom ?? 0)], hud: Math.round(layout.hud?.top ?? 0) }),
  );
  check(
    "F3: paginated mode locks the document scroll while the immersive shell owns the viewport",
    layout.readerOpen === true && layout.scrollY === 0
      && layout.stageOverflow === "hidden"
      && layout.stageScrollHeight <= layout.stageClientHeight + 1,
    JSON.stringify({ readerOpen: layout.readerOpen, scrollY: layout.scrollY, stageOverflow: layout.stageOverflow, stage: [layout.stageScrollHeight, layout.stageClientHeight], htmlClass: layout.htmlClass }),
  );

  const lineCuts = await page.evaluate(`(() => {
    const clip = document.querySelector(".novel-page-clip");
    const prose = document.querySelector(".novel-prose");
    if (!clip || !prose) return { checked: 0, cuts: [] };
    const bounds = clip.getBoundingClientRect();
    const walker = document.createTreeWalker(prose, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    const cuts = [];
    let node = walker.nextNode();
    let checked = 0;
    while (node) {
      if (node.data.trim()) {
        range.selectNodeContents(node);
        for (const rect of range.getClientRects()) {
          if (!(rect.width > 0) || !(rect.height > 0)) continue;
          checked += 1;
          const spansTop = rect.top < bounds.top - 0.6 && rect.bottom > bounds.top + 0.6;
          const spansBottom = rect.top < bounds.bottom - 0.6 && rect.bottom > bounds.bottom + 0.6;
          if (spansTop || spansBottom) cuts.push({ text: node.data.slice(0, 24), top: Math.round(rect.top), bottom: Math.round(rect.bottom), clipTop: Math.round(bounds.top), clipBottom: Math.round(bounds.bottom) });
        }
      }
      node = walker.nextNode();
    }
    return { checked, cuts };
  })()`);
  check(
    "F2: paginated page boundaries do not slice text lines (page 1)",
    lineCuts.checked > 0 && lineCuts.cuts.length === 0,
    JSON.stringify({ lines: lineCuts.checked, cuts: lineCuts.cuts.slice(0, 2) }),
  );
  await page.click('[aria-label="Next page"]');
  await sleep(420);
  const nextCuts = await page.evaluate(`(() => {
    const clip = document.querySelector(".novel-page-clip");
    const prose = document.querySelector(".novel-prose");
    if (!clip || !prose) return { checked: 0, cuts: [] };
    const bounds = clip.getBoundingClientRect();
    const walker = document.createTreeWalker(prose, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    const cuts = [];
    let node = walker.nextNode();
    let checked = 0;
    while (node) {
      if (node.data.trim()) {
        range.selectNodeContents(node);
        for (const rect of range.getClientRects()) {
          if (!(rect.width > 0) || !(rect.height > 0)) continue;
          checked += 1;
          if ((rect.top < bounds.top - 0.6 && rect.bottom > bounds.top + 0.6) || (rect.top < bounds.bottom - 0.6 && rect.bottom > bounds.bottom + 0.6)) {
            cuts.push({ text: node.data.slice(0, 24) });
          }
        }
      }
      node = walker.nextNode();
    }
    return { checked, cuts };
  })()`);
  check(
    "F2: paginated page boundaries do not slice text lines (page 2)",
    nextCuts.checked > 0 && nextCuts.cuts.length === 0,
    JSON.stringify({ lines: nextCuts.checked, cuts: nextCuts.cuts.slice(0, 2) }),
  );

  const beforeSwipe = (await page.evaluate("document.getElementById('novel-page-label')?.textContent ?? ''")).trim();
  const swipe = await swipeLeft(page, 320, 420, 70, 420);
  await sleep(400);
  const afterSwipe = (await page.evaluate("document.getElementById('novel-page-label')?.textContent ?? ''")).trim();
  check("F4: mobile horizontal swipe turns the page", swipe && beforeSwipe !== afterSwipe, `${beforeSwipe} → ${afterSwipe}`);

  await sleep(900); // prefs debounce (600 ms) + request
  const modePref = fixture
    ? fixture.state.accounts.find((account) => account.username === "admin")?.prefs?.reader?.mode
    : await page.evaluate(`fetch("/api/v1/auth/me", { credentials: "same-origin" }).then((response) => response.json()).then((payload) => payload?.account?.prefs?.reader?.mode ?? null).catch(() => null)`);
  check("F5: the chosen reading mode is persisted to prefs", modePref === "paginated", String(modePref ?? "none"));

  await page.send("Page.reload");
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "boot after reload");
  await page.evaluate(HELPERS_EXPRESSION);
  await waitNovel(page);
  await sleep(500);
  const reopened = await page.evaluate(`(() => ({
    paged: document.querySelector(".novel-stage--paged") !== null,
    mode: document.querySelector(".novel-reader")?.dataset.mode ?? null,
    pressed: document.querySelector('[data-novel-action="mode"]')?.getAttribute("aria-pressed") ?? null,
    pagedDoc: document.documentElement.classList.contains("novel-paged"),
  }))()`);
  check(
    "F5: reading mode survives a reload (paginated restored)",
    reopened.paged && reopened.mode === "paginated" && reopened.pressed === "true",
    JSON.stringify(reopened),
  );
  await navigateTo(page, navigate, "/library");
  await sleep(400);
  const released = await page.evaluate(`({
    active: document.documentElement.classList.contains("novel-reader-open"),
    htmlClass: document.documentElement.className,
    readers: document.querySelectorAll(".novel-reader").length,
    path: location.pathname,
  })`);
  check(
    "F3: leaving the reader releases document scroll ownership",
    released.active === false && released.readers === 0 && released.path === "/library",
    JSON.stringify(released),
  );
  await page.setViewport(1440, 900, false);
}

/** CDP touch swipe (touch emulation must be enabled on the viewport). */
async function swipeLeft(page, fromX, fromY, toX, toY) {
  const point = (x, y) => ({ x, y, radiusX: 2, radiusY: 2, force: 1, id: 0 });
  const steps = 5;
  try {
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point(fromX, fromY)] });
    for (let step = 1; step <= steps; step += 1) {
      const x = Math.round(fromX + ((toX - fromX) * step) / steps);
      const y = Math.round(fromY + ((toY - fromY) * step) / steps);
      await page.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [point(x, y)] });
      await sleep(16);
    }
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    return true;
  } catch {
    return false;
  }
}
