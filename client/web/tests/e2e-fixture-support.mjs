/**
 * Luthesca T4.3 fixture support — seed catalog, HTTP helpers and serializers.
 *
 * Extracted from `e2e-fixture.mjs` to respect the <800 LOC file ceiling. This
 * module is test-only data/plumbing for the local contract fixture: it never
 * ships and contains no application logic.
 */

import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { randomBytes, randomUUID } from "node:crypto";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..", "..");
const WASM_ROOT = path.join(REPO_ROOT, "server", "crates", "luthesca-wasm", "pkg");

/** Mirrors `luthesca-server` `MIN_PASSWORD_CHARS` (server/auth.rs). */
export const FIXTURE_PASSWORD_MIN_CHARS = 8;

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
};

/** 1×1 dark PNG — stand-in cover/page bytes. */
export const PIXEL_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
  "base64",
);

const TITLES = [
  "The Lantern Sea", "Ash & Petal", "Quiet Machines", "The Glass Orchard",
  "Night Market Vol. 1", "Night Market Vol. 2", "Paper Tigers", "The Cartographer's Daughter",
  "Sleepwalkers", "A Field Guide to Clouds", "Bone Lantern", "The Last Tea House",
  "Dune Shrine", "Moss & Iron", "Summer in Saint Arc", "The Weight of Small Things",
  "Orbit of One", "Saltwater Letters", "The Ember Archive", "Chasing the Monsoon",
];
const AUTHORS = ["R. Ayama", "K. Ostrander", "M. Ferreira", "L. Chen", "S. Okafor", "T. Halvorsen"];
const FORMATS_TEXT = ["epub", "fb2", "txt", "md", "docx"];
const FORMATS_PAGES = ["cbz", "pdf", "img_dir", "cbr"];

export function makeWorks() {
  const works = [];
  for (let index = 0; index < 240; index += 1) {
    const isManga = index % 3 === 0;
    const libraryIndex = isManga ? 0 : index % 2 === 0 ? 1 : 0;
    const title = `${TITLES[index % TITLES.length]}${index >= TITLES.length ? ` ${Math.floor(index / TITLES.length) + 1}` : ""}`;
    const taken = index % 4 !== 0;
    const progressPct = taken ? Math.round(((index % 9) / 10) * 100) / 100 : 0;
    const chapterCount = isManga ? 1 + (index % 6) : 2 + (index % 10);
    // F3: every 10th fixture work belongs to one shared series, with a mix of
    // integer (w0001 → #2) and half (w0011 → #2.5) f64 orders.
    const seriesIndex = index % 10 === 0 ? index / 10 : -1;
    // W2 series browser: extra series with a known library split — "Tide"
    // (lib-manga) is manga-only, "Hollow" (lib-novels) novel-only, so
    // per-account series visibility is deterministic.
    const tideIndex = [3, 6, 9, 12, 15].indexOf(index);
    const hollowIndex = [8, 14, 26, 32].indexOf(index);
    const extraSeries = tideIndex >= 0
      ? { id: "series-tide", title: "Tide of Small Gods", order: tideIndex + 1 }
      : hollowIndex >= 0 ? { id: "series-hollow", title: "The Hollow Fleet", order: hollowIndex + 1 } : null;
    const seriesId = seriesIndex >= 0 ? "series-lantern" : extraSeries?.id ?? null;
    const seriesTitle = seriesIndex >= 0 ? "The Lantern Sea Cycle" : extraSeries?.title ?? null;
    const seriesOrder = seriesIndex >= 0 ? 2 + seriesIndex * 0.5 : extraSeries?.order ?? null;
    const chapters = Array.from({ length: chapterCount }, (_, chapterIndex) => ({
      idx: chapterIndex + 1,
      title: isManga ? `Volume ${chapterIndex + 1}` : `Chapter ${chapterIndex + 1}: ${["Dawn", "Rain", "The Letter", "Crossing", "Harbor Lights"][(index + chapterIndex) % 5]}`,
      href: `chapter-${chapterIndex + 1}`,
      page_count: isManga ? 18 + (index % 12) : 0,
      word_count: isManga ? 0 : 1200 + ((index * 37 + chapterIndex * 53) % 4000),
    }));
    works.push({
      id: `w${String(index + 1).padStart(4, "0")}`,
      library_id: libraryIndex === 0 ? "lib-manga" : "lib-novels",
      series_id: seriesId,
      series_title: seriesTitle,
      series_order: seriesOrder,
      media_type: isManga ? "manga" : index % 2 === 0 ? "novel" : "book",
      format: isManga ? FORMATS_PAGES[index % FORMATS_PAGES.length] : FORMATS_TEXT[index % FORMATS_TEXT.length],
      render_pipeline: isManga ? "pages" : "text",
      title,
      author: AUTHORS[index % AUTHORS.length],
      summary: `${title} — a fixture work used by the T4.3 headless shell tests. It exercises filters, keyset pagination, virtualization and the reader route.`,
      language: "en",
      page_count: isManga ? 18 + (index % 12) : 0,
      chapter_count: chapterCount,
      chapters,
      cover_seed: ["#6750A4", "#7D5260", "#386A20", "#006A6A", "#8B5000"][index % 5],
      colorfulness: 12 + (index % 70),
      palette: index < 8 ? buildPalette(index) : null,
      tags: ["fixture", isManga ? "manga" : "prose", index % 2 ? "adventure" : "slice-of-life"],
      added_at: Date.now() - index * 60_000,
      updated_at: Date.now() - index * 30_000,
      progress: progressPct > 0 || taken
        ? {
            chapter_idx: Math.max(1, Math.min(chapterCount, 1 + (index % chapterCount))),
            page_idx: isManga ? index % 10 : 0,
            block_idx: 0,
            char_offset: 0,
            pct: progressPct,
            completed: progressPct >= 0.9,
            updated_at: Date.now() - index * 15_000,
          }
        : null,
    });
  }
  // F2 corpus: literal "/pages/" + "/cover" prose (safe under the narrowed URL-path policy).
  works[4].chapters[0].f2_policy_trap = true;
  // W2 chapter-count semantics: w0100 keeps 4 materialized chapter rows but a
  // raw source spine count of 7 (image-only front/back matter), so the work
  // detail must show one consistent row-based count plus the explicit hint.
  works[99].chapter_count = works[99].chapters.length + 3;
  return works;
}

