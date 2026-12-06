/**
 * Luthesca T4.3 fixture — admin library management routes (LIBUI, test-only).
 *
 * Mirrors the frozen `server/admin/libraries.rs` contract so the browser E2E
 * can exercise add/edit/delete without a real binary:
 *
 *   GET    /api/v1/admin/libraries      { libraries: [AdminLibraryView], total }
 *   POST   /api/v1/admin/libraries      201 { library }
 *   PATCH  /api/v1/admin/libraries/{id} 200 { library }
 *   DELETE /api/v1/admin/libraries/{id} 200 { deleted: true, works_removed }
 *
 * Typed 400/409 failures (`invalid_library`, `invalid_library_path`,
 * `library_exists`, `configured_library`) reproduce the backend codes; the
 * real filesystem checks (exists/readable) become deterministic fixture rules
 * (`/srv/unreadable…` paths) because the fixture has no scan roots on disk.
 *
 * Never ships; test-only module.
 */

import { errorJson, json, readBody } from "./e2e-fixture-support.mjs";

const LIBRARY_MEDIA_TYPES = ["manga", "novel", "book"];
const LIBRARY_ID_PATTERN = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const LIBRARY_PATH_LIMIT = 16;
const LIBRARY_NAME_LIMIT = 120;
const UNREADABLE_PREFIX = "/srv/unreadable";

/** Seeded runtime (DB-managed) library ids — editable/deletable in the UI. */
export const RUNTIME_LIBRARY_ID = "lib-extras";
export const PAUSED_LIBRARY_ID = "lib-paused";
/** Works seeded into the runtime library so DELETE returns works_removed=2. */
export const RUNTIME_WORK_IDS = ["w0501", "w0502"];

/**
 * Called once by `startFixtureServer()`: tags the env.yaml mirror libraries as
 * `configured` and seeds two DB-managed roots (+ the works for one of them).
 */
export function seedAdminLibraries(state) {
  for (const library of state.libraries) {
    library.configured = true;
    library.enabled = library.enabled ?? 1;
    library.created_at = library.created_at ?? 1;
  }
  const template = state.works.find((work) => work.id === "w0002") ?? state.works[0];
  RUNTIME_WORK_IDS.forEach((id, index) => {
    state.works.push({
      ...template,
      id,
      library_id: RUNTIME_LIBRARY_ID,
      title: `Extras runtime ${index + 1}`,
      series_id: null,
      series_title: null,
      series_order: null,
      tags: ["fixture", "runtime"],
      progress: null,
      added_at: Date.now() - index * 1000,
      updated_at: Date.now() - index * 1000,
    });
  });
  state.libraries.push(
    {
      id: RUNTIME_LIBRARY_ID,
      name: "Extras (DB-managed)",
      media_type: "book",
      paths: ["/srv/library/extras", "/srv/library/extras-2"],
      enabled: 1,
      configured: false,
      created_at: 3,
      last_scan_at: Date.now() - 900_000,
      last_scan_ms: 1800,
    },
    {
      id: PAUSED_LIBRARY_ID,
      name: "Paused shelf",
      media_type: "novel",
      paths: ["/srv/library/paused"],
      enabled: 0,
      configured: false,
      created_at: 4,
      last_scan_at: null,
      last_scan_ms: null,
    },
  );
}

/** `AdminLibraryView` (work_count computed from the fixture catalogue). */
export function adminLibraryView(state, library) {
  return {
    id: library.id,
    name: library.name,
    media_type: library.media_type,
    paths: Array.isArray(library.paths) ? [...library.paths] : [],
    enabled: Boolean(library.enabled),
    configured: Boolean(library.configured),
    created_at: library.created_at ?? 1,
    last_scan_at: library.last_scan_at ?? null,
    last_scan_ms: library.last_scan_ms ?? null,
    work_count: state.works.filter((work) => work.library_id === library.id).length,
  };
}

function trimSlug(value) {
  return String(value ?? "")
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
}

function uniqueId(state, base) {
  let candidate = base === "" ? "library" : base;
  let suffix = 2;
  while (state.libraries.some((library) => library.id === candidate)) {
    const tail = `-${suffix}`;
    candidate = `${base.slice(0, 64 - tail.length).replace(/-+$/g, "")}${tail}`;
    suffix += 1;
  }
  return candidate;
}

/**
 * Validate a create/patch body against the frozen contract. Returns a
 * `{ status, code, message }` failure or `null` when the body is valid.
 * `id` is only validated on create (immutable afterwards).
 */
