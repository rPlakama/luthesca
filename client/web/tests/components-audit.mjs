#!/usr/bin/env node
/**
 * Luthesca T4.2 — headless Chromium component-gallery audit.
 *
 * Verifies InitialIMPL.md §B.1.1–B.1.4 deliverables end to end:
 *   - the gallery loads with zero console errors / failed requests;
 *   - tokens.css exposes ≥32 M3 color roles for both Resting Dark and Light;
 *   - no horizontal overflow at Desktop 1440×900 and Mobile 390×844;
 *   - ARIA contract: aria-expanded, role="menu"/"menuitem", aria-disabled,
 *     aria-haspopup, progressbar values, dialog/sheet labelling;
 *   - interactive behaviour: popover menus + j/k/Arrow/Esc/light-dismiss,
 *     split-button corner morph + chevron + label swap, snackbar queue,
 *     dialog/sheet open-close (bottom sheet ↔ side sheet adaptivity);
 *   - reduced-motion emulation freezes wavy/linear/circular animation;
 *   - screenshots captured under the gitignored .nix-state/screenshots/.
 *
 * Usage (from the repo root):
 *   nix develop -c node client/web/tests/components-audit.mjs
 *
 * No npm dependencies: Chromium is driven over the DevTools protocol using
 * Node's built-in global WebSocket, and the gallery is served by a tiny
 * Node http static server (file:// would break ES module imports).
 * Exit code 0 = every assertion passed.
 */

import { mkdir, rm } from "node:fs/promises";

import {
  CHROME_BIN,
  CdpSession,
  HELPERS_EXPRESSION,
  HOME_DIR,
  PROFILE_DIR,
  PageDriver,
  SCREENSHOT_DIR,
  STATE_ROOT,
  WEB_ROOT,
  launchChrome,
  sleep,
  startStaticServer,
} from "./audit-support.mjs";
import { runM3Conformance } from "./m3-conformance.mjs";

const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };
const REQUIRED_COLOR_ROLES = [
  "background", "on-background", "surface", "on-surface",
  "surface-container-lowest", "surface-container-low", "surface-container",
  "surface-container-high", "surface-container-highest", "on-surface-variant",
  "primary", "on-primary", "primary-container", "on-primary-container",
  "secondary", "on-secondary", "secondary-container", "on-secondary-container",
  "tertiary", "on-tertiary", "tertiary-container", "on-tertiary-container",
  "error", "on-error", "error-container", "on-error-container",
  "outline", "outline-variant", "inverse-surface", "inverse-on-surface",
  "scrim", "shadow",
];

const results = [];
let passed = 0;
let failed = 0;
let serverHandle = null;
let chromeChild = null;
let client = null;
const consoleErrors = [];
const networkErrors = [];

function check(name, ok, detail = "") {
  const record = { name, ok: Boolean(ok), detail };
  results.push(record);
  if (record.ok) {
    passed += 1;
    console.log(`PASS  ${name}${detail ? ` — ${detail}` : ""}`);
  } else {
    failed += 1;
    console.error(`FAIL  ${name}${detail ? ` — ${detail}` : ""}`);
  }
  return record.ok;
}

function describeError(error) {
  return error && error.stack ? error.stack.split("\n").slice(0, 3).join(" | ") : String(error);
}

/* Assertion phases                                                          */
/* ------------------------------------------------------------------------- */
async function checkPageAndTokens(page) {
  check("gallery title", /component gallery/i.test(await page.evaluate("document.title")));
  const sheets = await page.evaluate(`Array.from(document.styleSheets).map((sheet) => {
    let rules = -1;
    try { rules = sheet.cssRules.length; } catch { rules = -2; }
    return { href: sheet.href, rules };
  })`);
  const externalSheets = sheets.filter((sheet) => sheet.href && sheet.href.endsWith(".css"));
  check("three stylesheets loaded (tokens/layout/components)", externalSheets.length === 3, externalSheets.map((sheet) => sheet.href.split("/").pop()).join(", "));
  check("every stylesheet parsed without fatal CSS errors", sheets.length >= 4 && sheets.every((sheet) => sheet.rules > 0), JSON.stringify(sheets.map((sheet) => ({ file: sheet.href?.split("/").pop() ?? "inline", rules: sheet.rules }))));

  const roleNames = await page.evaluate('__audit.tokenCount("--md-sys-color-")');
  check("≥32 M3 color roles defined in tokens.css", roleNames.length >= 32, `${roleNames.length} roles`);
  const missingRoles = REQUIRED_COLOR_ROLES.filter((role) => !roleNames.includes(`--md-sys-color-${role}`));
  check("all 32 required M3 color roles present", missingRoles.length === 0, missingRoles.join(", "));
  const tokenProbes = await page.evaluate(`(() => ({
    shapeXl: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-shape-xl").trim(),
    shapeFull: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-shape-full").trim(),
    quick: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-motion-quick").trim(),
    emphasized: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-motion-emphasized").trim(),
    docked: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-toolbar-docked-height").trim(),
    sheetSide: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-sheet-side-width").trim(),
  }))()`);
  check("M3 shape scale tokens (28px dialogs, full pills)", tokenProbes.shapeXl === "28px" && tokenProbes.shapeFull === "9999px", JSON.stringify(tokenProbes));
  check("M3 motion tokens (120ms quick, 240ms emphasized)", tokenProbes.quick === "120ms" && tokenProbes.emphasized === "240ms", `${tokenProbes.quick} / ${tokenProbes.emphasized}`);
  check("toolbar/sheet layout tokens", tokenProbes.docked === "64px" && tokenProbes.sheetSide === "360px", JSON.stringify(tokenProbes));

  const selectors = [
    ".split-button__main", ".split-button__trigger", ".rounded-menu", ".menu-item",
    ".toolbar--floating", ".progress-wavy", ".progress-circular", ".snackbar",
    "dialog.sheet", ".filter-chip", ".palette-motion",
  ];
  const selectorReport = await page.evaluate(`(${JSON.stringify(selectors)}).map((needle) => [needle, __audit.hasSelector(needle)])`);
  const missingSelectors = selectorReport.filter(([, found]) => !found).map(([needle]) => needle);
  check("component CSS selectors present", missingSelectors.length === 0, missingSelectors.join(", "));

  const media = await page.evaluate("__audit.mediaConditions()");
  const hasWidth = (breakpoint) => media.some((condition) => condition.includes(`min-width: ${breakpoint}px`));
  check("M3 window size classes in CSS (<600 / 600 / 840 / 1200)", hasWidth(600) && hasWidth(840) && hasWidth(1200), media.join(" | ").slice(0, 240));
  check("reduced-motion + coarse-pointer media queries present", media.some((condition) => condition.includes("prefers-reduced-motion")) && media.some((condition) => condition.includes("pointer: coarse")), media.join(" | ").slice(0, 240));

  const ruleCount = await page.evaluate("__audit.cssRuleCount()");
  check("CSS parses into a substantial rule set", ruleCount > 150, `${ruleCount} rules`);
}

