/**
 * Luthesca T4.3 — headless shell E2E phases (Desktop 1440×900 + Mobile 390×844).
 *
 * Extracted from `shell-e2e.mjs` to respect the <800 LOC file ceiling. Each
 * `check*` phase assumes an already-booted page and reports assertions through
 * the injected `check(name, ok, detail)` collector; the runner owns Chromium,
 * the fixture lifecycle, console/network capture and the exit code.
 *
 * No npm dependencies; Chromium is driven over CDP using Node built-ins.
 */

import { readFile } from "node:fs/promises";
import path from "node:path";

import {
  HELPERS_EXPRESSION,
  sleep,
} from "./audit-support.mjs";
import { checkFixtureContractAudit, checkSourceHygiene } from "./e2e-audits.mjs";
import { checkReaderF2, checkReaderPaginated, checkReaderResume } from "./reader_novel_shell_phase.mjs";

export const DESKTOP = { width: 1440, height: 900 };
export const MOBILE = { width: 390, height: 844 };

const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca"; // 8 chars = server minimum

/** Injected by runShellPhases() — module-level so the phases stay terse. */
let check = () => {};
let fixture = null;
let client = null;
let targetBase = "";

async function waitForNode(fn, timeoutMs = 8000, label = "node condition") {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await fn()) return true;
    } catch (error) {
      lastError = error;
    }
    await sleep(80);
  }
  throw new Error(`Timed out waiting for ${label}${lastError ? ` (${lastError.message})` : ""}`);
}

const EXPECTED_HTTP = [
  { status: 401, includes: "/api/v1/auth/me" },
  { status: 401, includes: "/api/v1/auth/login" },
  { status: 410, includes: "/api/v1/setup" },
  { status: 404, includes: "/api/v1/series/series-hollow" },
];

export function isExpectedHttp(status, url) {
  if (status === 304) return true;
  return EXPECTED_HTTP.some((entry) => entry.status === status && url.includes(entry.includes));
}

async function waitReady(page) {
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "app ready");
  await page.evaluate("window.__luthesca.ready.then(() => true)");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "first route rendered");
}

async function waitRoute(page, pathname, timeout = 15000) {
  await page.waitFor(`location.pathname === ${JSON.stringify(pathname)}`, timeout, `route ${pathname}`);
  await sleep(120);
}

