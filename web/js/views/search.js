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
import { clear, h, mediaTypeLabel, svg } from "./ui.js";

const DEBOUNCE_MS = 120;

/**
 * @param {{router: object, shell: object, debug?: {patch: Function}}} options
 */
export function installSearch(options) {
  const doc = document;
  const dialog = doc.getElementById("search-dialog");
  const input = doc.getElementById("search-input");
  const resultsList = doc.getElementById("search-results");
  const status = doc.getElementById("search-status");
  const position = doc.getElementById("search-position");
  if (!dialog || !input || !resultsList) {
    return { open() {}, close() {}, destroy() {} };
  }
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
  };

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
    state.results.forEach((work, index) => {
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
      const revision = work.updatedAt ? String(work.updatedAt).slice(-8) : undefined;
      const image = h("img", {
        src: work.coverUrl || api.coverUrl(work.id, "thumb", revision),
        alt: "",
        loading: "lazy",
        decoding: "async",
      });
      image.addEventListener("error", () => image.remove(), { once: true });
      thumb.append(image);
      const text = h("span", { class: "search-result__text" });
      text.append(
        h("span", { class: "search-result__title", text: work.title }),
        h("span", {
          class: "search-result__meta",
          text: [work.author, mediaTypeLabel(work.mediaType), work.format].filter(Boolean).join(" · "),
        }),
      );
      option.append(thumb, text);
      option.addEventListener("click", () => { choose(index); });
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
    const work = state.results[index];
    if (!work) return;
    close();
    options.router.navigate(`/works/${encodeURIComponent(work.id)}`);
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
      const result = await api.search.query(trimmed, { limit: 24 }, { signal: state.controller?.signal });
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
      case "j":
        event.preventDefault();
        updateSelection(state.index + 1);
        break;
      case "ArrowUp":
      case "k":
        event.preventDefault();
        updateSelection(state.index - 1);
        break;
      case "Home":
        event.preventDefault();
        updateSelection(0);
        break;
      case "End":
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

  input.addEventListener("input", onInput);
  input.addEventListener("keydown", onKeyDown);
  resultsList.addEventListener("click", onResultsClick);
  dialog.addEventListener("close", onDialogClose);
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  input.setAttribute("aria-controls", resultsList.id || "search-results");
  renderEmpty();

  const controller = { open, close, state, destroy() {
    input.removeEventListener("input", onInput);
    input.removeEventListener("keydown", onKeyDown);
    resultsList.removeEventListener("click", onResultsClick);
    dialog.removeEventListener("close", onDialogClose);
  } };
  return controller;
}

// Re-exported for tests that mount the overlay standalone.
export { svg };