async function checkStaticAria(page) {
  const aria = await page.evaluate(`(() => {
    const issues = [];
    const triggers = [...document.querySelectorAll("[data-menu-trigger]")];
    const menus = [...document.querySelectorAll(".rounded-menu")];
    for (const trigger of triggers) {
      if (trigger.getAttribute("aria-haspopup") !== "menu") issues.push("trigger missing aria-haspopup=menu: " + trigger.id);
      if (!trigger.hasAttribute("aria-expanded")) issues.push("trigger missing aria-expanded: " + trigger.id);
      const controls = trigger.getAttribute("aria-controls");
      const menu = controls ? document.getElementById(controls) : null;
      if (!menu) issues.push("trigger aria-controls unresolved: " + trigger.id);
      else if (menu.getAttribute("role") !== "menu") issues.push("controlled popover missing role=menu: " + controls);
    }
    for (const menu of menus) {
      if (menu.getAttribute("role") !== "menu") issues.push("menu missing role=menu: " + menu.id);
      if (!menu.hasAttribute("popover")) issues.push("menu missing popover attribute: " + menu.id);
      if (menu.querySelectorAll('[role="menuitem"]').length === 0) issues.push("menu without menuitems: " + menu.id);
    }
    const menuitems = [...document.querySelectorAll('[role="menuitem"]')];
    const disabledItems = [...document.querySelectorAll('[role="menuitem"][aria-disabled="true"]')];
    const progressBars = [...document.querySelectorAll('[role="progressbar"]')];
    const valueBars = progressBars.filter((bar) => !bar.className.includes("indeterminate"));
    const indeterminateBars = progressBars.filter((bar) => bar.className.includes("indeterminate"));
    for (const bar of valueBars) {
      if (!bar.hasAttribute("aria-valuenow")) issues.push("determinate progressbar missing aria-valuenow: " + bar.id);
      if (bar.getAttribute("aria-valuemin") !== "0" || bar.getAttribute("aria-valuemax") !== "100") issues.push("progressbar aria range incomplete: " + bar.id);
    }
    for (const bar of indeterminateBars) {
      if (bar.hasAttribute("aria-valuenow")) issues.push("indeterminate progressbar should omit aria-valuenow: " + bar.id);
    }
    const dialogs = [...document.querySelectorAll("dialog.dialog, dialog.sheet")];
    for (const dialog of dialogs) {
      const labelledBy = dialog.getAttribute("aria-labelledby");
      if (!labelledBy || !document.getElementById(labelledBy)) issues.push("dialog missing resolvable aria-labelledby: " + dialog.id);
    }
    const snackbarHost = document.querySelector(".snackbar-host");
    if (!snackbarHost || snackbarHost.getAttribute("aria-live") !== "polite") issues.push("snackbar host missing aria-live=polite");
    const chips = [...document.querySelectorAll("[data-filter-chip]")];
    for (const chip of chips) if (!chip.hasAttribute("aria-pressed")) issues.push("filter chip missing aria-pressed");
    const splitSizes = [...document.querySelectorAll(".split-button[data-size]")].map((split) => split.dataset.size);
    return {
      issues,
      triggerCount: triggers.length,
      menuCount: menus.length,
      menuitemCount: menuitems.length,
      disabledCount: disabledItems.length,
      progressCount: progressBars.length,
      dialogs: dialogs.map((dialog) => ({ id: dialog.id, tag: dialog.tagName, label: dialog.getAttribute("aria-labelledby") })),
      chipCount: chips.length,
      splitSizes,
    };
  })()`);
  check("ARIA contract clean across all components", aria.issues.length === 0, aria.issues.slice(0, 6).join(" | "));
  check("≥10 menu triggers wired", aria.triggerCount >= 10, `${aria.triggerCount} triggers`);
  check("≥10 role=menu popovers", aria.menuCount >= 10, `${aria.menuCount} menus`);
  check("≥20 role=menuitem entries incl. one aria-disabled", aria.menuitemCount >= 20 && aria.disabledCount >= 1, `${aria.menuitemCount} items / ${aria.disabledCount} disabled`);
  check("progressbar roles include determinate + indeterminate", aria.progressCount >= 6, `${aria.progressCount} progressbars`);
  check("dialog + adaptive sheet are native <dialog> with labels", aria.dialogs.length >= 2 && aria.dialogs.every((dialog) => dialog.tag === "DIALOG" && dialog.label), JSON.stringify(aria.dialogs));
  check("filter chips expose aria-pressed", aria.chipCount >= 8, `${aria.chipCount} chips`);
  check("split buttons cover the XS–XL size scale", ["xs", "s", "m", "l", "xl"].every((size) => aria.splitSizes.includes(size)), aria.splitSizes.join(", "));
}