/** The 32 M3 role names in `luthesca_theme::Role::ALL` order. */
export const ROLE_NAMES = [
  "primary", "on_primary", "primary_container", "on_primary_container",
  "secondary", "on_secondary", "secondary_container", "on_secondary_container",
  "tertiary", "on_tertiary", "tertiary_container", "on_tertiary_container",
  "error", "on_error", "error_container", "on_error_container",
  "surface", "on_surface", "surface_variant", "on_surface_variant",
  "background", "on_background", "surface_container_lowest", "surface_container_low",
  "surface_container", "surface_container_high", "surface_container_highest",
  "outline", "outline_variant", "inverse_surface", "inverse_on_surface", "surface_tint",
];

const DARK_ROLES = {
  primary: "#D0BCFF", on_primary: "#381E72", primary_container: "#4F378B", on_primary_container: "#EADDFF",
  secondary: "#CCC2DC", on_secondary: "#332D41", secondary_container: "#4A4458", on_secondary_container: "#E8DEF8",
  tertiary: "#EFB8C8", on_tertiary: "#492532", tertiary_container: "#633B48", on_tertiary_container: "#FFD8E4",
  error: "#F2B8B5", on_error: "#601410", error_container: "#8C1D18", on_error_container: "#F9DEDC",
  surface: "#141218", on_surface: "#E6E0E9", surface_variant: "#49454F", on_surface_variant: "#CAC4D0",
  background: "#141218", on_background: "#E6E0E9", surface_container_lowest: "#0F0D13",
  surface_container_low: "#1D1B20", surface_container: "#211F26", surface_container_high: "#2B2930",
  surface_container_highest: "#36343B", outline: "#938F99", outline_variant: "#49454F",
  inverse_surface: "#E6E0E9", inverse_on_surface: "#322F35", surface_tint: "#D0BCFF",
};

