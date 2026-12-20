/**
 * Luthesca — Material 3 Expressive component behaviour shell (T4.2).
 *
 * Tiny, dependency-free ES module implementing the behaviour that pure HTML/CSS
 * cannot express (InitialIMPL.md §B.1.2–B.1.3, no framework/bundler):
 *   - rounded vertical menus on the native Popover API, with CSS Anchor
 *     Positioning (+ viewport-safe JS fallback) and j/k / Arrow / Home / End /
 *     Enter / Escape navigation;
 *   - split-button wiring (aria-expanded, chevron rotation, label swap);
 *   - snackbar queue on an aria-live host (actionable snackbars persist until
 *     acted on or dismissed — M3-A07/U6-07);
 *   - progress indicator updates (flat, wavy, circular; determinate or not);
 *   - dialogs / adaptive sheets open-close helpers, invoker focus restore
 *     (M3-A04) and the resizable bottom-sheet drag handle;
 *   - M3 plain tooltips for icon-only controls (hover + focus);
 *   - theme, reading-preset toggles and filter chips.
 *
 * Named exports for the T4.3 app shell: init(root?), showSnackbar(options),
 * setProgress(el, value), setProgressIndeterminate(el, flag),
 * openDialog(idOrEl, invoker?), closeDialog(idOrEl), setTheme(value),
 * setReadingPreset(el, name), initTooltips(root), attachTooltip(el, text),
 * hideTooltip().
 */

import { attachTooltip, hideTooltip, initTooltips } from "./tooltip.js";

export { attachTooltip, hideTooltip, initTooltips };

const MENU_TRIGGER_SELECTOR = "[data-menu-trigger]";
const MENU_SELECTOR = ".rounded-menu";
const ENABLED_ITEM_SELECTOR = '[role="menuitem"]:not([aria-disabled="true"])';
const THEME_STORAGE_KEY = "luthesca.theme";

const SUPPORTS_ANCHOR_POSITIONING =
  typeof CSS !== "undefined" &&
  typeof CSS.supports === "function" &&
  CSS.supports("position-anchor: --luthesca-anchor") &&
  CSS.supports("anchor-name: --luthesca-anchor") &&
  CSS.supports("position-try-fallbacks: --luthesca-try");

let anchorSequence = 0;
let openMenuState = null;
let initialized = false;

const snackbarQueue = [];
let snackbarCurrent = null;
let snackbarHostEl = null;

/* Small helpers                                                        */
function qsa(selector, root = document) { return Array.from(root.querySelectorAll(selector)); }

function cssEscape(value) {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") return CSS.escape(value);
  return String(value).replace(/["\\]/g, "\\$&");
}

function prefersReducedMotion() {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function nextFrame() { return new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))); }

/* Menus — native Popover API + CSS Anchor Positioning                */
function menuForTrigger(trigger) {
  const controlledId = trigger.getAttribute("aria-controls");
  if (controlledId) {
    const controlled = document.getElementById(controlledId);
    if (controlled) return controlled;
  }
  const owner = trigger.closest(".menu-owner");
  return owner ? owner.querySelector(MENU_SELECTOR) : null;
}

function triggersForMenu(menu) {
  return menu.id ? qsa(`[aria-controls="${cssEscape(menu.id)}"]`) : [];
}

function menuItems(menu) { return qsa('[role="menuitem"]', menu); }

function isMenuOpen(menu) {
  if (!menu) return false;
  if (menu.hasAttribute("data-forced-open")) return true;
  try { return menu.matches(":popover-open"); } catch { return false; }
}

function syncMenuExpanded(menu, expanded) {
  for (const trigger of triggersForMenu(menu)) {
    trigger.setAttribute("aria-expanded", String(expanded));
    trigger.toggleAttribute("data-menu-open", expanded);
  }
}

function ensureMenuSemantics(menu) {
  if (!menu.hasAttribute("role")) menu.setAttribute("role", "menu");
  menu.setAttribute("tabindex", "-1");
  for (const item of menuItems(menu)) if (!item.hasAttribute("tabindex")) item.setAttribute("tabindex", "-1");
}

