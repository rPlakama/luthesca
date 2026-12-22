/**
 * Luthesca T4.3 — Library catalog E2E phase (extracted from `e2e-phases.mjs`).
 *
 * `/library` intentionally defaults to the **Series** browser (1:1 parity with
 * Mobile `LibraryTab.SERIES`): it renders virtualized `.series-card` items from
 * `GET /api/v1/series` and reports "Showing N series". The works catalog
 * (`GET /api/v1/works`, 240 fixture works, keyset-paged in 60-work pages) is
 * exercised via `/library?view=works`, so keyset pagination, media-type
 * filtering, sort switching and work-card coverage are all preserved.
 *
 * Test-only module; never ships. No npm dependencies.
 */

const WORK_PAGE_SIZE = 60;

export async function runLibraryPhase({ page, check, sleep, navigate, checkOverflow }) {
  /* ---- 1. Default route: Series browser -------------------------------- */
  // `/library` defaults to the Series browser in every catalog. The real-server
  // seeded catalog derives zero series rows, so wait for the view to settle
  // (series cards OR the zero-series empty state) instead of requiring loaded
  // items; the series-card assertions run only when series exist.
  await page.waitFor(`(() => {
    const debug = window.__luthesca.state.debug.library;
    if (!debug || debug.viewMode !== "series") return false;
    return debug.loaded > 0 || document.querySelector(".empty-state") !== null;
  })()`, 20000, "library series browser settled");
  const series = await page.evaluate(`(() => {
    const debug = window.__luthesca.state.debug.library;
    const status = document.querySelector(".grid-status")?.textContent?.trim() ?? "";
    const cards = [...document.querySelectorAll(".series-card")];
    return {
      debug,
      status,
      mounted: document.querySelectorAll(".virtual-grid__item").length,
      cards: cards.length,
      titles: cards.map((card) => card.querySelector(".series-card__title")?.textContent?.trim() ?? ""),
      hrefs: cards.map((card) => card.getAttribute("href") ?? ""),
      workCards: document.querySelectorAll(".work-card").length,
      coverImages: document.querySelectorAll(".series-card__cover img").length,
      total: Number(document.getElementById("view-root").querySelector(".virtual-grid")?.dataset.total ?? 0),
      emptyTitle: document.querySelector(".empty-state__title")?.textContent?.trim() ?? "",
      emptyText: document.querySelector(".empty-state__text")?.textContent?.trim() ?? "",
      emptyAction: document.querySelector(".empty-state button")?.textContent?.trim() ?? "",
    };
  })()`);
  const hasSeries = series.cards > 0;
  if (hasSeries) {
    check(
      "library defaults to the Series browser (viewMode=series, .series-card from /api/v1/series)",
      series.debug.viewMode === "series" && series.cards > 0 && series.debug.loaded === series.cards && series.workCards === 0,
      `${series.cards} series cards · ${series.debug.loaded} loaded · view=${series.debug.viewMode}`,
    );
    check(
      "series cards link to /series/{id} and expose title + cover",
      series.cards > 0
        && series.titles.every((title) => title.length > 0)
        && series.hrefs.every((href) => /^\/series\/[^/]+$/.test(href))
        && series.coverImages > 0,
      JSON.stringify({ titles: series.titles.slice(0, 3), covers: series.coverImages }),
    );
    check(
      "virtualized series grid mounts every series in one bounded window (≤60 nodes)",
      series.mounted === series.cards && series.mounted <= 60 && series.total === series.cards,
      `${series.mounted} mounted / ${series.cards} series`,
    );
    check("grid uses WASM GridCalculator when the package is served", series.debug.source === "wasm", `${series.debug.source} · ${series.debug.columns} columns`);
    check("library grid has 4–8 responsive columns on Desktop", series.debug.columns >= 4 && series.debug.columns <= 8, `${series.debug.columns} columns`);
    check("library status line reports the series count", /^Showing \d+ series$/.test(series.status), series.status);
  } else {
    // Real-server seeded catalog: 70 works, 0 derived series rows. `/library`
    // must still default to Series mode and degrade to a usable empty state
    // (never a stuck skeleton or a works grid in series mode).
    check(
      "library defaults to the Series browser even with zero series (viewMode=series, empty state, no work cards)",
      series.debug.viewMode === "series" && series.cards === 0 && series.workCards === 0
        && series.debug.loaded === 0 && series.emptyTitle === "No series here yet",
      JSON.stringify({ viewMode: series.debug.viewMode, cards: series.cards, workCards: series.workCards, emptyTitle: series.emptyTitle }),
    );
    check(
      "zero-series catalog keeps /library usable: empty state explains auto-grouping and offers the works catalog",
      /grouped automatically/i.test(series.emptyText) && /Show individual works/.test(series.emptyAction) && series.total === 0,
      JSON.stringify({ text: series.emptyText, action: series.emptyAction, total: series.total }),
    );
  }
  await checkOverflow(page, "/library desktop (series)");
  await page.screenshot("t43-desktop-library");

  /* ---- 2. Works catalog mode: /library?view=works ----------------------- */
  if (hasSeries) {
    await navigate(page, "/library?view=works");
  } else {
    // The zero-series empty state's action must route into the works catalog.
    await page.evaluate(`[...document.querySelectorAll(".empty-state button")].find((button) => button.textContent.includes("Show individual works"))?.click()`);
    await page.waitFor(`location.pathname === "/library" && new URLSearchParams(location.search).get("view") === "works"`, 8000, "works shortcut from the empty state");
    check("zero-series empty state routes to /library?view=works via Show individual works", true);
  }
  await page.waitFor(
    "window.__luthesca.state.debug.library?.viewMode === 'works' && window.__luthesca.state.debug.library.loaded > 0 && document.querySelectorAll('.work-card').length > 0",
    20000,
    "library works catalog loaded",
  );
  const works = await page.evaluate(`(() => {
    const debug = window.__luthesca.state.debug.library;
    const status = document.querySelector(".grid-status")?.textContent?.trim() ?? "";
    return {
      debug,
      status,
      mounted: document.querySelectorAll(".virtual-grid__item").length,
      cards: document.querySelectorAll(".work-card").length,
      seriesCards: document.querySelectorAll(".series-card").length,
      total: Number(document.getElementById("view-root").querySelector(".virtual-grid")?.dataset.total ?? 0),
      progressBars: document.querySelectorAll(".work-card [role=progressbar]").length,
      coverImages: document.querySelectorAll(".work-card__cover img").length,
    };
  })()`);
  check(
    "library renders works from /api/v1/works in ?view=works mode",
    works.debug.viewMode === "works" && works.cards > 0 && works.debug.loaded > 0 && works.seriesCards === 0,
    `${works.cards} cards · ${works.debug.loaded} loaded · view=${works.debug.viewMode}`,
  );
  check("virtualized grid mounts a bounded window (≤60 nodes)", works.mounted >= 6 && works.mounted <= 60, `${works.mounted} mounted / ${works.total} works`);
  check("works-mode grid uses WASM GridCalculator", works.debug.source === "wasm", `${works.debug.source} · ${works.debug.columns} columns`);
  check("works-mode library grid has 4–8 responsive columns on Desktop", works.debug.columns >= 4 && works.debug.columns <= 8, `${works.debug.columns} columns`);
  check("work cards expose covers + reading progress bars", works.coverImages > 0 && works.progressBars > 0, `${works.coverImages} covers / ${works.progressBars} progress bars`);
  check("library status line reports the paginated catalog position", /Showing \d+ (of \d+ )?works/.test(works.status), works.status);
  await checkOverflow(page, "/library desktop (works)");
  await page.screenshot("t43-desktop-library-works");

  // Keyset pagination on near-end scroll (240 fixture works → 60 per page).
  const before = works.debug.loaded;
  await page.evaluate("window.scrollTo(0, document.documentElement.scrollHeight)");
  await sleep(500);
  await page.waitFor(`(window.__luthesca.state.debug.library?.loaded ?? 0) > ${before}`, 15000, "next catalog page");
  const after = await page.evaluate("window.__luthesca.state.debug.library.loaded");
  const mountedAfter = await page.evaluate("document.querySelectorAll('.virtual-grid__item').length");
  check("keyset cursor appends the next page on scroll", after > before && after >= WORK_PAGE_SIZE + 1, `${before} → ${after}`);
  check("mounted node count stays bounded after paging", mountedAfter <= 60, `${mountedAfter} nodes`);
  await page.evaluate("window.scrollTo(0, 0)");

  // Media-type filter chip (single-select group) inside works mode.
  await page.click('[data-media-type="manga"]');
  await page.waitFor("window.__luthesca.state.debug.library?.mediaType === 'manga' && window.__luthesca.state.debug.library?.loaded > 0", 10000, "manga filter");
  const filtered = await page.evaluate("window.__luthesca.state.debug.library");
  check("media-type filter chip refetches filtered results", filtered.mediaType === "manga" && filtered.loaded > 0 && filtered.viewMode === "works", JSON.stringify(filtered).slice(0, 200));
  await page.click('[data-media-type=""]');
  await page.waitFor("window.__luthesca.state.debug.library?.mediaType === '' && window.__luthesca.state.debug.library?.loaded > 0", 10000, "media filter reset");

  // Sort split button.
  await page.click(".split-button__trigger");
  await page.waitFor(`document.getElementById("menu-library-sort").matches(":popover-open")`, 5000, "sort menu");
  await page.click('#menu-library-sort [data-value="title"]');
  await page.waitFor("window.__luthesca.state.debug.library?.sort === 'title' && window.__luthesca.state.debug.library?.loaded > 0", 10000, "title sort");
  check("sort split button applies and reloads the grid", true);
}
