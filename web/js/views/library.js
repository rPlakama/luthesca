/**
 * Luthesca — Home dashboard + virtualized Library grid (T4.3 §B.1.4).
 *
 * The library mounts only the visible window of works through `VirtualGrid`
 * (Rust `GridCalculator` when WASM is ready, arithmetic-identical JS fallback
 * otherwise), filters by media type via M3 filter chips, and pages the catalog
 * with the `/api/v1/works` keyset cursor.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { initMenus, initSplitButtons } from "../components.js";
import { normalizeHistory } from "./normalize.js";
import {
  clear,
  button,
  emptyState,
  errorState,
  formatLabel,
  formatTime,
  h,
  loadingSkeletonGrid,
  mediaTypeLabel,
  pct,
  progressLinear,
  svg,
} from "./ui.js";
import { VirtualGrid } from "./virtual-grid.js";
import { defaultGridConfig } from "./wasm-client.js";

const PAGE_SIZE = 60;
const SORT_KEYS = ["updated", "title", "added", "series"];

/** M3 media-type filter-chip choices for the catalog. */
const MEDIA_TYPE_CHOICES = [
  { value: "", label: "All" },
  { value: "manga", label: "Mangas" },
  { value: "novel", label: "Novels" },
  { value: "book", label: "Books" },
];

const MEDIA_TYPE_PLURALS = { manga: "mangas", novel: "novels", book: "books" };

function mediaTypePlural(mediaType) {
  return MEDIA_TYPE_PLURALS[String(mediaType)] ?? "works";
}

/** `/library?sort=series` (the library's own Series sort option) wins over the default. */
function initialSort(ctx) {
  const raw = typeof ctx.query?.sort === "string" ? ctx.query.sort.trim() : "";
  return SORT_KEYS.includes(raw) ? raw : "updated";
}

/** `/library?library=<id>` → trimmed id; a repeated param keeps the first value. */
function libraryIdFromQuery(query) {
  const raw = query?.library;
  const value = Array.isArray(raw) ? raw[0] : raw;
  return typeof value === "string" ? value.trim() : "";
}

/** Resolve `?library=` against the account's ACL-scoped library list. */
function resolveLibrary(libraries, requestedId) {
  if (!requestedId) return { library: null, unknown: false };
  const list = Array.isArray(libraries) ? libraries : [];
  const found = list.find((entry) => String(entry?.id ?? "") === requestedId) ?? null;
  return found ? { library: found, unknown: false } : { library: null, unknown: true };
}

/**
 * On the server every work inherits its library root's declared media type, so
 * a selected library only offers "All" + filters that can return works. The
 * unselected catalogue keeps the full media-type chip set.
 */
function mediaTypeChoicesFor(library) {
  if (!library) return MEDIA_TYPE_CHOICES;
  const matching = MEDIA_TYPE_CHOICES.filter((choice) => choice.value === "" || choice.value === (library.mediaType ?? library.media_type));
  return matching.length > 1 ? matching : MEDIA_TYPE_CHOICES;
}

/** Round-tripped URL for a library selection, preserving an explicit sort. */
function libraryPath(libraryId, sort) {
  const params = new URLSearchParams();
  if (libraryId) params.set("library", libraryId);
  if (sort && sort !== "updated") params.set("sort", sort);
  const search = params.toString();
  return search ? `/library?${search}` : "/library";
}

/** Compact card label for API-filled series metadata: `<series> #<order>`. */
function seriesCardLabel(work) {
  const title = String(work.seriesTitle ?? "").trim();
  if (!title) return null;
  return { title, order: formatSeriesOrder(work.seriesOrder) };
}

/** 2 → "2", 13.5 → "13.5"; f64 noise and the 1e18 sort sentinel are dropped. */
function formatSeriesOrder(value) {
  const order = Number(value);
  if (!Number.isFinite(order) || Math.abs(order) >= 1e6) return null;
  return String(Number(order.toFixed(2)));
}

