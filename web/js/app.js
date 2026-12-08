/**
 * Luthesca — web shell bootstrap & view lifecycle (T4.3).
 *
 * Responsibilities:
 *   1. boot the T4.2 component layer, chrome (`shell.js`) and history router;
 *   2. resolve the session (`GET /api/v1/auth/me`) and detect `/setup`;
 *   3. guard routes (§B.1.5): /setup when needs-setup, /login when anonymous,
 *      admin RBAC redirects, 404 fallback;
 *   4. mount views with abortable lifecycles (`ctx.signal`, `ctx.onDispose`);
 *   5. wire SSE (`/api/v1/events`) into the shell scan HUD;
 *   6. own the T5.1 `TextCache` instance and gate offline progress replay to
 *      the currently signed-in account (multi-account isolation, F3);
 *   7. expose a small debug surface (`window.__luthesca`) for the headless
 *      E2E harness.
 *
 * No bundler, no framework, no inline scripts.
 */

import * as components from "./components.js";
import api from "./api.js";
import { createRouter } from "./router.js";
import { createShell } from "./shell.js";
import { TextCache } from "./text_cache.js";
import { ROUTES } from "./routes/index.js";
import {
  THEME_MODE_EVENT,
  clearThemeOverrides,
  hasActivePalette,
  prefersReducedMotion,
  setThemePreferences,
} from "./views/wasm-client.js";

const APP_VERSION = "0.1.0";
/** F1: assert the TextCache prefetch default stays at 2 chapters ahead. */
const TEXT_CACHE_AUTO_PREFETCH = 2;
const THEME_PREFS_DEBOUNCE_MS = 300;

const state = {
  ready: false,
  account: null,
  libraries: [],
  setupRequired: false,
  // REG-FE: server-advertised config gate for self-service registration
  // (`GET /api/v1/setup` → registration_enabled). Only trusted once setup is
  // complete; refreshed on boot, sign-out, account switch and 401 expiry.
  registrationEnabled: false,
  offline: false,
  sseStatus: "disconnected",
  route: null,
  debug: {},
  readyPromise: null,
  resolveReady: null,
};

let shell = null;
let router = null;
let searchController = null;
let textCache = null;
let sseHandle = null;
let currentView = { abort: null, cleanups: [] };
let renderSequence = 0;
let activeFlushAccount = null;
let themePrefsTimer = 0;
const disposers = [];

state.readyPromise = new Promise((resolve) => { state.resolveReady = resolve; });

/* ------------------------------------------------------------------------- */
/* Small utilities                                                           */
/* ------------------------------------------------------------------------- */
function qs(id) {
  return document.getElementById(id);
}

function debugPatch(namespace, value) {
  state.debug[namespace] = value;
  return value;
}

function updateDebugSurface() {
  window.__luthesca = {
    version: APP_VERSION,
    api,
    state,
    get account() { return state.account; },
    get libraries() { return state.libraries; },
    get cache() { return textCache; },
    get router() { return router; },
    get shell() { return shell; },
    config: { textCacheAutoPrefetch: TEXT_CACHE_AUTO_PREFETCH },
    debug: state.debug,
    ready: state.readyPromise,
    navigate: (path, options) => router?.navigate(path, options),
    openSearch,
    flushProgressQueue,
    rerender: () => rerender(),
  };
}

function hideBootSplash() {
  const splash = qs("boot-splash");
  if (!splash) return;
  splash.classList.add("is-hidden");
  setTimeout(() => splash.remove(), 300);
}

function showFatalError(error) {
  console.error("[luthesca] fatal boot error", error);
  hideBootSplash();
  const panel = qs("fatal-error");
  const detail = qs("fatal-error-detail");
  if (detail) detail.textContent = error?.message ? String(error.message) : String(error);
  if (panel) panel.hidden = false;
}

/* ------------------------------------------------------------------------- */
/* Session / auth state                                                      */
/* ------------------------------------------------------------------------- */
async function adoptSession(result) {
  state.account = result.account ?? null;
  state.libraries = Array.isArray(result.libraries) ? result.libraries : [];
  if (state.account && state.libraries.length === 0) {
    try {
      state.libraries = await api.libraries.list();
    } catch {
      state.libraries = [];
    }
  }
  state.setupRequired = false;
  state.registrationEnabled = false;
  state.offline = false;
  if (result.csrfToken) api.setCsrfToken(result.csrfToken);
  document.documentElement.dataset.auth = state.account ? "authenticated" : "anonymous";
  shell.setAccount(state.account, state.libraries);
  if (state.account) {
    shell.rememberAccount(state.account);
    await setupTextCache(state.account);
    connectSse();
    // U2-3: the Settings palette knobs live in prefs.m3; the palette bridge
    // needs them before any cover palette is applied (they used to be inert).
    setThemePreferences(state.account.prefs?.m3 ?? null);
    applyAccountTheme();
  }
}

