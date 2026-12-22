/**
 * Luthesca — Series / Work detail (T4.3 §B.1.4).
 *
 * Stacked layout on Compact (< 840px) and the 38% / 62% split 2-pane layout on
 * Expanded+ — both supplied by T4.2's `.series-layout`, so this view only
 * composes the hero aside (cover, metadata, Continue split button) and the
 * chapter list main pane.
 *
 * Cover-adaptive theming: the server-cached M3 palette (`dark_json` /
 * `light_json`) is applied through the WASM theme engine with the 160ms
 * `PaletteMotion` crossfade; the T4.2 resting palette returns on unmount.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api, normalizeWorkTranslation } from "../api.js";
import { renderSanitizedHtml } from "./ao3_session.js";
import {
  button,
  clear,
  errorState,
  h,
  pct,
  progressLinear,
} from "./ui.js";
import {
  buildChapterRowLink,
  buildRowOverflowMenu,
  createSelectionToolbar,
  isChapterRead,
  isWorkRead,
  setChapterReadBoundary,
  setWorkReadState,
} from "./read_actions.js";
import { applyWorkPalette, paintThemeNow } from "./wasm-client.js";
import { buildHero, chapterSummary } from "./work_detail_hero.js";

export async function renderSeries(ctx) {
  clear(ctx.root);
  const workId = ctx.params.id;
  const view = h("div", { class: "view" });
  ctx.root.append(view);
  const loading = h("div", { class: "page" }, h("p", { class: "muted", text: "Loading title…" }));
  view.append(loading);
  ctx.setTitle("Title");

  let paletteHandle = null;
  let paletteCancel = null;
  let paletteWork = null;
  let swatchRow = null;
  let disposed = false;

  const currentMode = () => (ctx.themeMode?.() === "light" ? "light" : "dark");

  /** Re-paint the cover-adaptive palette for the newly selected mode (U2-1). */
  function applyPaletteMode(mode) {
    if (disposed || !paletteWork) return;
    if (paletteHandle && paletteHandle.mode !== mode) {
      try {
        const theme = paletteHandle.theme;
        if (theme && typeof theme.setMode === "function") {
          theme.setMode(mode, performance.now(), true);
          if (typeof paletteCancel === "function") {
            paletteCancel();
          }
          paletteCancel = null;
          if (typeof paintThemeNow === "function") {
            paletteCancel = paintThemeNow(theme, { animate: true }) || null;
          }
          paletteHandle.mode = mode;
          refreshSwatches(mode);
          return;
        }
      } catch (error) {
        console.info("[series] palette mode switch failed, re-applying:", error?.message ?? error);
      }
      // Fallback: rebuild the engine in the new mode (cached maps: no sampling).
      const previous = paletteHandle;
      paletteHandle = null;
      if (typeof previous.destroy === "function") previous.destroy();
      applyWorkPalette(paletteWork, { mode }).then((handle) => {
        if (disposed) {
          if (handle && typeof handle.destroy === "function") handle.destroy();
          return;
        }
        paletteHandle = handle;
        refreshSwatches(mode);
      }).catch(() => { /* keep the resting palette on failure */ });
      return;
    }
    refreshSwatches(mode);
  }

  function refreshSwatches(mode) {
    if (!swatchRow || !paletteWork) return;
    fillPaletteSwatches(swatchRow, paletteWork.palette, mode);
  }

  const onThemeModeChange = () => applyPaletteMode(currentMode());
  window.addEventListener("luthesca:thememodechange", onThemeModeChange);
  ctx.onDispose(() => {
    disposed = true;
    window.removeEventListener("luthesca:thememodechange", onThemeModeChange);
    if (typeof paletteCancel === "function") paletteCancel();
    paletteCancel = null;
    if (paletteHandle && typeof paletteHandle.destroy === "function") paletteHandle.destroy();
    paletteHandle = null;
  });

  try {
    // W3-W1: fetch the account's like state in parallel with the work detail;
    // a failed like lookup must never block rendering the title (defaults to
    // "not liked" and the toggle still works).
    const [work, likeState] = await Promise.all([
      api.works.get(workId, { signal: ctx.signal }),
      api.works.likeStatus(workId, { signal: ctx.signal })
        .catch(() => ({ liked: false, likedAt: null })),
    ]);
    if (!work) throw new Error("empty response");
    loading.remove();
    paletteWork = work;
    paletteHandle = await applyWorkPalette(work, { mode: currentMode() });
    // A theme switch may have landed while the engine was starting.
    if (paletteHandle && paletteHandle.mode !== currentMode()) applyPaletteMode(currentMode());

    const page = h("div", { class: "page" });
    view.append(page);

    const trState = {
      showTranslatedMeta: true,
      job: null,
      localCacheId: `local:${work.id}`,
      canTranslate: Boolean(
        ctx.features?.ao3TranslationEnabled
        && (work.renderPipeline !== "pages" || work.format === "pdf"),
      ),
      async start(chapterIdx, scope = "first_chapter") {
        trState.job = { status: "running", pct: 0, completedChunks: 0, totalChunks: 0, chapterIdx };
        renderPage();
        try {
          const res = await api.works.translate(work.id, { chapter_idx: chapterIdx, scope });
          if (res?.translation) {
            work.translation = normalizeWorkTranslation(res.translation) ?? work.translation;
            trState.showTranslatedMeta = true;
          }
          const prog = res?.progress;
          if (!prog || prog.state === "done" || prog.status === "completed") {
            trState.job = null;
            ctx.shell.notify("Translation ready");
          } else {
            trState.job = {
              status: "running",
              pct: Number(prog.pct) || 0,
              completedChunks: Number(prog.completed_chunks ?? prog.done_blocks ?? 0) || 0,
              totalChunks: Number(prog.total_chunks ?? prog.total_blocks ?? 0) || 0,
              chapterIdx: Number(prog.chapter_idx ?? chapterIdx) || chapterIdx,
            };
            ctx.shell.notify("Translation queued in background");
          }
          renderPage();
        } catch (error) {
          trState.job = null;
          ctx.shell.reportError(error, "Could not translate this title");
          renderPage();
        }
      },
      async cancel() {
        try {
          await api.works.cancelTranslation(work.id);
          trState.job = null;
          ctx.shell.notify("Translation cancelled");
          renderPage();
        } catch (error) {
          ctx.shell.reportError(error, "Could not cancel translation");
        }
      },
      toggleMeta() {
        trState.showTranslatedMeta = !trState.showTranslatedMeta;
        renderPage();
      },
    };

    const onSseEvent = (event) => {
      if (disposed) return;
      const detail = event?.detail;
      if (!detail || detail.type !== "ao3_translation") return;
      const p = detail.payload ?? {};
      if (String(p.work_id ?? p.workId ?? "") !== trState.localCacheId) return;
      const status = String(p.status ?? p.state ?? "running").toLowerCase();
      if (status === "completed" || status === "done") {
        trState.job = null;
        ctx.shell.notify("Translation ready");
        void api.works.get(work.id, { signal: ctx.signal })
          .then((fresh) => {
            if (disposed || !fresh) return;
            work.translation = fresh.translation ?? work.translation;
            trState.showTranslatedMeta = true;
            renderPage();
          })
          .catch(() => { if (!disposed) renderPage(); });
        return;
      }
      if (status === "failed" || status === "error" || status === "cancelled" || status === "canceled") {
        trState.job = null;
        if (status === "failed" || status === "error") {
          ctx.shell.notify(p.error || p.message || "Translation failed", { error: true });
        }
        renderPage();
        return;
      }
      const total = Number(p.total_chunks ?? p.totalChunks ?? 0) || 0;
      const done = Number(p.completed_chunks ?? p.completedChunks ?? 0) || 0;
      const pctVal = p.pct !== undefined ? Number(p.pct) : (total > 0 ? Math.round((done / total) * 100) : 0);
      trState.job = {
        status: "running",
        pct: Math.max(0, Math.min(100, pctVal)),
        completedChunks: done,
        totalChunks: total,
        chapterIdx: Number(p.chapter_idx ?? p.chapterIdx ?? 1) || 1,
      };
      renderPage();
    };
    window.addEventListener("luthesca:sse-event", onSseEvent);
    ctx.onDispose(() => window.removeEventListener("luthesca:sse-event", onSseEvent));

    function renderPage() {
      clear(page);
      const activeTitle = (trState.showTranslatedMeta && work.translation?.title) || work.title;
      ctx.setTitle(activeTitle);

      if (trState.job?.status === "running") {
        const chunkText = trState.job.totalChunks
          ? ` (${trState.job.completedChunks}/${trState.job.totalChunks} blocks)`
          : "";
        page.append(
          h("div", { class: "ao3-tr-banner", attrs: { role: "status" } },
            h("div", { class: "ao3-tr-banner__progress" },
              h("span", { text: `Translating chapter ${trState.job.chapterIdx}${chunkText}…` }),
              progressLinear(trState.job.pct, "Translation progress"),
            ),
            button("Cancel", { variant: "outlined", icon: "close", onClick: () => void trState.cancel() }),
          ),
        );
      }

      const layout = h("div", { class: "series-layout" });
      const aside = h("aside", {
        class: "series-layout__aside series-layout__aside--sticky",
        attrs: { "aria-label": `About ${activeTitle}` },
      });
      const main = h("section", { class: "series-layout__main", attrs: { "aria-label": `${activeTitle} chapters` } });
      aside.append(buildHero(work, ctx, trState, likeState));
      main.append(buildChapterPane(work, ctx));
      layout.append(aside, main);
      page.append(layout);

      const translatedSummary = trState.showTranslatedMeta && work.translation?.summaryHtml;
      if (translatedSummary || work.summary) {
        const aboutSection = h("section", { class: "section" },
          h("h2", { class: "section__title", text: "About this title" }),
        );
        if (translatedSummary) {
          const body = h("div", {
            class: "muted ao3-prose-snippet",
            attrs: { lang: work.translation?.targetLang || null },
          });
          renderSanitizedHtml(body, translatedSummary);
          aboutSection.append(body);
        } else {
          aboutSection.append(h("p", { class: "muted", text: work.summary }));
        }
        page.append(aboutSection);
      }
      swatchRow = buildPaletteSwatches(work, currentMode());
      if (swatchRow) aside.append(swatchRow);
    }

    renderPage();
  } catch (error) {
    loading.remove();
    view.append(
      errorState({
        title: error?.status === 404 ? "Title not found" : "Could not load this title",
        text: errorText(error),
        onRetry: () => renderSeries(ctx),
      }),
    );
  }

  return () => {
    disposed = true;
    window.removeEventListener("luthesca:thememodechange", onThemeModeChange);
    if (typeof paletteCancel === "function") paletteCancel();
    paletteCancel = null;
    if (paletteHandle) paletteHandle.destroy();
    paletteHandle = null;
  };
}