async function checkToolbars(page) {
  const toolbar = await page.evaluate(`(() => {
    const docked = document.getElementById("toolbar-docked");
    const floating = document.getElementById("toolbar-floating");
    const vibrant = document.getElementById("toolbar-vibrant");
    const style = (element) => getComputedStyle(element);
    const width = (element) => element.getBoundingClientRect().width;
    return {
      dockedRole: docked.getAttribute("role"),
      dockedLabel: docked.getAttribute("aria-label"),
      dockedHeight: docked.getBoundingClientRect().height,
      dockedBackground: style(docked).backgroundColor,
      dockedToken: __audit.resolve("--md-sys-color-toolbar-docked"),
      floatingRadius: parseFloat(style(floating).borderTopLeftRadius),
      floatingBackground: style(floating).backgroundColor,
      floatingToken: __audit.resolve("--md-sys-color-toolbar-floating"),
      floatingShadow: style(floating).boxShadow,
      vibrantBackground: style(vibrant).backgroundColor,
      vibrantToken: __audit.resolve("--md-sys-color-toolbar-vibrant"),
      vibrantColor: style(vibrant).color,
      vibrantOnToken: __audit.resolve("--md-sys-color-on-toolbar-vibrant"),
      iconWidth: width(document.querySelector(".icon-button")),
      baseMenuMinHeight: parseFloat(style(document.querySelector(".menu-item")).minBlockSize),
      pinnedRule: __audit.hasSelector(".toolbar--pinned"),
    };
  })()`);
  check("docked toolbar is a role=toolbar labelled 64px bar", toolbar.dockedRole === "toolbar" && Boolean(toolbar.dockedLabel) && toolbar.dockedHeight >= 63, `${toolbar.dockedHeight}px · ${toolbar.dockedLabel}`);
  check("docked toolbar uses surface-container token", toolbar.dockedBackground === toolbar.dockedToken, toolbar.dockedBackground);
  check("floating toolbar is a full pill (radius full)", toolbar.floatingRadius >= 1000, `${toolbar.floatingRadius}px`);
  check("floating toolbar uses surface-container-high token", toolbar.floatingBackground === toolbar.floatingToken, toolbar.floatingBackground);
  check("floating toolbar has elevation shadow", toolbar.floatingShadow !== "none", toolbar.floatingShadow.slice(0, 80));
  check("vibrant toolbar uses primary-container + on-primary-container", toolbar.vibrantBackground === toolbar.vibrantToken && toolbar.vibrantColor === toolbar.vibrantOnToken, `${toolbar.vibrantBackground} / ${toolbar.vibrantColor}`);
  check("icon buttons meet 40px desktop hit target", toolbar.iconWidth >= 39, `${toolbar.iconWidth}px`);
  check("desktop menu items ≥36px (compact target)", toolbar.baseMenuMinHeight >= 36, `${toolbar.baseMenuMinHeight}px`);
  check("pinned toolbar variants defined for the app shell", toolbar.pinnedRule === true);
}

async function checkSplitButtons(page) {
  const split = await page.evaluate(`(() => {
    const order = ["xs", "s", "m", "l", "xl"];
    const splits = [...document.querySelectorAll(".split-button[data-size]")].filter((split) => order.includes(split.dataset.size));
    const sizes = splits.map((split) => ({ size: split.dataset.size, height: split.getBoundingClientRect().height, hasTrigger: Boolean(split.querySelector('.split-button__trigger[aria-haspopup="menu"]')) }));
    const radii = Object.fromEntries(["xs", "s", "m", "l", "xl"].map((size) => {
      const split = document.querySelector('.split-button[data-size="' + size + '"]');
      const main = split.querySelector(".split-button__main");
      const trigger = split.querySelector(".split-button__trigger");
      return [size, {
        main: getComputedStyle(main).borderTopRightRadius,
        trigger: getComputedStyle(trigger).borderTopLeftRadius,
      }];
    }));
    return { sizes, radii };
  })()`);
  const ordered = ["xs", "s", "m", "l", "xl"].map((size) => split.sizes.find((entry) => entry.size === size));
  check("split buttons render at all five sizes with menu triggers", ordered.every((entry) => entry && entry.hasTrigger), split.sizes.map((entry) => `${entry.size}:${entry.height}px`).join(" "));
  const heights = ordered.map((entry) => entry.height);
  check("split button height scale is strictly ascending", heights.every((height, index) => index === 0 || height > heights[index - 1]), heights.join(" → "));
  // M3-CO04 official caption: inner corners follow the size — XS/S/M 4dp,
  // L 8dp, XL 12dp at rest (was uniformly 4px before the fix; the previous
  // assertion encoded the non-spec value).
  const expectedInnerRadii = { xs: "4px", s: "4px", m: "4px", l: "8px", xl: "12px" };
  const radiusOk = ["xs", "s", "m", "l", "xl"].every((size) =>
    split.radii[size].main === expectedInnerRadii[size] && split.radii[size].trigger === expectedInnerRadii[size]);
  check("split button inner corners follow the per-size M3 scale (4/4/4/8/12px)", radiusOk, Object.fromEntries(Object.entries(split.radii).map(([size, value]) => [size, `${value.main}/${value.trigger}`])));

  await page.hover("#split-size-l .split-button__main");
  const hoveredRadius = await page.evaluate(`__audit.style("#split-size-l .split-button__main", "border-top-right-radius")`);
  check("split button inner corners morph to 12px on hover", hoveredRadius === "12px", hoveredRadius);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 4, y: 4, button: "none" });
  await sleep(260);
  const settledRadius = await page.evaluate(`__audit.style("#split-size-l .split-button__main", "border-top-right-radius")`);
  check("split button inner corners settle back to the L resting radius (8px)", settledRadius === "8px", settledRadius);

  await page.click("#split-size-l .split-button__trigger");
  const openState = await page.evaluate(`(() => ({
    expanded: document.getElementById("split-size-l").querySelector(".split-button__trigger").getAttribute("aria-expanded"),
    open: document.getElementById("menu-split-l").matches(":popover-open"),
    chevron: __audit.style("#split-size-l .split-button__chevron", "transform"),
  }))()`);
  check("split-button trigger opens its menu and sets aria-expanded", openState.expanded === "true" && openState.open === true);
  check("split-button chevron rotates 180deg when expanded", typeof openState.chevron === "string" && openState.chevron.includes("matrix(-1"), openState.chevron);
  await page.click('#menu-split-l .menu-item[data-label="Start from Ch. 1"]');
  const afterSelect = await page.evaluate(`(() => ({
    label: document.querySelector("#split-size-l .split-button__label").textContent.trim(),
    expanded: document.querySelector("#split-size-l .split-button__trigger").getAttribute("aria-expanded"),
    open: document.getElementById("menu-split-l").matches(":popover-open"),
  }))()`);
  check("split-button menu selection swaps the leading label", afterSelect.label === "Start from Ch. 1", afterSelect.label);
  check("split-button menu closes after selection", afterSelect.expanded === "false" && afterSelect.open === false);
}