/** Build one M3 work card (cover 2:3 + title + author + reading progress). */
export function workCard(work, options = {}) {
  const series = seriesCardLabel(work);
  const card = h("a", {
    class: "work-card",
    attrs: {
      href: `/works/${encodeURIComponent(work.id)}`,
      "aria-label": `${work.title}${work.author ? ` by ${work.author}` : ""}${series ? ` — series ${series.title}${series.order ? ` #${series.order}` : ""}` : ""}`,
    },
  });
  const cover = h("div", { class: "work-card__cover" });
  cover.append(h("div", { class: "work-card__cover-art", attrs: { "aria-hidden": "true" } }));
  if (work.coverUrl || work.id) {
    const revision = work.updatedAt ? String(work.updatedAt).slice(-8) : undefined;
    const image = h("img", {
      src: work.coverUrl || api.coverUrl(work.id, "thumb", revision),
      alt: "",
      loading: "lazy",
      decoding: "async",
      attrs: { width: "320", height: "480" },
    });
    image.addEventListener("error", () => image.remove(), { once: true });
    cover.append(image);
  }
  cover.append(h("span", { class: "work-card__badge", text: mediaTypeLabel(work.mediaType) }));
  // F3: the caption block below the 2:3 cover is already line-exact at the
  // grid's minimum card width, so the series label rides the cover as a
  // compact caption instead of adding a third caption line (density holds).
  if (series) {
    const label = h("span", {
      class: "work-card__series",
      attrs: { title: `Series: ${series.title}${series.order ? ` #${series.order}` : ""}` },
    });
    label.append(h("span", { class: "work-card__series-title", text: series.title }));
    if (series.order) {
      label.append(h("span", { class: "work-card__series-order", attrs: { "aria-hidden": "true" }, text: `#${series.order}` }));
    }
    cover.append(label);
  }
  const reading = work.progress ? pct(work.progress) : 0;
  if (options.showProgress !== false && reading > 0) {
    cover.append(h("div", { class: "work-card__progress" }, progressLinear(reading, `${work.title} reading progress`)));
  }
  card.append(cover);
  card.append(h("h3", { class: "work-card__title", text: work.title }));
  const metaBits = [work.author || mediaTypeLabel(work.mediaType)];
  if (work.format) metaBits.push(formatLabel(work.format));
  card.append(h("p", { class: "work-card__meta", text: metaBits.join(" · ") }));
  return card;
}

/** Render the Home dashboard: continue reading + recent additions. */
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
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Home");

  const sections = h("div", { class: "view" });
  page.append(sections);
  const continueSection = section("Continue reading", "Pick up where you left off", "book");
  const recentSection = section("Recently added", "Fresh scans from your libraries", "plus");
  sections.append(continueSection.element, recentSection.element);

  const skeletons = loadingSkeletonGrid(8, "Loading your catalog");
  recentSection.body.append(skeletons);

  try {
    const [continueResult, recentResult] = await Promise.allSettled([
      api.history.list({ limit: 24 }, { signal: ctx.signal }),
      api.works.list({ sort: "added", limit: 12 }, { signal: ctx.signal }),
    ]);
    const recent = recentResult.status === "fulfilled" ? recentResult.value.works : [];
    const inProgress = continueResult.status === "fulfilled"
      ? normalizeHistory(continueResult.value)
        .map((entry) => entry.work)
        .filter((work) => work && !work.progress?.completed)
      : [];
    clear(skeletons);
    if (inProgress.length > 0) {
      continueSection.element.hidden = false;
      const row = h("div", { class: "continue-row" });
      for (const work of inProgress.slice(0, 8)) row.append(workCard(work));
      continueSection.body.append(row);
    } else {
      continueSection.element.hidden = true;
    }
    recentSection.body.replaceChildren();
    if (recent.length === 0) {
      recentSection.body.append(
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
      const grid = h("div", { class: "continue-row" });
      for (const work of recent.slice(0, 12)) grid.append(workCard(work));
      recentSection.body.append(grid);
    }
  } catch (error) {
    clear(skeletons);
    recentSection.body.replaceChildren(
      errorState({
        title: "Could not load your catalog",
        text: ctx.shell.reportError ? errorText(error) : String(error),
        onRetry: () => renderHome(ctx),
      }),
    );
  }

  return () => {};
}

function section(title, subtitle, iconName) {
  const element = h("section", { class: "section" });
  const header = h("div", { class: "section__header" });
  const wrapper = h("div", { class: "cluster" });
  wrapper.append(svg(iconName));
  const text = h("div", {});
  text.append(h("h2", { class: "section__title", text: title }), h("p", { class: "section__subtitle", text: subtitle }));
  wrapper.append(text);
  header.append(wrapper);
  const body = h("div", {});
  element.append(header, body);
  return { element, body };
}

/** Render the virtualized `/library` grid with M3 filter chips + keyset paging. */
export async function renderLibrary(ctx) {
  clear(ctx.root);
  const libraries = Array.isArray(ctx.libraries) ? ctx.libraries : [];
  const requestedLibraryId = libraryIdFromQuery(ctx.query);
  const resolved = resolveLibrary(libraries, requestedLibraryId);
  const library = resolved.library;
  const libraryId = library ? String(library.id) : "";
  const libraryName = library ? String(library.name || library.id) : "";
  const state = {
    mediaType: "",
    sort: initialSort(ctx),
    libraryId,
    works: [],
    nextCursor: null,
    total: null,
    loading: false,
    exhausted: false,
  };
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  const title = h("h1", { class: "page-title", text: libraryName || "Library" });
  const subtitle = h("p", {
    class: "page-subtitle",
    text: libraryName ? `Works in ${libraryName}.` : "Your scanned manga, novels and books.",
  });
  headerText.append(title, subtitle);
  header.append(headerText);
  page.append(header);

  // Graceful unknown `?library=`: fall back to the full catalogue with a
  // non-blocking notice (the drawer applies the same "All works" fallback).
  if (resolved.unknown && requestedLibraryId) {
    page.append(h("p", {
      class: "library-notice",
      attrs: { role: "status", "data-library-notice": "unknown" },
      text: `“${requestedLibraryId}” isn’t one of your libraries — showing all works.`,
    }));
  }

  // Mobile-friendly library switcher (the large-window drawer carries the same
  // links): an M3 chip row above the media-type chips. Hidden with ≤1 library
  // unless a library was selected explicitly (so "All libraries" stays reachable).
  const libraryChooser = buildLibrarySelector({ libraries, selectedId: libraryId, onSelect: (nextId) => {
    if (nextId === libraryId) return;
    void ctx.navigate(libraryPath(nextId, state.sort));
  } });
  if (libraryChooser && (libraries.length > 1 || libraryId)) page.append(libraryChooser);

  const toolbar = h("div", { class: "library-toolbar", attrs: { role: "group", "aria-label": "Library filters" } });
  const chips = h("div", { class: "chip-set", attrs: { "data-filter-group": "single", role: "group", "aria-label": "Media type" } });
  for (const entry of mediaTypeChoicesFor(library)) {
    const chip = h("button", {
      class: "filter-chip",
      type: "button",
      attrs: {
        "data-filter-chip": "",
        "data-media-type": entry.value,
        "aria-pressed": entry.value === "" ? "true" : "false",
      },
    });
    // M3 two-cue selection (U2-4): leading checkmark + tonal fill.
    chip.append(svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: entry.label }));
    chips.append(chip);
  }
  const sortSplit = buildSortSplit(state.sort);
  const spacer = h("div", { class: "library-toolbar__spacer" });
  // W2: discoverability for the new series browser. A text-button link sits
  // beside the sort split button; it is a real 48dp target and never wraps the
  // toolbar on compact widths (the toolbar already wraps its groups).
  const seriesLink = h("a", {
    class: "button button--text library-toolbar__series",
    attrs: { href: "/series", "aria-label": "Browse all series" },
  });
  seriesLink.append(svg("toc"), h("span", { text: "Series" }));
  toolbar.append(chips, spacer, seriesLink, sortSplit.element);
  page.append(toolbar, sortSplit.menu);
  initMenus(page);
  initSplitButtons(page);

  const gridContainer = h("div", {
    class: "virtual-grid",
    attrs: {
      tabindex: "0",
      "aria-label": libraryName ? `Works in ${libraryName}` : "Library works",
      "aria-describedby": "library-grid-help",
    },
  });
  const gridStatus = h("div", { class: "grid-status", attrs: { role: "status", "aria-live": "polite" } });
  const statusText = h("span", { text: "Loading catalog…" });
  gridStatus.append(statusText);
  const skeleton = loadingSkeletonGrid(12, libraryName ? `Loading works in ${libraryName}` : "Loading library catalog");
  const gridHelp = h("p", {
    class: "visually-hidden",
    id: "library-grid-help",
    text: "Use arrow keys or J and K to move between works, then Enter to open.",
  });
  page.append(skeleton, gridContainer, gridHelp, gridStatus);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle(libraryName || "Library");
  // Compact widths make the selector a single scrolling chip row; keep the
  // current library chip fully visible instead of half-clipped at the edge.
  const activeChoice = libraryChooser?.querySelector('[data-library-choice][aria-pressed="true"]');
  if (activeChoice) {
    const row = activeChoice.parentElement;
    if (row && row.scrollWidth > row.clientWidth) {
      row.scrollLeft = Math.max(0, activeChoice.offsetLeft - 12);
    }
  }

  // F3 density hand-off: at large/XL the shell shows a 240px navigation
  // surface, so the grid trades a little card width for a non-decreasing
  // column count across the 1199→1200 breakpoint (U5-02). A function config is
  // re-evaluated on every relayout so live resizes pick the right minimum.
  const baseConfig = {
    ...(await safeGridConfig()),
    // Cover is 2:3; the caption block needs extra height below it.
    cardAspect: 1.85,
    padding: 0,
    overscanRows: 1,
    maxColumns: 8,
  };
  const config = () => ({
    ...baseConfig,
    minCardWidth: window.innerWidth >= 1200 ? 120 : 140,
  });
  let grid = null;

  const renderItem = (work) => workCard(work);

  const inLibrarySuffix = libraryName ? ` in ${libraryName}` : "";

  function updateStatus() {
    if (state.works.length === 0) {
      statusText.textContent = "";
      return;
    }
    const total = state.total;
    statusText.textContent = total !== null && total !== undefined
      ? `Showing ${state.works.length.toLocaleString()} of ${Number(total).toLocaleString()} works${inLibrarySuffix}`
      : `Showing ${state.works.length.toLocaleString()} works${inLibrarySuffix}`;
  }

  let activeController = null;
  let requestSeq = 0;

  async function loadMore({ reset = false } = {}) {
    if (!reset && (state.loading || state.exhausted)) return;
    if (reset && activeController) {
      activeController.abort();
      activeController = null;
    }
    const seq = ++requestSeq;
    const controller = new AbortController();
    activeController = controller;
    const onRouteAbort = () => controller.abort();
    ctx.signal?.addEventListener("abort", onRouteAbort, { once: true });
    state.loading = true;
    if (reset) {
      state.works = [];
      state.nextCursor = null;
      state.exhausted = false;
      state.total = null;
      state.sort = reset.sort ?? state.sort;
      state.mediaType = reset.mediaType ?? state.mediaType;
      state.libraryId = reset.libraryId ?? state.libraryId;
    }
    if (!statusText.isConnected || gridStatus.firstElementChild !== statusText) {
      gridStatus.replaceChildren(statusText);
    }
    statusText.textContent = "Loading catalog…";
    try {
      const result = await api.works.list({
        limit: PAGE_SIZE,
        cursor: state.nextCursor ?? undefined,
        // api.js normalises the query keys to the frozen snake_case contract.
        mediaType: state.mediaType || undefined,
        libraryId: state.libraryId || undefined,
        sort: state.sort,
      }, { signal: controller.signal });
      if (seq !== requestSeq) return;
      const fresh = result.works;
      state.works = state.nextCursor ? [...state.works, ...fresh] : fresh;
      state.nextCursor = result.nextCursor;
      state.total = result.total ?? state.total;
      state.exhausted = !result.nextCursor;
      skeleton.remove();
      if (!gridContainer.isConnected) page.append(gridContainer);
      gridContainer.hidden = false;
      gridContainer.dataset.total = String(state.total ?? state.works.length);
      if (!grid) {
        grid = new VirtualGrid({
          container: gridContainer,
          config,
          renderItem,
          onNearEnd: () => loadMore(),
          onLayout: (slice) => {
            if (ctx.debug) {
              ctx.debug.patch("library", {
                total: state.total,
                loaded: state.works.length,
                mounted: grid ? grid.mountedCount() : 0,
                columns: slice.columns,
                source: slice.source,
                mediaType: state.mediaType,
                sort: state.sort,
                libraryId: state.libraryId || null,
                libraryName: libraryName || null,
                unknownLibrary: resolved.unknown,
              });
            }
          },
        });
        ctx.onDispose(() => grid && grid.destroy());
        await grid.setItems(state.works);
      } else {
        await grid.setItems(state.works);
      }
      if (seq !== requestSeq) return;
      updateStatus();
      if (state.works.length === 0) {
        gridContainer.hidden = true;
        const filtered = Boolean(state.mediaType);
        const empty = emptyState({
          title: filtered
            ? libraryName ? `No ${mediaTypePlural(state.mediaType)} in ${libraryName}` : "No works match this filter"
            : libraryName ? `No works in ${libraryName} yet` : "No works match this filter",
          text: filtered
            ? libraryName
              ? `Try another media type, or show every work in “${libraryName}”.`
              : "Try a different media type, or run another scan from the admin console."
            : libraryName
              ? "Run a scan from the admin console, or switch to another library."
              : "Add a library root in the admin console and run a scan.",
          icon: "library",
          action: filtered
            ? button(libraryName ? "Show all works in this library" : "Show all works", { variant: "tonal", onClick: () => setMediaType("") })
            : libraryName
              ? button("Show all works", { variant: "tonal", onClick: () => ctx.navigate("/library") })
              : null,
        });
        gridStatus.replaceChildren(empty);
      }
    } catch (error) {
      if (seq !== requestSeq || error?.name === "AbortError" || controller.signal.aborted) return;
      gridStatus.replaceChildren(
        errorState({
          title: libraryName ? `Could not load ${libraryName}` : "Could not load the library",
          text: errorText(error),
          onRetry: () => loadMore({ reset: true }),
        }),
      );
    } finally {
      ctx.signal?.removeEventListener("abort", onRouteAbort);
      if (seq === requestSeq) {
        state.loading = false;
        if (activeController === controller) activeController = null;
      }
    }
  }

  function setMediaType(mediaType) {
    if (state.mediaType === mediaType) return;
    state.mediaType = mediaType;
    for (const chip of chips.querySelectorAll("[data-filter-chip]")) {
      chip.setAttribute("aria-pressed", String(chip.dataset.mediaType === mediaType));
    }
    if (grid) grid.setItems([]);
    loadMore({ reset: true });
  }

  const onToolbarClick = (event) => {
    if (!(event.target instanceof Element)) return;
    const chip = event.target.closest("[data-filter-chip]");
    if (!chip || !chips.contains(chip)) return;
    // Read the intent from the clicked chip directly: T4.2's single-group
    // handler toggles aria-pressed later in the same dispatch, so relying on
    // it from a microtask would race the visual state.
    setMediaType(chip.dataset.mediaType ?? "");
  };
  page.addEventListener("click", onToolbarClick);

  sortSplit.element.addEventListener("sortchange", (event) => {
    const value = event.detail?.value;
    if (!value || value === state.sort) return;
    state.sort = value;
    loadMore({ reset: true });
  });

  sortSplit.menu.addEventListener("menuitemselect", (event) => {
    const value = event.detail?.value;
    if (!value || value === state.sort) return;
    state.sort = value;
    sortSplit.setLabel(sortLabel(value));
    loadMore({ reset: true });
  });

  await loadMore({ reset: true });
  ctx.setTitle(libraryName || "Library");
  return () => {
    page.removeEventListener("click", onToolbarClick);
    if (grid) grid.destroy();
  };
}

