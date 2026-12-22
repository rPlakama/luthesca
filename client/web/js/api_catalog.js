/**
 * Luthesca — catalog, reading-state & search client for the `/api/v1` contract.
 *
 * Covers libraries/works/series, progress/read-status, bookmarks, collections,
 * history, prefs, hybrid search, likes, and the cover/page/chapter URL builders.
 * Extracted from `api.js` to respect the 800-LOC modularity ceiling; `api.js`
 * re-exports every binding (and exposes them on the default `api` object), so
 * existing call sites keep importing from `./api.js`.
 */

import { API_PREFIX, del, enc, patch, post, request, requestData } from "./api.js";
import {
  normalizeSearchResults, normalizeSeries, normalizeWork, pickList,
} from "./api_normalize.js";

export const series = {
  /** GET /api/v1/series — keyset-paginated series index (optional library, media_type, sort). */
  async list(params = {}, options = {}) {
    const { cursor, limit = 60, libraryId, library_id, mediaType, media_type, sort, signal } = params;
    const query = { cursor, limit, library_id: libraryId ?? library_id, media_type: mediaType ?? media_type, sort };
    const data = await requestData("/series", { ...options, signal: signal ?? options.signal, query });
    return {
      series: pickList(data, ["series", "items"]).map(normalizeSeries).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
    };
  },

  /** GET /api/v1/series/{id} — series hero plus the first page of its works. */
  async get(seriesId, params = {}, options = {}) {
    const { cursor, limit = 60, signal } = params;
    const data = await requestData(`/series/${enc(seriesId)}`, { ...options, signal: signal ?? options.signal, query: { cursor, limit } });
    return {
      series: normalizeSeries(data?.series ?? data),
      works: pickList(data, ["works", "items"]).map(normalizeWork).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
      continueWork: normalizeWork(data?.continue_work ?? data?.continueWork ?? null),
    };
  },
};

export function coverUrl(workId, size = "thumb", revision) {
  const params = new URLSearchParams({ size });
  if (revision) params.set("v", String(revision));
  return `${API_PREFIX}/works/${encodeURIComponent(String(workId))}/cover?${params.toString()}`;
}

export function pageUrl(workId, index, revision) {
  const suffix = revision ? `?v=${encodeURIComponent(String(revision))}` : "";
  return `${API_PREFIX}/works/${encodeURIComponent(String(workId))}/pages/${encodeURIComponent(String(index))}${suffix}`;
}

export function chapterUrl(workId, index) {
  return `${API_PREFIX}/works/${encodeURIComponent(String(workId))}/chapters/${encodeURIComponent(String(index))}`;
}

/** `{ liked, likedAt }` from `GET/PUT/DELETE /api/v1/works/{id}/like`. */
function normalizeLikeState(raw) {
  const src = raw && typeof raw === "object" ? raw : {};
  const likedAt = src.liked_at ?? src.likedAt ?? null;
  return {
    liked: Boolean(src.liked ?? src.is_liked ?? likedAt != null),
    likedAt: likedAt === null || likedAt === undefined ? null : Number(likedAt),
  };
}

export const likes = {
  /** GET /api/v1/likes — works the calling account liked and can still read, newest first. */
  async list(params = {}, options = {}) {
    const { limit = 200, signal } = params;
    const data = await requestData("/likes", { ...options, signal: signal ?? options.signal, query: { limit } });
    return pickList(data, ["items", "works", "likes"]).map(normalizeWork).filter(Boolean);
  },
};

export const works = {
  /** GET /api/v1/works — keyset paginated catalog list. */
  async list(params = {}, options = {}) {
    const { libraryId, mediaType, tag, status, sort, cursor, limit, q, signal } = params;
    const querySort = sort === "recent" ? "updated" : sort;
    const data = await requestData("/works", {
      ...options,
      signal: signal ?? options.signal,
      query: { library_id: libraryId, media_type: mediaType, tag, status, sort: querySort, cursor, limit, q },
    });
    const items = pickList(data, ["works", "items"]);
    return {
      works: items.map(normalizeWork).filter(Boolean),
      nextCursor: data?.next_cursor ?? data?.nextCursor ?? null,
      total: data?.total ?? null,
    };
  },

  /** GET /api/v1/works/{id} — metadata, chapters, cover palette, progress. */
  async get(workId, options = {}) {
    const data = await requestData(`/works/${encodeURIComponent(String(workId))}`, options);
    return normalizeWork(data?.work ?? data?.data ?? data);
  },

  /** GET chapter — sanitized HTML or `{ html | body }` JSON (TextCache accepts both). */
  async chapter(workId, idx, options = {}) {
    const { data, etag, status } = await request(chapterUrl(workId, idx), {
      ...options,
      headers: { Accept: "text/html, application/json;q=0.9, text/plain;q=0.8", ...(options.headers ?? {}) },
    });
    return { data, etag, status };
  },

  coverUrl, pageUrl,

  /** GET /api/v1/works/{id}/like — whether the calling account likes this work. */
  async likeStatus(workId, opts = {}) {
    const data = await requestData(`/works/${enc(workId)}/like`, opts);
    return normalizeLikeState(data);
  },

  /** PUT /api/v1/works/{id}/like — idempotently like a work. */
  async like(workId, opts = {}) {
    const data = await requestData(`/works/${enc(workId)}/like`, { ...opts, method: "PUT", body: {} });
    return normalizeLikeState(data);
  },

  /** DELETE /api/v1/works/{id}/like — idempotently remove a like. */
  async unlike(workId, opts = {}) {
    const data = await requestData(`/works/${enc(workId)}/like`, { ...opts, method: "DELETE" });
    return normalizeLikeState(data);
  },

  translate: (workId, payload = {}, opts = {}) => post(`/works/${enc(workId)}/translate`, payload, opts),
  cancelTranslation: (workId, opts = {}) => del(`/works/${enc(workId)}/translate`, opts),
  translateChapter: (workId, idx, payload = {}, opts = {}) => post(`/works/${enc(workId)}/chapters/${enc(idx)}/translate`, payload, opts),
  cancelChapterTranslation: (workId, idx, opts = {}) => del(`/works/${enc(workId)}/chapters/${enc(idx)}/translate`, opts),
};