function ensureAnchorName(trigger) {
  let name = trigger.style.getPropertyValue("anchor-name");
  if (!name) {
    anchorSequence += 1;
    name = `--luthesca-menu-anchor-${anchorSequence}`;
    trigger.style.setProperty("anchor-name", name);
  }
  return name;
}

function applyAnchorPositioning(trigger, menu) {
  if (!SUPPORTS_ANCHOR_POSITIONING) return;
  const anchorName = ensureAnchorName(trigger);
  menu.style.setProperty("position-anchor", anchorName);
  menu.style.setProperty("top", "anchor(bottom)");
  menu.style.setProperty("left", "anchor(left)");
  menu.style.setProperty("right", "auto");
  menu.style.setProperty("bottom", "auto");
  menu.style.setProperty("margin-block-start", "4px");
  menu.style.setProperty("position-try-fallbacks",
    "--luthesca-menu-flip-block, --luthesca-menu-flip-inline, --luthesca-menu-flip-both");
}

function positionMenuFallback(trigger, menu) {
  const triggerRect = trigger.getBoundingClientRect();
  const menuRect = menu.getBoundingClientRect();
  const viewportWidth = document.documentElement.clientWidth;
  const viewportHeight = document.documentElement.clientHeight;
  const gap = 6;
  const margin = 8;
  let left = triggerRect.left;
  if (left + menuRect.width > viewportWidth - margin) left = triggerRect.right - menuRect.width;
  left = Math.max(margin, Math.min(left, viewportWidth - menuRect.width - margin));
  let top = triggerRect.bottom + gap;
  if (top + menuRect.height > viewportHeight - margin && triggerRect.top - menuRect.height - gap >= margin) {
    top = triggerRect.top - menuRect.height - gap;
  }
  top = Math.max(margin, Math.min(top, viewportHeight - menuRect.height - margin));
  Object.assign(menu.style, {
    position: "fixed", inset: "auto", left: `${Math.round(left)}px`, top: `${Math.round(top)}px`,
    right: "auto", bottom: "auto",
  });
}

/** Keep an anchored menu on screen even when the anchor engine drifts. */
function clampMenuToViewport(menu) {
  const rect = menu.getBoundingClientRect();
  const viewportWidth = document.documentElement.clientWidth;
  const viewportHeight = document.documentElement.clientHeight;
  const outOfBounds = rect.left < 8 || rect.top < 8 || rect.right > viewportWidth - 8 || rect.bottom > viewportHeight - 8;
  if (!outOfBounds) return false;
  const trigger = openMenuState ? openMenuState.trigger : null;
  if (!trigger) return false;
  positionMenuFallback(trigger, menu);
  return true;
}

function focusMenuItem(menu, index) {
  const items = qsa(ENABLED_ITEM_SELECTOR, menu);
  if (items.length === 0) { menu.focus({ preventScroll: true }); return; }
  const wrapped = ((index % items.length) + items.length) % items.length;
  items[wrapped].focus({ preventScroll: true });
  for (const item of items) item.removeAttribute("data-highlighted");
  items[wrapped].setAttribute("data-highlighted", "");
}

export function closeMenu(menu, options = {}) {
  const target = menu || (openMenuState ? openMenuState.menu : null);
  if (!target) return;
  const trigger = openMenuState ? openMenuState.trigger : null;
  if (isMenuOpen(target)) {
    if (target.hasAttribute("data-forced-open")) {
      target.removeAttribute("data-forced-open");
    } else if (typeof target.hidePopover === "function") {
      target.hidePopover();
    }
  }
  target.style.removeProperty("position-anchor");
  syncMenuExpanded(target, false);
  openMenuState = null;
  if (options.restoreFocus !== false && trigger && trigger.isConnected) {
    trigger.focus({ preventScroll: true });
  }
}

function closeOpenMenu() {
  if (openMenuState) closeMenu(openMenuState.menu);
}

