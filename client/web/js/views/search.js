/**
 * Luthesca — Hybrid search overlay (T4.3 §B.1.3).
 *
 * Native `<dialog>` opened with `/` or `Ctrl+K`; each keystroke streams a
 * debounced, abortable `GET /api/v1/search?q=&limit=` request. Results are an
 * M3 listbox with `[i/N]` position feedback and full keyboard selection
 * (↑/↓/j/k, Home/End, Enter, Escape).
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { closeDialog, openDialog } from "../components.js";
import { badge, clear, h, mediaTypeLabel, svg } from "./ui.js";

const DEBOUNCE_MS = 120;
const SCOPE_DEFS = [
  { id: "series", label: "Series" },
  { id: "works", label: "Individual Works" },
  { id: "ao3", label: "AO3", ao3Only: true },
];

/**
 * @param {{router: object, shell: object, debug?: {patch: Function}}} options
 */
export function installSearch(options) {
  const doc = document;
  const dialog = doc.getElementById("search-dialog");
  const input = doc.getElementById("search-input");
  const scopesBar = doc.getElementById("search-scopes");
  const resultsList = doc.getElementById("search-results");
  const status = doc.getElementById("search-status");
  const position = doc.getElementById("search-position");
  if (!dialog || !input || !resultsList) {
    return { open() {}, close() {}, setFeatures() {}, destroy() {} };
  }
  const initialAo3 = Boolean(options.features?.ao3Enabled ?? options.features?.ao3_enabled);
  const state = {
    query: "",
    results: [],
    index: -1,
    loading: false,
    sequence: 0,
    controller: null,
    timer: 0,
    lastQuery: null,
    lastTotal: 0,
    engine: null,
    ao3Enabled: initialAo3,
    // W1-W2: default to individual works + series so a plain query finds both
    // catalog kinds without first toggling the Series chip.
    scopes: new Set(["works", "series"]),
  };

  function visibleScopes() {
    return SCOPE_DEFS.filter((def) => !def.ao3Only || state.ao3Enabled);
  }

  function activeScopes() {
    return visibleScopes().filter((def) => state.scopes.has(def.id)).map((def) => def.id);
  }

  function renderScopes() {
    if (!scopesBar) return;
    clear(scopesBar);
    for (const def of visibleScopes()) {
      const pressed = state.scopes.has(def.id);
      const chip = h("button", {
        class: "filter-chip search-scope-chip",
        type: "button",
        attrs: {
          "data-scope": def.id,
          "aria-pressed": pressed ? "true" : "false",
        },
      }, svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: def.label }));
      scopesBar.append(chip);
    }
  }

  function toggleScope(scopeId) {
    const active = activeScopes();
    if (state.scopes.has(scopeId)) {
      if (active.length <= 1) {
        setStatus("Keep at least one search scope selected.");
        return;
      }
      state.scopes.delete(scopeId);
    } else {
      state.scopes.add(scopeId);
    }
    renderScopes();
    if (input.value.trim() !== "") runSearch(input.value);
  }

  function setFeatures(features) {
    const nextAo3 = Boolean(features?.ao3Enabled ?? features?.ao3_enabled);
    if (nextAo3 === state.ao3Enabled) return;
    state.ao3Enabled = nextAo3;
    if (!nextAo3) state.scopes.delete("ao3");
    if (activeScopes().length === 0) {
      state.scopes.add("works");
      state.scopes.add("series");
    }
    renderScopes();
  }

  function setStatus(message) {
    if (status) status.textContent = message ?? "";
  }

  function setPosition() {
    if (!position) return;
    position.textContent = state.results.length > 0
      ? `[${Math.max(1, state.index + 1)}/${state.results.length}${state.lastTotal > state.results.length ? ` of ${state.lastTotal}` : ""}]`
      : "";
  }

  // U4-22: the `#search-status` live region is the single source of the
  // empty/no-match hint — do not render a duplicate copy in the results body.
  function renderEmpty() {
    input.removeAttribute("aria-activedescendant");
    input.setAttribute("aria-expanded", "false");
    clear(resultsList);
    setPosition();
  }

  function renderResults() {
    clear(resultsList);
    state.results.forEach((hit, index) => {
      const kind = hit.kind ?? "work";
      const optionId = `search-option-${index}`;
      const option = h("button", {
        class: "search-result",
        type: "button",
        attrs: {
          id: optionId,
          role: "option",
          "aria-selected": index === state.index ? "true" : "false",
          tabindex: "-1",
          "data-index": String(index),
        },
      });
      const thumb = h("span", { class: "search-result__thumb", attrs: { "aria-hidden": "true" } });
      if (kind === "ao3") {
        thumb.append(svg("archive"));
      } else if (kind === "series" && !hit.coverUrl) {
        thumb.append(svg("library"));
      } else {
        const revision = hit.updatedAt ? String(hit.updatedAt).slice(-8) : undefined;
        const image = h("img", {
          src: hit.coverUrl || api.coverUrl(hit.id, "thumb", revision),
          alt: "",
          loading: "lazy",
          decoding: "async",
        });
        image.addEventListener("error", () => image.remove(), { once: true });
        thumb.append(image);
      }

      const head = h("span", { class: "search-result__head" },
        h("span", { class: "search-result__title", text: hit.title }),
      );
      if (kind === "series") head.append(badge("Series"));
      else if (kind === "ao3") head.append(h("span", { class: "badge ao3-badge", text: "AO3" }));

      let metaText;
      if (kind === "series") {
        const count = hit.workCount ? `${hit.workCount} work${hit.workCount === 1 ? "" : "s"}` : "Series";
        metaText = [hit.author, count].filter(Boolean).join(" · ");
      } else if (kind === "ao3") {
        const fandoms = Array.isArray(hit.fandoms) ? hit.fandoms.slice(0, 2).join(", ") : "";
        metaText = [hit.author, fandoms].filter(Boolean).join(" · ");
      } else {
        metaText = [hit.author, mediaTypeLabel(hit.mediaType), hit.format].filter(Boolean).join(" · ");
      }

      const text = h("span", { class: "search-result__text" },
        head,
        h("span", { class: "search-result__meta", text: metaText }),
      );
      option.append(thumb, text);
      // Selection is delegated to `resultsList` (`onResultsClick`); adding a
      // per-option listener too fired `choose()` twice per click (W1-W2).
      resultsList.append(option);
    });
    if (state.results.length === 0) renderEmpty();
    setPosition();
    // U4-22: announce the initially selected option to assistive tech.
    if (state.index >= 0 && state.results.length > 0) {
      input.setAttribute("aria-activedescendant", `search-option-${state.index}`);
      input.setAttribute("aria-expanded", "true");
    }
  }

  function updateSelection(nextIndex) {
    if (state.results.length === 0) return;
    const count = state.results.length;
    state.index = ((nextIndex % count) + count) % count;
    const options = resultsList.querySelectorAll('[role="option"]');
    options.forEach((element, index) => {
      element.setAttribute("aria-selected", index === state.index ? "true" : "false");
    });
    const active = options[state.index];
    if (active) {
      active.scrollIntoView({ block: "nearest" });
      input.setAttribute("aria-activedescendant", active.id);
    }
    setPosition();
  }

  function choose(index) {
    const hit = state.results[index];
    if (!hit) return;
    close();
    if (hit.kind === "series") {
      options.router.navigate(`/series/${encodeURIComponent(hit.seriesId || hit.id)}`);
    } else if (hit.kind === "ao3") {
      options.router.navigate(`/ao3/works/${encodeURIComponent(hit.ao3WorkId || hit.id)}`);
    } else {
      options.router.navigate(`/works/${encodeURIComponent(hit.id)}`);
    }
  }

  async function runSearch(query) {
    const trimmed = String(query ?? "").trim();
    state.query = trimmed;
    if (trimmed === "") {
      state.results = [];
      state.index = -1;
      renderEmpty();
      setStatus("Type to search the catalog.");
      state.loading = false;
      return;
    }
    if (state.controller) state.controller.abort();
    state.controller = typeof AbortController === "function" ? new AbortController() : null;
    const sequence = ++state.sequence;
    state.loading = true;
    setStatus(`Searching for “${trimmed}”…`);
    try {
      const scope = activeScopes().join(",");
      const result = await api.search.query(trimmed, { limit: 24, scope }, { signal: state.controller?.signal });
      if (sequence !== state.sequence) return; // a newer keystroke won
      state.results = result.results;
      state.lastTotal = result.total ?? result.results.length;
      state.engine = result.engine ?? null;
      state.index = result.results.length > 0 ? 0 : -1;
      renderResults();
      const took = result.tookMs !== null && result.tookMs !== undefined ? ` in ${Math.round(result.tookMs)} ms` : "";
      setStatus(
        result.results.length === 0
          ? `No matches for “${trimmed}”.`
          : `${result.results.length} result${result.results.length === 1 ? "" : "s"}${took}${state.engine ? ` · ${state.engine}` : ""}`,
      );
      if (options.debug) {
        options.debug.patch("search", {
          query: trimmed,
          results: result.results.length,
          total: state.lastTotal,
          engine: state.engine,
          tookMs: result.tookMs,
        });
      }
    } catch (error) {
      if (error?.name === "AbortError") return;
      if (sequence !== state.sequence) return;
      clear(resultsList);
      resultsList.append(
        h("p", { class: "form-error", attrs: { role: "alert" }, text: `Search failed: ${error?.message ?? error}` }),
      );
      setStatus("Search failed — check the server connection.");
      setPosition();
    } finally {
      if (sequence === state.sequence) state.loading = false;
    }
  }

  function open(initialQuery = "") {
    if (!dialog.isConnected) return;
    if (!dialog.open) openDialog(dialog);
    const query = String(initialQuery ?? "");
    if (input.value !== query) input.value = query;
    renderEmpty();
    setStatus("Type to search the catalog.");
    setPosition();
    state.index = -1;
    requestAnimationFrame(() => {
      input.focus({ preventScroll: true });
      input.select();
    });
    if (query.trim() !== "") runSearch(query);
  }

  function close() {
    input.removeAttribute("aria-activedescendant");
    input.setAttribute("aria-expanded", "false");
    if (state.controller) state.controller.abort();
    state.controller = null;
    state.sequence += 1;
    state.loading = false;
    clearTimeout(state.timer);
    if (dialog.open) closeDialog(dialog);
    if (options.debug) options.debug.patch("search", { query: "", results: 0, total: 0, engine: null, tookMs: null });
  }

  const onInput = () => {
    clearTimeout(state.timer);
    const value = input.value;
    state.timer = setTimeout(() => runSearch(value), DEBOUNCE_MS);
  };

  const onKeyDown = (event) => {
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        updateSelection(state.index + 1);
        break;
      case "ArrowUp":
        event.preventDefault();
        updateSelection(state.index - 1);
        break;
      case "Home":
        if (state.results.length === 0) break;
        event.preventDefault();
        updateSelection(0);
        break;
      case "End":
        if (state.results.length === 0) break;
        event.preventDefault();
        updateSelection(state.results.length - 1);
        break;
      case "Enter":
        event.preventDefault();
        if (state.index >= 0) choose(state.index);
        else if (state.results.length > 0) choose(0);
        else runSearch(input.value);
        break;
      case "Escape":
        event.preventDefault();
        close();
        break;
      default:
        break;
    }
  };

  const onResultsClick = (event) => {
    const option = event.target instanceof Element ? event.target.closest('[role="option"]') : null;
    if (!option) return;
    choose(Number(option.dataset.index));
  };

  const onDialogClose = () => {
    if (state.controller) state.controller.abort();
    state.controller = null;
    state.sequence += 1;
    clearTimeout(state.timer);
  };

  const onScopesClick = (event) => {
    const chip = event.target instanceof Element ? event.target.closest("[data-scope]") : null;
    if (!chip || !scopesBar?.contains(chip)) return;
    toggleScope(chip.dataset.scope);
  };

  input.addEventListener("input", onInput);
  input.addEventListener("keydown", onKeyDown);
  scopesBar?.addEventListener("click", onScopesClick);
  resultsList.addEventListener("click", onResultsClick);
  dialog.addEventListener("close", onDialogClose);
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  input.setAttribute("aria-controls", resultsList.id || "search-results");
  renderScopes();
  renderEmpty();

  const controller = { open, close, setFeatures, state, destroy() {
    input.removeEventListener("input", onInput);
    input.removeEventListener("keydown", onKeyDown);
    scopesBar?.removeEventListener("click", onScopesClick);
    resultsList.removeEventListener("click", onResultsClick);
    dialog.removeEventListener("close", onDialogClose);
  } };
  return controller;
}

// Re-exported for tests that mount the overlay standalone.
export { svg };
