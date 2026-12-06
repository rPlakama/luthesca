/**
 * Luthesca — Series detail (`/series/:id`, wave 2).
 *
 * Canonical series page: hero (cover, title, author, summary, visible work
 * count, media/format badges) plus the works page ordered by `series_order`
 * (NULLs last) then title, which is exactly the server's `GET /api/v1/series/
 * {id}` order. Every work row links to the existing work detail (`/works/{id}`)
 * and its reading progress, so the old `/series/:id → work detail` alias is
 * gone: `/works/:id` remains the work page.
 *
 * Unknown *and* account-invisible series answer a typed 404, rendered as the
 * "Series not found" state with a link back to `/series`.
 *
 * A11y: one `<h1>`, `<h2>` section headings, breadcrumb navigation, list
 * semantics, 48dp rows, tokens only and the shared reduced-motion handling.
 */

import { api } from "../api.js";
import {
  badge,
  clear,
  errorState,
  formatLabel,
  h,
  loadingSkeletonGrid,
  mediaTypeLabel,
  svg,
} from "./ui.js";

const PAGE_SIZE = 100;

/** `2 → "2"`, `13.5 → "13.5"`; drops f64 noise and the 1e18 sentinel. */
function formatOrder(value) {
  const order = Number(value);
  if (!Number.isFinite(order) || Math.abs(order) >= 1e6) return null;
  return String(Number(order.toFixed(2)));
}

function workCountLabel(count) {
  return `${count.toLocaleString()} ${count === 1 ? "work" : "works"}`;
}

/** Small caption for a work row: format + page or chapter count. */
function workMeta(work) {
  const bits = [formatLabel(work.format)];
  if (work.mediaType) bits.push(mediaTypeLabel(work.mediaType));
  if (work.chapterCount > 0) bits.push(`${work.chapterCount} ch.`);
  else if (work.pageCount > 0) bits.push(`${work.pageCount} pp.`);
  return bits.join(" · ");
}

/** One ordered work row; the whole row is the 48dp+ link target. */
function workRow(work) {
  const order = formatOrder(work.seriesOrder);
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
      attrs: order ? { "aria-hidden": "true" } : { "aria-hidden": "true" },
      text: order ? `#${order}` : "—",
    }),
  );
  const text = h("span", { class: "series-work__text" },
    h("span", { class: "series-work__title", text: work.title }),
    h("span", { class: "series-work__meta", text: workMeta(work) }),
  );
  link.append(text, svg("chevron", "series-work__cue"));
  return h("li", {}, link);
}

function buildHero(series) {
  const hero = h("div", { class: "series-hero" });
  const cover = h("div", { class: "series-hero__cover" });
  const frame = h("div", { class: "hero-cover" });
  if (series.coverUrl) {
    const image = h("img", {
      src: series.coverUrl,
      alt: `Cover of ${series.title}`,
      loading: "eager",
      decoding: "async",
    });
    image.addEventListener("error", () => image.remove(), { once: true });
    frame.append(image);
  } else {
    frame.append(
      h("div", { class: "series-hero__cover-placeholder", attrs: { "aria-hidden": "true" } }, svg("toc")),
    );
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
  for (const mediaType of series.mediaTypes) tags.append(badge(mediaTypeLabel(mediaType)));
  for (const format of series.formats) tags.append(badge(formatLabel(format)));
  heading.append(tags);
  hero.append(heading);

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

  try {
    const { series, works, nextCursor } = await api.series.get(
      seriesId,
      { limit: PAGE_SIZE },
      { signal: ctx.signal },
    );
    if (!series) throw new Error("empty response");
    ctx.setTitle(series.title);
    view.replaceChildren(crumbs);
    const page = h("div", { class: "page" });
    const layout = h("div", { class: "series-layout" });
    const aside = h("aside", {
      class: "series-layout__aside",
      attrs: { "aria-label": `About ${series.title}` },
    });
    aside.append(buildHero(series));
    const main = h("section", {
      class: "series-layout__main",
      attrs: { "aria-label": `Works in ${series.title}` },
    });

    const header = h("div", { class: "section__header" });
    header.append(
      h("h2", { class: "section__title", text: "Works" }),
      h("p", {
        class: "section__subtitle",
        text: `${workCountLabel(series.workCount)} · ordered by series order`,
      }),
    );
    const list = h("ol", { class: "chapter-list series-work-list" });
    const more = h("div", { class: "series-work-list__more" });
    const workStatus = h("div", {
      class: "grid-status",
      attrs: { role: "status", "aria-live": "polite" },
    });
    workStatus.hidden = true;
    main.append(header, list, more, workStatus);
    layout.append(aside, main);
    page.append(layout);
    view.append(page);

    let rendered = works;
    list.replaceChildren(...rendered.map(workRow));
    let cursor = nextCursor;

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
        list.replaceChildren(...rendered.map(workRow));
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