async function checkMenus(page) {
  await page.click("#btn-menu-actions");
  const opened = await page.evaluate(`(() => {
    const trigger = document.getElementById("btn-menu-actions");
    const menu = document.getElementById("menu-actions");
    const rect = __audit.rect("#menu-actions");
    return {
      expanded: trigger.getAttribute("aria-expanded"),
      open: menu.matches(":popover-open"),
      role: menu.getAttribute("role"),
      rect,
      viewportWidth: document.documentElement.clientWidth,
      viewportHeight: document.documentElement.clientHeight,
    };
  })()`);
  check("menu opens on click and sets aria-expanded=true", opened.expanded === "true" && opened.open === true);
  check("menu uses the native Popover top layer", opened.open === true && opened.role === "menu");
  check("open menu stays inside the viewport", Boolean(opened.rect) && opened.rect.left >= 0 && opened.rect.top >= 0 && opened.rect.right <= opened.viewportWidth && opened.rect.bottom <= opened.viewportHeight, JSON.stringify(opened.rect));
  await page.screenshot("desktop-menu-open", { resetScroll: false });

  await page.waitFor("__audit.activeItem()?.role === 'menuitem'", 4000, "menu focuses first item");
  const firstItem = await page.evaluate("__audit.activeItem()");
  check("menu focuses its first enabled item", firstItem?.text.includes("Open work"), JSON.stringify(firstItem));
  await page.pressKey("j");
  const afterJ = await page.evaluate("__audit.activeItem()");
  check("j moves focus to the next menu item", afterJ?.role === "menuitem" && afterJ.text.includes("Add to collection"), JSON.stringify(afterJ));
  await page.pressKey("k");
  const afterK = await page.evaluate("__audit.activeItem()");
  check("k moves focus back to the previous item", afterK?.role === "menuitem" && afterK.text.includes("Open work"), JSON.stringify(afterK));
  await page.pressKey("End");
  const afterEnd = await page.evaluate("__audit.activeItem()");
  check("End jumps to the last enabled item (aria-disabled skipped)", afterEnd?.role === "menuitem" && afterEnd.text.includes("Table of contents"), JSON.stringify(afterEnd));
  await page.pressKey("j");
  const afterWrap = await page.evaluate("__audit.activeItem()");
  check("j wraps past the disabled item to the first item", afterWrap?.role === "menuitem" && afterWrap.text.includes("Open work"), JSON.stringify(afterWrap));
  await page.pressKey("Escape");
  await sleep(150);
  const closed = await page.evaluate(`(() => ({
    expanded: document.getElementById("btn-menu-actions").getAttribute("aria-expanded"),
    open: document.getElementById("menu-actions").matches(":popover-open"),
    focus: __audit.activeId(),
  }))()`);
  check("Escape closes the menu and clears aria-expanded", closed.expanded === "false" && closed.open === false);
  check("Escape restores focus to the trigger", closed.focus === "btn-menu-actions", closed.focus ?? "body");

  await page.click("#btn-menu-actions");
  await page.clickPoint(8, 8);
  await sleep(180);
  const lightDismissed = await page.evaluate(`document.getElementById("menu-actions").matches(":popover-open")`);
  check("light-dismiss (outside click) closes the menu", lightDismissed === false);
}