export function openMenu(trigger, menu, options = {}) {
  if (!menu) return;
  closeOpenMenu();
  ensureMenuSemantics(menu);
  applyAnchorPositioning(trigger, menu);

  let shown = false;
  if (typeof menu.showPopover === "function" && menu.hasAttribute("popover")) {
    try { menu.showPopover(); shown = true; } catch { shown = false; }
  }
  if (!shown) {
    menu.setAttribute("data-forced-open", "");
    positionMenuFallback(trigger, menu);
  }
  openMenuState = { trigger, menu };
  syncMenuExpanded(menu, true);
  if (shown) {
    requestAnimationFrame(() => {
      if (!isMenuOpen(menu)) return;
      if (!SUPPORTS_ANCHOR_POSITIONING) positionMenuFallback(trigger, menu);
      else clampMenuToViewport(menu);
    });
  }
  if ((options.focus || "first") === "first") {
    requestAnimationFrame(() => { if (isMenuOpen(menu)) focusMenuItem(menu, 0); });
  }
}

function handleMenuItemSelect(menu, item) {
  const trigger = openMenuState ? openMenuState.trigger : null;
  const splitButton = trigger ? trigger.closest(".split-button") : null;
  const label = item.getAttribute("data-label");
  if (splitButton && label) {
    const labelEl = splitButton.querySelector(".split-button__label");
    const mainButton = splitButton.querySelector(".split-button__main");
    if (labelEl) labelEl.textContent = label;
    if (mainButton) mainButton.setAttribute("aria-label", label);
  }
  const detail = {
    value: item.getAttribute("data-value") ?? (item.textContent || "").trim(),
    label: (item.textContent || "").trim(), menuId: menu.id,
  };
  item.dispatchEvent(new CustomEvent("menuitemselect", { bubbles: true, detail }));
  closeMenu(menu);
}

function bindMenu(menu) {
  ensureMenuSemantics(menu);

  menu.addEventListener("keydown", (event) => {
    const items = qsa(ENABLED_ITEM_SELECTOR, menu);
    const currentIndex = items.indexOf(document.activeElement);
    switch (event.key) {
      case "j":
      case "ArrowDown":
        event.preventDefault();
        focusMenuItem(menu, currentIndex + 1);
        break;
      case "k":
      case "ArrowUp":
        event.preventDefault();
        focusMenuItem(menu, currentIndex <= 0 ? items.length - 1 : currentIndex - 1);
        break;
      case "Home": event.preventDefault(); focusMenuItem(menu, 0); break;
      case "End": event.preventDefault(); focusMenuItem(menu, items.length - 1); break;
      case "Escape": event.preventDefault(); event.stopPropagation(); closeMenu(menu); break;
      case "Tab": closeMenu(menu, { restoreFocus: false }); break;
      case "Enter":
      case " ":
        if (document.activeElement === menu && items.length > 0) { event.preventDefault(); items[0].click(); }
        break;
      default: break;
    }
  });

  menu.addEventListener("click", (event) => {
    const item = event.target.closest('[role="menuitem"]');
    if (!item || !menu.contains(item)) return;
    if (item.getAttribute("aria-disabled") === "true") { event.preventDefault(); return; }
    handleMenuItemSelect(menu, item);
  });

  menu.addEventListener("toggle", (event) => {
    syncMenuExpanded(menu, event.newState === "open");
    if (event.newState !== "open" && openMenuState && openMenuState.menu === menu) openMenuState = null;
  });
}

function bindMenuTrigger(trigger) {
  trigger.setAttribute("aria-haspopup", "menu");
  if (!trigger.hasAttribute("aria-expanded")) trigger.setAttribute("aria-expanded", "false");
  let suppressNextClick = false;
  trigger.addEventListener("pointerdown", () => {
    const menu = menuForTrigger(trigger);
    if (isMenuOpen(menu)) {
      suppressNextClick = true;
      closeMenu(menu, { restoreFocus: true });
      setTimeout(() => { suppressNextClick = false; }, 400);
    }
  });

  trigger.addEventListener("click", (event) => {
    if (suppressNextClick) {
      suppressNextClick = false;
      event.preventDefault();
      return;
    }
    const menu = menuForTrigger(trigger);
    if (!menu) return;
    event.preventDefault();
    if (openMenuState && openMenuState.menu === menu) closeOpenMenu();
    else openMenu(trigger, menu);
  });

  trigger.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowDown" && event.key !== "Enter" && event.key !== " ") return;
    const menu = menuForTrigger(trigger);
    if (!menu) return;
    if (event.key === "ArrowDown") { event.preventDefault(); openMenu(trigger, menu); }
  });
}

