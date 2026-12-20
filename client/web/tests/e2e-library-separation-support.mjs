/**
 * Luthesca LIBSEP — page snapshot + screenshot helpers for the per-library
 * separation E2E phase (extracted to keep every test module below the
 * <800 LOC per-file ceiling).
 *
 * Test-only module; never ships. No npm dependencies.
 */

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { sleep } from "./audit-support.mjs";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const SHOT_DIR = path.join(REPO_ROOT, ".nix-state", "library-separation");

/** Full-viewport (or full-page) PNG evidence shot under `.nix-state/library-separation/`. */
async function capture(page, name, { fullPage = false, settleMs = 0 } = {}) {
  await mkdir(SHOT_DIR, { recursive: true });
  await page.evaluate(`(() => { window.__luthesca?.shell?.clearSnackbars?.(); return true; })()`);
  await page.evaluate("window.scrollTo(0, 0)");
  await page.evaluate("document.activeElement instanceof HTMLElement && document.activeElement.blur(); true");
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none", pointerType: "mouse" });
  await sleep(settleMs || 220);
  let params = { format: "png", fromSurface: true };
  if (fullPage) {
    const metrics = await page.send("Page.getLayoutMetrics", {});
    const content = metrics.cssContentSize ?? metrics.contentSize ?? { width: 1440, height: 900 };
    const viewportHeight = await page.evaluate("window.innerHeight");
    const width = Math.ceil(content.width);
    const height = Math.ceil(Math.max(content.height, viewportHeight));
    params = { ...params, captureBeyondViewport: content.height > viewportHeight + 1, clip: { x: 0, y: 0, width, height, scale: 1 } };
  }
  const { data } = await page.send("Page.captureScreenshot", params);
  const file = path.join(SHOT_DIR, `${name}.png`);
  await writeFile(file, Buffer.from(data, "base64"));
  console.log(`EVIDENCE  ${file}`);
  return file;
}

/** Drawer state: Libraries group position, rows, hrefs, active markers, sizes. */
async function drawerSnapshot(page) {
  return page.evaluate(`(() => {
    const list = document.getElementById("nav-drawer-list");
    const group = list?.querySelector('[data-nav-group="libraries"]');
    const labelId = group?.getAttribute("aria-labelledby") ?? "";
    return {
      group: Boolean(group),
      heading: group?.querySelector(".nav-drawer__group-label")?.textContent?.trim() ?? "",
      role: group?.getAttribute("role") ?? null,
      labelledBy: labelId,
      labelledByResolves: Boolean(labelId && document.getElementById(labelId)),
      order: [...(list?.children ?? [])].map((node) => node.dataset.navGroup ?? node.dataset.navId ?? node.tagName.toLowerCase()),
      primary: list ? list.querySelectorAll("[data-nav-id]").length : 0,
      drawerWidth: Math.round(document.getElementById("nav-drawer")?.getBoundingClientRect().width ?? 0),
      links: [...(list?.querySelectorAll("[data-library-link]") ?? [])].map((link) => ({
        id: link.dataset.libraryLink,
        label: link.querySelector(".nav-drawer__item-label")?.textContent?.trim() ?? "",
        href: link.getAttribute("href"),
        current: link.getAttribute("aria-current"),
        height: Math.round(link.getBoundingClientRect().height),
        icon: Boolean(link.querySelector(".md-icon")),
        ariaLabel: link.getAttribute("aria-label"),
      })),
    };
  })()`);
}

/** Library view state: heading/subtitle/title, notice, debug, selector + media chips. */
async function viewSnapshot(page) {
  return page.evaluate(`(() => ({
    heading: document.querySelector(".page-title")?.textContent?.trim() ?? "",
    subtitle: document.querySelector(".page-subtitle")?.textContent?.trim() ?? "",
    documentTitle: document.title,
    location: location.pathname + location.search,
    notice: document.querySelector("[data-library-notice]")?.textContent?.trim() ?? "",
    debug: window.__luthesca.state.debug.library ?? null,
    allWorksCurrent: document.querySelector('[data-library-link="all"]')?.getAttribute("aria-current") ?? null,
    currentLibraryLink: document.querySelector("[data-library-link]:not([data-library-link='all'])[aria-current='page']")?.dataset?.libraryLink ?? null,
    selector: (() => {
      const selector = document.querySelector("[data-library-selector]");
      const chips = [...document.querySelectorAll("[data-library-choice]")];
      const media = [...document.querySelectorAll(".library-toolbar [data-filter-chip]")];
      const toolbar = document.querySelector(".library-toolbar");
      return {
        present: Boolean(selector),
        role: selector?.getAttribute("role") ?? null,
        label: selector?.getAttribute("aria-label") ?? null,
        labelText: selector?.querySelector(".library-selector__label")?.textContent?.trim() ?? "",
        top: selector ? Math.round(selector.getBoundingClientRect().top) : null,
        toolbarTop: toolbar ? Math.round(toolbar.getBoundingClientRect().top) : null,
        width: selector ? Math.round(selector.getBoundingClientRect().width) : 0,
        choices: chips.map((chip) => ({
          id: chip.dataset.libraryChoice,
          label: chip.querySelector(".filter-chip__label")?.textContent?.trim() ?? "",
          pressed: chip.getAttribute("aria-pressed"),
          checkVisible: chip.querySelector(".filter-chip__check") ? getComputedStyle(chip.querySelector(".filter-chip__check")).display !== "none" : false,
          height: Math.round(chip.getBoundingClientRect().height),
        })),
        media: media.map((chip) => ({
          type: chip.dataset.mediaType,
          label: chip.querySelector(".filter-chip__label")?.textContent?.trim() ?? "",
          pressed: chip.getAttribute("aria-pressed"),
          checkVisible: chip.querySelector(".filter-chip__check") ? getComputedStyle(chip.querySelector(".filter-chip__check")).display !== "none" : false,
        })),
      };
    })(),
    badges: [...new Set([...document.querySelectorAll(".work-card__badge")].map((badge) => badge.textContent.trim()))],
  }))()`);
}

/** Token-driven light/dark metrics for the drawer group + active selector chip. */
async function drawerThemeMetrics(page) {
  return page.evaluate(`(() => {
    const style = (selector) => {
      const element = document.querySelector(selector);
      return element ? getComputedStyle(element) : null;
    };
    const links = [...document.querySelectorAll("[data-library-link]")];
    const current = links.find((link) => link.getAttribute("aria-current") === "page") ?? links[0] ?? null;
    const plain = links.find((link) => link.getAttribute("aria-current") !== "page") ?? null;
    const activeChip = style("[data-library-choice][aria-pressed='true']");
    return {
      theme: document.documentElement.dataset.theme ?? "auto",
      drawerBg: style("#nav-drawer .nav-drawer")?.backgroundColor ?? "",
      currentBg: current ? getComputedStyle(current).backgroundColor : "",
      currentColor: current ? getComputedStyle(current).color : "",
      plainColor: plain ? getComputedStyle(plain).color : "",
      activeChipBg: activeChip?.backgroundColor ?? "",
      groupBorder: style("[data-nav-group='libraries']")?.borderTopColor ?? "",
    };
  })()`);
}

/** Force a known theme through the shell quick-toggle (max two clicks). */
async function ensureTheme(page, theme) {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    const current = await page.evaluate("document.documentElement.dataset.theme");
    if (current === theme) return current;
    await page.click("#theme-toggle");
    await sleep(260);
  }
  return page.evaluate("document.documentElement.dataset.theme");
}

export { capture, drawerSnapshot, drawerThemeMetrics, ensureTheme, viewSnapshot };