function applyAccountTheme() {
  const prefs = state.account?.prefs ?? {};
  const theme = prefs.theme;
  if (theme === "light" || theme === "dark" || theme === "auto") {
    shell.applyTheme(theme, { notify: false });
  }
}

/**
 * Refresh the anonymous server-config surface: `/setup` reports both whether
 * the one-time admin bootstrap is still pending and whether self-service
 * registration is currently enabled (REG-FE). Network failures keep the last
 * known values so an offline sign-in screen still renders.
 */
async function refreshSetupStatus() {
  try {
    const setup = await api.auth.setupStatus();
    state.setupRequired = Boolean(setup.needsSetup);
    state.registrationEnabled = Boolean(setup.registrationEnabled) && !state.setupRequired;
  } catch (error) {
    if (error?.status === 404 || error?.status === 410) {
      state.setupRequired = false;
      state.registrationEnabled = false;
    } else if (error?.status !== 0) {
      throw error;
    }
  }
  return {
    needsSetup: state.setupRequired,
    registrationEnabled: state.registrationEnabled,
  };
}

async function restoreSession() {
  try {
    const result = await api.auth.me();
    await adoptSession(result);
    return true;
  } catch (error) {
    if (error?.status === 401) {
      api.setCsrfToken(null);
      try {
        await refreshSetupStatus();
      } catch {
        state.setupRequired = false;
        state.registrationEnabled = false;
      }
      document.documentElement.dataset.auth = "anonymous";
      return false;
    }
    if (error?.status === 0) {
      state.offline = true;
      document.documentElement.dataset.auth = "anonymous";
      shell.notify("The Luthesca server is unreachable — retrying when the network returns.", { error: true, duration: 7000 });
      return false;
    }
    if (error?.status === 403) {
      state.setupRequired = false;
      document.documentElement.dataset.auth = "anonymous";
      return false;
    }
    throw error;
  }
}

async function signOut({ notify = true } = {}) {
  disconnectSse();
  await teardownTextCache();
  try {
    await api.auth.logout();
  } catch {
    /* logging out is best-effort; local session was already dropped */
  }
  api.setCsrfToken(null);
  state.account = null;
  state.libraries = [];
  state.setupRequired = false;
  state.registrationEnabled = false;
  setThemePreferences(null);
  document.documentElement.dataset.auth = "anonymous";
  shell.setAccount(null, []);
  // REG-FE: refresh the config gate so the login card reflects the server's
  // current registration setting after the session ends.
  try {
    await refreshSetupStatus();
  } catch {
    /* best effort — the sign-in screen still renders */
  }
  if (notify) shell.notify("Signed out");
  await router.navigate("/login", { replace: true });
}

async function switchAccount(username) {
  const target = String(username ?? "").trim();
  shell.notify(target ? `Switching to @${target}…` : "Sign in with another account");
  disconnectSse();
  await teardownTextCache();
  try {
    await api.auth.logout();
  } catch {
    /* ignore */
  }
  api.setCsrfToken(null);
  state.account = null;
  state.libraries = [];
  state.setupRequired = false;
  state.registrationEnabled = false;
  setThemePreferences(null);
  document.documentElement.dataset.auth = "anonymous";
  shell.setAccount(null, []);
  shell.setPendingUsername(target);
  try {
    await refreshSetupStatus();
  } catch {
    /* best effort — the sign-in screen still renders */
  }
  const query = target ? `?username=${encodeURIComponent(target)}` : "";
  await router.navigate(`/login${query}`, { replace: true });
}

/* ------------------------------------------------------------------------- */
/* Text cache + account-gated offline progress replay (T5.1, F3)            */
/* ------------------------------------------------------------------------- */
/**
 * The Axum handler returns `{"chapter":{"html":"…","blocks":[…]}}`; the T5.1
 * cache parser expects the body at the top level. Rewrite that envelope (and
 * preserve ETag/status) before TextCache sees it. PENDING-INTEGRATION: T5.1
 * could accept the envelope directly in a follow-up.
 */
