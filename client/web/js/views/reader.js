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
import { openTranslateSettingsDialog } from "./ao3_translate.js";
import { badge, button, clear, errorState, h, progressLinear } from "./ui.js";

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
  const requestedPage = handoff?.initialPage === "last" || ctx.query.page === "last"
    ? "last"
    : (ctx.query.page !== undefined && ctx.query.page !== ""
      ? Math.max(0, Number(ctx.query.page) || 0)
      : (work.progress?.pageIdx ?? 0));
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
      const targetPage = state.fromEnd ? "last" : 0;
      pendingPagesHandoff = {
        workId: String(targetWorkId),
        mode: state.mode,
        direction: state.direction,
        coverAlone: state.coverAlone,
        night: state.night,
        initialPage: targetPage,
      };
      ctx.navigate(`/reader/${encodeURIComponent(String(targetWorkId))}?page=${targetPage}`);
    },
  });
  const dispose = idempotentDispose(handle);
  ctx.onDispose(dispose);
  return dispose;
}

/** T5.3 reflowable engine mount with optional non-LLM translation overlay. */
async function mountTextReader(ctx, view, work) {
  const { mountNovelReader } = await import("../reader_novel.js");
  const initialPosition = String(ctx.query?.pos ?? "").toLowerCase() === "end" ? "end" : "start";
  let currentChapter = ctx.query.chapter === "last"
    ? Math.max(1, Number(work.chapterCount ?? work.chapters?.length ?? 1) || 1)
    : Math.max(1, Number(ctx.query.chapter ?? work.progress?.chapterIdx ?? 1) || 1);
  const initialAnchor = parseAnchorParam(ctx.query.anchor);
  const preferOriginal = String(ctx.query?.lang ?? "").toLowerCase() === "original";
  const translationAllowed = Boolean(ctx.features?.ao3TranslationEnabled);
  const localCacheId = `local:${work.id}`;
  const neighbors = await fetch(`${API_BASE}/works/${encodeURIComponent(String(work.id))}/neighbors`, {
    credentials: "same-origin",
    signal: ctx.signal,
  }).then((r) => (r.ok ? r.json() : null)).catch(() => null);

  let showTranslated = !preferOriginal && Boolean(
    work.translation?.translatedChapters?.includes(currentChapter)
    || work.translation?.title
    || work.translation?.summaryHtml,
  );
  let userChoseLang = preferOriginal;
  let translationJob = null;
  let handle = null;
  let mountSeq = 0;
  let disposed = false;
  const chapterMeta = new Map();

  const trBanner = h("div", { class: "ao3-tr-banner", attrs: { role: "status" }, hidden: true });
  const root = h("div", { class: "reader-mount reader-mount--text", attrs: { "data-reader": "text" } });
  if (translationAllowed || work.translation) view.append(trBanner);
  view.append(root);

  function syncTranslationBanner() {
    clear(trBanner);
    const meta = chapterMeta.get(currentChapter);
    const hasTr = Boolean(meta?.translatedHtml);
    const isRunning = translationJob?.status === "running" || translationJob?.status === "queued";

    if (isRunning) {
      const chunkText = translationJob.totalChunks
        ? ` (${translationJob.completedChunks}/${translationJob.totalChunks} blocks)`
        : "";
      trBanner.hidden = false;
      trBanner.append(
        h("div", { class: "ao3-tr-banner__progress" },
          h("span", { text: `Translating chapter ${currentChapter}${chunkText}…` }),
          progressLinear(translationJob.pct, "Translation progress"),
        ),
        button("Cancel", {
          variant: "outlined",
          icon: "close",
          onClick: async () => {
            try {
              await api.works.cancelChapterTranslation(work.id, currentChapter);
              translationJob = null;
              ctx.shell.notify("Translation cancelled");
              syncTranslationBanner();
            } catch (error) {
              ctx.shell.reportError(error, "Could not cancel translation");
            }
          },
        }),
      );
      return;
    }

    if (showTranslated && hasTr) {
      const lang = meta.translationLang || work.translation?.targetLang || "translated";
      trBanner.hidden = false;
      trBanner.setAttribute("lang", lang);
      trBanner.append(
        h("div", { class: "ao3-tr-banner__info" },
          badge(`Machine translation · ${lang}`, "warn"),
        ),
        h("div", { class: "ao3-actions-row" },
          button("Original", {
            variant: "outlined",
            icon: "switch",
            onClick: () => void toggleTranslation(false),
          }),
          translationAllowed
            ? button("Settings", {
              variant: "text",
              icon: "settings",
              onClick: () => openTranslateSettingsDialog(ctx),
            })
            : null,
        ),
      );
      return;
    }

    if (translationAllowed) {
      trBanner.hidden = false;
      trBanner.removeAttribute("lang");
      trBanner.append(
        h("div", { class: "ao3-tr-banner__info" },
          hasTr
            ? h("span", { class: "muted", text: "Viewing original language" })
            : h("span", { class: "muted", text: "Machine translation available" }),
        ),
        h("div", { class: "ao3-actions-row" },
          hasTr
            ? button("Show Translated", {
              variant: "tonal",
              icon: "translate",
              onClick: () => void toggleTranslation(true),
            })
            : button("Translate chapter", {
              variant: "tonal",
              icon: "translate",
              onClick: () => void startChapterTranslation(),
            }),
          button("", {
            variant: "text",
            icon: "settings",
            attrs: { "aria-label": "Translation settings" },
            onClick: () => openTranslateSettingsDialog(ctx),
          }),
        ),
      );
      return;
    }

    trBanner.hidden = true;
    trBanner.removeAttribute("lang");
  }

  async function startChapterTranslation() {
    translationJob = { status: "running", pct: 0, completedChunks: 0, totalChunks: 0 };
    syncTranslationBanner();
    try {
      const res = await api.works.translateChapter(work.id, currentChapter, {});
      if (res?.state === "done" || res?.status === "completed") {
        translationJob = null;
        chapterMeta.delete(currentChapter);
        await toggleTranslation(true);
      }
    } catch (error) {
      translationJob = null;
      ctx.shell.reportError(error, "Could not start translation");
      syncTranslationBanner();
    }
  }

  function onSseEvent(event) {
    if (disposed) return;
    const detail = event?.detail;
    if (!detail || detail.type !== "ao3_translation") return;
    const p = detail.payload ?? {};
    if (String(p.work_id ?? p.workId ?? "") !== localCacheId) return;
    const evCh = Number(p.chapter_idx ?? p.chapterIdx ?? 0);
    if (evCh && evCh !== currentChapter) return;
    const status = String(p.status ?? p.state ?? "running").toLowerCase();
    if (status === "completed" || status === "done") {
      translationJob = null;
      chapterMeta.delete(currentChapter);
      ctx.shell.notify(`Chapter ${currentChapter} translation ready`);
      void toggleTranslation(true);
      return;
    }
    if (status === "failed" || status === "error" || status === "cancelled" || status === "canceled") {
      translationJob = null;
      if (status === "failed" || status === "error") {
        ctx.shell.notify(p.error || p.message || "Translation failed", { error: true });
      }
      syncTranslationBanner();
      return;
    }
    const total = Number(p.total_chunks ?? p.totalChunks ?? 0) || 0;
    const done = Number(p.completed_chunks ?? p.completedChunks ?? 0) || 0;
    const pctVal = p.pct !== undefined ? Number(p.pct) : (total > 0 ? Math.round((done / total) * 100) : 0);
    translationJob = {
      status: "running",
      pct: Math.max(0, Math.min(100, pctVal)),
      completedChunks: done,
      totalChunks: total,
    };
    syncTranslationBanner();
  }
  window.addEventListener("luthesca:sse-event", onSseEvent);

  async function localReaderFetch(url, init = {}) {
    const urlStr = String(url ?? "");
    const method = String(init.method ?? "GET").toUpperCase();
    const chMatch = urlStr.match(/\/chapters\/(\d+)/);
    if (method === "GET" && chMatch && (translationAllowed || work.translation)) {
      const idx = Number(chMatch[1]) || 1;
      const response = await fetch(url, { ...init, cache: "no-cache" });
      if (!response.ok) return response;
      const contentType = response.headers.get("content-type") || "";
      if (!contentType.includes("application/json")) return response;
      const json = await response.json();
      const tr = json?.translation ?? null;
      const translatedHtml = tr?.body_html ?? null;
      const translationLang = tr?.target_lang ?? null;
      chapterMeta.set(idx, { translatedHtml, translationLang });
      if (!userChoseLang && translatedHtml) showTranslated = true;
      if (showTranslated && translatedHtml && json?.chapter) {
        json.chapter = { ...json.chapter, html: translatedHtml };
      }
      if (idx === currentChapter) syncTranslationBanner();
      return new Response(JSON.stringify(json), {
        status: response.status,
        headers: { "content-type": "application/json; charset=utf-8" },
      });
    }
    return fetch(url, init);
  }

  async function mountEngine({ chapterIdx = currentChapter, anchor = initialAnchor } = {}) {
    const seq = ++mountSeq; // newest mount owns the handle; older resolves self-destruct
    if (handle) {
      try { handle.destroy(); } catch { /* ignore */ }
      handle = null;
    }
    // Per-mount slot: a superseded mount's destroy() clears only its own
    // detached slot, never the newer reader that now owns `root`.
    const slot = h("div", { class: "reader-mount__slot" });
    root.replaceChildren(slot);
    const next = await mountNovelReader({
      root: slot,
      apiBase: API_BASE,
      workId: work.id,
      chapterIdx,
      // F5: restore the persisted continuous/paginated preference instead of
      // always starting in the engine's "continuous" default.
      mode: readerModeFromPrefs(ctx.account?.prefs),
      accountId: ctx.account?.id ?? null,
      cache: (translationAllowed || work.translation) ? null : (ctx.cache ?? undefined),
      csrfToken: ctx.api?.getCsrfToken?.() ?? undefined,
      work,
      neighbors,
      initialPosition: anchor ? "start" : initialPosition,
      prefs: ctx.account?.prefs ?? null,
      progress: work.progress,
      initialAnchor: anchor,
      signal: ctx.signal,
      fetch: localReaderFetch,
      onNavigateWork: (targetWorkId, { position = "start" } = {}) => {
        if (!targetWorkId) return;
        const langSuffix = preferOriginal ? "&lang=original" : "";
        const targetQuery = position === "end" ? "chapter=last&pos=end" : "chapter=1";
        ctx.navigate(`/reader/${encodeURIComponent(String(targetWorkId))}?${targetQuery}${langSuffix}`);
      },
      onPrefs: (patch) => {
        if (ctx.account && patch && typeof patch === "object") {
          ctx.account.prefs = {
            ...(ctx.account.prefs ?? {}),
            ...patch,
            reader: { ...(ctx.account.prefs?.reader ?? {}), ...(patch.reader ?? {}) },
          };
        }
      },
      onChapter: (nextIdx) => {
        currentChapter = nextIdx;
        translationJob = null;
        try {
          const langSuffix = preferOriginal ? "&lang=original" : "";
          history.replaceState({}, "", `/reader/${encodeURIComponent(work.id)}?chapter=${nextIdx}${langSuffix}`);
        } catch {
          /* history is unavailable in exotic embeds — the reader still works */
        }
        syncTranslationBanner();
      },
      onBack: () => ctx.navigate(`/works/${encodeURIComponent(work.id)}`),
    });
    if (seq !== mountSeq || disposed) { try { next.destroy?.(); } catch { /* superseded */ } return; }
    handle = next;
    syncTranslationBanner();
  }

  async function toggleTranslation(nextTranslated) {
    const anchor = handle?.getAnchor?.() ?? null;
    userChoseLang = true;
    showTranslated = Boolean(nextTranslated);
    await mountEngine({
      chapterIdx: currentChapter,
      anchor: anchor ? { blockIdx: anchor.block_idx ?? 0, charOffset: anchor.char_offset ?? 0 } : null,
    });
  }

  await mountEngine();

  const dispose = () => {
    if (disposed) return;
    disposed = true;
    window.removeEventListener("luthesca:sse-event", onSseEvent);
    try { handle?.destroy?.(); } catch { /* ignore */ }
    handle = null;
  };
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