function buildChapterPane(work, ctx) {
  const pane = h("div", { class: "stack" });
  const header = h("div", { class: "section__header" });
  const chapterInfo = chapterSummary(work);
  const subtitle = h("p", { class: "section__subtitle" });
  header.append(h("h2", { class: "section__title", text: "Chapters" }), subtitle);
  pane.append(header);
  if (!work.chapters || work.chapters.length === 0) {
    subtitle.textContent = "0 total";
    pane.append(h("p", { class: "muted", text: "This title has no chapter index yet. Run a scan to refresh it." }));
    return pane;
  }

  const chapters = work.chapters;
  const selectedIdx = new Set();
  let busy = false;

  const toolbar = createSelectionToolbar({
    ariaLabel: "Chapter reading actions",
    selectAllAriaLabel: "Select all chapters",
    onSelectAll: (checked) => {
      if (checked) for (const ch of chapters) selectedIdx.add(ch.idx);
      else selectedIdx.clear();
      renderChapters();
    },
    onMarkRead: () => void applySelection(true),
    onMarkUnread: () => void applySelection(false),
  });
  pane.append(toolbar.element);

  const list = h("ol", { class: "chapter-list" });
  pane.append(list);

  function syncToolbar() {
    const readCount = chapters.filter((ch) => isChapterRead(work.progress, ch)).length;
    const base = chapterInfo.delta
      ? `${chapterInfo.rows} listed · source index ${chapterInfo.raw}`
      : `${chapterInfo.rows} total`;
    subtitle.textContent = readCount > 0 ? `${base} · ${readCount}/${chapters.length} read` : base;
    toolbar.sync({ totalCount: chapters.length, selectedCount: selectedIdx.size, readCount, busy });
  }

  async function applySelection(markRead) {
    if (busy) return;
    busy = true;
    syncToolbar();
    try {
      if (selectedIdx.size === 0) {
        await setWorkReadState(work, markRead);
        ctx.shell.notify(`Marked “${work.title}” as ${markRead ? "read" : "unread"}`);
      } else {
        const picked = [...selectedIdx].sort((a, b) => a - b);
        const boundary = markRead ? picked[picked.length - 1] : picked[0];
        await setChapterReadBoundary(work, chapters, boundary, { markRead });
        selectedIdx.clear();
        ctx.shell.notify(
          markRead ? `Marked read through Ch. ${boundary}` : `Marked unread from Ch. ${boundary}`,
        );
      }
      ctx.rerender?.();
    } catch (error) {
      ctx.shell.reportError(error, "Could not update chapter progress");
      busy = false;
      syncToolbar();
    }
  }

  function renderChapters() {
    const activeChapter = work.progress?.chapterIdx ?? null;
    const workCompleted = isWorkRead(work);
    const items = chapters.map((chapter, pos) => {
      const chapterRead = isChapterRead(work.progress, chapter);
      const isCurrent = !workCompleted && chapter.idx === activeChapter && !chapterRead;
      const item = h("li", {
        class: `series-work__chapter-item${chapterRead ? " series-work__chapter-item--read" : ""}`,
      });

      const checkbox = h("input", {
        class: "series-work__check",
        type: "checkbox",
        attrs: { "aria-label": `Select ${chapter.title || `Chapter ${chapter.idx}`}` },
      });
      checkbox.checked = selectedIdx.has(chapter.idx);
      checkbox.addEventListener("change", () => {
        if (checkbox.checked) selectedIdx.add(chapter.idx);
        else selectedIdx.delete(chapter.idx);
        syncToolbar();
      });
      const selectLabel = h("label", { class: "series-work__select" }, checkbox);
      const link = buildChapterRowLink(work.id, chapter, { isCurrent, isRead: chapterRead });

      const overflow = buildRowOverflowMenu({
        label: chapter.title || `Chapter ${chapter.idx}`,
        selected: selectedIdx.has(chapter.idx),
        read: chapterRead,
        canMarkPrevious: pos > 0,
        onSelect: () => {
          if (selectedIdx.has(chapter.idx)) selectedIdx.delete(chapter.idx);
          else selectedIdx.add(chapter.idx);
          renderChapters();
        },
        onToggleRead: async () => {
          try {
            await setChapterReadBoundary(work, chapters, chapter.idx, { markRead: !chapterRead });
            ctx.shell.notify(
              !chapterRead ? `Marked read through Ch. ${chapter.idx}` : `Marked unread from Ch. ${chapter.idx}`,
            );
            ctx.rerender?.();
          } catch (error) {
            ctx.shell.reportError(error, "Could not update chapter progress");
          }
        },
        onMarkPreviousRead: async () => {
          const prev = chapters[pos - 1];
          if (!prev) return;
          try {
            await setChapterReadBoundary(work, chapters, prev.idx, { markRead: true });
            ctx.shell.notify(`Marked chapters 1–${prev.idx} as read`);
            ctx.rerender?.();
          } catch (error) {
            ctx.shell.reportError(error, "Could not update chapter progress");
          }
        },
      });

      item.append(selectLabel, link, overflow);
      return item;
    });
    list.replaceChildren(...items);
    syncToolbar();
  }

  renderChapters();
  return pane;
}

