/**
 * Luthesca W2 — shared `/api/v1/events` stream E2E phase (bfcache socket fix).
 *
 * Extracted from `shell-e2e.mjs` to respect the <800 LOC file ceiling (same
 * convention as `e2e-phases.mjs` / `e2e-series-phase.mjs`). Runs after
 * `runShellPhases` (page anonymous on /login) and hands the page back
 * anonymous on /login for the registration phase.
 *
 * Why this phase exists: the SPA used to open one EventSource per
 * `connectEvents()` call and only close it on explicit navigation teardown.
 * Chromium's back/forward cache can keep documents alive after a navigation,
 * so lingering `/api/v1/events` SSE connections (one per document) exhausted
 * the HTTP/1.1 per-origin socket pool after ~6 navigations and every later
 * fetch hung. The product fix shares one ref-counted EventSource per document
 * and closes it on `pagehide`, reopening once on `pageshow`.
 *
 * Deterministic assertions (no reliance on the headless browser actually
 * enabling bfcache):
 *   - one shared injected EventSource for N subscribers; ref-counted
 *     subscribe/unsubscribe; exactly one close; lifecycle listeners detach;
 *   - `pagehide` closes the source and `pageshow` (`persisted`) reopens
 *     exactly one source, never a duplicate, while subscribers remain;
 *   - `handlers.EventSourceImpl` injection, event/status fan-out and the
 *     capped-backoff CLOSED reconnect keep their contract;
 *   - logout / `luthesca:unauthorized` teardown closes the stream;
 *   - fixture-backed: 9 bfcache hide/restore cycles on SPA routes keep one
 *     real SSE socket (server-observed `state.sseClients`) and a normal API
 *     fetch still succeeds;
 *   - fixture-backed: 9 full-document navigations keep exactly one SSE source
 *     per document and <= 1 open server socket, and a normal API fetch still
 *     succeeds.
 *
 * Test-only module; never ships. No npm dependencies.
 */

import { HELPERS_EXPRESSION, sleep } from "./audit-support.mjs";
import { DESKTOP } from "./e2e-phases.mjs";

const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca";
const CYCLES = 9; // requirement: >= 8 navigations with pagehide/pageshow simulation
const SPA_ROUTES = ["/library", "/collections"];
const DOC_ROUTES = ["/library", "/collections"];
const FETCH_TIMEOUT_MS = 8000;

/* ------------------------------------------------------------------------- */
/* Small Node-side helpers                                                   */
/* ------------------------------------------------------------------------- */
async function waitForNode(predicate, timeoutMs = 10000, label = "node condition") {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      if (predicate()) return true;
    } catch {
      /* fixture state not ready yet */
    }
    await sleep(60);
  }
  console.log(`      (timeout) ${label}`);
  return false;
}

async function expectPage(page, expression, timeoutMs, label) {
  try {
    await page.waitFor(expression, timeoutMs, label);
    return true;
  } catch {
    console.log(`      (timeout) ${label}`);
    return false;
  }
}

async function dispatchTransition(page, type, persisted) {
  return page.evaluate(
    `window.dispatchEvent(new PageTransitionEvent(${JSON.stringify(type)}, { persisted: ${persisted} })); true`,
  );
}

async function streamSnapshot(page) {
  return page.evaluate(`(() => ({
    stream: window.__luthesca.api.eventStreamState(),
    sseStatus: window.__luthesca.state.sseStatus,
    path: location.pathname,
    account: Boolean(window.__luthesca.account),
  }))()`);
}