async function chapterFetcher(url, init) {
  const response = await fetch(url, init);
  if (!response.ok || response.status === 304) return response;
  const contentType = response.headers?.get?.("content-type") ?? "";
  if (!/json/i.test(contentType) || !/\/chapters\//.test(String(url))) return response;
  try {
    const payload = await response.clone().json();
    const chapter = payload?.chapter;
    const html = chapter?.html ?? payload?.html ?? payload?.body;
    if (typeof html !== "string") return response;
    const headers = new Headers(response.headers);
    headers.set("content-type", "application/json; charset=utf-8");
    return new Response(JSON.stringify({
      html,
      title: chapter?.title ?? null,
      chapter_idx: chapter?.chapter_idx ?? null,
      blocks: chapter?.blocks ?? null,
      word_count: chapter?.word_count ?? null,
    }), { status: response.status, statusText: response.statusText, headers });
  } catch {
    return response;
  }
}

async function setupTextCache(account) {
  await teardownTextCache();
  try {
    textCache = new TextCache({
      autoReplay: false, // gated replay below — rows carry account_id (F3)
      autoPrefetch: TEXT_CACHE_AUTO_PREFETCH,
      fetch: chapterFetcher,
      sendProgress: (workId, payload) => {
        if (!activeFlushAccount || state.account?.id !== activeFlushAccount) {
          throw new Error("progress replay account changed");
        }
        return api.progress.put(workId, payload);
      },
    });
  } catch (error) {
    console.info("[text-cache] unavailable:", error?.message ?? error);
    textCache = null;
  }
  if (account) debugPatch("textCache", { accountId: account.id, autoPrefetch: TEXT_CACHE_AUTO_PREFETCH, enabled: Boolean(textCache) });
}

async function teardownTextCache() {
  if (!textCache) return;
  try {
    if (typeof textCache.stopProgressReplay === "function") textCache.stopProgressReplay();
    if (typeof textCache.close === "function") await textCache.close();
  } catch {
    /* ignore close failures */
  }
  textCache = null;
}

/**
 * Flush the offline progress queue **only** when every queued row belongs to
 * the active account. TextCache.flushProgressQueue() replays under the current
 * session without an account filter, so strict multi-account isolation
 * (§B.1.5) requires this gate (reviewer F3).
 */
async function flushProgressQueue() {
  if (!textCache || !state.account) return { flushed: 0, blocked: true, reason: "no-active-account" };
  const accountId = state.account.id;
  try {
    const total = await textCache.pendingProgressCount();
    if (total === 0) return { flushed: 0, remaining: 0 };
    const mine = await textCache.pendingProgressCount(accountId);
    if (mine !== total) {
      return { flushed: 0, blocked: true, reason: "other-account-rows", total, mine };
    }
    activeFlushAccount = accountId;
    try {
      return await textCache.flushProgressQueue();
    } finally {
      activeFlushAccount = null;
    }
  } catch (error) {
    activeFlushAccount = null;
    return { flushed: 0, error: String(error?.message ?? error) };
  }
}

function onOnline() {
  state.offline = false;
  shell.notify("Back online");
  void flushProgressQueue();
}

function onOffline() {
  state.offline = true;
  shell.notify("Offline — cached chapters stay available.", { duration: 5000 });
}

/* ------------------------------------------------------------------------- */
/* SSE                                                                       */
/* ------------------------------------------------------------------------- */
function connectSse() {
  disconnectSse();
  sseHandle = api.connectEvents({
    onEvent: handleSseEvent,
    onStatus: (status) => {
      state.sseStatus = status;
      debugPatch("sseStatus", status);
    },
  });
}

function disconnectSse() {
  if (sseHandle) {
    sseHandle.close();
    sseHandle = null;
  }
  state.sseStatus = "disconnected";
}

function handleSseEvent({ type, payload }) {
  debugPatch("lastSseEvent", { type, payload, at: Date.now() });
  if (!type) return;
  // Scan progress is one SSE family with internally tagged payloads:
  // scan_started / stage_progress / files_discovered / scan_completed / …
  if (type === "scan" || type.startsWith("scan")) {
    shell.updateScan(payload?.type ?? type, payload);
    return;
  }
  switch (type) {
    case "hello":
      state.sseStatus = "open";
      debugPatch("sseHello", payload ?? true);
      break;
    case "checkpoint":
      shell.notify(`WAL checkpoint completed${payload?.database ? ` (${payload.database})` : ""}`, { duration: 2500 });
      break;
    case "shutdown":
      shell.notify("The server is shutting down…", { duration: 8000, error: true });
      disconnectSse();
      break;
    case "ready":
      debugPatch("sseReady", payload ?? true);
      break;
    default:
      break;
  }
}

/* ------------------------------------------------------------------------- */
/* Router guards + view lifecycle                                            */
/* ------------------------------------------------------------------------- */
const AUTH_ROUTES = new Set(["/login", "/setup"]);

async function authGuard(context) {
  const path = context.path;
  if (state.setupRequired) {
    if (path !== "/setup") return "/setup";
    return null;
  }
  if (!state.account) {
    if (path === "/setup") return "/login";
    if (path === "/login") return null;
    const next = `${path}${context.search ?? ""}`;
    return `/login?next=${encodeURIComponent(next)}`;
  }
  if (AUTH_ROUTES.has(path)) return "/";
  if (path === "/admin" && state.account.role !== "admin") {
    shell.notify("Administrator access is required for the admin console.", { error: true });
    return "/";
  }
  if (path.startsWith("/admin/") && state.account.role !== "admin") return "/";
  return null;
}

/**
 * U6-11: a short M3 fade on the freshly mounted view root (no shared-axis
 * container transform — the app has no cross-route surface pair). Skipped
 * entirely under `prefers-reduced-motion: reduce` (M3-MO08), so reduced-motion
 * users keep the instant cut and every CSS transition stays collapsed.
 */
function animateViewEnter(root) {
  if (!root || typeof root.animate !== "function" || prefersReducedMotion()) return;
  const rootStyle = getComputedStyle(document.documentElement);
  const duration = parseFloat(rootStyle.getPropertyValue("--md-sys-motion-standard")) || 160;
  const easing = rootStyle.getPropertyValue("--md-sys-motion-easing-standard").trim() || "cubic-bezier(0.2, 0, 0, 1)";
  try {
    root.animate(
      [{ opacity: 0 }, { opacity: 1 }],
      { duration, easing, fill: "none" },
    );
  } catch {
    /* WAAPI unavailable — the instant cut remains usable */
  }
}

function runCleanups(cleanups) {
  for (const cleanup of cleanups.splice(0)) {
    try {
      cleanup();
    } catch (error) {
      console.error("[luthesca] view cleanup failed", error);
    }
  }
}

async function handleNavigate(context) {
  if (!context || !context.route) return;
  const sequence = ++renderSequence;
  const previous = currentView;
  currentView = { abort: null, cleanups: [] };
  if (previous.abort) previous.abort.abort();
  // Let the outgoing view dispose before the new one mounts.
  runCleanups(previous.cleanups);
  const wasPreviousCleanup = previous.cleanup;
  if (typeof wasPreviousCleanup === "function") {
    try { wasPreviousCleanup(); } catch (error) { console.error("[luthesca] view disposal failed", error); }
  }

  const abort = new AbortController();
  currentView.abort = abort;
  const cleanups = currentView.cleanups;
  state.route = context;

  shell.closeMenus();
  shell.setRoute(context);
  document.documentElement.dataset.view = context.name ?? "unknown";
  const root = qs("view-root");
  if (!root) return;
  while (root.firstChild) root.removeChild(root.firstChild);
  root.className = "view-root";
  const activeRoute = context.route;
  activeRoute.title;

  const titleBeforeRender = document.title;
  let module;
  try {
    module = await activeRoute.load();
  } catch (error) {
    if (sequence !== renderSequence) return;
    console.error("[luthesca] route loader failed", error);
    const { renderViewError } = await import("./views/notfound.js");
    renderViewError(makeViewContext(context, abort, cleanups), error);
    return;
  }
  if (sequence !== renderSequence || abort.signal.aborted) return;

  const ctx = makeViewContext(context, abort, cleanups);
  // Reset the document scroll BEFORE the new view mounts. Views that own their
  // scroll position (the reader restores a content anchor during `render()`)
  // must not be overridden after mount — that ordering silently destroyed the
  // novel reader's restored position and let the next progress save persist the
  // chapter top (F1). Non-scroll views get the same "start at top" behaviour as
  // before, just applied one step earlier.
  window.scrollTo({ top: 0, behavior: "instant" });
  try {
    const cleanup = await module.render(ctx);
    if (sequence !== renderSequence || abort.signal.aborted) {
      if (typeof cleanup === "function") {
        try { cleanup(); } catch { /* already unmounted */ }
      }
      return;
    }
    currentView.cleanup = cleanup;
    shell.focusMain();
    // U6-24: a view that set a specific title during render wins over the
    // route label ("The Lantern Sea Vol. 2" instead of "Title").
    const routeTitle = typeof activeRoute.title === "function" ? activeRoute.title(context) : activeRoute.title;
    if (routeTitle && document.title === titleBeforeRender) document.title = `${routeTitle} · Luthesca`;
    animateViewEnter(root);
    debugPatch("route", {
      path: context.path,
      name: context.name,
      params: context.params,
      query: context.query,
      at: Date.now(),
    });
  } catch (error) {
    if (error?.name === "AbortError") return;
    console.error("[luthesca] view render failed", error);
    const { renderViewError } = await import("./views/notfound.js");
    renderViewError(ctx, error);
  }
}

function makeViewContext(context, abort, cleanups) {
  return {
    root: qs("view-root"),
    path: context.path,
    search: context.search,
    query: context.query,
    params: context.params,
    routeName: context.name,
    account: state.account,
    libraries: state.libraries,
    get cache() { return textCache; },
    api,
    router,
    shell,
    themeMode: () => shell.currentTheme(),
    textCacheAutoPrefetch: TEXT_CACHE_AUTO_PREFETCH,
    signal: abort.signal,
    navigate: (path, options) => router.navigate(path, options),
    setTitle: (title) => {
      document.title = title ? `${title} · Luthesca` : "Luthesca";
    },
    onDispose: (fn) => {
      if (typeof fn === "function") cleanups.push(fn);
    },
    openSearch,
    signOut,
    rerender: () => rerender(),
    refreshLibraries,
    flushProgressQueue,
    debug: { patch: debugPatch },
    auth: {
      get setupRequired() { return state.setupRequired; },
      get registrationEnabled() { return state.registrationEnabled; },
      pendingUsername: () => shell.pendingUsername(),
      refreshSetupStatus: () => refreshSetupStatus(),
      setRegistrationEnabled: (enabled) => { state.registrationEnabled = Boolean(enabled); },
      markSetupRequired: () => {
        state.setupRequired = true;
        state.registrationEnabled = false;
      },
      completeSetup: async () => {
        state.setupRequired = false;
        try {
          await refreshSetupStatus();
        } catch {
          state.registrationEnabled = false;
        }
      },
      markSetupComplete: async () => {
        state.setupRequired = false;
        try {
          await refreshSetupStatus();
        } catch {
          state.registrationEnabled = false;
        }
      },
      completeLogin: (result) => adoptSession(result),
    },
  };
}

function rerender() {
  if (!router) return Promise.resolve();
  return router.dispatch({ path: location.pathname, search: location.search, replace: true });
}

async function refreshLibraries() {
  if (!state.account) return [];
  try {
    state.libraries = await api.libraries.list();
    shell.setAccount(state.account, state.libraries);
  } catch { /* keep existing list on transient error */ }
  return state.libraries;
}

/* ------------------------------------------------------------------------- */
/* Search overlay (lazy)                                                     */
/* ------------------------------------------------------------------------- */
async function openSearch(initialQuery = "") {
  try {
    if (!searchController) {
      const { installSearch } = await import("./views/search.js");
      searchController = installSearch({ router, shell, debug: { patch: debugPatch } });
    }
    searchController.open(initialQuery);
  } catch (error) {
    console.error("[luthesca] search overlay failed", error);
    shell.reportError(error, "Could not open search");
  }
}

/* ------------------------------------------------------------------------- */
/* Theme preference persistence                                             */
/* ------------------------------------------------------------------------- */
/**
 * Notify the app that the effective light/dark appearance changed.
 *
 * Contract (documented for view owners): `luthesca:thememodechange` carries
 * `detail = { theme, preference, mode }`:
 *   - `theme`/`preference` — the stored preference ("light" | "dark" | "auto");
 *   - `mode` — the scheme that is actually painting now ("light" | "dark").
 * A view that applied a cover-adaptive palette MUST re-derive it for
 * `detail.mode`; wasm-client.js also repaints every active palette handle and
 * derives the dynamic inverse-primary role centrally (U2-1/U2-6).
 *
 * U2-2/U2-1: the preference is `document.documentElement.dataset.theme`, which
 * is absent exactly when the preference is "system". Previously this handler
 * persisted the *resolved* mode, silently turning "System" into light/dark on
 * the account. Persisting the preference keeps auto sticky and lets the CSS
 * `prefers-color-scheme` fallback paint the right scheme on reload.
 */
function onThemeChange(applied) {
  const preference = document.documentElement.dataset.theme ?? "auto";
  const mode = applied === "light" || applied === "dark" ? applied : shell?.currentTheme?.() ?? "dark";
  window.dispatchEvent(new CustomEvent(THEME_MODE_EVENT, {
    detail: { theme: preference, preference, mode },
  }));
  // Safety net: a mode switch must never leave stale inline role overrides
  // behind when no view owns a palette (views re-derive theirs from the event).
  if (!hasActivePalette()) clearThemeOverrides();
  if (!state.account) return;
  state.account.prefs = { ...(state.account.prefs ?? {}), theme: preference };
  clearTimeout(themePrefsTimer);
  themePrefsTimer = setTimeout(() => {
    api.prefs.patch({ theme: preference }).catch(() => {
      /* preference sync is best-effort */
    });
  }, THEME_PREFS_DEBOUNCE_MS);
}

/* ------------------------------------------------------------------------- */
/* Global events                                                             */
/* ------------------------------------------------------------------------- */
function registerGlobalEvents() {
  const reload = qs("fatal-error-reload");
  if (reload) reload.addEventListener("click", () => location.reload());

  window.addEventListener("error", (event) => {
    if (!event?.error) return;
    console.error("[luthesca] uncaught error", event.error);
  });
  window.addEventListener("unhandledrejection", (event) => {
    if (event?.reason?.name === "AbortError") return;
    console.error("[luthesca] unhandled rejection", event.reason);
  });

  window.addEventListener("luthesca:unauthorized", async () => {
    if (!state.account) return;
    disconnectSse();
    void teardownTextCache();
    state.account = null;
    state.libraries = [];
    state.setupRequired = false;
    state.registrationEnabled = false;
    api.setCsrfToken(null);
    shell.setAccount(null, []);
    document.documentElement.dataset.auth = "anonymous";
    try {
      await refreshSetupStatus();
    } catch {
      /* fall back to the cached anonymous config */
    }
    shell.notify("Your session expired — sign in again.", { error: true });
    router.navigate(`/login?next=${encodeURIComponent(location.pathname + location.search)}`, { replace: true });
  });
  window.addEventListener("luthesca:forbidden", () => {
    shell.notify("You do not have access to that resource.", { error: true });
  });
  window.addEventListener("online", onOnline);
  window.addEventListener("offline", onOffline);

  // U2-2: when the preference is "System" (no data-theme attribute), follow
  // live OS appearance changes — CSS repaints on its own, this re-derives the
  // cover-adaptive palette and refreshes the shell icons.
  if (typeof matchMedia === "function") {
    const scheme = matchMedia("(prefers-color-scheme: light)");
    if (typeof scheme.addEventListener === "function") {
      scheme.addEventListener("change", () => {
        if (document.documentElement.dataset.theme) return;
        if (!shell) return;
        shell.renderThemeState();
        onThemeChange(shell.currentTheme());
      });
    }
  }

  window.addEventListener("beforeprint", () => shell.closeMenus());
}

/* ------------------------------------------------------------------------- */
/* Boot                                                                      */
/* ------------------------------------------------------------------------- */
async function boot() {
  // The SPA restores scroll positions itself (views start at the top; the
  // reader restores a content anchor). Letting the browser restore a stale
  // pixel scroll on back/forward would fight that contract.
  try { if (window.history) window.history.scrollRestoration = "manual"; } catch { /* unsupported */ }
  registerGlobalEvents();
  components.init(document);
  shell = createShell({
    onSignOut: () => signOut(),
    onSwitchAccount: (username) => switchAccount(username),
    onOpenSearch: (query) => openSearch(query ?? ""),
    onNavigate: (path) => router.navigate(path),
    onThemeChange: (theme) => onThemeChange(theme),
  });
  shell.boot();
  shell.setAccount(null, []);
  updateDebugSurface();

  router = createRouter({
    routes: ROUTES,
    guards: [authGuard],
    onNavigate: handleNavigate,
  });

  await restoreSession();
  hideBootSplash();
  state.ready = true;
  updateDebugSurface();

  await router.start();
  state.resolveReady(window.__luthesca);
  const pending = shell.pendingUsername();
  if (pending && !state.account && !state.setupRequired) {
    // The login view reads the pending username; nothing else to do here.
    shell.setPendingUsername(pending);
  }
}

/* Kick off once the DOM is parsed (module scripts execute deferred). */
boot()
  .catch((error) => {
    showFatalError(error);
    state.resolveReady?.(null);
  });

export { state, flushProgressQueue };