/**
 * Mobile/desktop library switcher: an M3 filter-chip row with "All libraries"
 * plus one chip per configured library. Selecting a chip navigates through the
 * router (no full reload); the active chip keeps the two-cue state (checkmark +
 * tonal fill) through the shared `.filter-chip[aria-pressed="true"]` styling.
 */
function buildLibrarySelector({ libraries, selectedId, onSelect }) {
  if (!Array.isArray(libraries) || libraries.length === 0) return null;
  const wrapper = h("div", {
    class: "library-selector",
    attrs: { role: "group", "aria-label": "Choose library", "data-library-selector": "" },
  });
  wrapper.append(h("p", { class: "library-selector__label", text: "Library" }));
  const row = h("div", { class: "chip-set" });
  const choices = [{ id: "", label: "All libraries" }, ...libraries
    .map((entry) => ({ id: String(entry?.id ?? ""), label: String(entry?.name || entry?.id || "") }))
    .filter((entry) => entry.id)];
  for (const choice of choices) {
    const active = choice.id === selectedId;
    const chip = h("button", {
      class: "filter-chip library-selector__chip",
      type: "button",
      attrs: {
        "data-library-choice": choice.id,
        "aria-pressed": active ? "true" : "false",
        "aria-label": choice.id ? `Show the ${choice.label} library` : "Show all libraries",
      },
    });
    chip.append(svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: choice.label }));
    chip.addEventListener("click", () => onSelect(choice.id));
    row.append(chip);
  }
  wrapper.append(row);
  return wrapper;
}

