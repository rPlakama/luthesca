/**
 * Luthesca — per-work fixture routes extracted from `e2e-fixture.mjs`
 * (test-only; keeps both modules under the `< 800` LOC modularity ceiling).
 *
 * Mirrors real server contracts:
 *   - `GET/PUT/POST/DELETE /api/v1/works/{id}/like` — per-account likes from
 *     `server/user_state/likes.rs`; state lives on the fixture run (`state.likes`).
 *   - `GET /api/v1/works/{id}/neighbors` — adjacent series volumes from
 *     `server/reader_extra.rs::work_neighbors` (series order, then id) used by
 *     the FEAT-05 stretchy edge pull for multi-volume chaining.
 *   - `GET /api/v1/works/{id}/page-manifest` — pre-indexed page dimensions and
 *     double-page pairs from `server/page_manifest.rs` (manga reader).
 *   - `GET/POST /api/v1/works/{id}/annotations` and
 *     `PATCH/DELETE /api/v1/annotations/{id}` — per-account highlights from
 *     `server/user_state/annotations.rs` (`state.annotations`).
 *   - `GET /api/v1/api-keys` — personal API-key list + policy/scopes metadata
 *     from `server/api/keys.rs` (Settings → API access card).
 *
 * `handleWorkStateRoutes()` returns `true` when it matched and wrote a response.
 */

import { randomUUID } from "node:crypto";

import { errorJson, isPermitted, json, readBody } from "./e2e-fixture-support.mjs";

/** Mirror of `server/api/scopes.rs::ALL` for the Settings → API access card. */
const API_SCOPES = [
  { id: "catalog:read", label: "Catalog read", description: "Libraries, works, series, search and metadata.", group: "Catalog", admin_only: false },
  { id: "media:read", label: "Media read", description: "Covers, chapters, page images, manifests and raw files.", group: "Catalog", admin_only: false },
  { id: "likes:read", label: "Likes read", description: "Read liked works and like status.", group: "Reader state", admin_only: false },
  { id: "likes:write", label: "Likes write", description: "Like and unlike works.", group: "Reader state", admin_only: false },
  { id: "progress:read", label: "Progress read", description: "Read reading progress.", group: "Reader state", admin_only: false },
  { id: "progress:write", label: "Progress write", description: "Update reading progress and history.", group: "Reader state", admin_only: false },
  { id: "bookmarks:read", label: "Bookmarks read", description: "Read bookmarks and reader bookmarks.", group: "Reader state", admin_only: false },
  { id: "bookmarks:write", label: "Bookmarks write", description: "Create and remove bookmarks.", group: "Reader state", admin_only: false },
  { id: "annotations:read", label: "Annotations read", description: "Read highlights and annotations.", group: "Reader state", admin_only: false },
  { id: "annotations:write", label: "Annotations write", description: "Create, edit and delete annotations.", group: "Reader state", admin_only: false },
  { id: "collections:read", label: "Collections read", description: "Read collections.", group: "Reader state", admin_only: false },
  { id: "collections:write", label: "Collections write", description: "Create, edit and delete collections.", group: "Reader state", admin_only: false },
  { id: "history:read", label: "History read", description: "Read reading history.", group: "Reader state", admin_only: false },
  { id: "history:write", label: "History write", description: "Record and clear reading history.", group: "Reader state", admin_only: false },
  { id: "prefs:read", label: "Preferences read", description: "Read account preferences.", group: "Reader state", admin_only: false },
  { id: "prefs:write", label: "Preferences write", description: "Update account preferences.", group: "Reader state", admin_only: false },
  { id: "ao3:read", label: "AO3 read", description: "Read AO3 works and metadata.", group: "Integrations", admin_only: false },
  { id: "ao3:write", label: "AO3 write", description: "Update AO3 works, bookmarks and progress.", group: "Integrations", admin_only: false },
  { id: "admin:read", label: "Admin read", description: "Read admin console state.", group: "Administration", admin_only: true },
  { id: "admin:write", label: "Admin write", description: "Perform admin actions.", group: "Administration", admin_only: true },
];

