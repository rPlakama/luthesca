/**
 * Luthesca — Reusable AO3 Sort/Filter Sidebars & Live Tag Autocomplete.
 *
 * Exports:
 *   - `createTagAutocompleteInput({ kind, placeholder, initialTags, onChange, signal })`
 *   - `renderLiveFilterSidebar({ facets, state, onApply, onClear, signal })`
 *   - `renderCachedFilterSidebar({ facets, state, onChange, onClear })`
 *   - Shared AO3 sort / rating / warning / category / language option lists.
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { badge, button, clear, formatCount, h, svg } from "./ui.js";

export const LIVE_SORT_OPTIONS = [
  { value: "revised_at", label: "Date Updated" },
  { value: "created_at", label: "Date Posted" },
  { value: "word_count", label: "Word Count" },
  { value: "kudos_count", label: "Kudos" },
  { value: "hits", label: "Hits" },
  { value: "comments_count", label: "Comments" },
  { value: "bookmarks_count", label: "Bookmarks" },
  { value: "title_to_sort_on", label: "Title" },
  { value: "_score", label: "Best Match" },
];

export const CACHED_SORT_OPTIONS = [
  { value: "updated", label: "Recently Updated" },
  { value: "fetched", label: "Recently Cached" },
  { value: "title", label: "Title" },
  { value: "words", label: "Word Count" },
];

export const RATING_OPTIONS = [
  { value: "", label: "Any rating" },
  { value: "10", label: "General Audiences" },
  { value: "11", label: "Teen And Up Audiences" },
  { value: "12", label: "Mature" },
  { value: "13", label: "Explicit" },
  { value: "9", label: "Not Rated" },
];

export const WARNING_OPTIONS = [
  { value: "", label: "Any warning" },
  { value: "14", label: "Creator Chose Not To Use Archive Warnings" },
  { value: "16", label: "No Archive Warnings Apply" },
  { value: "17", label: "Graphic Depictions Of Violence" },
  { value: "18", label: "Major Character Death" },
  { value: "19", label: "Rape/Non-Con" },
  { value: "20", label: "Underage Sex" },
];

export const CATEGORY_OPTIONS = [
  { value: "", label: "Any category" },
  { value: "21", label: "Gen" },
  { value: "22", label: "F/M" },
  { value: "23", label: "M/M" },
  { value: "116", label: "F/F" },
  { value: "2246", label: "Multi" },
  { value: "24", label: "Other" },
];

export const AO3_LANGUAGES = [
  { value: "", label: "Any language" },
  { value: "en", label: "English" },
  { value: "zh", label: "中文 (Chinese)" },
  { value: "ru", label: "Русский (Russian)" },
  { value: "es", label: "Español (Spanish)" },
  { value: "fr", label: "Français (French)" },
  { value: "ptBR", label: "Português brasileiro" },
  { value: "de", label: "Deutsch (German)" },
  { value: "ja", label: "日本語 (Japanese)" },
  { value: "ko", label: "한국어 (Korean)" },
  { value: "it", label: "Italiano (Italian)" },
  { value: "pl", label: "Polski (Polish)" },
  { value: "id", label: "Bahasa Indonesia" },
  { value: "vi", label: "Tiếng Việt" },
  { value: "uk", label: "Українська" },
  { value: "tr", label: "Türkçe" },
  { value: "ar", label: "العربية" },
  { value: "nl", label: "Nederlands" },
];

const LIVE_FACET_GROUPS = [
  { key: "ratings", label: "Ratings" },
  { key: "warnings", label: "Warnings" },
  { key: "categories", label: "Categories" },
  { key: "fandoms", label: "Fandoms" },
  { key: "characters", label: "Characters" },
  { key: "relationships", label: "Relationships" },
  { key: "freeforms", label: "Additional Tags" },
];

const CACHED_FACET_GROUPS = [
  { key: "ratings", stateKey: "rating", label: "Ratings" },
  { key: "fandoms", stateKey: "fandom", label: "Fandoms" },
  { key: "authors", stateKey: "author", label: "Authors" },
  { key: "tags", stateKey: "tag", label: "Tags" },
  { key: "languages", stateKey: "language", label: "Languages" },
];

function uniqStrings(list) {
  const out = [];
  const seen = new Set();
  for (const raw of Array.isArray(list) ? list : []) {
    const val = String(raw ?? "").trim();
    if (!val) continue;
    const key = val.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(val);
  }
  return out;
}

function normalizeFacetEntries(rawList) {
  if (!Array.isArray(rawList)) return [];
  const out = [];
  for (const item of rawList) {
    if (typeof item === "string") {
      const name = item.trim();
      if (name) out.push({ name, count: null });
    } else if (item && typeof item === "object") {
      const name = String(item.name ?? item.value ?? item.tag ?? "").trim();
      if (!name) continue;
      const rawCount = item.count ?? item.work_count ?? item.works ?? null;
      const count = rawCount !== null && rawCount !== undefined && Number.isFinite(Number(rawCount))
        ? Number(rawCount)
        : null;
      out.push({ name, count });
    }
  }
  return out;
}

function buildSelect(options, selectedValue, ariaLabel) {
  const select = h("select", { class: "select-field", attrs: { "aria-label": ariaLabel } });
  const current = String(selectedValue ?? "");
  let matched = false;
  for (const opt of options) {
    const el = h("option", { value: opt.value, text: opt.label });
    if (opt.value === current) {
      el.selected = true;
      matched = true;
    }
    select.append(el);
  }
  if (!matched && current) {
    const extra = h("option", { value: current, text: current });
    extra.selected = true;
    select.append(extra);
  }
  return select;
}

/* ------------------------------------------------------------------------- */
/* Live Tag Autocomplete Chip Input                                          */
/* ------------------------------------------------------------------------- */

