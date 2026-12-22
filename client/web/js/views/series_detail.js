/**
 * Luthesca — Series detail (`/series/:id`, wave 2).
 *
 * Canonical series page: hero (cover, title, author, summary, visible work
 * count, media/format badges) plus the works page ordered by `series_order`
 * (NULLs last) then title, which is exactly the server's `GET /api/v1/series/
 * {id}` order. Every work row links to the work detail (`/works/{id}`), offers
 * an inline expandable chapter selector, and supports per-work and series-wide
 * Mark as Read / Unread actions.
 *
 * Unknown *and* account-invisible series answer a typed 404, rendered as the
 * "Series not found" state with a link back to `/series`.
 *
 * A11y: one `<h1>`, `<h2>` section headings, breadcrumb navigation, list
 * semantics, 48dp rows, tokens only and the shared reduced-motion handling.
 */

import { api } from "../api.js";
import { createGeneratedCover } from "./generated_cover.js";
import { openMetadataMatchDialog } from "./metadata_match_dialog.js";
import { openMetadataReviewDialog } from "./metadata_review_dialog.js";
import { applyWorkPalette, resetThemePalette } from "./wasm-client.js";
import {
  buildChapterRowLink,
  buildRowOverflowMenu,
  createSelectionToolbar,
  isChapterRead,
  isWorkRead,
  setChapterReadBoundary,
  setWorkReadState,
} from "./read_actions.js";
import {
  badge,
  clear,
  errorState,
  formatLabel,
  h,
  loadingSkeletonGrid,
  mediaTypeLabel,
  pct,
  splitButtonMenu,
  svg,
} from "./ui.js";

const PAGE_SIZE = 100;
/** Max in-flight progress writes for batching mark read/unread across works. */
const BULK_READ_CONCURRENCY = 6;

/**
 * Run an async `worker` over `items` with at most `limit` calls in flight.
 * Preserves input order in the resolved results; the first failure rejects the
 * whole batch after the in-flight workers settle.
 */
async function runBounded(items, limit, worker) {
  if (items.length === 0) return [];
  const results = new Array(items.length);
  let cursor = 0;
  let failure = null;
  async function runner() {
    while (cursor < items.length && failure === null) {
      const index = cursor;
      cursor += 1;
      try {
        results[index] = await worker(items[index], index);
      } catch (error) {
        if (failure === null) failure = error;
      }
    }
  }
  const workers = Math.max(1, Math.min(limit, items.length));
  await Promise.all(Array.from({ length: workers }, () => runner()));
  if (failure !== null) throw failure;
  return results;
}

/** `2 → "2"`, `13.5 → "13.5"`; drops null/zero, f64 noise and the 1e18 sentinel. */
function formatOrder(value) {
  if (value === null || value === undefined || value === "") return null;
  const order = Number(value);
  if (!Number.isFinite(order) || order === 0 || Math.abs(order) >= 1e6) return null;
  return String(Number(order.toFixed(2)));
}

function workCountLabel(count) {
  return `${count.toLocaleString()} ${count === 1 ? "work" : "works"}`;
}

/** Reader URL for starting or resuming a work inside a series. */
function readerHrefForWork(work) {
  const id = encodeURIComponent(work.id);
  const inProgress = Boolean(work.progress && !isWorkRead(work));
  if (work.renderPipeline === "pages") {
    return inProgress ? `/reader/${id}` : `/reader/${id}?page=0`;
  }
  const chapter = inProgress ? Math.max(1, Number(work.progress?.chapterIdx) || 1) : 1;
  return `/reader/${id}?chapter=${chapter}`;
}

/**
 * Resolves the next work to open from the series hero Continue button.
 *
 * Returns `{ work, mode: "continue" | "start" }` or `null` when every chapter
 * in the series is already completed (no more chapters available).
 */