async function navigate(page, target) {
  const pathname = target.split("?")[0];
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(target)}).then(() => true)`);
  await waitRoute(page, pathname);
  await sleep(180);
}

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

async function clickByText(page, containerSelector, text) {
  return page.evaluate(`(() => {
    const scope = document.querySelector(${JSON.stringify(containerSelector)}) ?? document;
    const target = [...scope.querySelectorAll("button, a")].find((element) => element.textContent.trim().includes(${JSON.stringify(text)}));
    if (!target) return false;
    target.click();
    return true;
  })()`);
}

async function checkOverflow(page, label) {
  const overflow = await page.evaluate("__audit.overflow()");
  const ok = overflow.overflowing.length === 0 && overflow.scrollWidth <= overflow.viewportWidth + 1;
  check(`zero horizontal overflow — ${label}`, ok, ok ? `${overflow.viewportWidth}px viewport` : JSON.stringify(overflow.overflowing).slice(0, 500));
  return ok;
}

async function pressSlash(page) {
  const base = { key: "/", code: "Slash", windowsVirtualKeyCode: 191, nativeVirtualKeyCode: 191, text: "/", unmodifiedText: "/" };
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", ...base });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: "/", code: "Slash", windowsVirtualKeyCode: 191, nativeVirtualKeyCode: 191 });
  await sleep(160);
}

/* ------------------------------------------------------------------------- */
/* Test phases                                                               */
/* ------------------------------------------------------------------------- */
async function checkStaticAssets(origin) {
  const indexResponse = await fetch(`${origin}/`);
  const indexBody = await indexResponse.text();
  check("fixture serves /index.html", indexResponse.status === 200 && indexBody.includes('id="app-shell"'), `${indexResponse.status}`);
  check("index.html declares the T4.2 + T4.3 stylesheets", ["/css/tokens.css", "/css/layout.css", "/css/components.css", "/css/shell.css", "/css/views.css", "/css/surfaces.css"].every((href) => indexBody.includes(href)));
  check("index.html has strict CSP meta + no inline handlers", /Content-Security-Policy/.test(indexBody) && !/\son[a-z]+=/i.test(indexBody));
  check("index.html loads a single ES-module entry", (indexBody.match(/<script/g) ?? []).length === 1);
  for (const [label, asset] of [
    ["tokens.css", "/css/tokens.css"],
    ["layout.css", "/css/layout.css"],
    ["components.css", "/css/components.css"],
    ["shell.css", "/css/shell.css"],
    ["views.css", "/css/views.css"],
    ["surfaces.css", "/css/surfaces.css"],
    ["app.js", "/js/app.js"],
    ["components.js", "/js/components.js"],
    ["wasm glue", "/wasm/luthesca_wasm.js"],
    ["wasm binary", "/wasm/luthesca_wasm_bg.wasm"],
  ]) {
    const response = await fetch(`${origin}${asset}`);
    check(`static asset served — ${label}`, response.status === 200, `${response.status} · ${asset}`);
  }
}

async function bootApp(page) {
  const loaded = client.waitFor("Page.loadEventFired", () => true, 45000);
  await page.send("Page.navigate", { url: `${targetBase}/` });
  await loaded;
  await page.evaluate(HELPERS_EXPRESSION);
  await page.waitFor("document.readyState === 'complete'", 20000);
  await waitReady(page);
  await page.waitFor("!document.getElementById('boot-splash')", 8000, "boot splash removed").catch(() => false);
  const boot = await page.evaluate(`(() => ({
    splashGone: !document.getElementById("boot-splash"),
    fatalHidden: document.getElementById("fatal-error")?.hidden !== false,
    appShell: Boolean(document.getElementById("app-shell")),
    menuCount: document.querySelectorAll('[role="menu"]').length,
    dialogs: document.querySelectorAll("dialog").length,
    snackbarLive: document.querySelector(".snackbar-host")?.getAttribute("aria-live"),
    title: document.title,
  }))()`);
  check("app boots with no fatal panel and splash removed", boot.splashGone && boot.fatalHidden, JSON.stringify(boot));
  check("semantic shell landmarks present (app-shell, menus, dialogs, snackbar)", boot.appShell && boot.menuCount >= 1 && boot.dialogs >= 2 && boot.snackbarLive === "polite", JSON.stringify({ menus: boot.menuCount, dialogs: boot.dialogs }));
  check("document title set by the shell", /Luthesca/.test(boot.title), boot.title);
  const sheets = await page.evaluate(`Array.from(document.styleSheets).map((sheet) => { let rules = -1; try { rules = sheet.cssRules.length; } catch { rules = -2; } return { href: sheet.href, rules }; })`);
  const external = sheets.filter((sheet) => sheet.href && sheet.href.endsWith(".css"));
  // Nine layers: the reader's paged surface is split into reader_paged.css (LOC gate).
  const expectedSheets = ["tokens.css", "layout.css", "components.css", "shell.css", "views.css", "surfaces.css", "reader.css", "reader_paged.css", "reader_manga.css"];
  const loadedSheets = external.map((sheet) => sheet.href.split("/").pop());
  check("all nine CSS layers load and parse without fatal errors", expectedSheets.every((name) => loadedSheets.includes(name)) && external.every((sheet) => sheet.rules > 0), JSON.stringify(sheets.map((sheet) => ({ file: sheet.href?.split("/").pop(), rules: sheet.rules }))));
}

async function checkBreakpointDesktop(page) {
  const layout = await page.evaluate(`(() => {
    const style = (id) => getComputedStyle(document.getElementById(id));
    return {
      windowSize: document.documentElement.dataset.windowSize,
      bottom: style("nav-bottom").display,
      rail: style("nav-rail").display,
      drawer: style("nav-drawer").display,
      bottomPosition: style("nav-bottom").position,
      drawerWidth: document.getElementById("nav-drawer").getBoundingClientRect().width,
      drawerItems: document.querySelectorAll("#nav-drawer-list [data-nav-id]").length,
      railItems: document.querySelectorAll("#nav-rail-list [data-nav-id]").length,
      activeDrawer: document.querySelector('#nav-drawer-list [aria-current="page"]')?.dataset.navId ?? null,
    };
  })()`);
  check("Desktop ≥1200px uses the expanded drawer (rail/bottom hidden)", layout.drawer !== "none" && layout.rail === "none" && layout.bottom === "none", JSON.stringify(layout));
  check("drawer is 240px wide with a full labelled destination list", Math.round(layout.drawerWidth) === 240 && layout.drawerItems >= 6, `${layout.drawerWidth}px · ${layout.drawerItems} items`);
  check("active route is marked with aria-current=page", layout.activeDrawer === "library", layout.activeDrawer ?? "none");
  check("M3 window size class exposed for CSS/tests", layout.windowSize === "large", layout.windowSize);
}

async function checkSetupFlow(page) {
  await waitRoute(page, "/setup");
  const setup = await page.evaluate(`(() => ({
    heading: document.querySelector(".auth-card__title")?.textContent ?? "",
    fields: ["setup-username", "setup-display-name", "setup-password", "setup-password-confirm"].every((id) => Boolean(document.getElementById(id))),
    submit: Boolean(document.querySelector(".auth-form button[type=submit]")),
    anonymous: document.documentElement.dataset.auth,
    passwordMin: document.getElementById("setup-password")?.getAttribute("minlength"),
    passwordHint: document.getElementById("setup-password-hint")?.textContent ?? "",
  }))()`);
  check("/setup renders the one-time admin creation card", /Welcome to Luthesca/.test(setup.heading) && setup.fields && setup.submit && setup.passwordMin === "8" && /at least 8/i.test(setup.passwordHint), JSON.stringify(setup));
  check("boot with zero accounts routes anonymous users to /setup", setup.anonymous === "anonymous");
  await checkOverflow(page, "/setup desktop");
  await setInput(page, "#setup-username", "admin");
  await setInput(page, "#setup-display-name", "Library Admin");
  await setInput(page, "#setup-password", ADMIN_PASSWORD);
  await setInput(page, "#setup-password-confirm", ADMIN_PASSWORD);
  await page.click(".auth-form button[type=submit]");
  await waitRoute(page, "/login");
  check("/setup POST → redirects to /login", true);
  if (fixture) {
    check("/setup created exactly one admin account", fixture.state.accounts.length === 1 && fixture.state.accounts[0].role === "admin", `${fixture.state.accounts.length} accounts`);
    const setupStatus = await fetch(`${targetBase}/api/v1/setup`);
    const setupBody = await setupStatus.json().catch(() => null);
    check("setup endpoint reports needs_setup=false after the first admin", setupStatus.status === 200 && setupBody?.needs_setup === false, JSON.stringify(setupBody));
  }
}

async function checkLoginFlow(page) {
  const prefill = await page.evaluate(`document.getElementById("login-username")?.value ?? ""`);
  check("login form is prefilled from the setup flow", prefill === "admin", prefill);
  await setInput(page, "#login-username", ADMIN_USER);
  await setInput(page, "#login-password", ADMIN_PASSWORD);
  await page.click(".auth-form button[type=submit]");
  await waitRoute(page, "/library");
  await page.waitFor("Boolean(window.__luthesca.state.debug.library)", 15000, "library loaded");
  const session = await page.evaluate(`(() => ({
    account: window.__luthesca.account?.username ?? null,
    role: window.__luthesca.account?.role ?? null,
    auth: document.documentElement.dataset.auth,
    accountPillVisible: !document.getElementById("account-button")?.hidden,
    csrf: window.__luthesca.api.getCsrfToken(),
    cookieVisible: document.cookie.includes("luthesca_session"),
  }))()`);
  check("/login authenticates and lands on /library", session.auth === "authenticated" && session.account === ADMIN_USER, JSON.stringify(session));
  check("account menu pill shows the signed-in admin", session.accountPillVisible && session.role === "admin");
  check(
    "CSRF token is a 256-bit hex token (server middleware contract)",
    typeof session.csrf === "string" && /^[0-9a-f]{64}$/.test(session.csrf),
    `${(session.csrf ?? "").slice(0, 12)}… (${(session.csrf ?? "").length} chars)`,
  );
  const cookieJar = await page.send("Network.getAllCookies", {});
  const sessionCookie = (cookieJar.cookies ?? []).find((cookie) => cookie.name === "luthesca_session");
  check(
    "session cookie is `luthesca_session`, HttpOnly and SameSite=Lax",
    Boolean(sessionCookie) && sessionCookie.httpOnly === true && String(sessionCookie.sameSite ?? "").toLowerCase() === "lax" && session.cookieVisible === false,
    JSON.stringify(sessionCookie ? { name: sessionCookie.name, httpOnly: sessionCookie.httpOnly, sameSite: sessionCookie.sameSite } : null),
  );
}

async function checkLibrary(page) {
  await page.waitFor("Boolean(window.__luthesca.state.debug.library) && window.__luthesca.state.debug.library.loaded > 0", 20000, "library page loaded");
  const grid = await page.evaluate(`(async () => {
    const debug = window.__luthesca.state.debug.library;
    const status = document.querySelector(".grid-status")?.textContent?.trim() ?? "";
    return {
      debug,
      mounted: document.querySelectorAll(".virtual-grid__item").length,
      cards: document.querySelectorAll(".work-card").length,
      status,
      total: Number(document.getElementById("view-root").querySelector(".virtual-grid")?.dataset.total ?? 0),
      progressBars: document.querySelectorAll(".work-card [role=progressbar]").length,
      coverImages: document.querySelectorAll(".work-card__cover img").length,
    };
  })()`);
  check("library renders works from /api/v1/works", grid.cards > 0 && grid.debug.loaded > 0, `${grid.cards} cards · ${grid.debug.loaded} loaded`);
  check("virtualized grid mounts a bounded window (≤60 nodes)", grid.mounted >= 6 && grid.mounted <= 60, `${grid.mounted} mounted / ${grid.debug.total} works`);
  check("grid uses WASM GridCalculator when the package is served", grid.debug.source === "wasm", `${grid.debug.source} · ${grid.debug.columns} columns`);
  check("library grid has 4–8 responsive columns on Desktop", grid.debug.columns >= 4 && grid.debug.columns <= 8, `${grid.debug.columns} columns`);
  check("work cards expose covers + reading progress bars", grid.coverImages > 0 && grid.progressBars > 0, `${grid.coverImages} covers / ${grid.progressBars} progress bars`);
  check("library status line reports the paginated catalog position", /Showing \d+ (of \d+ )?works/.test(grid.status), grid.status);
  await checkOverflow(page, "/library desktop");
  await page.screenshot("t43-desktop-library");

  // Keyset pagination on near-end scroll.
  const before = grid.debug.loaded;
  await page.evaluate("window.scrollTo(0, document.documentElement.scrollHeight)");
  await sleep(500);
  await page.waitFor(`(window.__luthesca.state.debug.library?.loaded ?? 0) > ${before}`, 15000, "next catalog page");
  const after = await page.evaluate("window.__luthesca.state.debug.library.loaded");
  const mountedAfter = await page.evaluate("document.querySelectorAll('.virtual-grid__item').length");
  check("keyset cursor appends the next page on scroll", after > before, `${before} → ${after}`);
  check("mounted node count stays bounded after paging", mountedAfter <= 60, `${mountedAfter} nodes`);
  await page.evaluate("window.scrollTo(0, 0)");

  // Media-type filter chip (T4.2 single-select group).
  await page.click('[data-media-type="manga"]');
  await page.waitFor("window.__luthesca.state.debug.library?.mediaType === 'manga'", 10000, "manga filter");
  const filtered = await page.evaluate("window.__luthesca.state.debug.library");
  check("media-type filter chip refetches filtered results", filtered.mediaType === "manga" && filtered.loaded > 0, JSON.stringify(filtered).slice(0, 200));
  await page.click('[data-media-type=""]');
  await sleep(400);

  // Sort split button.
  await page.click(".split-button__trigger");
  await page.waitFor(`document.getElementById("menu-library-sort").matches(":popover-open")`, 5000, "sort menu");
  await page.click('#menu-library-sort [data-value="title"]');
  await page.waitFor("window.__luthesca.state.debug.library?.sort === 'title'", 10000, "title sort");
  check("sort split button applies and reloads the grid", true);
}

async function checkSearch(page) {
  await pressSlash(page);
  await page.waitFor(`document.getElementById("search-dialog").open === true`, 5000, "search dialog opens via /");
  const focus = await page.evaluate("document.activeElement?.id");
  check("`/` opens the hybrid search <dialog> and focuses the input", focus === "search-input", focus);
  await setInput(page, "#search-input", "lantern");
  if (fixture) {
    await waitForNode(() => fixture.state.searchQueries.some((entry) => entry.q === "lantern"), 8000, "search request observed");
    check("live search issues GET /api/v1/search per keystroke", fixture.state.searchQueries.some((entry) => entry.q === "lantern"), `${fixture.state.searchQueries.length} queries`);
  }
  await page.waitFor(`document.querySelectorAll("#search-results [role=option]").length > 0`, 8000, "search results");
  const searchState = await page.evaluate(`(() => ({
    results: document.querySelectorAll("#search-results [role=option]").length,
    position: document.getElementById("search-position")?.textContent?.trim() ?? "",
    status: document.getElementById("search-status")?.textContent?.trim() ?? "",
    selected: document.querySelectorAll('#search-results [aria-selected="true"]').length,
  }))()`);
  check("search streams results with [i/N] position feedback", searchState.results > 0 && /^\[1\/\d+\]/.test(searchState.position) && searchState.selected === 1, JSON.stringify(searchState));
  await page.pressKey("ArrowDown");
  const positionAfter = await page.evaluate("document.getElementById('search-position').textContent.trim()");
  check("ArrowDown moves the [i/N] selection", /^\[2\//.test(positionAfter), positionAfter);
  await page.pressKey("ArrowUp");
  await page.screenshot("t43-desktop-search");
  await page.pressKey("Enter");
  await page.waitFor("location.pathname.startsWith('/works/')", 8000, "search result navigation");
  check("Enter navigates to the selected work", true, await page.evaluate("location.pathname"));
}

async function checkSeries(page) {
  await navigate(page, "/works/w0002");
  await page.waitFor("document.querySelectorAll('.chapter-row').length > 0", 12000, "series chapters");
  // PaletteMotion is applied asynchronously once the WASM theme engine is up.
  await page.waitFor("document.documentElement.classList.contains('palette-motion')", 12000, "PaletteMotion applied");
  const series = await page.evaluate(`(() => {
    const layout = document.querySelector(".series-layout");
    const columns = getComputedStyle(layout).gridTemplateColumns.split(" ").filter(Boolean);
    return {
      columns: columns.length,
      chapters: document.querySelectorAll(".chapter-row").length,
      title: document.querySelector(".page-title, .series-hero__title")?.textContent ?? "",
      splitMain: document.querySelector(".split-button--filled .split-button__label")?.textContent ?? "",
      palette: document.documentElement.style.getPropertyValue("--md-sys-color-primary").trim(),
      surfaceContainer: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-color-surface-container").trim(),
      surfaceNotBlack: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-color-surface-container").trim() !== "#000000",
      paletteMotionClass: document.documentElement.classList.contains("palette-motion"),
      progressBars: document.querySelectorAll(".series-hero [role=progressbar]").length,
    };
  })()`);
  check("series detail renders the stacked ↔ split 2-pane layout", series.columns === 2, `${series.columns} columns`);
  check("series detail lists the chapter index", series.chapters >= 2, `${series.chapters} chapters`);
  check("series hero offers the [Continue | ▾] filled split button", /Continue|Start reading/.test(series.splitMain), series.splitMain);
  check("cover-adaptive palette applied through WASM PaletteMotion", Boolean(series.palette) && series.paletteMotionClass, `${series.palette || "no var"} · motion=${series.paletteMotionClass}`);
  check("server palette role maps apply through applyArgbs without black token fill-in", series.surfaceNotBlack, `surface-container=${series.surfaceContainer}`);
  await checkOverflow(page, "/works desktop");
  await page.screenshot("t43-desktop-series");

  // Partial server palette maps (w0003 ships only a few roles) must fall back
  // to the cover seed instead of painting missing roles black.
  await navigate(page, "/works/w0003");
  await page.waitFor("document.querySelector('.series-layout') !== null && document.documentElement.classList.contains('palette-motion')", 15000, "fallback palette");
  const fallback = await page.evaluate(`(() => ({
    surface: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-color-surface-container").trim(),
    primary: document.documentElement.style.getPropertyValue("--md-sys-color-primary").trim(),
  }))()`);
  check("partial server palette maps fall back to the cover seed", fallback.surface !== "#000000" && Boolean(fallback.primary), JSON.stringify(fallback));
  await navigate(page, "/works/w0002");
  await page.waitFor("document.querySelectorAll('.chapter-row').length > 0", 12000, "series chapters after fallback probe");

  // Chapter navigation into the reader.
  await page.click(".chapter-row");
  await page.waitFor("location.pathname.startsWith('/reader/')", 10000, "reader route");
  check("chapter row navigates into the reader route", true, await page.evaluate("location.pathname + location.search"));
}

async function checkReader(page) {
  await page.waitFor("document.querySelector('.novel-reader') !== null", 20000, "novel reader mounted");
  await page.waitFor("document.querySelectorAll('.novel-block:not(.novel-block--gap)').length > 0", 15000, "novel chapter blocks painted");
  const reader = await page.evaluate(`(() => ({
    pipeline: document.documentElement.dataset.readerPipeline,
    hasNovel: Boolean(document.querySelector(".novel-reader")),
    hasManga: Boolean(document.querySelector(".manga-reader")),
    blocks: document.querySelectorAll(".novel-block").length,
    preset: document.querySelector(".novel-reader")?.dataset.readingPreset ?? null,
    kicker: document.querySelector(".novel-reader__kicker")?.textContent ?? "",
    hud: Boolean(document.querySelector('[data-novel-action="settings"]')),
    mode: document.querySelector(".novel-reader")?.dataset.mode ?? null,
  }))()`);
  check(
    "text render_pipeline mounts the T5.3 novel reader (not the pages engine)",
    reader.pipeline === "text" && reader.hasNovel && !reader.hasManga,
    JSON.stringify(reader),
  );
  check("novel reader renders the tokenized chapter as blocks", reader.blocks >= 2, `${reader.blocks} blocks`);
  check("novel reader applies the warm-paper reading preset by default", reader.preset === "warm-paper", reader.preset);
  check(
    "novel reader shows chapter context + HUD and defaults to continuous scroll",
    /Chapter \d+ of \d+/.test(reader.kicker) && reader.hud && reader.mode === "continuous",
    `${reader.kicker} · mode=${reader.mode} · hud=${reader.hud}`,
  );

  const prefetchConfig = await page.evaluate("window.__luthesca.config.textCacheAutoPrefetch");
  check("F1: TextCache autoPrefetch default is 2 chapters ahead", prefetchConfig === 2, String(prefetchConfig));
  if (fixture) {
    await waitForNode(async () => {
      const stats = await page.evaluate("window.__luthesca.cache.stats().then((s) => s)");
      return stats.chapters >= 2;
    }, 15000, "autoPrefetch fills [N+1, N+2] via the novel reader");
    const stats = await page.evaluate("window.__luthesca.cache.stats().then((s) => s)");
    check("F1: novel reader prefetched [N+1, N+2] chapters through TextCache", stats.chapters >= 2, JSON.stringify({ chapters: stats.chapters, sizeBytes: stats.sizeBytes }));
  }

  await page.evaluate(`document.querySelector('[data-novel-action="settings"]')?.click()`);
  await page.waitFor(`document.getElementById("novel-settings")?.open === true`, 5000, "novel settings sheet");
  await page.click('.novel-preset[data-preset="sepia"]');
  const preset = await page.evaluate(`document.querySelector(".novel-reader")?.dataset.readingPreset ?? null`);
  check("novel reader settings switch the reading preset", preset === "sepia", preset);
  await page.click("#novel-settings .novel-settings__close");
  await sleep(150);
  await checkOverflow(page, "/reader desktop");
  await page.screenshot("t43-desktop-reader");

  const before = fixture ? fixture.state.progressPuts.length : 0;
  await page.evaluate("window.scrollTo(0, document.documentElement.scrollHeight)");
  await sleep(3600); // client save throttle (3 s) + debounce
  if (fixture) {
    check("reader persists continuous-scroll progress via PUT /api/v1/progress", fixture.state.progressPuts.length > before, `${fixture.state.progressPuts.length - before} updates`);
  }
}

async function checkMangaReader(page) {
  await navigate(page, "/reader/w0001");
  await page.waitFor("document.querySelector('.manga-reader') !== null", 20000, "manga reader mounted");
  await page.waitFor("document.querySelector('.manga-reader__canvas') !== null", 10000, "manga canvas");
  const manga = await page.evaluate(`(() => ({
    pipeline: document.documentElement.dataset.readerPipeline,
    hasManga: Boolean(document.querySelector(".manga-reader")),
    hasNovel: Boolean(document.querySelector(".novel-reader")),
    canvas: Boolean(document.querySelector(".manga-reader__canvas")),
    hud: Boolean(document.querySelector('[data-action="next"]')),
    mode: document.querySelector(".manga-reader")?.dataset.mode ?? null,
    counter: document.querySelector(".manga-reader__counter")?.textContent?.trim() ?? "",
    rootHeight: Math.round(document.querySelector(".manga-reader")?.getBoundingClientRect().height ?? 0),
  }))()`);
  check(
    "pages render_pipeline mounts the T5.2 manga reader (not the novel engine)",
    manga.pipeline === "pages" && manga.hasManga && !manga.hasNovel,
    JSON.stringify(manga),
  );
  check("manga reader renders its canvas stage + HUD", manga.canvas && manga.hud && manga.rootHeight > 200, JSON.stringify(manga));
  check("manga reader starts in single-page mode with a page counter", manga.mode === "single" && /\d+ \/ \d+/.test(manga.counter), `${manga.mode} · ${manga.counter}`);
  await checkOverflow(page, "/reader pages desktop");
  await page.screenshot("t43-desktop-reader-manga");
  if (fixture) {
    const pageRequests = fixture.state.requests.filter((entry) => /^\/api\/v1\/works\/w0001\/pages\//.test(entry.path));
    check("manga reader fetched page bitmaps through GET /works/{id}/pages/{idx}", pageRequests.length > 0, `${pageRequests.length} page requests`);
  }
  await navigate(page, "/library");
}

async function checkCollectionsAndHistory(page) {
  await navigate(page, "/collections");
  await page.waitFor("document.querySelectorAll('.settings-card').length > 0", 10000, "collections list");
  const collections = await page.evaluate(`(() => ({
    cards: document.querySelectorAll(".settings-card").length,
    title: document.querySelector(".page-title")?.textContent ?? "",
  }))()`);
  check("collections index lists the account's collections", collections.cards >= 1 && collections.title === "Collections", JSON.stringify(collections));
  await checkOverflow(page, "/collections desktop");
  await page.click(".settings-card");
  await page.waitFor("location.pathname.startsWith('/collections/')", 8000, "collection detail route");
  await page.waitFor("document.querySelectorAll('.continue-row .work-card').length > 0", 8000, "collection works");
  const detailWorks = await page.evaluate("document.querySelectorAll('.continue-row .work-card').length");
  check("collection detail renders the ordered works", detailWorks >= 1, `${detailWorks} works`);
  await checkOverflow(page, "/collections/:id desktop");

  await navigate(page, "/history");
  await page.waitFor("Boolean(window.__luthesca.state.debug.history)", 12000, "history view");
  const history = await page.evaluate(`(() => ({
    debug: window.__luthesca.state.debug.history,
    rows: document.querySelectorAll("#view-root .settings-card").length,
  }))()`);
  check("history view renders from GET /api/v1/history", history.rows > 0 && history.debug?.source === "history", JSON.stringify(history.debug));
  await checkOverflow(page, "/history desktop");
}

async function checkAdmin(page) {
  await navigate(page, "/admin");
  try {
    await page.waitFor("document.querySelectorAll('#admin-panel-accounts tbody tr').length > 0", 15000, "accounts table");
  } catch (error) {
    const diag = await page.evaluate(`(() => ({
      route: location.pathname,
      panel: document.getElementById("admin-panel-accounts")?.textContent?.slice(0, 240) ?? null,
      activeTab: document.querySelector("[data-admin-tab][aria-selected='true']")?.dataset.adminTab ?? null,
      debug: window.__luthesca?.state?.debug?.admin ?? null,
      accountsCalls: (window.__luthesca?.state?.debug?.requests ?? []).length,
    }))()`).catch(() => null);
    throw new Error(`${error.message} | ${JSON.stringify(diag)}`);
  }
  const accounts = await page.evaluate(`(() => ({
    rows: document.querySelectorAll("#admin-panel-accounts tbody tr").length,
    tabs: document.querySelectorAll("[data-admin-tab]").length,
    createButton: [...document.querySelectorAll("#admin-panel-accounts button")].some((button) => button.textContent.includes("Create account")),
  }))()`);
  check("admin accounts tab lists accounts with the accounts table", accounts.rows >= 1 && accounts.tabs === 3, JSON.stringify(accounts));
  check("admin account CRUD entry point present", accounts.createButton);

  // Create a reader account through the UI.
  await page.evaluate(`[...document.querySelectorAll("#admin-panel-accounts button")].find((button) => button.textContent.includes("Create account"))?.click()`);
  await page.waitFor("document.getElementById('create-username') !== null", 5000, "create account dialog");
  await setInput(page, "#create-username", "reader");
  await setInput(page, "#create-display", "Reader One");
  await setInput(page, "#create-password", "reader-pass-1");
  await page.evaluate(`[...document.querySelectorAll("dialog[open] button")].find((button) => button.textContent.includes("Create account"))?.click()`);
  if (fixture) {
    await waitForNode(() => fixture.state.accounts.length === 2, 10000, "second account created");
    check("admin console creates accounts through POST /api/v1/admin/accounts", fixture.state.accounts.length === 2, `${fixture.state.accounts.length} accounts`);
  }
  await page.waitFor(`document.querySelectorAll("#admin-panel-accounts tbody tr").length === 2`, 10000, "accounts table reload");
  // Disable the new account (PATCH) and confirm the fixture state.
  await page.evaluate(`(() => {
    const row = [...document.querySelectorAll("#admin-panel-accounts tbody tr")].find((tr) => tr.textContent.includes("@reader"));
    [...row.querySelectorAll("button")].find((button) => button.textContent.trim() === "Disable")?.click();
    return true;
  })()`);
  if (fixture) {
    await waitForNode(() => fixture.state.accounts.find((account) => account.username === "reader")?.is_active === 0, 10000, "account disabled");
    check("admin console toggles account status through PATCH /api/v1/admin/accounts", true);
    const disabledLogin = await fetch(`${targetBase}/api/v1/auth/login`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ username: "reader", password: "reader-pass-1" }),
    });
    check("disabled account login returns the same 401 as the server", disabledLogin.status === 401, String(disabledLogin.status));
  }

  // Libraries & scanner tab: live SSE wavy progress.
  await page.click('[data-admin-tab="libraries"]');
  await page.waitFor("document.getElementById('admin-panel-libraries')?.hidden === false", 8000, "libraries tab");
  await page.waitFor("document.querySelector('#admin-panel-libraries .progress-wavy') !== null", 8000, "scan wavy progress");
  await page.click("#admin-panel-libraries .split-button__main");
  if (fixture) {
    await waitForNode(() => fixture.state.scans.length === 1, 8000, "scan POST");
    check("admin Scan All triggers POST /api/v1/admin/scan", fixture.state.scans.length === 1);
    await waitForNode(() => fixture.state.scan.discovered > 0, 8000, "scan progress");
    check("live SSE scan events update discovered counts", fixture.state.scan.discovered > 0, `${fixture.state.scan.discovered} discovered`);
    const sse = await page.evaluate("window.__luthesca.state.debug.lastSseEvent");
    check("SSE events reach the client dispatcher", Boolean(sse?.type) && sse.type.startsWith("scan"), JSON.stringify(sse));
    const wavy = await page.evaluate(`(() => {
      const bar = document.querySelector("#admin-panel-libraries .progress-wavy");
      return { now: bar?.getAttribute("aria-valuenow"), max: bar?.getAttribute("aria-valuemax") };
    })()`);
    check("wavy progress exposes aria-valuenow", wavy.now !== null && wavy.max === "100", JSON.stringify(wavy));
  }
  await page.screenshot("t43-desktop-admin-scan");

  // System & batch queue tab.
  await page.click('[data-admin-tab="system"]');
  await page.waitFor("document.querySelectorAll('#admin-panel-system .stat-card').length >= 3", 10000, "diagnostics");
  const diagnostics = await page.evaluate(`(() => ({
    cards: document.querySelectorAll("#admin-panel-system .stat-card").length,
    text: document.getElementById("admin-panel-system")?.textContent ?? "",
  }))()`);
  check("system tab shows RSS / WAL / pool diagnostics", /RSS|Resident/i.test(diagnostics.text) && /WAL|checkpoint/i.test(diagnostics.text) && diagnostics.cards >= 3, `${diagnostics.cards} stats`);
  await page.evaluate(`[...document.querySelectorAll("#admin-panel-system button")].find((button) => button.textContent.includes("Checkpoint"))?.click()`);
  if (fixture) {
    await waitForNode(() => fixture.state.flushes.length === 1, 10000, "flush POST");
    check("Checkpoint (fsync) Now posts POST /api/v1/admin/flush", fixture.state.flushes.length === 1);
  }
  await checkOverflow(page, "/admin desktop");
}

async function checkAccountMenuAndTheme(page) {
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 5000, "account menu opens");
  await page.waitFor("__audit.activeItem()?.role === 'menuitem'", 4000, "account menu focus");
  const first = await page.evaluate("__audit.activeItem()");
  await page.pressKey("j");
  const second = await page.evaluate("__audit.activeItem()");
  check("account switcher menu opens with keyboard focus", first?.role === "menuitem" && second?.role === "menuitem" && second.text !== first.text, `${first?.text} → ${second?.text}`);
  await page.pressKey("Escape");
  await sleep(160);
  const closed = await page.evaluate(`(() => ({
    open: document.getElementById("menu-account").matches(":popover-open"),
    expanded: document.getElementById("account-button").getAttribute("aria-expanded"),
  }))()`);
  check("Escape closes the account menu and resets aria-expanded", closed.open === false && closed.expanded === "false", JSON.stringify(closed));

  const themeBefore = await page.evaluate("document.documentElement.dataset.theme");
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme !== ${JSON.stringify(themeBefore)}`, 5000, "theme toggles");
  const themeAfter = await page.evaluate("document.documentElement.dataset.theme");
  check("theme quick-toggle flips data-theme", themeAfter !== themeBefore, `${themeBefore} → ${themeAfter}`);
  await page.click("#theme-toggle");
  await sleep(200);
}