const LIGHT_ROLES = {
  primary: "#6750A4", on_primary: "#FFFFFF", primary_container: "#EADDFF", on_primary_container: "#21005D",
  secondary: "#625B71", on_secondary: "#FFFFFF", secondary_container: "#E8DEF8", on_secondary_container: "#1D192B",
  tertiary: "#7D5260", on_tertiary: "#FFFFFF", tertiary_container: "#FFD8E4", on_tertiary_container: "#31111D",
  error: "#B3261E", on_error: "#FFFFFF", error_container: "#F9DEDC", on_error_container: "#410E0B",
  surface: "#FAF8F5", on_surface: "#1D1B20", surface_variant: "#E7E0EC", on_surface_variant: "#49454F",
  background: "#FAF8F5", on_background: "#1D1B20", surface_container_lowest: "#FFFFFF",
  surface_container_low: "#F4F1EC", surface_container: "#F0EDF4", surface_container_high: "#ECE6F0",
  surface_container_highest: "#E6E0E9", outline: "#79747E", outline_variant: "#CAC4D0",
  inverse_surface: "#322F35", inverse_on_surface: "#F5EFF7", surface_tint: "#6750A4",
};

/**
 * Cover palette in the exact server `PaletteView` shape. `complete=false`
 * keeps only a handful of roles so the shell's "partial map -> seed" fallback
 * can be exercised.
 */
export function buildPalette(seedIndex) {
  const seeds = ["#6750A4", "#7D5260", "#386A20", "#006A6A", "#8B5000", "#9A25AE", "#005BC0", "#68690B"];
  const seed = seeds[seedIndex % seeds.length];
  const complete = seedIndex <= 1;
  const dark = complete ? { ...DARK_ROLES } : { primary: seed, surface: "#141218", error: "#F2B8B5" };
  const light = complete ? { ...LIGHT_ROLES } : { primary: seed, surface: "#FAF8F5", error: "#B3261E" };
  return {
    seed: (0xff000000 | parseInt(seed.slice(1), 16)) >>> 0,
    colorfulness: 12 + (seedIndex % 70),
    generator: "dms/smart/contrast-0.4",
    dark,
    light,
  };
}


export function chapterHtml(work, chapterIndex, chapter) {
  if (chapter?.f2_policy_trap) {
    return `<h2>${escapeHtml(chapter.title)}</h2><p>This paragraph deliberately mentions /pages/17 and /cover art as prose so the narrowed URL-path cache policy keeps safe text while URL attributes are never persisted.</p><p>${escapeHtml(work.title)}</p>`;
  }
  const paragraphs = Array.from({ length: 9 }, (_, index) =>
    `<p>Paragraph ${index + 1} of ${escapeHtml(work.title)}. The lantern light pooled across the page while the harbor hummed below. ` +
    `Inventory marks, route sketches and the quiet arithmetic of weather filled the margins.</p>`).join("\n");
  return `<h2>${escapeHtml(chapter?.title ?? `Chapter ${chapterIndex}`)}</h2>${paragraphs}<p>End of chapter ${chapterIndex}.</p>`;
}

export function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, (char) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[char]));
}

export function json(response, status, payload, extraHeaders = {}) {
  const body = JSON.stringify(payload);
  response.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "content-length": Buffer.byteLength(body),
    "cache-control": "no-store",
    ...extraHeaders,
  });
  response.end(body);
}

export function errorJson(response, status, code, message, extra = {}) {
  json(response, status, { error: { code, message, ...extra } });
}

export function parseCookies(header = "") {
  const cookies = {};
  for (const part of header.split(";")) {
    const index = part.indexOf("=");
    if (index < 0) continue;
    cookies[part.slice(0, index).trim()] = decodeURIComponent(part.slice(index + 1).trim());
  }
  return cookies;
}

export async function readBody(request) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > 2 * 1024 * 1024) throw new Error("request body too large");
    chunks.push(chunk);
  }
  if (chunks.length === 0) return null;
  const text = Buffer.concat(chunks).toString("utf8");
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

/* ------------------------------------------------------------------------- */
/* Server                                                                    */

export function publicAccount(account) {
  return {
    id: account.id,
    username: account.username,
    display_name: account.display_name,
    role: account.role,
    is_active: account.is_active,
    prefs: account.prefs ?? {},
    created_at: account.created_at,
    updated_at: account.updated_at,
  };
}

