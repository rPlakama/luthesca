/**
 * Luthesca — admin console API client (extracted from `api.js` for the
 * project's 800-LOC modularity ceiling, same precedent as `api_normalize.js`).
 *
 * Covers the accounts/scan/flush/diagnostics families plus the admin library
 * management contract (LIBUI):
 *
 *   GET    /api/v1/admin/libraries      -> { libraries: [AdminLibraryView], total }
 *   POST   /api/v1/admin/libraries      -> 201 { library }
 *   PATCH  /api/v1/admin/libraries/{id} -> 200 { library }
 *   DELETE /api/v1/admin/libraries/{id} -> 200 { deleted: true, works_removed }
 *
 * Typed error codes (`invalid_library`, `invalid_library_path`,
 * `library_exists`, `configured_library`) map to friendly messages in
 * `libraryErrorText()`; the client-side validation below mirrors the backend
 * constraints so the UI can reject obvious mistakes before a round trip.
 *
 * `api.js` re-exports `admin` (and the helpers) so existing imports keep
 * working; this module imports the fetch core back from `api.js` (a safe
 * function-declaration/class cycle: nothing here runs at module-evaluation
 * time except immutable table/object literals).
 */

import { ApiError, pickList, requestData } from "./api.js";
import { normalizeLibrary } from "./api_normalize.js";

/** Media types accepted by the frozen `POST/PATCH /admin/libraries` contract. */
export const ADMIN_LIBRARY_MEDIA_TYPES = ["manga", "novel", "book"];
/** Backend limit: 1..=16 library roots per library. */
export const LIBRARY_PATH_LIMIT = 16;
/** Backend limit: trimmed name 1..=120 chars. */
export const LIBRARY_NAME_LIMIT = 120;
/** Backend ID grammar: `^[a-z0-9][a-z0-9_-]{0,63}$` (URL-safe slug). */
export const LIBRARY_ID_PATTERN = /^[a-z0-9][a-z0-9_-]{0,63}$/;
/** Visible marker for env.yaml-managed (read-only) libraries. */
export const CONFIGURED_BADGE = "env.yaml";

/** Lowercase URL-safe slug, e.g. `"My Manga Shelf"` -> `"my-manga-shelf"`. */
export function slugifyLibraryId(name) {
  const slug = String(name ?? "")
    .toLowerCase()
    .normalize("NFKD")
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return slug;
}