/** Handles `/works/{id}/like`, `/neighbors`, `/page-manifest`, `/annotations`, and `/api-keys`. */
export async function handleWorkStateRoutes({ request, response, pathOnly, method, account, state, finish }) {
  // Per-account work likes (`GET/PUT/DELETE /api/v1/works/{id}/like`).
  const likeMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/like$/);
  if (likeMatch) {
    const workId = decodeURIComponent(likeMatch[1]);
    const work = state.works.find((entry) => entry.id === workId);
    if (!work || !isPermitted(account, work, state)) {
      errorJson(response, 404, "not_found", "Work not found");
      finish(404);
      return true;
    }
    const key = `${account.id}:${workId}`;
    state.likes ??= new Map();
    if (method === "GET") {
      const likedAt = state.likes.get(key) ?? null;
      json(response, 200, { liked: likedAt !== null, liked_at: likedAt });
      finish(200);
      return true;
    }
    if (method === "PUT" || method === "POST") {
      if (!state.likes.has(key)) state.likes.set(key, Date.now());
      json(response, 200, { liked: true, liked_at: state.likes.get(key) });
      finish(200);
      return true;
    }
    if (method === "DELETE") {
      state.likes.delete(key);
      json(response, 200, { liked: false, liked_at: null });
      finish(200);
      return true;
    }
  }

  // Adjacent series volumes/chapters (`GET /api/v1/works/{id}/neighbors`).
  const neighborsMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/neighbors$/);
  if (neighborsMatch && method === "GET") {
    const workId = decodeURIComponent(neighborsMatch[1]);
    const work = state.works.find((entry) => entry.id === workId);
    if (!work || !isPermitted(account, work, state)) {
      errorJson(response, 404, "not_found", "Work not found");
      finish(404);
      return true;
    }
    if (!work.series_id) {
      json(response, 200, { prev_work_id: null, prev_title: null, next_work_id: null, next_title: null });
      finish(200);
      return true;
    }
    const orderOf = (entry) => (Number.isFinite(Number(entry.series_order)) ? Number(entry.series_order) : 1e18);
    const siblings = state.works
      .filter((entry) => entry.series_id === work.series_id && isPermitted(account, entry, state))
      .sort((left, right) => orderOf(left) - orderOf(right) || String(left.id).localeCompare(String(right.id)));
    const pos = siblings.findIndex((entry) => entry.id === workId);
    const prev = pos > 0 ? siblings[pos - 1] : null;
    const next = pos >= 0 && pos < siblings.length - 1 ? siblings[pos + 1] : null;
    json(response, 200, {
      prev_work_id: prev?.id ?? null,
      prev_title: prev?.title ?? null,
      next_work_id: next?.id ?? null,
      next_title: next?.title ?? null,
    });
    finish(200);
    return true;
  }

  // Pre-indexed page manifest (`server/page_manifest.rs`): the manga reader
  // fetches it for wide-page flags and reading direction.
  const manifestMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/page-manifest$/);
  if (manifestMatch && method === "GET") {
    const workId = decodeURIComponent(manifestMatch[1]);
    const work = state.works.find((entry) => entry.id === workId);
    if (!work || !isPermitted(account, work, state)) {
      errorJson(response, 404, "not_found", "Work not found");
      finish(404);
      return true;
    }
    const pageCount = Math.max(1, Number(work.page_count) || 1);
    const pages = Array.from({ length: pageCount }, (_, idx) => ({ idx, width: 640, height: 960, is_wide: false, mime: "image/png" }));
    const pairs = (coverAlone) => {
      const out = []; let i = 0;
      if (coverAlone) { out.push([0]); i = 1; }
      while (i < pages.length) { const two = i + 1 < pages.length; out.push(two ? [i, i + 1] : [i]); i += two ? 2 : 1; }
      return out;
    };
    json(response, 200, {
      work_id: workId, page_count: pageCount, reading_direction: "ltr", pages,
      double_pairs_cover_alone: pairs(true), double_pairs_no_cover: pairs(false),
    });
    finish(200);
    return true;
  }

  // Per-account text annotations/highlights (`server/user_state/annotations.rs`):
  // GET/POST /api/v1/works/{id}/annotations, PATCH/DELETE /api/v1/annotations/{id}.
  const annotationsMatch = pathOnly.match(/^\/api\/v1\/works\/([^/]+)\/annotations$/);
  if (annotationsMatch) {
    const workId = decodeURIComponent(annotationsMatch[1]);
    const work = state.works.find((entry) => entry.id === workId);
    if (!work || !isPermitted(account, work, state)) {
      errorJson(response, 404, "not_found", "Work not found");
      finish(404);
      return true;
    }
    state.annotations ??= [];
    const view = (row) => ({
      id: row.id, work_id: row.work_id, chapter_idx: row.chapter_idx,
      start_block: row.start_block, start_offset: row.start_offset,
      end_block: row.end_block, end_offset: row.end_offset,
      selected_text: row.selected_text, note_md: row.note_md, color_slot: row.color_slot,
      created_at: row.created_at, updated_at: row.updated_at,
    });
    if (method === "GET") {
      const rows = state.annotations
        .filter((row) => row.account_id === account.id && row.work_id === workId)
        .sort((a, b) => a.chapter_idx - b.chapter_idx || a.start_block - b.start_block || a.start_offset - b.start_offset)
        .map(view);
      json(response, 200, { annotations: rows });
      finish(200);
      return true;
    }
    if (method === "POST") {
      const body = (await readBody(request)) ?? {};
      const selected = typeof body.selected_text === "string" ? body.selected_text : "";
      if (!selected.trim() || Buffer.byteLength(selected, "utf8") > 8192) {
        errorJson(response, 400, "invalid", "selected_text is required (max 8192 bytes)");
        finish(400);
        return true;
      }
      const owned = state.annotations.filter((row) => row.account_id === account.id && row.work_id === workId);
      if (owned.length >= 500) {
        errorJson(response, 400, "invalid", "annotation limit reached for this work");
        finish(400);
        return true;
      }
      const now = Date.now();
      const row = {
        id: randomUUID(), account_id: account.id, work_id: workId,
        chapter_idx: Math.max(1, Number(body.chapter_idx) || 1),
        start_block: Math.max(0, Number(body.start_block) || 0), start_offset: Math.max(0, Number(body.start_offset) || 0),
        end_block: Math.max(0, Number(body.end_block) || 0), end_offset: Math.max(0, Number(body.end_offset) || 0),
        selected_text: selected, note_md: typeof body.note_md === "string" ? body.note_md : "",
        color_slot: Math.min(4, Math.max(0, Number(body.color_slot) || 0)), created_at: now, updated_at: now,
      };
      state.annotations.push(row);
      json(response, 201, { annotation: view(row) });
      finish(201);
      return true;
    }
  }

  const annotationMatch = pathOnly.match(/^\/api\/v1\/annotations\/([^/]+)$/);
  if (annotationMatch && (method === "PATCH" || method === "DELETE")) {
    const id = decodeURIComponent(annotationMatch[1]);
    state.annotations ??= [];
    const index = state.annotations.findIndex((row) => row.id === id && row.account_id === account.id);
    if (index < 0) {
      errorJson(response, 404, "not_found", "Annotation not found");
      finish(404);
      return true;
    }
    if (method === "DELETE") {
      state.annotations.splice(index, 1);
      json(response, 204, null);
      finish(204);
      return true;
    }
    const body = (await readBody(request)) ?? {};
    const row = state.annotations[index];
    if (typeof body.note_md === "string") row.note_md = body.note_md;
    if (body.color_slot !== undefined) row.color_slot = Math.min(4, Math.max(0, Number(body.color_slot) || 0));
    row.updated_at = Date.now();
    json(response, 204, null);
    finish(204);
    return true;
  }

  // Personal API keys (`server/api/keys.rs`): Settings → API access lists them.
  if (pathOnly === "/api/v1/api-keys" && method === "GET") {
    json(response, 200, {
      keys: [],
      can_create: true,
      policy: {
        enabled: true, user_keys_enabled: true, admin_keys_enabled: true,
        max_keys_per_account: 20, max_requests_per_minute: 120, default_expiry_days: 90, updated_at: 0,
      },
      scopes: API_SCOPES,
    });
    finish(200);
    return true;
  }

  return false;
}

export default handleWorkStateRoutes;
