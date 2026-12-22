/**
 * Luthesca T4.3 — local fixtures server for browser smoke/E2E (test-only).
 *
 * Mirrors the real `luthesca-server` Axum contract (`/api/v1` shapes, SSE
 * families, ETags, CSRF, cookie sessions) so the web shell can be exercised
 * before/independently of a running binary. Never ships.
 *
 * Library: `startFixtureServer()` -> {origin, state, close}.
 * Dev server: `node client/web/tests/e2e-fixture.mjs --port 4173`.
 */

import { createServer } from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { randomUUID } from "node:crypto";

import {
  PIXEL_PNG,
  json,
  errorJson,
  parseCookies,
  readBody,
  publicAccount,
  grantedLibraries,
  isPermitted,
  workListItem,
  workDetail,
  serializeCollection,
  deepMerge,
  serveStatic,
  makeWorks,
  chapterHtml,
  handleAdminAccountsRoutes,
  handleCollectionsRoutes,
  handleRegistrationRoute,
  issueSession,
  FIXTURE_PASSWORD_MIN_CHARS,
} from "./e2e-fixture-support.mjs";
import { handleSeriesRoutes } from "./e2e-fixture-series.mjs";
import { handleWorkStateRoutes } from "./e2e-fixture_handlers.mjs";
import { handleHistoryContinueRoute } from "./e2e-fixture-history.mjs";
import { handleAdminLibrariesRoutes, seedAdminLibraries } from "./e2e-fixture-admin-libraries.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
/** Must match `luthesca-server`'s SESSION_COOKIE constant. */
const SESSION_COOKIE = "luthesca_session";

