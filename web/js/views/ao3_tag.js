/**
 * Luthesca — Dedicated AO3 Tag Browse View (`/ao3/tags/:tag`).
 *
 * Displays works tagged with `:tag` in either:
 *   - Live AO3 mode (`GET /api/v1/ao3/tags/:tag/works`) with live `#work-filters`
 *     facets and batched "Sort and Filter" sidebar; OR
 *   - Cached-only mode (`local=1`, `GET /api/v1/ao3/cached?tag=:tag&include_facets=1`)
 *     with instant local filtering and zero upstream requests.
 *
 * Syncs all active filter state into the URL via `history.replaceState`.
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { badge, button, clear, emptyState, errorState, formatCount, h } from "./ui.js";
import { ao3ErrorText, normalizeAo3Work, normalizeSession, renderSessionBanner } from "./ao3_session.js";
import { renderAo3WorkCard, tagHref } from "./ao3_cards.js";
import { renderCachedFilterSidebar, renderLiveFilterSidebar } from "./ao3_filters.js";

function toStringArray(val) {
  if (Array.isArray(val)) return val.map((v) => String(v ?? "").trim()).filter(Boolean);
  if (typeof val === "string" && val.trim()) return [val.trim()];
  return [];
}

function extractList(raw, keys) {
  if (Array.isArray(raw)) return raw;
  if (!raw || typeof raw !== "object") return [];
  for (const key of keys) {
    if (Array.isArray(raw[key])) return raw[key];
  }
  return [];
}

/** Renders `/ao3/tags/:tag`. */
export async function renderAo3Tag(ctx) {
  clear(ctx.root);
  const tag = String(ctx.params?.tag ?? "").trim();
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page ao3-page" });
  view.append(page);
  ctx.root.append(view);

  if (!tag) {
    ctx.setTitle("AO3 Tag");
    page.append(errorState({ title: "Missing tag name", text: "Provide an AO3 tag to browse." }));
    return;
  }
  ctx.setTitle(`${tag} · AO3`);

  const q = ctx.query ?? {};
  let localOnly = q.local === "1" || q.local === "true";

  const liveState = {
    sort: String(q.sort ?? "revised_at"),
    direction: String(q.direction ?? "desc"),
    q: String(q.q ?? ""),
    include_tag: toStringArray(q.include_tag),
    exclude_tag: toStringArray(q.exclude_tag),
    complete: String(q.complete ?? ""),
    crossover: String(q.crossover ?? ""),
    words_from: String(q.words_from ?? ""),
    words_to: String(q.words_to ?? ""),
    language: String(q.language ?? ""),
    page: Math.max(1, Number(q.page) || 1),
  };

  const cachedState = {
    q: String(q.q ?? ""),
    sort: ["updated", "fetched", "title", "words"].includes(String(q.sort)) ? String(q.sort) : "updated",
    complete: q.complete === "true" || q.complete === "false" ? String(q.complete) : "",
    rating: String(q.rating ?? ""),
    fandom: String(q.fandom ?? ""),
    author: String(q.author ?? ""),
    tag: String(q.subtag ?? ""),
    language: String(q.language ?? ""),
  };

  let session = normalizeSession(null);
  try {
    session = normalizeSession(await api.ao3.session.get({ signal: ctx.signal }));
  } catch (error) {
    if (error?.name === "AbortError") return;
  }

  // Header controls: Cached-only toggle + Refresh from AO3 button
  const localCheckbox = h("input", { class: "ao3-switch__input", type: "checkbox" });
  localCheckbox.checked = localOnly;
  const localToggle = h("label", { class: "ao3-inline-switch" },
    h("span", { text: "Cached only" }),
    h("span", { class: "ao3-switch__control" },
      localCheckbox,
      h("span", { class: "ao3-switch__track", attrs: { "aria-hidden": "true" } },
        h("span", { class: "ao3-switch__thumb" }),
      ),
    ),
  );

  const refreshBtn = button("Refresh from AO3", {
    variant: "outlined",
    icon: "refresh",
    onClick: () => void load({ forceRefresh: true }),
  });
  refreshBtn.hidden = localOnly;

  const summaryLine = h("p", { class: "page-subtitle", text: "Loading works…" });
  const canonicalWrap = h("div");

  const header = h("header", { class: "page-header" },
    h("div", { class: "page-header__text" },
      h("div", { class: "ao3-chip-row" },
        h("a", {
          class: "button button--text",
          attrs: { href: "/ao3", "data-nav-link": "" },
          text: "← Back to AO3",
        }),
        badge("AO3 Tag"),
      ),
      h("h1", { class: "page-title", text: tag }),
      summaryLine,
    ),
    h("div", { class: "page-actions ao3-tag-header-controls" },
      localToggle,
      refreshBtn,
    ),
  );

  page.append(header);
  const banner = renderSessionBanner(session, ctx);
  if (banner) page.append(banner);
  page.append(canonicalWrap);

  const mainCol = h("div", { class: "ao3-browse-main" });
  const listWrap = h("div", { class: "ao3-work-list" });
  const pagerWrap = h("div", { class: "ao3-pager" });
  mainCol.append(listWrap, pagerWrap);

  const sidebarSlot = h("div", { class: "ao3-browse-sidebar" });
  const layout = h("div", { class: "ao3-browse-layout" }, mainCol, sidebarSlot);
  page.append(layout);

  function syncUrl() {
    const params = new URLSearchParams();
    if (localOnly) {
      params.set("local", "1");
      if (cachedState.q) params.set("q", cachedState.q);
      if (cachedState.sort && cachedState.sort !== "updated") params.set("sort", cachedState.sort);
      if (cachedState.complete) params.set("complete", cachedState.complete);
      if (cachedState.rating) params.set("rating", cachedState.rating);
      if (cachedState.fandom) params.set("fandom", cachedState.fandom);
      if (cachedState.author) params.set("author", cachedState.author);
      if (cachedState.tag) params.set("subtag", cachedState.tag);
      if (cachedState.language) params.set("language", cachedState.language);
    } else {
      if (liveState.sort && liveState.sort !== "revised_at") params.set("sort", liveState.sort);
      if (liveState.direction && liveState.direction !== "desc") params.set("direction", liveState.direction);
      if (liveState.q) params.set("q", liveState.q);
      for (const t of liveState.include_tag) params.append("include_tag", t);
      for (const t of liveState.exclude_tag) params.append("exclude_tag", t);
      if (liveState.complete) params.set("complete", liveState.complete);
      if (liveState.crossover) params.set("crossover", liveState.crossover);
      if (liveState.words_from) params.set("words_from", liveState.words_from);
      if (liveState.words_to) params.set("words_to", liveState.words_to);
      if (liveState.language) params.set("language", liveState.language);
      if (liveState.page > 1) params.set("page", String(liveState.page));
    }
    const qs = params.toString();
    try {
      history.replaceState({}, "", qs ? `${tagHref(tag)}?${qs}` : tagHref(tag));
    } catch { /* ignore */ }
  }

  localCheckbox.addEventListener("change", () => {
    localOnly = localCheckbox.checked;
    refreshBtn.hidden = localOnly;
    syncUrl();
    void load();
  });

  async function load({ forceRefresh = false } = {}) {
    clear(listWrap);
    clear(pagerWrap);
    clear(canonicalWrap);
    listWrap.append(h("p", { class: "muted", text: localOnly ? "Filtering cached works…" : "Loading works from AO3…" }));

    if (localOnly) {
      await loadCached();
    } else {
      await loadLive(forceRefresh);
    }
  }

  async function loadLive(forceRefresh) {
    try {
      const res = await api.ao3.tagWorks(tag, {
        sort: liveState.sort || undefined,
        direction: liveState.direction || undefined,
        q: liveState.q || undefined,
        include_tag: liveState.include_tag.length > 0 ? liveState.include_tag : undefined,
        exclude_tag: liveState.exclude_tag.length > 0 ? liveState.exclude_tag : undefined,
        complete: liveState.complete || undefined,
        crossover: liveState.crossover || undefined,
        words_from: liveState.words_from || undefined,
        words_to: liveState.words_to || undefined,
        language: liveState.language || undefined,
        page: liveState.page,
        refresh: forceRefresh ? "1" : undefined,
      }, { signal: ctx.signal });

      const items = extractList(res, ["works", "results", "items"]).map(normalizeAo3Work).filter(Boolean);
      const total = res?.total ?? res?.total_results ?? null;
      const hasNext = Boolean(res?.has_next ?? res?.hasNext ?? (items.length >= 20));
      const canonical = String(res?.canonical_tag ?? res?.canonicalTag ?? "").trim();

      if (canonical && canonical.toLowerCase() !== tag.toLowerCase()) {
        canonicalWrap.append(
          h("aside", { class: "ao3-canonical-banner", attrs: { role: "status" } },
            h("span", { text: `“${tag}” is a synonym of the canonical AO3 tag “${canonical}”.` }),
            h("a", {
              class: "button button--tonal",
              attrs: { href: tagHref(canonical), "data-nav-link": "" },
              text: `Browse “${canonical}”`,
            }),
          ),
        );
      }

      summaryLine.textContent = res?.summary
        ? String(res.summary)
        : (total !== null ? `${formatCount(total)} works · Page ${liveState.page}` : `Page ${liveState.page}`);

      clear(sidebarSlot);
      sidebarSlot.append(
        renderLiveFilterSidebar({
          facets: res?.facets ?? {},
          state: liveState,
          signal: ctx.signal,
          onApply: (next) => {
            Object.assign(liveState, next, { page: 1 });
            syncUrl();
            void load();
          },
          onClear: () => {
            Object.assign(liveState, {
              sort: "revised_at",
              direction: "desc",
              q: "",
              include_tag: [],
              exclude_tag: [],
              complete: "",
              crossover: "",
              words_from: "",
              words_to: "",
              language: "",
              page: 1,
            });
            syncUrl();
            void load();
          },
        }),
      );

      clear(listWrap);
      if (items.length === 0) {
        listWrap.append(emptyState({
          title: "No works matched these filters",
          text: "Try clearing some included/excluded tags or broadening your options.",
          icon: "filter",
        }));
        return;
      }

      for (const work of items) listWrap.append(renderAo3WorkCard(work, ctx));

      pagerWrap.append(
        button("Previous", {
          variant: "outlined",
          icon: "chevron-left",
          attrs: { disabled: liveState.page <= 1 ? "" : null },
          onClick: () => {
            if (liveState.page <= 1) return;
            liveState.page -= 1;
            syncUrl();
            void load();
          },
        }),
        h("span", { class: "muted", text: `Page ${liveState.page}` }),
        button("Next", {
          variant: "outlined",
          icon: "chevron-right",
          attrs: { disabled: !hasNext ? "" : null },
          onClick: () => {
            liveState.page += 1;
            syncUrl();
            void load();
          },
        }),
      );
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(listWrap);
      summaryLine.textContent = "Could not load works from AO3.";
      listWrap.append(errorState({
        title: "Could not load tag works",
        text: ao3ErrorText(error),
        onRetry: () => void load({ forceRefresh }),
      }));
    }
  }

  async function loadCached() {
    try {
      const res = await api.ao3.cached({
        tag: cachedState.tag || tag,
        q: cachedState.q || undefined,
        sort: cachedState.sort || undefined,
        complete: cachedState.complete || undefined,
        rating: cachedState.rating || undefined,
        fandom: cachedState.fandom || undefined,
        author: cachedState.author || undefined,
        language: cachedState.language || undefined,
        include_facets: 1,
        limit: 100,
      }, { signal: ctx.signal });

      const items = extractList(res, ["works", "items", "cached"]).map(normalizeAo3Work).filter(Boolean);
      summaryLine.textContent = `${formatCount(items.length)} cached work${items.length === 1 ? "" : "s"}`;

      clear(sidebarSlot);
      sidebarSlot.append(
        renderCachedFilterSidebar({
          facets: res?.facets ?? {},
          state: cachedState,
          onChange: (next) => {
            Object.assign(cachedState, next);
            syncUrl();
            void loadCached();
          },
          onClear: () => {
            Object.assign(cachedState, {
              q: "",
              sort: "updated",
              complete: "",
              rating: "",
              fandom: "",
              author: "",
              tag: "",
              language: "",
            });
            syncUrl();
            void loadCached();
          },
        }),
      );

      clear(listWrap);
      if (items.length === 0) {
        listWrap.append(emptyState({
          title: "No cached works match this tag",
          text: "Switch off “Cached only” to browse live works on AO3.",
          icon: "archive",
        }));
        return;
      }

      for (const work of items) listWrap.append(renderAo3WorkCard(work, ctx));
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(listWrap);
      summaryLine.textContent = "Could not load cached works.";
      listWrap.append(errorState({
        title: "Could not filter cached works",
        text: ao3ErrorText(error),
        onRetry: () => void loadCached(),
      }));
    }
  }

  await load();
}

export default renderAo3Tag;