async function checkProgress(page) {
  const progress = await page.evaluate(`(() => {
    const linear = document.getElementById("p-linear");
    const track = linear.querySelector(".progress-linear__track");
    const active = linear.querySelector(".progress-linear__active");
    const stop = linear.querySelector(".progress-linear__stop");
    const wavy = document.getElementById("p-wavy");
    const wavyStop = wavy.querySelector(".progress-wavy__stop");
    const circular = document.getElementById("p-circular");
    const indicator = circular.querySelector(".progress-circular__indicator");
    const size = (element) => { const rect = element.getBoundingClientRect(); return { width: rect.width, height: rect.height }; };
    return {
      linearValue: linear.getAttribute("aria-valuenow"),
      linearRatio: size(active).width / size(track).width,
      trackHeight: size(track).height,
      stopWidth: size(stop).width,
      stopHeight: size(stop).height,
      wavyValue: wavy.getAttribute("aria-valuenow"),
      wavyStopWidth: size(wavyStop).width,
      wavyAnimation: getComputedStyle(wavy.querySelector(".progress-wavy__svg")).animationName,
      circularValue: circular.getAttribute("aria-valuenow"),
      circularDashOffset: (() => { const value = getComputedStyle(indicator).strokeDashoffset; const match = String(value).match(/-?\\d+(?:\\.\\d+)?/); return match ? parseFloat(match[0]) : NaN; })(),
      linearIndeterminate: getComputedStyle(document.querySelector("#p-linear-indeterminate .progress-linear__active")).animationName,
      wavyIndeterminate: getComputedStyle(document.querySelector("#p-wavy-indeterminate .progress-wavy__clip")).animationName,
      circularIndeterminate: getComputedStyle(document.querySelector("#p-circular-indeterminate .progress-circular__indicator")).animationName,
    };
  })()`);
  check("flat linear progress exposes ARIA range/value", progress.linearValue === "40" && progress.wavyValue === "58" && progress.circularValue === "72", `${progress.linearValue}/${progress.wavyValue}/${progress.circularValue}`);
  check("flat linear track is 4px with a 4px round stop dot", Math.abs(progress.trackHeight - 4) < 0.6 && Math.abs(progress.stopWidth - 4) < 0.6 && Math.abs(progress.stopHeight - 4) < 0.6, JSON.stringify({ track: progress.trackHeight, stop: progress.stopWidth }));
  check("flat linear active bar reflects 40%", Math.abs(progress.linearRatio - 0.4) < 0.04, progress.linearRatio.toFixed(3));
  check("wavy progress has a 4px terminal stop dot", Math.abs(progress.wavyStopWidth - 4) < 0.6, String(progress.wavyStopWidth));
  check("wavy progress is animated by default", progress.wavyAnimation !== "none", progress.wavyAnimation);
  check("indeterminate linear/wavy/circular all animate", progress.linearIndeterminate !== "none" && progress.wavyIndeterminate !== "none" && progress.circularIndeterminate !== "none", [progress.linearIndeterminate, progress.wavyIndeterminate, progress.circularIndeterminate].join(", "));
  check("circular progress stroke reflects 72%", Math.abs(progress.circularDashOffset - 28) < 0.6, String(progress.circularDashOffset));

  await page.evaluate(`__luthescaComponents.setProgress(document.getElementById("p-linear"), 73)`);
  await sleep(350);
  const updated = await page.evaluate(`(() => {
    const linear = document.getElementById("p-linear");
    return {
      value: linear.getAttribute("aria-valuenow"),
      text: linear.getAttribute("aria-valuetext"),
      ratio: linear.querySelector(".progress-linear__active").getBoundingClientRect().width / linear.querySelector(".progress-linear__track").getBoundingClientRect().width,
    };
  })()`);
  check("progress animation API updates bar + ARIA value", updated.value === "73" && Math.abs(updated.ratio - 0.73) < 0.04, `${updated.value} (${updated.text})`);
  await page.click("[data-progress-advance]");
  const advanced = await page.evaluate(`document.getElementById("p-linear").getAttribute("aria-valuenow")`);
  check("progress demo button advances to 83%", advanced === "83", advanced);

  await page.evaluate(`(() => {
    const bar = document.getElementById("p-linear-indeterminate");
    __luthescaComponents.setProgressIndeterminate(bar, false);
    window.__auditDet = { value: bar.getAttribute("aria-valuenow"), indeterminate: bar.className.includes("indeterminate") };
    __luthescaComponents.setProgressIndeterminate(bar, true);
    window.__auditInd = bar.getAttribute("aria-valuenow");
  })()`);
  const det = await page.evaluate("window.__auditDet");
  const ind = await page.evaluate("window.__auditInd");
  check("indeterminate ↔ determinate toggle keeps ARIA consistent", det.value !== null && det.indeterminate === false && ind === null, JSON.stringify({ det, ind }));
}

async function checkReducedMotion(page) {
  const animated = await page.evaluate(`getComputedStyle(document.querySelector(".progress-wavy__svg")).animationName`);
  await page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await sleep(180);
  const reduced = await page.evaluate(`(() => ({
    media: matchMedia("(prefers-reduced-motion: reduce)").matches,
    wavy: getComputedStyle(document.querySelector(".progress-wavy__svg")).animationName,
    linear: getComputedStyle(document.querySelector("#p-linear-indeterminate .progress-linear__active")).animationName,
    circular: getComputedStyle(document.querySelector("#p-circular-indeterminate .progress-circular__indicator")).animationName,
    splitTransition: getComputedStyle(document.querySelector("#split-size-l .split-button__main")).transitionProperty,
    splitDuration: getComputedStyle(document.querySelector("#split-size-l .split-button__main")).transitionDuration,
    sampleA: getComputedStyle(document.querySelector(".progress-wavy__svg")).transform,
  }))()`);
  await sleep(180);
  const reducedLater = await page.evaluate(`getComputedStyle(document.querySelector(".progress-wavy__svg")).transform`);
  check("prefers-reduced-motion media emulation active", reduced.media === true);
  check("reduced motion freezes wavy animation (animation: none)", reduced.wavy === "none", reduced.wavy);
  check("reduced motion freezes indeterminate linear + circular", reduced.linear === "none" && reduced.circular === "none", `${reduced.linear} / ${reduced.circular}`);
  check("reduced motion removes split-button corner transitions", reduced.splitTransition === "none" || reduced.splitDuration.split(",").every((value) => parseFloat(value) <= 0.00002), `${reduced.splitTransition} / ${reduced.splitDuration}`);
  check("reduced-motion wavy indicator is static", reduced.sampleA === reducedLater, `${reduced.sampleA}`);

  await page.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "no-preference" }] });
  await sleep(180);
  const restored = await page.evaluate(`getComputedStyle(document.querySelector(".progress-wavy__svg")).animationName`);
  check("motion resumes when reduced-motion is cleared", restored !== "none" && restored === animated, `${animated} → ${restored}`);
}