/* ------------------------------------------------------------------------- */
/* Fake EventSource harness (browser-side, server independent)               */
/* ------------------------------------------------------------------------- */
const INSTALL_FAKE_HARNESS = `(() => {
  class FakeEventSource {
    constructor(url, init) {
      this.url = String(url);
      this.init = init ?? {};
      this.readyState = 0;
      this.closed = false;
      this.listeners = new Map();
      FakeEventSource.instances.push(this);
    }
    addEventListener(type, fn) {
      const list = this.listeners.get(type) ?? [];
      list.push(fn);
      this.listeners.set(type, list);
    }
    removeEventListener(type, fn) {
      const list = this.listeners.get(type) ?? [];
      this.listeners.set(type, list.filter((entry) => entry !== fn));
    }
    emit(type, data = "") {
      for (const fn of [...(this.listeners.get(type) ?? [])]) {
        fn({ type, data, lastEventId: FakeEventSource.instances.length + "-" + type });
      }
    }
    open() { this.readyState = 1; this.emit("open"); }
    close() {
      if (this.closed) return;
      this.closed = true;
      this.readyState = 2;
      FakeEventSource.closes += 1;
    }
  }
  FakeEventSource.instances = [];
  FakeEventSource.closes = 0;
  const harness = {
    events: [],
    statuses: [],
    errors: [],
    handles: [],
    subscribe(overrides = {}) {
      const handle = window.__luthesca.api.connectEvents({
        EventSourceImpl: FakeEventSource,
        retryMs: 20,
        onEvent: (detail) => harness.events.push(detail),
        onStatus: (status, detail) => harness.statuses.push({ status, detail }),
        onError: (error) => harness.errors.push(String(error?.message ?? error)),
        ...overrides,
      });
      harness.handles.push(handle);
      return handle;
    },
    latest() { return FakeEventSource.instances.at(-1) ?? null; },
    snapshot() {
      return {
        instances: FakeEventSource.instances.length,
        closes: FakeEventSource.closes,
        live: FakeEventSource.instances.filter((instance) => !instance.closed).length,
        state: window.__luthesca.api.eventStreamState(),
        events: harness.events.slice(),
        statuses: harness.statuses.slice(),
        errors: harness.errors.slice(),
        handles: harness.handles.map((handle) => ({
          status: handle.status, hasSource: Boolean(handle.source), closed: handle.closed,
        })),
      };
    },
    reset() {
      for (const handle of harness.handles) { try { handle.close(); } catch { /* already closed */ } }
      harness.handles.length = 0;
      harness.events.length = 0;
      harness.statuses.length = 0;
      harness.errors.length = 0;
    },
  };
  window.__FakeEventSource = FakeEventSource;
  window.__sseHarness = harness;
  return true;
})()`;

/** Subscribe 3 injectable streams + fan-out/status contract. */
async function checkSharedSubscription(page, check) {
  const result = await page.evaluate(`(() => {
    const h = window.__sseHarness;
    h.reset();
    h.subscribe(); h.subscribe();
    const third = h.subscribe();
    const source = h.latest();
    const before = h.snapshot();
    const statusBeforeOpen = h.handles[0].status;
    source.open();
    source.emit("scan", JSON.stringify({ type: "scan_started", total: 3 }));
    source.emit("message", JSON.stringify({ type: "progress", progress: 0.5 }));
    const after = h.snapshot();
    return {
      before,
      after,
      url: source.url,
      withCredentials: source.init.withCredentials,
      handleShape: {
        statusBeforeOpen,
        sharedSource: h.handles[0].source === source && third.source === source,
        close: typeof h.handles[0].close === "function",
        statusAfterOpen: after.handles[0].status,
        hasSourceAfterOpen: after.handles[0].hasSource,
      },
      scanEvent: after.events.find((event) => event.type === "scan"),
      messageEvent: after.events.find((event) => event.type === "message"),
      openStatuses: after.statuses.filter((entry) => entry.status === "open").length,
    };
  })()`);
  check(
    "events stream shares one EventSource across subscribers (ref-counted, one socket)",
    result.before.instances === 1 && result.before.state.subscribers === 3
      && result.before.state.listenerAttached === true && result.after.live === 1
      && result.url.endsWith("/api/v1/events") && result.withCredentials === true,
    JSON.stringify({
      instances: result.before.instances,
      subscribers: result.before.state.subscribers,
      live: result.after.live,
      url: result.url,
      withCredentials: result.withCredentials,
    }),
  );
  check(
    "api.connectEvents keeps its handle shape and honours EventSourceImpl injection",
    result.handleShape.sharedSource && result.handleShape.close
      && result.handleShape.statusBeforeOpen === "connecting" && result.handleShape.statusAfterOpen === "open"
      && result.handleShape.hasSourceAfterOpen === true,
    JSON.stringify(result.handleShape),
  );
  check(
    "shared stream fans out scan/message events and status to subscribers",
    result.openStatuses === 3
      && result.scanEvent?.payload?.type === "scan_started" && result.scanEvent?.payload?.total === 3
      && result.messageEvent?.payload?.type === "progress",
    JSON.stringify({
      openStatuses: result.openStatuses,
      scan: result.scanEvent?.payload ?? null,
      message: result.messageEvent?.payload ?? null,
    }),
  );
  return result;
}

