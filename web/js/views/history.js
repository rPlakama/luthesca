/**
 * Luthesca — Reading history (T4.3 §B.1.5).
 *
 * Reads `GET /api/v1/history` (deduplicated per-work reading history, newest
 * first), lets the user remove one title (`DELETE /api/v1/history/{work_id}`)
 * or clear their history (`DELETE /api/v1/history`), and retains a sorted
 * `/works` fallback for compatibility if an older server returns 404/410.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import {
  button,
  clear,
  emptyState,
  errorState,
  formatTime,
  h,
  mediaTypeLabel,
  pct,
  progressLinear,
} from "./ui.js";
import { normalizeHistory } from "./normalize.js";

export async function renderHistory(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  headerText.append(
    h("h1", { class: "page-title", text: "History" }),
    h("p", { class: "page-subtitle", text: "Everything you opened recently, newest first." }),
  );
  const headerActions = h("div", { class: "page-actions" });
  header.append(headerText, headerActions);
  page.append(header);
  const listHost = h("div", { class: "stack" });
  page.append(listHost);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("History");

  async function load() {
    clear(listHost);
    clear(headerActions);
    listHost.append(h("p", { class: "muted", text: "Loading reading history…" }));
    try {
      let entries = [];
      let source = "history";
      try {
        const payload = await api.history.list({ limit: 100 }, { signal: ctx.signal });
        entries = normalizeHistory(payload);
      } catch (error) {
        if (error?.status !== 404 && error?.status !== 410) throw error;
        source = "works-fallback";
        entries = await loadFromWorks(ctx);
      }
      clear(listHost);
      if (source === "history" && entries.length > 0) {
        headerActions.append(button("Clear history", {
          variant: "outlined",
          icon: "trash",
          onClick: async () => {
            try {
              await api.history.clear({ signal: ctx.signal });
              ctx.shell?.notify("Reading history cleared.");
              await load();
            } catch (error) {
              ctx.shell?.reportError(error, "Could not clear history.");
            }
          },
        }));
      }
      if (entries.length === 0) {
        listHost.append(emptyState({
          title: "No reading history yet",
          text: "Open a title and it will show up here with your progress.",
          icon: "history",
          action: button("Browse library", { variant: "tonal", onClick: () => ctx.navigate("/library") }),
        }));
      } else {
        const timeline = h("div", { class: "stack" });
        for (const entry of entries) {
          timeline.append(historyRow(entry, ctx, {
            canRemove: source === "history",
            onRemoved: () => load(),
          }));
        }
        listHost.append(timeline);
      }
      if (ctx.debug) ctx.debug.patch("history", { count: entries.length, source });
    } catch (error) {
      clear(listHost);
      listHost.append(errorState({
        title: "Could not load history",
        text: errorText(error),
        onRetry: () => load(),
      }));
    }
  }

  await load();
  return () => {};
}

async function loadFromWorks(ctx) {
  const result = await api.works.list({ sort: "updated", limit: 40 }, { signal: ctx.signal });
  return result.works
    .filter((work) => work.progress && (work.progress.updatedAt || pct(work.progress) > 0))
    .map((work) => ({
      workId: work.id,
      work,
      chapterIdx: work.progress?.chapterIdx ?? 1,
      pageIdx: work.progress?.pageIdx ?? 0,
      // `pct()` returns 0..100; history rows carry a 0..1 fraction.
      pct: pct(work.progress) / 100,
      openedAt: work.progress?.updatedAt ?? work.updatedAt,
    }))
    .sort((left, right) => Number(right.openedAt ?? 0) - Number(left.openedAt ?? 0));
}

/**
 * Whole-work reading percentage (0..100) for a history row.
 *
 * On the P2 contract `HistoryEntryView.pct` is the work-level `total_pct` (a
 * 0..1 fraction even though the field keeps the legacy name), so it is scaled
 * exactly once. Fallbacks: the nested normalized `work.progress.totalPct`, then
 * the nested legacy chapter-relative `progress.pct` for pre-P2 servers.
 */
function historyPercent(entry) {
  for (const candidate of [entry?.pct, entry?.work?.progress?.totalPct, entry?.work?.progress?.pct]) {
    const percent = percentFromFraction(candidate);
    if (percent > 0) return percent;
  }
  return 0;
}

/** 0..1 wire fraction → 0..100 percentage; tolerates an already-scaled payload. */
function percentFromFraction(value) {
  const number = Number(value);
  if (!Number.isFinite(number) || number <= 0) return 0;
  return Math.max(0, Math.min(100, number <= 1 ? number * 100 : number));
}

/** `Continue Ch. N · X%` where X is whole-work progress; pages keep their label. */
function continueLabelFor(work, entry, workPercent) {
  if (work.renderPipeline === "pages") {
    return `Continue Page ${Math.max(1, (Number(entry.pageIdx) || 0) + 1)}`;
  }
  const chapter = Math.max(1, Number(entry.chapterIdx) || 1);
  const suffix = workPercent > 0 ? ` · ${Math.round(workPercent)}%` : "";
  return `Continue Ch. ${chapter}${suffix}`;
}

function historyRow(entry, ctx, { canRemove = false, onRemoved = null } = {}) {
  const work = entry.work ?? { id: entry.workId, title: entry.workId };
  const row = h("div", { class: "settings-card" });
  const head = h("div", { class: "cluster" });
  head.append(
    h("a", {
      class: "settings-card__title",
      href: `/works/${encodeURIComponent(work.id)}`,
      text: work.title ?? "Untitled",
    }),
    h("span", { class: "badge", text: mediaTypeLabel(work.mediaType) }),
    h("span", { class: "muted", text: formatTime(entry.openedAt) }),
  );
  row.append(head);
  if (work.author) row.append(h("p", { class: "field__hint", text: work.author }));
  const workPercent = historyPercent(entry);
  row.append(progressLinear(workPercent, `${work.title} progress`));
  const actions = h("div", { class: "page-actions" });
  const isPages = work.renderPipeline === "pages";
  const continueLabel = continueLabelFor(work, entry, workPercent);
  const continueHref = isPages
    ? `/reader/${encodeURIComponent(work.id)}`
    : `/reader/${encodeURIComponent(work.id)}?chapter=${entry.chapterIdx}`;
  actions.append(button(continueLabel, {
    variant: "tonal",
    icon: "play",
    onClick: () => ctx.navigate(continueHref),
  }));
  if (canRemove) {
    actions.append(button("Remove", {
      variant: "text",
      icon: "close",
      onClick: async () => {
        try {
          await api.history.remove(work.id, { signal: ctx.signal });
          await onRemoved?.();
        } catch (error) {
          ctx.shell?.reportError(error, "Could not remove history entry.");
        }
      },
    }));
  }
  row.append(actions);
  return row;
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}
