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

/** One-shot state preserved when auto-advancing between series chapters/works. */
let pendingPagesHandoff = null;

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

  const isPdf = work.format === "pdf";
  const wantPages = ctx.query.view === "pages"
    || (!isPdf && work.renderPipeline === "pages")
    || (isPdf && work.mediaType === "manga" && ctx.query.view !== "text");
  const pipeline = wantPages ? "pages" : "text";
  if (isPdf && pipeline === "text" && (!work.chapters || work.chapters.length === 0)) {
    const pdfChapters = Math.max(1, Math.ceil((Number(work.pageCount) || 1) / 15));
    work = {
      ...work,
      chapterCount: pdfChapters,
      chapters: Array.from({ length: pdfChapters }, (_, i) => ({
        idx: i + 1,
        title: `Pages ${i * 15 + 1}–${Math.min((i + 1) * 15, Number(work.pageCount) || 1)}`,
        wordCount: 1000,
      })),
    };
  }
  document.documentElement.dataset.readerPipeline = pipeline;
  try {
    const dispose = pipeline === "pages"
      ? await mountPagesReader(ctx, view, work)
      : await mountTextReader(ctx, view, work);
    if (isPdf) {
      const altView = pipeline === "pages" ? "text" : "pages";
      const toggle = h("button", {
        class: "button button--tonal reader-pdf-switch",
        type: "button",
        text: pipeline === "pages" ? "Reflowable text" : "Fixed pages",
        attrs: { "aria-label": pipeline === "pages" ? "Switch PDF to reflowable text reader" : "Switch PDF to fixed-page reader" },
        on: { click: () => ctx.navigate(`/reader/${encodeURIComponent(work.id)}?view=${altView}`) },
      });
      view.append(toggle);
    }
    return dispose;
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
  const handoff = pendingPagesHandoff && String(pendingPagesHandoff.workId) === String(work.id)
    ? pendingPagesHandoff
    : null;
  pendingPagesHandoff = null;
  const requestedPage = ctx.query.page !== undefined && ctx.query.page !== ""
    ? Math.max(0, Number(ctx.query.page) || 0)
    : (work.progress?.pageIdx ?? 0);
  const mountFn = work.format === "pdf"
    ? (await import("../reader_pdf.js")).mountPdfReader
    : mountMangaReader;
  const handle = await mountFn({
    root,
    apiBase: API_BASE,
    workId: work.id,
    work,
    initialPage: requestedPage,
    mode: handoff?.mode ?? "single",
    direction: handoff?.direction ?? (work.format === "pdf" ? "ltr" : "rtl"),
    coverAlone: handoff?.coverAlone ?? true,
    night: handoff?.night ?? false,
    signal: ctx.signal,
    onNavigateWork: (targetWorkId, state = {}) => {
      if (!targetWorkId) return;
      pendingPagesHandoff = {
        workId: String(targetWorkId),
        mode: state.mode,
        direction: state.direction,
        coverAlone: state.coverAlone,
        night: state.night,
      };
      ctx.navigate(`/reader/${encodeURIComponent(String(targetWorkId))}?page=0`);
    },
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
    fetch: (...args) => fetch(...args),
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
