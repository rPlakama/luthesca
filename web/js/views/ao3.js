/**
 * Luthesca — AO3 Hub (`/ao3`).
 *
 * Five-tab surface:
 *   1. Cached Library (`GET /api/v1/ao3/cached`)
 *   2. Search & Browse with Sort/Filter + Autocomplete (`GET /api/v1/ao3/search`)
 *   3. Fandoms & Tags (`GET /api/v1/ao3/fandoms`, `GET /api/v1/ao3/tags`)
 *   4. My Lists: Bookmarks, Subscriptions, Marked for Later, History (`GET /api/v1/ao3/lists/:kind`)
 *   5. Audit Log (`GET /api/v1/ao3/audit`)
 *
 * Includes a non-blocking "Sign in to AO3" banner, quick open-by-ID/URL bar,
 * and Translation Settings trigger when translation is enabled.
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import {
  badge, button, clear, emptyState, errorState, formatCount, formatTime, h,
  pct, progressLinear, svg,
} from "./ui.js";
import {
  ao3ErrorText, normalizeAo3Work, normalizeSession, renderSanitizedHtml, renderSessionBanner,
} from "./ao3_session.js";
import { openTranslateSettingsDialog } from "./ao3_translate.js";

const TABS = [
  { id: "cached", label: "Cached Library", icon: "library" },
  { id: "search", label: "Search & Browse", icon: "search" },
  { id: "fandoms", label: "Fandoms & Tags", icon: "filter" },
  { id: "lists", label: "My Lists", icon: "bookmark" },
  { id: "audit", label: "Audit Log", icon: "history" },
];

const SORT_OPTIONS = [
  { value: "revised_at", label: "Date Updated" },
  { value: "kudos_count", label: "Kudos" },
  { value: "bookmarks_count", label: "Bookmarks" },
  { value: "hits", label: "Hits" },
  { value: "word_count", label: "Word Count" },
  { value: "created_at", label: "Date Posted" },
  { value: "title_to_sort_on", label: "Title" },
];

const RATING_OPTIONS = [
  { value: "", label: "Any rating" },
  { value: "10", label: "General Audiences" },
  { value: "11", label: "Teen And Up Audiences" },
  { value: "12", label: "Mature" },
  { value: "13", label: "Explicit" },
  { value: "9", label: "Not Rated" },
];

const MEDIA_OPTIONS = [
  "Anime & Manga", "Books & Literature", "Cartoons & Comics & Graphic Novels",
  "Celebrities & Real People", "Movies", "Music & Bands", "Other Media",
  "Theater", "TV Shows", "Video Games", "Uncategorized Fandoms",
];

const LIST_KINDS = [
  { id: "bookmarks", label: "Bookmarks" },
  { id: "subscriptions", label: "Subscriptions" },
  { id: "marked-for-later", label: "Marked for Later" },
  { id: "history", label: "History" },
];

function parseWorkIdInput(raw) {
  const text = String(raw ?? "").trim();
  if (/^\d+$/.test(text)) return text;
  const match = text.match(/\/works\/(\d+)/i);
  return match ? match[1] : null;
}

function workListCard(work, ctx) {
  const resumeCh = Number(work.progress?.chapter_idx ?? work.progress?.chapterIdx ?? 0) || 0;
  const progressVal = pct(work.progress);
  const workHref = `/ao3/works/${encodeURIComponent(work.id)}`;
  const readHref = `/ao3/read/${encodeURIComponent(work.id)}/${resumeCh > 0 ? resumeCh : 1}`;

  const card = h("article", { class: "ao3-work-card" });
  const titleLink = h("a", {
    class: "ao3-work-card__title",
    attrs: { href: workHref },
    text: work.title,
    on: {
      click: (event) => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        ctx.navigate(workHref);
      },
    },
  });

  const badges = h("div", { class: "ao3-chip-row" },
    work.rating ? badge(work.rating) : null,
    work.complete === true ? badge("Complete", "ok") : (work.complete === false ? badge("WIP", "warn") : null),
    work.restricted ? badge("Restricted", "warn") : null,
  );

  const metaParts = [];
  if (work.wordCount !== null) metaParts.push(`${formatCount(work.wordCount)} words`);
  metaParts.push(`${work.chapterCount} ch.`);
  if (work.kudos !== null) metaParts.push(`${formatCount(work.kudos)} kudos`);
  if (work.language) metaParts.push(work.language);

  card.append(
    h("div", { class: "ao3-work-card__head" },
      h("div", { class: "ao3-work-card__titles" },
        titleLink,
        h("p", { class: "ao3-work-card__author muted", text: `by ${work.authorLine}` }),
      ),
      badges,
    ),
  );

  if (work.fandoms.length > 0) {
    card.append(h("p", { class: "ao3-work-card__fandoms", text: work.fandoms.slice(0, 3).join(" · ") }));
  }

  if (work.summary) {
    const snippet = h("div", { class: "ao3-work-card__summary" });
    renderSanitizedHtml(snippet, work.summary);
    card.append(snippet);
  }

  const tags = [...work.relationships.slice(0, 2), ...work.characters.slice(0, 3), ...work.additionalTags.slice(0, 4)];
  if (tags.length > 0) {
    const tagRow = h("div", { class: "ao3-chip-row" });
    for (const tag of tags) {
      tagRow.append(h("span", { class: "ao3-tag-chip ao3-tag-chip--static", text: tag }));
    }
    card.append(tagRow);
  }

  if (progressVal > 0 || resumeCh > 0) {
    card.append(
      h("div", { class: "ao3-work-card__progress" },
        progressLinear(progressVal, `Reading progress for ${work.title}`),
        h("span", { class: "muted", text: resumeCh > 0 ? `Ch. ${resumeCh}` : `${Math.round(progressVal)}%` }),
      ),
    );
  }

  card.append(
    h("div", { class: "ao3-work-card__foot" },
      h("span", { class: "muted", text: metaParts.join(" · ") }),
      h("div", { class: "ao3-actions-row" },
        button("Details", { variant: "text", onClick: () => ctx.navigate(workHref) }),
        button(resumeCh > 1 ? `Continue Ch. ${resumeCh}` : "Read", {
          variant: "tonal",
          icon: "play",
          onClick: () => ctx.navigate(readHref),
        }),
      ),
    ),
  );
  return card;
}

/** Renders `/ao3`. */
export async function renderAo3(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page ao3-page" });
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("AO3");

  const validTab = (id) => (TABS.some((t) => t.id === id) ? id : "cached");
  let activeTab = validTab(ctx.query?.tab);
  let activeListKind = LIST_KINDS.some((k) => k.id === ctx.query?.list) ? ctx.query.list : "bookmarks";
  let session = normalizeSession(null);

  const searchState = {
    q: String(ctx.query?.q ?? ""),
    tag: String(ctx.query?.tag ?? ""),
    sort: String(ctx.query?.sort ?? "revised_at"),
    rating: String(ctx.query?.rating ?? ""),
    complete: String(ctx.query?.complete ?? ""),
    language: String(ctx.query?.language ?? ""),
    page: Math.max(1, Number(ctx.query?.page) || 1),
  };

  try {
    const rawSession = await api.ao3.session.get({ signal: ctx.signal });
    session = normalizeSession(rawSession);
  } catch (error) {
    if (error?.name === "AbortError") return;
  }

  // Quick open by ID / URL
  const quickInput = h("input", {
    class: "text-field ao3-quick-input",
    type: "search",
    attrs: { placeholder: "Open AO3 work ID or URL…", "aria-label": "Open AO3 work by ID or URL" },
  });
  const quickForm = h("form", { class: "ao3-quick-form" },
    quickInput,
    button("Open", { variant: "outlined", type: "submit" }),
  );
  quickForm.addEventListener("submit", (event) => {
    event.preventDefault();
    const id = parseWorkIdInput(quickInput.value);
    if (!id) {
      ctx.shell.notify("Enter an AO3 numeric work ID or archiveofourown.org/works/… URL.", { error: true });
      return;
    }
    ctx.navigate(`/ao3/works/${encodeURIComponent(id)}`);
  });

  const headerActions = h("div", { class: "page-actions" },
    quickForm,
    ctx.features?.ao3TranslationEnabled
      ? button("Translation", { variant: "outlined", icon: "settings", onClick: () => openTranslateSettingsDialog(ctx) })
      : null,
    button(session.usable ? `@${session.username || "AO3"}` : "AO3 Account", {
      variant: session.usable ? "tonal" : "filled",
      icon: "account",
      onClick: () => ctx.navigate("/ao3/session"),
    }),
  );

  const header = h("header", { class: "page-header" },
    h("div", { class: "page-header__text" },
      h("h1", { class: "page-title", text: "Archive of Our Own" }),
      h("p", { class: "page-subtitle", text: "Browse, cache, read, and translate AO3 works inside Luthesca." }),
    ),
    headerActions,
  );
  page.append(header);

  const banner = renderSessionBanner(session, ctx);
  if (banner) page.append(banner);

  // Tab bar
  const tabButtons = new Map();
  const tabBar = h("div", { class: "ao3-tabs", attrs: { role: "tablist", "aria-label": "AO3 sections" } });
  const panel = h("section", { class: "ao3-tab-panel", attrs: { role: "tabpanel" } });

  for (const tab of TABS) {
    const btn = h("button", {
      class: "ao3-tab",
      type: "button",
      attrs: { role: "tab", "aria-selected": String(tab.id === activeTab), "data-tab": tab.id },
      on: { click: () => selectTab(tab.id) },
    }, svg(tab.icon), h("span", { text: tab.label }));
    tabButtons.set(tab.id, btn);
    tabBar.append(btn);
  }
  page.append(tabBar, panel);

  function syncUrl() {
    const params = new URLSearchParams();
    params.set("tab", activeTab);
    if (activeTab === "search") {
      if (searchState.q) params.set("q", searchState.q);
      if (searchState.tag) params.set("tag", searchState.tag);
      if (searchState.sort && searchState.sort !== "revised_at") params.set("sort", searchState.sort);
      if (searchState.page > 1) params.set("page", String(searchState.page));
    } else if (activeTab === "lists") {
      params.set("list", activeListKind);
    }
    try {
      history.replaceState({}, "", `/ao3?${params.toString()}`);
    } catch { /* ignore */ }
  }

  function selectTab(nextTab) {
    activeTab = validTab(nextTab);
    for (const [id, btn] of tabButtons.entries()) {
      btn.setAttribute("aria-selected", String(id === activeTab));
    }
    syncUrl();
    void renderTab();
  }

  async function renderTab() {
    clear(panel);
    if (activeTab === "cached") return renderCachedTab();
    if (activeTab === "search") return renderSearchTab();
    if (activeTab === "fandoms") return renderFandomsTab();
    if (activeTab === "lists") return renderListsTab();
    if (activeTab === "audit") return renderAuditTab();
  }

  /* ---- 1. Cached Library ---- */
  async function renderCachedTab() {
    const filterInput = h("input", {
      class: "text-field",
      type: "search",
      attrs: { placeholder: "Filter cached AO3 works by title, author, or tag…", "aria-label": "Filter cached works" },
    });
    const listWrap = h("div", { class: "ao3-work-list" });
    const toolbar = h("div", { class: "ao3-toolbar" },
      filterInput,
      button("Refresh", { variant: "outlined", icon: "refresh", onClick: () => loadCached(filterInput.value) }),
    );
    panel.append(toolbar, listWrap);

    let debounceTimer = 0;
    filterInput.addEventListener("input", () => {
      clearTimeout(debounceTimer);
      debounceTimer = setTimeout(() => void loadCached(filterInput.value), 220);
    });
    ctx.onDispose(() => clearTimeout(debounceTimer));

    async function loadCached(q = "") {
      clear(listWrap);
      listWrap.append(h("p", { class: "muted", text: "Loading cached AO3 library…" }));
      try {
        const raw = await api.ao3.cached({ q: String(q).trim() || undefined, limit: 60 }, { signal: ctx.signal });
        const items = extractList(raw, ["works", "items", "cached"]).map(normalizeAo3Work).filter(Boolean);
        clear(listWrap);
        if (items.length === 0) {
          listWrap.append(emptyState({
            title: q ? "No matching cached works" : "No cached AO3 works yet",
            text: q
              ? "Try a different filter or search live on AO3."
              : "Search & Browse or open a work by ID to cache it for offline reading.",
            icon: "archive",
            action: button("Search AO3", { variant: "tonal", icon: "search", onClick: () => selectTab("search") }),
          }));
          return;
        }
        for (const work of items) listWrap.append(workListCard(work, ctx));
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(listWrap);
        listWrap.append(errorState({ title: "Could not load cached works", text: ao3ErrorText(error), onRetry: () => loadCached(q) }));
      }
    }

    await loadCached();
  }

  /* ---- 2. Search & Browse ---- */
  async function renderSearchTab() {
    const qInput = h("input", { class: "text-field", type: "search", attrs: { placeholder: "Keywords, title, author…" } });
    qInput.value = searchState.q;

    const tagInput = h("input", {
      class: "text-field",
      type: "text",
      attrs: { placeholder: "Fandom, ship, or tag…", list: "ao3-tag-suggestions", autocomplete: "off" },
    });
    tagInput.value = searchState.tag;
    const dataList = h("datalist", { id: "ao3-tag-suggestions" });

    let acTimer = 0;
    tagInput.addEventListener("input", () => {
      clearTimeout(acTimer);
      const term = tagInput.value.trim();
      if (term.length < 2) return;
      acTimer = setTimeout(async () => {
        try {
          const raw = await api.ao3.autocomplete("tag", term, { signal: ctx.signal });
          const items = extractList(raw, ["items", "results", "suggestions", "tags"]);
          clear(dataList);
          for (const entry of items.slice(0, 12)) {
            const name = typeof entry === "string" ? entry : String(entry?.name ?? entry?.id ?? "");
            if (name) dataList.append(h("option", { value: name }));
          }
        } catch { /* autocomplete is best-effort */ }
      }, 280);
    });
    ctx.onDispose(() => clearTimeout(acTimer));

    const sortSelect = h("select", { class: "select-field", attrs: { "aria-label": "Sort by" } });
    for (const opt of SORT_OPTIONS) {
      const el = h("option", { value: opt.value, text: opt.label });
      if (opt.value === searchState.sort) el.selected = true;
      sortSelect.append(el);
    }

    const ratingSelect = h("select", { class: "select-field", attrs: { "aria-label": "Rating" } });
    for (const opt of RATING_OPTIONS) {
      const el = h("option", { value: opt.value, text: opt.label });
      if (opt.value === searchState.rating) el.selected = true;
      ratingSelect.append(el);
    }

    const completeSelect = h("select", { class: "select-field", attrs: { "aria-label": "Completion status" } },
      h("option", { value: "", text: "All works" }),
      h("option", { value: "T", text: "Complete only" }),
      h("option", { value: "F", text: "In progress only" }),
    );
    completeSelect.value = searchState.complete;

    const langInput = h("input", { class: "text-field", type: "text", attrs: { placeholder: "Language (e.g. en)" } });
    langInput.value = searchState.language;

    const resultsWrap = h("div", { class: "ao3-work-list" });
    const pagerWrap = h("div", { class: "ao3-pager" });

    const form = h("form", { class: "settings-card stack" },
      h("div", { class: "ao3-form-grid" },
        h("div", { class: "field" }, h("label", { class: "field__label", text: "Query" }), qInput),
        h("div", { class: "field" }, h("label", { class: "field__label", text: "Tag / Fandom" }), tagInput, dataList),
      ),
      h("div", { class: "ao3-filter-row" },
        sortSelect,
        ratingSelect,
        completeSelect,
        langInput,
        button("Search AO3", { variant: "filled", icon: "search", type: "submit" }),
      ),
    );

    form.addEventListener("submit", (event) => {
      event.preventDefault();
      searchState.q = qInput.value.trim();
      searchState.tag = tagInput.value.trim();
      searchState.sort = sortSelect.value;
      searchState.rating = ratingSelect.value;
      searchState.complete = completeSelect.value;
      searchState.language = langInput.value.trim();
      searchState.page = 1;
      syncUrl();
      void runSearch();
    });

    panel.append(form, resultsWrap, pagerWrap);

    async function runSearch() {
      clear(resultsWrap);
      clear(pagerWrap);
      resultsWrap.append(h("p", { class: "muted", text: "Searching AO3…" }));
      try {
        const raw = await api.ao3.search({
          q: searchState.q || undefined,
          tag: searchState.tag || undefined,
          sort: searchState.sort || undefined,
          rating: searchState.rating || undefined,
          complete: searchState.complete || undefined,
          language: searchState.language || undefined,
          page: searchState.page,
        }, { signal: ctx.signal });
        const items = extractList(raw, ["works", "results", "items"]).map(normalizeAo3Work).filter(Boolean);
        const total = raw?.total ?? raw?.total_results ?? null;
        const hasNext = Boolean(raw?.has_next ?? raw?.hasNext ?? (items.length >= 20));
        clear(resultsWrap);
        if (total !== null) {
          resultsWrap.append(h("p", { class: "muted", text: `${formatCount(total)} works found · Page ${searchState.page}` }));
        }
        if (items.length === 0) {
          resultsWrap.append(emptyState({
            title: "No AO3 works matched",
            text: "Try broadening your query, tag, or filters.",
            icon: "search",
          }));
          return;
        }
        for (const work of items) resultsWrap.append(workListCard(work, ctx));

        pagerWrap.append(
          button("Previous", {
            variant: "outlined",
            icon: "chevron-left",
            attrs: { disabled: searchState.page <= 1 ? "" : null },
            onClick: () => {
              if (searchState.page <= 1) return;
              searchState.page -= 1;
              syncUrl();
              void runSearch();
            },
          }),
          h("span", { class: "muted", text: `Page ${searchState.page}` }),
          button("Next", {
            variant: "outlined",
            icon: "chevron-right",
            attrs: { disabled: !hasNext ? "" : null },
            onClick: () => {
              searchState.page += 1;
              syncUrl();
              void runSearch();
            },
          }),
        );
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(resultsWrap);
        resultsWrap.append(errorState({ title: "AO3 search failed", text: ao3ErrorText(error), onRetry: () => runSearch() }));
      }
    }

    if (searchState.q || searchState.tag) {
      await runSearch();
    } else {
      resultsWrap.append(emptyState({
        title: "Search Archive of Our Own",
        text: "Enter keywords or a fandom/tag above to browse live AO3 results.",
        icon: "search",
      }));
    }
  }

  /* ---- 3. Fandoms & Tags ---- */
  async function renderFandomsTab() {
    const mediumSelect = h("select", { class: "select-field", attrs: { "aria-label": "Medium" } });
    for (const medium of MEDIA_OPTIONS) {
      mediumSelect.append(h("option", { value: medium, text: medium }));
    }
    const tagSearchInput = h("input", {
      class: "text-field",
      type: "search",
      attrs: { placeholder: "Search tags by name…" },
    });
    const tagSearchForm = h("form", { class: "ao3-toolbar" },
      tagSearchInput,
      button("Search tags", { variant: "tonal", icon: "search", type: "submit" }),
    );
    const outWrap = h("div", { class: "ao3-tag-grid" });

    const controls = h("div", { class: "settings-card stack" },
      h("div", { class: "ao3-form-grid" },
        h("div", { class: "field" },
          h("label", { class: "field__label", text: "Browse fandoms by medium" }),
          mediumSelect,
        ),
        h("div", { class: "field" },
          h("label", { class: "field__label", text: "Or search tags" }),
          tagSearchForm,
        ),
      ),
    );
    panel.append(controls, outWrap);

    const openTagInSearch = (name) => {
      searchState.tag = name;
      searchState.q = "";
      searchState.page = 1;
      selectTab("search");
    };

    async function loadFandoms() {
      clear(outWrap);
      outWrap.append(h("p", { class: "muted", text: `Loading ${mediumSelect.value} fandoms…` }));
      try {
        const raw = await api.ao3.fandoms(mediumSelect.value, { signal: ctx.signal });
        const items = extractList(raw, ["fandoms", "tags", "items"]);
        renderTagEntries(items, "No fandoms returned for this category.");
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(outWrap);
        outWrap.append(errorState({ title: "Could not load fandoms", text: ao3ErrorText(error), onRetry: () => loadFandoms() }));
      }
    }

    async function loadTags(q) {
      clear(outWrap);
      outWrap.append(h("p", { class: "muted", text: "Searching AO3 tags…" }));
      try {
        const raw = await api.ao3.tags({ q }, { signal: ctx.signal });
        const items = extractList(raw, ["tags", "items", "results"]);
        renderTagEntries(items, "No matching AO3 tags found.");
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(outWrap);
        outWrap.append(errorState({ title: "Could not search tags", text: ao3ErrorText(error), onRetry: () => loadTags(q) }));
      }
    }

    function renderTagEntries(items, emptyMsg) {
      clear(outWrap);
      if (items.length === 0) {
        outWrap.append(emptyState({ title: emptyMsg, icon: "filter" }));
        return;
      }
      for (const entry of items) {
        const name = typeof entry === "string" ? entry : String(entry?.name ?? entry?.tag ?? "");
        if (!name) continue;
        const count = typeof entry === "object" ? (entry?.count ?? entry?.work_count ?? null) : null;
        outWrap.append(
          h("button", {
            class: "ao3-tag-card",
            type: "button",
            on: { click: () => openTagInSearch(name) },
          },
          h("span", { class: "ao3-tag-card__name", text: name }),
          count !== null ? h("span", { class: "muted", text: `${formatCount(count)} works` }) : null,
          ),
        );
      }
    }

    mediumSelect.addEventListener("change", () => void loadFandoms());
    tagSearchForm.addEventListener("submit", (event) => {
      event.preventDefault();
      const q = tagSearchInput.value.trim();
      if (q) void loadTags(q);
      else void loadFandoms();
    });

    await loadFandoms();
  }

  /* ---- 4. My Lists ---- */
  async function renderListsTab() {
    if (!session.usable) {
      panel.append(emptyState({
        title: "Sign in to view your AO3 lists",
        text: "Bookmarks, Subscriptions, Marked for Later, and History require an active AO3 session.",
        icon: "account",
        action: button("Sign in to AO3", { variant: "filled", icon: "account", onClick: () => ctx.navigate("/ao3/session") }),
      }));
      return;
    }

    let listPage = 1;
    const pills = h("div", { class: "ao3-chip-row" });
    const listWrap = h("div", { class: "ao3-work-list" });
    const pagerWrap = h("div", { class: "ao3-pager" });
    const pillButtons = new Map();

    for (const kind of LIST_KINDS) {
      const btn = h("button", {
        class: "filter-chip search-scope-chip",
        type: "button",
        attrs: { "aria-pressed": String(kind.id === activeListKind) },
        text: kind.label,
        on: {
          click: () => {
            activeListKind = kind.id;
            listPage = 1;
            for (const [id, b] of pillButtons.entries()) b.setAttribute("aria-pressed", String(id === activeListKind));
            syncUrl();
            void loadList();
          },
        },
      });
      pillButtons.set(kind.id, btn);
      pills.append(btn);
    }

    panel.append(pills, listWrap, pagerWrap);

    async function loadList() {
      clear(listWrap);
      clear(pagerWrap);
      listWrap.append(h("p", { class: "muted", text: `Loading ${activeListKind.replace(/-/g, " ")}…` }));
      try {
        const raw = await api.ao3.list(activeListKind, { page: listPage }, { signal: ctx.signal });
        const items = extractList(raw, ["works", "items", "entries", "bookmarks", "subscriptions"])
          .map(normalizeAo3Work)
          .filter(Boolean);
        const hasNext = Boolean(raw?.has_next ?? raw?.hasNext ?? (items.length >= 20));
        clear(listWrap);
        if (items.length === 0) {
          listWrap.append(emptyState({
            title: `No items in ${activeListKind.replace(/-/g, " ")}`,
            text: "Items from your AO3 account will appear here.",
            icon: "bookmark",
          }));
          return;
        }
        for (const work of items) listWrap.append(workListCard(work, ctx));
        pagerWrap.append(
          button("Previous", {
            variant: "outlined",
            icon: "chevron-left",
            attrs: { disabled: listPage <= 1 ? "" : null },
            onClick: () => { if (listPage > 1) { listPage -= 1; void loadList(); } },
          }),
          h("span", { class: "muted", text: `Page ${listPage}` }),
          button("Next", {
            variant: "outlined",
            icon: "chevron-right",
            attrs: { disabled: !hasNext ? "" : null },
            onClick: () => { listPage += 1; void loadList(); },
          }),
        );
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(listWrap);
        listWrap.append(errorState({ title: "Could not load AO3 list", text: ao3ErrorText(error), onRetry: () => loadList() }));
      }
    }

    await loadList();
  }

  /* ---- 5. Audit Log ---- */
  async function renderAuditTab() {
    panel.append(h("p", { class: "muted", text: "Loading AO3 write audit log…" }));
    try {
      const raw = await api.ao3.audit({ limit: 50 }, { signal: ctx.signal });
      const entries = extractList(raw, ["entries", "audit", "items", "logs"]);
      clear(panel);
      if (entries.length === 0) {
        panel.append(emptyState({
          title: "No AO3 write actions recorded",
          text: "Kudos, comments, bookmarks, subscriptions, and mark-for-later actions will be logged here.",
          icon: "history",
        }));
        return;
      }
      const list = h("ul", { class: "ao3-audit-list" });
      for (const row of entries) {
        const action = String(row?.action ?? row?.kind ?? "write");
        const target = String(row?.target_title ?? row?.target ?? row?.ao3_work_id ?? row?.work_id ?? "");
        const status = String(row?.status ?? (row?.ok === false ? "error" : "ok"));
        const ts = row?.created_at ?? row?.createdAt ?? row?.timestamp ?? null;
        list.append(
          h("li", { class: "ao3-audit-item" },
            h("div", { class: "ao3-audit-item__main" },
              badge(action, status === "error" || status === "failed" ? "error" : "ok"),
              h("span", { text: target || "AO3 action" }),
            ),
            h("span", { class: "muted", text: ts ? formatTime(ts) : "" }),
          ),
        );
      }
      panel.append(h("section", { class: "settings-card" }, list));
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(panel);
      panel.append(errorState({ title: "Could not load audit log", text: ao3ErrorText(error), onRetry: () => renderAuditTab() }));
    }
  }

  await renderTab();
}

function extractList(raw, keys) {
  if (Array.isArray(raw)) return raw;
  if (!raw || typeof raw !== "object") return [];
  for (const key of keys) {
    if (Array.isArray(raw[key])) return raw[key];
  }
  return [];
}

export default renderAo3;
