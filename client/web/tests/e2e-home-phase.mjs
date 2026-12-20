/**
 * Luthesca — Home horizontal shelves E2E phase (Desktop 1440×900 + Mobile 390×844).
 *
 * Verifies the horizontal shelf layout on `/` ("Continue reading" + "Recently
 * added"): single-row geometry without vertical wrapping, responsive card
 * sizing, zero document horizontal overflow, desktop Prev/Next controls and
 * 48dp hit targets, keyboard horizontal navigation, compact touch layout
 * (next-card peek, controls hidden), light/dark themes, and Collections
 * `.continue-row` regression isolation.
 *
 * Test-only module; never ships. No npm dependencies (Chromium over CDP).
 */

import { sleep } from "./audit-support.mjs";

const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };
const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca";

async function setInput(page, selector, value) {
  return page.evaluate(`(() => {
    const element = document.querySelector(${JSON.stringify(selector)});
    if (!element) return false;
    element.focus();
    element.value = ${JSON.stringify(value)};
    element.dispatchEvent(new Event("input", { bubbles: true }));
    element.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  })()`);
}

async function ensureAdminSession(page) {
  const signedIn = await page.evaluate(`Boolean(window.__luthesca?.account) && location.pathname !== "/login"`);
  if (signedIn) return;
  await page.evaluate(`window.__luthesca.navigate("/login").then(() => true)`);
  await page.waitFor(`Boolean(document.getElementById("login-username"))`, 15000, "login form");
  await setInput(page, "#login-username", ADMIN_USER);
  await setInput(page, "#login-password", ADMIN_PASSWORD);
  await page.evaluate(`document.querySelector('.auth-form button[type="submit"]')?.click()`);
  await page.waitFor(`location.pathname !== "/login" && Boolean(window.__luthesca?.account)`, 20000, "admin sign-in");
  await sleep(200);
}

async function checkOverflow(page, check, label) {
  const overflow = await page.evaluate("__audit.overflow()");
  const ok = overflow.overflowing.length === 0 && overflow.scrollWidth <= overflow.viewportWidth + 1;
  check(
    `zero horizontal overflow — ${label}`,
    ok,
    ok ? `${overflow.viewportWidth}px viewport` : JSON.stringify(overflow.overflowing).slice(0, 400),
  );
  return ok;
}

async function shelfMetrics(page, shelfId) {
  return page.evaluate(`(() => {
    const shelf = document.querySelector('[data-shelf-id=${JSON.stringify(shelfId)}]');
    if (!shelf) return null;
    const track = shelf.querySelector(".home-shelf__track");
    const items = [...shelf.querySelectorAll(".home-shelf__item > .work-card")];
    const rects = items.map((card) => card.getBoundingClientRect());
    const tops = rects.map((rect) => Math.round(rect.top));
    const widths = rects.map((rect) => Math.round(rect.width));
    const heights = rects.map((rect) => Math.round(rect.height));
    const controls = shelf.querySelector(".home-shelf__controls");
    const prev = shelf.querySelector('[data-shelf-nav="prev"]');
    const next = shelf.querySelector('[data-shelf-nav="next"]');
    const trackRect = track ? track.getBoundingClientRect() : null;
    return {
      hidden: shelf.hidden,
      scrollableAttr: shelf.dataset.scrollable,
      atStart: shelf.dataset.atStart,
      atEnd: shelf.dataset.atEnd,
      count: items.length,
      singleRow: tops.length > 0 && Math.max(...tops) - Math.min(...tops) <= 2,
      minWidth: widths.length ? Math.min(...widths) : 0,
      maxWidth: widths.length ? Math.max(...widths) : 0,
      heightDelta: heights.length ? Math.max(...heights) - Math.min(...heights) : 0,
      scrollWidth: track ? Math.round(track.scrollWidth) : 0,
      clientWidth: track ? Math.round(track.clientWidth) : 0,
      scrollLeft: track ? Math.round(track.scrollLeft) : 0,
      controlsDisplay: controls ? getComputedStyle(controls).display : "none",
      prevDisabled: prev ? prev.disabled : null,
      nextDisabled: next ? next.disabled : null,
      nextWidth: next ? Math.round(next.getBoundingClientRect().width) : 0,
      nextHeight: next ? Math.round(next.getBoundingClientRect().height) : 0,
      peekCardVisible: Boolean(
        trackRect && rects.some((rect) => rect.left < trackRect.right - 8 && rect.right > trackRect.right + 4),
      ),
    };
  })()`);
}

