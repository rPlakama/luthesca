/**
 * Luthesca fixture — local Continue reading route (test-only).
 *
 * Mirrors `GET /api/v1/history/continue` from
 * `crates/luthesca-server/src/server/user_state/history.rs`: ACL-scoped,
 * deduplicated per series/work, newest session first, completed standalone
 * works omitted, and optional `?library_id=` narrowed to one readable enabled
 * library (`403 forbidden` otherwise). Never ships, no npm dependencies.
 */

import { errorJson, isPermitted, json, workListItem } from "./e2e-fixture-support.mjs";

export function handleHistoryContinueRoute({ requestUrl, response, state, account, finish }) {
  const limit = Math.min(200, Math.max(1, Number(requestUrl.searchParams.get("limit") ?? 12) || 12));
  const libraryId = String(requestUrl.searchParams.get("library_id") ?? "").trim();
  if (libraryId) {
    const readable = state.libraries.some((library) =>
      library.id === libraryId && library.enabled !== 0 && library.enabled !== false
      && (account.role === "admin" || (account.library_ids ?? []).includes(libraryId)));
    if (!readable) {
      errorJson(response, 403, "forbidden", "Library is not readable");
      finish(403);
      return true;
    }
  }
  const seen = new Set();
  const works = state.history
    .filter((entry) => entry.account_id === account.id)
    .sort((left, right) => (right.opened_at ?? 0) - (left.opened_at ?? 0))
    .map((entry) => state.works.find((candidate) => candidate.id === entry.work_id))
    .filter((work) => work && isPermitted(account, work, state))
    .filter((work) => !libraryId || work.library_id === libraryId)
    .filter((work) => {
      const key = work.series_id ?? work.id;
      if (seen.has(key)) return false;
      seen.add(key);
      return !work.progress?.completed;
    })
    .slice(0, limit)
    .map((work) => workListItem(work, account));
  json(response, 200, { works });
  finish(200);
  return true;
}
