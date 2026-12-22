/**
 * Luthesca — responsive M3 app shell (T4.3, §B.1.4/§B.1.5).
 *
 * Owns the persistent chrome: bottom navigation (compact) ↔ collapsed rail
 * (medium/expanded) ↔ expanded drawer (large), the app bar search affordance,
 * the account switcher rounded menu, the theme quick toggle, the live scan
 * HUD (SSE driven), and the snackbar bridge to T4.2's component library.
 *
 * The shell is deliberately dumb about data: `app.js` pushes account/route
 * state in, the shell pushes user intents out through callbacks. Every
 * element is labelled, keyboard reachable and rendered with textContent only.
 *
 * No bundler, no framework, no inline scripts.
 */

import {
  clearSnackbars,
  closeMenu,
  closeDialog,
  openDialog,
  openMenu,
  setTheme,
  showSnackbar,
} from "./components.js";
import { createScanHud } from "./scan_hud.js";
import { h as el, initials, svg as svgIcon } from "./views/ui.js";
import { resolvedAppearanceMode as effectiveTheme } from "./views/wasm-client.js";

/* ------------------------------------------------------------------------- */

export const STORAGE_ACCOUNTS = "luthesca.accounts";
export const STORAGE_THEME = "luthesca.theme";
const STORAGE_PENDING_USERNAME = "luthesca.pending_username";

/** Primary destinations; rendered into all three nav surfaces. */
export const PRIMARY_DESTINATIONS = [
  { id: "home", path: "/", label: "Home", icon: "home" },
  { id: "library", path: "/library", label: "Library", icon: "library" },
  { id: "collections", path: "/collections", label: "Collections", icon: "collections" },
  { id: "history", path: "/history", label: "History", icon: "history" },
];

export const AO3_DESTINATION = { id: "ao3", path: "/ao3", label: "AO3", icon: "archive" };

/** Secondary destinations (rail/drawer footers). */
export const SECONDARY_DESTINATIONS = [
  { id: "likes", path: "/likes", label: "Likes", icon: "heart" },
  { id: "translations", path: "/translations", label: "Translations", icon: "translate" },
  { id: "api-docs", path: "/api", label: "API", icon: "key" },
  { id: "admin", path: "/admin", label: "Admin", icon: "admin", adminOnly: true },
  { id: "settings", path: "/settings", label: "Settings", icon: "settings" },
];

function readJson(key, fallback) {
  try {
    const raw = localStorage.getItem(key);
    return raw ? JSON.parse(raw) : fallback;
  } catch {
    return fallback;
  }
}

function writeJson(key, value) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
    return true;
  } catch {
    return false;
  }
}

/** Remember an account seen in this browser for the switcher (§B.1.5). */
export function rememberAccount(account) {
  if (!account || !account.id) return;
  const list = readJson(STORAGE_ACCOUNTS, []);
  const entry = {
    id: String(account.id),
    username: account.username ?? "",
    displayName: account.displayName ?? account.username ?? "",
    role: account.role ?? "user",
    lastSeen: Date.now(),
  };
  const next = [entry, ...list.filter((item) => String(item.id) !== entry.id)].slice(0, 8);
  writeJson(STORAGE_ACCOUNTS, next);
  return next;
}

export function rememberedAccounts() {
  const list = readJson(STORAGE_ACCOUNTS, []);
  return Array.isArray(list) ? list : [];
}

export function pendingUsername() {
  try {
    return sessionStorage.getItem(STORAGE_PENDING_USERNAME) ?? localStorage.getItem(STORAGE_PENDING_USERNAME) ?? "";
  } catch {
    return "";
  }
}

export function setPendingUsername(username) {
  const value = String(username ?? "");
  try {
    if (value) localStorage.setItem(STORAGE_PENDING_USERNAME, value);
    else localStorage.removeItem(STORAGE_PENDING_USERNAME);
  } catch {
    /* storage may be unavailable */
  }
}