async function checkSettingsAndCache(page) {
  await navigate(page, "/settings");
  await page.waitFor("document.querySelectorAll('.cache-stats div').length >= 4", 15000, "settings cache stats");
  const settings = await page.evaluate(`(() => ({
    presets: document.querySelectorAll(".preset-card").length,
    cacheRows: document.querySelectorAll(".cache-stats div").length,
    clearButton: [...document.querySelectorAll("button")].some((button) => button.textContent.includes("Clear Text Cache")),
    prefetchText: document.body.textContent.match(/Prefetch: (\\d+)/)?.[1] ?? null,
  }))()`);
  check("settings exposes all five reading presets", settings.presets === 5, `${settings.presets} presets`);
  check("settings shows TextCache statistics + Clear Text Cache action", settings.cacheRows >= 4 && settings.clearButton, JSON.stringify(settings));
  check("F1: settings surfaces the autoPrefetch=2 default", settings.prefetchText === "2", String(settings.prefetchText));
  await checkOverflow(page, "/settings desktop");

  // Settings "Clear Text Cache" must call TextCache.clearAll().
  const beforeStats = await page.evaluate("window.__luthesca.cache.stats().then((s) => s)");
  check("TextCache is populated before clearing", beforeStats.count > 0, JSON.stringify({ count: beforeStats.count, sizeBytes: beforeStats.sizeBytes }));
  await page.evaluate(`[...document.querySelectorAll("button")].find((button) => button.textContent.includes("Clear Text Cache"))?.click()`);
  await page.waitFor(`Boolean(window.__luthesca.state.debug.settings?.cacheClearedAt)`, 8000, "cache cleared");
  const afterStats = await page.evaluate("window.__luthesca.cache.stats().then((s) => s)");
  check("Settings Clear Text Cache calls TextCache.clearAll()", afterStats.count === 0 && afterStats.sizeBytes === 0, JSON.stringify({ count: afterStats.count, sizeBytes: afterStats.sizeBytes }));

  // F3: queued rows from another account must block replay under this session.
  const f3 = await page.evaluate(`(async () => {
    const cache = window.__luthesca.cache;
    await cache.enqueueProgress({ accountId: "other-account", workId: "w0002", payload: { chapter_idx: 9, pct: 0.9 } });
    const pending = await cache.pendingProgressCount();
    const result = await window.__luthesca.flushProgressQueue();
    return { pending, result };
  })()`);
  check("F3: flush is blocked while queued rows belong to another account", f3.result?.blocked === true, JSON.stringify(f3));
  if (fixture) {
    const leaked = fixture.state.progressPuts.filter((entry) => Number(entry.payload?.chapter_idx) === 9);
    check("F3: no cross-account progress PUT leaks", leaked.length === 0, `${leaked.length} leaked`);
  }
  const clearedQueue = await page.evaluate(`(async () => {
    await window.__luthesca.cache.clearAll({ includeProgressQueue: true });
    return await window.__luthesca.cache.pendingProgressCount();
  })()`);
  check("offline progress queue can be cleared explicitly", clearedQueue === 0, String(clearedQueue));

  // Beacon writes: the server accepts `?csrf_token=<256-bit hex>` because
  // navigator.sendBeacon cannot set headers.
  const beaconToken = await page.evaluate(`(() => window.__luthesca.api.getCsrfToken())()`);
  check("beacon CSRF token is 256-bit hex", typeof beaconToken === "string" && /^[0-9a-f]{64}$/.test(beaconToken), `${(beaconToken ?? "").length} chars`);
  if (fixture) {
    const baseline = fixture.state.progressPuts.length;
    const sent = await page.evaluate(`(() => {
      const token = window.__luthesca.api.getCsrfToken();
      const body = new Blob([JSON.stringify({ chapter_idx: 7, page_idx: 0, pct: 0.77 })], { type: "application/json" });
      return navigator.sendBeacon("/api/v1/progress/w0002?csrf_token=" + encodeURIComponent(token), body);
    })()`);
    const seen = () => fixture.state.progressPuts.slice(baseline)
      .find((entry) => entry.csrfFromQuery && entry.workId === "w0002" && Number(entry.payload?.chapter_idx) === 7);
    await waitForNode(() => Boolean(seen()), 8000, "beacon query-CSRF PUT");
    const beaconPut = seen();
    check(
      "progress sendBeacon authorises via ?csrf_token= query parameter",
      sent === true && Boolean(beaconPut) && beaconPut.payload.pct === 0.77,
      JSON.stringify({ sent, workId: beaconPut?.workId, chapter: beaconPut?.payload?.chapter_idx }),
    );
  }
}