/** Ref-counting: one of three unsubscribes must not close the shared source. */
async function checkRefCounting(page, check) {
  const result = await page.evaluate(`(() => {
    const h = window.__sseHarness;
    const source = h.latest();
    h.handles[0].close();
    const one = h.snapshot();
    const sourceClosedAfterOne = source.closed;
    h.handles[1].close();
    const two = h.snapshot();
    const sourceClosedAfterTwo = source.closed;
    h.handles[2].close();
    const closed = h.snapshot();
    return { one, two, closed, sourceClosedAfterOne, sourceClosedAfterTwo, sourceClosed: source.closed };
  })()`);
  check(
    "unsubscribing one of three subscribers keeps the shared source open",
    result.one.state.subscribers === 2 && result.one.live === 1
      && result.one.state.listenerAttached === true
      && result.sourceClosedAfterOne === false && result.sourceClosedAfterTwo === false
      && result.two.state.subscribers === 1 && result.two.live === 1
      && result.sourceClosed === true,
    JSON.stringify({
      one: result.one.state,
      two: result.two.state,
      closedAfterOne: result.sourceClosedAfterOne,
      closedAfterTwo: result.sourceClosedAfterTwo,
    }),
  );
  check(
    "unsubscribing the last subscriber closes the source once and detaches listeners",
    result.closed.state.subscribers === 0 && result.closed.live === 0
      && result.closed.closes === 1 && result.closed.state.open === false
      && result.closed.state.listenerAttached === false,
    JSON.stringify({ state: result.closed.state, closes: result.closed.closes, live: result.closed.live }),
  );
}

/** pagehide/pageshow bfcache simulation (injected source, no server needed). */
async function checkBfcacheLifecycle(page, check) {
  const result = await page.evaluate(`(() => {
    const h = window.__sseHarness;
    h.reset();
    const first = h.subscribe();
    const second = h.subscribe();
    const opened = h.snapshot();
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
    const hidden = h.snapshot();
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }));
    h.latest()?.open(); // the reopened native source would fire its own "open"
    const restored = h.snapshot();
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }));
    const duplicateShow = h.snapshot();
    second.close(); // one subscriber stays: the stream must keep restoring
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }));
    h.latest()?.open();
    const oneLeft = h.snapshot();
    first.close(); // last subscriber gone: listeners detach, nothing reopens
    const beforeIdle = h.snapshot();
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }));
    const idle = h.snapshot();
    return { opened, hidden, restored, duplicateShow, oneLeft, beforeIdle, idle };
  })()`);
  const hiddenDelta = result.opened.instances - result.hidden.instances;
  check(
    "pagehide closes the shared source before bfcache freezes the document",
    result.hidden.live === 0 && result.hidden.state.open === false
      && result.hidden.state.pageHidden === true && result.hidden.state.subscribers === 2
      && result.hidden.state.listenerAttached === true && hiddenDelta === 0
      && result.hidden.closes === result.opened.closes + 1
      && result.hidden.statuses.some((entry) => entry.status === "suspended"),
    JSON.stringify({ live: result.hidden.live, state: result.hidden.state, statuses: result.hidden.statuses.map((s) => s.status) }),
  );
  check(
    "pageshow (persisted bfcache restore) reopens exactly one shared source",
    result.restored.instances === result.opened.instances + 1
      && result.restored.live === 1 && result.restored.state.open === true
      && result.restored.state.pageHidden === false && result.restored.state.subscribers === 2
      && result.restored.closes === result.hidden.closes
      && result.restored.statuses.some((entry) => entry.status === "open"),
    JSON.stringify({
      opened: result.opened.instances,
      restored: result.restored.instances,
      closes: `${result.hidden.closes}->${result.restored.closes}`,
      state: result.restored.state,
      statuses: result.restored.statuses.map((s) => s.status),
    }),
  );
  check(
    "a repeated pageshow never opens a duplicate source",
    result.duplicateShow.instances === result.restored.instances
      && result.duplicateShow.live === 1 && result.duplicateShow.state.subscribers === 2
      && result.duplicateShow.closes === result.restored.closes,
    JSON.stringify({ restored: result.restored.instances, duplicateShow: result.duplicateShow.instances }),
  );
  check(
    "pagehide/pageshow reopen while a subscriber remains; none after the last unsubscribe",
    result.oneLeft.state.subscribers === 1 && result.oneLeft.live === 1
      && result.oneLeft.instances === result.restored.instances + 1
      && result.oneLeft.state.listenerAttached === true
      && result.oneLeft.closes === result.duplicateShow.closes + 1
      && result.beforeIdle.state.subscribers === 0 && result.beforeIdle.live === 0
      && result.beforeIdle.closes === result.oneLeft.closes + 1
      && result.beforeIdle.state.listenerAttached === false
      && result.idle.state.subscribers === 0 && result.idle.live === 0
      && result.idle.instances === result.beforeIdle.instances
      && result.idle.closes === result.beforeIdle.closes
      && result.idle.state.listenerAttached === false
      && result.idle.state.open === false,
    JSON.stringify({ oneLeft: result.oneLeft.state, idle: result.idle.state }),
  );
}

