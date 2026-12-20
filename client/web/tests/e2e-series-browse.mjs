/**
 * Luthesca W2 — series browser E2E phase (`/series` + `/series/:id`).
 *
 * Extracted from `shell-e2e.mjs` to respect the <800 LOC file ceiling (same
 * convention as `e2e-phases.mjs` / `e2e-series-phase.mjs`). Runs after
 * `runSeriesMetadataPhase`, which leaves the page anonymous on /login, and
 * signs in as the fixture admin itself. Asserts:
 *   - `/series` index: server-driven cards (cover/title/author/visible count),
 *     canonical `/series/:id` links, 48dp targets + M3 focus ring, states;
 *   - `/series/:id`: hero (cover, title, author, summary, count badges),
 *     works ordered by `series_order` then title and linking to `/works/{id}`,
 *     breadcrumb back to `/series`, non-colour cues;
 *   - work detail: series chip points at `/series/{series_id}` (the old
 *     `/library?sort=series` stopgap is gone) and the header chip / info row /
 *     source-index hint report one consistent chapter-count semantics;
 *   - zero horizontal overflow on Series pages at Desktop, Mobile and 200 %
 *     zoom (720×450 CSS px), dark + light;
 *   - per-account series RBAC: a lib-manga-only account sees only its two
 *     series (with visible-only counts), a lib-novels series is a 404 page,
 *     and an account without grants gets the empty state.
 *
 * Evidence screenshots are copied to `.nix-state/moontier/ui2/`. Test-only
 * module; never ships. No npm dependencies.
 */

import { copyFile, mkdir } from "node:fs/promises";
import path from "node:path";

import { HELPERS_EXPRESSION, SCREENSHOT_DIR, sleep } from "./audit-support.mjs";
import { DESKTOP, MOBILE } from "./e2e-phases.mjs";

const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca";
const ZOOM = { width: 720, height: 450 }; // 1440×900 at 200 % browser zoom
const UI2_DIR = path.join(path.dirname(SCREENSHOT_DIR), "moontier", "ui2");

const LANTERN = "The Lantern Sea Cycle";
const TIDE = "Tide of Small Gods";
const HOLLOW = "The Hollow Fleet";

