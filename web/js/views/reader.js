/**
 * Luthesca — `/reader/:id` shell route (T4.3) mounting the M5 engines.
 *
 * Branching follows `work.render_pipeline`:
 *   - `"pages"`   → `web/js/reader_manga.js`  (`mountMangaReader`, T5.2):
 *                   OffscreenCanvas worker, ring prefetcher, zoom/pan, RTL,
 *                   spread pairing, night LUT and progress PUT/beacon;
 *   - `"text"`    → `web/js/reader_novel.js`  (`mountNovelReader`, T5.3):
 *                   deterministic block anchors, continuous/paginated modes,
 *                   in-chapter search, reading presets, TextCache hook
 *                   (`[N+1, N+2]` prefetch + offline) and debounced progress.
 *
 * This module owns only the route shell: `GET /works/{id}`, the correct
 * pipeline branch, the mount host, `ctx.signal`/`destroy()` lifecycle, the
 * `?chapter=` ↔ `history.replaceState` sync and a readable error boundary.
 * Both engines are dynamically imported so the initial shell payload stays
 * small and the other pipeline's code is never parsed for a given book.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { readerModeFromPrefs } from "../reader_novel_config.js";
import { clear, errorState, h } from "./ui.js";

const API_BASE = "/api/v1";

/**
 * `mountNovelReader` fetches chapters itself for the network fallback path and
 * expects a top-level `html`/`body` field, while the Axum handler returns
 * `{"chapter":{"html":…}}`. Rewrite the envelope (preserving ETag/status) so
 * the T5.3 reader works against the real server as well as the fixture.
 */
async function chapterFetch(url, init) {
  const response = await fetch(url, init);
  if (!response || !response.ok || response.status === 304) return response;
  const contentType = response.headers?.get?.("content-type") ?? "";
  if (!/json/i.test(contentType) || !/\/chapters\//.test(String(url))) return response;
  try {
    const payload = await response.clone().json();
    const chapter = payload?.chapter;
    const html = chapter?.html ?? payload?.html ?? payload?.body;
    if (typeof html !== "string") return response;
    const headers = new Headers(response.headers);
    headers.set("content-type", "application/json; charset=utf-8");
    return new Response(JSON.stringify({ html, title: chapter?.title ?? null }), {
      status: response.status,
      statusText: response.statusText,
      headers,
    });
  } catch {
    return response;
  }
}

function idempotentDispose(handle) {
  let disposed = false;
  return () => {
    if (disposed) return;
    disposed = true;
    try {
      handle?.destroy?.();
    } catch (error) {
      console.info("[reader] destroy failed:", error?.message ?? error);
    }
  };
}

/** Render the reader route; resolves a dispose function (idempotent). */
export async function renderReader(ctx) {
  clear(ctx.root);
  const workId = ctx.params.id;
  const view = h("div", { class: "view reader-view" });
  ctx.root.append(view);
  ctx.setTitle("Reader");

  let work = null;
  try {
    work = await api.works.get(workId, { signal: ctx.signal });
  } catch (error) {
    view.append(errorState({
      title: "Could not open this book",
      text: errorText(error),
      onRetry: () => ctx.rerender(),
    }));
    return () => {};
  }
  if (!work || !work.id) {
    view.append(errorState({ title: "Book not found", text: "The requested title is not in your libraries." }));
    return () => {};
  }
  ctx.setTitle(work.title);

  const pipeline = work.renderPipeline === "pages" ? "pages" : "text";
  document.documentElement.dataset.readerPipeline = pipeline;
  try {
    return pipeline === "pages"
      ? await mountPagesReader(ctx, view, work)
      : await mountTextReader(ctx, view, work);
  } catch (error) {
    console.info(`[reader] ${pipeline} engine mount failed:`, error?.message ?? error);
    view.append(errorState({
      title: "Reader engine unavailable",
      text: error?.message ? String(error.message) : String(error),
      onRetry: () => ctx.rerender(),
    }));
    return () => {};
  }
}

/** T5.2 fixed-page engine mount. */
async function mountPagesReader(ctx, view, work) {
  const { mountMangaReader } = await import("../reader_manga.js");
  const root = h("div", { class: "reader-mount reader-mount--pages", attrs: { "data-reader": "pages" } });
  view.append(root);
  const requestedPage = ctx.query.page !== undefined && ctx.query.page !== ""
    ? Math.max(0, Number(ctx.query.page) || 0)
    : (work.progress?.pageIdx ?? 0);
  const handle = await mountMangaReader({
    root,
    apiBase: API_BASE,
    workId: work.id,
    work,
    initialPage: requestedPage,
    mode: "single",
    direction: work.format === "pdf" ? "ltr" : "rtl",
    coverAlone: true,
    signal: ctx.signal,
  });
  const dispose = idempotentDispose(handle);
  ctx.onDispose(dispose);
  return dispose;
}

/** T5.3 reflowable engine mount. */
async function mountTextReader(ctx, view, work) {
  const { mountNovelReader } = await import("../reader_novel.js");
  const requestedChapter = Math.max(1, Number(ctx.query.chapter ?? work.progress?.chapterIdx ?? 1) || 1);
  const initialAnchor = parseAnchorParam(ctx.query.anchor);
  const root = h("div", { class: "reader-mount reader-mount--text", attrs: { "data-reader": "text" } });
  view.append(root);
  const handle = await mountNovelReader({
    root,
    apiBase: API_BASE,
    workId: work.id,
    chapterIdx: requestedChapter,
    // F5: restore the persisted continuous/paginated preference instead of
    // always starting in the engine's "continuous" default.
    mode: readerModeFromPrefs(ctx.account?.prefs),
    accountId: ctx.account?.id ?? null,
    cache: ctx.cache ?? undefined,
    csrfToken: ctx.api?.getCsrfToken?.() ?? undefined,
    work,
    prefs: ctx.account?.prefs ?? null,
    progress: work.progress,
    initialAnchor,
    signal: ctx.signal,
    fetch: chapterFetch,
    onPrefs: (patch) => {
      if (ctx.account && patch && typeof patch === "object") {
        ctx.account.prefs = {
          ...(ctx.account.prefs ?? {}),
          ...patch,
          reader: { ...(ctx.account.prefs?.reader ?? {}), ...(patch.reader ?? {}) },
        };
      }
    },
    onChapter: (chapterIdx) => {
      try {
        history.replaceState({}, "", `/reader/${encodeURIComponent(work.id)}?chapter=${chapterIdx}`);
      } catch {
        /* history is unavailable in exotic embeds — the reader still works */
      }
    },
    onBack: () => ctx.navigate(`/works/${encodeURIComponent(work.id)}`),
  });
  const dispose = idempotentDispose(handle);
  ctx.onDispose(dispose);
  return dispose;
}

/** Parses the shareable in-chapter anchor query (`anchor=<block>:<char>`). */
function parseAnchorParam(raw) {
  if (typeof raw !== "string" || raw.trim() === "") return null;
  const match = raw.trim().match(/^(\d+)(?::(\d+))?$/);
  if (!match) return null;
  return { blockIdx: Number(match[1]), charOffset: Number(match[2] ?? 0) };
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 404) return "This title is not in your permitted libraries.";
  if (error.status === 403) return "You do not have access to this library.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}

export default renderReader;