function buildSortSplit(initialSort) {
  const wrapper = h("div", { class: "split-button split-button--tonal", attrs: { "data-size": "s", role: "group", "aria-label": "Sort order" } });
  const main = h("button", { class: "split-button__main", type: "button" });
  const label = h("span", { class: "split-button__label", text: sortLabel(initialSort) });
  main.append(label);
  const trigger = h("button", {
    class: "split-button__trigger",
    type: "button",
    attrs: {
      "data-menu-trigger": "",
      "aria-haspopup": "menu",
      "aria-expanded": "false",
      "aria-controls": "menu-library-sort",
      "aria-label": "Sort order options",
    },
  });
  trigger.append(svg("chevron", "split-button__chevron"));
  wrapper.append(main, trigger);
  const menu = h("div", {
    class: "rounded-menu",
    id: "menu-library-sort",
    popover: "",
    attrs: { role: "menu", "aria-label": "Sort order" },
  });
  // Server-supported orders only: title | added | updated | series.
  for (const [value, text] of [["updated", "Recent"], ["title", "Title"], ["added", "Recently added"], ["series", "Series"]]) {
    const item = h("button", {
      class: "menu-item",
      type: "button",
      attrs: { role: "menuitem", "data-value": value, "data-label": `Sort: ${text}`, tabindex: "-1" },
    });
    item.append(svg("toc", "menu-item__icon"), h("span", { class: "menu-item__text", text }));
    menu.append(item);
  }
  const setLabel = (text) => {
    label.textContent = text;
    main.setAttribute("aria-label", `Sort order: ${text}`);
  };
  main.addEventListener("click", () => {
    const order = ["updated", "title", "added", "series"];
    const current = order.findIndex((value) => sortLabel(value) === label.textContent);
    const next = order[(current + 1) % order.length];
    setLabel(sortLabel(next));
    wrapper.dispatchEvent(new CustomEvent("sortchange", { detail: { value: next }, bubbles: true }));
  });
  return { element: wrapper, menu, setLabel };
}

const SORT_LABELS = {
  updated: "Sort: Recent",
  title: "Sort: Title",
  added: "Sort: Recently added",
  series: "Sort: Series",
};

function sortLabel(sort) {
  return SORT_LABELS[sort] ?? SORT_LABELS.updated;
}

async function safeGridConfig() {
  try {
    return await defaultGridConfig();
  } catch {
    return undefined;
  }
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 0) return "The server is unreachable.";
  if (error.status === 401) return "Your session expired.";
  return error.message || "Unexpected response from the server.";
}