/** CLOSED error keeps the capped-backoff reconnect (no duplicate source). */
async function checkReconnect(page, check) {
  const result = await page.evaluate(`(() => new Promise((resolve) => {
    const h = window.__sseHarness;
    h.reset();
    const subscription = h.subscribe();
    const first = h.latest();
    const before = h.snapshot();
    first.readyState = 2;
    first.emit("error");
    setTimeout(() => {
      const after = h.snapshot();
      subscription.close();
      resolve({ before, after, closed: h.snapshot() });
    }, 160);
  }))()`);
  check(
    "CLOSED stream errors keep the capped-backoff reconnect (no duplicate sources)",
    result.before.live === 1 && result.after.instances === result.before.instances + 1
      && result.after.live === 1
      && result.after.errors.some((entry) => /event stream closed/.test(entry))
      && result.after.statuses.some((entry) => entry.status === "error")
      && result.closed.state.subscribers === 0 && result.closed.live === 0,
    JSON.stringify({
      before: result.before.instances,
      after: result.after.instances,
      errors: result.after.errors,
      state: result.closed.state,
    }),
  );
}

/** Logout + unauthorized teardown. */
async function checkTeardowns(page, check) {
  const logout = await page.evaluate(`(() => new Promise((resolve) => {
    const h = window.__sseHarness;
    h.reset();
    h.subscribe();
    const nativeFetch = window.fetch;
    window.fetch = async (input) => {
      const url = typeof input === "string" ? input : input?.url ?? "";
      if (url.includes("/api/v1/auth/logout")) {
        return new Response(JSON.stringify({ ok: true }), { status: 200, headers: { "content-type": "application/json" } });
      }
      return nativeFetch(input);
    };
    const before = h.snapshot();
    window.__luthesca.api.auth.logout().then(() => {
      window.fetch = nativeFetch;
      resolve({ before, after: h.snapshot(), csrf: window.__luthesca.api.getCsrfToken() });
    });
  }))()`);
  check(
    "api.auth.logout tears down the shared stream and drops subscribers",
    logout.before.live === 1 && logout.after.state.subscribers === 0 && logout.after.live === 0
      && logout.after.state.open === false && logout.after.state.listenerAttached === false
      && logout.csrf === null,
    JSON.stringify({ state: logout.after.state, csrf: logout.csrf }),
  );

  const unauthorized = await page.evaluate(`(() => {
    const h = window.__sseHarness;
    h.reset();
    h.subscribe(); h.subscribe();
    const before = h.snapshot();
    window.dispatchEvent(new CustomEvent("luthesca:unauthorized", { detail: { status: 401 } }));
    const after = h.snapshot();
    const reused = h.subscribe();
    const reauth = h.snapshot();
    reused.close();
    return { before, after, reauth };
  })()`);
  check(
    "luthesca:unauthorized tears down the shared stream (reusable after re-auth)",
    unauthorized.before.live === 1 && unauthorized.after.state.subscribers === 0 && unauthorized.after.live === 0
      && unauthorized.after.state.listenerAttached === false
      && unauthorized.reauth.instances === unauthorized.after.instances + 1
      && unauthorized.reauth.live === 1 && unauthorized.reauth.state.subscribers === 1,
    JSON.stringify({ after: unauthorized.after.state, reauth: unauthorized.reauth.state }),
  );
}

