/**
 * Luthesca — Home dashboard with horizontal scrolling shelves.
 *
 * Composes the Home welcome header and two single-row horizontal shelves
 * ("Continue reading" and "Recently added") powered by `createShelf`, keeping
 * mobile and desktop card density consistent without vertical row wrapping.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api, pickList } from "../api.js";
import { createGeneratedCover } from "./generated_cover.js";
import { normalizeHistory } from "./normalize.js";
import { workCard } from "./library.js";
import { createShelf } from "./shelf.js";
import {
  button,
  clear,
  emptyState,
  errorState,
  h,
  progressLinear,
  svg,
} from "./ui.js";

const CONTINUE_FETCH_LIMIT = 24;
const CONTINUE_LIMIT = 12;
const RECENT_LIMIT = 16;

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 0) return "The server is unreachable.";
  if (error.status === 401) return "Your session expired.";
  return error.message || "Unexpected response from the server.";
}

function ao3ContinueCard(item) {
  const work = item?.work ?? item ?? {};
  const workId = String(
    item?.progress?.work_id
    ?? item?.progress?.workId
    ?? item?.ao3_work_id
    ?? item?.ao3WorkId
    ?? work.ao3_work_id
    ?? work.ao3WorkId
    ?? item?.work_id
    ?? work.id
    ?? "",
  ).trim();
  const title = String(work.title ?? item?.title ?? "Untitled");
  const author = work.author ?? item?.author ?? (Array.isArray(work.authors) ? work.authors.join(", ") : "");
  const chapterIdx = Math.max(1, Number(item?.chapter_idx ?? item?.chapterIdx ?? item?.progress?.chapter_idx ?? 1) || 1);
  const chapterCount = Number(work.chapter_count ?? work.chapterCount ?? work.chapters_posted ?? item?.chapter_count ?? 0) || 0;
  const rawPct = Number(item?.total_pct ?? item?.pct ?? item?.progress?.total_pct ?? item?.progress?.pct ?? 0);
  const percent = Number.isFinite(rawPct) && rawPct > 0
    ? Math.max(0, Math.min(100, rawPct <= 1 ? rawPct * 100 : rawPct))
    : (chapterCount > 1 ? Math.round((chapterIdx / chapterCount) * 100) : 0);
  const chapterText = chapterCount > 0 ? `Ch. ${chapterIdx}/${chapterCount}` : `Ch. ${chapterIdx}`;

  const card = h("a", {
    class: "work-card ao3-card",
    attrs: {
      href: workId ? `/ao3/read/${encodeURIComponent(workId)}/${chapterIdx}` : "/ao3",
      "aria-label": `${title}${author ? ` by ${author}` : ""} — AO3, ${chapterText}`,
    },
  });
  const cover = h("div", { class: "work-card__cover ao3-card__cover" },
    createGeneratedCover({ id: `ao3-${workId || title}`, title, author, badgeText: "AO3" }),
    h("span", { class: "ao3-card__chapter", text: chapterText }),
  );
  const body = h("div", { class: "work-card__body" },
    h("span", { class: "work-card__title", text: title }),
    author ? h("span", { class: "work-card__author", text: author }) : null,
    percent > 0 ? progressLinear(percent, `${title} progress`) : null,
  );
  card.append(cover, body);
  return card;
}

/** Render the Home dashboard: horizontal Continue reading + AO3 + Recently added shelves. */
export async function renderHome(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });

  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  headerText.append(
    h("h1", { class: "page-title", text: "Home" }),
    h("p", { class: "page-subtitle", text: `Welcome back, ${ctx.account?.displayName || ctx.account?.username || "reader"}.` }),
  );
  const actions = h("div", { class: "page-actions" });
  actions.append(
    button("Browse library", {
      variant: "tonal",
      icon: "library",
      onClick: () => ctx.navigate("/library"),
    }),
    button("Search", {
      variant: "outlined",
      icon: "search",
      onClick: () => ctx.openSearch?.(""),
    }),
  );
  header.append(headerText, actions);
  page.append(header);

  const sections = h("div", { class: "view" });
  const continueShelf = createShelf({
    id: "continue",
    title: "Continue reading",
    subtitle: "Pick up where you left off",
    icon: "book",
  });
  const continueAo3Shelf = createShelf({
    id: "continue-ao3",
    title: "Continue reading (AO3)",
    subtitle: "Pick up your AO3 works where you left off",
    icon: "archive",
  });
  const recentShelf = createShelf({
    id: "recent",
    title: "Recently added",
    subtitle: "Fresh scans from your libraries",
    icon: "plus",
  });
  continueShelf.setHidden(true);
  continueAo3Shelf.setHidden(true);
  recentShelf.setLoading(6, "Loading your catalog");
  sections.append(continueShelf.element, continueAo3Shelf.element, recentShelf.element);

  page.append(sections);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Home");

  let disposed = false;
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    continueShelf.destroy();
    continueAo3Shelf.destroy();
    recentShelf.destroy();
  };
  ctx.onDispose?.(dispose);

  const ao3Enabled = Boolean(ctx.features?.ao3Enabled);
  async function loadLocalContinue() {
    try {
      const res = await api.history.continueReading({ limit: CONTINUE_LIMIT }, { signal: ctx.signal });
      return res.works.slice(0, CONTINUE_LIMIT);
    } catch (error) {
      if (error?.name === "AbortError") throw error;
      if (error?.status !== 404 && error?.status !== 410) throw error;
      // Fallback for older servers or mock fixtures without `/history/continue`.
      const raw = await api.history.list({ limit: CONTINUE_FETCH_LIMIT }, { signal: ctx.signal });
      return normalizeHistory(raw)
        .filter((entry) => !entry.isAo3)
        .map((entry) => entry.work)
        .filter((work) => work && !work.progress?.completed)
        .slice(0, CONTINUE_LIMIT);
    }
  }
  try {
    const [continueResult, ao3ContinueResult, recentResult] = await Promise.allSettled([
      loadLocalContinue(),
      ao3Enabled
        ? api.ao3.continueReading({ limit: CONTINUE_LIMIT }, { signal: ctx.signal })
        : Promise.resolve(null),
      api.works.list({ sort: "added", limit: RECENT_LIMIT }, { signal: ctx.signal }),
    ]);
    if (disposed || ctx.signal?.aborted) return dispose;

    const inProgress = continueResult.status === "fulfilled"
      ? continueResult.value
      : [];

    if (inProgress.length > 0) {
      continueShelf.setHidden(false);
      continueShelf.setItems(inProgress.map((work) => workCard(work)));
    } else {
      continueShelf.setHidden(true);
    }

    const ao3Items = ao3Enabled && ao3ContinueResult.status === "fulfilled" && ao3ContinueResult.value
      ? pickList(ao3ContinueResult.value, ["works", "items", "entries", "continue"]).slice(0, CONTINUE_LIMIT)
      : [];
    if (ao3Items.length > 0) {
      continueAo3Shelf.setHidden(false);
      continueAo3Shelf.setItems(ao3Items.map((item) => ao3ContinueCard(item)));
    } else {
      continueAo3Shelf.setHidden(true);
    }

    if (recentResult.status === "rejected") {
      const error = recentResult.reason;
      if (error?.name === "AbortError") return dispose;
      recentShelf.setContent(
        errorState({
          title: "Could not load your catalog",
          text: errorText(error),
          onRetry: () => renderHome(ctx),
        }),
      );
    } else {
      const recent = (recentResult.value?.works ?? []).slice(0, RECENT_LIMIT);
      if (recent.length === 0) {
        recentShelf.setContent(
          emptyState({
            title: "Your library is empty",
            text: "Add a library root in the admin console and run a scan, or ask an administrator for access.",
            icon: "library",
            action: ctx.account?.role === "admin"
              ? button("Open admin console", { variant: "tonal", onClick: () => ctx.navigate("/admin") })
              : null,
          }),
        );
      } else {
        recentShelf.setItems(recent.map((work) => workCard(work)));
      }
    }

    ctx.debug?.patch("home", {
      ready: true,
      continueCount: inProgress.length,
      continueAo3Count: ao3Items.length,
      recentCount: recentResult.status === "fulfilled" ? Math.min(RECENT_LIMIT, (recentResult.value?.works ?? []).length) : 0,
      shelves: {
        continue: continueShelf.snapshot(),
        continueAo3: continueAo3Shelf.snapshot(),
        recent: recentShelf.snapshot(),
      },
    });
  } catch (error) {
    if (disposed || ctx.signal?.aborted || error?.name === "AbortError") return dispose;
    recentShelf.setContent(
      errorState({
        title: "Could not load your catalog",
        text: errorText(error),
        onRetry: () => renderHome(ctx),
      }),
    );
  }

  return dispose;
}

export default renderHome;