/**
 * Multi-tag chip input backed by `api.ao3.autocomplete(kind, term)`.
 * Returns `{ element, getTags(), setTags(tags) }`.
 */
export function createTagAutocompleteInput({
  kind = "tag",
  placeholder = "Type a tag…",
  initialTags = [],
  onChange = null,
  signal = undefined,
} = {}) {
  let tags = uniqStrings(initialTags);
  let suggestions = [];
  let activeIndex = -1;
  let lastSource = null;
  let lastTerm = "";
  let timer = 0;
  let reqSeq = 0;

  const listId = `ao3-ac-${Math.random().toString(36).slice(2, 9)}`;
  const root = h("div", { class: "ao3-ac" });
  const box = h("div", { class: "ao3-ac__box" });
  const input = h("input", {
    class: "ao3-ac__input",
    type: "text",
    attrs: {
      placeholder,
      autocomplete: "off",
      spellcheck: "false",
      role: "combobox",
      "aria-autocomplete": "list",
      "aria-expanded": "false",
      "aria-controls": listId,
      "aria-label": placeholder,
    },
  });
  const menu = h("ul", {
    class: "ao3-ac__menu",
    id: listId,
    attrs: { role: "listbox" },
    hidden: true,
  });

  box.addEventListener("click", (event) => {
    if (event.target === box) input.focus();
  });
  root.append(box, menu);

  function renderChips() {
    clear(box);
    for (const tag of tags) {
      const removeBtn = h("button", {
        class: "ao3-ac__chip-remove",
        type: "button",
        attrs: { "aria-label": `Remove ${tag}` },
        on: {
          click: (event) => {
            event.stopPropagation();
            removeTag(tag);
          },
        },
      }, svg("close"));
      box.append(
        h("span", { class: "ao3-ac__chip" },
          h("span", { class: "ao3-ac__chip-text", text: tag }),
          removeBtn,
        ),
      );
    }
    box.append(input);
  }

  function closeMenu() {
    suggestions = [];
    activeIndex = -1;
    lastSource = null;
    clear(menu);
    menu.hidden = true;
    input.setAttribute("aria-expanded", "false");
  }

  function appendLiveFetchAction(term) {
    const action = h("li", {
      class: "ao3-ac__action",
      attrs: { role: "option", "aria-selected": "false" },
      on: {
        mousedown: (event) => {
          event.preventDefault();
          void fetchSuggestions(term, { live: true });
        },
      },
    },
    h("span", { class: "ao3-ac__action-label", text: `Search AO3 for “${term}”…` }),
    h("span", { class: "ao3-ac__source", text: "Known tags" }),
    );
    menu.append(action);
  }

  function renderMenu(statusText = null) {
    clear(menu);
    if (statusText) {
      menu.append(h("li", { class: "ao3-ac__status", text: statusText }));
      if (lastSource === "known" && lastTerm.length >= 2) {
        appendLiveFetchAction(lastTerm);
      }
      menu.hidden = false;
      input.setAttribute("aria-expanded", "true");
      return;
    }
    if (suggestions.length === 0) {
      closeMenu();
      return;
    }
    suggestions.forEach((name, idx) => {
      const opt = h("li", {
        class: `ao3-ac__option${idx === activeIndex ? " is-active" : ""}`,
        attrs: { role: "option", "aria-selected": String(idx === activeIndex) },
        text: name,
        on: {
          mousedown: (event) => {
            event.preventDefault();
            addTag(name);
            input.value = "";
            closeMenu();
            input.focus();
          },
        },
      });
      menu.append(opt);
    });
    if (lastSource === "known" && lastTerm.length >= 2) {
      appendLiveFetchAction(lastTerm);
    }
    menu.hidden = false;
    input.setAttribute("aria-expanded", "true");
  }

  function addTag(raw) {
    const val = String(raw ?? "").trim();
    if (!val) return;
    if (tags.some((t) => t.toLowerCase() === val.toLowerCase())) return;
    tags = [...tags, val];
    renderChips();
    onChange?.(tags.slice());
  }

  function removeTag(target) {
    const next = tags.filter((t) => t !== target);
    if (next.length === tags.length) return;
    tags = next;
    renderChips();
    onChange?.(tags.slice());
  }

  async function fetchSuggestions(term, { live = false } = {}) {
    const seq = ++reqSeq;
    lastTerm = term;
    if (live) lastSource = null;
    renderMenu(live ? "Fetching tags from AO3…" : "Searching tags…");
    try {
      const raw = await api.ao3.autocomplete(kind, term, { signal, live });
      if (seq !== reqSeq) return;
      lastSource = raw?.source ?? (live ? "ao3" : null);
      const list = Array.isArray(raw) ? raw : (raw?.items ?? raw?.results ?? raw?.suggestions ?? raw?.tags ?? []);
      const existing = new Set(tags.map((t) => t.toLowerCase()));
      suggestions = list
        .map((entry) => (typeof entry === "string" ? entry : String(entry?.name ?? entry?.id ?? "")).trim())
        .filter((name) => name && !existing.has(name.toLowerCase()))
        .slice(0, 12);
      activeIndex = suggestions.length > 0 ? 0 : -1;
      if (suggestions.length === 0) renderMenu("No matching tags");
      else renderMenu();
    } catch (error) {
      if (error?.name === "AbortError") return;
      if (seq === reqSeq) closeMenu();
    }
  }

  input.addEventListener("input", () => {
    clearTimeout(timer);
    const term = input.value.trim();
    if (term.length < 2) {
      closeMenu();
      return;
    }
    timer = setTimeout(() => void fetchSuggestions(term), 220);
  });

  input.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown") {
      if (suggestions.length === 0) return;
      event.preventDefault();
      activeIndex = (activeIndex + 1) % suggestions.length;
      renderMenu();
    } else if (event.key === "ArrowUp") {
      if (suggestions.length === 0) return;
      event.preventDefault();
      activeIndex = (activeIndex - 1 + suggestions.length) % suggestions.length;
      renderMenu();
    } else if (event.key === "Enter") {
      if (activeIndex >= 0 && suggestions[activeIndex]) {
        event.preventDefault();
        addTag(suggestions[activeIndex]);
        input.value = "";
        closeMenu();
      } else if (input.value.trim()) {
        event.preventDefault();
        addTag(input.value.trim());
        input.value = "";
        closeMenu();
      }
    } else if (event.key === "Escape") {
      if (!menu.hidden) {
        event.preventDefault();
        closeMenu();
      }
    } else if (event.key === "Backspace" && input.value === "" && tags.length > 0) {
      removeTag(tags[tags.length - 1]);
    }
  });

  input.addEventListener("blur", () => {
    setTimeout(() => closeMenu(), 140);
  });

  if (signal) {
    signal.addEventListener("abort", () => clearTimeout(timer), { once: true });
  }

  renderChips();

  const apiObj = {
    element: root,
    getTags: () => tags.slice(),
    setTags(nextTags) {
      tags = uniqStrings(nextTags);
      renderChips();
    },
  };
  root.getTags = apiObj.getTags;
  root.setTags = apiObj.setTags;
  return apiObj;
}