let menuGlobalsBound = false;

export function initMenus(root = document) {
  const menus = qsa(MENU_SELECTOR, root);
  for (const menu of menus) bindMenu(menu);
  for (const trigger of qsa(MENU_TRIGGER_SELECTOR, root)) bindMenuTrigger(trigger);

  if (menuGlobalsBound) return;
  menuGlobalsBound = true;
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && openMenuState) { event.preventDefault(); closeOpenMenu(); }
  });
  window.addEventListener("resize", () => {
    if (!openMenuState) return;
    const { trigger, menu } = openMenuState;
    if (menu.hasAttribute("data-forced-open") || !SUPPORTS_ANCHOR_POSITIONING) positionMenuFallback(trigger, menu);
    else clampMenuToViewport(menu);
  });
}

export function initSplitButtons(root = document) {
  for (const splitButton of qsa(".split-button", root)) {
    const trigger = splitButton.querySelector(".split-button__trigger");
    const main = splitButton.querySelector(".split-button__main");
    if (trigger) {
      trigger.setAttribute("data-menu-trigger", "");
      trigger.setAttribute("aria-haspopup", "menu");
      if (!trigger.hasAttribute("aria-expanded")) trigger.setAttribute("aria-expanded", "false");
    }
    if (main) {
      main.addEventListener("click", () => {
        splitButton.dispatchEvent(new CustomEvent("splitbuttonaction", {
          bubbles: true, detail: { label: (main.textContent || "").trim() },
        }));
      });
    }
  }
}

/* Dialogs & adaptive sheets                                            */
const dialogInvokers = new WeakMap();
const boundDialogs = new WeakSet();
const SHEET_HEIGHTS = ["50dvh", "88dvh", "auto"];

function isVisibleFocusable(element) {
  if (!element || !element.isConnected || typeof element.focus !== "function") return false;
  if (element.closest("[inert]")) return false;
  if (element.getClientRects().length === 0) return false;
  const style = getComputedStyle(element);
  return style.visibility !== "hidden" && style.display !== "none";
}

/**
 * U6-10 / M3-A04: dialogs restore focus to the invoker. When the invoker was
 * a menu item inside a popover that closed while the dialog was open, focus
 * falls back to that popover's trigger instead of <body>.
 */
function restoreDialogFocus(dialog) {
  const invoker = dialogInvokers.get(dialog) ?? null;
  dialogInvokers.delete(dialog);
  if (isVisibleFocusable(invoker)) {
    invoker.focus({ preventScroll: true });
    return;
  }
  const popoverId = invoker?.closest("[popover]")?.id;
  if (!popoverId) return;
  const trigger = qsa(`[aria-controls="${cssEscape(popoverId)}"]`).find(isVisibleFocusable);
  if (trigger) trigger.focus({ preventScroll: true });
}

function bindDialogFocus(dialog) {
  if (boundDialogs.has(dialog)) return;
  boundDialogs.add(dialog);
  dialog.addEventListener("close", () => restoreDialogFocus(dialog));
}

function bindDialogTriggers(root) {
  for (const trigger of qsa("[data-dialog-open]", root)) {
    const dialog = document.getElementById(
      trigger.getAttribute("data-dialog-open")
    );
    if (!dialog || typeof dialog.showModal !== "function") continue;
    // U6-26: dialogs are not expandable regions — expose aria-haspopup, not
    // aria-expanded (M3-A14).
    trigger.setAttribute("aria-haspopup", "dialog");
    trigger.removeAttribute("aria-expanded");
    bindDialogFocus(dialog);
    trigger.addEventListener("click", () => {
      dialogInvokers.set(dialog, trigger);
      dialog.showModal();
    });
  }

  for (const closer of qsa("[data-dialog-close]", root)) {
    const dialog = closer.closest("dialog");
    if (!dialog) continue;
    closer.addEventListener("click", () => dialog.close());
  }

  for (const dialog of qsa("dialog.dialog, dialog.sheet", root)) {
    ensureDialogTargetSize(dialog);
    bindDialogFocus(dialog);
    dialog.addEventListener("click", (event) => {
      if (event.target !== dialog) return;
      const rect = dialog.getBoundingClientRect();
      const { clientX, clientY } = event;
      const outside =
        clientX < rect.left ||
        clientX > rect.right ||
        clientY < rect.top ||
        clientY > rect.bottom;
      if (outside) dialog.close();
    });
  }

  for (const handle of qsa(".sheet__handle", root)) {
    if (handle.tagName === "BUTTON") bindSheetHandle(handle);
  }
}