const SWATCH_ROLES = ["primary", "secondary", "tertiary", "surface"];

/** Build the cover-palette swatch row for the *active* scheme (U2-8). */
function buildPaletteSwatches(work, mode) {
  const palette = work.palette;
  if (!palette || (!palette.dark && !palette.light)) return null;
  const row = h("div", { class: "series-hero__palette", attrs: { role: "group" } });
  row.dataset.mode = mode;
  fillPaletteSwatches(row, palette, mode);
  return row.childElementCount > 0 ? row : null;
}

/** Recolour an existing swatch row from `palette[mode]` (theme-mode change). */
function fillPaletteSwatches(row, palette, mode) {
  const roleMap = palette?.[mode === "light" ? "light" : "dark"] ?? palette?.dark;
  if (!row || !roleMap) return;
  row.dataset.mode = mode;
  row.setAttribute("aria-label", `Cover palette (${mode} mode)`);
  clear(row);
  for (const role of SWATCH_ROLES) {
    const value = roleMap[role] ?? roleMap[`md-sys-color-${role}`];
    if (typeof value !== "string") continue;
    const swatch = h("span", {
      class: "palette-swatch",
      attrs: {
        role: "img",
        title: `${role} ${value}`,
        "aria-label": `${role} ${value}`,
      },
    });
    swatch.style.setProperty("background-color", value);
    row.append(swatch);
  }
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 404) return "This title is not in your permitted libraries.";
  if (error.status === 403) return "You do not have access to this library.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}
