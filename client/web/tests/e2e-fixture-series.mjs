/**
 * Luthesca W2 — series browser fixture data + API routes (test-only).
 *
 * Mirrors the real `GET /api/v1/series` + `GET /api/v1/series/{id}` contract
 * from `crates/luthesca-server/src/server/catalog/series.rs`:
 *   - list: only series with >=1 visible work for the account, visible-only
 *     `work_count`, cover = lowest-series-order visible work with a cover,
 *     distinct `media_types`/`formats`, numeric keyset cursor (fixture style,
 *     same as `/works`);
 *   - detail: series row + summary + ordered works page (`series_order` NULLS
 *     LAST, then title, then id), numeric cursor, `404 not_found` for unknown
 *     or account-invisible series.
 *
 * Extracted from `e2e-fixture.mjs`/`e2e-fixture-support.mjs` to respect the
 * <800 LOC file ceiling. Never ships, no npm dependencies.
 */

import { errorJson, isPermitted, json, workListItem } from "./e2e-fixture-support.mjs";

/** Canonical series metadata for the derived fixture rows. */
export const SERIES_SEED = {
  "series-lantern": {
    title: "The Lantern Sea Cycle",
    sortTitle: "lantern sea cycle",
    author: "R. Ayama",
    summary: "A lighthouse keeper charts a sea that only exists between dusk and dawn.",
    libraryId: "lib-manga",
  },
  "series-tide": {
    title: "Tide of Small Gods",
    sortTitle: "tide of small gods",
    author: "L. Chen",
    summary: "Five volumes of shoreline mythology, one small god per volume.",
    libraryId: "lib-manga",
  },
  "series-hollow": {
    title: "The Hollow Fleet",
    sortTitle: "hollow fleet",
    author: "M. Ferreira",
    summary: "Novels about a ghost armada that sails between libraries.",
    libraryId: "lib-novels",
  },
};

const NULLS_LAST = 1e18;

function orderOf(work) {
  const order = Number(work.series_order);
  return Number.isFinite(order) ? order : NULLS_LAST;
}

function compareWorks(left, right) {
  return orderOf(left) - orderOf(right)
    || String(left.title).localeCompare(String(right.title))
    || String(left.id).localeCompare(String(right.id));
}

/** Groups the visible works of `state.works` into seeded series rows. */
function visibleSeries(state, account) {
  const groups = new Map();
  for (const work of state.works) {
    const seed = work.series_id ? SERIES_SEED[work.series_id] : null;
    if (!seed || !isPermitted(account, work, state)) continue;
    let group = groups.get(work.series_id);
    if (!group) {
      group = {
        id: work.series_id,
        libraryId: seed.libraryId,
        title: seed.title,
        sortTitle: seed.sortTitle ?? seed.title.toLowerCase(),
        author: seed.author ?? null,
        summary: seed.summary ?? null,
        updatedAt: 0,
        works: [],
      };
      groups.set(work.series_id, group);
    }
    group.works.push(work);
    group.updatedAt = Math.max(group.updatedAt, Number(work.updated_at) || 0);
  }
  return [...groups.values()];
}

/** Visible-only list projection (camel/snake tolerance handled by the client). */
function seriesSummary(series) {
  const ordered = series.works.slice().sort(compareWorks);
  const cover = ordered[0] ?? null;
  const mediaTypes = [...new Set(series.works.map((work) => work.media_type))].sort();
  const formats = [...new Set(series.works.map((work) => work.format))].sort();
  return {
    id: series.id,
    library_id: series.libraryId,
    title: series.title,
    author: series.author,
    summary: series.summary,
    work_count: series.works.length,
    cover_work_id: cover ? cover.id : null,
    cover_url: cover ? `/api/v1/works/${cover.id}/cover?size=thumb` : null,
    media_types: mediaTypes,
    formats,
    updated_at: series.updatedAt,
  };
}

function parsePage(requestUrl) {
  const query = requestUrl.searchParams;
  const limit = Math.min(100, Math.max(1, Number(query.get("limit") ?? 60) || 60));
  const cursor = Math.max(0, Number(query.get("cursor") ?? 0) || 0);
  return { limit, cursor, query };
}

/**
 * Handles `/api/v1/series` and `/api/v1/series/{id}`. Returns `true` when the
 * request was answered (the caller is inside the authenticated section).
 */
export function handleSeriesRoutes({ request, response, pathOnly, requestUrl, state, account, finish }) {
  if (pathOnly === "/api/v1/series" && request.method === "GET") {
    const { limit, cursor } = parsePage(requestUrl);
    const rows = visibleSeries(state, account)
      .map(seriesSummary)
      .sort((left, right) => {
        const leftSeed = SERIES_SEED[left.id];
        const rightSeed = SERIES_SEED[right.id];
        const bySortTitle = String(leftSeed?.sortTitle ?? left.title).localeCompare(
          String(rightSeed?.sortTitle ?? right.title),
        );
        return bySortTitle || String(left.id).localeCompare(String(right.id));
      });
    const page = rows.slice(cursor, cursor + limit);
    json(response, 200, {
      items: page,
      next_cursor: cursor + limit < rows.length ? String(cursor + limit) : null,
    });
    finish(200);
    return true;
  }

  const match = pathOnly.match(/^\/api\/v1\/series\/([^/]+)$/);
  if (match && request.method === "GET") {
    const id = decodeURIComponent(match[1]);
    const series = visibleSeries(state, account).find((entry) => entry.id === id);
    if (!series) {
      errorJson(response, 404, "not_found", "Series not found");
      finish(404);
      return true;
    }
    const { limit, cursor } = parsePage(requestUrl);
    const ordered = series.works.slice().sort(compareWorks);
    const page = ordered.slice(cursor, cursor + limit);
    json(response, 200, {
      series: seriesSummary(series),
      works: page.map((work) => workListItem(work, account)),
      next_cursor: cursor + limit < ordered.length ? String(cursor + limit) : null,
    });
    finish(200);
    return true;
  }
  return false;
}