/* ------------------------------------------------------------------------- */
/* Real (fixture-backed) stream checks                                       */
/* ------------------------------------------------------------------------- */
async function fetchProbe(page) {
  return page.evaluate(`(() => new Promise((resolve) => {
    const timer = setTimeout(() => resolve({ ok: false, reason: "fetch timed out after ${FETCH_TIMEOUT_MS}ms" }), ${FETCH_TIMEOUT_MS});
    fetch("/api/v1/libraries", { credentials: "same-origin", headers: { Accept: "application/json" } })
      .then((response) => response.json().then((body) => ({
        status: response.status,
        ok: response.ok,
        count: (body.libraries ?? body.roots ?? body.items ?? []).length,
      })))
      .then((result) => { clearTimeout(timer); resolve(result); })
      .catch((error) => { clearTimeout(timer); resolve({ ok: false, reason: String(error) }); });
  }))()`);
}

async function signInAdmin(page) {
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
    fill("login-username", ${JSON.stringify(ADMIN_USER)});
    fill("login-password", ${JSON.stringify(ADMIN_PASSWORD)});
    document.querySelector(".auth-form button[type=submit]")?.click();
    return true;
  })()`);
  await page.waitFor("Boolean(window.__luthesca.account) && location.pathname !== '/login'", 20000, "events phase sign-in");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "events phase route after sign-in");
  await sleep(200);
}

async function signOutViaMenu(page) {
  try {
    await page.evaluate(`document.getElementById("account-button")?.click(); true`);
    await page.waitFor(`document.getElementById("menu-account")?.matches(":popover-open")`, 6000, "events phase account menu");
    await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click(); true`);
    await page.waitFor(`location.pathname === "/login"`, 12000, "events phase sign-out");
    await sleep(180);
    return true;
  } catch {
    return false;
  }
}

/** Install the native-EventSource probe; returns the probe counters. */
async function installNativeProbe(page) {
  return page.evaluate(`(() => {
    const Native = window.EventSource;
    if (window.__sseProbe) {
      return { reused: true, created: window.__sseProbe.created, closed: window.__sseProbe.closed };
    }
    const probe = window.__sseProbe = { created: 0, closed: 0 };
    class ProbeEventSource extends Native {
      constructor(url, init) {
        super(url, init);
        probe.created += 1;
      }
      close() {
        if (this.readyState !== 2) probe.closed += 1;
        return super.close();
      }
    }
    window.EventSource = ProbeEventSource;
    return { reused: false, created: 0, closed: 0 };
  })()`);
}

async function probeCounts(page) {
  return page.evaluate(`(() => {
    const probe = window.__sseProbe;
    const snapshot = window.__luthesca.api.eventStreamState();
    return {
      created: probe?.created ?? -1,
      closed: probe?.closed ?? -1,
      live: probe ? probe.created - probe.closed : -1,
      state: snapshot,
      sseStatus: window.__luthesca.state.sseStatus,
      path: location.pathname,
    };
  })()`);
}

