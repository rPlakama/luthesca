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
  setProgress,
  setProgressIndeterminate,
  setTheme,
  showSnackbar,
} from "./components.js";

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

/** Secondary destinations (rail/drawer footers). */
export const SECONDARY_DESTINATIONS = [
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

function svgIcon(name, className = "md-icon") {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", className);
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  if (props.class) node.className = props.class;
  if (props.text !== undefined) node.textContent = String(props.text);
  for (const [name, value] of Object.entries(props.attrs ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    node.setAttribute(name, value === true ? "" : String(value));
  }
  for (const child of children) {
    if (child === undefined || child === null || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

function effectiveTheme() {
  const root = document.documentElement;
  if (root.dataset.theme === "light" || root.dataset.theme === "dark") return root.dataset.theme;
  return typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: light)").matches
    ? "light"
    : "dark";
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
    route: null,
    scan: {
      active: false,
      pct: null,
      discovered: 0,
      updated: 0,
      thumbnails: 0,
      errors: 0,
      elapsedMs: 0,
      skipped: 0,
      stage: null,
      processed: 0,
      total: 0,
      message: "",
      libraryId: null,
    },
    theme: effectiveTheme(),
  };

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

  function destinationsFor(includeAdmin) {
    const secondary = SECONDARY_DESTINATIONS.filter((item) => includeAdmin || !item.adminOnly);
    return [...PRIMARY_DESTINATIONS, ...secondary];
  }

  function renderNavigation() {
    const isAdmin = state.account?.role === "admin";
    const activePath = state.route?.path ?? "/";
    const isActive = (destination) =>
      destination.path === "/"
        ? activePath === "/"
        : activePath === destination.path || activePath.startsWith(`${destination.path}/`);

    // Compact bottom bar: the four §B.1.4 destinations
    // (Home, Library, Search, Account); Collections/History live in the account
    // menu on phones so labels never truncate.
    if (refs.bottomList) {
      refs.bottomList.replaceChildren();
      refs.bottomList.append(navItem(PRIMARY_DESTINATIONS[0], "bottom", isActive(PRIMARY_DESTINATIONS[0])));
      refs.bottomList.append(navItem(PRIMARY_DESTINATIONS[1], "bottom", isActive(PRIMARY_DESTINATIONS[1])));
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

    // Large drawer: full labelled destinations + footer.
    if (refs.drawerList) {
      refs.drawerList.replaceChildren();
      for (const destination of destinationsFor(isAdmin)) {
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
  /* Scan HUD                                                                */
  /* ----------------------------------------------------------------------- */
  function numberOr(value, fallback = 0) {
    const number = Number(value);
    return Number.isFinite(number) ? number : fallback;
  }

  function stageLabel(stage) {
    return ({
      discover: "discovering",
      stat: "stat gate",
      classify: "classifying",
      extract: "extracting covers",
      commit: "committing",
    })[stage] ?? String(stage ?? "scanning");
  }

  /** Human label for the scan HUD. */
  function scanMessage(scan) {
    if (scan.message) return scan.message;
    if (!scan.active) return scan.discovered > 0 ? "Last scan finished" : "Idle — no scan running.";
    const bits = [];
    if (scan.stage) bits.push(stageLabel(scan.stage));
    if (scan.discovered) bits.push(`${scan.discovered.toLocaleString()} discovered`);
    if (scan.updated) bits.push(`${scan.updated.toLocaleString()} updated`);
    return bits.length > 0 ? `Scanning — ${bits.join(" · ")}` : "Scanning…";
  }

  /** Paint the live scan HUD in the app bar, rail and drawer. */
  function renderScan() {
    const scan = state.scan;
    const show = Boolean(scan.active);
    const label = scanMessage(scan);
    for (const host of [refs.scanHost, refs.scanDrawer, refs.scanRail]) {
      if (host) host.hidden = !show;
    }
    if (refs.scanLabel) refs.scanLabel.textContent = label;
    if (refs.scanDrawerLabel) refs.scanDrawerLabel.textContent = label;
    const knownPct = scan.pct !== null && scan.pct !== undefined;
    for (const bar of [refs.scanProgress, refs.scanDrawerProgress]) {
      if (!bar) continue;
      if (knownPct) {
        setProgress(bar, scan.pct);
        bar.setAttribute("aria-valuenow", String(Math.round(scan.pct)));
      } else {
        setProgressIndeterminate(bar, true);
      }
    }
    if (refs.scanRailProgress) {
      if (knownPct) {
        refs.scanRailProgress.style.setProperty("--progress", String(Math.round(scan.pct)));
        refs.scanRailProgress.setAttribute("aria-valuenow", String(Math.round(scan.pct)));
      }
    }
  }

  /**
   * Feed one scanner event into the HUD. The server publishes one SSE family
   * (`event: scan`) whose payload is an internally tagged ScanProgress
   * (`scan_started`, `stage_progress`, `files_discovered`, `scan_completed`,
   * `scan_cancelled`, `scan_failed`, plus warnings). The older
   * `scan-start`/`scan-progress`/`scan-complete` names stay supported for the
   * local fixture and other early servers.
   */
  function updateScan(subtype, payload) {
    const kind = String(subtype ?? payload?.type ?? "scan");
    const data = payload && typeof payload === "object" ? payload : {};
    const scan = state.scan;
    const completed = kind.includes("completed") || kind.includes("complete") || kind === "scan-done";
    const failed = kind.includes("failed") || kind === "scan-error";
    const cancelled = kind.includes("cancel");
    const started = kind.includes("started") || kind === "scan-start" || kind === "scan_start";
    if (started) {
      state.scan = {
        active: true,
        pct: null,
        discovered: 0,
        updated: 0,
        thumbnails: 0,
        errors: 0,
        elapsedMs: 0,
        skipped: 0,
        stage: null,
        libraryId: data.library_id ?? data.libraryId ?? null,
        message: data.roots ? `Scanning ${data.roots} librar${data.roots === 1 ? "y" : "ies"}…` : "Scan started…",
      };
      renderScan();
      emitScan();
      return;
    }
    if (completed) {
      state.scan = {
        ...scan,
        active: false,
        pct: 100,
        discovered: numberOr(data.discovered, scan.discovered),
        updated: numberOr(data.changed, scan.updated),
        errors: scan.errors + numberOr(data.warnings, 0),
        elapsedMs: numberOr(data.duration_ms, scan.elapsedMs),
        message: "",
      };
      renderScan();
      emitScan();
      const count = state.scan.discovered > 0 ? ` — ${state.scan.discovered.toLocaleString()} works discovered` : "";
      notify(`Library scan complete${count}`, {
        actionLabel: "Open admin",
        onAction: () => handlers.onNavigate?.("/admin"),
      });
      return;
    }
    if (failed || cancelled) {
      state.scan = {
        ...scan,
        active: false,
        message: failed ? String(data.message ?? "Scan failed") : "Scan cancelled",
      };
      renderScan();
      emitScan();
      notify(failed ? `Library scan failed: ${data.message ?? "unknown error"}` : "Library scan cancelled", { error: failed });
      return;
    }
    // Progress-ish payloads (stage_progress / files_discovered / warnings …).
    const next = { ...scan, active: true };
    if (kind === "stage_progress") {
      const processed = numberOr(data.processed, 0);
      const total = numberOr(data.total, 0);
      next.stage = data.stage ?? next.stage;
      next.processed = processed;
      next.total = total;
      if (total > 0) next.pct = Math.max(0, Math.min(100, (processed / total) * 100));
      next.message = "";
    } else if (kind === "files_discovered") {
      next.discovered = numberOr(data.count, next.discovered);
      next.message = "";
    } else if (kind === "stat_skipped") {
      next.skipped = numberOr(data.count, next.skipped);
    } else if (kind === "warning") {
      next.errors = next.errors + 1;
      next.message = String(data.message ?? data.code ?? "Scan warning");
    } else if (kind === "root_empty_aborted") {
      next.errors = next.errors + 1;
      next.message = `Empty-root guard aborted ${data.root ?? "a root"} (${numberOr(data.existing_works, 0)} existing works kept)`;
    }
    if (next.message === "") {
      const bits = [];
      if (next.stage) bits.push(stageLabel(next.stage));
      if (next.processed && next.total) bits.push(`${next.processed}/${next.total}`);
      if (next.discovered) bits.push(`${next.discovered.toLocaleString()} discovered`);
      next.message = bits.length > 0 ? `Scanning — ${bits.join(" · ")}` : "Scanning…";
      next.message = next.message;
    }
    state.scan = next;
    renderScan();
    emitScan();
  }

  function emitScan() {
    try {
      window.dispatchEvent(new CustomEvent("luthesca:scan", { detail: { ...state.scan } }));
    } catch {
      /* ignore */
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
    renderAccount();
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
      else if (action === "account" && refs.accountButton) {
        openMenu(refs.accountButton, refs.accountMenu, { focus: "first" });
      }
    });
    doc.addEventListener("keydown", handleGlobalKeydown);
    doc.addEventListener("luthesca:thememodechange", renderThemeState);
    window.addEventListener("resize", updateBreakpoint);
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
    renderScan();
    return api;
  }

  const api = {
    state,
    refs,
    boot,
    setAccount,
    setRoute,
    focusMain,
    updateScan,
    renderScan,
    scanState: () => ({ ...state.scan }),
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
function initials(name) {
  const text = String(name ?? "").trim();
  if (!text) return "?";
  return text.split(/\s+/).slice(0, 2).map((part) => part[0]).join("").toUpperCase();
}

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