/* ------------------------------------------------------------------------- */
/* Responsive Drawer Shell Helper                                            */
/* ------------------------------------------------------------------------- */

function createSidebarShell(title, activeCount, contentNode) {
  let open = activeCount > 0;
  const body = h("div", { class: "ao3-filter-drawer-body", dataset: { open: String(open) } }, contentNode);
  const toggleBtn = h("button", {
    class: "ao3-filter-drawer-toggle",
    type: "button",
    attrs: { "aria-expanded": String(open) },
    on: {
      click: () => {
        open = !open;
        body.dataset.open = String(open);
        toggleBtn.setAttribute("aria-expanded", String(open));
      },
    },
  },
  h("span", { class: "ao3-filter-drawer-toggle__left" },
    svg("filter"),
    h("span", { text: title }),
    activeCount > 0 ? badge(String(activeCount), "ok") : null,
  ),
  svg("chevron", "md-icon ao3-filter-drawer-toggle__chevron"),
  );

  return h("aside", { class: "ao3-filter-sidebar", attrs: { "aria-label": title } }, toggleBtn, body);
}

/* ------------------------------------------------------------------------- */
/* Live AO3 Tag Browse Filter Sidebar                                        */
/* ------------------------------------------------------------------------- */

function countLiveActiveFilters(state) {
  let n = 0;
  if (state.q) n += 1;
  if (state.complete) n += 1;
  if (state.crossover) n += 1;
  if (state.words_from) n += 1;
  if (state.words_to) n += 1;
  if (state.language) n += 1;
  n += (state.include_tag?.length ?? 0);
  n += (state.exclude_tag?.length ?? 0);
  return n;
}