function resolveContinueTarget(works, serverContinueWork, { mutated = false } = {}) {
  if (!mutated && serverContinueWork) {
    return { work: serverContinueWork, mode: "continue" };
  }
  // 1. Most recently updated in-progress work.
  let bestInProgress = null;
  for (const work of works) {
    if (work.progress && !isWorkRead(work)) {
      const ts = Number(work.progress.updatedAt) || 0;
      const bestTs = Number(bestInProgress?.progress?.updatedAt) || 0;
      if (!bestInProgress || ts > bestTs) bestInProgress = work;
    }
  }
  if (bestInProgress) return { work: bestInProgress, mode: "continue" };

  // 2. Last read work in series order → pick the next unread work after it.
  let lastReadPos = -1;
  for (let i = 0; i < works.length; i += 1) {
    if (isWorkRead(works[i])) lastReadPos = i;
  }
  if (lastReadPos >= 0) {
    const nextUnread = works.slice(lastReadPos + 1).find((work) => !isWorkRead(work));
    if (nextUnread) return { work: nextUnread, mode: "continue" };
    return null;
  }

  // 3. Nothing read yet → offer Start reading on the first work.
  if (works.length > 0) return { work: works[0], mode: "start" };
  return null;
}

/** Small caption for a work row: format + page or chapter count + progress. */
function workMeta(work) {
  const bits = [formatLabel(work.format)];
  if (work.mediaType) bits.push(mediaTypeLabel(work.mediaType));
  if (work.chapterCount > 0) bits.push(`${work.chapterCount} ch.`);
  else if (work.pageCount > 0) bits.push(`${work.pageCount} pp.`);
  if (isWorkRead(work)) {
    bits.push("Read");
  } else {
    const progressPct = Math.round(pct(work.progress));
    if (progressPct > 0) bits.push(`${progressPct}%`);
  }
  return bits.join(" · ");
}

/** Renders the inline expandable chapter list for one work inside a series. */
function renderChapterDrawer(drawer, work, detail, { onProgressChange, ctx }) {
  const chapters = Array.isArray(detail?.chapters) ? detail.chapters : [];
  if (chapters.length === 0) {
    drawer.replaceChildren(
      h("p", { class: "muted series-work__chapters-empty", text: "No chapters indexed for this work." }),
    );
    return;
  }
  const progress = detail.progress ?? work.progress;
  const activeChapter = progress?.chapterIdx ?? null;
  const completed = Boolean(progress?.completed);
  const list = h("ol", { class: "chapter-list series-work__chapter-list" });
  chapters.forEach((chapter, pos) => {
    const chapterRead = isChapterRead(progress, chapter);
    const isCurrent = !completed && activeChapter === chapter.idx && !chapterRead;
    const item = h("li", {
      class: `series-work__chapter-item${chapterRead ? " series-work__chapter-item--read" : ""}`,
    });
    const link = buildChapterRowLink(work.id, chapter, { isCurrent, isRead: chapterRead });

    const overflow = buildRowOverflowMenu({
      label: chapter.title || `Chapter ${chapter.idx}`,
      selected: false,
      read: chapterRead,
      canMarkPrevious: pos > 0,
      onSelect: () => {
        ctx.navigate?.(`/works/${encodeURIComponent(work.id)}`);
      },
      onToggleRead: async () => {
        try {
          await setChapterReadBoundary(work, chapters, chapter.idx, { markRead: !chapterRead });
          detail.progress = work.progress;
          onProgressChange();
          renderChapterDrawer(drawer, work, detail, { onProgressChange, ctx });
          ctx.shell?.notify?.(
            !chapterRead ? `Marked read through Ch. ${chapter.idx}` : `Marked unread from Ch. ${chapter.idx}`,
          );
        } catch (error) {
          ctx.shell?.reportError?.(error, "Could not update chapter progress");
        }
      },
      onMarkPreviousRead: async () => {
        const prev = chapters[pos - 1];
        if (!prev) return;
        try {
          await setChapterReadBoundary(work, chapters, prev.idx, { markRead: true });
          detail.progress = work.progress;
          onProgressChange();
          renderChapterDrawer(drawer, work, detail, { onProgressChange, ctx });
          ctx.shell?.notify?.(`Marked chapters 1–${prev.idx} as read`);
        } catch (error) {
          ctx.shell?.reportError?.(error, "Could not update chapter progress");
        }
      },
    });

    item.append(link, overflow);
    list.append(item);
  });
  drawer.replaceChildren(list);
}