export const progress = {
  /** PUT /api/v1/progress/{work_id} — WAL commit, zero fsync (batched). */
  async put(workId, payload, options = {}) {
    return requestData(`/progress/${encodeURIComponent(String(workId))}`, {
      ...options,
      method: "PUT",
      body: payload,
      keepalive: true,
    });
  },

  /** DELETE /api/v1/progress/{work_id} — clear progress / mark unread. */
  async clear(workId, options = {}) {
    return requestData(`/progress/${encodeURIComponent(String(workId))}`, {
      ...options,
      method: "DELETE",
    });
  },

  /** GET /api/v1/progress/{work_id} — `{ progress }` or `null` when never read. */
  async get(workId, options = {}) {
    const data = await requestData(`/progress/${encodeURIComponent(String(workId))}`, options);
    return data?.progress ?? null;
  },
};

export const bookmarks = {
  list: async (opts = {}) => pickList(await requestData("/bookmarks", opts), ["bookmarks", "items"]),
  create: (payload, opts = {}) => post("/bookmarks", payload, opts),
  remove: (id, opts = {}) => del(`/bookmarks/${enc(id)}`, opts),
};

export const collections = {
  list: async (opts = {}) => pickList(await requestData("/collections", opts), ["collections", "items"]),
  async get(id, opts = {}) {
    const data = await requestData(`/collections/${enc(id)}`, opts);
    if (data && typeof data === "object" && data.collection && typeof data.collection === "object") {
      return {
        ...data.collection,
        works: Array.isArray(data.works) ? data.works : data.collection.works,
        items: Array.isArray(data.items) ? data.items : data.collection.items,
      };
    }
    return data;
  },
  create: (payload, opts = {}) => post("/collections", payload, opts),
  patch: (id, payload, opts = {}) => patch(`/collections/${enc(id)}`, payload, opts),
  remove: (id, opts = {}) => del(`/collections/${enc(id)}`, opts),
};

export const history = {
  list: (params = {}, opts = {}) => requestData("/history", { ...opts, query: { limit: params.limit } }),
  async continueReading(params = {}, opts = {}) {
    const data = await requestData("/history/continue", { ...opts, query: { limit: params.limit, library_id: params.libraryId } });
    return {
      works: pickList(data, ["works", "items"]).map(normalizeWork).filter(Boolean),
    };
  },
  clear: (opts = {}) => del("/history", opts),
  remove: (workId, opts = {}) => del(`/history/${enc(workId)}`, opts),
};

export const prefs = {
  patch: (body, opts = {}) => patch("/prefs", body, opts),
};

function normalizeSearchHit(raw) {
  if (!raw || typeof raw !== "object") return null;
  const ao3WorkId = raw.ao3_work_id ?? raw.ao3WorkId ?? null;
  const seriesId = raw.series_id ?? raw.seriesId ?? null;
  const rawKind = String(raw.kind ?? "").toLowerCase();
  const kind = rawKind === "series" || rawKind === "ao3" || rawKind === "work"
    ? rawKind
    : ao3WorkId ? "ao3" : (seriesId && raw.work_id == null && raw.id == null ? "series" : "work");
  const base = normalizeWork(raw) ?? {
    id: String(raw.id ?? seriesId ?? ao3WorkId ?? ""),
    title: String(raw.title ?? "Untitled"),
    author: raw.author ?? (Array.isArray(raw.authors) ? raw.authors.join(", ") : null),
    mediaType: String(raw.media_type ?? raw.mediaType ?? (kind === "ao3" ? "novel" : "book")),
    format: String(raw.format ?? ""),
    coverUrl: raw.cover_url ?? raw.coverUrl ?? null,
    updatedAt: raw.updated_at ?? raw.updatedAt ?? null,
  };
  if (!base.id) return null;
  return {
    ...base,
    kind,
    seriesId: seriesId != null ? String(seriesId) : (kind === "series" ? base.id : null),
    ao3WorkId: ao3WorkId != null ? String(ao3WorkId) : (kind === "ao3" ? base.id : null),
    fandoms: Array.isArray(raw.fandoms) ? raw.fandoms.map(String).filter(Boolean) : [],
    workCount: Number(raw.work_count ?? raw.workCount ?? 0) || 0,
    rating: raw.rating ?? null,
    wordCount: Number(raw.word_count ?? raw.wordCount ?? 0) || 0,
  };
}

export const search = {
  /** GET /api/v1/search?q=&engine=&limit=&scope= — hybrid nucleo + FTS5 + AO3. */
  async query(q, params = {}, options = {}) {
    const { limit = 20, engine, scope } = params;
    const data = await requestData("/search", {
      ...options,
      query: { q, engine, limit, scope },
    });
    const list = Array.isArray(data) ? data : pickList(data, ["results", "works", "items", "hits"]);
    const base = normalizeSearchResults(data);
    return {
      ...base,
      results: list.map(normalizeSearchHit).filter(Boolean),
    };
  },
};
