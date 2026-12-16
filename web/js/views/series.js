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
import { createGeneratedCover } from "./generated_cover.js";
import { renderSanitizedHtml } from "./ao3_session.js";
import { openTranslateSettingsDialog } from "./ao3_translate.js";
import {
  badge,
  button,
  clear,
  errorState,
  formatLabel,
  formatTime,
  h,
  mediaTypeLabel,
  pct,
  progressLinear,
  splitButtonMenu,
  svg,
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
    const work = await api.works.get(workId, { signal: ctx.signal });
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
      async start(chapterIdx) {
        trState.job = { status: "running", pct: 0, completedChunks: 0, totalChunks: 0, chapterIdx };
        renderPage();
        try {
          const res = await api.works.translate(work.id, { chapter_idx: chapterIdx });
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
        const doneCh = Number(p.chapter_idx ?? p.chapterIdx ?? 1) || 1;
        trState.job = null;
        if (!work.translation) {
          work.translation = {
            targetLang: p.target_lang ?? p.targetLang ?? null,
            title: null,
            summaryHtml: null,
            translatedChapters: [doneCh],
          };
        } else if (!work.translation.translatedChapters.includes(doneCh)) {
          work.translation.translatedChapters = [...work.translation.translatedChapters, doneCh].sort((a, b) => a - b);
        }
        ctx.shell.notify("Chapter translation ready");
        renderPage();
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
      aside.append(buildHero(work, ctx, trState));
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

function buildHero(work, ctx, trState) {
  const hero = h("div", { class: "series-hero" });
  const cover = h("div", { class: "series-hero__cover" });
  const frame = h("div", { class: "hero-cover" });
  const activeTitle = (trState?.showTranslatedMeta && work.translation?.title) || work.title;
  frame.append(createGeneratedCover({ id: work.id, title: activeTitle, author: work.author, badgeText: formatLabel(work.format) }));
  if (work.coverUrl || work.id) {
    const revision = work.updatedAt ? String(work.updatedAt).slice(-8) : undefined;
    const image = h("img", {
      src: work.coverUrl || api.coverUrl(work.id, "full", revision),
      alt: `Cover of ${activeTitle}`,
      loading: "eager",
      decoding: "async",
    });
    image.addEventListener("error", () => image.remove(), { once: true });
    frame.append(image);
  }
  cover.append(frame);
  hero.append(cover);

  const translated = Boolean(work.translation);
  const trLang = work.translation?.targetLang ?? null;
  const heading = h("div", {});
  heading.append(h("h1", {
    class: "series-hero__title",
    text: activeTitle,
    attrs: { lang: trState?.showTranslatedMeta && work.translation?.title && trLang ? trLang : null },
  }));
  const subtitleBits = [];
  if (work.author) subtitleBits.push(work.author);
  subtitleBits.push(mediaTypeLabel(work.mediaType));
  heading.append(h("p", { class: "page-subtitle", text: subtitleBits.join(" · ") }));
  const chapterInfo = chapterSummary(work);
  const tags = h("div", { class: "tag-row" });
  tags.append(badge(formatLabel(work.format)));
  tags.append(badge(`${chapterInfo.rows} ${chapterInfo.rows === 1 ? "chapter" : "chapters"}`));
  if (work.pageCount) tags.append(badge(`${work.pageCount} pages`));
  if (work.language) tags.append(badge(work.language));
  if (translated && trState?.showTranslatedMeta) {
    tags.append(badge(trLang ? `Translated · ${trLang}` : "Translated", "primary"));
  }
  for (const tag of work.tags.slice(0, 4)) tags.append(badge(tag));
  heading.append(tags);
  hero.append(heading);

  // Continue split button (§B.1.3 L filled): [ ▶ Continue Ch. N · X% | ▾ ]
  const progress = work.progress;
  const startChapter = progress?.chapterIdx ?? 1;
  const overallPct = pct(progress);
  const continueLabel = progress && overallPct > 0
    ? `Continue Ch. ${startChapter} · ${Math.round(overallPct)}%`
    : "Start reading";
  const isPages = work.renderPipeline === "pages" && work.format !== "pdf";
  const isCompleted = Boolean(work.progress?.completed);
  const isRunning = trState?.job?.status === "running";

  const menuItems = [];
  if (translated && !isPages) {
    menuItems.push({
      value: "read-original",
      label: work.language ? `Original Language (${work.language})` : "Original Language",
      icon: "book",
      onSelect: () => ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${startChapter}&lang=original`),
    });
  }
  if (work.translation && (work.translation.title || work.translation.summaryHtml)) {
    menuItems.push({
      value: "toggle-meta-lang",
      label: trState?.showTranslatedMeta ? "Show original title & summary" : "Show translated title & summary",
      icon: "switch",
      onSelect: () => trState?.toggleMeta(),
    });
  }
  if (trState?.canTranslate) {
    if (menuItems.length > 0) menuItems.push({ divider: true });
    if (isRunning) {
      menuItems.push({
        value: "cancel-translate",
        label: "Cancel translation",
        icon: "close",
        destructive: true,
        onSelect: () => void trState.cancel(),
      });
    } else {
      menuItems.push({
        value: "translate",
        label: translated ? "Retranslate work" : "Translate work",
        icon: "translate",
        onSelect: () => void trState.start(startChapter),
      });
    }
    menuItems.push({
      value: "translate-settings",
      label: "Translation settings…",
      icon: "settings",
      onSelect: () => openTranslateSettingsDialog(ctx, { onSaved: () => ctx.rerender?.() }),
    });
  }
  if (menuItems.length > 0) menuItems.push({ divider: true });
  menuItems.push(
    {
      value: "start",
      label: isPages ? "Start from Page 1" : "Start from Chapter 1",
      icon: "play",
      onSelect: () => ctx.navigate(isPages
        ? `/reader/${encodeURIComponent(work.id)}?page=0`
        : `/reader/${encodeURIComponent(work.id)}?chapter=1`),
    },
    {
      value: "jump",
      label: "Jump to chapter…",
      icon: "toc",
      onSelect: () => {
        const chapterRow = document.querySelector(".chapter-row");
        if (chapterRow) {
          chapterRow.scrollIntoView({ behavior: "smooth", block: "center" });
          chapterRow.focus({ preventScroll: true });
        } else {
          const target = work.chapters.find((chapter) => chapter.idx === startChapter) ?? work.chapters[0];
          ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${target?.idx ?? 1}`);
        }
      },
    },
    {
      value: "collect",
      label: "Add to collection…",
      icon: "collections",
      onSelect: () => void openAddToCollectionDialog(work, ctx),
    },
    {
      value: isCompleted ? "unread" : "complete",
      label: isCompleted ? "Mark as unread" : "Mark complete",
      icon: "check",
      onSelect: async () => {
        const markRead = !isCompleted;
        try {
          await setWorkReadState(work, markRead);
          ctx.shell.notify(`Marked “${work.title}” as ${markRead ? "read" : "unread"}`);
          ctx.rerender?.();
        } catch (error) {
          ctx.shell.reportError(error, `Could not mark this title ${markRead ? "complete" : "unread"}`);
        }
      },
    },
  );

  const splitMenu = splitButtonMenu({
    id: `menu-series-actions-${safeId(work.id)}`,
    variant: "filled",
    size: "l",
    groupLabel: "Reading actions",
    triggerLabel: "More reading actions",
    mainLabel: continueLabel,
    mainIcon: "play",
    onMainClick: () => ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${startChapter}`),
    items: menuItems,
  });
  const completed = isWorkRead(work);
  const readToggle = h("button", {
    class: `button ${completed ? "button--tonal series-hero__read-btn is-read" : "button--outlined series-hero__read-btn"}`,
    type: "button",
    attrs: {
      "aria-pressed": String(completed),
      "aria-label": completed ? `Mark ${work.title} as unread` : `Mark ${work.title} as read`,
    },
  }, svg("check"), h("span", { text: completed ? "Read" : "Mark read" }));
  readToggle.addEventListener("click", async () => {
    readToggle.disabled = true;
    try {
      await setWorkReadState(work, !completed);
      ctx.shell.notify(`Marked “${work.title}” as ${completed ? "unread" : "read"}`);
      ctx.rerender?.();
    } catch (error) {
      ctx.shell.reportError(error, "Could not update reading status");
      readToggle.disabled = false;
    }
  });
  const actions = h("div", { class: "series-hero__actions" }, splitMenu.owner, readToggle);
  hero.append(actions);

  const details = h("dl", { class: "info-grid" });
  const addInfo = (label, value) => {
    if (value === undefined || value === null || value === "") return;
    details.append(h("div", {}, h("dt", { text: label }), h("dd", { text: String(value) })));
  };
  const seriesRow = buildSeriesRow(work);
  if (seriesRow) details.append(seriesRow);
  addInfo("Format", formatLabel(work.format));
  addInfo("Pipeline", work.renderPipeline === "pages" ? "Fixed pages" : "Reflowable text");
  addInfo("Added", formatTime(work.addedAt, { relative: false }));
  addInfo("Updated", formatTime(work.updatedAt, { relative: false }));
  // F3 follow-up: the header chip and this row must agree. Both report the
  // materialized chapter rows (the list the reader can actually open); the raw
  // source spine count only appears when it differs, as an explicit hint.
  addInfo("Chapters", String(chapterInfo.rows || "—"));
  if (chapterInfo.delta) {
    addInfo("Source index", `${chapterInfo.raw} items (includes front/back matter)`);
  }
  if (progress) {
    addInfo("Progress", `${Math.round(overallPct)}%`);
    if (progress.updatedAt) addInfo("Last read", formatTime(progress.updatedAt));
  }
  hero.append(details);

  if (progress && overallPct > 0) {
    hero.append(progressLinear(overallPct, "Overall reading progress"));
  }
  return hero;
}

/**
 * F3/W2 — "Series" metadata row: `series_title` + a nicely formatted `#order`,
 * linked to the canonical series page (`/series/{id}`). The visible "Series"
 * label, the `#` marker and the underlined link are all non-colour cues.
 *
 * Defensive fallback: older rows without `series_id` render the same chip as
 * plain, non-interactive text instead of inventing a link target.
 */
function buildSeriesRow(work) {
  const title = String(work.seriesTitle ?? "").trim();
  if (!title) return null;
  const order = formatSeriesOrder(work.seriesOrder);
  const seriesId = String(work.seriesId ?? "").trim();
  const chip = seriesId
    ? h("a", {
      class: "series-link",
      attrs: {
        href: `/series/${encodeURIComponent(seriesId)}`,
        "aria-label": `Open series page: ${title}${order ? ` (${order} in the series)` : ""}`,
      },
    })
    : h("span", { class: "series-link series-link--static" });
  chip.append(svg("toc", "md-icon series-link__icon"));
  chip.append(h("span", { class: "series-link__title", text: title }));
  if (order) {
    chip.append(h("span", { class: "series-link__order", attrs: { "aria-hidden": "true" }, text: `#${order}` }));
  }
  return h("div", { class: "info-grid__row--wide" }, h("dt", { text: "Series" }), h("dd", {}, chip));
}

/**
 * Chapter count semantics (verification-report follow-up): `chapter_count` is
 * the raw source spine count and may exceed the materialized `chapters` rows
 * (image-only front/back matter). Every user-facing count reports the readable
 * rows; the raw count is surfaced only through `delta` as an explicit hint.
 */
function chapterSummary(work) {
  const rows = Array.isArray(work.chapters) ? work.chapters.length : 0;
  const raw = Number(work.chapterCount) || 0;
  const total = rows || raw;
  return { rows: total, raw, delta: raw > rows && rows > 0 && raw !== total };
}

/** 2 → "2", 13.5 → "13.5"; f64 noise and the 1e18 sort sentinel are dropped. */
function formatSeriesOrder(value) {
  const order = Number(value);
  if (!Number.isFinite(order) || Math.abs(order) >= 1e6) return null;
  return String(Number(order.toFixed(2)));
}

async function openAddToCollectionDialog(work, ctx) {
  let rawCollections = [];
  try {
    rawCollections = await api.collections.list({ signal: ctx.signal });
  } catch (error) {
    ctx.shell.reportError(error, "Could not load your collections");
    return;
  }
  const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "add-collection-title" } });
  const body = h("div", { class: "dialog__body stack" });
  if (rawCollections.length === 0) {
    body.append(h("p", { class: "muted", text: "You have no collections yet. Create one on the Collections page first." }));
  } else {
    for (const col of rawCollections) {
      const row = h("button", {
        class: "button button--tonal",
        type: "button",
        text: String(col.name ?? col.title ?? "Untitled collection"),
        on: {
          click: async () => {
            try {
              const detail = await api.collections.get(col.id, { signal: ctx.signal });
              const existing = (Array.isArray(detail?.items) ? detail.items : [])
                .map((entry) => String(entry.work_id ?? entry.workId ?? entry.id ?? ""))
                .filter(Boolean);
              if (existing.includes(work.id)) {
                dialog.close();
                ctx.shell.notify(`“${work.title}” is already in “${col.name}”`);
                return;
              }
              await api.collections.patch(col.id, { items: [...existing, work.id] });
              dialog.close();
              ctx.shell.notify(`Added “${work.title}” to “${col.name}”`);
            } catch (error) {
              ctx.shell.reportError(error, "Could not update collection");
            }
          },
        },
      });
      body.append(row);
    }
  }
  dialog.append(
    h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "add-collection-title", text: "Add to collection" })),
    body,
    h("div", { class: "dialog__actions" }, h("button", { class: "button button--text", type: "button", text: "Close", on: { click: () => dialog.close() } })),
  );
  document.body.append(dialog);
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  dialog.showModal();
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

function safeId(value) {
  return String(value ?? "").replace(/[^a-zA-Z0-9_-]/g, "").slice(0, 48) || "work";
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 404) return "This title is not in your permitted libraries.";
  if (error.status === 403) return "You do not have access to this library.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}