/** Real `AdminAccountView` (grants as `[{library_id, can_read}]`). */
export function adminAccountView(account) {
  return {
    ...publicAccount(account),
    is_active: Boolean(account.is_active),
    libraries: (account.library_ids ?? []).map((libraryId) => ({ library_id: libraryId, can_read: true })),
  };
}

export function grantedLibraries(account, state) {
  const granted = new Set(account.library_ids ?? []);
  return state.libraries
    .filter((library) => account.role === "admin" || granted.has(library.id))
    .map((library) => ({ id: library.id, name: library.name, media_type: library.media_type, enabled: library.enabled !== 0 && library.enabled !== false }));
}

/** Issue an HttpOnly session cookie + CSRF token (same shape as `create_session`). */
export function issueSession({ state, account, response, cookieName }) {
  const token = randomBytes(32).toString("hex");
  const csrf = randomBytes(32).toString("hex");
  state.sessions.set(token, { accountId: account.id, csrf, createdAt: Date.now() });
  response.setHeader(
    "set-cookie",
    `${cookieName}=${token}; HttpOnly; Path=/; SameSite=Lax; Max-Age=${Math.floor(state.sessionTtlMs / 1000)}`,
  );
  return { token, csrf };
}

const REGISTER_USERNAME_MAX = 64;
const REGISTER_DISPLAY_NAME_MAX = 100;
const REGISTER_PASSWORD_MIN_LENGTH = FIXTURE_PASSWORD_MIN_CHARS;
const CONTROL_OR_SPACE = /[\s\u0000-\u001f\u007f]/;

/**
 * `POST /api/v1/auth/register` — test-only mirror of the config-gated signup
 * contract: 409 setup_required before the first admin, 403
 * registration_disabled when the toggle is off, 400 validation, 409
 * username_taken (case-insensitive), 201 `{account, csrf_token}` + auto-login
 * session cookie. New accounts are always role=user with no library grants.
 */
export async function handleRegistrationRoute({ request, response, state, finish, cookieName }) {
  const body = await readBody(request) ?? {};
  if (state.accounts.length === 0) {
    errorJson(response, 409, "setup_required", "Setup has not been completed; use /setup");
    finish(409);
    return true;
  }
  if (state.registrationEnabled === false) {
    errorJson(response, 403, "registration_disabled", "Self-service registration is disabled");
    finish(403);
    return true;
  }
  // Same validators as the real `/setup` + `/register` handlers.
  const username = String(body.username ?? "").trim();
  if (username.length === 0 || username.length > REGISTER_USERNAME_MAX || CONTROL_OR_SPACE.test(username)) {
    errorJson(response, 400, "invalid_request", "username must be 1-64 characters without whitespace or control characters");
    finish(400);
    return true;
  }
  const password = String(body.password ?? "");
  if (password.length < REGISTER_PASSWORD_MIN_LENGTH) {
    errorJson(response, 400, "invalid_request", "password must be at least 8 characters long");
    finish(400);
    return true;
  }
  if (state.accounts.some((entry) => entry.username.toLowerCase() === username.toLowerCase())) {
    errorJson(response, 409, "username_taken", "username is already taken");
    finish(409);
    return true;
  }
  const displayName = String(body.display_name ?? "").trim();
  if (displayName.length > REGISTER_DISPLAY_NAME_MAX || /[\u0000-\u001f\u007f]/.test(displayName)) {
    errorJson(response, 400, "invalid_request", "display_name must be at most 100 characters long");
    finish(400);
    return true;
  }
  const created = {
    id: randomUUID(),
    username,
    display_name: displayName || username,
    role: "user",
    is_active: 1,
    password,
    prefs: {},
    created_at: Date.now(),
    updated_at: Date.now(),
    library_ids: [],
  };
  state.accounts.push(created);
  state.registrations.push({ accountId: created.id, username, at: Date.now() });
  const { csrf } = issueSession({ state, account: created, response, cookieName });
  json(response, 201, { account: publicAccount(created), csrf_token: csrf });
  finish(201);
  return true;
}

export function isPermitted(account, work, state) {
  if (account.role === "admin") return true;
  const granted = new Set(account.library_ids ?? []);
  return granted.has(work.library_id);
}

