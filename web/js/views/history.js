/**
 * Luthesca — Reading history (T4.3 §B.1.5).
 *
 * §3.2 does not (yet) bless a dedicated history endpoint, so the view tries
 * `GET /api/v1/history` first and falls back to the contract-guaranteed
 * `/api/v1/works?sort=recent` + per-work `progress` when the endpoint is
 * absent (404/410). This keeps the History route functional today and makes
 * the real handler a drop-in upgrade (integration hook for T3.6).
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
  header.append(headerText);
  page.append(header);
  const listHost = h("div", { class: "stack" });
  page.append(listHost);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("History");

  async function load() {
    clear(listHost);
    listHost.append(h("p", { class: "muted", text: "Loading reading history…" }));
    try {
      let entries = [];
      let source = "history";
      try {
        const payload = await api.requestData("/history", { signal: ctx.signal });
        entries = normalizeHistory(payload);
      } catch (error) {
        if (error?.status !== 404 && error?.status !== 410) throw error;
        source = "works-fallback";
        entries = await loadFromWorks(ctx);
      }
      clear(listHost);
      if (entries.length === 0) {
        listHost.append(emptyState({
          title: "No reading history yet",
          text: "Open a title and it will show up here with your progress.",
          icon: "history",
          action: button("Browse library", { variant: "tonal", onClick: () => ctx.navigate("/library") }),
        }));
      } else {
        const timeline = h("div", { class: "stack" });
        for (const entry of entries) timeline.append(historyRow(entry, ctx));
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
      pct: pct(work.progress) / 100,
      openedAt: work.progress?.updatedAt ?? work.updatedAt,
    }));
}

function historyRow(entry, ctx) {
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
  const value = entry.pct > 0 && entry.pct <= 1 ? entry.pct * 100 : entry.pct;
  row.append(progressLinear(Math.max(0, Math.min(100, value || 0)), `${work.title} progress`));
  const actions = h("div", { class: "page-actions" });
  actions.append(button(`Continue Ch. ${entry.chapterIdx}`, {
    variant: "tonal",
    icon: "play",
    onClick: () => ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${entry.chapterIdx}`),
  }));
  row.append(actions);
  return row;
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}