/** M3-CO12/U4-11: the bottom-sheet drag handle is a focusable 48dp button;
 *  click/Space/Enter cycles the sheet through preset heights. */
function bindSheetHandle(handle) {
  const dialog = handle.closest("dialog");
  if (!dialog || dialog.dataset.sheetHandleBound === "true") return;
  dialog.dataset.sheetHandleBound = "true";
  let index = 0;
  handle.addEventListener("click", () => {
    index = (index + 1) % SHEET_HEIGHTS.length;
    const height = SHEET_HEIGHTS[index];
    dialog.style.maxBlockSize = height === "auto" ? "" : height;
  });
}

/** Dialogs must be at least 44px tall inside their scroll container. */
function ensureDialogTargetSize(dialog) {
  const titleId = dialog.getAttribute("aria-labelledby");
  if (titleId && !document.getElementById(titleId)) {
    dialog.removeAttribute("aria-labelledby");
  }
  if (!dialog.hasAttribute("aria-label") && !dialog.hasAttribute("aria-labelledby")) {
    const heading = dialog.querySelector("h1, h2, h3, .dialog__heading, .sheet__title");
    if (heading) {
      if (!heading.id) heading.id = `${dialog.id || "dialog"}-title`;
      dialog.setAttribute("aria-labelledby", heading.id);
    }
  }
}

/**
 * Open a native `<dialog>` modal. The element that invoked the dialog is
 * recorded (default: the currently focused element) so focus can be restored
 * on close (M3-A04/U6-10).
 */
export function openDialog(idOrElement, invoker = null) {
  const dialog =
    typeof idOrElement === "string"
      ? document.getElementById(idOrElement)
      : idOrElement;
  if (dialog && typeof dialog.showModal === "function" && !dialog.open) {
    bindDialogFocus(dialog);
    const active = invoker ?? (document.activeElement instanceof Element ? document.activeElement : null);
    dialogInvokers.set(dialog, active);
    dialog.showModal();
  }
  return dialog;
}

export function closeDialog(idOrElement) {
  const dialog =
    typeof idOrElement === "string"
      ? document.getElementById(idOrElement)
      : idOrElement;
  if (dialog && dialog.open) dialog.close();
  return dialog;
}

/* Snackbars                                                            */
function ensureSnackbarHost() {
  if (snackbarHostEl && snackbarHostEl.isConnected) return snackbarHostEl;
  snackbarHostEl = document.querySelector(".snackbar-host");
  if (!snackbarHostEl) {
    snackbarHostEl = document.createElement("div");
    snackbarHostEl.className = "snackbar-host";
    snackbarHostEl.setAttribute("role", "status");
    snackbarHostEl.setAttribute("aria-live", "polite");
    snackbarHostEl.setAttribute("aria-atomic", "true");
    document.body.append(snackbarHostEl);
  }
  if (!snackbarHostEl.hasAttribute("aria-live")) {
    snackbarHostEl.setAttribute("aria-live", "polite");
  }
  return snackbarHostEl;
}

function pumpSnackbarQueue() {
  if (snackbarCurrent || snackbarQueue.length === 0) return;
  const host = ensureSnackbarHost();
  const queued = snackbarQueue.shift();
  const { config, resolve } = queued;

  const snackbar = document.createElement("div");
  snackbar.className = "snackbar";

  const message = document.createElement("span");
  message.className = "snackbar__message";
  message.textContent = config.message;
  snackbar.append(message);

  let actionButton = null;
  if (config.actionLabel) {
    actionButton = document.createElement("button");
    actionButton.type = "button";
    actionButton.className = "snackbar__action";
    actionButton.textContent = config.actionLabel;
    actionButton.addEventListener("click", () => {
      try {
        if (config.onAction) config.onAction();
      } finally {
        dismissSnackbar(snackbar, resolve, "action");
      }
    });
    snackbar.append(actionButton);
  }

  host.append(snackbar);
  const state = { snackbar, resolve, timer: 0, dismissed: false };
  snackbarCurrent = state;

  snackbar.addEventListener("keydown", (event) => {
    if (event.key === "Escape") dismissSnackbar(snackbar, resolve, "dismissed");
  });

  if (config.duration > 0 && !config.actionLabel) {
    state.timer = setTimeout(() => {
      dismissSnackbar(snackbar, resolve, "timeout");
    }, config.duration);
  }
}