/** Split a one-path-per-line textarea value into trimmed, non-empty paths. */
export function parseLibraryPaths(value) {
  if (Array.isArray(value)) return value.map((entry) => String(entry ?? "").trim()).filter(Boolean);
  return String(value ?? "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

/**
 * Client mirror of the backend library validators. Returns `{ field, message }`
 * for the first failure or `null` when the draft is valid. `field` names the
 * form control the dialog should focus/flag (`name`, `id`, `media_type`,
 * `paths`); `editing` skips the immutable-ID check.
 */
export function validateLibraryDraft(draft = {}) {
  const editing = draft.editing === true;
  const name = String(draft.name ?? "").trim();
  if (name === "") return { field: "name", message: "Name is required." };
  if (name.length > LIBRARY_NAME_LIMIT) {
    return { field: "name", message: `Name must be at most ${LIBRARY_NAME_LIMIT} characters.` };
  }
  if (!editing) {
    const id = String(draft.id ?? "").trim();
    if (!LIBRARY_ID_PATTERN.test(id)) {
      return {
        field: "id",
        message: "ID must start with a lowercase letter or digit and use only a–z, 0–9, dash or underscore (max 64).",
      };
    }
  }
  const mediaType = String(draft.mediaType ?? "");
  if (!ADMIN_LIBRARY_MEDIA_TYPES.includes(mediaType)) {
    return { field: "media_type", message: "Choose a media type: manga, novel or book." };
  }
  const paths = Array.isArray(draft.paths) ? draft.paths.map((entry) => String(entry ?? "").trim()) : [];
  if (paths.length === 0) return { field: "paths", message: "Add at least one absolute path." };
  if (paths.length > LIBRARY_PATH_LIMIT) {
    return { field: "paths", message: `At most ${LIBRARY_PATH_LIMIT} paths are allowed.` };
  }
  const seen = new Set();
  for (const path of paths) {
    if (path === "") return { field: "paths", message: "Paths cannot be blank lines." };
    if (!path.startsWith("/")) return { field: "paths", message: `“${path}” is not an absolute path — start it with “/”.` };
    if (path === "/") return { field: "paths", message: "“/” itself cannot be a library path." };
    if (path.includes("\u0000")) return { field: "paths", message: "Paths cannot contain NUL characters." };
    if (seen.has(path)) return { field: "paths", message: `The path “${path}” is listed twice.` };
    seen.add(path);
  }
  return null;
}

/**
 * `normalizeLibrary()` plus the admin-only fields (`configured`, `workCount`,
 * `createdAt`). Configured rows are read-only (managed by env.yaml).
 */
export function normalizeAdminLibrary(raw) {
  const base = normalizeLibrary(raw);
  if (!base) return null;
  return {
    ...base,
    configured: raw.configured === true,
    autoMatch: raw.auto_match === true || raw.autoMatch === true,
    matchPolicy: raw.match_policy ?? raw.matchPolicy ?? {},
    workCount: Math.max(0, Number(raw.work_count ?? raw.workCount ?? 0) || 0),
    createdAt: raw.created_at ?? raw.createdAt ?? null,
  };
}

/** Form field the dialog should focus for a typed server rejection. */
export function libraryErrorField(error) {
  const code = String(error?.code ?? "");
  if (code === "library_exists") return "id";
  if (code === "invalid_library_path") return "paths";
  if (code === "invalid_library" && /media/i.test(String(error?.message ?? ""))) return "media_type";
  if (code === "invalid_library" && /name/i.test(String(error?.message ?? ""))) return "name";
  return null;
}

/**
 * Friendly, actionable message for an admin-library failure. Typed backend
 * codes win; the server's own validation message is preserved for path
 * rejections (it names the offending path/reason) instead of hiding it.
 */
export function libraryErrorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 403) return "This account does not have administrator rights.";
  if (error.status === 0) return "The server is unreachable.";
  const backend = typeof error.message === "string" ? error.message.trim() : "";
  const code = String(error.code ?? "");
  if (code === "library_exists") return "A library with this ID already exists — choose a different ID.";
  if (code === "configured_library") return "This library is defined in env.yaml and is read-only here.";
  if (code === "invalid_library_path") {
    return backend ? `Path rejected: ${backend}` : "One or more paths are not readable absolute directories.";
  }
  if (code === "invalid_library") return backend || "The server rejected these library details.";
  if (error.status === 404) return "That library no longer exists — reload the list.";
  if (error.status === 409) return backend || "The server rejected the change because of a conflict.";
  if (error.status === 400) return backend || "The server rejected these library details.";
  return backend || "Unexpected response from the server.";
}

/** Library metadata from a POST/PATCH envelope (`{ library }` or a bare row). */
function unwrapLibrary(data) {
  const raw = data && typeof data === "object" && data.library !== undefined ? data.library : data;
  return normalizeAdminLibrary(raw);
}

export const adminLibraries = {
  /** GET /api/v1/admin/libraries — every root plus configured/work_count. */
  async list(options = {}) {
    const data = await requestData("/admin/libraries", options);
    const libraries = pickList(data, ["libraries", "items"]).map(normalizeAdminLibrary).filter(Boolean);
    const total = Number(data?.total ?? libraries.length);
    return { libraries, total: Number.isFinite(total) ? total : libraries.length };
  },

  /** POST /api/v1/admin/libraries — 201 with the created library. */
  async create(payload, options = {}) {
    const data = await requestData("/admin/libraries", { ...options, method: "POST", body: payload });
    return unwrapLibrary(data);
  },

  /** PATCH /api/v1/admin/libraries/{id} — 200 with the updated library. */
  async update(id, patch, options = {}) {
    const data = await requestData(`/admin/libraries/${encodeURIComponent(String(id))}`, {
      ...options,
      method: "PATCH",
      body: patch,
    });
    return unwrapLibrary(data);
  },

  /** DELETE /api/v1/admin/libraries/{id} — `{ deleted, works_removed }`. */
  async remove(id, options = {}) {
    const data = await requestData(`/admin/libraries/${encodeURIComponent(String(id))}`, {
      ...options,
      method: "DELETE",
    });
    const payload = data && typeof data === "object" ? data : {};
    return {
      deleted: payload.deleted !== false,
      worksRemoved: Math.max(0, Number(payload.works_removed ?? payload.worksRemoved ?? 0) || 0),
      raw: data,
    };
  },
};

