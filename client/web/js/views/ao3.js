/**
 * Luthesca — AO3 Hub (`/ao3`).
 *
 * Five-tab surface:
 *   1. Cached Library (`GET /api/v1/ao3/cached` + local facet sidebar)
 *   2. Search & Browse (full Work Search form + autocomplete + pagination)
 *   3. Fandoms & Tags (`GET /api/v1/ao3/fandoms`, `GET /api/v1/ao3/tags`)
 *   4. My Lists: Bookmarks, Subscriptions, Marked for Later, History
 *   5. Audit Log (`GET /api/v1/ao3/audit`)
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { badge, button, clear, emptyState, errorState, formatCount, formatTime, h, svg } from "./ui.js";
import { ao3ErrorText, normalizeAo3Work, normalizeSession, renderSessionBanner, runAo3Ping } from "./ao3_session.js";
import { openTranslateSettingsDialog } from "./ao3_translate.js";
import { renderAo3WorkCard, tagHref } from "./ao3_cards.js";
import {
  AO3_LANGUAGES,
  CATEGORY_OPTIONS,
  LIVE_SORT_OPTIONS,
  RATING_OPTIONS,
  WARNING_OPTIONS,
  createTagAutocompleteInput,
  renderCachedFilterSidebar,
} from "./ao3_filters.js";

const TABS = [
  { id: "cached", label: "Cached Library", icon: "library" },
  { id: "search", label: "Search & Browse", icon: "search" },
  { id: "fandoms", label: "Fandoms & Tags", icon: "filter" },
  { id: "lists", label: "My Lists", icon: "bookmark" },
  { id: "audit", label: "Audit Log", icon: "history" },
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

function splitCsvTags(raw) {
  return String(raw ?? "").split(",").map((s) => s.trim()).filter(Boolean);
}

function makeSelect(options, selected, ariaLabel) {
  const el = h("select", { class: "select-field", attrs: { "aria-label": ariaLabel } });
  const cur = String(selected ?? "");
  for (const opt of options) {
    const o = h("option", { value: opt.value, text: opt.label });
    if (opt.value === cur) o.selected = true;
    el.append(o);
  }
  return el;
}

function makeField(label, control) {
  return h("div", { class: "field" }, h("label", { class: "field__label", text: label }), control);
}

function extractList(raw, keys) {
  if (Array.isArray(raw)) return raw;
  if (!raw || typeof raw !== "object") return [];
  for (const key of keys) {
    if (Array.isArray(raw[key])) return raw[key];
  }
  return [];
}

/** Renders `/ao3`. */
export async function renderAo3(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page ao3-page" });
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("AO3");

  const q = ctx.query ?? {};
  const validTab = (id) => (TABS.some((t) => t.id === id) ? id : "cached");
  let activeTab = validTab(q.tab || (q.creator || q.q || q.tag ? "search" : "cached"));
  let activeListKind = LIST_KINDS.some((k) => k.id === q.list) ? q.list : "bookmarks";
  let session = normalizeSession(null);

  const cachedState = {
    q: "",
    sort: "updated",
    complete: "",
    rating: "",
    fandom: "",
    author: "",
    tag: "",
    language: "",
  };

  const searchState = {
    q: String(q.q ?? ""),
    title: String(q.title ?? ""),
    creator: String(q.creator ?? ""),
    fandom: String(q.fandom ?? ""),
    characters: String(q.characters ?? ""),
    relationships: String(q.relationships ?? ""),
    additional_tags: String(q.additional_tags ?? q.tag ?? ""),
    rating: String(q.rating ?? ""),
    warning: String(q.warning ?? ""),
    category: String(q.category ?? ""),
    language: String(q.language ?? ""),
    complete: String(q.complete ?? ""),
    crossover: String(q.crossover ?? ""),
    single_chapter: q.single_chapter === "1" || q.single_chapter === "true",
    words_from: String(q.words_from ?? ""),
    words_to: String(q.words_to ?? ""),
    date: String(q.date ?? ""),
    kudos_min: String(q.kudos_min ?? ""),
    hits_min: String(q.hits_min ?? ""),
    comments_min: String(q.comments_min ?? ""),
    bookmarks_min: String(q.bookmarks_min ?? ""),
    sort: String(q.sort ?? "revised_at"),
    direction: String(q.direction ?? "desc"),
    page: Math.max(1, Number(q.page) || 1),
  };

  try {
    session = normalizeSession(await api.ao3.session.get({ signal: ctx.signal }));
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

  const pingAccountBtn = session.usable
    ? button("Ping Account", {
      variant: "outlined",
      icon: "refresh",
      onClick: async () => {
        pingAccountBtn.disabled = true;
        try { const r = await runAo3Ping(); ctx.shell.notify(r.text, { error: !r.ok }); }
        catch (error) { ctx.shell.notify(ao3ErrorText(error), { error: true }); }
        finally { pingAccountBtn.disabled = false; }
      },
    })
    : null;

  const header = h("header", { class: "page-header" },
    h("div", { class: "page-header__text" },
      h("h1", { class: "page-title", text: "Archive of Our Own" }),
      h("p", { class: "page-subtitle", text: "Browse, cache, read, and translate AO3 works inside Luthesca." }),
    ),
    h("div", { class: "page-actions" },
      quickForm,
      ctx.features?.ao3TranslationEnabled
        ? button("Translation", { variant: "outlined", icon: "settings", onClick: () => openTranslateSettingsDialog(ctx) })
        : null,
      pingAccountBtn,
      button(session.usable ? `@${session.username || "AO3"}` : "AO3 Account", {
        variant: session.usable ? "tonal" : "filled",
        icon: "account",
        onClick: () => ctx.navigate("/ao3/session"),
      }),
    ),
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
      for (const key of [
        "q", "title", "creator", "fandom", "characters", "relationships", "additional_tags",
        "rating", "warning", "category", "language", "complete", "crossover",
        "words_from", "words_to", "date", "kudos_min", "hits_min", "comments_min", "bookmarks_min",
      ]) {
        if (searchState[key]) params.set(key, searchState[key]);
      }
      if (searchState.single_chapter) params.set("single_chapter", "1");
      if (searchState.sort && searchState.sort !== "revised_at") params.set("sort", searchState.sort);
      if (searchState.direction && searchState.direction !== "desc") params.set("direction", searchState.direction);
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

  /* ---- 1. Cached Library (2-column browse + local facet sidebar) ---- */
  async function renderCachedTab() {
    const listWrap = h("div", { class: "ao3-work-list" });
    const sidebarSlot = h("div", { class: "ao3-browse-sidebar" });
    const layout = h("div", { class: "ao3-browse-layout" },
      h("div", { class: "ao3-browse-main" }, listWrap),
      sidebarSlot,
    );
    panel.append(layout);

    async function loadCached() {
      clear(listWrap);
      listWrap.append(h("p", { class: "muted", text: "Loading cached AO3 library…" }));
      try {
        const raw = await api.ao3.cached({
          q: cachedState.q || undefined,
          sort: cachedState.sort || undefined,
          complete: cachedState.complete || undefined,
          rating: cachedState.rating || undefined,
          fandom: cachedState.fandom || undefined,
          author: cachedState.author || undefined,
          tag: cachedState.tag || undefined,
          language: cachedState.language || undefined,
          include_facets: 1,
          limit: 100,
        }, { signal: ctx.signal });

        const items = extractList(raw, ["works", "items", "cached"]).map(normalizeAo3Work).filter(Boolean);
        clear(sidebarSlot);
        sidebarSlot.append(
          renderCachedFilterSidebar({
            facets: raw?.facets ?? {},
            state: cachedState,
            onChange: (next) => {
              Object.assign(cachedState, next);
              void loadCached();
            },
            onClear: () => {
              Object.assign(cachedState, {
                q: "", sort: "updated", complete: "", rating: "",
                fandom: "", author: "", tag: "", language: "",
              });
              void loadCached();
            },
          }),
        );

        clear(listWrap);
        if (items.length === 0) {
          const hasFilter = Boolean(
            cachedState.q || cachedState.rating || cachedState.fandom || cachedState.author ||
            cachedState.tag || cachedState.language || cachedState.complete,
          );
          listWrap.append(emptyState({
            title: hasFilter ? "No matching cached works" : "No cached AO3 works yet",
            text: hasFilter
              ? "Try clearing some filters or searching live on AO3."
              : "Search & Browse or open a work by ID to cache it for offline reading.",
            icon: "archive",
            action: button("Search AO3", { variant: "tonal", icon: "search", onClick: () => selectTab("search") }),
          }));
          return;
        }
        for (const work of items) listWrap.append(renderAo3WorkCard(work, ctx));
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(listWrap);
        listWrap.append(errorState({ title: "Could not load cached works", text: ao3ErrorText(error), onRetry: () => loadCached() }));
      }
    }

    await loadCached();
  }

  /* ---- 2. Search & Browse (Full AO3 Work Search) ---- */
  async function renderSearchTab() {
    const textInput = (val, placeholder, type = "text") => {
      const el = h("input", { class: "text-field", type, attrs: { placeholder } });
      el.value = String(val ?? "");
      return el;
    };

    const qInput = textInput(searchState.q, "Any field keywords…", "search");
    const titleInput = textInput(searchState.title, "Work title…");
    const creatorInput = textInput(searchState.creator, "Author / pseud…");
    const dateInput = textInput(searchState.date, "e.g. > 1 year ago or 2024-01-01");
    const wordsFromInput = textInput(searchState.words_from, "Min words", "number");
    const wordsToInput = textInput(searchState.words_to, "Max words", "number");
    const kudosMinInput = textInput(searchState.kudos_min, "Min kudos", "number");
    const hitsMinInput = textInput(searchState.hits_min, "Min hits", "number");
    const commentsMinInput = textInput(searchState.comments_min, "Min comments", "number");
    const bookmarksMinInput = textInput(searchState.bookmarks_min, "Min bookmarks", "number");

    const fandomAc = createTagAutocompleteInput({
      kind: "fandom", placeholder: "Add fandoms…", initialTags: splitCsvTags(searchState.fandom), signal: ctx.signal,
    });
    const charAc = createTagAutocompleteInput({
      kind: "character", placeholder: "Add characters…", initialTags: splitCsvTags(searchState.characters), signal: ctx.signal,
    });
    const relAc = createTagAutocompleteInput({
      kind: "relationship", placeholder: "Add relationships…", initialTags: splitCsvTags(searchState.relationships), signal: ctx.signal,
    });
    const freeformAc = createTagAutocompleteInput({
      kind: "freeform", placeholder: "Add additional tags…", initialTags: splitCsvTags(searchState.additional_tags), signal: ctx.signal,
    });

    const ratingSelect = makeSelect(RATING_OPTIONS, searchState.rating, "Rating");
    const warningSelect = makeSelect(WARNING_OPTIONS, searchState.warning, "Archive Warning");
    const categorySelect = makeSelect(CATEGORY_OPTIONS, searchState.category, "Category");
    const langSelect = makeSelect(AO3_LANGUAGES, searchState.language, "Language");
    const completeSelect = makeSelect([
      { value: "", label: "All works" },
      { value: "T", label: "Complete only" },
      { value: "F", label: "In progress only" },
    ], searchState.complete, "Completion");
    const crossoverSelect = makeSelect([
      { value: "", label: "Include crossovers" },
      { value: "F", label: "Exclude crossovers" },
      { value: "T", label: "Only crossovers" },
    ], searchState.crossover, "Crossovers");
    const sortSelect = makeSelect(LIVE_SORT_OPTIONS, searchState.sort, "Sort by");
    const dirSelect = makeSelect([
      { value: "desc", label: "Descending" },
      { value: "asc", label: "Ascending" },
    ], searchState.direction, "Sort direction");

    const singleChapCb = h("input", { type: "checkbox" });
    singleChapCb.checked = searchState.single_chapter;

    const hasAdvanced = Boolean(
      searchState.warning || searchState.category || searchState.crossover || searchState.single_chapter ||
      searchState.words_from || searchState.words_to || searchState.date ||
      searchState.kudos_min || searchState.hits_min || searchState.comments_min || searchState.bookmarks_min,
    );
    const advancedDetails = h("details", { class: "ao3-filter-group" },
      h("summary", { class: "ao3-filter-group__summary" }, h("span", { text: "More search options (warnings, stats, word count, dates)" })),
      h("div", { class: "ao3-filter-group__body" },
        h("div", { class: "ao3-work-search-grid" },
          makeField("Warning", warningSelect),
          makeField("Category", categorySelect),
          makeField("Crossovers", crossoverSelect),
          makeField("Date", dateInput),
          makeField("Words from", wordsFromInput),
          makeField("Words to", wordsToInput),
          makeField("Min kudos", kudosMinInput),
          makeField("Min hits", hitsMinInput),
          makeField("Min comments", commentsMinInput),
          makeField("Min bookmarks", bookmarksMinInput),
        ),
        h("label", { class: "ao3-checkbox-row" }, singleChapCb, h("span", { text: "Single chapter works only" })),
      ),
    );
    if (hasAdvanced) advancedDetails.open = true;

    const resultsWrap = h("div", { class: "ao3-work-list" });
    const pagerWrap = h("div", { class: "ao3-pager" });

    const form = h("form", { class: "settings-card stack" },
      h("div", { class: "ao3-work-search-grid" },
        makeField("Any field", qInput),
        makeField("Title", titleInput),
        makeField("Author / Creator", creatorInput),
      ),
      h("div", { class: "ao3-form-grid" },
        makeField("Fandoms", fandomAc.element),
        makeField("Relationships", relAc.element),
        makeField("Characters", charAc.element),
        makeField("Additional Tags", freeformAc.element),
      ),
      h("div", { class: "ao3-work-search-grid" },
        makeField("Rating", ratingSelect),
        makeField("Completion", completeSelect),
        makeField("Language", langSelect),
        makeField("Sort by", sortSelect),
        makeField("Direction", dirSelect),
      ),
      advancedDetails,
      h("div", { class: "ao3-actions-row" },
        button("Search AO3", { variant: "filled", icon: "search", type: "submit" }),
        button("Reset", {
          variant: "text",
          onClick: () => {
            Object.assign(searchState, {
              q: "", title: "", creator: "", fandom: "", characters: "", relationships: "", additional_tags: "",
              rating: "", warning: "", category: "", language: "", complete: "", crossover: "", single_chapter: false,
              words_from: "", words_to: "", date: "", kudos_min: "", hits_min: "", comments_min: "", bookmarks_min: "",
              sort: "revised_at", direction: "desc", page: 1,
            });
            syncUrl();
            void renderTab();
          },
        }),
      ),
    );

    form.addEventListener("submit", (event) => {
      event.preventDefault();
      Object.assign(searchState, {
        q: qInput.value.trim(),
        title: titleInput.value.trim(),
        creator: creatorInput.value.trim(),
        fandom: fandomAc.getTags().join(","),
        characters: charAc.getTags().join(","),
        relationships: relAc.getTags().join(","),
        additional_tags: freeformAc.getTags().join(","),
        rating: ratingSelect.value,
        warning: warningSelect.value,
        category: categorySelect.value,
        language: langSelect.value,
        complete: completeSelect.value,
        crossover: crossoverSelect.value,
        single_chapter: singleChapCb.checked,
        words_from: wordsFromInput.value.trim(),
        words_to: wordsToInput.value.trim(),
        date: dateInput.value.trim(),
        kudos_min: kudosMinInput.value.trim(),
        hits_min: hitsMinInput.value.trim(),
        comments_min: commentsMinInput.value.trim(),
        bookmarks_min: bookmarksMinInput.value.trim(),
        sort: sortSelect.value,
        direction: dirSelect.value,
        page: 1,
      });
      syncUrl();
      void runSearch();
    });

    panel.append(form, resultsWrap, pagerWrap);

    const hasCriteria = () => Boolean(
      searchState.q || searchState.title || searchState.creator || searchState.fandom ||
      searchState.characters || searchState.relationships || searchState.additional_tags ||
      searchState.rating || searchState.warning || searchState.category || searchState.language ||
      searchState.complete || searchState.crossover || searchState.single_chapter ||
      searchState.words_from || searchState.words_to || searchState.date ||
      searchState.kudos_min || searchState.hits_min || searchState.comments_min || searchState.bookmarks_min,
    );

    async function runSearch() {
      clear(resultsWrap);
      clear(pagerWrap);
      resultsWrap.append(h("p", { class: "muted", text: "Searching AO3…" }));
      try {
        const raw = await api.ao3.search({
          q: searchState.q || undefined,
          title: searchState.title || undefined,
          creator: searchState.creator || undefined,
          fandom: searchState.fandom || undefined,
          characters: searchState.characters || undefined,
          relationships: searchState.relationships || undefined,
          additional_tags: searchState.additional_tags || undefined,
          rating: searchState.rating || undefined,
          warning: searchState.warning || undefined,
          category: searchState.category || undefined,
          language: searchState.language || undefined,
          complete: searchState.complete || undefined,
          crossover: searchState.crossover || undefined,
          single_chapter: searchState.single_chapter ? "1" : undefined,
          words_from: searchState.words_from || undefined,
          words_to: searchState.words_to || undefined,
          date: searchState.date || undefined,
          kudos_min: searchState.kudos_min || undefined,
          hits_min: searchState.hits_min || undefined,
          comments_min: searchState.comments_min || undefined,
          bookmarks_min: searchState.bookmarks_min || undefined,
          sort: searchState.sort || undefined,
          direction: searchState.direction || undefined,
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
            text: "Try broadening your query, tags, or filters.",
            icon: "search",
          }));
          return;
        }
        for (const work of items) resultsWrap.append(renderAo3WorkCard(work, ctx));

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

    if (hasCriteria()) {
      await runSearch();
    } else {
      resultsWrap.append(emptyState({
        title: "Search Archive of Our Own",
        text: "Enter keywords, an author, or fandom/character/relationship tags above to browse live AO3 results.",
        icon: "search",
      }));
    }
  }

  /* ---- 3. Fandoms & Tags (links directly to /ao3/tags/:tag) ---- */
  async function renderFandomsTab() {
    const mediumSelect = h("select", { class: "select-field", attrs: { "aria-label": "Medium" } });
    for (const medium of MEDIA_OPTIONS) mediumSelect.append(h("option", { value: medium, text: medium }));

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

    panel.append(
      h("div", { class: "settings-card stack" },
        h("div", { class: "ao3-form-grid" },
          makeField("Browse fandoms by medium", mediumSelect),
          makeField("Or search tags", tagSearchForm),
        ),
      ),
      outWrap,
    );

    async function loadFandoms() {
      clear(outWrap);
      outWrap.append(h("p", { class: "muted", text: `Loading ${mediumSelect.value} fandoms…` }));
      try {
        const raw = await api.ao3.fandoms(mediumSelect.value, { signal: ctx.signal });
        renderTagEntries(extractList(raw, ["fandoms", "tags", "items"]), "No fandoms returned for this category.");
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(outWrap);
        outWrap.append(errorState({ title: "Could not load fandoms", text: ao3ErrorText(error), onRetry: () => loadFandoms() }));
      }
    }

    async function loadTags(term) {
      clear(outWrap);
      outWrap.append(h("p", { class: "muted", text: "Searching AO3 tags…" }));
      try {
        const raw = await api.ao3.tags({ q: term }, { signal: ctx.signal });
        renderTagEntries(extractList(raw, ["tags", "items", "results"]), "No matching AO3 tags found.");
      } catch (error) {
        if (error?.name === "AbortError") return;
        clear(outWrap);
        outWrap.append(errorState({ title: "Could not search tags", text: ao3ErrorText(error), onRetry: () => loadTags(term) }));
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
          h("a", {
            class: "ao3-tag-card",
            attrs: { href: tagHref(name), "data-nav-link": "" },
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
      const term = tagSearchInput.value.trim();
      if (term) void loadTags(term);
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
        for (const work of items) listWrap.append(renderAo3WorkCard(work, ctx));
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

export default renderAo3;