/** 9 SPA-navigation + pagehide/pageshow(bcfcache) cycles against the fixture. */
async function checkBfcacheCycles(page, check, fixture) {
  await installNativeProbe(page);
  const cycles = [];
  for (let index = 0; index < CYCLES; index += 1) {
    const route = SPA_ROUTES[index % SPA_ROUTES.length];
    const createdBefore = (await probeCounts(page)).created;
    await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(route)}).then(() => true)`);
    const routeRendered = await expectPage(page, `location.pathname === ${JSON.stringify(route)}`, 15000, `cycle route ${route}`);
    const createdAfterNav = (await probeCounts(page)).created;

    await dispatchTransition(page, "pagehide", true);
    const socketClosed = await waitForNode(() => fixture.state.sseClients.size === 0, 10000, `cycle ${index + 1}: SSE sockets closed on pagehide`);
    const hidden = await probeCounts(page);

    await dispatchTransition(page, "pageshow", true);
    const socketReopened = await waitForNode(() => fixture.state.sseClients.size === 1, 10000, `cycle ${index + 1}: SSE socket reopened on pageshow`);
    const statusOpen = await expectPage(page, `window.__luthesca.state.sseStatus === "open"`, 8000, `cycle ${index + 1}: stream open after pageshow`);
    const shown = await probeCounts(page);
    cycles.push({ index, route, createdBefore, createdAfterNav, routeRendered, socketClosed, socketReopened, statusOpen, hidden, shown });
  }

  const detail = JSON.stringify(cycles.map((cycle) => ({
    route: cycle.route,
    created: `${cycle.createdBefore}->${cycle.createdAfterNav}->${cycle.shown.created}`,
    closed: cycle.shown.closed,
    hidden: { live: cycle.hidden.live, open: cycle.hidden.state.open, pageHidden: cycle.hidden.state.pageHidden, status: cycle.hidden.sseStatus },
    shown: { live: cycle.shown.live, open: cycle.shown.state.open, status: cycle.shown.sseStatus },
    sockets: `${cycle.hidden ? "0" : "?"}->${cycle.socketReopened ? "1" : "?"}`,
  }))).slice(0, 2200);

  check(
    "SPA navigation never opens an extra events stream (no duplicate sources)",
    cycles.every((cycle) => cycle.routeRendered && cycle.createdAfterNav === cycle.createdBefore),
    JSON.stringify(cycles.map((cycle) => `${cycle.createdBefore}->${cycle.createdAfterNav}`)),
  );
  check(
    "pagehide closes the real /api/v1/events socket (0 fixture SSE clients)",
    cycles.every((cycle) => cycle.socketClosed && cycle.hidden.live === 0
      && cycle.hidden.state.open === false && cycle.hidden.state.pageHidden === true
      && cycle.hidden.closed === cycle.index && cycle.hidden.sseStatus === "suspended"),
    detail,
  );
  check(
    "pageshow persisted restores exactly one SSE source per cycle (1 fixture SSE client)",
    cycles.every((cycle) => cycle.socketReopened && cycle.statusOpen
      && cycle.shown.created === cycle.index + 1 && cycle.shown.closed === cycle.index
      && cycle.shown.live === 1 && cycle.shown.state.open === true
      && cycle.shown.state.pageHidden === false && cycle.shown.sseStatus === "open"),
    detail,
  );
  check(
    `stream count stays bounded at one source across ${CYCLES} bfcache hide/restore cycles`,
    cycles.length === CYCLES && cycles.at(-1).shown.live === 1 && fixture.state.sseClients.size === 1,
    `${cycles.length} cycles · created ${cycles.at(-1).shown.created} · open sockets ${fixture.state.sseClients.size}`,
  );

  const fetch = await fetchProbe(page);
  check(
    `a normal API fetch succeeds after ${CYCLES} bfcache hide/restore cycles (socket pool not exhausted)`,
    fetch.ok && fetch.status === 200 && Number.isFinite(fetch.count),
    JSON.stringify({ fetch, openSockets: fixture.state.sseClients.size }),
  );
}

async function installDocumentProbe(page) {
  const { identifier } = await page.send("Page.addScriptToEvaluateOnNewDocument", {
    source: `(() => {
      const Native = window.EventSource;
      if (typeof Native !== "function") return;
      const probe = window.__sseDocProbe = { created: 0, closed: 0 };
      class ProbeEventSource extends Native {
        constructor(url, init) {
          super(url, init);
          probe.created += 1;
        }
        close() {
          if (this.readyState !== 2) probe.closed += 1;
          return super.close();
        }
      }
      window.EventSource = ProbeEventSource;
    })();`,
  });
  return identifier;
}

async function loadDocument(page, client, url) {
  const loaded = client.waitFor("Page.loadEventFired", () => true, 25000);
  await page.send("Page.navigate", { url });
  await loaded;
  await page.evaluate(HELPERS_EXPRESSION);
  await page.waitFor("document.readyState === 'complete'", 20000, "document complete");
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "app ready after document load");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "route rendered after document load");
  await sleep(140);
}

async function documentState(page) {
  return page.evaluate(`(() => ({
    created: window.__sseDocProbe?.created ?? -1,
    closed: window.__sseDocProbe?.closed ?? -1,
    live: window.__sseDocProbe ? window.__sseDocProbe.created - window.__sseDocProbe.closed : -1,
    stream: window.__luthesca.api.eventStreamState(),
    account: Boolean(window.__luthesca.account),
    path: location.pathname,
  }))()`);
}

/** 9 full-document reloads: <= 1 SSE source per document, pending docs closed. */
async function checkDocumentNavigations(page, client, check, fixture, targetBase) {
  const identifier = await installDocumentProbe(page);
  const documents = [];
  try {
    for (let index = 0; index < CYCLES; index += 1) {
      const route = DOC_ROUTES[index % DOC_ROUTES.length];
      await loadDocument(page, client, `${targetBase}${route}`);
      const bounded = await waitForNode(() => fixture.state.sseClients.size === 1, 15000, `document ${index + 1}: one open SSE socket`);
      documents.push(await documentState(page));
      documents.at(-1).bounded = bounded;
      documents.at(-1).route = route;
    }
  } finally {
    try {
      await page.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    } catch {
      /* probe removal is best effort */
    }
  }
  const detail = JSON.stringify(documents.map((doc) => ({
    route: doc.route,
    created: doc.created,
    live: doc.live,
    open: doc.stream.open,
    sockets: doc.bounded ? 1 : "?",
  }))).slice(0, 2200);
  check(
    `every one of the ${CYCLES} full-document loads opens exactly one /api/v1/events source`,
    documents.length === CYCLES && documents.every((doc) => doc.created === 1 && doc.live === 1 && doc.bounded),
    detail,
  );
  check(
    `${CYCLES} full-document navigations keep open SSE sockets bounded at one per document`,
    fixture.state.sseClients.size === 1 && documents.every((doc) => doc.bounded),
    `open sockets: ${fixture.state.sseClients.size} · ${detail}`,
  );
  const fetch = await fetchProbe(page);
  check(
    `a normal API fetch still succeeds after ${CYCLES} full-document navigations`,
    fetch.ok && fetch.status === 200,
    JSON.stringify(fetch),
  );
}

/* ------------------------------------------------------------------------- */
/* Phase entry point                                                         */
/* ------------------------------------------------------------------------- */
export async function runEventsStreamPhase({ page, client, check, fixture = null, targetBase = "" }) {
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(200);
  if (await page.evaluate("Boolean(window.__luthesca?.account)")) await signOutViaMenu(page);
  const anonymous = await expectPage(page, "location.pathname === '/login'", 12000, "events phase starts anonymous on /login");
  check("events phase starts anonymous on /login with the stream idle", anonymous, JSON.stringify(await streamSnapshot(page)));

  /* --- deterministic injected-source lifecycle (server independent) ----- */
  try {
    await page.evaluate(INSTALL_FAKE_HARNESS);
    await checkSharedSubscription(page, check);
    await checkRefCounting(page, check);
    await checkBfcacheLifecycle(page, check);
    await checkReconnect(page, check);
    await checkTeardowns(page, check);
  } catch (error) {
    check("events stream lifecycle probes completed without throwing", false, String(error?.stack ?? error).slice(0, 500));
  }

  if (!fixture) {
    check(
      "events phase real-socket checks skipped (external server target)",
      true,
      "LUTHESCA_E2E_BASE_URL set — fixture-only socket counters unavailable",
    );
    return;
  }

  /* --- fixture-backed real EventSource + bfcache simulation -------------- */
  let signedIn = false;
  try {
    await signInAdmin(page);
    signedIn = true;
    check(
      "fixture reports one open SSE subscriber after sign-in",
      await waitForNode(() => fixture.state.sseClients.size === 1, 15000, "one SSE subscriber after sign-in"),
      JSON.stringify({ clients: fixture.state.sseClients.size, stream: await streamSnapshot(page) }),
    );
    await checkBfcacheCycles(page, check, fixture);
  } catch (error) {
    check("fixture-backed bfcache cycle checks completed without throwing", false, String(error?.stack ?? error).slice(0, 500));
  }

  try {
    if (!signedIn) await signInAdmin(page);
    await checkDocumentNavigations(page, client, check, fixture, targetBase);
  } catch (error) {
    check("full-document SSE navigation checks completed without throwing", false, String(error?.stack ?? error).slice(0, 500));
  }

  /* --- hand the page back anonymous on /login --------------------------- */
  try {
    if (await page.evaluate("Boolean(window.__luthesca.account)")) await signOutViaMenu(page);
    const socketsClosed = await waitForNode(() => fixture.state.sseClients.size === 0, 10000, "SSE sockets closed after sign-out");
    const final = await page.evaluate(`(() => ({
      path: location.pathname,
      stream: window.__luthesca.api.eventStreamState(),
      sseStatus: window.__luthesca.state.sseStatus,
    }))()`);
    check(
      "sign-out closes the shared SSE stream and leaves zero sockets",
      socketsClosed && final.path === "/login" && final.stream.subscribers === 0
        && final.stream.open === false && final.stream.listenerAttached === false,
      JSON.stringify({ ...final, clients: fixture.state.sseClients.size }),
    );
  } catch (error) {
    check("events phase returned the page anonymous on /login", false, String(error?.stack ?? error).slice(0, 500));
  }
}