export function workListItem(work, account) {
  void account;
  return {
    id: work.id,
    library_id: work.library_id,
    series_id: work.series_id ?? null,
    series_title: work.series_title ?? null,
    series_order: work.series_order ?? null,
    media_type: work.media_type,
    format: work.format,
    render_pipeline: work.render_pipeline,
    title: work.title,
    author: work.author,
    summary: work.summary,
    language: work.language,
    page_count: work.page_count,
    chapter_count: work.chapter_count,
    cover_id: `cover-${work.id}`,
    cover_url: `/api/v1/works/${work.id}/cover?size=thumb&v=${work.updated_at}`,
    added_at: work.added_at,
    updated_at: work.updated_at,
    tags: work.tags,
    progress: work.progress,
  };
}

/** Real `WorkDetailResponse`: `{ work: {... + chapters, palette, cover} }`. */
export function workDetail(work, account) {
  return {
    work: {
      ...workListItem(work, account),
      fs_size: 1024 * 1024,
      content_hash: `sha256-${work.id}`,
      chapters: work.chapters.map((chapter) => ({
        idx: chapter.idx,
        title: chapter.title,
        page_count: chapter.page_count,
        word_count: chapter.word_count,
      })),
      palette: work.palette,
      cover: {
        id: `cover-${work.id}`,
        width: 320,
        height: 480,
        mime: "image/png",
        size_bytes: PIXEL_PNG.length,
        thumb_url: `/api/v1/works/${work.id}/cover?size=thumb`,
        full_url: `/api/v1/works/${work.id}/cover?size=full`,
      },
    },
  };
}

/**
 * Real `CollectionsResponse`/`CollectionDetailResponse` shapes:
 * list -> CollectionView, detail -> `{ collection, items: [CollectionItemView] }`.
 */
export function serializeCollection(collection, state, withItems = false) {
  const base = {
    id: collection.id,
    name: collection.name,
    description: collection.description,
    created_at: collection.created_at,
    updated_at: collection.updated_at,
    item_count: collection.items.length,
  };
  if (!withItems) return base;
  const items = collection.items.map((item, position) => {
    const work = state.works.find((entry) => entry.id === item.work_id);
    return {
      work_id: item.work_id,
      position,
      title: work?.title ?? item.work_id,
      media_type: work?.media_type ?? "book",
      format: work?.format ?? "epub",
      cover_id: work ? `cover-${work.id}` : null,
      cover_url: work ? `/api/v1/works/${work.id}/cover?size=thumb` : null,
    };
  });
  return { collection: base, items };
}

export function deepMerge(target, patch) {
  if (!patch || typeof patch !== "object") return target;
  const output = { ...target };
  for (const [key, value] of Object.entries(patch)) {
    output[key] = value && typeof value === "object" && !Array.isArray(value)
      ? deepMerge(output[key] ?? {}, value)
      : value;
  }
  return output;
}

/* ------------------------------------------------------------------------- */
/* Static assets                                                             */

