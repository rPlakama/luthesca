/**
 * Luthesca LIBSEP — per-library navigation & separation E2E phase.
 *
 * Extracted from `shell-e2e.mjs` (already at the 800-LOC ceiling), same
 * convention as `e2e-admin-libraries.mjs` / `e2e-series-browse.mjs`. Runs
 * against the local fixture only, after the registration phase (the shell
 * phases leave the page anonymous on /login) and before the admin-library
 * phase (which deletes a runtime root).
 *
 * Covers the per-library separation feature:
 *   - drawer "Libraries" group (between primary destinations and the
 *     admin/settings rows) with "All works" + one link per configured
 *     library, 48dp rows, aria-current selection, keyboard focus ring and
 *     Enter activation;
 *   - selecting a library routes to `/library?library=<id>`, sends
 *     `library_id` to GET /api/v1/works (no full reload), and reflects the
 *     library in the heading/subtitle/document title;
 *   - the grid only contains that library's works (paged until exhausted) and
 *     a library only offers media-type filters that can return works;
 *   - the mobile-friendly library chip selector (All libraries + each
 *     library, two-cue active state) switches libraries and back to All via
 *     the router; back/forward round-trips keep the selection;
 *   - unknown `?library=<id>` degrades to All with a non-blocking notice and
 *     never sends the unknown id to the API;
 *   - screenshots desktop/mobile, dark/light, drawer + selected library under
 *     `.nix-state/library-separation/`.
 *
 * Test-only module; never ships. No npm dependencies (Chromium over CDP).
 */

import { HELPERS_EXPRESSION, sleep } from "./audit-support.mjs";
import {
  capture,
  drawerSnapshot,
  drawerThemeMetrics,
  ensureTheme,
  viewSnapshot,
} from "./e2e-library-separation-support.mjs";

const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };
const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca";

/* ------------------------------------------------------------------------- */
/* Helpers                                                                   */
/* ------------------------------------------------------------------------- */
async function waitForNode(fn, timeoutMs = 10000, label = "node condition") {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      if (await fn()) return true;
    } catch {
      /* fixture state not ready yet */
    }
    await sleep(60);
  }
  throw new Error(`Timed out waiting for ${label}`);
}

async function hardReload(page, client, targetBase, route) {
  const loaded = client.waitFor("Page.loadEventFired", () => true, 45000);
  await page.send("Page.navigate", { url: `${targetBase}${route}` });
  await loaded;
  await page.waitFor("document.readyState === 'complete'", 20000, "document complete after reload");
  await page.evaluate(HELPERS_EXPRESSION);
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "app ready after reload");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "route rendered after reload");
  await sleep(200);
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

async function signOut(page) {
  if (await page.evaluate(`location.pathname === "/login"`)) return;
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account")?.matches(":popover-open") === true`, 6000, "account menu");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor(`location.pathname === "/login"`, 12000, "signed out");
  await sleep(160);
}

async function signInAs(page, username, password) {
  await page.waitFor(`Boolean(document.getElementById("login-username"))`, 15000, "login form");
  await setInput(page, "#login-username", username);
  await setInput(page, "#login-password", password);
  await page.evaluate(`document.querySelector('.auth-form button[type="submit"]')?.click()`);
  await page.waitFor(`location.pathname !== "/login"`, 20000, `sign in as ${username}`);
  await sleep(220);
}

/** Ensure the phase starts with an authenticated administrator session. */
async function ensureAdmin(page, client, targetBase) {
  await hardReload(page, client, targetBase, "/library?view=works");
  const session = await page.evaluate(`({
    login: Boolean(document.getElementById("login-username")),
    username: window.__luthesca.account?.username ?? null,
    role: window.__luthesca.account?.role ?? null,
  })`);
  if (session.username && session.role === "admin") return session;
  if (session.username) {
    await signOut(page);
    await page.waitFor(`Boolean(document.getElementById("login-username"))`, 15000, "login form after sign-out");
  }
  await signInAs(page, ADMIN_USER, ADMIN_PASSWORD);
  return page.evaluate(`({ login: false, username: window.__luthesca.account?.username ?? null, role: window.__luthesca.account?.role ?? null })`);
}

