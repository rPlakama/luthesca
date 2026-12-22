/**
 * Luthesca — Likes view (`/likes`).
 *
 * Web counterpart of the Mobile `LikesScreen`: lists every work the signed-in
 * account has hearted (`GET /api/v1/likes`, newest like first) as an adaptive
 * M3 work-card grid. Likes are private account state and are filtered
 * server-side to works the account can still read, so a revoked library grant
 * silently drops its works from this page.
 *
 * States: loading skeleton, error with retry, empty ("No likes yet"), grid.
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { workCard } from "./library.js";
import { button, clear, emptyState, errorState, h, loadingSkeletonGrid } from "./ui.js";

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 0) return "The server is unreachable.";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 403) return "This account cannot read liked works right now.";
  return error.message || "Unexpected response from the server.";
}

/** Render `/likes`. */
export async function renderLikes(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  headerText.append(
    h("h1", { class: "page-title", text: "Likes" }),
    h("p", {
      class: "page-subtitle",
      text: "Works you hearted. Tap the heart on any work to save it here.",
    }),
  );
  const actions = h("div", { class: "page-actions" });
  actions.append(
    button("Browse library", {
      variant: "tonal",
      icon: "library",
      onClick: () => ctx.navigate("/library"),
    }),
    button("Refresh", {
      variant: "outlined",
      icon: "refresh",
      onClick: () => void load(),
    }),
  );
  header.append(headerText, actions);
  page.append(header);

  const body = h("div", { class: "likes-body" });
  page.append(body);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Likes");

  let disposed = false;
  let requestSeq = 0;
  ctx.onDispose?.(() => { disposed = true; });

  async function load() {
    const seq = ++requestSeq;
    clear(body);
    body.append(loadingSkeletonGrid(8, "Loading liked works"));
    try {
      const works = await api.likes.list({}, { signal: ctx.signal });
      if (disposed || seq !== requestSeq || ctx.signal?.aborted) return;
      clear(body);
      if (works.length === 0) {
        body.append(emptyState({
          title: "No likes yet",
          text: "Tap the heart on any work to save it here.",
          icon: "heart",
          action: button("Browse library", { variant: "tonal", onClick: () => ctx.navigate("/library") }),
        }));
      } else {
        const grid = h("div", { class: "library-grid", attrs: { "aria-label": "Liked works" } });
        for (const work of works) grid.append(workCard(work));
        body.append(grid);
      }
      ctx.debug?.patch("likes", { count: works.length });
    } catch (error) {
      if (error?.name === "AbortError" || disposed || seq !== requestSeq) return;
      clear(body);
      body.append(errorState({
        title: "Could not load your likes",
        text: errorText(error),
        onRetry: () => { void load(); },
      }));
    }
  }

  await load();
  return () => { disposed = true; };
}

export default renderLikes;
