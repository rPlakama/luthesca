/**
 * Luthesca — AO3 Known Tags & Fandoms Browser tab.
 *
 * Defaults to locally stored Known Tags (`GET /api/v1/ao3/known-tags`, zero
 * upstream AO3 requests) and provides on-demand AO3 tag search & fandom
 * directory loading, persisting every discovered valid tag into the shared
 * server-side `ao3_known_tags.db`.
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { badge, button, clear, emptyState, errorState, formatCount, h } from "./ui.js";
import { ao3ErrorText } from "./ao3_session.js";
import { tagHref } from "./ao3_cards.js";

const MEDIA_OPTIONS = [
  "Anime & Manga", "Books & Literature", "Cartoons & Comics & Graphic Novels",
  "Celebrities & Real People", "Movies", "Music & Bands", "Other Media",
  "Theater", "TV Shows", "Video Games", "Uncategorized Fandoms",
];

const KIND_FILTERS = [
  { id: "all", label: "All Tags" },
  { id: "fandom", label: "Fandoms" },
  { id: "relationship", label: "Relationships" },
  { id: "character", label: "Characters" },
  { id: "freeform", label: "Additional Tags" },
];

const KIND_LABELS = {
  fandom: "Fandom",
  relationship: "Relationship",
  character: "Character",
  freeform: "Additional Tag",
  pseud: "Creator",
  tag: "Tag",
};

const AO3_SEARCH_TYPES = {
  fandom: "Fandom",
  relationship: "Relationship",
  character: "Character",
  freeform: "Freeform",
};

function extractList(raw, keys) {
  if (Array.isArray(raw)) return raw;
  if (!raw || typeof raw !== "object") return [];
  for (const key of keys) {
    if (Array.isArray(raw[key])) return raw[key];
  }
  return [];
}

function makeField(label, control) {
  return h("div", { class: "field" }, h("label", { class: "field__label", text: label }), control);
}

/** Renders the Known Tags & Fandoms tab inside `/ao3`. */
export async function renderFandomsTab(panel, ctx) {
  let activeKind = "all";
  let qTimer = 0;

  const tagSearchInput = h("input", {
    class: "text-field",
    type: "search",
    attrs: { placeholder: "Filter known tags or search AO3…", "aria-label": "Search tags" },
  });
  const liveSearchBtn = button("Search AO3", {
    variant: "tonal",
    icon: "search",
    type: "submit",
  });
  const tagSearchForm = h("form", { class: "ao3-toolbar" }, tagSearchInput, liveSearchBtn);

  const mediumSelect = h("select", { class: "select-field", attrs: { "aria-label": "Medium" } });
  for (const medium of MEDIA_OPTIONS) {
    mediumSelect.append(h("option", { value: medium, text: medium }));
  }
  const loadFandomsBtn = button("Browse AO3", {
    variant: "outlined",
    icon: "filter",
    onClick: () => void loadFandoms(),
  });
  const mediumToolbar = h("div", { class: "ao3-toolbar" }, mediumSelect, loadFandomsBtn);

  const kindChips = h("div", { class: "ao3-chip-row", attrs: { role: "group", "aria-label": "Filter known tags by kind" } });
  const chipButtons = new Map();
  const statusLine = h("p", { class: "muted", text: "Loading known tags…" });
  const outWrap = h("div", { class: "ao3-tag-grid" });

  for (const kind of KIND_FILTERS) {
    const btn = h("button", {
      class: "filter-chip search-scope-chip",
      type: "button",
      attrs: { "aria-pressed": String(kind.id === activeKind) },
      text: kind.label,
      on: {
        click: () => {
          activeKind = kind.id;
          for (const [id, b] of chipButtons.entries()) {
            b.setAttribute("aria-pressed", String(id === activeKind));
          }
          void loadKnownTags();
        },
      },
    });
    chipButtons.set(kind.id, btn);
    kindChips.append(btn);
  }

  panel.append(
    h("div", { class: "settings-card stack" },
      h("div", { class: "ao3-form-grid" },
        makeField("Known Tags & Tag Search", tagSearchForm),
        makeField("Browse AO3 fandoms by medium", mediumToolbar),
      ),
      kindChips,
      statusLine,
    ),
    outWrap,
  );

  function updateChipCounts(counts) {
    if (!counts || typeof counts !== "object") return;
    let totalNonPseud = 0;
    for (const [k, v] of Object.entries(counts)) {
      if (k !== "pseud" && Number.isFinite(Number(v))) totalNonPseud += Number(v);
    }
    for (const kind of KIND_FILTERS) {
      const btn = chipButtons.get(kind.id);
      if (!btn) continue;
      const n = kind.id === "all" ? totalNonPseud : Number(counts[kind.id] ?? 0);
      btn.textContent = n > 0 ? `${kind.label} (${formatCount(n)})` : kind.label;
    }
  }

  function renderTagEntries(items, { emptyTitle, emptyText, showKind = false } = {}) {
    clear(outWrap);
    if (items.length === 0) {
      outWrap.append(emptyState({
        title: emptyTitle || "No tags found",
        text: emptyText || undefined,
        icon: "filter",
      }));
      return;
    }
    for (const entry of items) {
      const name = typeof entry === "string" ? entry : String(entry?.name ?? entry?.tag ?? "");
      if (!name) continue;
      const rawCount = typeof entry === "object"
        ? (entry?.work_count ?? entry?.count ?? null)
        : null;
      const count = rawCount !== null && rawCount !== undefined && Number(rawCount) > 0
        ? Number(rawCount)
        : null;
      const kindKey = typeof entry === "object" ? String(entry?.kind ?? "").toLowerCase() : "";
      const kindLabel = showKind && KIND_LABELS[kindKey] ? KIND_LABELS[kindKey] : null;
      const meta = [];
      if (kindLabel) meta.push(badge(kindLabel));
      if (count !== null) meta.push(h("span", { class: "muted", text: `${formatCount(count)} works` }));

      outWrap.append(
        h("a", {
          class: "ao3-tag-card",
          attrs: { href: tagHref(name), "data-nav-link": "" },
        },
        h("span", { class: "ao3-tag-card__name", text: name }),
        meta.length > 0 ? h("span", { class: "ao3-tag-card__meta" }, ...meta) : null,
        ),
      );
    }
  }

  async function loadKnownTags() {
    clear(outWrap);
    const term = tagSearchInput.value.trim();
    statusLine.textContent = "Filtering stored known tags…";
    try {
      const raw = await api.ao3.knownTags({
        q: term || undefined,
        kind: activeKind !== "all" ? activeKind : undefined,
        limit: 120,
      }, { signal: ctx.signal });
      updateChipCounts(raw?.counts);
      const items = extractList(raw, ["tags", "items"]);
      const total = Number(raw?.total ?? items.length);
      statusLine.textContent = term
        ? `${formatCount(total)} known tag${total === 1 ? "" : "s"} matching “${term}” (stored locally)`
        : `${formatCount(total)} known tag${total === 1 ? "" : "s"} stored locally · zero AO3 requests`;
      renderTagEntries(items, {
        emptyTitle: term ? "No known tags matched" : "No known tags stored yet",
        emptyText: term
          ? "Click “Search AO3” to query AO3 live and save matching valid tags."
          : "Valid tags are saved automatically as you search, browse fandoms, or cache AO3 works.",
        showKind: activeKind === "all",
      });
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(outWrap);
      statusLine.textContent = "Could not load known tags.";
      outWrap.append(errorState({
        title: "Could not load known tags",
        text: ao3ErrorText(error),
        onRetry: () => void loadKnownTags(),
      }));
    }
  }

  async function loadLiveTags(term) {
    clear(outWrap);
    statusLine.textContent = `Searching AO3 live for “${term}”…`;
    outWrap.append(h("p", { class: "muted", text: "Searching AO3 tags…" }));
    try {
      const raw = await api.ao3.tags({
        q: term,
        type: activeKind !== "all" ? AO3_SEARCH_TYPES[activeKind] : undefined,
        live: 1,
      }, { signal: ctx.signal });
      const items = extractList(raw, ["tags", "items", "results"]);
      const total = Number(raw?.total ?? items.length);
      statusLine.textContent = `${formatCount(total)} AO3 tag${total === 1 ? "" : "s"} found (saved to Known Tags)`;
      renderTagEntries(items, {
        emptyTitle: "No matching AO3 tags found",
        emptyText: "Try a shorter keyword or switch tag type.",
        showKind: true,
      });
      // Refresh stored counts quietly after saving new tags.
      void api.ao3.knownTags({ limit: 1 }, { signal: ctx.signal })
        .then((meta) => updateChipCounts(meta?.counts))
        .catch(() => {});
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(outWrap);
      statusLine.textContent = "AO3 tag search failed.";
      outWrap.append(errorState({
        title: "Could not search tags",
        text: ao3ErrorText(error),
        onRetry: () => void loadLiveTags(term),
      }));
    }
  }

  async function loadFandoms() {
    clear(outWrap);
    const medium = mediumSelect.value;
    statusLine.textContent = `Loading ${medium} fandoms from AO3…`;
    outWrap.append(h("p", { class: "muted", text: `Loading ${medium} fandoms…` }));
    try {
      const raw = await api.ao3.fandoms(medium, { signal: ctx.signal });
      const items = extractList(raw, ["fandoms", "tags", "items"]);
      statusLine.textContent = `${formatCount(items.length)} fandoms in ${medium} (cached & saved to Known Tags)`;
      renderTagEntries(items, {
        emptyTitle: "No fandoms returned for this category",
        showKind: false,
      });
      void api.ao3.knownTags({ limit: 1 }, { signal: ctx.signal })
        .then((meta) => updateChipCounts(meta?.counts))
        .catch(() => {});
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(outWrap);
      statusLine.textContent = "Could not load fandoms.";
      outWrap.append(errorState({
        title: "Could not load fandoms",
        text: ao3ErrorText(error),
        onRetry: () => void loadFandoms(),
      }));
    }
  }

  tagSearchInput.addEventListener("input", () => {
    clearTimeout(qTimer);
    qTimer = setTimeout(() => void loadKnownTags(), 160);
  });

  tagSearchForm.addEventListener("submit", (event) => {
    event.preventDefault();
    clearTimeout(qTimer);
    const term = tagSearchInput.value.trim();
    if (term) void loadLiveTags(term);
    else void loadKnownTags();
  });

  if (ctx.signal) {
    ctx.signal.addEventListener("abort", () => clearTimeout(qTimer), { once: true });
  }

  await loadKnownTags();
}