function validateLibraryPayload(state, body, { creating, id }) {
  const name = String(body.name ?? "").trim();
  if (creating && body.id !== undefined && !LIBRARY_ID_PATTERN.test(String(body.id))) {
    return { status: 400, code: "invalid_library", message: "id must match ^[a-z0-9][a-z0-9_-]{0,63}$" };
  }
  if (name === "" || name.length > LIBRARY_NAME_LIMIT) {
    return { status: 400, code: "invalid_library", message: `name must be 1-${LIBRARY_NAME_LIMIT} characters long` };
  }
  const mediaType = String(body.media_type ?? "");
  if (!LIBRARY_MEDIA_TYPES.includes(mediaType)) {
    return { status: 400, code: "invalid_library", message: "media_type must be one of: manga, novel, book" };
  }
  if (!Array.isArray(body.paths)) {
    return { status: 400, code: "invalid_library_path", message: "paths must be an array of absolute directories" };
  }
  const paths = body.paths.map((path) => String(path ?? "").trim());
  if (paths.length === 0) {
    return { status: 400, code: "invalid_library_path", message: "at least one path is required" };
  }
  if (paths.length > LIBRARY_PATH_LIMIT) {
    return { status: 400, code: "invalid_library_path", message: `at most ${LIBRARY_PATH_LIMIT} paths are allowed` };
  }
  const seen = new Set();
  for (const path of paths) {
    if (!path.startsWith("/")) {
      return { status: 400, code: "invalid_library_path", message: `path '${path}' must be absolute` };
    }
    if (path === "/") {
      return { status: 400, code: "invalid_library_path", message: "path '/' is not a library directory" };
    }
    if (seen.has(path)) {
      return { status: 400, code: "invalid_library_path", message: `duplicate path '${path}'` };
    }
    if (path.startsWith(UNREADABLE_PREFIX)) {
      return { status: 400, code: "invalid_library_path", message: `path '${path}' is not readable by the service user` };
    }
    seen.add(path);
  }
  if (body.enabled !== undefined && typeof body.enabled !== "boolean") {
    return { status: 400, code: "invalid_library", message: "enabled must be a boolean" };
  }
  void creating;
  void id;
  return null;
}

/**
 * Handle `/api/v1/admin/libraries*`. Returns true when handled (the caller then
 * skips its own 404 fallback). Admin-only, mirroring the backend Admin extractor.
 */
export async function handleAdminLibrariesRoutes({ request, response, pathOnly, method, account, state, finish }) {
  const listPath = "/api/v1/admin/libraries";
  const idMatch = pathOnly.match(/^\/api\/v1\/admin\/libraries\/([^/]+)$/);
  if (pathOnly !== listPath && !idMatch) return false;

  if (account.role !== "admin") {
    errorJson(response, 403, "forbidden", "Administrator role required");
    finish(403);
    return true;
  }

  if (pathOnly === listPath && method === "GET") {
    const libraries = state.libraries
      .slice()
      .sort((left, right) => left.name.localeCompare(right.name) || left.id.localeCompare(right.id))
      .map((library) => adminLibraryView(state, library));
    json(response, 200, { libraries, total: libraries.length });
    finish(200);
    return true;
  }

  if (pathOnly === listPath && method === "POST") {
    const body = await readBody(request) ?? {};
    const hasExplicitId = body.id !== undefined && body.id !== null && String(body.id).trim() !== "";
    const id = hasExplicitId ? String(body.id).trim() : uniqueId(state, trimSlug(body.name));
    if (!LIBRARY_ID_PATTERN.test(id)) {
      errorJson(response, 400, "invalid_library", "id must match ^[a-z0-9][a-z0-9_-]{0,63}$");
      finish(400);
      return true;
    }
    if (state.libraries.some((library) => library.id === id)) {
      errorJson(response, 409, "library_exists", `library '${id}' already exists`);
      finish(409);
      return true;
    }
    const problem = validateLibraryPayload(state, body, { creating: true, id });
    if (problem) {
      errorJson(response, problem.status, problem.code, problem.message);
      finish(problem.status);
      return true;
    }
    const library = {
      id,
      name: String(body.name).trim(),
      media_type: String(body.media_type),
      paths: body.paths.map((path) => String(path).trim()),
      enabled: body.enabled === false ? 0 : 1,
      configured: false,
      created_at: Date.now(),
      last_scan_at: null,
      last_scan_ms: null,
    };
    state.libraries.push(library);
    json(response, 201, { library: adminLibraryView(state, library) });
    finish(201);
    return true;
  }

  if (idMatch) {
    const libraryId = decodeURIComponent(idMatch[1]);
    const library = state.libraries.find((entry) => entry.id === libraryId);
    if (!library) {
      errorJson(response, 404, "not_found", `library '${libraryId}' not found`);
      finish(404);
      return true;
    }
    if (library.configured) {
      errorJson(response, 409, "configured_library", `library '${libraryId}' is managed by env.yaml`);
      finish(409);
      return true;
    }
    if (method === "PATCH") {
      const body = await readBody(request) ?? {};
      // PATCH is partial: validate the merged candidate, keep the id immutable.
      const candidate = {
        name: body.name ?? library.name,
        media_type: body.media_type ?? library.media_type,
        paths: body.paths ?? library.paths,
        enabled: body.enabled ?? Boolean(library.enabled),
      };
      const problem = validateLibraryPayload(state, candidate, { creating: false, id: libraryId });
      if (problem) {
        errorJson(response, problem.status, problem.code, problem.message);
        finish(problem.status);
        return true;
      }
      library.name = String(candidate.name).trim();
      library.media_type = String(candidate.media_type);
      library.paths = candidate.paths.map((path) => String(path).trim());
      library.enabled = candidate.enabled ? 1 : 0;
      json(response, 200, { library: adminLibraryView(state, library) });
      finish(200);
      return true;
    }
    if (method === "DELETE") {
      const worksRemoved = state.works.filter((work) => work.library_id === libraryId).length;
      state.works = state.works.filter((work) => work.library_id !== libraryId);
      for (const entry of state.accounts) {
        if (Array.isArray(entry.library_ids)) {
          entry.library_ids = entry.library_ids.filter((granted) => granted !== libraryId);
        }
      }
      state.libraries = state.libraries.filter((entry) => entry.id !== libraryId);
      json(response, 200, { deleted: true, works_removed: worksRemoved });
      finish(200);
      return true;
    }
  }

  return false;
}