async function navigate(page, target) {
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(target)}).then(() => true)`);
  await page.waitFor(`location.pathname + location.search === ${JSON.stringify(target)}`, 15000, `route ${target}`);
  await sleep(180);
}

async function waitLibrary(page, predicate = "window.__luthesca.state.debug.library?.loaded > 0") {
  await page.waitFor("Boolean(window.__luthesca.state.debug.library)", 15000, "library view mounted");
  await page.waitFor(predicate, 20000, "library works loaded");
  await sleep(200);
}

/** Wait for the mounted library view to report the expected `?library=` selection. */
async function waitLibrarySelection(page, libraryId, { requireWorks = true } = {}) {
  const expected = libraryId || null;
  await page.waitFor(
    `(() => { const debug = window.__luthesca.state.debug.library; return Boolean(debug) && (debug.libraryId ?? null) === ${JSON.stringify(expected)}; })()`,
    20000,
    `library selection ${expected ?? "all"}`,
  );
  if (requireWorks) {
    await page.waitFor("window.__luthesca.state.debug.library?.loaded > 0", 20000, "library works loaded");
  }
  await sleep(180);
}

/** Load every keyset page of the current library by scrolling to the end. */
async function loadAllWorks(page, expected) {
  for (let attempt = 0; attempt < 8; attempt += 1) {
    const loaded = await page.evaluate("window.__luthesca.state.debug.library?.loaded ?? 0");
    if (loaded >= expected) return loaded;
    await page.evaluate("window.scrollTo(0, document.documentElement.scrollHeight)");
    await sleep(380);
  }
  return page.evaluate("window.__luthesca.state.debug.library?.loaded ?? 0");
}

async function pressShiftTab(page) {
  const base = { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9, modifiers: 8 };
  await page.send("Input.dispatchKeyEvent", { type: "keyDown", ...base });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
  await sleep(80);
}

async function overflowReport(page) {
  return page.evaluate("__audit.overflow()");
}

/** Fixture-observed GET /api/v1/works requests (the fixture caps its request log). */
function worksRequestEntries(fixture) {
  return fixture.state.requests.filter((entry) => entry.path === "/api/v1/works" && entry.method === "GET");
}

function worksRequestParams(entry) {
  return new URLSearchParams(String(entry.query ?? "").replace(/^\?/, ""));
}

/** Count catalog requests matching every given query param (cap-safe baseline). */
function countWorksRequests(fixture, filters = {}) {
  return worksRequestEntries(fixture).filter((entry) => {
    const params = worksRequestParams(entry);
    return Object.entries(filters).every(([key, value]) => params.get(key) === value);
  }).length;
}

async function checkOverflow(page, check, label) {
  const overflow = await overflowReport(page);
  const ok = overflow.overflowing.length === 0 && overflow.scrollWidth <= overflow.viewportWidth + 1;
  check(
    `zero horizontal overflow — ${label}`,
    ok,
    ok ? `${overflow.viewportWidth}px viewport` : JSON.stringify(overflow.overflowing).slice(0, 400),
  );
  return ok;
}

/* ------------------------------------------------------------------------- */
/* Phase                                                                     */
/* ------------------------------------------------------------------------- */
export async function runLibrarySeparationPhase({ page, client, check, fixture, targetBase }) {
  if (!fixture) {
    check("library separation phase skipped (external server: libraries are operator-owned)", true, "fixture-only phase");
    return;
  }
  const libraries = fixture.state.libraries.map((library) => ({
    id: library.id,
    name: library.name,
    media_type: library.media_type,
  }));
  const libraryCounts = new Map(libraries.map((library) => [library.id, fixture.state.works.filter((work) => work.library_id === library.id).length]));
  const manga = libraries.find((library) => library.media_type === "manga");
  const novel = libraries.find((library) => library.media_type === "novel");
  const paused = libraries.find((library) => library.id === "lib-paused") ?? libraries[libraries.length - 1];
  const mediaTypeTotal = (libraryId, mediaType) => fixture.state.works.filter((work) => work.library_id === libraryId && work.media_type === mediaType).length;

  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await ensureAdmin(page, client, targetBase);
  // The per-library separation phase exercises the works catalog
  // (`/library?view=works`); plain `/library` intentionally defaults to the
  // Series browser and is covered by the library phase.
  await navigate(page, "/library?view=works");
  await waitLibrary(page);

  /* ---- Drawer: Libraries group structure ------------------------------- */
  let drawer = await drawerSnapshot(page);
  // Drawer library rows preserve an explicit works view (`?view=works`) so the
  // drawer and the in-view selector chips agree on the catalog mode.
  const expectedLinks = [{ id: "all", label: "All works", href: "/library?view=works" }, ...libraries.map((library) => ({
    id: library.id,
    label: library.name,
    href: `/library?library=${encodeURIComponent(library.id)}&view=works`,
  }))];
  check(
    "drawer renders a labelled Libraries group between the primary destinations and Admin/Settings",
    drawer.group && drawer.heading === "Libraries" && drawer.role === "group" && drawer.labelledByResolves
      && drawer.primary >= 6
      // Current shell order: PRIMARY_DESTINATIONS, the Libraries group, then
      // SECONDARY_DESTINATIONS (likes, translations, api-docs, admin, settings).
      && drawer.order.join(",") === ["home", "library", "collections", "history", "libraries", "likes", "translations", "api-docs", "admin", "settings"].join(","),
    JSON.stringify({ order: drawer.order, heading: drawer.heading, role: drawer.role, labelledByResolves: drawer.labelledByResolves }),
  );
  check(
    "drawer Libraries group lists All works + one link per configured library",
    drawer.links.length === libraries.length + 1
      && expectedLinks.every((expected, index) => drawer.links[index]?.id === expected.id
        && drawer.links[index]?.label === expected.label
        && drawer.links[index]?.href === expected.href),
    JSON.stringify(drawer.links.map((link) => `${link.label} → ${link.href}`)),
  );
  check(
    "drawer library rows keep the M3 48dp target with a media-type icon",
    drawer.links.every((link) => link.height >= 48 && link.icon),
    JSON.stringify(drawer.links.map((link) => link.height)),
  );
  check(
    "All works is the current drawer row in the works catalog; no library row is",
    drawer.links[0]?.current === "page" && drawer.links.slice(1).every((link) => link.current === null),
    JSON.stringify(drawer.links.map((link) => link.current)),
  );
  check("drawer stays 240px wide with the libraries section inside the viewport", drawer.drawerWidth === 240, `${drawer.drawerWidth}px`);
  // Accounts without granted libraries get no section at all (no empty heading).
  await page.evaluate("window.__luthesca.shell.setAccount(window.__luthesca.account, []); true");
  const emptyDrawer = await drawerSnapshot(page);
  await page.evaluate("window.__luthesca.shell.setAccount(window.__luthesca.account, window.__luthesca.libraries); true");
  const restoredDrawer = await drawerSnapshot(page);
  check(
    "drawer hides the Libraries group for an account without libraries (and restores it)",
    emptyDrawer.group === false && emptyDrawer.links.length === 0
      && restoredDrawer.group === true && restoredDrawer.links.length === libraries.length + 1,
    JSON.stringify({ empty: emptyDrawer.links.length, restored: restoredDrawer.links.length }),
  );
  await capture(page, "drawer-desktop-dark");
  await capture(page, "library-all-desktop-dark");
  await checkOverflow(page, check, "/library (all libraries) desktop 1440");

  /* ---- Select a library from the drawer -------------------------------- */
  const beforeMarker = await page.evaluate("window.__libsepMarker = 'kept'; true");
  const libraryRequestsBefore = countWorksRequests(fixture, { library_id: novel.id });
  await page.click(`[data-library-link="${novel.id}"]`);
  await page.waitFor(`location.pathname === "/library" && new URLSearchParams(location.search).get("library") === ${JSON.stringify(novel.id)}`, 10000, "library route");
  await waitLibrarySelection(page, novel.id);
  const selection = await page.evaluate(`({
    marker: window.__libsepMarker ?? null,
    libraryId: window.__luthesca.state.debug.library?.libraryId ?? null,
    viewMode: window.__luthesca.state.debug.library?.viewMode ?? null,
    loaded: window.__luthesca.state.debug.library?.loaded ?? 0,
    requestId: window.__luthesca.state.debug.library?.libraryId ?? null,
  })`);
  check(
    "clicking a drawer library link routes to /library?library=<id> (works view preserved) without a full reload",
    selection.marker === "kept" && beforeMarker === true && selection.viewMode === "works"
      && (await page.evaluate("new URLSearchParams(location.search).get('view')")) === "works",
    JSON.stringify({ marker: selection.marker, viewMode: selection.viewMode, route: await page.evaluate("location.pathname + location.search") }),
  );
  check(
    "library selection sends library_id to GET /api/v1/works",
    countWorksRequests(fixture, { library_id: novel.id }) > libraryRequestsBefore,
    `${countWorksRequests(fixture, { library_id: novel.id })} library-scoped requests`,
  );
  let view = await viewSnapshot(page);
  check(
    "heading/subtitle/document title name the selected library",
    view.heading === novel.name
      && /Works in/.test(view.subtitle) && view.subtitle.includes(novel.name)
      && view.documentTitle === `${novel.name} · Luthesca`
      && view.debug?.libraryId === novel.id,
    JSON.stringify({ heading: view.heading, subtitle: view.subtitle, title: view.documentTitle, debug: view.debug?.libraryId }),
  );
  check(
    "drawer marks the selected library current and clears All works",
    view.currentLibraryLink === novel.id && view.allWorksCurrent === null,
    JSON.stringify({ current: view.currentLibraryLink, allWorks: view.allWorksCurrent }),
  );
  check("library grid renders works for the selected library", view.debug?.loaded > 0, `${view.debug?.loaded} loaded`);

  /* ---- Grid filtering: works of that library only ---------------------- */
  const libraryTotal = libraryCounts.get(novel.id) ?? 0;
  const loadedAll = await loadAllWorks(page, libraryTotal);
  check(
    "selected library grid contains exactly that library's works (paged to exhaustion)",
    libraryTotal > 0 && loadedAll === libraryTotal,
    `${loadedAll} loaded / ${libraryTotal} fixture works in ${novel.id}`,
  );
  const scopedNovelRequests = worksRequestEntries(fixture)
    .filter((entry) => worksRequestParams(entry).get("library_id") === novel.id);
  check(
    "catalog paging for the selection issued library_id-scoped page requests only",
    scopedNovelRequests.length >= 2
      && scopedNovelRequests.every((entry) => worksRequestParams(entry).get("library_id") === novel.id),
    JSON.stringify(scopedNovelRequests.map((entry) => entry.query)),
  );
  check(
    "selected library exposes the two-cue library selector chip",
    view.selector.present && view.selector.role === "group" && view.selector.label === "Choose library"
      && view.selector.choices.length === libraries.length + 1
      && view.selector.choices.find((chip) => chip.id === novel.id)?.pressed === "true"
      && view.selector.choices.find((chip) => chip.id === novel.id)?.checkVisible === true
      && view.selector.choices.find((chip) => chip.id === "")?.pressed === "false",
    JSON.stringify(view.selector.choices),
  );
  check(
    "selected library only offers media-type filters that can return works",
    novel.media_type === "novel"
      && view.selector.media.map((chip) => chip.type).join(",") === ",novel"
      && view.selector.media[0]?.pressed === "true" && view.selector.media[0]?.checkVisible === true,
    JSON.stringify(view.selector.media),
  );
  await page.evaluate("window.scrollTo(0, 0)");
  await capture(page, "library-selected-desktop-dark");
  await checkOverflow(page, check, `/library?library=${novel.id} desktop 1440`);

  /* ---- Media-type filtering still works inside a library --------------- */
  const filterRequestsBefore = countWorksRequests(fixture, { library_id: novel.id, media_type: "novel" });
  await page.click('.library-toolbar [data-media-type="novel"]');
  await page.waitFor(`window.__luthesca.state.debug.library?.mediaType === "novel" && window.__luthesca.state.debug.library?.libraryId === ${JSON.stringify(novel.id)}`, 10000, "novel media filter");
  await page.waitFor(`window.__luthesca.state.debug.library?.loaded > 0`, 15000, "filtered library works");
  const filtered = await page.evaluate(`({
    debug: window.__luthesca.state.debug.library,
    badges: [...new Set([...document.querySelectorAll(".work-card__badge")].map((badge) => badge.textContent.trim()))],
    pressed: [...document.querySelectorAll(".library-toolbar [data-filter-chip]")].map((chip) => ({ type: chip.dataset.mediaType, pressed: chip.getAttribute("aria-pressed") })),
  })`);
  const filterRequestCount = countWorksRequests(fixture, { library_id: novel.id, media_type: "novel" });
  check(
    "media-type filtering inside a library refetches with library_id + media_type",
    filterRequestCount > filterRequestsBefore && filtered.debug?.mediaType === "novel",
    `${filterRequestCount} library+media-type requests`,
  );
  check(
    "filtered library grid only paints matching media-type works",
    filtered.badges.length > 0 && filtered.badges.every((badge) => badge === "Novel")
      && filtered.pressed.find((chip) => chip.type === "novel")?.pressed === "true"
      && filtered.pressed.find((chip) => chip.type === "")?.pressed === "false",
    JSON.stringify({ badges: filtered.badges, pressed: filtered.pressed }),
  );
  await page.click('.library-toolbar [data-media-type=""]');
  await page.waitFor(`window.__luthesca.state.debug.library?.mediaType === ""`, 10000, "media filter reset");

  /* ---- Sort keeps the selected library in the request ------------------ */
  const sortRequestsBefore = countWorksRequests(fixture, { library_id: novel.id, sort: "title" });
  await page.click(".split-button__trigger");
  await page.waitFor(`document.getElementById("menu-library-sort")?.matches(":popover-open") === true`, 6000, "sort menu");
  await page.click('#menu-library-sort [data-value="title"]');
  await page.waitFor(`window.__luthesca.state.debug.library?.sort === "title" && window.__luthesca.state.debug.library?.libraryId === ${JSON.stringify(novel.id)}`, 10000, "title sort within library");
  await page.waitFor(`window.__luthesca.state.debug.library?.loaded > 0`, 15000, "sorted library works");
  const sortRequestCount = countWorksRequests(fixture, { library_id: novel.id, sort: "title" });
  check(
    "sorting a library keeps library_id and preserves the heading",
    sortRequestCount > sortRequestsBefore
      && (await page.evaluate("document.querySelector('.page-title')?.textContent?.trim()")) === novel.name,
    `${sortRequestCount} library+title-sort requests`,
  );
  await navigate(page, "/library?view=works");
  await waitLibrarySelection(page, null);

  /* ---- Manga library: chips reflect its declared media type ------------ */
  const mangaRequestsBefore = countWorksRequests(fixture, { library_id: manga.id });
  await page.click(`[data-library-choice="${manga.id}"]`);
  await page.waitFor(`new URLSearchParams(location.search).get("library") === ${JSON.stringify(manga.id)}`, 10000, "manga library route");
  await waitLibrarySelection(page, manga.id);
  view = await viewSnapshot(page);
  check(
    "library chip selector switches to another library through the router",
    view.heading === manga.name && view.debug?.libraryId === manga.id
      && countWorksRequests(fixture, { library_id: manga.id }) > mangaRequestsBefore,
    JSON.stringify({ heading: view.heading, id: view.debug?.libraryId }),
  );
  check(
    "a manga library only offers All + Mangas media-type filters",
    view.selector.media.map((chip) => chip.type).join(",") === ",manga"
      && view.selector.media.find((chip) => chip.type === "manga")?.label === "Mangas",
    JSON.stringify(view.selector.media),
  );
  const mangaFilterRequestsBefore = countWorksRequests(fixture, { library_id: manga.id, media_type: "manga" });
  await page.click('.library-toolbar [data-media-type="manga"]');
  await page.waitFor(`window.__luthesca.state.debug.library?.mediaType === "manga" && window.__luthesca.state.debug.library?.loaded > 0`, 15000, "manga filter");
  const mangaFiltered = await page.evaluate(`({
    badges: [...new Set([...document.querySelectorAll(".work-card__badge")].map((badge) => badge.textContent.trim()))],
    loaded: window.__luthesca.state.debug.library?.loaded ?? 0,
  })`);
  const expectedManga = mediaTypeTotal(manga.id, "manga");
  check(
    "manga filter inside the manga library paints only manga works",
    mangaFiltered.badges.length > 0 && mangaFiltered.badges.every((badge) => badge === "Manga")
      && mangaFiltered.loaded === Math.min(60, expectedManga)
      && countWorksRequests(fixture, { library_id: manga.id, media_type: "manga" }) > mangaFilterRequestsBefore,
    JSON.stringify({ badges: mangaFiltered.badges, loaded: mangaFiltered.loaded, expected: expectedManga }),
  );
  await capture(page, "library-manga-filtered-desktop-dark");

  /* ---- Back to All libraries ------------------------------------------- */
  await page.click('[data-library-choice=""]');
  await page.waitFor(`location.pathname === "/library" && location.search === "?view=works"`, 10000, "all-libraries route");
  await waitLibrarySelection(page, null);
  view = await viewSnapshot(page);
  check(
    "All libraries restores the global heading, subtitle and full media-chip set",
    view.heading === "Library"
      && /Your scanned manga, novels and books/.test(view.subtitle)
      && view.documentTitle === "Library · Luthesca"
      && view.selector.media.map((chip) => chip.type).join(",") === ",manga,novel,book"
      && view.selector.choices.find((chip) => chip.id === "")?.pressed === "true",
    JSON.stringify({ heading: view.heading, media: view.selector.media.map((chip) => chip.type) }),
  );
  check(
    "drawer returns to All works current with no library row selected",
    view.allWorksCurrent === "page" && view.currentLibraryLink === null,
    JSON.stringify({ allWorks: view.allWorksCurrent, current: view.currentLibraryLink }),
  );

  /* ---- Back/forward round-trip keeps the library selection ------------- */
  await page.click(`[data-library-choice="${novel.id}"]`);
  await page.waitFor(`new URLSearchParams(location.search).get("library") === ${JSON.stringify(novel.id)}`, 10000, "library for history round-trip");
  await waitLibrary(page);
  await page.evaluate("history.back()");
  await page.waitFor(`location.pathname === "/library" && location.search === "?view=works"`, 10000, "history back to all");
  await waitLibrarySelection(page, null);
  const afterBack = await viewSnapshot(page);
  await page.evaluate("history.forward()");
  await page.waitFor(`new URLSearchParams(location.search).get("library") === ${JSON.stringify(novel.id)}`, 10000, "history forward to library");
  await waitLibrarySelection(page, novel.id);
  const afterForward = await viewSnapshot(page);
  check(
    "browser back/forward round-trips the library query and heading",
    afterBack.heading === "Library" && afterBack.debug?.libraryId === null
      && afterForward.heading === novel.name && afterForward.debug?.libraryId === novel.id,
    JSON.stringify({ back: afterBack.heading, forward: afterForward.heading }),
  );

  /* ---- Empty / loading / error states are library aware --------------- */
  await navigate(page, `/library?view=works&library=${paused.id}`);
  await page.waitFor(
    `(() => { const debug = window.__luthesca.state.debug.library; return Boolean(debug) && debug.libraryId === ${JSON.stringify(paused.id)}; })()`,
    15000,
    "empty library selection",
  );
  await page.waitFor(`Boolean(document.querySelector(".grid-status .empty-state"))`, 10000, "empty library state");
  const emptyStateView = await page.evaluate(`({
    title: document.querySelector(".grid-status .empty-state__title")?.textContent?.trim() ?? "",
    text: document.querySelector(".grid-status .empty-state__text")?.textContent?.trim() ?? "",
    heading: document.querySelector(".page-title")?.textContent?.trim() ?? "",
  })`);
  check(
    "an empty library names the library in its heading and empty state",
    emptyStateView.heading === paused.name
      && emptyStateView.title.includes(paused.name)
      && emptyStateView.text.length > 0,
    JSON.stringify(emptyStateView),
  );
  await capture(page, "library-empty-desktop-dark");

  // Loading: delay the catalog response and read the labelled skeleton.
  await page.evaluate(`(() => {
    window.__libsepFetch = window.fetch;
    window.fetch = (input, init) => {
      const url = typeof input === "string" ? input : input?.url ?? "";
      if (!url.includes("/api/v1/works")) return window.__libsepFetch(input, init);
      return new Promise((resolve, reject) => {
        setTimeout(() => window.__libsepFetch(input, init).then(resolve, reject), 900);
      });
    };
    return true;
  })()`);
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(`/library?view=works&library=${novel.id}`)}); true`);
  await page.waitFor(`Boolean(document.querySelector(".skeleton-grid[role='progressbar']"))`, 8000, "library loading skeleton");
  const loadingLabel = await page.evaluate(`document.querySelector(".skeleton-grid[role='progressbar']")?.getAttribute("aria-label") ?? ""`);
  await page.waitFor(`window.__luthesca.state.debug.library?.libraryId === ${JSON.stringify(novel.id)} && window.__luthesca.state.debug.library?.loaded > 0`, 20000, "library loaded after slow response");
  check(
    "the loading state announces the selected library",
    loadingLabel === `Loading ${novel.name}`,
    loadingLabel,
  );
  await page.evaluate(`(() => { if (window.__libsepFetch) { window.fetch = window.__libsepFetch; delete window.__libsepFetch; } return true; })()`);

  // Error: reject catalog requests and assert the named error state.
  await page.evaluate(`(() => {
    window.__libsepFetch = window.fetch;
    window.fetch = (input, init) => {
      const url = typeof input === "string" ? input : input?.url ?? "";
      if (url.includes("/api/v1/works")) return Promise.reject(new TypeError("simulated network failure"));
      return window.__libsepFetch(input, init);
    };
    return true;
  })()`);
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(`/library?view=works&library=${novel.id}`)}); true`);
  await page.waitFor(`Boolean(document.querySelector(".error-state"))`, 15000, "library error state");
  const errorView = await page.evaluate(`({
    title: document.querySelector(".error-state__title")?.textContent?.trim() ?? "",
    heading: document.querySelector(".page-title")?.textContent?.trim() ?? "",
  })`);
  check(
    "a catalog failure shows an error state that names the selected library",
    errorView.heading === novel.name && errorView.title === `Could not load ${novel.name}`,
    JSON.stringify(errorView),
  );
  await page.evaluate(`(() => { if (window.__libsepFetch) { window.fetch = window.__libsepFetch; delete window.__libsepFetch; } return true; })()`);
  await navigate(page, "/library?view=works");
  await waitLibrarySelection(page, null);

  /* ---- Unknown ?library= degrades gracefully --------------------------- */
  const requestsBeforeUnknown = fixture.state.requests.length;
  await navigate(page, "/library?view=works&library=nope");
  await waitLibrarySelection(page, null);
  const unknown = await viewSnapshot(page);
  const badRequests = fixture.state.requests.slice(requestsBeforeUnknown)
    .filter((entry) => String(entry.query ?? "").includes("library_id=nope"));
  check(
    "unknown ?library= falls back to All works with a non-blocking status notice",
    unknown.heading === "Library"
      && unknown.documentTitle === "Library · Luthesca"
      && /isn’t one of your libraries/.test(unknown.notice)
      && unknown.debug?.unknownLibrary === true && unknown.debug?.libraryId === null
      && unknown.notice.length > 0,
    JSON.stringify({ heading: unknown.heading, notice: unknown.notice, debug: unknown.debug }),
  );
  check(
    "unknown library id is never sent to the catalog API and the grid still lists works",
    badRequests.length === 0 && unknown.debug?.loaded > 0,
    JSON.stringify({ badRequests: badRequests.length, loaded: unknown.debug?.loaded }),
  );
  check(
    "unknown library degrades the drawer to the All works current row",
    unknown.allWorksCurrent === "page" && unknown.currentLibraryLink === null,
    JSON.stringify({ allWorks: unknown.allWorksCurrent, current: unknown.currentLibraryLink }),
  );
  await capture(page, "library-unknown-desktop-dark");
  await checkOverflow(page, check, "/library?library=nope desktop 1440");
  await navigate(page, `/library?view=works&library=${novel.id}`);
  await waitLibrary(page);

  /* ---- Keyboard focus ring + Enter activation on drawer rows ----------- */
  await page.evaluate("document.getElementById('account-button')?.focus(); true");
  let focused = null;
  for (let attempt = 0; attempt < 14; attempt += 1) {
    await pressShiftTab(page);
    focused = await page.evaluate(`(() => {
      const element = document.activeElement;
      const style = element ? getComputedStyle(element) : null;
      return {
        tag: element?.tagName ?? null,
        isLibraryLink: Boolean(element?.matches?.("[data-library-link]")),
        linkId: element?.dataset?.libraryLink ?? null,
        outlineStyle: style?.outlineStyle ?? null,
        outlineWidth: style?.outlineWidth ?? null,
      };
    })()`);
    // Prefer a row whose library has works so the post-navigation assertion is meaningful.
    if (focused.isLibraryLink && (focused.linkId === "all" || (libraryCounts.get(focused.linkId) ?? 0) > 0)) break;
  }
  check(
    "drawer library rows are keyboard reachable with the M3 2px focus ring",
    focused?.isLibraryLink === true
      && focused.outlineStyle === "solid" && parseFloat(focused.outlineWidth ?? "0") >= 2,
    JSON.stringify(focused),
  );
  const focusedLibrary = libraries.find((library) => library.id === focused?.linkId) ?? null;
  const keyboardTarget = focused?.linkId === "all" ? "/library?view=works" : `/library?library=${focused?.linkId}&view=works`;
  await page.pressKey("Enter");
  await page.waitFor(`location.pathname + location.search === ${JSON.stringify(keyboardTarget)}`, 10000, "Enter activation of drawer library row");
  await sleep(400);
  const keyboardView = await page.evaluate(`({
    location: location.pathname + location.search,
    heading: document.querySelector(".page-title")?.textContent?.trim() ?? "",
    current: document.querySelector("[data-library-link]:not([data-library-link='all'])[aria-current='page']")?.dataset?.libraryLink ?? null,
  })`);
  check(
    "Enter activates the focused drawer library row (router navigation + heading/active state)",
    keyboardView.location === keyboardTarget
      && keyboardView.current === (focused?.linkId ?? null)
      && (focused?.linkId === "all" ? keyboardView.heading === "Library" : keyboardView.heading === focusedLibrary?.name),
    JSON.stringify(keyboardView),
  );

  /* ---- Light/dark drawer + selector repaint ---------------------------- */
  await navigate(page, `/library?view=works&library=${novel.id}`);
  await waitLibrary(page);
  await ensureTheme(page, "dark");
  const darkTheme = await drawerThemeMetrics(page);
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "light"`, 6000, "light theme");
  await sleep(260);
  const lightTheme = await drawerThemeMetrics(page);
  check(
    "drawer libraries section repaints in light/dark with token colours",
    darkTheme.theme === "dark" && lightTheme.theme === "light"
      && Boolean(darkTheme.currentBg) && darkTheme.currentBg !== lightTheme.currentBg
      && Boolean(darkTheme.drawerBg) && darkTheme.drawerBg !== lightTheme.drawerBg
      && Boolean(darkTheme.groupBorder) && Boolean(lightTheme.groupBorder)
      && darkTheme.groupBorder !== lightTheme.groupBorder,
    JSON.stringify({ dark: darkTheme, light: lightTheme }),
  );
  check(
    "library selector active chip keeps a tonal fill in both themes",
    Boolean(darkTheme.activeChipBg) && darkTheme.activeChipBg !== "rgba(0, 0, 0, 0)"
      && Boolean(lightTheme.activeChipBg) && lightTheme.activeChipBg !== "rgba(0, 0, 0, 0)"
      && darkTheme.activeChipBg !== lightTheme.activeChipBg,
    JSON.stringify({ dark: darkTheme.activeChipBg, light: lightTheme.activeChipBg }),
  );
  await capture(page, "library-selected-desktop-light");
  await capture(page, "drawer-desktop-light");
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 6000, "dark theme restored");

  /* ---- Mobile 390: selector usable, drawer hidden, no overflow --------- */
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await sleep(320);
  await waitLibrary(page);
  const mobile = await page.evaluate(`(() => {
    const selector = document.querySelector("[data-library-selector]");
    const toolbar = document.querySelector(".library-toolbar");
    const rect = selector?.getBoundingClientRect();
    const style = (id) => getComputedStyle(document.getElementById(id));
    return {
      windowSize: document.documentElement.dataset.windowSize,
      bottomDisplay: style("nav-bottom").display,
      drawerDisplay: style("nav-drawer").display,
      bottomItems: document.querySelectorAll("#nav-bottom-list [data-nav-id]").length,
      bottomActions: document.querySelectorAll("#nav-bottom-list [data-nav-action]").length,
      selectorVisible: Boolean(selector) && style("nav-drawer").display === "none",
      selectorLeft: rect ? Math.round(rect.left) : null,
      selectorRight: rect ? Math.round(rect.right) : null,
      viewport: window.innerWidth,
      aboveToolbar: Boolean(selector && toolbar) && rect.top < toolbar.getBoundingClientRect().top,
      chipHeights: [...document.querySelectorAll("[data-library-choice]")].map((chip) => Math.round(chip.getBoundingClientRect().height)),
      heading: document.querySelector(".page-title")?.textContent?.trim() ?? "",
    };
  })()`);
  check(
    "mobile keeps the bottom-nav shell while the library selector replaces the drawer",
    mobile.windowSize === "compact" && mobile.bottomDisplay === "flex" && mobile.drawerDisplay === "none"
      && mobile.bottomItems === 2 && mobile.bottomActions === 2,
    JSON.stringify(mobile),
  );
  check(
    "mobile library selector sits above the media chips inside the 390px viewport",
    mobile.selectorVisible && mobile.aboveToolbar
      && mobile.selectorLeft >= 0 && mobile.selectorRight <= mobile.viewport
      && mobile.heading === novel.name,
    JSON.stringify(mobile),
  );
  check(
    "mobile library chips keep a ≥48dp touch target on coarse pointers",
    mobile.chipHeights.length > 0 && mobile.chipHeights.every((height) => height >= 48),
    JSON.stringify(mobile.chipHeights),
  );
  await capture(page, "library-selected-mobile-dark");
  await checkOverflow(page, check, `/library?library=${novel.id} mobile 390`);
  const mobileMangaRequestsBefore = countWorksRequests(fixture, { library_id: manga.id });
  await page.click(`[data-library-choice="${manga.id}"]`);
  await page.waitFor(`new URLSearchParams(location.search).get("library") === ${JSON.stringify(manga.id)}`, 10000, "mobile selector switch");
  await waitLibrarySelection(page, manga.id);
  await sleep(260);
  const mobileSwitched = await page.evaluate(`({
    heading: document.querySelector(".page-title")?.textContent?.trim() ?? "",
    id: window.__luthesca.state.debug.library?.libraryId ?? null,
    overflow: __audit.overflow(),
  })`);
  check(
    "mobile library chip switches libraries via the router without overflow",
    mobileSwitched.heading === manga.name && mobileSwitched.id === manga.id
      && countWorksRequests(fixture, { library_id: manga.id }) > mobileMangaRequestsBefore
      && mobileSwitched.overflow.overflowing.length === 0,
    JSON.stringify({ heading: mobileSwitched.heading, id: mobileSwitched.id }),
  );
  await checkOverflow(page, check, `/library?library=${manga.id} mobile 390`);
  await page.click(`[data-library-choice="${novel.id}"]`);
  await page.waitFor(`new URLSearchParams(location.search).get("library") === ${JSON.stringify(novel.id)}`, 10000, "mobile novel library for light evidence");
  await waitLibrarySelection(page, novel.id);
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "light"`, 6000, "mobile light theme");
  await sleep(260);
  await capture(page, "library-selected-mobile-light");
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 6000, "mobile dark theme restored");

  /* ---- Hand the page back anonymous on /login -------------------------- */
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await navigate(page, "/library?view=works");
  await waitLibrarySelection(page, null);
  await clearSnackbars(page);
  await signOut(page);
  await page.waitFor(`location.pathname === "/login"`, 12000, "anonymous /login hand-off");
  check("per-library phase hands the page back anonymous on /login", true);
}

async function clearSnackbars(page) {
  await page.evaluate("window.__luthesca?.shell?.clearSnackbars?.(); true");
}
