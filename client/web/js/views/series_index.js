/**
 * Luthesca — Series index (`/series`, wave 2).
 *
 * Browsable list of every series the signed-in account can read: cover (first
 * visible work with a cover, lowest series order), title, author and the
 * visible work count. The `GET /api/v1/series` endpoint is keyset paginated and
 * already ACL-scoped, so this view only renders what the server returns.
 *
 * States: skeleton while loading, an M3 empty state when the account has no
 * visible series, and a retryable error state. Cards are plain `<a>` links (the
 * whole card is the 48dp+ target) with a keyboard-visible M3 focus ring; no
 * inline handlers and no colour-only cues. Tokens only, reduced motion inherits
 * the global T4.2 preference handling.
 */

import { api } from "../api.js";
import { createGeneratedCover } from "./generated_cover.js";
import {
  clear,
  emptyState,
  errorState,
  formatLabel,
  h,
  loadingSkeletonGrid,
  mediaTypeLabel,
  svg,
} from "./ui.js";

const PAGE_SIZE = 60;

/** F3/F4 helper: `2 → "2"`, `13.5 → "13.5"`; drops null/zero, f64 noise/sentinels. */
function formatOrder(value) {
  if (value === null || value === undefined || value === "") return null;
  const order = Number(value);
  if (!Number.isFinite(order) || order === 0 || Math.abs(order) >= 1e6) return null;
  return String(Number(order.toFixed(2)));
}

function seriesMeta(series) {
  const bits = [];
  if (series.author) bits.push(series.author);
  bits.push(`${series.workCount.toLocaleString()} ${series.workCount === 1 ? "work" : "works"}`);
  return bits.join(" · ");
}

function seriesFormats(series) {
  const media = series.mediaTypes.map(mediaTypeLabel);
  const formats = series.formats.map(formatLabel);
  // Cover one compact caption line; the accessible card label carries both.
  return [...media, ...formats].slice(0, 3).join(" · ");
}

/** One M3 series card `<a>`: 2:3 cover + title + author · count caption. */
export function seriesCardLink(series) {
  const meta = seriesMeta(series);
  const formats = seriesFormats(series);
  const card = h("a", {
    class: "series-card",
    attrs: {
      href: `/series/${encodeURIComponent(series.id)}`,
      "aria-label": `${series.title}${series.author ? ` by ${series.author}` : ""} — ${series.workCount} ${series.workCount === 1 ? "work" : "works"}${formats ? `, ${formats}` : ""}`,
    },
  });
  const cover = h("div", { class: "series-card__cover" });
  cover.append(createGeneratedCover({ id: series.id, title: series.title, author: series.author }));
  if (series.coverUrl) {
    const image = h("img", {
      src: series.coverUrl,
      alt: "",
      loading: "lazy",
      decoding: "async",
      attrs: { width: "320", height: "480" },
    });
    image.addEventListener("error", () => image.remove(), { once: true });
    cover.append(image);
  }
  card.append(cover);

  const body = h("div", { class: "series-card__body" });
  body.append(h("h2", { class: "series-card__title", text: series.title }));
  body.append(h("p", { class: "series-card__meta", text: meta }));
  if (formats) body.append(h("p", { class: "series-card__formats", text: formats }));
  card.append(body);
  return card;
}

function seriesCard(series) {
  return h("li", { class: "series-grid__item" }, seriesCardLink(series));
}

/** Render the `/series` index with keyset paging and explicit UI states. */
export async function renderSeriesIndex(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  header.append(
    h("div", { class: "page-header__text" },
      h("h1", { class: "page-title", text: "Series" }),
      h("p", { class: "page-subtitle", text: "Every series in your libraries, ordered by title." }),
    ),
  );
  page.append(header);

  const list = h("ul", { class: "series-grid", attrs: { "aria-label": "Series" } });
  list.hidden = true;
  const skeleton = loadingSkeletonGrid(12, "Loading series");
  const status = h("div", {
    class: "grid-status",
    attrs: { role: "status", "aria-live": "polite" },
  });
  const statusText = h("span", { text: "Loading series…" });
  status.append(statusText);
  const sentinel = h("div", { class: "series-grid__more" });
  page.append(skeleton, list, status, sentinel);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Series");

  const state = { items: [], cursor: null, loading: false, exhausted: false, failed: false };

  function updateStatus() {
    if (state.items.length === 0) {
      statusText.textContent = "";
      return;
    }
    const total = state.items.reduce((sum, entry) => sum + entry.workCount, 0);
    statusText.textContent = `Showing ${state.items.length.toLocaleString()} series · ${total.toLocaleString()} works`;
  }

  function renderMoreButton() {
    sentinel.replaceChildren();
    if (state.exhausted || state.items.length === 0) return;
    const more = h("button", {
      class: "button button--tonal series-grid__more-button",
      type: "button",
      text: state.loading ? "Loading…" : "Load more series",
    });
    more.disabled = state.loading;
    more.addEventListener("click", () => loadMore());
    sentinel.append(more);
  }

  function renderEmpty() {
    list.hidden = true;
    sentinel.replaceChildren();
    status.replaceChildren(
      emptyState({
        title: "No series here yet",
        text: "Series are grouped automatically while scanning. Run a scan from the admin console, then come back.",
        icon: "toc",
      }),
    );
  }

  function renderError(error) {
    state.failed = true;
    list.hidden = true;
    sentinel.replaceChildren();
    status.replaceChildren(
      errorState({
        title: "Could not load series",
        text: error?.status === 403
          ? "You do not have access to this library."
          : error?.status === 0
            ? "The server is unreachable."
            : error?.message || "Unexpected response from the server.",
        onRetry: () => loadMore({ reset: true }),
      }),
    );
  }

  async function loadMore({ reset = false } = {}) {
    if (state.loading) return;
    if (state.exhausted && !reset) return;
    state.loading = true;
    state.failed = false;
    if (reset) {
      state.items = [];
      state.cursor = null;
      state.exhausted = false;
      skeleton.hidden = false;
      list.hidden = true;
      status.replaceChildren(statusText);
    }
    statusText.textContent = "Loading series…";
    renderMoreButton();
    try {
      const result = await api.series.list(
        { limit: PAGE_SIZE, cursor: state.cursor ?? undefined },
        { signal: ctx.signal },
      );
      state.items = state.cursor ? [...state.items, ...result.series] : result.series;
      state.cursor = result.nextCursor;
      state.exhausted = !result.nextCursor;
      skeleton.remove();
      if (state.items.length === 0) {
        renderEmpty();
      } else {
        list.hidden = false;
        list.replaceChildren(...state.items.map(seriesCard));
        updateStatus();
      }
      if (ctx.debug) {
        ctx.debug.patch("series", {
          loaded: state.items.length,
          cursor: state.cursor,
          exhausted: state.exhausted,
        });
      }
    } catch (error) {
      if (error?.name === "AbortError") return;
      renderError(error);
    } finally {
      state.loading = false;
      renderMoreButton();
    }
  }

  await loadMore({ reset: true });
}