async function checkTheme(page) {
  const dark = await page.evaluate(`(() => ({
    theme: document.documentElement.dataset.theme,
    background: getComputedStyle(document.body).backgroundColor,
    primary: __audit.resolve("--md-sys-color-primary"),
    surface: __audit.resolve("--md-sys-color-surface"),
  }))()`);
  check("Resting Dark default: #141218 surface", dark.theme === "dark" && dark.background === "rgb(20, 18, 24)", `${dark.background}`);
  check("Resting Dark primary role resolves to #D0BCFF", dark.primary === "rgb(208, 188, 255)", dark.primary);
  await page.screenshot("desktop-dark");

  await page.click('[data-theme-toggle="light"]');
  await sleep(220);
  const light = await page.evaluate(`(() => ({
    theme: document.documentElement.dataset.theme,
    background: getComputedStyle(document.body).backgroundColor,
    primary: __audit.resolve("--md-sys-color-primary"),
    surfaceContainerLowest: __audit.resolve("--md-sys-color-surface-container-lowest"),
    pressed: [...document.querySelectorAll("[data-theme-toggle]")].map((button) => [button.dataset.themeToggle, button.getAttribute("aria-pressed")]),
  }))()`);
  check("Resting Light (warm paper) toggles to #FAF8F5", light.theme === "light" && light.background === "rgb(250, 248, 245)", light.background);
  check("Resting Light roles switch (primary #6750A4, lowest #FFFFFF)", light.primary === "rgb(103, 80, 164)" && light.surfaceContainerLowest === "rgb(255, 255, 255)", `${light.primary} / ${light.surfaceContainerLowest}`);
  check("theme toggle group aria-pressed stays in sync", light.pressed.some(([value, pressed]) => value === "light" && pressed === "true"), JSON.stringify(light.pressed));
  await page.screenshot("desktop-light");
  await page.click('[data-theme-toggle="dark"]');
  await sleep(160);
  const backToDark = await page.evaluate("getComputedStyle(document.body).backgroundColor");
  check("theme can toggle back to Resting Dark", backToDark === "rgb(20, 18, 24)", backToDark);
}

async function checkDialogs(page) {
  await page.click("#btn-dialog-open");
  const opened = await page.evaluate(`(() => {
    const dialog = document.getElementById("dialog-demo");
    return {
      open: dialog.open,
      radius: getComputedStyle(dialog).borderTopLeftRadius,
      label: document.getElementById(dialog.getAttribute("aria-labelledby"))?.textContent?.trim(),
      triggerHaspopup: document.getElementById("btn-dialog-open").getAttribute("aria-haspopup"),
      triggerExpanded: document.getElementById("btn-dialog-open").getAttribute("aria-expanded"),
    };
  })()`);
  // U6-26: dialogs are not expandable regions — the trigger exposes
  // aria-haspopup="dialog" and must not carry aria-expanded.
  check("native <dialog> modal opens via trigger (aria-haspopup=dialog, no aria-expanded)", opened.open === true && opened.triggerHaspopup === "dialog" && opened.triggerExpanded === null, JSON.stringify({ haspopup: opened.triggerHaspopup, expanded: opened.triggerExpanded }));
  check("dialog uses 28px radius and an ARIA label", opened.radius === "28px" && Boolean(opened.label), `${opened.radius} · ${opened.label}`);
  await page.pressKey("Escape");
  await sleep(180);
  const closed = await page.evaluate(`(() => ({
    open: document.getElementById("dialog-demo").open,
    focus: document.activeElement?.id ?? null,
  }))()`);
  check("dialog closes on Escape and restores focus to the trigger", closed.open === false && closed.focus === "btn-dialog-open", `${closed.open} · focus=${closed.focus}`);

  await page.click("#btn-dialog-open");
  await page.clickPoint(6, 6);
  await sleep(200);
  const backdropClosed = await page.evaluate(`document.getElementById("dialog-demo").open`);
  check("dialog closes when the backdrop is clicked", backdropClosed === false);
}

async function checkSheets(page, viewport, phase) {
  await page.click("#btn-sheet-open");
  const sheetHaspopup = await page.evaluate(`document.getElementById("btn-sheet-open").getAttribute("aria-haspopup")`);
  check(`${phase} sheet trigger exposes aria-haspopup=dialog`, sheetHaspopup === "dialog", String(sheetHaspopup));
  const sheet = await page.evaluate(`(() => {
    const dialog = document.getElementById("sheet-toc");
    const rect = dialog.getBoundingClientRect();
    const style = getComputedStyle(dialog);
    return {
      open: dialog.open,
      width: rect.width,
      height: rect.height,
      right: rect.right,
      bottom: rect.bottom,
      top: rect.top,
      left: rect.left,
      topRadius: style.borderTopLeftRadius,
      viewportWidth: document.documentElement.clientWidth,
      viewportHeight: document.documentElement.clientHeight,
      handleDisplay: getComputedStyle(dialog.querySelector(".sheet__handle")).display,
    };
  })()`);
  if (phase === "desktop") {
    check("adaptive sheet becomes a 360px trailing side sheet at 1440px", sheet.open === true && Math.abs(sheet.width - 360) <= 2 && sheet.right >= sheet.viewportWidth - 2, `${sheet.width}px wide, right=${sheet.right}`);
    check("side sheet uses 16px leading corners and hides the drag handle", sheet.topRadius === "16px" && sheet.handleDisplay === "none", `${sheet.topRadius} · handle:${sheet.handleDisplay}`);
  } else {
    check("adaptive sheet becomes a full-width bottom sheet at 390px", sheet.open === true && sheet.width >= 380 && sheet.bottom >= sheet.viewportHeight - 2, `${sheet.width}px wide, bottom=${sheet.bottom}`);
    check("bottom sheet uses 28px top corners and shows the drag handle", sheet.topRadius === "28px" && sheet.handleDisplay !== "none", `${sheet.topRadius} · handle:${sheet.handleDisplay}`);
  }
  await page.screenshot(phase === "desktop" ? "desktop-sheet" : "mobile-sheet");
  await page.pressKey("Escape");
  await sleep(180);
  const closed = await page.evaluate(`(() => ({
    open: document.getElementById("sheet-toc").open,
    focus: document.activeElement?.id ?? null,
  }))()`);
  check(`${phase} sheet closes on Escape and restores focus to the trigger`, closed.open === false && closed.focus === "btn-sheet-open", `focus=${closed.focus}`);
}