async function navigate(page, target) {
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(target)}).then(() => true)`);
  await page.waitFor(`location.pathname === ${JSON.stringify(target.split("?")[0])}`, 15000, `route ${target}`);
  await sleep(200);
}

async function overflowOf(page) {
  return page.evaluate("__audit.overflow()");
}

function fits(box) {
  return box.overflowing.length === 0 && box.scrollWidth <= box.viewportWidth + 1;
}

async function overflowCheck(page, check, label) {
  const box = await overflowOf(page);
  const ok = fits(box);
  check(`zero horizontal overflow — ${label}`, ok, ok ? `${box.viewportWidth}px viewport` : JSON.stringify(box.overflowing).slice(0, 400));
  return ok;
}

async function applyTheme(page, mode) {
  await page.evaluate(`window.__luthesca.shell.applyTheme(${JSON.stringify(mode)})`);
  await page.waitFor(`document.documentElement.dataset.theme === ${JSON.stringify(mode)}`, 6000, `theme ${mode}`);
  await sleep(220);
}

/** Evidence capture: also copies the PNG into `.nix-state/moontier/ui2/`. */
async function capture(page, name) {
  const file = await page.screenshot(name);
  await mkdir(UI2_DIR, { recursive: true });
  await copyFile(file, path.join(UI2_DIR, `${name}.png`));
  return file;
}

async function settle(page) {
  await page.evaluate(`(() => {
    window.__luthesca?.shell?.clearSnackbars?.();
    window.dispatchEvent(new Event("scroll"));
    window.scrollTo(0, 0);
    return true;
  })()`);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none", pointerType: "mouse" });
  await sleep(140);
}

function fillField(page, id, value) {
  return page.evaluate(`(() => {
    const field = document.getElementById(${JSON.stringify(id)});
    if (!field) return false;
    field.value = ${JSON.stringify(value)};
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  })()`);
}

/** Sign in through the real /login form (module leaves the session signed in). */
async function signIn(page, username, password) {
  await navigate(page, "/login");
  await page.waitFor("Boolean(document.getElementById('login-username'))", 15000, "login form");
  await fillField(page, "login-username", username);
  await fillField(page, "login-password", password);
  await page.evaluate(`document.querySelector(".auth-form button[type=submit]")?.click()`);
  await page.waitFor("Boolean(window.__luthesca.account) && location.pathname !== '/login'", 20000, "sign-in");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "route after sign-in");
  await sleep(260);
}

/** Sign out through the account menu and leave the page anonymous on /login. */
async function signOut(page) {
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 6000, "account menu");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor("location.pathname === '/login'", 12000, "sign-out");
  await sleep(220);
}

async function waitForCards(page, minimum) {
  await page.waitFor(`document.querySelectorAll(".series-grid .series-card").length >= ${minimum}`, 20000, "series cards");
  await sleep(200);
}

async function seriesDebug(page) {
  return page.evaluate(`(() => window.__luthesca.state.debug.series ?? null)()`);
}

/* ------------------------------------------------------------------------- */
/* Phase                                                                     */
/* ------------------------------------------------------------------------- */
export async function runSeriesBrowsePhase(page, check, fixture) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(200);
  await page.evaluate(HELPERS_EXPRESSION);
  await signIn(page, ADMIN_USER, ADMIN_PASSWORD);
  await applyTheme(page, "dark");

  /* --- /series index: cards from the API ------------------------------ */
  await navigate(page, "/series");
  await waitForCards(page, 3);
  const index = await page.evaluate(`(() => {
    const cards = [...document.querySelectorAll(".series-grid .series-card")];
    return {
      path: location.pathname,
      title: document.querySelector(".page-title")?.textContent?.trim() ?? "",
      cards: cards.length,
      hrefs: cards.map((card) => card.getAttribute("href")),
      titles: cards.map((card) => card.querySelector(".series-card__title")?.textContent?.trim() ?? ""),
      images: document.querySelectorAll(".series-grid .series-card__cover img").length,
      captions: cards.map((card) => card.querySelector(".series-card__meta")?.textContent?.trim() ?? ""),
      aria: cards.map((card) => card.getAttribute("aria-label") ?? ""),
    };
  })()`);
  check(
    "series index renders the API-driven card grid",
    index.path === "/series" && index.title === "Series" && index.cards === 3
      && index.titles.join("|") === [HOLLOW, LANTERN, TIDE].join("|"),
    JSON.stringify({ path: index.path, cards: index.cards, titles: index.titles }),
  );
  check(
    "series cards show cover + author · visible work count",
    index.images === 3
      && /R\. Ayama/.test(index.captions[1]) && /24 works/.test(index.captions[1])
      && /L\. Chen/.test(index.captions[2]) && /5 works/.test(index.captions[2])
      && /M\. Ferreira/.test(index.captions[0]) && /4 works/.test(index.captions[0]),
    JSON.stringify(index.captions),
  );
  check(
    "series cards link to the canonical /series/{id} pages with descriptive labels",
    index.hrefs.join("|") === ["/series/series-hollow", "/series/series-lantern", "/series/series-tide"].join("|")
      && index.aria.every((label) => /— \d+ works/.test(label)),
    JSON.stringify({ hrefs: index.hrefs, aria: index.aria }),
  );
  const debugSeries = await seriesDebug(page);
  check(
    "series index debug surface reports the keyset page state",
    debugSeries && debugSeries.loaded === 3 && debugSeries.exhausted === true && debugSeries.cursor === null,
    JSON.stringify(debugSeries),
  );
  await overflowCheck(page, check, "/series desktop (dark)");
  await settle(page);
  await capture(page, "w2-series-index-desktop-dark");

  await applyTheme(page, "light");
  const lightCard = await page.evaluate(`(() => {
    const card = document.querySelector(".series-grid .series-card");
    const style = getComputedStyle(card);
    return { theme: document.documentElement.dataset.theme, color: style.color };
  })()`);
  await settle(page);
  await capture(page, "w2-series-index-desktop-light");
  check(
    "series index repaints in light mode with M3 tokens",
    lightCard.theme === "light" && lightCard.color !== "",
    JSON.stringify(lightCard),
  );

  // M3 focus ring on the whole-card link (keyboard modality primed with Tab).
  await page.pressKey("Tab");
  const ring = await page.evaluate(`(() => {
    const card = document.querySelector(".series-grid .series-card");
    card.focus();
    const style = getComputedStyle(card);
    const probe = document.createElement("span");
    probe.style.color = "var(--md-sys-color-primary)";
    document.body.append(probe);
    const primary = getComputedStyle(probe).color;
    probe.remove();
    const result = {
      focused: document.activeElement === card,
      visible: card.matches(":focus-visible"),
      outlineStyle: style.outlineStyle,
      outlineWidth: parseFloat(style.outlineWidth),
      outlineColor: style.outlineColor,
      primary,
      height: Math.round(card.getBoundingClientRect().height),
    };
    card.blur();
    return result;
  })()`);
  check(
    "series cards keep the M3 2px primary focus ring and a ≥48dp target",
    ring.focused && ring.visible && ring.outlineStyle === "solid" && ring.outlineWidth >= 2
      && ring.outlineColor === ring.primary && ring.height >= 48,
    JSON.stringify(ring),
  );
  await applyTheme(page, "dark");

  /* --- /series/:id detail: hero + ordered works ------------------------ */
  await navigate(page, "/series/series-lantern");
  await page.waitFor(`Boolean(document.querySelector(".series-hero__title"))`, 15000, "series hero");
  const hero = await page.evaluate(`(() => {
    const works = [...document.querySelectorAll(".series-work")];
    const clean = (node) => node?.textContent?.replace(/\\s+/g, " ").trim() ?? "";
    const infoRow = (label) => [...document.querySelectorAll(".info-grid dt")]
      .find((dt) => dt.textContent.trim() === label)?.nextElementSibling?.textContent?.trim() ?? "";
    return {
      path: location.pathname,
      title: clean(document.querySelector(".series-hero__title")),
      author: clean(document.querySelector(".series-layout__aside .page-subtitle")),
      summary: clean(document.querySelector(".series-hero__summary-text")),
      count: clean(document.querySelector(".tag-row .badge--primary")),
      breadcrumb: document.querySelector(".breadcrumbs__link")?.getAttribute("href") ?? "",
      breadcrumbHeight: Math.round(document.querySelector(".breadcrumbs__link")?.getBoundingClientRect().height ?? 0),
      works: works.length,
      orders: works.slice(0, 5).map((row) => clean(row.querySelector(".series-work__order"))),
      lastOrder: clean(works.at(-1)?.querySelector(".series-work__order")),
      hrefs: works.slice(0, 3).map((row) => row.getAttribute("href")),
      rowHeights: works.slice(0, 3).map((row) => Math.round(row.getBoundingClientRect().height)),
      worksInfo: infoRow("Works"),
      formatsInfo: infoRow("Formats"),
    };
  })()`);
  check(
    "series detail renders the hero (title, author, summary, visible count)",
    hero.path === "/series/series-lantern" && hero.title === LANTERN
      && hero.author === "R. Ayama" && /lighthouse keeper/.test(hero.summary)
      && hero.count === "24 works" && hero.worksInfo === "24",
    JSON.stringify({ title: hero.title, author: hero.author, count: hero.count, worksInfo: hero.worksInfo }),
  );
  check(
    "series detail lists works ordered by series_order (NULLS LAST) then title",
    hero.works === 24 && hero.orders.join("|") === "#2|#2.5|#3|#3.5|#4" && hero.lastOrder === "#13.5",
    JSON.stringify({ works: hero.works, orders: hero.orders, last: hero.lastOrder }),
  );
  check(
    "series work rows link to /works/{id} with ≥48dp rows",
    hero.hrefs.every((href) => /^\/works\/w\d{4}$/.test(href)) && hero.rowHeights.every((height) => height >= 48),
    JSON.stringify({ hrefs: hero.hrefs, heights: hero.rowHeights }),
  );
  check(
    "series detail offers a 48dp breadcrumb back to /series",
    hero.breadcrumb === "/series" && hero.breadcrumbHeight >= 48,
    JSON.stringify({ href: hero.breadcrumb, height: hero.breadcrumbHeight }),
  );
  await overflowCheck(page, check, "/series/series-lantern desktop (dark)");
  await settle(page);
  await capture(page, "w2-series-detail-desktop-dark");

  await applyTheme(page, "light");
  await settle(page);
  await capture(page, "w2-series-detail-desktop-light");
  await applyTheme(page, "dark");

  /* --- Series chip on work detail + chapter label consistency ---------- */
  await page.evaluate(`document.querySelector(".series-work")?.click()`);
  await page.waitFor(`location.pathname === "/works/w0001"`, 15000, "work detail from series row");
  await page.waitFor(`Boolean(document.querySelector(".info-grid .series-link"))`, 15000, "work series chip");
  const chip = await page.evaluate(`(() => {
    const link = document.querySelector(".info-grid .series-link");
    return {
      href: link.getAttribute("href"),
      aria: link.getAttribute("aria-label"),
      text: link.textContent.replace(/\\s+/g, " ").trim(),
      height: Math.round(link.getBoundingClientRect().height),
    };
  })()`);
  check(
    "work-detail series chip links to the canonical series page",
    chip.href === "/series/series-lantern" && /series page/i.test(chip.aria)
      && /The Lantern Sea Cycle/.test(chip.text) && chip.text.endsWith("#2") && chip.height >= 48,
    JSON.stringify(chip),
  );
  await page.click(".info-grid .series-link");
  await page.waitFor(`location.pathname === "/series/series-lantern"`, 15000, "series chip navigation");
  const returned = await page.evaluate(`(() => ({
    title: document.querySelector(".series-hero__title")?.textContent?.trim() ?? "",
    works: document.querySelectorAll(".series-work").length,
  }))()`);
  check(
    "series chip navigates to the real series detail page (no library-sort stopgap)",
    returned.title === LANTERN && returned.works === 24,
    JSON.stringify(returned),
  );

  // Chapter-count semantics: one number everywhere (readable rows), with the
  // raw source spine count only as an explicit hint when it differs.
  await navigate(page, "/works/w0100");
  await page.waitFor(`Boolean(document.querySelector(".info-grid"))`, 15000, "work detail info grid");
  const counts = await page.evaluate(`(() => {
    const chip = [...document.querySelectorAll(".tag-row .badge")]
      .map((badge) => badge.textContent.trim()).find((text) => /chapters?$/.test(text)) ?? "";
    const infoRow = [...document.querySelectorAll(".info-grid dt")]
      .find((dt) => dt.textContent.trim() === "Chapters")?.nextElementSibling?.textContent?.trim() ?? "";
    const sourceRow = [...document.querySelectorAll(".info-grid dt")]
      .find((dt) => dt.textContent.trim() === "Source index")?.nextElementSibling?.textContent?.trim() ?? "";
    return {
      chip,
      infoRow,
      sourceRow,
      subtitle: document.querySelector(".series-layout__main .section__subtitle")?.textContent?.trim() ?? "",
    };
  })()`);
  const chipCount = Number((counts.chip.match(/^(\d+)/) ?? [])[1]);
  check(
    "work detail reports one consistent chapter count (rows) with a raw-spine hint",
    chipCount === 4 && counts.infoRow === "4" && /^7 items/.test(counts.sourceRow)
      && /4 listed · source index 7/.test(counts.subtitle),
    JSON.stringify(counts),
  );
  await overflowCheck(page, check, "/works/w0100 desktop (count hint)");
  await settle(page);
  await capture(page, "w2-work-detail-desktop-dark");
  await applyTheme(page, "light");
  await settle(page);
  await capture(page, "w2-work-detail-desktop-light");
  await applyTheme(page, "dark");

  /* --- Mobile 390×844 dark + light ------------------------------------ */
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await sleep(320);
  for (const [name, captureName, ready] of [
    ["/series", "w2-series-index-mobile-dark", ".series-grid .series-card"],
    ["/series/series-lantern", "w2-series-detail-mobile-dark", ".series-hero__title"],
    ["/works/w0001", "w2-work-detail-mobile-dark", ".info-grid .series-link"],
  ]) {
    await navigate(page, name);
    await page.waitFor(`Boolean(document.querySelector(${JSON.stringify(ready)}))`, 20000, `mobile ${name}`);
    await overflowCheck(page, check, `${name} mobile (dark)`);
    await settle(page);
    await capture(page, captureName);
  }
  await applyTheme(page, "light");
  for (const [name, captureName, ready] of [
    ["/series", "w2-series-index-mobile-light", ".series-grid .series-card"],
    ["/series/series-lantern", "w2-series-detail-mobile-light", ".series-hero__title"],
    ["/works/w0001", "w2-work-detail-mobile-light", ".info-grid .series-link"],
  ]) {
    await navigate(page, name);
    await page.waitFor(`Boolean(document.querySelector(${JSON.stringify(ready)}))`, 20000, `mobile light ${name}`);
    await overflowCheck(page, check, `${name} mobile (light)`);
    await settle(page);
    await capture(page, captureName);
  }
  await applyTheme(page, "dark");

  /* --- 200 % zoom (720×450 CSS px) ------------------------------------ */
  await page.setViewport(ZOOM.width, ZOOM.height, false);
  await sleep(320);
  for (const [name, ready] of [
    ["/series", ".series-grid .series-card"],
    ["/series/series-lantern", ".series-hero__title"],
    ["/works/w0001", ".info-grid .series-link"],
  ]) {
    await navigate(page, name);
    await page.waitFor(`Boolean(document.querySelector(${JSON.stringify(ready)}))`, 20000, `zoom ${name}`);
    await overflowCheck(page, check, `${name} at 200 % zoom`);
  }

  /* --- RBAC: limited + no-grant accounts ------------------------------- */
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(280);
  const created = await page.evaluate(`(async () => {
    const api = window.__luthesca.api;
    const granted = await api.admin.createAccount({
      username: "series-reader",
      display_name: "Series Reader",
      password: "series-pass-1",
      libraries: [{ library_id: "lib-manga", can_read: true }],
    });
    const none = await api.admin.createAccount({
      username: "series-nogrants",
      display_name: "No Grants",
      password: "series-pass-1",
      libraries: [],
    });
    return {
      granted: granted?.account?.username ?? null,
      none: none?.account?.username ?? null,
    };
  })()`);
  check(
    "fixture seeds a lib-manga-only and a no-grant account for series RBAC",
    created.granted === "series-reader" && created.none === "series-nogrants"
      && fixture.state.accounts.some((entry) => entry.username === "series-reader"),
    JSON.stringify(created),
  );

  await signOut(page);
  await signIn(page, "series-reader", "series-pass-1");
  await navigate(page, "/series");
  await waitForCards(page, 2);
  const limited = await page.evaluate(`(() => {
    const cards = [...document.querySelectorAll(".series-grid .series-card")];
    return {
      cards: cards.length,
      titles: cards.map((card) => card.querySelector(".series-card__title")?.textContent?.trim() ?? ""),
      captions: cards.map((card) => card.querySelector(".series-card__meta")?.textContent?.trim() ?? ""),
    };
  })()`);
  check(
    "series index is ACL-scoped: lib-manga account sees only its 2 series with visible-only counts",
    limited.cards === 2 && limited.titles.join("|") === [LANTERN, TIDE].join("|")
      && /8 works/.test(limited.captions[0]) && /5 works/.test(limited.captions[1])
      && !limited.titles.includes(HOLLOW),
    JSON.stringify(limited),
  );
  await navigate(page, "/series/series-lantern");
  await page.waitFor(`Boolean(document.querySelector(".series-work"))`, 15000, "limited series works");
  const limitedDetail = await page.evaluate(`(() => {
    const rows = [...document.querySelectorAll(".series-work")];
    return {
      works: rows.length,
      count: document.querySelector(".tag-row .badge--primary")?.textContent?.trim() ?? "",
      hrefs: rows.map((row) => row.getAttribute("href")),
    };
  })()`);
  check(
    "series detail is ACL-scoped: works page only lists granted-library works",
    limitedDetail.works === 8 && limitedDetail.count === "8 works"
      && limitedDetail.hrefs.includes("/works/w0001")
      && limitedDetail.hrefs.every((href) => /^\/works\/w\d{4}$/.test(href)),
    JSON.stringify(limitedDetail),
  );
  await navigate(page, "/series/series-hollow");
  await page.waitFor(`Boolean(document.querySelector(".error-state"))`, 15000, "invisible series 404 state");
  const invisible = await page.evaluate(`(() => ({
    title: document.querySelector(".error-state__title")?.textContent?.trim() ?? "",
    text: document.querySelector(".error-state .muted")?.textContent?.trim() ?? "",
    back: document.querySelector(".series-notfound-back")?.getAttribute("href") ?? "",
  }))()`);
  check(
    "a series in an unpermitted library renders the 404 'Series not found' state",
    invisible.title === "Series not found" && /permitted libraries/.test(invisible.text)
      && invisible.back === "/series",
    JSON.stringify(invisible),
  );
  await overflowCheck(page, check, "/series/series-hollow 404 (desktop)");

  await signOut(page);
  await signIn(page, "series-nogrants", "series-pass-1");
  await navigate(page, "/series");
  await page.waitFor(`Boolean(document.querySelector(".empty-state"))`, 15000, "series empty state");
  const empty = await page.evaluate(`(() => ({
    title: document.querySelector(".empty-state__title")?.textContent?.trim() ?? "",
    cards: document.querySelectorAll(".series-grid .series-card").length,
  }))()`);
  check(
    "an account without library grants gets the series empty state (no leak)",
    empty.title === "No series here yet" && empty.cards === 0,
    JSON.stringify(empty),
  );
  await overflowCheck(page, check, "/series empty state (desktop)");

  // Leave the page anonymous on /login for the registration phase.
  await signOut(page);
  await applyTheme(page, "dark");
}