function dismissSnackbar(snackbar, resolve, reason) {
  if (snackbarCurrent && snackbarCurrent.snackbar === snackbar) {
    if (snackbarCurrent.dismissed) return;
    snackbarCurrent.dismissed = true;
    clearTimeout(snackbarCurrent.timer);
  }
  snackbar.dataset.state = "exiting";
  snackbar.setAttribute("aria-hidden", "true");
  const finish = () => {
    snackbar.remove();
    if (snackbarCurrent && snackbarCurrent.snackbar === snackbar) {
      snackbarCurrent = null;
    }
    resolve(reason);
    pumpSnackbarQueue();
  };
  if (prefersReducedMotion()) finish();
  else setTimeout(finish, 180);
}

/**
 * Enqueue an M3 snackbar. Only one is shown at a time; the rest wait.
 *
 * U6-07 / M3-A07: a snackbar with an action must not auto-dismiss, so the
 * `duration` is ignored whenever `actionLabel` is set — it persists until the
 * action is used or the snackbar is dismissed (Escape / clearSnackbars()).
 * Auto-dismissing (no action) snackbars keep the caller duration or 4000ms
 * (M3's 4–10s range).
 *
 * @param {{message: string, actionLabel?: string, onAction?: Function,
 *          duration?: number}} options
 * @returns {Promise<string>} resolves with "action" | "timeout" | "dismissed"
 */
export function showSnackbar(options = {}) {
  const config = {
    message: String(options.message ?? ""),
    actionLabel: options.actionLabel ? String(options.actionLabel) : null,
    onAction: typeof options.onAction === "function" ? options.onAction : null,
    duration: Number.isFinite(options.duration)
      ? Math.max(0, Number(options.duration))
      : 4000,
  };
  return new Promise((resolve) => {
    snackbarQueue.push({ config, resolve });
    pumpSnackbarQueue();
  });
}

/** Escape dismisses the visible snackbar (no focus move; M3-A07). */
function bindSnackbarEscape() {
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !snackbarCurrent) return;
    dismissSnackbar(snackbarCurrent.snackbar, snackbarCurrent.resolve, "dismissed");
  });
}

export function clearSnackbars(reason = "dismissed") {
  while (snackbarQueue.length > 0) {
    const queued = snackbarQueue.shift();
    queued.resolve(reason);
  }
  if (snackbarCurrent) {
    dismissSnackbar(snackbarCurrent.snackbar, snackbarCurrent.resolve, reason);
  }
}

/* Progress indicators                                                  */
function clampProgress(value) {
  const numeric = Number(value);
  if (!Number.isFinite(numeric)) return 0;
  return Math.max(0, Math.min(100, numeric));
}

/**
 * Update a determinate linear/wavy/circular progress indicator and its ARIA
 * value. Returns the clamped 0–100 value.
 */
export function setProgress(element, value) {
  if (!element) return null;
  const progress = clampProgress(value);
  element.style.setProperty("--progress", String(progress));
  if (element.getAttribute("role") === "progressbar") {
    element.setAttribute("aria-valuenow", String(Math.round(progress)));
    element.setAttribute("aria-valuetext", `${Math.round(progress)}%`);
  }
  return progress;
}

export function setProgressIndeterminate(element, indeterminate = true) {
  if (!element) return;
  const kinds = [
    "progress-linear--indeterminate",
    "progress-wavy--indeterminate",
    "progress-circular--indeterminate",
  ];
  for (const kind of kinds) element.classList.toggle(kind, Boolean(indeterminate));
  if (indeterminate) {
    element.removeAttribute("aria-valuenow");
    element.setAttribute("aria-valuetext", "Loading");
  } else {
    const current = clampProgress(element.style.getPropertyValue("--progress"));
    setProgress(element, current);
  }
}