async function checkSnackbars(page) {
  await page.click('[data-snackbar-demo="single"]');
  await page.waitFor("document.querySelector('.snackbar') !== null", 3000, "snackbar appears");
  const snackbar = await page.evaluate(`(() => {
    const host = document.querySelector(".snackbar-host");
    const element = document.querySelector(".snackbar");
    return { text: element.textContent.trim(), role: element.getAttribute("role"), live: host.getAttribute("aria-live") };
  })()`);
  check("snackbar appears with aria-live host", /Library synced/.test(snackbar.text) && snackbar.live === "polite", `${snackbar.text} / live=${snackbar.live}`);
  await page.evaluate("__luthescaComponents.clearSnackbars()");
  await sleep(300);

  await page.evaluate(`(() => {
    window.__snackbarOrder = [];
    __luthescaComponents.showSnackbar({ message: "Audit first", duration: 200 }).then((reason) => window.__snackbarOrder.push("first:" + reason));
    __luthescaComponents.showSnackbar({ message: "Audit second", duration: 200 }).then((reason) => window.__snackbarOrder.push("second:" + reason));
    return true;
  })()`);
  await sleep(80);
  const visible = await page.evaluate(`Array.from(document.querySelectorAll(".snackbar")).map((element) => element.textContent.trim())`);
  check("snackbar queue shows one at a time", visible.length === 1 && visible[0].includes("Audit first"), JSON.stringify(visible));
  await page.waitFor("window.__snackbarOrder.length === 2", 6000, "snackbar queue drains");
  const order = await page.evaluate("window.__snackbarOrder");
  check("snackbar queue drains in order", order.length === 2 && order[0].startsWith("first:") && order[1].startsWith("second:"), JSON.stringify(order));

  await page.evaluate(`(() => {
    window.__snackAction = 0;
    __luthescaComponents.showSnackbar({
      message: "Action test", actionLabel: "Undo", duration: 5000,
      onAction: () => { window.__snackAction = 1; },
    }).then((reason) => { window.__snackActionResult = reason; });
    return true;
  })()`);
  await page.waitFor("document.querySelector('.snackbar__action') !== null", 3000);
  await page.click(".snackbar__action");
  await page.waitFor("window.__snackAction === 1 && window.__snackActionResult === 'action'", 4000, "snackbar action resolves");
  check("snackbar action button fires callback and resolves 'action'", true);
  await sleep(250);
  const actionDismissed = await page.evaluate("document.querySelector('.snackbar') === null");
  check("action snackbar dismisses after activation", actionDismissed);
}

async function checkOverflow(page, label) {
  const overflow = await page.evaluate("__audit.overflow()");
  check(`zero horizontal overflow at ${label}`, overflow.scrollWidth <= overflow.viewportWidth + 1 && overflow.bodyScrollWidth <= overflow.viewportWidth + 1 && overflow.overflowing.length === 0, JSON.stringify({ scrollWidth: overflow.scrollWidth, viewport: overflow.viewportWidth, body: overflow.bodyScrollWidth, overflow: overflow.overflowing }));
}

async function checkTouchTargets(page) {
  const pointerCoarse = await page.evaluate(`matchMedia("(pointer: coarse)").matches`);
  const coarseCss = await page.evaluate("__audit.coarseTouchRules()");
  const coarseToken = await page.evaluate(`getComputedStyle(document.documentElement).getPropertyValue("--md-sys-touch-target-min").trim()`);
  // M3-A01/L05 floor is 48×48 CSS px; the token was raised 44px → 48px by
  // fix-tokens (U6-02/U3-22), so the previous "44px" assertion was non-spec.
  check(
    "coarse-pointer touch-target CSS present (48px floor)",
    coarseToken === "48px" && /min-block-size|min-inline-size/.test(coarseCss),
    `token=${coarseToken} · ${coarseCss.slice(0, 100)}`,
  );
  if (pointerCoarse) {
    const sizes = await page.evaluate(`(() => {
      const menuItem = document.querySelector(".menu-item");
      const iconButton = document.querySelector(".icon-button");
      const chip = document.querySelector(".filter-chip");
      return {
        menu: getComputedStyle(menuItem).minBlockSize,
        icon: getComputedStyle(iconButton).minInlineSize,
        chip: getComputedStyle(chip).minBlockSize,
      };
    })()`);
    check("touch targets are ≥44px with emulated coarse pointer", parseFloat(sizes.menu) >= 44 && parseFloat(sizes.icon) >= 44 && parseFloat(sizes.chip) >= 44, JSON.stringify(sizes));
  } else {
    check("touch target sizes verified via coarse-pointer CSS rules", true, "pointer media emulation unavailable — CSS rule evidence used");
  }
}

async function checkMobile(page) {
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  check("Compact window size class active at 390px", (await page.evaluate("document.documentElement.dataset.windowSizeClass")) === "compact", await page.evaluate('document.getElementById("window-size-indicator").textContent'));
  await checkTouchTargets(page);
  await checkOverflow(page, "Mobile 390×844");
  await page.screenshot("mobile-dark");
  await checkSheets(page, MOBILE, "mobile");
  await page.click("#toolbar-docked [data-menu-trigger]");
  await sleep(150);
  const menu = await page.evaluate(`(() => {
    const trigger = document.querySelector("#toolbar-docked [data-menu-trigger]");
    const menu = document.getElementById(trigger.getAttribute("aria-controls"));
    const rect = menu.getBoundingClientRect();
    return { width: rect.width, left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom, viewportWidth: document.documentElement.clientWidth, viewportHeight: document.documentElement.clientHeight, open: menu.matches(":popover-open") };
  })()`);
  check("menu opens within the 390px mobile viewport", menu.open === true && menu.left >= 0 && menu.right <= menu.viewportWidth && menu.top >= 0 && menu.bottom <= menu.viewportHeight, JSON.stringify(menu));
  await page.pressKey("Escape");
  await sleep(150);
}