export async function serveStatic({ request, response, pathname, state }) {
  void state;
  if (pathname === "/" || pathname === "") {
    return sendFile(response, path.join(WEB_ROOT, "index.html"));
  }
  const decoded = decodeURIComponent(pathname);
  if (decoded.includes("..")) {
    response.writeHead(403, { "content-type": "text/plain" });
    response.end("Forbidden");
    return;
  }
  let baseRoot = WEB_ROOT;
  let relative = decoded.replace(/^\//, "");
  if (relative.startsWith("wasm/")) {
    baseRoot = WASM_ROOT;
    relative = relative.slice("wasm/".length);
  }
  const filePath = path.resolve(baseRoot, relative);
  if (!filePath.startsWith(`${baseRoot}${path.sep}`) && filePath !== baseRoot) {
    response.writeHead(403, { "content-type": "text/plain" });
    response.end("Forbidden");
    return;
  }
  try {
    return await sendFile(response, filePath);
  } catch {
    // SPA fallback for extension-less client routes.
    if (!path.extname(decoded)) return sendFile(response, path.join(WEB_ROOT, "index.html"));
    response.writeHead(404, { "content-type": "text/plain" });
    response.end("Not found");
    return undefined;
  }
}

async function sendFile(response, filePath) {
  const body = await readFile(filePath);
  const ext = path.extname(filePath).toLowerCase();
  response.writeHead(200, {
    "content-type": MIME[ext] ?? "application/octet-stream",
    "content-length": body.length,
    "cache-control": "no-store",
  });
  response.end(body);
}

/* ------------------------------------------------------------------------- */

/**
 * Collection routes (`GET/POST /collections`, `GET/PATCH/DELETE /collections/{id}`)
 * in the exact shapes of `server/user_state.rs`.
 */
export async function handleCollectionsRoutes({ request, response, pathOnly, method, account, state, finish }) {
  if (pathOnly === "/api/v1/collections" && method === "GET") {
    const own = state.collections.filter((entry) => entry.account_id === account.id);
    json(response, 200, {
      collections: own.map((collection) => serializeCollection(collection, state)),
    });
    finish(200);
    return true;
  }
  if (pathOnly === "/api/v1/collections" && method === "POST") {
    const body = await readBody(request) ?? {};
    const collection = {
      id: randomUUID(),
      account_id: account.id,
      name: String(body.name ?? "Untitled"),
      description: String(body.description ?? ""),
      created_at: Date.now(),
      updated_at: Date.now(),
      items: [],
    };
    state.collections.push(collection);
    json(response, 201, serializeCollection(collection, state));
    finish(201);
    return true;
  }
  const collectionMatch = pathOnly.match(/^\/api\/v1\/collections\/([^/]+)$/);
  if (collectionMatch) {
    const collection = state.collections.find((entry) => entry.id === collectionMatch[1] && entry.account_id === account.id);
    if (!collection) {
      errorJson(response, 404, "not_found", "Collection not found");
      finish(404);
      return true;
    }
    if (method === "GET") {
      json(response, 200, serializeCollection(collection, state, true));
      finish(200);
      return true;
    }
    if (method === "PATCH") {
      const body = await readBody(request) ?? {};
      Object.assign(collection, { name: body.name ?? collection.name, description: body.description ?? collection.description, updated_at: Date.now() });
      json(response, 200, serializeCollection(collection, state));
      finish(200);
      return true;
    }
    if (method === "DELETE") {
      state.collections = state.collections.filter((entry) => entry !== collection);
      json(response, 200, { ok: true });
      finish(200);
      return true;
    }
  }
  return false;
}

/**
 * Admin account routes (`GET/POST /admin/accounts`, `PATCH /admin/accounts/{id}`).
 * Mirrors `server/admin.rs` response envelopes (`{account: view}`, CREATED 201).
 * Returns true when the request was handled.
 */
export async function handleAdminAccountsRoutes({ request, response, pathOnly, method, account, state, finish }) {
  if (pathOnly === "/api/v1/admin/accounts") {
    if (account.role !== "admin") {
      errorJson(response, 403, "forbidden", "Administrator role required");
      finish(403);
      return true;
    }
    if (method === "GET") {
      json(response, 200, { accounts: state.accounts.map((entry) => adminAccountView(entry)) });
      finish(200);
      return true;
    }
    if (method === "POST") {
      const body = await readBody(request) ?? {};
      if (state.accounts.some((entry) => entry.username.toLowerCase() === String(body.username ?? "").toLowerCase())) {
        errorJson(response, 409, "conflict", "Username already exists");
        finish(409);
        return true;
      }
      if (String(body.password ?? "").length < FIXTURE_PASSWORD_MIN_CHARS) {
        errorJson(response, 422, "invalid", "Password must be at least 8 characters");
        finish(422);
        return true;
      }
      const created = {
        id: randomUUID(),
        username: String(body.username),
        display_name: String(body.display_name ?? body.username),
        role: body.role === "admin" ? "admin" : "user",
        is_active: body.is_active === false ? 0 : 1,
        password: body.password,
        prefs: {},
        created_at: Date.now(),
        updated_at: Date.now(),
        library_ids: Array.isArray(body.libraries)
          ? body.libraries.map((grant) => grant?.library_id ?? grant).filter(Boolean).map(String)
          : Array.isArray(body.library_ids) ? body.library_ids : [],
      };
      state.accounts.push(created);
      json(response, 201, { account: adminAccountView(created) });
      finish(201);
      return true;
    }
  }

  const adminAccountMatch = pathOnly.match(/^\/api\/v1\/admin\/accounts\/([^/]+)$/);
  if (adminAccountMatch && method === "PATCH") {
    if (account.role !== "admin") {
      errorJson(response, 403, "forbidden", "Administrator role required");
      finish(403);
      return true;
    }
    const body = await readBody(request) ?? {};
    const target = state.accounts.find((entry) => entry.id === decodeURIComponent(adminAccountMatch[1]));
    if (!target) {
      errorJson(response, 404, "not_found", "Account not found");
      finish(404);
      return true;
    }
    if (body.password !== undefined) target.password = String(body.password);
    if (body.is_active !== undefined) target.is_active = body.is_active ? 1 : 0;
    if (Array.isArray(body.libraries)) {
      target.library_ids = body.libraries
        .map((grant) => grant?.library_id ?? grant)
        .filter(Boolean)
        .map(String);
    }
    if (body.display_name !== undefined) target.display_name = String(body.display_name);
    if (body.role !== undefined) target.role = body.role === "admin" ? "admin" : "user";
    target.updated_at = Date.now();
    json(response, 200, { account: adminAccountView(target) });
    finish(200);
    return true;
  }
  return false;
}


/* ------------------------------------------------------------------------- */
/* Evidence capture (REG-FE UI/M3 review artefacts)                          */

const REG_SHOT_DIR = path.join(REPO_ROOT, ".nix-state", "reg-frontend", "shots");

/** Full-page PNG evidence shot: snackbars/tooltips cleared, fixed nav hidden. */
export async function captureEvidence(page, name) {
  await mkdir(REG_SHOT_DIR, { recursive: true });
  // Evidence only: dismiss snackbars/tooltips, hide the fixed compact nav so a
  // full-page capture is not overpainted by it, and keep the taller auth card whole.
  await page.evaluate(`(() => {
    window.__luthesca?.shell?.clearSnackbars?.();
    window.scrollTo(0, 0);
    return true;
  })()`);
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none", pointerType: "mouse" });
  await new Promise((resolve) => setTimeout(resolve, 1900)); // M3 tooltip hide delay
  const hiddenNav = await page.evaluate(`(() => { const nav = document.querySelector(".app-shell__bottom-nav"); if (!nav) return false; nav.style.visibility = "hidden"; return true; })()`);
  const metrics = await page.send("Page.getLayoutMetrics", {});
  const content = metrics.cssContentSize ?? metrics.contentSize ?? { width: 1440, height: 900 };
  const viewportHeight = await page.evaluate("window.innerHeight");
  const width = Math.ceil(content.width);
  const height = Math.ceil(Math.max(content.height, viewportHeight));
  const fullPage = content.height > viewportHeight + 1;
  const { data } = await page.send("Page.captureScreenshot", {
    format: "png",
    fromSurface: true,
    captureBeyondViewport: fullPage,
    ...(fullPage ? { clip: { x: 0, y: 0, width, height, scale: 1 } } : {}),
  });
  if (hiddenNav) await page.evaluate(`document.querySelector(".app-shell__bottom-nav").style.visibility = ""`);
  const file = path.join(REG_SHOT_DIR, `${name}.png`);
  await writeFile(file, Buffer.from(data, "base64"));
  console.log(`EVIDENCE  ${file}`);
  return file;
}

/* ------------------------------------------------------------------------- */
/* Registration contract probes (REG-FE, test-only)                          */

/** POST /api/v1/auth/register through Node fetch (no browser Origin header). */
async function postRegistration(base, body, headers = {}) {
  const response = await fetch(`${base}/api/v1/auth/register`, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: JSON.stringify(body),
  });
  const payload = await response.json().catch(() => null);
  return { status: response.status, payload, cookie: response.headers.get("set-cookie") ?? "" };
}