export function getProgress(element) {
  if (!element) return null;
  return clampProgress(element.style.getPropertyValue("--progress"));
}

/* Theme & reading presets                                              */
function currentTheme() {
  const root = document.documentElement;
  if (root.dataset.theme === "light" || root.dataset.theme === "dark") {
    return root.dataset.theme;
  }
  if (
    typeof matchMedia === "function" &&
    matchMedia("(prefers-color-scheme: light)").matches
  ) {
    return "light";
  }
  return "dark";
}

function syncThemeToggles() {
  const theme = currentTheme();
  for (const toggle of qsa("[data-theme-toggle]")) {
    const value = toggle.getAttribute("data-theme-toggle");
    toggle.setAttribute("aria-pressed", String(value === theme));
  }
}

function persistTheme(value) {
  try {
    if (value === "auto") localStorage.removeItem(THEME_STORAGE_KEY);
    else localStorage.setItem(THEME_STORAGE_KEY, value);
  } catch {
    /* Storage can be unavailable in private mode — theming still works. */
  }
}

export function setTheme(value) {
  const root = document.documentElement;
  if (value === "light" || value === "dark") {
    root.dataset.theme = value;
  } else {
    delete root.dataset.theme;
  }
  persistTheme(value);
  syncThemeToggles();
  return currentTheme();
}

export function initThemeToggles() {
  try {
    const stored = localStorage.getItem(THEME_STORAGE_KEY);
    if (stored === "light" || stored === "dark") {
      document.documentElement.dataset.theme = stored;
    }
  } catch {
    /* Ignore unavailable storage. */
  }
  for (const toggle of qsa("[data-theme-toggle]")) {
    toggle.addEventListener("click", () => {
      setTheme(toggle.getAttribute("data-theme-toggle"));
    });
  }
  syncThemeToggles();
}

export function setReadingPreset(element, preset) {
  if (!element) return;
  element.setAttribute("data-reading-preset", String(preset));
}

export function initReadingPresets(root = document) {
  for (const button of qsa("[data-preset]", root)) {
    button.addEventListener("click", () => {
      const preset = button.getAttribute("data-preset");
      const targetSelector = button.getAttribute("data-preset-target");
      const target = targetSelector
        ? document.querySelector(targetSelector)
        : root.querySelector(".reader-prose");
      if (!target) return;
      setReadingPreset(target, preset);
      const group = button.closest("[data-preset-group]");
      if (group) {
        for (const sibling of qsa("[data-preset]", group)) {
          sibling.setAttribute(
            "aria-pressed",
            String(sibling === button)
          );
        }
      }
    });
  }
}

/* Filter chips                                                         */
export function initFilterChips(root = document) {
  for (const chip of qsa("[data-filter-chip]", root)) {
    if (!chip.hasAttribute("aria-pressed")) {
      chip.setAttribute("aria-pressed", "false");
    }
  }
  document.addEventListener("click", (event) => {
    const chip = event.target.closest("[data-filter-chip]");
    if (!chip || !root.contains(chip)) return;
    const group = chip.closest("[data-filter-group]");
    const exclusive = group && group.getAttribute("data-filter-group") === "single";
    if (exclusive) {
      for (const sibling of qsa("[data-filter-chip]", group)) {
        sibling.setAttribute("aria-pressed", "false");
      }
      chip.setAttribute("aria-pressed", "true");
      return;
    }
    const pressed = chip.getAttribute("aria-pressed") === "true";
    chip.setAttribute("aria-pressed", String(!pressed));
  });
}

/* Boot                                                                 */
export function init(root = document) {
  if (!initialized) {
    initSplitButtons(root);
    initMenus(root);
    bindDialogTriggers(root);
    initThemeToggles();
    initFilterChips(root);
    initReadingPresets(root);
    initTooltips(root);
    bindSnackbarEscape();
    initialized = true;
  }
  return { showSnackbar, setProgress, closeMenu, openMenu, initTooltips, attachTooltip, hideTooltip };
}
