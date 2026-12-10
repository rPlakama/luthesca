/**
 * Luthesca — Home dashboard with horizontal scrolling shelves.
 *
 * Composes the Home welcome header and two single-row horizontal shelves
 * ("Continue reading" and "Recently added") powered by `createShelf`, keeping
 * mobile and desktop card density consistent without vertical row wrapping.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { normalizeHistory } from "./normalize.js";
import { workCard } from "./library.js";
import { createShelf } from "./shelf.js";
import {
  button,
  clear,
  emptyState,
  errorState,
  h,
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

/** Render the Home dashboard: horizontal Continue reading + Recently added shelves. */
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
  const recentShelf = createShelf({
    id: "recent",
    title: "Recently added",
    subtitle: "Fresh scans from your libraries",
    icon: "plus",
  });
  continueShelf.setHidden(true);
  recentShelf.setLoading(6, "Loading your catalog");
  sections.append(continueShelf.element, recentShelf.element);

  page.append(sections);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Home");

  let disposed = false;
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    continueShelf.destroy();
    recentShelf.destroy();
  };
  ctx.onDispose?.(dispose);

  try {
    const [continueResult, recentResult] = await Promise.allSettled([
      api.history.list({ limit: CONTINUE_FETCH_LIMIT }, { signal: ctx.signal }),
      api.works.list({ sort: "added", limit: RECENT_LIMIT }, { signal: ctx.signal }),
    ]);
    if (disposed || ctx.signal?.aborted) return dispose;

    const inProgress = continueResult.status === "fulfilled"
      ? normalizeHistory(continueResult.value)
        .map((entry) => entry.work)
        .filter((work) => work && !work.progress?.completed)
        .slice(0, CONTINUE_LIMIT)
      : [];

    if (inProgress.length > 0) {
      continueShelf.setHidden(false);
      continueShelf.setItems(inProgress.map((work) => workCard(work)));
    } else {
      continueShelf.setHidden(true);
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
      recentCount: recentResult.status === "fulfilled" ? Math.min(RECENT_LIMIT, (recentResult.value?.works ?? []).length) : 0,
      shelves: {
        continue: continueShelf.snapshot(),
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