/**
 * @param {{onSignOut: Function, onSwitchAccount: Function, onOpenSearch: Function,
 *   onThemeChange?: Function, onNavigate?: Function, getState?: Function}} handlers
 */
export function createShell(handlers = {}) {
  const doc = document;
  const refs = {
    appShell: doc.getElementById("app-shell"),
    bottomNav: doc.getElementById("nav-bottom"),
    bottomList: doc.getElementById("nav-bottom-list"),
    rail: doc.getElementById("nav-rail"),
    railList: doc.getElementById("nav-rail-list"),
    railFooter: doc.getElementById("nav-rail-footer"),
    drawer: doc.getElementById("nav-drawer"),
    drawerList: doc.getElementById("nav-drawer-list"),
    drawerFooter: doc.getElementById("nav-drawer-footer"),
    searchTrigger: doc.getElementById("search-trigger"),
    themeToggle: doc.getElementById("theme-toggle"),
    accountButton: doc.getElementById("account-button"),
    accountAvatar: doc.getElementById("account-avatar"),
    accountName: doc.getElementById("account-name"),
    accountMenu: doc.getElementById("menu-account"),
    accountMenuLabel: doc.getElementById("menu-account-label"),
    accountSwitchDialog: doc.getElementById("account-switch-dialog"),
    accountSwitchList: doc.getElementById("account-switch-list"),
    accountSwitchOther: doc.getElementById("account-switch-other"),
    scanHost: doc.getElementById("scan-status"),
    scanLabel: doc.getElementById("scan-status-label"),
    scanProgress: doc.getElementById("scan-progress"),
    scanDrawer: doc.getElementById("scan-status-drawer"),
    scanDrawerLabel: doc.getElementById("scan-status-label-drawer"),
    scanDrawerProgress: doc.getElementById("scan-progress-drawer"),
    scanRail: doc.getElementById("scan-status-rail"),
    scanRailProgress: doc.getElementById("scan-progress-rail"),
    snackbarHost: doc.getElementById("snackbar-host"),
  };

  const state = {
    account: null,
    libraries: [],
    features: { ao3Enabled: false, ao3WritesEnabled: false, ao3TranslationEnabled: false },
    route: null,
    theme: effectiveTheme(),
  };

  const scanHud = createScanHud({
    refs,
    notify,
    onNavigate: (target) => handlers.onNavigate?.(target),
  });

  /* ----------------------------------------------------------------------- */
  /* Navigation                                                              */
  /* ----------------------------------------------------------------------- */
  function navItem(destination, variant, isActive) {
    const current = isActive ? "page" : null;
    if (variant === "bottom") {
      const link = el("a", {
        class: "bottom-nav__item",
        attrs: { href: destination.path, "data-nav-id": destination.id, "aria-current": current },
      });
      link.append(
        el("span", { class: "bottom-nav__pill" }, svgIcon(destination.icon)),
        el("span", { class: "bottom-nav__label", text: destination.label }),
      );
      return link;
    }
    if (variant === "rail") {
      const link = el("a", {
        class: "nav-rail__item",
        attrs: {
          href: destination.path,
          "data-nav-id": destination.id,
          "aria-current": current,
          "aria-label": destination.label,
          title: destination.label,
        },
      });
      link.append(
        el("span", { class: "nav-rail__icon" }, svgIcon(destination.icon)),
        el("span", { class: "nav-rail__label", text: destination.label }),
      );
      return link;
    }
    const link = el("a", {
      class: "nav-drawer__item",
      attrs: { href: destination.path, "data-nav-id": destination.id, "aria-current": current },
    });
    link.append(svgIcon(destination.icon), el("span", { text: destination.label }));
    return link;
  }

  function actionItem({ action, label, icon }, variant) {
    if (variant === "bottom") {
      const button = el("button", {
        class: "bottom-nav__item",
        attrs: { type: "button", "data-nav-action": action, "aria-label": label },
      });
      button.append(
        el("span", { class: "bottom-nav__pill" }, svgIcon(icon)),
        el("span", { class: "bottom-nav__label", text: label }),
      );
      return button;
    }
    const button = el("button", {
      class: "nav-rail__item",
      attrs: { type: "button", "data-nav-action": action, "aria-label": label, title: label },
    });
    button.append(
      el("span", { class: "nav-rail__icon" }, svgIcon(icon)),
      el("span", { class: "nav-rail__label", text: label }),
    );
    return button;
  }

  function primaryDestinations() {
    return state.features?.ao3Enabled
      ? [...PRIMARY_DESTINATIONS, AO3_DESTINATION]
      : PRIMARY_DESTINATIONS;
  }

  function destinationsFor(includeAdmin) {
    const secondary = SECONDARY_DESTINATIONS.filter((item) => includeAdmin || !item.adminOnly);
    return [...primaryDestinations(), ...secondary];
  }

  /* ---- Per-library navigation (drawer "Libraries" group) ---------------- */
  /** Media-type glyph for a library row (icon-only cue; the label names it). */
  function libraryIcon(mediaType) {
    switch (String(mediaType ?? "")) {
      case "manga": return "library";
      case "novel": return "book";
      case "book": return "toc";
      default: return "library";
    }
  }

  /** The router may expose a repeated `?library=` as an array; keep the first. */
  function libraryQueryId(route) {
    const raw = route?.query?.library;
    const value = Array.isArray(raw) ? raw[0] : raw;
    return typeof value === "string" ? value.trim() : "";
  }

  /** The router may expose a repeated `?view=` as an array; keep the first. */
  function libraryQueryFlag(route, key) {
    const raw = route?.query?.[key];
    const value = Array.isArray(raw) ? raw[0] : raw;
    return typeof value === "string" ? value.trim() : "";
  }

  /**
   * URL for a drawer library row. An explicit works-catalog view
   * (`/library?view=works`) is preserved when switching libraries — mirroring
   * `libraryPath()` in `views/library.js` for the in-view selector chips — so
   * the drawer and the selector agree on the current catalog mode. Plain
   * `/library` keeps its Series-default URL.
   */
  function libraryDrawerHref(id) {
    const params = new URLSearchParams();
    if (id) params.set("library", String(id));
    const onLibraryRoute = (state.route?.path ?? "") === "/library";
    if (onLibraryRoute && libraryQueryFlag(state.route, "view") === "works") {
      params.set("view", "works");
    }
    const search = params.toString();
    return search ? `/library?${search}` : "/library";
  }

  /** One drawer row: "All works" (`id === ""`) or a configured library. */
  function libraryDrawerItem({ id, label, mediaType, active }) {
    const link = el("a", {
      class: "nav-drawer__item nav-drawer__item--library",
      attrs: {
        href: libraryDrawerHref(id),
        "data-library-link": id || "all",
        "aria-current": active ? "page" : null,
        "aria-label": id ? `${label} library` : "All works across every library",
        title: label,
      },
    });
    link.append(svgIcon(id ? libraryIcon(mediaType) : "library"), el("span", { class: "nav-drawer__item-label", text: label }));
    return link;
  }

  /**
   * Drawer "Libraries" group rendered between the primary destinations and the
   * secondary admin/settings rows. Returns null for accounts with no libraries
   * so the section never renders an empty heading. An unknown `?library=`
   * degrades to the "All works" selection (the view applies the same fallback).
   */
  function renderLibrariesGroup() {
    const libraries = Array.isArray(state.libraries) ? state.libraries : [];
    if (libraries.length === 0) return null;
    const onLibraryRoute = (state.route?.path ?? "") === "/library";
    const requested = onLibraryRoute ? libraryQueryId(state.route) : "";
    const activeId = libraries.some((library) => String(library?.id ?? "") === requested) ? requested : "";
    const group = el("div", {
      class: "nav-drawer__group",
      attrs: { role: "group", "aria-labelledby": "nav-drawer-libraries-label", "data-nav-group": "libraries" },
    });
    group.append(el("p", {
      class: "nav-drawer__group-label",
      attrs: { id: "nav-drawer-libraries-label" },
      text: "Libraries",
    }));
    group.append(libraryDrawerItem({ id: "", label: "All works", mediaType: "", active: onLibraryRoute && activeId === "" }));
    for (const library of libraries) {
      const id = String(library?.id ?? "");
      if (!id) continue;
      group.append(libraryDrawerItem({
        id,
        label: String(library.name || id),
        mediaType: library.mediaType ?? library.media_type,
        active: onLibraryRoute && activeId === id,
      }));
    }
    return group;
  }

  function renderNavigation() {
    const isAdmin = state.account?.role === "admin";
    const activePath = state.route?.path ?? "/";
    const isActive = (destination) =>
      destination.path === "/"
        ? activePath === "/"
        : activePath === destination.path || activePath.startsWith(`${destination.path}/`);

    // Compact bottom bar: Home, Library, optional AO3, Search, Account.
    if (refs.bottomList) {
      refs.bottomList.replaceChildren();
      refs.bottomList.append(navItem(PRIMARY_DESTINATIONS[0], "bottom", isActive(PRIMARY_DESTINATIONS[0])));
      refs.bottomList.append(navItem(PRIMARY_DESTINATIONS[1], "bottom", isActive(PRIMARY_DESTINATIONS[1])));
      if (state.features?.ao3Enabled) {
        refs.bottomList.append(navItem(AO3_DESTINATION, "bottom", isActive(AO3_DESTINATION)));
      }
      refs.bottomList.append(
        actionItem({ action: "search", label: "Search", icon: "search" }, "bottom"),
        actionItem({ action: "account", label: "Account", icon: "account" }, "bottom"),
      );
    }

    // Medium/expanded rail: primary + settings (+ admin), account via app bar.
    if (refs.railList) {
      refs.railList.replaceChildren();
      for (const destination of destinationsFor(isAdmin)) {
        refs.railList.append(navItem(destination, "rail", isActive(destination)));
      }
    }

    // Large drawer: primary destinations, the per-library "Libraries" group,
    // then the secondary admin/settings rows (footer keeps account + scan HUD).
    if (refs.drawerList) {
      refs.drawerList.replaceChildren();
      for (const destination of primaryDestinations()) {
        refs.drawerList.append(navItem(destination, "drawer", isActive(destination)));
      }
      const librariesGroup = renderLibrariesGroup();
      if (librariesGroup) refs.drawerList.append(librariesGroup);
      for (const destination of SECONDARY_DESTINATIONS.filter((item) => isAdmin || !item.adminOnly)) {
        refs.drawerList.append(navItem(destination, "drawer", isActive(destination)));
      }
    }
    if (refs.drawerFooter) {
      const current = refs.drawerFooter.querySelector(".nav-drawer__meta") ?? el("div", { class: "nav-drawer__meta muted" });
      current.replaceChildren();
      if (state.account) {
        current.append(
          el("span", { class: "truncate", text: state.account.displayName || state.account.username }),
          el("span", { class: "badge", text: state.account.role === "admin" ? "Admin" : "Reader" }),
        );
      }
      if (!current.isConnected && refs.drawerFooter) refs.drawerFooter.append(current);
    }
  }

  /* ----------------------------------------------------------------------- */
  /* Account menu / switcher                                                 */
  /* ----------------------------------------------------------------------- */
  function renderAccount() {
    const account = state.account;
    if (refs.accountButton) {
      refs.accountButton.hidden = !account;
      refs.accountButton.setAttribute("aria-label", account ? `Account menu — ${account.displayName || account.username}` : "Account menu");
    }
    if (refs.accountAvatar) {
      refs.accountAvatar.textContent = initials(account?.displayName || account?.username || "?");
    }
    if (refs.accountName) refs.accountName.textContent = account?.displayName || account?.username || "Account";
    if (refs.accountMenuLabel) {
      refs.accountMenuLabel.textContent = account
        ? `${account.displayName || account.username} · ${account.role === "admin" ? "Admin" : "Reader"}`
        : "Not signed in";
    }
    const adminItem = refs.accountMenu?.querySelector('[data-value="account:admin"]');
    if (adminItem) adminItem.hidden = account?.role !== "admin";
    renderNavigation();
    renderThemeState();
  }

  function renderThemeState() {
    const theme = effectiveTheme();
    state.theme = theme;
    if (refs.themeToggle) {
      const label = theme === "dark" ? "Switch to light theme" : "Switch to dark theme";
      refs.themeToggle.setAttribute("aria-label", label);
      refs.themeToggle.setAttribute("title", label);
      for (const icon of refs.themeToggle.querySelectorAll("[data-theme-icon]")) {
        icon.hidden = icon.dataset.themeIcon === theme;
      }
    }
    for (const check of refs.accountMenu?.querySelectorAll("[data-menu-check]") ?? []) {
      check.hidden = check.dataset.menuCheck !== theme;
    }
  }

  function applyTheme(theme, options = {}) {
    const resolved = theme === "light" || theme === "dark" ? theme : null;
    const applied = resolved ? setTheme(resolved) : setTheme("auto");
    renderThemeState();
    if (options.notify !== false && handlers.onThemeChange) handlers.onThemeChange(applied);
    return applied;
  }

  function toggleTheme() {
    return applyTheme(effectiveTheme() === "dark" ? "light" : "dark");
  }

  function openAccountSwitcher() {
    const list = refs.accountSwitchList;
    if (!list || !refs.accountSwitchDialog) return;
    list.replaceChildren();
    const accounts = rememberedAccounts();
    if (accounts.length === 0) {
      list.append(el("p", { class: "muted", text: "No other accounts have signed in on this browser yet." }));
    }
    for (const entry of accounts) {
      const isCurrent = state.account && String(state.account.id) === String(entry.id);
      const item = el("button", {
        class: "account-switch-item",
        attrs: { type: "button", "aria-current": isCurrent ? "true" : null, "data-account": entry.username },
      });
      item.append(
        el("span", { class: "avatar", text: initials(entry.displayName || entry.username) }),
        (() => {
          const text = el("span", { class: "account-switch-item__text" });
          text.append(
            el("span", { class: "account-switch-item__name", text: entry.displayName || entry.username }),
            el("span", { class: "account-switch-item__meta", text: `@${entry.username}${isCurrent ? " · current" : ""}` }),
          );
          return text;
        })(),
      );
      item.addEventListener("click", () => {
        closeDialog(refs.accountSwitchDialog);
        handlers.onSwitchAccount?.(entry.username);
      });
      list.append(item);
    }
    openDialog(refs.accountSwitchDialog);
  }

  function handleAccountMenuSelect(value) {
    switch (value) {
      case "theme:light":
      case "theme:dark":
      case "theme:auto":
        applyTheme(value.slice("theme:".length));
        break;
      case "account:collections":
        handlers.onNavigate?.("/collections");
        break;
      case "account:history":
        handlers.onNavigate?.("/history");
        break;
      case "account:likes":
        handlers.onNavigate?.("/likes");
        break;
      case "account:translations":
        handlers.onNavigate?.("/translations");
        break;
      case "account:api":
        handlers.onNavigate?.("/api");
        break;
      case "account:settings":
        handlers.onNavigate?.("/settings");
        break;
      case "account:admin":
        handlers.onNavigate?.("/admin");
        break;
      case "account:switch":
        openAccountSwitcher();
        break;
      case "account:signout":
        handlers.onSignOut?.();
        break;
      default:
        break;
    }
  }

  /* ----------------------------------------------------------------------- */
  /* Snackbars                                                               */
  /* ----------------------------------------------------------------------- */
  function notify(message, options = {}) {
    return showSnackbar({
      message: String(message ?? ""),
      actionLabel: options.actionLabel ?? null,
      onAction: options.onAction ?? null,
      duration: options.duration ?? (options.error ? 6000 : 4000),
    });
  }

  function reportError(error, fallback = "Something went wrong") {
    const message = apiErrorMessage(error, fallback);
    return notify(message, { error: true });
  }

  /* ----------------------------------------------------------------------- */
  /* Wiring                                                                  */
  /* ----------------------------------------------------------------------- */
  function setAccount(account, libraries = []) {
    state.account = account ?? null;
    state.libraries = Array.isArray(libraries) ? libraries : [];
    // Signing out ends the SSE stream; do not leave a ticking "Scanning…" HUD
    // behind on the sign-in screen.
    if (!state.account) scanHud.reset();
    renderAccount();
  }

  function setFeatures(features) {
    state.features = {
      ao3Enabled: Boolean(features?.ao3Enabled ?? features?.ao3_enabled),
      ao3WritesEnabled: Boolean(features?.ao3WritesEnabled ?? features?.ao3_writes_enabled),
      ao3TranslationEnabled: Boolean(features?.ao3TranslationEnabled ?? features?.ao3_translation_enabled),
    };
    renderNavigation();
  }

  function setRoute(context) {
    state.route = context ?? null;
    renderNavigation();
    if (refs.appShell && context) {
      refs.appShell.dataset.route = context.name ?? "unknown";
    }
  }

  function focusMain() {
    const main = doc.getElementById("main-content");
    if (main && typeof main.focus === "function") main.focus({ preventScroll: true });
  }

  function updateBreakpoint() {
    // `window.innerWidth` matches the width the CSS min-width media queries
    // evaluate against; `documentElement.clientWidth` excludes a classic
    // scrollbar and can disagree with the painted layout class (U5-14).
    const width = window.innerWidth;
    const windowSize = width < 600 ? "compact" : width < 840 ? "medium" : width < 1200 ? "expanded" : "large";
    doc.documentElement.dataset.windowSize = windowSize;
    if (refs.appShell) refs.appShell.dataset.windowSize = windowSize;
    state.windowSize = windowSize;
    return windowSize;
  }

  /**
   * W1-W2: resize events fire per frame while dragging; coalesce them into one
   * breakpoint recompute per animation frame (timeout fallback for embeds
   * without rAF) so the shell never writes layout attributes in a storm.
   */
  let resizeFrame = 0;
  let resizeTimer = 0;
  function scheduleBreakpoint() {
    if (typeof requestAnimationFrame === "function") {
      if (resizeFrame) return;
      resizeFrame = requestAnimationFrame(() => {
        resizeFrame = 0;
        updateBreakpoint();
      });
      return;
    }
    if (resizeTimer) return;
    resizeTimer = setTimeout(() => {
      resizeTimer = 0;
      updateBreakpoint();
    }, 16);
  }

  function handleGlobalKeydown(event) {
    const target = event.target;
    const typing = target instanceof Element && (
      target.matches("input, textarea, select, [contenteditable='true'], [contenteditable='']")
      || target.closest("[contenteditable='true'], [contenteditable='']")
    );
    if (typing) return;
    if (event.key === "/" && !event.metaKey && !event.ctrlKey && !event.altKey) {
      const dialog = doc.getElementById("search-dialog");
      if (dialog && dialog.open) return; // let the overlay handle its own keys
      event.preventDefault();
      handlers.onOpenSearch?.();
    } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
      event.preventDefault();
      handlers.onOpenSearch?.();
    }
  }

  function bindEvents() {
    refs.searchTrigger?.addEventListener("click", () => handlers.onOpenSearch?.());
    refs.themeToggle?.addEventListener("click", () => toggleTheme());
    refs.accountMenu?.addEventListener("menuitemselect", (event) => {
      handleAccountMenuSelect(event.detail?.value);
    });
    refs.accountSwitchOther?.addEventListener("click", () => {
      closeDialog(refs.accountSwitchDialog);
      handlers.onSwitchAccount?.("");
    });
    // U6-10: the account-switch dialog is opened from a popover menu item, so
    // the native dialog restore target is hidden; return focus to the account
    // pill on every close (Esc, Cancel, or item selection).
    refs.accountSwitchDialog?.addEventListener("close", () => {
      if (refs.accountButton && !refs.accountButton.hidden) {
        refs.accountButton.focus({ preventScroll: true });
      }
    });
    refs.bottomNav?.addEventListener("click", (event) => {
      const action = event.target instanceof Element
        ? event.target.closest("[data-nav-action]")?.dataset.navAction
        : null;
      if (!action) return;
      event.preventDefault();
      if (action === "search") handlers.onOpenSearch?.();
      else if (action === "account" && state.account && refs.accountButton && !refs.accountButton.hidden) {
        openMenu(refs.accountButton, refs.accountMenu, { focus: "first" });
      }
    });
    doc.addEventListener("keydown", handleGlobalKeydown);
    window.addEventListener("luthesca:thememodechange", renderThemeState);
    window.addEventListener("resize", scheduleBreakpoint);
    const observer = typeof matchMedia === "function"
      ? matchMedia("(prefers-color-scheme: light)")
      : null;
    if (observer) {
      const onChange = () => renderThemeState();
      if (typeof observer.addEventListener === "function") observer.addEventListener("change", onChange);
    }
  }

  function boot() {
    updateBreakpoint();
    bindEvents();
    renderNavigation();
    renderAccount();
    renderThemeState();
    scanHud.render();
    return api;
  }

  const api = {
    state,
    refs,
    boot,
    setAccount,
    setFeatures,
    setRoute,
    focusMain,
    updateScan: scanHud.updateScan,
    renderScan: scanHud.render,
    scanState: scanHud.scanState,
    notify,
    reportError,
    applyTheme,
    toggleTheme,
    renderThemeState,
    renderNavigation,
    rememberAccount,
    rememberedAccounts,
    pendingUsername,
    setPendingUsername,
    openAccountSwitcher,
    updateBreakpoint,
    currentTheme: effectiveTheme,
    closeMenus: () => closeMenu(null, { restoreFocus: false }),
    closeDialogs: () => {
      for (const dialog of doc.querySelectorAll("dialog[open]")) {
        if (dialog.id === "search-dialog") continue;
        closeDialog(dialog);
      }
    },
    clearSnackbars,
  };
  return api;
}

/* ------------------------------------------------------------------------- */
/* Helpers                                                                   */
/* ------------------------------------------------------------------------- */
/** Human-readable message for an api.js error (401/403/404/410/429 aware). */
export function apiErrorMessage(error, fallback = "Something went wrong") {
  if (!error) return fallback;
  if (error.status === 0) return "Network unavailable — check your connection.";
  if (error.status === 401) return "Your session expired — signing in again is required.";
  if (error.status === 403) return "You do not have access to that.";
  if (error.status === 404) return "That item could not be found.";
  if (error.status === 410) return "That action is no longer available (setup is locked).";
  if (error.status === 429) {
    const seconds = error.retryAfterMs ? Math.ceil(error.retryAfterMs / 1000) : null;
    return seconds ? `Too many attempts — retry in ${seconds}s.` : "Too many attempts — please wait.";
  }
  if (error.status >= 500) return "The server reported an internal error.";
  return error.message || fallback;
}

export const StorageKeys = {
  accounts: STORAGE_ACCOUNTS,
  theme: STORAGE_THEME,
  pendingUsername: STORAGE_PENDING_USERNAME,
};