/**
 * Renders the AO3-style Sort & Filter sidebar for live tag browsing.
 * Batches all changes until the user submits "Sort and Filter".
 */
export function renderLiveFilterSidebar({ facets = {}, state = {}, onApply, onClear, signal } = {}) {
  const incSelected = new Set(uniqStrings(state.include_tag).map((t) => t.toLowerCase()));
  const excSelected = new Set(uniqStrings(state.exclude_tag).map((t) => t.toLowerCase()));
  const matchedInc = new Set();
  const matchedExc = new Set();

  const incCheckboxes = [];
  const excCheckboxes = [];

  const form = h("form", { class: "ao3-filter-form", attrs: { novalidate: "" } });

  // Sort & Direction
  const sortSelect = buildSelect(LIVE_SORT_OPTIONS, state.sort || "revised_at", "Sort by");
  const dirSelect = buildSelect([
    { value: "desc", label: "Descending" },
    { value: "asc", label: "Ascending" },
  ], state.direction || "desc", "Sort direction");

  form.append(
    h("h2", { class: "ao3-filter-heading", text: "Sort and Filter" }),
    h("div", { class: "field" }, h("label", { class: "field__label", text: "Sort by" }), sortSelect),
    h("div", { class: "field" }, h("label", { class: "field__label", text: "Direction" }), dirSelect),
  );

  function appendFacetSection(sectionTitle, selectedSet, matchedSet, boxList, acKindPlaceholder, acInitial) {
    form.append(h("h3", { class: "ao3-filter-section-label", text: sectionTitle }));
    for (const group of LIVE_FACET_GROUPS) {
      const entries = normalizeFacetEntries(facets?.[group.key]);
      if (entries.length === 0) continue;
      let checkedInGroup = 0;
      const listEl = h("div", { class: "ao3-facet-list" });
      for (const entry of entries) {
        const key = entry.name.toLowerCase();
        const checked = selectedSet.has(key);
        if (checked) {
          matchedSet.add(key);
          checkedInGroup += 1;
        }
        const cb = h("input", { type: "checkbox", value: entry.name });
        cb.checked = checked;
        boxList.push(cb);
        listEl.append(
          h("label", { class: "ao3-facet-row" },
            cb,
            h("span", { class: "ao3-facet-row__name", text: entry.name }),
            entry.count !== null ? h("span", { class: "ao3-facet-row__count", text: `(${formatCount(entry.count)})` }) : null,
          ),
        );
      }
      const details = h("details", { class: "ao3-filter-group" },
        h("summary", { class: "ao3-filter-group__summary" },
          h("span", { text: group.label }),
          h("span", { class: "ao3-filter-group__meta", text: checkedInGroup > 0 ? `${checkedInGroup} selected` : String(entries.length) }),
        ),
        h("div", { class: "ao3-filter-group__body" }, listEl),
      );
      if (checkedInGroup > 0) details.open = true;
      form.append(details);
    }

    const otherTags = acInitial.filter((t) => !matchedSet.has(t.toLowerCase()));
    const ac = createTagAutocompleteInput({
      kind: "tag",
      placeholder: acKindPlaceholder,
      initialTags: otherTags,
      signal,
    });
    form.append(
      h("div", { class: "field" },
        h("label", { class: "field__label", text: acKindPlaceholder }),
        ac.element,
      ),
    );
    return ac;
  }

  const incAc = appendFacetSection(
    "Include",
    incSelected,
    matchedInc,
    incCheckboxes,
    "Other tags to include",
    uniqStrings(state.include_tag),
  );
  const excAc = appendFacetSection(
    "Exclude",
    excSelected,
    matchedExc,
    excCheckboxes,
    "Other tags to exclude",
    uniqStrings(state.exclude_tag),
  );

  // More Options
  const crossoverSelect = buildSelect([
    { value: "", label: "Include crossovers" },
    { value: "F", label: "Exclude crossovers" },
    { value: "T", label: "Show only crossovers" },
  ], state.crossover || "", "Crossovers");

  const completeSelect = buildSelect([
    { value: "", label: "All works" },
    { value: "T", label: "Complete works only" },
    { value: "F", label: "Works in progress only" },
  ], state.complete || "", "Completion status");

  const wordsFromInput = h("input", {
    class: "text-field",
    type: "number",
    attrs: { min: "0", step: "100", placeholder: "From", "aria-label": "Minimum word count" },
  });
  wordsFromInput.value = String(state.words_from ?? "");

  const wordsToInput = h("input", {
    class: "text-field",
    type: "number",
    attrs: { min: "0", step: "100", placeholder: "To", "aria-label": "Maximum word count" },
  });
  wordsToInput.value = String(state.words_to ?? "");

  const qInput = h("input", {
    class: "text-field",
    type: "search",
    attrs: { placeholder: "Keywords within results…", "aria-label": "Search within results" },
  });
  qInput.value = String(state.q ?? "");

  const langSelect = buildSelect(AO3_LANGUAGES, state.language || "", "Language");

  const moreOpen = Boolean(
    state.crossover || state.complete || state.words_from || state.words_to || state.q || state.language,
  );
  const moreDetails = h("details", { class: "ao3-filter-group" },
    h("summary", { class: "ao3-filter-group__summary" }, h("span", { text: "More Options" })),
    h("div", { class: "ao3-filter-group__body" },
      h("div", { class: "field" }, h("label", { class: "field__label", text: "Crossovers" }), crossoverSelect),
      h("div", { class: "field" }, h("label", { class: "field__label", text: "Completion Status" }), completeSelect),
      h("div", { class: "field" },
        h("label", { class: "field__label", text: "Word Count" }),
        h("div", { class: "ao3-range-row" }, wordsFromInput, wordsToInput),
      ),
      h("div", { class: "field" }, h("label", { class: "field__label", text: "Search within results" }), qInput),
      h("div", { class: "field" }, h("label", { class: "field__label", text: "Language" }), langSelect),
    ),
  );
  if (moreOpen) moreDetails.open = true;
  form.append(moreDetails);

  // Actions
  form.append(
    h("div", { class: "ao3-filter-actions" },
      button("Sort and Filter", { variant: "filled", type: "submit" }),
      button("Clear filters", { variant: "text", onClick: () => onClear?.() }),
    ),
  );

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const includeTags = uniqStrings([
      ...incCheckboxes.filter((cb) => cb.checked).map((cb) => cb.value),
      ...incAc.getTags(),
    ]);
    const excludeTags = uniqStrings([
      ...excCheckboxes.filter((cb) => cb.checked).map((cb) => cb.value),
      ...excAc.getTags(),
    ]);
    onApply?.({
      sort: sortSelect.value || "revised_at",
      direction: dirSelect.value || "desc",
      include_tag: includeTags,
      exclude_tag: excludeTags,
      crossover: crossoverSelect.value,
      complete: completeSelect.value,
      words_from: wordsFromInput.value.trim(),
      words_to: wordsToInput.value.trim(),
      q: qInput.value.trim(),
      language: langSelect.value,
    });
  });

  return createSidebarShell("Sort and Filter", countLiveActiveFilters(state), form);
}