function buildHero(series, actionsHost) {
  const hero = h("div", { class: "series-hero" });
  const cover = h("div", { class: "series-hero__cover" });
  const frame = h("div", { class: "hero-cover" });
  frame.append(createGeneratedCover({ id: series.id, title: series.title, author: series.author, badgeText: workCountLabel(series.workCount) }));
  if (series.coverUrl) {
    const image = h("img", {
      src: series.coverUrl,
      alt: `Cover of ${series.title}`,
      loading: "eager",
      decoding: "async",
    });
    image.addEventListener("error", () => image.remove(), { once: true });
    frame.append(image);
  }
  cover.append(frame);
  hero.append(cover);

  const heading = h("div", { class: "series-hero__heading" });
  heading.append(h("h1", { class: "series-hero__title", text: series.title }));
  heading.append(
    h("p", {
      class: series.author ? "page-subtitle" : "page-subtitle muted",
      text: series.author || "Author unknown",
    }),
  );

  const tags = h("div", { class: "tag-row" });
  tags.append(badge(workCountLabel(series.workCount), "primary"));
  if (series.status) tags.append(badge(series.status));
  if (series.releaseYear) tags.append(badge(String(series.releaseYear)));
  for (const mediaType of series.mediaTypes) tags.append(badge(mediaTypeLabel(mediaType)));
  for (const format of series.formats) tags.append(badge(formatLabel(format)));
  if (series.metadataLocked) tags.append(badge("Locked"));
  heading.append(tags);
  if (Array.isArray(series.tags) && series.tags.length > 0) {
    const genreRow = h("div", { class: "tag-row series-hero__genres" });
    for (const tag of series.tags.slice(0, 18)) {
      genreRow.append(badge(tag));
    }
    heading.append(genreRow);
  }
  hero.append(heading);
  if (actionsHost) hero.append(actionsHost);

  if (series.summary) {
    const about = h("section", { class: "series-hero__summary" });
    about.append(
      h("h2", { class: "section__title", text: "About this series" }),
      h("p", { class: "muted series-hero__summary-text", text: series.summary }),
    );
    hero.append(about);
  }

  const details = h("dl", { class: "info-grid" });
  details.append(
    h("div", {}, h("dt", { text: "Works" }), h("dd", { text: String(series.workCount) })),
  );
  if (series.formats.length > 0) {
    details.append(
      h("div", {}, h("dt", { text: "Formats" }), h("dd", { text: series.formats.map(formatLabel).join(", ") })),
    );
  }
  if (series.mediaTypes.length > 0) {
    details.append(
      h("div", {}, h("dt", { text: "Media" }), h("dd", { text: series.mediaTypes.map(mediaTypeLabel).join(", ") })),
    );
  }
  hero.append(details);
  return hero;
}