export async function startFixtureServer(options = {}) {
  const state = {
    accounts: [],
    sessions: new Map(),
    libraries: [
      { id: "lib-manga", name: "Manga shelf", media_type: "manga", paths: ["/srv/library/manga"], enabled: 1, last_scan_at: Date.now() - 3600_000, last_scan_ms: 4200, created_at: 1 },
      { id: "lib-novels", name: "Novels & books", media_type: "novel", paths: ["/srv/library/novels"], enabled: 1, last_scan_at: null, last_scan_ms: null, created_at: 2 },
    ],
    works: makeWorks(),
    collections: [
      { id: "col-favourites", account_id: null, name: "Cosy favourites", description: "Rainy-day re-reads.", created_at: 1, updated_at: 2, items: [] },
    ],
    bookmarks: [],
    history: [],
    preferences: {},
    progress: new Map(),
    scan: { active: false, discovered: 0, updated: 0, thumbnails: 0, errors: 0, elapsed_ms: 0, total: 0 },
    diagnostics: {
      rss_kib: 184_320,
      write_epoch: 41,
      databases: {
        library: { path: "/var/lib/luthesca/library.db", size_bytes: 8_388_608, wal_bytes: 262_144, pool_size: 8, pool_idle: 6 },
        media: { path: "/var/lib/luthesca/media.db", size_bytes: 16_777_216, wal_bytes: 131_072, pool_size: 8, pool_idle: 7 },
      },
      fsync: {
        enabled: true,
        write_epoch: 41,
        last_synced_epoch: 40,
        last_checkpoint_unix_ms: Date.now() - 18_000,
        idle_skips: 12,
        passive_checkpoints: 24,
        truncate_checkpoints: 1,
        failed_checkpoints: 0,
      },
    },
    requests: [],
    searchQueries: [],
    progressPuts: [],
    scans: [],
    flushes: [],
    logins: [],
    registrations: [],
    // REG-FE config gate: tests toggle this to exercise disabled mode. The
    // setup response only advertises it once setup is complete.
    registrationEnabled: options.registrationEnabled !== false,
    sseClients: new Set(),
    sessionTtlMs: 6 * 3600_000,
  };
  // Account fixtures: the admin is created through /setup during the test.
  if (options.seedAdmin !== false) {
    state.collections[0].account_id = null;
  }
  // LIBUI: env.yaml mirror rows + DB-managed runtime roots (admin UI E2E).
  seedAdminLibraries(state);

  const server = createServer(async (request, response) => {
    const startedAt = Date.now();
    const requestUrl = new URL(request.url, "http://127.0.0.1");
    const pathname = requestUrl.pathname;
    const record = { method: request.method, path: pathname, query: requestUrl.search, status: 0, at: startedAt };
    state.requests.push(record);
    if (state.requests.length > 500) state.requests.shift();
    const finish = (status) => { record.status = status; };
    try {
      if (pathname.startsWith("/api/")) {
        const handled = await handleApi({ request, response, pathname, requestUrl, state, finish });
        if (!handled) errorJson(response, 404, "not_found", `Unknown API route ${request.method} ${pathname}`);
        return;
      }
      await serveStatic({ request, response, pathname, state });
      finish(200);
    } catch (error) {
      finish(500);
      if (!response.headersSent) errorJson(response, 500, "fixture_error", String(error?.message ?? error));
      else response.end();
    }
  });

  const origin = await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(options.port ?? 0, "127.0.0.1", () => {
      resolve(`http://127.0.0.1:${server.address().port}`);
    });
  });

  function emitEvent(name, payload) {
    const frame = `event: ${name}\ndata: ${JSON.stringify(payload)}\n\n`;
    for (const client of state.sseClients) {
      try { client.write(frame); } catch { state.sseClients.delete(client); }
    }
  }

  async function runFakeScan(payload = {}) {
    const scan = state.scan;
    const scanId = randomUUID();
    const startedAt = Date.now();
    scan.active = true;
    scan.scan_id = scanId;
    scan.library_id = payload.library_id ?? null;
    scan.started_at = startedAt;
    scan.discovered = 0;
    scan.updated = 0;
    scan.thumbnails = 0;
    scan.errors = 0;
    scan.elapsed_ms = 0;
    const total = state.works.length;
    scan.total = total;
    state.scans.push({ at: startedAt, payload, total, scan_id: scanId });
    emitEvent("scan", { type: "scan_started", roots: state.libraries.length });
    const steps = 5;
    for (let step = 1; step <= steps; step += 1) {
      await new Promise((resolve) => setTimeout(resolve, 130));
      scan.discovered = Math.round((total * step) / steps);
      scan.updated = Math.round((total / 2) * (step / steps));
      scan.thumbnails = Math.round((total / 3) * (step / steps));
      scan.elapsed_ms = step * 130;
      emitEvent("scan", {
        type: "stage_progress",
        stage: "discover",
        processed: scan.discovered,
        total,
      });
      emitEvent("scan", { type: "files_discovered", count: scan.discovered });
    }
    scan.active = false;
    state.lastScanReport = {
      scan_id: scanId,
      library_id: scan.library_id ?? null,
      started_at: startedAt,
      finished_at: Date.now(),
      duration_ms: state.scan.elapsed_ms + 40,
      discovered: scan.discovered,
      changed: scan.updated,
      unchanged: 0,
      updated: scan.updated,
      pruned: 0,
      non_media: 0,
      errors: scan.errors,
      aborted_roots: 0,
    };
    emitEvent("scan", {
      type: "scan_completed",
      discovered: scan.discovered,
      changed: scan.updated,
      unchanged: 0,
      non_media: 0,
      aborted_roots: 0,
      duration_ms: state.scan.elapsed_ms + 40,
    });
    return scan;
  }

  state.runFakeScan = runFakeScan;

  return {
    origin,
    server,
    state,
    emitEvent,
    runFakeScan,
    async close() {
      for (const client of state.sseClients) {
        try { client.end(); } catch { /* closed */ }
      }
      state.sseClients.clear();
      await new Promise((resolve) => server.close(resolve));
    },
  };
}

/* ------------------------------------------------------------------------- */
/* API routes                                                                */