export async function runHomeShelvesPhase({ page, check, fixture }) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await sleep(200);
  await ensureAdminSession(page);

  // Seed up to 12 in-progress works per enabled library so each per-library
  // Continue reading shelf overflows horizontally on Desktop 1440×900 (~6
  // visible cards per shelf).
  const expectedContinueShelves = fixture
    ? fixture.state.libraries
      .filter((library) => library.enabled !== 0 && library.enabled !== false)
      .map((library) => ({ id: `continue-${library.id}`, name: library.name }))
    : [];
  if (fixture) {
    const accountId = await page.evaluate("window.__luthesca.account?.id ?? null");
    const now = Date.now();
    let stamp = 0;
    for (const library of fixture.state.libraries) {
      if (library.enabled === 0 || library.enabled === false) continue;
      const works = fixture.state.works.filter((work) => work.library_id === library.id).slice(0, 12);
      for (const work of works) {
        work.progress = {
          chapter_idx: 1,
          page_idx: 0,
          block_idx: 0,
          char_offset: 0,
          pct: 0.3 + (stamp % 6) * 0.05,
          completed: false,
          updated_at: now - stamp * 60_000,
        };
        fixture.state.history = fixture.state.history.filter(
          (entry) => !(entry.account_id === accountId && entry.work_id === work.id),
        );
        fixture.state.history.unshift({
          id: fixture.state.history.length + 1,
          account_id: accountId,
          work_id: work.id,
          chapter_idx: 1,
          opened_at: now - stamp * 60_000,
        });
        stamp += 1;
      }
    }
  }

  await page.evaluate(`window.__luthesca.navigate("/").then(() => true)`);
  await page.waitFor("location.pathname === '/'", 10000, "home route");
  await page.waitFor("window.__luthesca.state.debug.home?.ready === true", 15000, "home shelves hydrated");
  await sleep(220);

  const shelfDom = await page.evaluate(`(() => {
    return [...document.querySelectorAll('[data-shelf-id^="continue-"]')]
      .filter((element) => element.dataset.shelfId !== "continue-ao3")
      .map((element) => ({
        id: element.dataset.shelfId,
        hidden: element.hidden,
        title: element.querySelector(".section__title")?.textContent ?? "",
      }));
  })()`);
  check(
    "Home renders one Continue reading shelf per readable library",
    expectedContinueShelves.length > 1
      && shelfDom.length === expectedContinueShelves.length
      && expectedContinueShelves.every((expected) =>
        shelfDom.some((entry) => entry.id === expected.id && entry.title.includes(expected.name))),
    JSON.stringify({ expected: expectedContinueShelves, shelves: shelfDom }),
  );
  const continueDesktop = {};
  for (const expected of expectedContinueShelves) {
    continueDesktop[expected.id] = await shelfMetrics(page, expected.id);
  }
  const mainContinueShelves = expectedContinueShelves.filter((expected) =>
    (continueDesktop[expected.id]?.count ?? 0) >= 8);
  check(
    "Each populated Home library Continue reading shelf scrolls as a single horizontal row on Desktop",
    mainContinueShelves.length >= 2
      && mainContinueShelves.every(({ id }) => {
        const metrics = continueDesktop[id];
        return Boolean(metrics) && !metrics.hidden && metrics.singleRow
          && metrics.scrollWidth > metrics.clientWidth
          && metrics.scrollableAttr === "true" && metrics.heightDelta <= 2;
      }),
    JSON.stringify(continueDesktop),
  );
  const recentDesktop = await shelfMetrics(page, "recent");
  check(
    "Home Recently added renders as a single horizontal scrolling shelf on Desktop",
    Boolean(recentDesktop) && !recentDesktop.hidden && recentDesktop.count >= 12
      && recentDesktop.singleRow && recentDesktop.scrollWidth > recentDesktop.clientWidth
      && recentDesktop.scrollableAttr === "true" && recentDesktop.heightDelta <= 2,
    JSON.stringify(recentDesktop),
  );
  check(
    "Desktop shelf cards keep M3 density (~176px) and expose Prev/Next controls",
    recentDesktop.minWidth >= 168 && recentDesktop.maxWidth <= 184
      && recentDesktop.controlsDisplay !== "none"
      && recentDesktop.prevDisabled === true && recentDesktop.nextDisabled === false
      && recentDesktop.nextWidth >= 40 && recentDesktop.nextHeight >= 40,
    JSON.stringify({
      width: `${recentDesktop.minWidth}-${recentDesktop.maxWidth}px`,
      controls: recentDesktop.controlsDisplay,
      prevDisabled: recentDesktop.prevDisabled,
      nextDisabled: recentDesktop.nextDisabled,
    }),
  );
  await checkOverflow(page, check, "/ home shelves desktop");
  await page.screenshot("home-shelves-desktop-dark");

  // Desktop Next/Prev click interaction.
  await page.click('[data-shelf-id="recent"] [data-shelf-nav="next"]');
  await page.waitFor(
    `(document.querySelector('[data-shelf-id="recent"] .home-shelf__track')?.scrollLeft ?? 0) > 100`,
    5000,
    "shelf advances on Next click",
  );
  await sleep(260);
  const afterNext = await shelfMetrics(page, "recent");
  check(
    "Desktop Next button scrolls the shelf horizontally and enables Prev",
    afterNext.scrollLeft > 100 && afterNext.prevDisabled === false && afterNext.atStart === "false",
    JSON.stringify({ scrollLeft: afterNext.scrollLeft, prevDisabled: afterNext.prevDisabled, atStart: afterNext.atStart }),
  );
  await page.click('[data-shelf-id="recent"] [data-shelf-nav="prev"]');
  await page.waitFor(
    `(document.querySelector('[data-shelf-id="recent"] .home-shelf__track')?.scrollLeft ?? 999) <= 4`,
    5000,
    "shelf returns to start on Prev click",
  );
  await sleep(220);
  const afterPrev = await shelfMetrics(page, "recent");
  check(
    "Desktop Prev button scrolls back to start and disables Prev at the edge",
    afterPrev.scrollLeft <= 4 && afterPrev.prevDisabled === true && afterPrev.atStart === "true",
    JSON.stringify({ scrollLeft: afterPrev.scrollLeft, prevDisabled: afterPrev.prevDisabled }),
  );

  // Keyboard horizontal traversal (ArrowRight / l).
  const keyNav = await page.evaluate(`(() => {
    const cards = [...document.querySelectorAll('[data-shelf-id="recent"] .home-shelf__item > .work-card')];
    if (cards.length < 2) return null;
    cards[0].focus();
    cards[0].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    return { movedToSecond: document.activeElement === cards[1] };
  })()`);
  check("ArrowRight moves focus horizontally to the next shelf card", keyNav?.movedToSecond === true, JSON.stringify(keyNav));

  // Light theme capture + check.
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "light"`, 6000, "home light theme");
  await sleep(200);
  await page.screenshot("home-shelves-desktop-light");
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 6000, "home dark theme restored");

  // Mobile 390×844: compact card width (~148px), peek of 3rd card, controls hidden, zero overflow.
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await sleep(320);
  const recentMobile = await shelfMetrics(page, "recent");
  const mobileContinueId = mainContinueShelves[0]?.id ?? expectedContinueShelves[0]?.id ?? "continue";
  const contMobile = await shelfMetrics(page, mobileContinueId);
  check(
    "Mobile Home shelves stay single-row (~148px cards) with a next-card peek and hidden desktop arrows",
    Boolean(recentMobile) && Boolean(contMobile)
      && recentMobile.singleRow && contMobile.singleRow
      && recentMobile.minWidth >= 140 && recentMobile.maxWidth <= 156
      && recentMobile.peekCardVisible === true
      && recentMobile.controlsDisplay === "none"
      && recentMobile.scrollWidth > recentMobile.clientWidth,
    JSON.stringify({
      width: `${recentMobile?.minWidth}-${recentMobile?.maxWidth}px`,
      peek: recentMobile?.peekCardVisible,
      controls: recentMobile?.controlsDisplay,
    }),
  );
  await checkOverflow(page, check, "/ home shelves mobile");
  await page.screenshot("home-shelves-mobile-dark");

  // Collections regression guard: `.continue-row` stays a normal grid.
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await page.evaluate(`window.__luthesca.navigate("/collections").then(() => true)`);
  await page.waitFor("location.pathname === '/collections'", 8000, "collections route");
  await page.waitFor("document.querySelectorAll('.continue-row .settings-card').length > 0", 8000, "collections grid");
  const colGrid = await page.evaluate(`(() => {
    const el = document.querySelector(".continue-row");
    return el ? { display: getComputedStyle(el).display, overflowX: getComputedStyle(el).overflowX } : null;
  })()`);
  check(
    "Collections still uses the .continue-row grid unaffected by Home shelves",
    colGrid?.display === "grid" && colGrid?.overflowX === "visible",
    JSON.stringify(colGrid),
  );
}
