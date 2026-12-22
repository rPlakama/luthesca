/**
 * Luthesca F3 — series/file-metadata shell phase (work detail + library cards).
 *
 * Extracted from `shell-e2e.mjs` to respect the <800 LOC file ceiling (same
 * convention as `e2e-phases.mjs` / `e2e-fixture-support.mjs`). Runs after
 * `runShellPhases`, whose last probe leaves the page anonymous on /login. The
 * phase signs in as the fixture admin, then asserts:
 *   - the work-detail "Series" row (`series_title` + well-formatted `#order`,
 *     linked to the canonical `/series/{id}` page, non-colour cues, 48 dp target, M3
 *     2px primary focus ring);
 *   - the compact series label on library cards (and the untouched
 *     author · format meta line on standalone works);
 *   - zero horizontal overflow on both pages at Desktop, Mobile and 200 % zoom
 *     (720 × 450 CSS px), dark + light.
 *
 * Test-only module; never ships. No npm dependencies.
 */

import { HELPERS_EXPRESSION, sleep } from "./audit-support.mjs";
import { DESKTOP, MOBILE } from "./e2e-phases.mjs";

const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca";
const ZOOM = { width: 720, height: 450 }; // 1440×900 at 200 % browser zoom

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

/** Evidence captures shouldn't be overpainted by snackbars/tooltips. */
async function settle(page) {
  await page.evaluate(`(() => {
    window.__luthesca?.shell?.clearSnackbars?.();
    window.dispatchEvent(new Event("scroll")); // M3 tooltip hide hook
    window.scrollTo(0, 0);
    return true;
  })()`);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none", pointerType: "mouse" });
  await sleep(140);
}

async function signInAsAdmin(page) {
  await page.evaluate(HELPERS_EXPRESSION);
  await page.evaluate(`(() => {
    const fill = (id, value) => {
      const field = document.getElementById(id);
      if (!field) return false;
      field.value = value;
      field.dispatchEvent(new Event("input", { bubbles: true }));
      field.dispatchEvent(new Event("change", { bubbles: true }));
      return true;
    };
    const ready = fill("login-username", ${JSON.stringify(ADMIN_USER)})
      && fill("login-password", ${JSON.stringify(ADMIN_PASSWORD)});
    document.querySelector(".auth-form button[type=submit]")?.click();
    return ready;
  })()`);
  await page.waitFor("Boolean(window.__luthesca.account) && location.pathname !== '/login'", 20000, "series phase sign-in");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "series phase route");
  await sleep(240);
  if (await page.evaluate("document.documentElement.dataset.theme") !== "dark") {
    await page.click("#theme-toggle");
    await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 6000, "dark theme for series phase");
  }
}