async function handleApi({ request, response, pathname, requestUrl, state, finish }) {
  const method = request.method ?? "GET";
  const pathOnly = pathname.replace(/\/+$/, "") || "/";

  // --- Session lookup + CSRF guard ---------------------------------------
  const cookies = parseCookies(request.headers.cookie ?? "");
  const sessionToken = cookies[SESSION_COOKIE] ?? null;
  const session = sessionToken ? state.sessions.get(sessionToken) : null;
  const account = session ? state.accounts.find((entry) => entry.id === session.accountId) : null;
  const unsafe = !["GET", "HEAD", "OPTIONS"].includes(method);
  const publicRoutes = new Set([
    "/api/v1/setup", "/api/v1/auth/login", "/api/v1/auth/logout", "/api/v1/auth/register", "/health",
  ]);
  // Mirror the server's Origin guard for pre-auth mutations: a browser-sent
  // Origin must match this fixture's origin (cross-origin signup/login POSTs
  // are rejected before any handler runs).
  const requestOrigin = request.headers.origin;
  if (unsafe && requestOrigin && requestOrigin !== `http://${request.headers.host ?? ""}`) {
    errorJson(response, 403, "origin", "Cross-origin request rejected");
    finish(403);
    return true;
  }
  const isSessionToken = (value) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value.trim());
  const queryCsrf = requestUrl.searchParams.get("csrf_token");
  const headerCsrf = request.headers["x-luthesca-csrf"];
  const csrfFromQuery = !isSessionToken(headerCsrf) && isSessionToken(queryCsrf);
  const suppliedCsrf = isSessionToken(headerCsrf) ? String(headerCsrf).trim() : csrfFromQuery ? String(queryCsrf).trim() : "";
  request.luthescaCsrfFromQuery = csrfFromQuery;
  if (unsafe && !publicRoutes.has(pathOnly) && account) {
    if (!suppliedCsrf || suppliedCsrf !== session.csrf) {
      errorJson(response, 403, "csrf", "Missing or invalid X-Luthesca-CSRF token");
      finish(403);
      return true;
    }
  }

  // --- Health ------------------------------------------------------------
  if (pathOnly === "/health") {
    json(response, 200, { status: "ok" });
    finish(200);
    return true;
  }

  // --- Setup -------------------------------------------------------------
  if (pathOnly === "/api/v1/setup") {
    if (method === "GET") {
      json(response, 200, {
        needs_setup: state.accounts.length === 0,
        // Frozen REG contract: only enabled once setup is complete.
        registration_enabled: state.registrationEnabled !== false && state.accounts.length > 0,
      });
      finish(200);
      return true;
    }
    if (method === "POST") {
      const body = await readBody(request) ?? {};
      if (state.accounts.length > 0) {
        errorJson(response, 410, "setup_locked", "Setup has already been completed");
        finish(410);
        return true;
      }
      if (!body.username || String(body.password ?? "").length < FIXTURE_PASSWORD_MIN_CHARS) {
        errorJson(response, 422, "invalid", "username and password (min 8 chars) are required");
        finish(422);
        return true;
      }
      const created = {
        id: randomUUID(),
        username: String(body.username),
        display_name: String(body.display_name ?? body.username),
        role: "admin",
        is_active: 1,
        password: String(body.password),
        prefs: {},
        created_at: Date.now(),
        updated_at: Date.now(),
        library_ids: state.libraries.map((library) => library.id),
      };
      state.accounts.push(created);
      for (const collection of state.collections) {
        if (!collection.account_id) collection.account_id = created.id;
      }
      state.collections[0].items = [{ work_id: "w0001" }, { work_id: "w0002" }, { work_id: "w0005" }];
      const now = Date.now();
      state.history.push(
        { id: 1, account_id: created.id, work_id: "w0002", chapter_idx: 1, opened_at: now - 1000 },
        { id: 2, account_id: created.id, work_id: "w0005", chapter_idx: 1, opened_at: now - 2000 },
      );
      json(response, 201, { account: publicAccount(created) });
      finish(201);
      return true;
    }
  }

  // --- Registration (REG-FE, config-gated public signup) ------------------
  if (pathOnly === "/api/v1/auth/register" && method === "POST") {
    await handleRegistrationRoute({
      request, response, state, finish, cookieName: SESSION_COOKIE,
    });
    return true;
  }

  // --- Auth --------------------------------------------------------------
  if (pathOnly === "/api/v1/auth/login" && method === "POST") {
    const body = await readBody(request) ?? {};
    const found = state.accounts.find(
      (entry) => entry.username.toLowerCase() === String(body.username ?? "").toLowerCase(),
    );
    state.logins.push({ username: body.username, at: Date.now() });
    if (!found || String(body.password ?? "") !== found.password) {
      errorJson(response, 401, "invalid_credentials", "Invalid username or password");
      finish(401);
      return true;
    }
    if (!found.is_active) {
      // The server returns the same 401 for unknown/disabled/bad-password.
      errorJson(response, 401, "invalid_credentials", "Invalid username or password");
      finish(401);
      return true;
    }
    const { csrf } = issueSession({ state, account: found, response, cookieName: SESSION_COOKIE });
    json(response, 200, { account: publicAccount(found), csrf_token: csrf });
    finish(200);
    return true;
  }

  if (pathOnly === "/api/v1/auth/logout" && method === "POST") {
    if (sessionToken) state.sessions.delete(sessionToken);
    response.setHeader("set-cookie", `${SESSION_COOKIE}=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0`);
    json(response, 204, null);
    finish(204);
    return true;
  }

  if (pathOnly === "/api/v1/auth/me" && method === "GET") {
    if (!account) {
      errorJson(response, 401, "unauthenticated", "Sign-in required");
      finish(401);
      return true;
    }
    json(response, 200, {
      account: publicAccount(account),
      libraries: grantedLibraries(account, state),
      csrf_token: session.csrf,
    });
    finish(200);
    return true;
  }

  // Every route below requires a signed-in account.
  if (!account) {
    errorJson(response, 401, "unauthenticated", "Sign-in required");
    finish(401);
    return true;
  }

  // --- Libraries ---------------------------------------------------------
  if (pathOnly === "/api/v1/libraries" && method === "GET") {
    json(response, 200, { libraries: grantedLibraries(account, state) });
    finish(200);
    return true;
  }

  // --- Prefs -------------------------------------------------------------
  if (pathOnly === "/api/v1/prefs" && method === "PATCH") {
    const body = await readBody(request) ?? {};
    account.prefs = deepMerge(account.prefs ?? {}, body);
    account.updated_at = Date.now();
    json(response, 200, { prefs: account.prefs });
    finish(200);
    return true;
  }

  // --- Series ------------------------------------------------------------
  if (handleSeriesRoutes({ request, response, pathOnly, requestUrl, state, account, finish })) {
    return true;
  }

  // --- Works -------------------------------------------------------------
  if (pathOnly === "/api/v1/works" && method === "GET") {
    const query = requestUrl.searchParams;
    const limit = Math.min(100, Math.max(1, Number(query.get("limit") ?? 60) || 60));
    const cursor = Number(query.get("cursor") ?? 0) || 0;
    const mediaType = query.get("media_type");
    const libraryId = query.get("library_id");
    const ACCEPTED_SORTS = new Set(["title", "added", "updated", "series"]);
    const sortRaw = query.get("sort");
    const sort = sortRaw === null || sortRaw.trim() === "" ? "title" : sortRaw.trim();
    if (!ACCEPTED_SORTS.has(sort)) {
      errorJson(response, 400, "invalid", "sort must be one of: title, added, updated, series");
      finish(400);
      return true;
    }
    let works = state.works.filter((work) => isPermitted(account, work, state));
    if (mediaType) works = works.filter((work) => work.media_type === mediaType);
    if (libraryId) works = works.filter((work) => work.library_id === libraryId);
    const sorted = works.slice().sort((left, right) => {
      if (sort === "title") return left.title.localeCompare(right.title) || left.id.localeCompare(right.id);
      if (sort === "added") return (right.added_at ?? 0) - (left.added_at ?? 0) || right.id.localeCompare(left.id);
      if (sort === "series") {
        const bySeries = String(left.series_id ?? "").localeCompare(String(right.series_id ?? ""));
        return bySeries !== 0 ? bySeries : left.id.localeCompare(right.id);
      }
      return (right.updated_at ?? 0) - (left.updated_at ?? 0) || right.id.localeCompare(left.id);
    });
    const page = sorted.slice(cursor, cursor + limit);
    const next = cursor + limit < sorted.length ? String(cursor + limit) : null;
    json(response, 200, {
      items: page.map((work) => workListItem(work, account)),
      next_cursor: next,
    });
    finish(200);
    return true;
  }

  const workMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)$/);
  if (workMatch && method === "GET") {
    const work = state.works.find((entry) => entry.id === decodeURIComponent(workMatch[1]));
    if (!work || !isPermitted(account, work, state)) {
      errorJson(response, 404, "not_found", "Work not found");
      finish(404);
      return true;
    }
    json(response, 200, workDetail(work, account));
    finish(200);
    return true;
  }
  if (await handleWorkStateRoutes({ request, response, pathOnly, method, account, state, finish })) return true;

  const coverMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/cover$/);
  if (coverMatch && method === "GET") {
    response.writeHead(200, {
      "content-type": "image/png",
      "content-length": PIXEL_PNG.length,
      "cache-control": "public, max-age=300",
      etag: `"cover-${coverMatch[1]}"`,
    });
    response.end(PIXEL_PNG);
    finish(200);
    return true;
  }

  const pageMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/pages\/([^/]+)$/);
  if (pageMatch && method === "GET") {
    response.writeHead(200, {
      "content-type": "image/png",
      "content-length": PIXEL_PNG.length,
      etag: `"page-${pageMatch[1]}-${pageMatch[2]}"`,
    });
    response.end(PIXEL_PNG);
    finish(200);
    return true;
  }

  const chapterMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/chapters\/([^/]+)$/);
  if (chapterMatch && method === "GET") {
    const work = state.works.find((entry) => entry.id === decodeURIComponent(chapterMatch[1]));
    if (!work || !isPermitted(account, work, state)) {
      errorJson(response, 404, "not_found", "Work not found");
      finish(404);
      return true;
    }
    const chapterIndex = Number(chapterMatch[2]) || 1;
    const chapter = work.chapters.find((entry) => entry.idx === chapterIndex);
    if (!chapter) {
      errorJson(response, 404, "not_found", "Chapter not found");
      finish(404);
      return true;
    }
    const etag = `"w-${work.id}-c-${chapterIndex}-v1"`;
    if (request.headers["if-none-match"] === etag) {
      response.writeHead(304, { etag });
      response.end();
      finish(304);
      return true;
    }
    if (work.render_pipeline !== "text") {
      errorJson(response, 400, "invalid", "work is not a reflowable document");
      finish(400);
      return true;
    }
    const html = chapterHtml(work, chapterIndex, chapter);
    const body = JSON.stringify({
      chapter: {
        work_id: work.id,
        chapter_idx: chapterIndex,
        title: chapter.title,
        html,
        word_count: chapter.word_count,
        blocks: [],
      },
    });
    response.writeHead(200, {
      "content-type": "application/json; charset=utf-8",
      "content-length": Buffer.byteLength(body),
      etag,
      "cache-control": "private, no-cache",
    });
    response.end(body);
    finish(200);
    return true;
  }

  // --- Progress ----------------------------------------------------------
  const progressMatch = pathOnly.match(/^\/api\/v1\/progress\/([^/]+)$/);
  if (progressMatch && (method === "PUT" || method === "POST")) {
    const body = await readBody(request) ?? {};
    const workId = decodeURIComponent(progressMatch[1]);
    state.progress.set(`${account.id}:${workId}`, body);
    state.progressPuts.push({
      accountId: account.id, workId, payload: body, at: Date.now(),
      csrfFromQuery: Boolean(request.luthescaCsrfFromQuery),
    });
    const work = state.works.find((entry) => entry.id === workId);
    if (work) {
      work.progress = {
        chapter_idx: body.chapter_idx ?? 1,
        page_idx: body.page_idx ?? 0,
        block_idx: body.block_idx ?? 0,
        char_offset: body.char_offset ?? 0,
        pct: Number(body.pct ?? 0) || 0,
        completed: Boolean(body.completed),
        updated_at: Date.now(),
      };
      state.history = state.history.filter((entry) => !(entry.account_id === account.id && entry.work_id === workId));
      state.history.unshift({
        id: state.history.length + 1,
        account_id: account.id,
        work_id: workId,
        chapter_idx: work.progress.chapter_idx,
        opened_at: work.progress.updated_at,
      });
    }
    json(response, 200, {
      progress: work
        ? { ...work.progress }
        : {
          chapter_idx: body.chapter_idx ?? 1, page_idx: body.page_idx ?? 0,
          block_idx: body.block_idx ?? 0, char_offset: body.char_offset ?? 0,
          pct: Number(body.pct ?? 0) || 0, completed: Boolean(body.completed), updated_at: Date.now(),
        },
    });
    finish(200);
    return true;
  }

  // --- History -----------------------------------------------------------
  if (pathOnly === "/api/v1/history" && method === "GET") {
    const limit = Math.min(200, Math.max(1, Number(requestUrl.searchParams.get("limit") ?? 50) || 50));
    const entries = state.history
      .filter((entry) => entry.account_id === account.id)
      .sort((left, right) => (right.opened_at ?? 0) - (left.opened_at ?? 0))
      .map((entry) => {
        const work = state.works.find((candidate) => candidate.id === entry.work_id);
        if (!work || !isPermitted(account, work, state)) return null;
        const summary = workListItem(work, account);
        return {
          id: entry.id, work_id: work.id, chapter_idx: entry.chapter_idx,
          page_idx: summary.progress?.page_idx ?? 0, pct: summary.progress?.pct ?? 0,
          completed: Boolean(summary.progress?.completed), opened_at: entry.opened_at, work: summary,
        };
      })
      .filter(Boolean)
      .slice(0, limit);
    json(response, 200, { history: entries }); finish(200); return true;
  }
  if (pathOnly === "/api/v1/history" && method === "DELETE") {
    state.history = state.history.filter((entry) => entry.account_id !== account.id);
    json(response, 200, { ok: true }); finish(200); return true;
  }
  if (pathOnly === "/api/v1/history/continue" && method === "GET") {
    return handleHistoryContinueRoute({ requestUrl, response, state, account, finish });
  }
  const historyWorkMatch = pathOnly.match(/^\/api\/v1\/history\/([^/]+)$/);
  if (historyWorkMatch && method === "DELETE") {
    const workId = decodeURIComponent(historyWorkMatch[1]);
    const before = state.history.length;
    state.history = state.history.filter((entry) => !(entry.account_id === account.id && entry.work_id === workId));
    if (state.history.length === before) { errorJson(response, 404, "not_found", "History entry not found"); finish(404); return true; }
    json(response, 200, { ok: true }); finish(200); return true;
  }

  // --- Search ------------------------------------------------------------
  if (pathOnly === "/api/v1/search" && method === "GET") {
    const query = String(requestUrl.searchParams.get("q") ?? "").trim();
    const limit = Math.min(50, Math.max(1, Number(requestUrl.searchParams.get("limit") ?? 20) || 20));
    state.searchQueries.push({ q: query, at: Date.now(), limit });
    const needle = query.toLowerCase();
    const matches = query === ""
      ? []
      : state.works.filter((work) =>
          isPermitted(account, work, state) && (
            work.title.toLowerCase().includes(needle)
            || String(work.author ?? "").toLowerCase().includes(needle)
            || work.tags.some((tag) => String(tag).toLowerCase().includes(needle))
          ));
    json(response, 200, {
      query,
      requested_engine: "auto",
      nucleo_used: true,
      fts_used: true,
      catalog_truncated: false,
      hits: matches.slice(0, limit).map((work) => ({
        work_id: work.id,
        library_id: work.library_id,
        media_type: work.media_type,
        title: work.title,
        author: work.author,
        series_title: work.series_title ?? null,
        tags_text: work.tags.join(" "),
        score: 100,
        cover_id: `cover-${work.id}`,
        cover_url: `/api/v1/works/${work.id}/cover?size=thumb`,
      })),
    });
    finish(200);
    return true;
  }

  // --- Bookmarks ---------------------------------------------------------
  if (pathOnly === "/api/v1/bookmarks" && method === "GET") {
    json(response, 200, { bookmarks: state.bookmarks.filter((entry) => entry.account_id === account.id) });
    finish(200);
    return true;
  }
  if (pathOnly === "/api/v1/bookmarks" && method === "POST") {
    const body = await readBody(request) ?? {};
    const bookmark = { id: randomUUID(), account_id: account.id, ...body, created_at: Date.now() };
    state.bookmarks.push(bookmark);
    json(response, 201, bookmark);
    finish(201);
    return true;
  }
  if (pathOnly === "/api/v1/bookmarks" && method === "DELETE") {
    const id = requestUrl.searchParams.get("id");
    state.bookmarks = state.bookmarks.filter((entry) => entry.id !== id || entry.account_id !== account.id);
    json(response, 200, { ok: true });
    finish(200);
    return true;
  }

  // --- User state: collections (shared test-only handler) ----------------
  if (await handleCollectionsRoutes({ request, response, pathOnly, method, account, state, finish })) return true;

  // --- Admin: accounts (shared test-only handler) ------------------------
  if (await handleAdminAccountsRoutes({ request, response, pathOnly, method, account, state, finish })) return true;

  // --- Admin: library roots (LIBUI) --------------------------------------
  if (await handleAdminLibrariesRoutes({ request, response, pathOnly, method, account, state, finish })) return true;

  if (pathOnly === "/api/v1/admin/scan" && method === "POST") {
    if (account.role !== "admin") {
      errorJson(response, 403, "forbidden", "Administrator role required");
      finish(403);
      return true;
    }
    const body = await readBody(request) ?? {};
    void state.runFakeScan?.({ library_id: body.library_id ?? null });
    json(response, 202, {
      scan_id: randomUUID(),
      library_id: body.library_id ?? null,
      started_at: Date.now(),
    });
    finish(202);
    return true;
  }

  if (pathOnly === "/api/v1/admin/flush" && method === "POST") {
    if (account.role !== "admin") {
      errorJson(response, 403, "forbidden", "Administrator role required");
      finish(403);
      return true;
    }
    state.flushes.push({ at: Date.now(), by: account.username });
    state.diagnostics.write_epoch += 1;
    state.diagnostics.fsync.last_checkpoint_unix_ms = Date.now();
    state.diagnostics.databases.library.wal_bytes = 0;
    state.diagnostics.databases.media.wal_bytes = 0;
    const notice = {
      type: "checkpoint",
      database: "library.db",
      mode: "truncate",
      busy: 0,
      log_frames: 12,
      checkpointed_frames: 12,
      wal_bytes: 0,
      write_epoch: state.diagnostics.write_epoch,
      unix_ms: Date.now(),
    };
    emitStateEvent(state, "checkpoint", notice);
    json(response, 200, {
      ok: true,
      checkpoints: ["library.db", "media.db"].map((database) => ({
        database, mode: "truncate", busy: 0, log_frames: 12, checkpointed_frames: 12, wal_bytes: 0,
      })),
    });
    finish(200);
    return true;
  }

  if (pathOnly === "/api/v1/admin/diagnostics" && method === "GET") {
    if (account.role !== "admin") {
      errorJson(response, 403, "forbidden", "Administrator role required");
      finish(403);
      return true;
    }
    json(response, 200, {
      version: "0.1.0",
      uptime_secs: Math.round(process.uptime()),
      write_epoch: state.diagnostics.write_epoch,
      rss_kib: state.diagnostics.rss_kib,
      sse_subscribers: state.sseClients.size,
      databases: state.diagnostics.databases,
      fsync: state.diagnostics.fsync,
      scan: {
        running: state.scan.active,
        scan_id: state.scan.active ? state.scan.scan_id ?? null : null,
        library_id: state.scan.active ? state.scan.library_id ?? null : null,
        started_at: state.scan.active ? state.scan.started_at ?? null : null,
        last: state.lastScanReport ?? null,
      },
      formats: ["cbz", "pdf", "epub", "fb2", "txt"],
    });
    finish(200);
    return true;
  }

  // --- SSE ---------------------------------------------------------------
  if (pathOnly === "/api/v1/events" && method === "GET") {
    response.writeHead(200, {
      "content-type": "text/event-stream",
      "cache-control": "no-cache, no-transform",
      connection: "keep-alive",
    });
    response.write("retry: 1200\n\n");
    response.write(`event: hello\ndata: ${JSON.stringify({ type: "hello", version: "0.1.0", write_epoch: state.diagnostics.write_epoch })}\n\n`);
    state.sseClients.add(response);
    request.on("close", () => state.sseClients.delete(response));
    finish(200);
    return true;
  }

  return false;
}