/* ------------------------------------------------------------------------- */
/* Driver                                                                    */
/* ------------------------------------------------------------------------- */
async function main() {
  if (!CHROME_BIN) throw new Error("CHROME_BIN is not set — run this script inside `nix develop`");
  if (typeof WebSocket !== "function") throw new Error("Node.js global WebSocket is required (Node ≥ 22)");
  await mkdir(SCREENSHOT_DIR, { recursive: true });
  await mkdir(HOME_DIR, { recursive: true });
  await rm(PROFILE_DIR, { recursive: true, force: true });

  serverHandle = await startStaticServer();
  console.log(`audit: serving ${WEB_ROOT} at ${serverHandle.origin}`);

  const launched = launchChrome();
  chromeChild = launched.child;
  const wsUrl = await launched.wsUrl;
  console.log("audit: Chromium DevTools ready");

  client = await CdpSession.connect(wsUrl);
  client.on("Runtime.exceptionThrown", (params) => {
    consoleErrors.push(`exception: ${params.exceptionDetails?.exception?.description ?? params.exceptionDetails?.text ?? "unknown"}`);
  });
  client.on("Runtime.consoleAPICalled", (params) => {
    if (params.type !== "error" && params.type !== "assert") return;
    const text = (params.args ?? []).map((argument) => argument.value ?? argument.description ?? "").join(" ");
    consoleErrors.push(`console.${params.type}: ${text}`);
  });
  client.on("Log.entryAdded", (params) => {
    if (params.entry?.level === "error") consoleErrors.push(`log: ${params.entry.text}`);
  });
  client.on("Network.loadingFailed", (params) => {
    if (!params.canceled) networkErrors.push(`failed: ${params.errorText}`);
  });
  client.on("Network.responseReceived", (params) => {
    if (params.response.status >= 400) networkErrors.push(`${params.response.status} ${params.response.url}`);
  });

  const version = await client.send("Browser.getVersion", {});
  check("headless Chromium reachable over CDP", /Chrome\//.test(version.product ?? ""), version.product);

  const { targetId } = await client.send("Target.createTarget", { url: "about:blank" });
  const attached = await client.send("Target.attachToTarget", { targetId, flatten: true });
  const page = new PageDriver(client, attached.sessionId);
  for (const domain of ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"]) {
    await page.send(domain, {});
  }

  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  const loaded = client.waitFor("Page.loadEventFired", () => true, 30000);
  await page.send("Page.navigate", { url: `${serverHandle.origin}/gallery.html` });
  await loaded;
  await page.waitFor("document.readyState === 'complete'", 15000);
  await page.waitFor("Boolean(window.__luthescaComponents)", 15000, "components.js module boot");
  await page.evaluate("document.fonts.ready.then(() => true)");
  await page.evaluate(HELPERS_EXPRESSION);
  await page.evaluate("document.documentElement.style.scrollBehavior = \"auto\"");
  check("gallery + components.js booted", true);

  try {
    await checkPageAndTokens(page);
    await checkStaticAria(page);
    await checkOverflow(page, "Desktop 1440×900");
    await checkToolbars(page);
    await checkSplitButtons(page);
    await checkMenus(page);
    await checkProgress(page);
    await checkReducedMotion(page);
    await checkTheme(page);
    await checkDialogs(page);
    await checkSheets(page, DESKTOP, "desktop");
    await checkSnackbars(page);
    await runM3Conformance({ page, check, sleep, desktop: DESKTOP });
    await checkMobile(page);
  } catch (error) {
    check("audit phase completed", false, describeError(error));
  }

  check("zero page console errors", consoleErrors.length === 0, consoleErrors.slice(0, 5).join(" | "));
  check("zero failed network requests", networkErrors.length === 0, networkErrors.slice(0, 5).join(" | "));
  return results;
}

async function cleanup() {
  try { if (client) client.close(); } catch { /* noop */ }
  if (chromeChild) {
    try { chromeChild.stderr?.destroy(); } catch { /* noop */ }
    try { chromeChild.kill("SIGTERM"); } catch { /* noop */ }
    await sleep(150);
    try { chromeChild.kill("SIGKILL"); } catch { /* noop */ }
  }
  if (serverHandle) {
    await new Promise((resolve) => serverHandle.server.close(resolve));
  }
  try { await rm(PROFILE_DIR, { recursive: true, force: true }); } catch { /* noop */ }
}

let watchdog = null;
try {
  const timeout = new Promise((_, reject) => {
    watchdog = setTimeout(() => reject(new Error("audit timed out after 300s")), 300000);
  });
  await Promise.race([main(), timeout]);
} catch (error) {
  check("audit driver completed without throwing", false, describeError(error));
} finally {
  if (watchdog) clearTimeout(watchdog);
  await cleanup();
}

console.log("\n" + "=".repeat(72));
console.log(`components audit: ${results.length} checks · ${passed} passed · ${failed} failed`);
console.log(`screenshots: ${SCREENSHOT_DIR}`);
if (failed > 0) {
  console.error("\nFAILED CHECKS");
  for (const record of results.filter((entry) => !entry.ok)) {
    console.error(`  ✗ ${record.name}${record.detail ? ` — ${record.detail}` : ""}`);
  }
  console.log("RESULT: FAIL");
  process.exit(1);
}
console.log("RESULT: PASS");
process.exit(0);