/**
 * Direct contract probes for the frozen `POST /api/v1/auth/register` API,
 * run against a live fixture (or a real server) with its `check` collector.
 * `startFixture` starts a second, empty fixture for the setup_required case.
 */
export async function probeRegistrationContract({ origin, state, startFixture, check }) {
  const valid = { username: "probe-reader", password: "probe-8c", display_name: "Probe Reader" };
  const crossOrigin = await postRegistration(origin, { ...valid, username: "probe-origin" }, { origin: "http://evil.example" });
  check(
    "register endpoint rejects a cross-origin Origin header",
    crossOrigin.status === 403 && /origin/i.test(crossOrigin.payload?.error?.code ?? ""),
    `${crossOrigin.status} ${crossOrigin.payload?.error?.code ?? ""}`,
  );

  state.registrationEnabled = false;
  const disabled = await postRegistration(origin, { ...valid, username: "probe-disabled" });
  state.registrationEnabled = true;
  check(
    "register endpoint returns 403 registration_disabled when the config is off",
    disabled.status === 403 && disabled.payload?.error?.code === "registration_disabled",
    `${disabled.status} ${disabled.payload?.error?.code ?? ""}`,
  );

  const duplicate = await postRegistration(origin, { ...valid, username: "NewReader" });
  check(
    "register enforces unique usernames case-insensitively",
    duplicate.status === 409 && duplicate.payload?.error?.code === "username_taken",
    `${duplicate.status} ${duplicate.payload?.error?.code ?? ""}`,
  );

  const weak = await postRegistration(origin, { ...valid, username: "probe-weak", password: "short" });
  check(
    "register rejects passwords below the server policy with 400",
    weak.status === 400 && /password/i.test(weak.payload?.error?.message ?? ""),
    `${weak.status} ${weak.payload?.error?.message ?? ""}`,
  );

  const created = await postRegistration(origin, valid);
  const csrf = created.payload?.csrf_token ?? "";
  check(
    "register returns 201 + CSRF token + HttpOnly session cookie (auto-login contract)",
    created.status === 201 && /^[0-9a-f]{64}$/.test(csrf) && created.payload?.account?.role === "user"
      && /luthesca_session=/.test(created.cookie) && /HttpOnly/i.test(created.cookie),
    `${created.status} ${created.payload?.account?.role ?? ""}`,
  );
  const sessionToken = /luthesca_session=([0-9a-f]{64})/.exec(created.cookie)?.[1] ?? "";
  const meResponse = await fetch(`${origin}/api/v1/auth/me`, {
    headers: { cookie: `luthesca_session=${sessionToken}` },
  });
  const mePayload = await meResponse.json().catch(() => null);
  check(
    "register session cookie authenticates GET /auth/me",
    meResponse.status === 200 && mePayload?.account?.username === "probe-reader",
    `${meResponse.status} ${mePayload?.account?.username ?? ""}`,
  );

  const fresh = await startFixture();
  try {
    const beforeSetup = await postRegistration(fresh.origin, { username: "early-bird", password: "early-pass-1" });
    check(
      "register returns 409 setup_required before the first admin exists",
      beforeSetup.status === 409 && beforeSetup.payload?.error?.code === "setup_required",
      `${beforeSetup.status} ${beforeSetup.payload?.error?.code ?? ""}`,
    );
    const freshSetup = await fetch(`${fresh.origin}/api/v1/setup`);
    const freshSetupBody = await freshSetup.json().catch(() => null);
    check(
      "GET /setup advertises registration_enabled=false while setup is pending",
      freshSetupBody?.needs_setup === true && freshSetupBody?.registration_enabled === false,
      JSON.stringify(freshSetupBody),
    );
    const shortSetup = await fetch(`${fresh.origin}/api/v1/setup`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ username: "early-admin", password: "seven77" }),
    });
    check(
      "setup endpoint rejects passwords below the server 8-char minimum",
      shortSetup.status === 422,
      String(shortSetup.status),
    );
    const okSetup = await fetch(`${fresh.origin}/api/v1/setup`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ username: "early-admin", display_name: "Early Admin", password: "eight888" }),
    });
    const okSetupBody = await okSetup.json().catch(() => null);
    check(
      "setup endpoint accepts an exactly-8-char password (server minimum)",
      okSetup.status === 201 && okSetupBody?.account?.role === "admin",
      `${okSetup.status} ${okSetupBody?.account?.role ?? ""}`,
    );
  } finally {
    await fresh.close();
  }

  const setupResponse = await fetch(`${origin}/api/v1/setup`);
  const setupBody = await setupResponse.json().catch(() => null);
  check(
    "GET /setup advertises registration_enabled=true once setup is complete",
    setupResponse.status === 200 && setupBody?.needs_setup === false && setupBody?.registration_enabled === true,
    JSON.stringify(setupBody),
  );
}