/** Render the canonical `/series/:id` detail page. */
export async function renderSeriesDetail(ctx) {
  clear(ctx.root);
  const seriesId = ctx.params.id;
  const view = h("div", { class: "view" });
  const crumbs = h("nav", { class: "breadcrumbs", attrs: { "aria-label": "Breadcrumb" } });
  const back = h("a", { class: "breadcrumbs__link", attrs: { href: "/series" } });
  back.append(svg("back", "breadcrumbs__icon"), h("span", { text: "All series" }));
  crumbs.append(back);
  view.append(crumbs, h("div", { class: "page" }, loadingSkeletonGrid(8, "Loading series")));
  ctx.root.append(view);
  ctx.setTitle("Series");

  let disposed = false;
  let paletteHandle = null;
  ctx.onDispose?.(() => {
    disposed = true;
    if (paletteHandle) {
      resetThemePalette(paletteHandle);
      paletteHandle = null;
    }
  });

  try {
    const { series, works, nextCursor, continueWork } = await api.series.get(
      seriesId,
      { limit: PAGE_SIZE },
      { signal: ctx.signal },
    );
    if (!series) throw new Error("empty response");
    ctx.setTitle(series.title);
    if (series.palette) {
      // W0-W1: the palette engine resolves asynchronously. If the view is
      // disposed before it settles (fast navigation, 401, abort), destroy the
      // late handle instead of leaking it across routes/accounts.
      applyWorkPalette(series).then((handle) => {
        if (disposed) {
          if (handle) resetThemePalette(handle);
          return;
        }
        paletteHandle = handle;
      }).catch(() => {});
    }
    view.replaceChildren(crumbs);
    const page = h("div", { class: "page" });
    const layout = h("div", { class: "series-layout" });
    const aside = h("aside", {
      class: "series-layout__aside",
      attrs: { "aria-label": `About ${series.title}` },
    });
    const heroActions = h("div", { class: "series-hero__actions" });
    const isAdmin = ctx.account?.role === "admin";
    const openSeriesReview = (trigger) => openMetadataReviewDialog({
      item: {
        target_kind: "series",
        target_id: series.id,
        title: series.title,
        author: series.author || "",
        media_type: series.mediaTypes?.[0] || "manga",
      },
      autoSearchIfEmpty: true,
      ctx,
      trigger,
      onResolved: () => ctx.rerender?.(),
    });
    const openSeriesIdentify = (trigger) => openMetadataMatchDialog({
      targetKind: "series",
      targetId: series.id,
      title: series.title,
      author: series.author || "",
      mediaType: series.mediaTypes?.[0] || "manga",
      metadataLocked: series.metadataLocked,
      ctx,
      trigger,
      onApplied: () => ctx.rerender?.(),
    });
    aside.append(buildHero(series, heroActions));
    const main = h("section", {
      class: "series-layout__main",
      attrs: { "aria-label": `Works in ${series.title}` },
    });

    const subtitle = h("p", { class: "section__subtitle" });
    const header = h("div", { class: "section__header" },
      h("h2", { class: "section__title", text: "Works" }),
      subtitle,
    );

    const toolbar = createSelectionToolbar({
      ariaLabel: "Series reading actions",
      selectAllAriaLabel: "Select all works",
      onSelectAll: (checked) => {
        if (checked) for (const work of rendered) selectedIds.add(work.id);
        else selectedIds.clear();
        renderList();
      },
      onMarkRead: () => void applyBulkRead(true),
      onMarkUnread: () => void applyBulkRead(false),
    });

    const list = h("ol", { class: "chapter-list series-work-list" });
    const more = h("div", { class: "series-work-list__more" });
    const workStatus = h("div", {
      class: "grid-status",
      attrs: { role: "status", "aria-live": "polite" },
    });
    workStatus.hidden = true;
    main.append(header, toolbar.element, list, more, workStatus);
    layout.append(aside, main);
    page.append(layout);
    view.append(page);

    let rendered = works;
    let cursor = nextCursor;
    let progressMutated = false;
    const selectedIds = new Set();
    const expandedIds = new Set();
    const detailCache = new Map();
    let bulkBusy = false;

    function syncContinueAction() {
      const target = resolveContinueTarget(rendered, continueWork, { mutated: progressMutated });
      if (!target) {
        if (isAdmin) {
          heroActions.hidden = false;
          const reviewBtn = h("button", {
            class: "button button--outlined",
            type: "button",
          }, svg("search"), h("span", { text: "Review metadata match" }));
          reviewBtn.addEventListener("click", () => openSeriesReview(reviewBtn));
          heroActions.replaceChildren(reviewBtn);
          return;
        }
        heroActions.hidden = true;
        heroActions.replaceChildren();
        return;
      }
      heroActions.hidden = false;
      const { work, mode } = target;
      const label = mode === "continue" ? "Continue" : "Start reading";
      const progressPct = Math.round(pct(work.progress));
      const detailHint = mode === "continue"
        ? (progressPct > 0 ? `${work.title} · ${progressPct}%` : work.title)
        : work.title;
      const hint = h("span", { class: "muted series-hero__continue-hint", text: detailHint });

      if (isAdmin) {
        const split = splitButtonMenu({
          id: `series-continue-menu-${series.id}`,
          variant: "filled",
          size: "m",
          className: "series-hero__continue",
          groupLabel: "Series actions",
          triggerLabel: "More series actions",
          menuLabel: "Series actions",
          mainLabel: label,
          mainIcon: "play",
          onMainClick: () => ctx.navigate?.(readerHrefForWork(work)),
          items: [
            {
              value: "review_metadata",
              label: "Review / match metadata",
              icon: "search",
              onSelect: () => openSeriesReview(split.triggerBtn),
            },
            {
              value: "manual_identify",
              label: "Manual identify / lock…",
              icon: "settings",
              onSelect: () => openSeriesIdentify(split.triggerBtn),
            },
          ],
        });
        split.mainBtn.setAttribute("aria-label", `${label}: ${detailHint}`);
        split.mainBtn.title = detailHint;
        heroActions.replaceChildren(split.owner, hint);
        return;
      }

      const btn = h("button", {
        class: "button button--filled series-hero__continue",
        type: "button",
        attrs: {
          "aria-label": `${label}: ${detailHint}`,
          title: detailHint,
        },
      }, svg("play"), h("span", { text: label }));
      btn.addEventListener("click", () => ctx.navigate?.(readerHrefForWork(work)));
      heroActions.replaceChildren(btn, hint);
    }

    function syncToolbar() {
      const readCount = rendered.filter(isWorkRead).length;
      const readBit = readCount > 0 ? ` · ${readCount}/${rendered.length} read` : "";
      subtitle.textContent = `${workCountLabel(series.workCount)} · ordered by series order${readBit}`;
      toolbar.sync({ totalCount: rendered.length, selectedCount: selectedIds.size, readCount, busy: bulkBusy });
      syncContinueAction();
    }

    async function applyBulkRead(read) {
      if (bulkBusy) return;
      const targets = selectedIds.size > 0
        ? rendered.filter((w) => selectedIds.has(w.id))
        : rendered.filter((w) => isWorkRead(w) !== read);
      if (targets.length === 0) return;
      bulkBusy = true;
      syncToolbar();
      let updated = 0;
      try {
        // W1-W2: bounded concurrency — big series mark read/unread in a few
        // parallel WAL batches instead of one request per work in series.
        await runBounded(targets, BULK_READ_CONCURRENCY, async (work) => {
          await setWorkReadState(work, read);
          progressMutated = true;
          const cached = detailCache.get(work.id);
          if (cached) cached.progress = work.progress;
          updated += 1;
        });
        selectedIds.clear();
        renderList();
        ctx.shell?.notify?.(
          `Marked ${updated} ${updated === 1 ? "work" : "works"} as ${read ? "read" : "unread"}`,
        );
      } catch (error) {
        renderList();
        ctx.shell?.reportError?.(error, `Could not mark works as ${read ? "read" : "unread"}`);
      } finally {
        bulkBusy = false;
        syncToolbar();
      }
    }

    function workRow(work, pos) {
      const order = formatOrder(work.seriesOrder);
      const read = isWorkRead(work);
      const expanded = expandedIds.has(work.id);
      const item = h("li", {
        class: `series-work-item${read ? " series-work-item--read" : ""}${expanded ? " is-expanded" : ""}`,
      });
      const row = h("div", { class: "series-work-row" });

      const checkbox = h("input", {
        class: "series-work__check",
        type: "checkbox",
        attrs: { "aria-label": `Select ${work.title}` },
      });
      checkbox.checked = selectedIds.has(work.id);
      checkbox.addEventListener("change", () => {
        if (checkbox.checked) selectedIds.add(work.id);
        else selectedIds.delete(work.id);
        syncToolbar();
      });
      const selectLabel = h("label", { class: "series-work__select" }, checkbox);

      const link = h("a", {
        class: "series-work",
        attrs: {
          href: `/works/${encodeURIComponent(work.id)}`,
          "aria-label": `${order ? `Number ${order} in the series: ` : ""}${work.title}${work.author ? ` by ${work.author}` : ""} — ${workMeta(work)}`,
        },
      });
      link.append(
        h("span", {
          class: "series-work__order",
          attrs: { "aria-hidden": "true" },
          text: order ? `#${order}` : "—",
        }),
      );
      const metaNode = h("span", { class: "series-work__meta", text: workMeta(work) });
      const text = h("span", { class: "series-work__text" },
        h("span", { class: "series-work__title", text: work.title }),
        metaNode,
      );
      link.append(text);

      const readBtn = h("button", {
        class: `icon-button series-work__read-toggle${read ? " is-read" : ""}`,
        type: "button",
        attrs: {
          "aria-pressed": String(read),
          "aria-label": read ? `Mark ${work.title} as unread` : `Mark ${work.title} as read`,
          "data-tooltip": read ? "Mark as unread" : "Mark as read",
        },
      }, svg("check"));
      const toggleThisWork = async () => {
        readBtn.disabled = true;
        const nextRead = !isWorkRead(work);
        try {
          await setWorkReadState(work, nextRead);
          progressMutated = true;
          const cached = detailCache.get(work.id);
          if (cached) cached.progress = work.progress;
          renderList();
          ctx.shell?.notify?.(`Marked “${work.title}” as ${nextRead ? "read" : "unread"}`);
        } catch (error) {
          ctx.shell?.reportError?.(error, "Could not update reading status");
        } finally {
          readBtn.disabled = false;
        }
      };
      readBtn.addEventListener("click", () => void toggleThisWork());

      const overflow = buildRowOverflowMenu({
        label: work.title,
        selected: selectedIds.has(work.id),
        read,
        canMarkPrevious: pos > 0,
        onSelect: () => {
          if (selectedIds.has(work.id)) selectedIds.delete(work.id);
          else selectedIds.add(work.id);
          renderList();
        },
        onToggleRead: () => void toggleThisWork(),
        onMarkPreviousRead: async () => {
          if (bulkBusy || pos <= 0) return;
          const prevWorks = rendered.slice(0, pos).filter((w) => !isWorkRead(w));
          if (prevWorks.length === 0) return;
          bulkBusy = true;
          syncToolbar();
          try {
            await runBounded(prevWorks, BULK_READ_CONCURRENCY, async (target) => {
              await setWorkReadState(target, true);
              progressMutated = true;
              const cached = detailCache.get(target.id);
              if (cached) cached.progress = target.progress;
            });
            renderList();
            ctx.shell?.notify?.(`Marked ${prevWorks.length} previous ${prevWorks.length === 1 ? "work" : "works"} as read`);
          } catch (error) {
            renderList();
            ctx.shell?.reportError?.(error, "Could not mark previous works as read");
          } finally {
            bulkBusy = false;
            syncToolbar();
          }
        },
      });

      const drawer = h("div", { class: "series-work__chapters" });
      drawer.hidden = !expanded;

      const hasChapters = (Number(work.chapterCount) || 0) > 0 || work.renderPipeline !== "pages";
      const expandBtn = h("button", {
        class: "icon-button series-work__expand",
        type: "button",
        attrs: {
          "aria-expanded": String(expanded),
          "aria-label": expanded ? `Hide chapters for ${work.title}` : `Show chapters for ${work.title}`,
          "data-tooltip": "Chapters",
        },
      }, svg("chevron", "series-work__cue"));
      if (!hasChapters) expandBtn.hidden = true;

      async function populateDrawer() {
        const refreshRow = () => {
          progressMutated = true;
          metaNode.textContent = workMeta(work);
          const nowRead = isWorkRead(work);
          item.classList.toggle("series-work-item--read", nowRead);
          readBtn.classList.toggle("is-read", nowRead);
          readBtn.setAttribute("aria-pressed", String(nowRead));
          syncToolbar();
        };
        if (detailCache.has(work.id)) {
          renderChapterDrawer(drawer, work, detailCache.get(work.id), { onProgressChange: refreshRow, ctx });
          return;
        }
        drawer.replaceChildren(h("p", { class: "muted series-work__chapters-empty", text: "Loading chapters…" }));
        try {
          const detail = await api.works.get(work.id, { signal: ctx.signal });
          if (!detail) throw new Error("empty work detail");
          detailCache.set(work.id, detail);
          if (expandedIds.has(work.id)) {
            renderChapterDrawer(drawer, work, detail, { onProgressChange: refreshRow, ctx });
          }
        } catch (error) {
          if (error?.name === "AbortError") return;
          drawer.replaceChildren(
            h("p", { class: "muted series-work__chapters-empty", text: "Could not load chapters." }),
          );
        }
      }

      expandBtn.addEventListener("click", () => {
        const nextExpanded = !expandedIds.has(work.id);
        if (nextExpanded) expandedIds.add(work.id);
        else expandedIds.delete(work.id);
        item.classList.toggle("is-expanded", nextExpanded);
        drawer.hidden = !nextExpanded;
        expandBtn.setAttribute("aria-expanded", String(nextExpanded));
        expandBtn.setAttribute(
          "aria-label",
          nextExpanded ? `Hide chapters for ${work.title}` : `Show chapters for ${work.title}`,
        );
        if (nextExpanded) void populateDrawer();
      });

      if (expanded) void populateDrawer();

      const actions = h("div", { class: "series-work__actions" }, readBtn, expandBtn, overflow);
      row.append(selectLabel, link, actions);
      item.append(row, drawer);
      return item;
    }

    function renderList() {
      list.replaceChildren(...rendered.map((work, pos) => workRow(work, pos)));
      syncToolbar();
    }

    renderList();

    function renderMore() {
      more.replaceChildren();
      if (!cursor) return;
      const moreButton = h("button", {
        class: "button button--tonal series-work-list__more-button",
        type: "button",
        text: "Load more works",
      });
      moreButton.addEventListener("click", loadMoreWorks);
      more.append(moreButton);
    }

    async function loadMoreWorks() {
      if (!cursor) return;
      const requested = cursor;
      more.replaceChildren(h("p", { class: "muted", text: "Loading more works…" }));
      try {
        const next = await api.series.get(
          seriesId,
          { limit: PAGE_SIZE, cursor: requested },
          { signal: ctx.signal },
        );
        rendered = [...rendered, ...next.works];
        renderList();
        cursor = next.nextCursor;
        ctx.debug?.patch("seriesDetail", {
          id: series.id,
          works: rendered.length,
          nextCursor: cursor,
        });
        renderMore();
      } catch (error) {
        more.replaceChildren();
        workStatus.hidden = false;
        workStatus.replaceChildren(
          errorState({
            title: "Could not load more works",
            text: error?.status === 0 ? "The server is unreachable." : "Unexpected response from the server.",
            onRetry: loadMoreWorks,
          }),
        );
      }
    }

    renderMore();
    ctx.debug?.patch("seriesDetail", {
      id: series.id,
      title: series.title,
      workCount: series.workCount,
      works: rendered.length,
      nextCursor: cursor,
    });
  } catch (error) {
    if (error?.name === "AbortError") return;
    view.replaceChildren(crumbs);
    const page = h("div", { class: "page" });
    page.append(
      errorState({
        title: error?.status === 404 ? "Series not found" : "Could not load this series",
        text: error?.status === 404
          ? "This series is not in your permitted libraries."
          : error?.status === 0
            ? "The server is unreachable."
            : error?.message || "Unexpected response from the server.",
        onRetry: () => renderSeriesDetail(ctx),
      }),
    );
    const backLink = h("p", { class: "muted" }, h("a", { class: "series-notfound-back", attrs: { href: "/series" }, text: "Browse all series" }));
    page.append(backLink);
    view.append(page);
  }
}