async function checkMobile(page) {
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await sleep(300);
  const layout = await page.evaluate(`(() => {
    const style = (id) => getComputedStyle(document.getElementById(id));
    return {
      windowSize: document.documentElement.dataset.windowSize,
      bottom: style("nav-bottom").display,
      bottomPosition: style("nav-bottom").position,
      bottomItems: document.querySelectorAll("#nav-bottom-list [data-nav-id]").length,
      bottomActions: document.querySelectorAll("#nav-bottom-list [data-nav-action]").length,
      rail: style("nav-rail").display,
      drawer: style("nav-drawer").display,
    };
  })()`);
  check("Mobile <600px uses the bottom navigation bar", layout.bottom === "flex" && layout.bottomPosition === "fixed" && layout.rail === "none" && layout.drawer === "none", JSON.stringify(layout));
  check("bottom nav exposes the four compact destinations (Home/Library/Search/Account)", layout.bottomItems === 2 && layout.bottomActions === 2, JSON.stringify(layout));
  check("M3 window size class switches to compact", layout.windowSize === "compact", layout.windowSize);

  const routes = [
    ["/library", "mobile library"],
    ["/works/w0002", "mobile series"],
    ["/reader/w0002?chapter=1", "mobile reader"],
    ["/collections", "mobile collections"],
    ["/history", "mobile history"],
    ["/admin", "mobile admin"],
    ["/settings", "mobile settings"],
  ];
  for (const [route, label] of routes) {
    await navigate(page, route);
    await sleep(220);
    await checkOverflow(page, label);
  }

  await navigate(page, "/library");
  await page.waitFor("Boolean(window.__luthesca.state.debug.library)", 12000, "mobile library");
  await sleep(400);
  const mobileGrid = await page.evaluate("window.__luthesca.state.debug.library");
  check("mobile library grid drops to 2–3 columns", mobileGrid.columns >= 2 && mobileGrid.columns <= 3, `${mobileGrid.columns} columns`);
  check("mobile library still mounts a bounded window (≤60 nodes)", (await page.evaluate("document.querySelectorAll('.virtual-grid__item').length")) <= 60);
  await page.screenshot("t43-mobile-library");

  await navigate(page, "/works/w0002");
  await page.waitFor("document.querySelector('.series-layout') !== null", 10000, "mobile series");
  const stacked = await page.evaluate(`getComputedStyle(document.querySelector(".series-layout")).gridTemplateColumns.split(" ").filter(Boolean).length`);
  check("series detail is stacked (single column) on Mobile", stacked === 1, `${stacked} columns`);
  await page.screenshot("t43-mobile-series");

  await page.click('[data-nav-action="search"]');
  await page.waitFor(`document.getElementById("search-dialog").open === true`, 5000, "mobile search dialog");
  await setInput(page, "#search-input", "night");
  await page.waitFor(`document.querySelectorAll("#search-results [role=option]").length > 0`, 8000, "mobile search results");
  check("mobile bottom-nav Search opens the hybrid overlay", true);
  await page.pressKey("Escape");
  await sleep(150);

  await page.evaluate("window.scrollTo(0, 0)");
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 5000, "mobile account menu");
  await page.pressKey("j");
  const mobileMenu = await page.evaluate("__audit.activeItem()");
  check("account menu is keyboard navigable on mobile", mobileMenu?.role === "menuitem", JSON.stringify(mobileMenu));
  const menuBounds = await page.evaluate(`(() => {
    const menu = document.getElementById("menu-account");
    const rect = menu.getBoundingClientRect();
    return {
      top: Math.round(rect.top),
      bottom: Math.round(rect.bottom),
      viewport: window.innerHeight,
      scrollable: menu.scrollHeight > menu.clientHeight,
      hasSignOut: Boolean(menu.querySelector('[data-value="account:signout"]')),
    };
  })()`);
  check(
    "mobile account menu stays inside the viewport and keeps sign-out reachable",
    menuBounds.top >= 0 && menuBounds.bottom <= menuBounds.viewport + 1 && menuBounds.hasSignOut,
    JSON.stringify(menuBounds),
  );
  await page.screenshot("t43-mobile-account-menu");
  await page.pressKey("Escape");
  await sleep(150);

  // Sign out via the account menu.
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 5000, "account menu for sign-out");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor("location.pathname === '/login'", 10000, "signed out to /login");
  check("sign out revokes the session and routes to /login", true);
  if (fixture) {
    await waitForNode(() => fixture.state.sessions.size === 0, 6000, "session revoked");
    check("server session revoked by POST /api/v1/auth/logout", fixture.state.sessions.size === 0);
  }
  await checkOverflow(page, "/login mobile");

  // Login error mapping: 401 shows the inline form error and keeps the route.
  await setInput(page, "#login-username", ADMIN_USER);
  await setInput(page, "#login-password", "definitely-wrong");
  await page.click(".auth-form button[type=submit]");
  await page.waitFor(`Boolean(document.querySelector(".form-error:not([hidden])"))`, 10000, "login error shown");
  const loginError = await page.evaluate(`(() => ({
    text: document.querySelector(".form-error:not([hidden])")?.textContent?.trim() ?? "",
    route: location.pathname,
    button: document.querySelector(".auth-form button[type=submit]")?.textContent?.trim() ?? "",
  }))()`);
  check("/login surfaces invalid-credential errors inline (401 mapping)", /invalid username or password/i.test(loginError.text) && loginError.route === "/login" && /Sign in/.test(loginError.button), JSON.stringify(loginError));
}

/** Run every phase in order; `context` = {page, client, check, fixture, targetBase}. */
export async function runShellPhases(context) {
  check = context.check;
  fixture = context.fixture ?? null;
  client = context.client;
  targetBase = context.targetBase;
  const page = context.page;
  await checkStaticAssets(context.targetBase);
  await checkSourceHygiene(check);
  await bootApp(page);
  await checkSetupFlow(page);
  await checkLoginFlow(page);
  await checkBreakpointDesktop(page);
  await checkLibrary(page);
  await checkSearch(page);
  await checkSeries(page);
  await checkReader(page);
  await checkReaderF2(page, { check, navigate, checkOverflow });
  await checkReaderResume(page, { check, fixture, navigate });
  await checkReaderPaginated(page, { check, fixture, navigate });
  await checkMangaReader(page);
  await checkCollectionsAndHistory(page);
  await checkAdmin(page);
  await checkAccountMenuAndTheme(page);
  await checkSettingsAndCache(page);
  await checkMobile(page);
  await checkFixtureContractAudit({ fixture, check });
  return true;
}