export async function runSeriesMetadataPhase(page, check) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(200);
  await signInAsAdmin(page);

  /* --- Work detail: Series metadata row ------------------------------- */
  await navigate(page, "/works/w0001");
  await page.waitFor(`Boolean(document.querySelector(".info-grid .series-link"))`, 15000, "work detail series row");
  const detail = await page.evaluate(`(() => {
    const link = document.querySelector(".info-grid .series-link");
    const style = link ? getComputedStyle(link) : null;
    return {
      label: link?.closest("dd")?.previousElementSibling?.textContent?.trim() ?? "",
      text: link?.textContent?.replace(/\\s+/g, " ").trim() ?? "",
      href: link?.getAttribute("href") ?? "",
      aria: link?.getAttribute("aria-label") ?? "",
      underline: Boolean(style && style.textDecorationLine.includes("underline")),
      height: link ? Math.round(link.getBoundingClientRect().height) : 0,
      color: style?.color ?? "",
    };
  })()`);
  check(
    "work detail renders the Series metadata row (title + f64 #order)",
    detail.label === "Series" && /The Lantern Sea Cycle/.test(detail.text) && detail.text.endsWith("#2"),
    JSON.stringify({ label: detail.label, text: detail.text }),
  );
  check(
    "Series row is an accessible /series/{id} link with a 48dp target and non-colour cue",
    detail.href === "/series/series-lantern" && /series page/i.test(detail.aria)
      && detail.underline && detail.height >= 48,
    JSON.stringify({ href: detail.href, aria: detail.aria, underline: detail.underline, height: detail.height }),
  );
  // M3 focus ring (reviewer note): programmatic focus only matches
  // :focus-visible after a keyboard event, so prime the input modality with
  // one trusted Tab press, focus the chip, then assert the 2px primary ring.
  await page.pressKey("Tab");
  const focusRing = await page.evaluate(`(() => {
    const link = document.querySelector(".info-grid .series-link");
    link.focus();
    const style = getComputedStyle(link);
    const probe = document.createElement("span");
    probe.style.color = "var(--md-sys-color-primary)";
    document.body.append(probe);
    const primary = getComputedStyle(probe).color;
    probe.remove();
    const ring = {
      focused: document.activeElement === link,
      visible: link.matches(":focus-visible"),
      style: style.outlineStyle,
      width: parseFloat(style.outlineWidth),
      color: style.outlineColor,
      primary,
    };
    link.blur();
    return ring;
  })()`);
  check(
    "Series link keeps the M3 2px primary focus ring",
    focusRing.focused && focusRing.visible && focusRing.style === "solid"
      && focusRing.width >= 2 && focusRing.color === focusRing.primary,
    JSON.stringify(focusRing),
  );
  const detailOverflow = await overflowOf(page);
  check("zero horizontal overflow — /works desktop (series row)", fits(detailOverflow),
    fits(detailOverflow) ? `${detailOverflow.viewportWidth}px viewport` : JSON.stringify(detailOverflow.overflowing).slice(0, 300));
  await settle(page);
  await page.screenshot("f3-series-detail-desktop-dark");

  // Dark ↔ light must repaint the row; the light shot is reviewer evidence.
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "light"`, 6000, "series row light theme");
  const lightColor = await page.evaluate(`(() => {
    const link = document.querySelector(".info-grid .series-link");
    return { theme: document.documentElement.dataset.theme, color: getComputedStyle(link).color };
  })()`);
  await settle(page);
  await page.screenshot("f3-series-detail-desktop-light");
  check("Series row repaints in light and dark themes", lightColor.theme === "light" && lightColor.color !== detail.color,
    `${detail.color} → ${lightColor.color}`);
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 6000, "dark theme restored");

  // The chip is the navigation affordance to the canonical series page.
  await page.click(".info-grid .series-link");
  await page.waitFor(`location.pathname === "/series/series-lantern"`, 15000, "series link navigation");
  await page.waitFor("Boolean(document.querySelector('.series-hero__title'))", 15000, "series detail hero");
  await sleep(260);
  const seriesPage = await page.evaluate(`(() => ({
    path: location.pathname,
    title: document.querySelector(".series-hero__title")?.textContent?.trim() ?? "",
    works: document.querySelectorAll(".series-work").length,
  }))()`);
  check("Series chip opens the canonical series detail page",
    seriesPage.path === "/series/series-lantern" && seriesPage.title === "The Lantern Sea Cycle"
      && seriesPage.works === 24, JSON.stringify(seriesPage));

  /* --- Library cards: compact series label ---------------------------- */
  await navigate(page, "/library?view=works");
  await page.waitFor(`document.querySelectorAll(".virtual-grid__item").length >= 6`, 20000, "library cards");
  await sleep(360);
  const cards = await page.evaluate(`(() => {
    const cardById = (id) => document.querySelector('.virtual-grid__item a[href="/works/' + id + '"]');
    const chip = (id) => cardById(id)?.querySelector(".work-card__series");
    const clean = (node) => node?.textContent?.replace(/\\s+/g, " ").trim() ?? "";
    const standalone = cardById("w0002");
    return {
      series: {
        text: clean(chip("w0001")),
        order: clean(chip("w0001")?.querySelector(".work-card__series-order")),
        title: chip("w0001")?.getAttribute("title") ?? "",
        aria: cardById("w0001")?.getAttribute("aria-label") ?? "",
        meta: clean(cardById("w0001")?.querySelector(".work-card__meta")),
      },
      halfOrder: clean(chip("w0011")?.querySelector(".work-card__series-order")),
      standalone: {
        meta: clean(standalone?.querySelector(".work-card__meta")),
        hasSeries: Boolean(standalone?.querySelector(".work-card__series")),
      },
    };
  })()`);
  check(
    "library cards show a compact series cover label (title + f64 #2 / #2.5 order)",
    /The Lantern Sea Cycle/.test(cards.series.text) && cards.series.order === "#2"
      && cards.halfOrder === "#2.5" && /series/i.test(cards.series.title)
      && /series/i.test(cards.series.aria),
    JSON.stringify({ text: cards.series.text, order: cards.series.order, halfOrder: cards.halfOrder }),
  );
  check(
    "cards keep the author · format caption; standalone works never show a series label",
    cards.series.meta.includes("·") && cards.standalone.hasSeries === false
      && cards.standalone.meta.includes("·") && cards.standalone.meta.length > 0,
    JSON.stringify({ seriesMeta: cards.series.meta, standalone: cards.standalone }),
  );
  const libraryOverflow = await overflowOf(page);
  check("zero horizontal overflow — /library desktop (series cards)", fits(libraryOverflow),
    fits(libraryOverflow) ? `${libraryOverflow.viewportWidth}px viewport` : JSON.stringify(libraryOverflow.overflowing).slice(0, 300));
  await settle(page);
  await page.screenshot("f3-library-desktop-dark");

  /* --- Mobile 390×844 ------------------------------------------------- */
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await sleep(320);
  await navigate(page, "/works/w0001");
  await page.waitFor(`Boolean(document.querySelector(".info-grid .series-link"))`, 15000, "mobile series row");
  const mobileDetail = await overflowOf(page);
  await settle(page);
  await page.evaluate(`document.querySelector(".info-grid .series-link")?.scrollIntoView({ block: "center" })`);
  await sleep(160);
  await page.screenshot("f3-series-detail-mobile-dark", { resetScroll: false });
  await navigate(page, "/library?view=works");
  await page.waitFor(`Boolean(document.querySelector(".work-card__series"))`, 20000, "mobile series card label");
  const mobileLibrary = await overflowOf(page);
  check("zero horizontal overflow — /works + /library mobile (series metadata)", fits(mobileDetail) && fits(mobileLibrary),
    JSON.stringify({ works: mobileDetail.overflowing.length, library: mobileLibrary.overflowing.length }));

  /* --- 200 % zoom (720 × 450 CSS px) ---------------------------------- */
  await page.setViewport(ZOOM.width, ZOOM.height, false);
  await sleep(320);
  await navigate(page, "/works/w0001");
  await page.waitFor(`Boolean(document.querySelector(".info-grid .series-link"))`, 15000, "zoom series row");
  const zoomDetail = await overflowOf(page);
  // `/library` defaults to the Series browser; the compact series-label cards are
  // a works-catalog surface, so exercise `/library?view=works` (series default is
  // covered by the library phase).
  await navigate(page, "/library?view=works");
  await page.waitFor(`Boolean(document.querySelector(".work-card__series"))`, 20000, "zoom series card label");
  const zoomLibrary = await overflowOf(page);
  check("zero horizontal overflow at 200 % zoom (720×450 CSS px, series metadata)",
    fits(zoomDetail) && fits(zoomLibrary),
    JSON.stringify({ works: zoomDetail.overflowing.length, library: zoomLibrary.overflowing.length }));

  /* --- Hand the page back anonymous on /login for the registration phase */
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(280);
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 6000, "series phase account menu");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor("location.pathname === '/login'", 12000, "series phase sign-out");
  await sleep(220);
}