function emitStateEvent(state, name, payload) {
  const frame = `event: ${name}\ndata: ${JSON.stringify(payload)}\n\n`;
  for (const client of state.sseClients) {
    try { client.write(frame); } catch { state.sseClients.delete(client); }
  }
}

/* ------------------------------------------------------------------------- */
/* Serialization helpers                                                     */

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const portArg = process.argv.indexOf("--port");
  const port = portArg > 0 ? Number(process.argv[portArg + 1]) : 4173;
  const fixture = await startFixtureServer({ port });
  // Seed an admin so the dev server can be signed into directly.
  const setupResponse = await fetch(`${fixture.origin}/api/v1/setup`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ username: "admin", display_name: "Library Admin", password: "luthesca" }),
  });
  const setupPayload = await setupResponse.json().catch(() => null);
  if (setupResponse.ok) {
    fixture.state.accounts[0].password = "luthesca";
    fixture.state.accounts[0].library_ids = fixture.state.libraries.map((library) => library.id);
    fixture.state.collections[0].account_id = fixture.state.accounts[0].id;
    fixture.state.collections[0].items = [{ work_id: "w0001" }, { work_id: "w0002" }, { work_id: "w0005" }];
  }
  console.log(`Luthesca T4.3 fixture server: ${fixture.origin}`);
  console.log(`  sign in: admin / luthesca`);
  console.log(`  static: client/web/index.html, /js/*, /css/*, /wasm/* (T4.1 pkg)`);
  void setupPayload;
}