export const admin = {
  async accounts(options = {}) {
    return pickList(await requestData("/admin/accounts", options), ["accounts", "users", "items"]);
  },
  async createAccount(payload, options = {}) {
    return requestData("/admin/accounts", { ...options, method: "POST", body: payload });
  },
  async patchAccount(id, payload, options = {}) {
    return requestData(`/admin/accounts/${encodeURIComponent(String(id))}`, {
      ...options, method: "PATCH", body: payload,
    });
  },
  async scan(payload = {}, options = {}) {
    const body = payload && payload.library_id ? { library_id: payload.library_id } : {};
    return requestData("/admin/scan", { ...options, method: "POST", body });
  },
  async flush(options = {}) {
    return requestData("/admin/flush", { ...options, method: "POST", body: {} });
  },
  async diagnostics(options = {}) {
    return requestData("/admin/diagnostics", options);
  },
  metadata: {
    getConfig(options = {}) {
      return requestData("/admin/external/metadata", options);
    },
    patchConfig(patch, options = {}) {
      return requestData("/admin/external/metadata", { ...options, method: "PATCH", body: patch });
    },
    pingProvider(providerId, options = {}) {
      return requestData(`/admin/external/metadata/providers/${encodeURIComponent(String(providerId))}/ping`, {
        ...options,
        method: "POST",
        body: {},
      });
    },
    patchLibrary(libraryId, patch, options = {}) {
      return requestData(`/admin/libraries/${encodeURIComponent(String(libraryId))}/metadata`, {
        ...options,
        method: "PATCH",
        body: patch,
      });
    },
    triggerMatch(payload = {}, options = {}) {
      return requestData("/admin/metadata/match", { ...options, method: "POST", body: payload });
    },
    clearQueue(options = {}) {
      return requestData("/admin/metadata/queue/clear", { ...options, method: "POST", body: {} });
    },
    search(payload, options = {}) {
      return requestData("/admin/metadata/search", { ...options, method: "POST", body: payload });
    },
    apply(payload, options = {}) {
      return requestData("/admin/metadata/apply", { ...options, method: "POST", body: payload });
    },
    updateLocks(payload, options = {}) {
      return requestData("/admin/metadata/locks", { ...options, method: "PATCH", body: payload });
    },
    previewImageUrl(provider, url) {
      return `/api/v1/admin/metadata/preview-image?provider=${encodeURIComponent(String(provider))}&url=${encodeURIComponent(String(url))}`;
    },
    review: {
      list(options = {}) {
        return requestData("/admin/metadata/review", options);
      },
      get(targetKind, targetId, { minConfidence = null, ...options } = {}) {
        const qs = minConfidence !== null && minConfidence !== undefined
          ? `?min_confidence=${encodeURIComponent(String(minConfidence))}`
          : "";
        return requestData(
          `/admin/metadata/review/${encodeURIComponent(String(targetKind))}/${encodeURIComponent(String(targetId))}${qs}`,
          options,
        );
      },
      dismiss(targetKind, targetId, { lock = false, ...options } = {}) {
        return requestData(
          `/admin/metadata/review/${encodeURIComponent(String(targetKind))}/${encodeURIComponent(String(targetId))}/dismiss`,
          { ...options, method: "POST", body: { lock: Boolean(lock) } },
        );
      },
    },
  },
  libraries: adminLibraries,
};

// Keep the typed error class reachable for views/tests that branch on it.
export { ApiError };

export default admin;
