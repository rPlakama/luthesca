/**
 * Luthesca — reading-progress transport for the reflowable reader.
 *
 * Extracted from `reader_novel.js` to keep the orchestrator under the project's
 * 800-LOC modularity ceiling. Owns the debounced `PUT /api/v1/progress/{work}`
 * writes, the dedupe/throttle guard, the offline queue fallback and the
 * `pagehide`/`visibilitychange` `sendBeacon` flush (CSRF via query token).
 *
 * Functions take the live reader instance; no timers/DOM beyond the reader's
 * own `timers`, `opts`, `cache` and status callbacks.
 */

import { CSRF_HEADER, TIMINGS } from "./reader_novel_config.js";

/** Stable content key used to skip duplicate writes. */
export function progressKey(payload) {
  if (!payload) return "";
  return `${payload.chapter_idx}|${payload.page_idx}|${payload.block_idx}|${payload.char_offset}|${payload.pct}|${payload.completed}`;
}

/** Minimum spacing between successful progress writes while reading (ms). */
const SAVE_MIN_INTERVAL_MS = 3000;

/**
 * Schedules a throttled progress save unless the reader is restoring/disposed.
 *
 * Scroll/page-turn handlers only mark the position dirty; the write happens at
 * most every [`SAVE_MIN_INTERVAL_MS`] (and never sooner than the debounce) so a
 * chatty reader cannot amplify server writes. Deliberate navigation and unload
 * flush immediately through `flushReaderBeacon`/`saveReaderProgress`.
 */
export function queueReaderProgress(reader) {
  if (!reader.ready || reader.restoring || reader.disposed) return;
  clearTimeout(reader.timers.progress);
  const elapsed = Date.now() - (reader.lastSaveAt ?? 0);
  const delay = Math.max(TIMINGS.progress, SAVE_MIN_INTERVAL_MS - elapsed);
  reader.timers.progress = setTimeout(() => {
    reader.timers.progress = 0;
    void saveReaderProgress(reader);
  }, delay);
}

/** Persists the current anchor once (deduped), falling back to the offline queue. */
export async function saveReaderProgress(reader) {
  const payload = reader.currentPayload();
  if (!payload) return;
  const key = progressKey(payload);
  reader.lastPayload = payload;
  if (key === reader.lastSavedKey) return;
  reader.lastSavedKey = key;
  reader.lastSaveAt = Date.now();
  reader.onProgress?.(payload);
  try {
    await putReaderProgress(reader, payload);
    reader.setStatus("");
  } catch (error) {
    if (reader.cache && reader.accountId) {
      try {
        await reader.cache.enqueueProgress({ accountId: reader.accountId, workId: reader.opts.workId, payload });
        reader.setStatus("Offline — reading progress queued locally.");
        return;
      } catch { /* fall through */ }
    }
    console.info("[novel] progress save failed:", error?.message ?? error);
    reader.setStatus("Reading progress could not be saved.", { error: true });
  }
}

/** Flushes the latest anchor through `sendBeacon` (pagehide/route destroy). */
export function flushReaderBeacon(reader) {
  const payload = reader.currentPayload() ?? reader.lastPayload;
  if (!payload) return;
  reader.lastPayload = payload;
  reader.onProgress?.(payload);
  sendReaderBeacon(reader, payload);
}

/** `PUT /api/v1/progress/{work}` with the session CSRF header. */
export async function putReaderProgress(reader, payload, workId = reader.opts.workId) {
  if (!reader.opts.fetch) throw new Error("fetch is unavailable");
  const headers = { "Content-Type": "application/json", Accept: "application/json" };
  if (reader.opts.csrfToken) headers[CSRF_HEADER] = reader.opts.csrfToken;
  const response = await reader.opts.fetch(`${reader.apiBase}/progress/${encodeURIComponent(workId)}`, {
    method: "PUT", headers, body: JSON.stringify(payload), credentials: "same-origin", keepalive: true,
  });
  if (!response || response.ok === false) throw new Error(`progress HTTP ${response?.status ?? "error"}`);
  return response;
}

/** Fire-and-forget beacon (CSRF cannot ride headers on `sendBeacon`). */
export function sendReaderBeacon(reader, payload) {
  if (!payload) return;
  const token = reader.opts.csrfToken;
  const query = token ? `?csrf_token=${encodeURIComponent(token)}` : "";
  const url = `${reader.apiBase}/progress/${encodeURIComponent(reader.opts.workId)}${query}`;
  const body = JSON.stringify(payload);
  try {
    if (typeof navigator !== "undefined" && typeof navigator.sendBeacon === "function"
      && navigator.sendBeacon(url, new Blob([body], { type: "application/json" }))) return;
  } catch { /* fall through */ }
  try {
    const headers = { "Content-Type": "application/json" };
    if (reader.opts.csrfToken) headers[CSRF_HEADER] = reader.opts.csrfToken;
    void reader.opts.fetch?.(url, { method: "PUT", headers, body, credentials: "same-origin", keepalive: true });
  } catch { /* best effort on unload */ }
}