/* ------------------------------------------------------------------------- */
/* Cached Library Local Filter Sidebar                                       */
/* ------------------------------------------------------------------------- */

function countCachedActiveFilters(state) {
  let n = 0;
  if (state.q) n += 1;
  if (state.rating) n += 1;
  if (state.fandom) n += 1;
  if (state.author) n += 1;
  if (state.tag) n += 1;
  if (state.language) n += 1;
  if (state.complete) n += 1;
  return n;
}

/**
 * Renders the local `ao3.db` filter sidebar. Fires `onChange(nextState)`
 * immediately on control changes (zero upstream requests).
 */
export function renderCachedFilterSidebar({ facets = {}, state = {}, onChange, onClear } = {}) {
  const current = {
    q: String(state.q ?? ""),
    sort: String(state.sort ?? "updated"),
    complete: String(state.complete ?? ""),
    rating: String(state.rating ?? ""),
    fandom: String(state.fandom ?? ""),
    author: String(state.author ?? ""),
    tag: String(state.tag ?? ""),
    language: String(state.language ?? ""),
  };

  const emit = (patch) => {
    Object.assign(current, patch);
    onChange?.({ ...current });
  };

  const wrap = h("div", { class: "ao3-filter-form" });

  let qTimer = 0;
  const qInput = h("input", {
    class: "text-field",
    type: "search",
    attrs: { placeholder: "Filter cached works…", "aria-label": "Filter cached works" },
  });
  qInput.value = current.q;
  qInput.addEventListener("input", () => {
    clearTimeout(qTimer);
    qTimer = setTimeout(() => emit({ q: qInput.value.trim() }), 180);
  });

  const sortSelect = buildSelect(CACHED_SORT_OPTIONS, current.sort, "Sort cached works");
  sortSelect.addEventListener("change", () => emit({ sort: sortSelect.value }));

  const completeSelect = buildSelect([
    { value: "", label: "All works" },
    { value: "true", label: "Complete only" },
    { value: "false", label: "In progress only" },
  ], current.complete, "Completion status");
  completeSelect.addEventListener("change", () => emit({ complete: completeSelect.value }));

  wrap.append(
    h("h2", { class: "ao3-filter-heading", text: "Filter Cached Library" }),
    h("div", { class: "field" }, h("label", { class: "field__label", text: "Quick search" }), qInput),
    h("div", { class: "field" }, h("label", { class: "field__label", text: "Sort by" }), sortSelect),
    h("div", { class: "field" }, h("label", { class: "field__label", text: "Completion" }), completeSelect),
  );

  for (const group of CACHED_FACET_GROUPS) {
    const entries = normalizeFacetEntries(facets?.[group.key]);
    if (entries.length === 0) continue;
    const selectedVal = current[group.stateKey];
    const listEl = h("div", { class: "ao3-facet-list" });
    for (const entry of entries) {
      const checked = selectedVal.toLowerCase() === entry.name.toLowerCase();
      const cb = h("input", { type: "checkbox", value: entry.name });
      cb.checked = checked;
      cb.addEventListener("change", () => {
        emit({ [group.stateKey]: cb.checked ? entry.name : "" });
      });
      listEl.append(
        h("label", { class: "ao3-facet-row" },
          cb,
          h("span", { class: "ao3-facet-row__name", text: entry.name }),
          entry.count !== null ? h("span", { class: "ao3-facet-row__count", text: `(${formatCount(entry.count)})` }) : null,
        ),
      );
    }
    const details = h("details", { class: "ao3-filter-group" },
      h("summary", { class: "ao3-filter-group__summary" },
        h("span", { text: group.label }),
        h("span", { class: "ao3-filter-group__meta", text: selectedVal ? "1 selected" : String(entries.length) }),
      ),
      h("div", { class: "ao3-filter-group__body" }, listEl),
    );
    if (selectedVal || group.key === "ratings" || group.key === "fandoms") details.open = true;
    wrap.append(details);
  }

  wrap.append(
    h("div", { class: "ao3-filter-actions" },
      button("Clear filters", { variant: "outlined", onClick: () => onClear?.() }),
    ),
  );

  return createSidebarShell("Filter Cached Library", countCachedActiveFilters(current), wrap);
}
