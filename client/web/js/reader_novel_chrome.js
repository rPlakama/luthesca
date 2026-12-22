/**
 * Luthesca — reader chrome builders (T5.3).
 *
 * Pure DOM construction for the novel reader HUD, in-chapter search bar,
 * reading-settings sheet, chapter navigation and table of contents. Kept apart
 * from `reader_novel.js` so the behavior module stays inside the `< 800` LOC
 * modularity budget and the markup can be reused/tested independently.
 *
 * Uses only the T4.2 design tokens/classes (`--md-sys-*`, `--reading-*`, shape
 * and motion variables); no inline styles, no inline handlers.
 */

import { chapterMatterKind } from "./reader_novel_config.js";
import { openJumpToPageDialog } from "./reader_jump.js";

const SVG_NS = "http://www.w3.org/2000/svg";
const MATTER_LABELS = Object.freeze({ front: "Front matter", blank: "Blank", back: "Back matter" });
const ICON_PATHS = {
  scroll: ["M4 6h16", "M4 12h16", "M4 18h10"],
  pages: ["M6 4h9l4 4v12H6z", "M15 4v4h4"],
  search: ["M10.5 4a6.5 6.5 0 1 0 4.1 11.6L20 21l1-1-5.4-5.4A6.5 6.5 0 0 0 10.5 4z"],
  settings: ["M12 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7z", "M4 12h2.2M17.8 12H20M12 4v2.2M12 17.8V20"],
  previous: ["M15 5l-7 7 7 7"],
  next: ["M9 5l7 7-7 7"],
  back: ["M19 12H5", "M12 19l-7-7 7-7"],
  close: ["M6 6l12 12M18 6L6 18"],
  toc: ["M4 6h16", "M4 12h10", "M4 18h16"],
};

/** Creates an element. `props.html` is only used for server-sanitized chapter HTML. */
export function element(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  if (props.class) node.className = props.class;
  if (props.text !== undefined) node.textContent = String(props.text);
  if (props.html !== undefined) node.innerHTML = props.html;
  if (props.id) node.id = props.id;
  if (props.type) node.type = props.type;
  if (props.attrs) for (const [name, value] of Object.entries(props.attrs)) if (value !== null && value !== undefined) node.setAttribute(name, String(value));
  if (props.dataset) for (const [name, value] of Object.entries(props.dataset)) node.dataset[name] = String(value);
  if (props.on) for (const [name, handler] of Object.entries(props.on)) node.addEventListener(name, handler);
  for (const child of children.flat()) if (child !== null && child !== undefined) node.append(child);
  return node;
}

export function icon(name) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  for (const data of ICON_PATHS[name] ?? []) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", data);
    path.setAttribute("fill", "none");
    path.setAttribute("stroke", "currentColor");
    path.setAttribute("stroke-width", "1.9");
    path.setAttribute("stroke-linecap", "round");
    path.setAttribute("stroke-linejoin", "round");
    svg.append(path);
  }
  return svg;
}

export function clearNode(node) {
  while (node && node.firstChild) node.removeChild(node.firstChild);
}

function iconButton(label, iconName, onClick, attrs = {}) {
  return element("button", { class: "novel-hud__button", type: "button", attrs: { "aria-label": label, "data-tooltip": label, ...attrs }, on: { click: onClick } }, icon(iconName));
}

/**
 * Floating pill toolbar: layout-mode toggle, page controls, search, settings,
 * TOC. §B.1.3 names a single "Layout Mode button" for the HUD, which also keeps
 * the compact 48 dp-target bar inside 390 px.
 */
export function createHud(handlers) {
  const hud = element("div", { class: "novel-hud", attrs: { role: "toolbar", "aria-label": "Reader controls" } });
  const refs = {
    modeButton: iconButton("Switch to column paginated mode", "scroll", handlers.onModeToggle, { "aria-pressed": "false", "data-novel-action": "mode" }),
    prevPageButton: iconButton("Previous page", "previous", handlers.onPrevPage),
    nextPageButton: iconButton("Next page", "next", handlers.onNextPage),
    pageLabel: element("button", {
      class: "novel-hud__label novel-hud__page-btn", id: "novel-page-label", type: "button",
      attrs: { role: "status", "aria-live": "polite", "aria-atomic": "true", "aria-label": "Jump to page", "data-tooltip": "Jump to page" },
      text: "1 / 1",
      on: { click: () => handlers.onJumpPage?.(openJumpToPageDialog) },
    }),
    percentLabel: element("output", { class: "novel-hud__label", id: "novel-percent", attrs: { role: "progressbar", "aria-label": "Reading progress", "aria-valuemin": "0", "aria-valuemax": "100", "aria-valuenow": "0" }, text: "0%" }),
    searchButton: iconButton("Search this chapter (/)", "search", handlers.onSearch, { "data-novel-action": "search" }),
    settingsButton: iconButton("Reading settings", "settings", handlers.onSettings, { "data-novel-action": "settings" }),
    tocButton: iconButton("Table of contents", "toc", handlers.onToc, { "data-novel-action": "toc" }),
  };
  hud.append(refs.modeButton, refs.prevPageButton, refs.pageLabel, refs.nextPageButton,
    refs.percentLabel, refs.searchButton, refs.settingsButton, refs.tocButton);
  return { hud, ...refs };
}

/** Slim immersive top bar: Back button + title/chapter metadata + TOC button. */
export function createTopBar({ onBack, onToc } = {}) {
  const backButton = element("button", {
    class: "novel-topbar__back", type: "button",
    attrs: { "aria-label": "Back to library", "data-tooltip": "Back" },
    on: { click: () => onBack?.() },
  }, icon("back"));
  const kicker = element("p", { class: "novel-reader__kicker" });
  const title = element("h1", { class: "novel-reader__title" });
  const chapterTitle = element("p", { class: "novel-reader__chapter" });
  const meta = element("div", { class: "novel-topbar__meta" }, kicker, title, chapterTitle);
  const tocButton = element("button", {
    class: "button button--tonal novel-topbar__toc", type: "button",
    attrs: { "aria-label": "Table of contents", "data-tooltip": "Table of contents" },
    on: { click: () => onToc?.() },
  }, icon("toc"), element("span", { class: "novel-topbar__toc-label", text: "Contents" }));
  const header = element("header", { class: "novel-reader__chrome" }, backButton, meta, tocButton);
  return { header, backButton, tocButton, kicker, title, chapterTitle };
}

/** Previous/next chapter bar rendered below the prose. */
export function createChapterNav(handlers) {
  const prevButton = element("button", { class: "novel-nav__button", type: "button", on: { click: handlers.onPrevious } }, icon("previous"), element("span", { text: "Previous chapter" }));
  const nextButton = element("button", { class: "novel-nav__button", type: "button", on: { click: handlers.onNext } }, element("span", { text: "Next chapter" }), icon("next"));
  return { nav: element("nav", { class: "novel-chapter-nav", attrs: { "aria-label": "Chapter navigation" } }, prevButton, nextButton), prevButton, nextButton };
}

/** In-chapter `/` search bar with `[i/N]` position feedback. */
export function createSearchBar(handlers) {
  const input = element("input", {
    class: "novel-search__input", type: "search",
    attrs: {
      placeholder: "Search this chapter…", "aria-label": "Search this chapter",
      "aria-describedby": "novel-search-count", autocomplete: "off", spellcheck: "false",
    },
  });
  const count = element("span", {
    class: "novel-search__count", id: "novel-search-count",
    attrs: { role: "status", "aria-live": "polite", "aria-atomic": "true" }, text: "0/0",
  });
  const prevButton = element("button", { class: "novel-search__button", type: "button", attrs: { "aria-label": "Previous match" }, on: { click: () => handlers.onPrevious() } }, icon("previous"));
  const nextButton = element("button", { class: "novel-search__button", type: "button", attrs: { "aria-label": "Next match" }, on: { click: () => handlers.onNext() } }, icon("next"));
  const closeButton = element("button", { class: "novel-search__button", type: "button", attrs: { "aria-label": "Close search" }, on: { click: handlers.onClose } }, icon("close"));
  input.addEventListener("input", () => handlers.onQuery(input.value));
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); handlers.onNext(event.shiftKey ? -1 : 1); }
    else if (event.key === "Escape") { event.preventDefault(); handlers.onClose(); }
    else if (event.key === "ArrowDown") { event.preventDefault(); handlers.onNext(1); }
    else if (event.key === "ArrowUp") { event.preventDefault(); handlers.onNext(-1); }
  });
  const form = element("form", {
    class: "novel-search", attrs: { role: "search", "aria-label": "Search this chapter", hidden: "" },
    on: { submit: (event) => { event.preventDefault(); handlers.onNext(1); } },
  }, icon("search"), input, count, prevButton, nextButton, closeButton);
  return { form, input, count, prevButton, nextButton, closeButton };
}

function sliderRow(id, label, limits, value, step, unit) {
  const output = element("output", { class: "novel-settings__value", text: `${value}${unit}` });
  const input = element("input", { class: "novel-settings__slider", id, type: "range", attrs: { min: limits[0], max: limits[1], step, "aria-label": label } });
  const row = element("label", { class: "novel-settings__row", attrs: { for: id } }, element("span", { text: label }), output, input);
  row.input = input;
  row.output = output;
  return row;
}

/** Reading Presets + font family/size/line-height/measure sheet. */
export function createSettingsDialog({ presets, families, typography, limits }, handlers) {
  const presetButtons = new Map();
  const presetGrid = element("div", { class: "novel-settings__presets", attrs: { role: "group", "aria-label": "Reading preset" } });
  for (const preset of presets) {
    const button = element("button", {
      class: "novel-preset", type: "button", dataset: { preset: preset.value },
      attrs: { "aria-pressed": String(typography.preset === preset.value) },
      on: { click: () => handlers.onPreset(preset.value) },
    }, element("span", { class: "novel-preset__swatch", dataset: { preset: preset.value } }), element("span", { class: "novel-preset__label", text: preset.label }));
    presetButtons.set(preset.value, button);
    presetGrid.append(button);
  }
  const familySelect = element("select", {
    class: "novel-settings__select", id: "novel-font-family", attrs: { "aria-label": "Font family" },
    on: { change: () => handlers.onTypography({ font_family: familySelect.value }) },
  }, ...families.map((family) => element("option", { text: family.label, attrs: { value: family.value } })));
  familySelect.value = typography.font_family;
  const fontSizeRow = sliderRow("novel-font-size", "Font size", limits.font_size, typography.font_size, 1, "px");
  const lineHeightRow = sliderRow("novel-line-height", "Line height", limits.line_height, typography.line_height, 0.05, "");
  const measureRow = sliderRow("novel-measure", "Line length", limits.measure, typography.measure, 1, "ch");
  fontSizeRow.input.addEventListener("input", () => handlers.onLiveTypography({ font_size: Number(fontSizeRow.input.value) }));
  fontSizeRow.input.addEventListener("change", () => handlers.onTypography({ font_size: Number(fontSizeRow.input.value) }));
  lineHeightRow.input.addEventListener("input", () => handlers.onLiveTypography({ line_height: Number(lineHeightRow.input.value) }));
  lineHeightRow.input.addEventListener("change", () => handlers.onTypography({ line_height: Number(lineHeightRow.input.value) }));
  measureRow.input.addEventListener("input", () => handlers.onLiveTypography({ measure: Number(measureRow.input.value) }));
  measureRow.input.addEventListener("change", () => handlers.onTypography({ measure: Number(measureRow.input.value) }));
  const spreadInput = element("input", {
    class: "novel-settings__checkbox", id: "novel-spread-toggle", type: "checkbox",
    attrs: { "aria-label": "Two-column spread on wide screens" },
    on: { change: () => handlers.onTypography({ spread: spreadInput.checked ? 2 : 1 }) },
  });
  spreadInput.checked = typography.spread === 2;
  const spreadRow = element("label", { class: "novel-settings__toggle", attrs: { for: "novel-spread-toggle" } },
    element("span", { text: "Two-column spread (wide screens)" }), spreadInput);
  const closeButton = element("button", { class: "novel-settings__close", type: "button", attrs: { "aria-label": "Close settings", "data-tooltip": "Close settings" }, on: { click: handlers.onClose } }, icon("close"));
  const dialog = element("dialog", { class: "novel-settings", id: "novel-settings", attrs: { "aria-labelledby": "novel-settings-title" } },
    element("div", { class: "novel-settings__header" }, element("h2", { id: "novel-settings-title", text: "Reading settings" }), closeButton),
    presetGrid,
    element("div", { class: "novel-settings__controls" },
      element("label", { class: "novel-settings__row", attrs: { for: "novel-font-family" } }, element("span", { text: "Font family" }), familySelect),
      fontSizeRow, lineHeightRow, measureRow, spreadRow));
  return { dialog, presetButtons, familySelect, fontSizeRow, lineHeightRow, measureRow, spreadInput, closeButton };
}

/** Chapter picker sheet. */
export function createTocDialog(onSelect) {
  const list = element("ol", { class: "novel-toc__list" });
  const closeButton = element("button", { class: "novel-settings__close", type: "button", attrs: { "aria-label": "Close table of contents", "data-tooltip": "Close table of contents" }, on: { click: () => dialog.close() } }, icon("close"));
  const dialog = element("dialog", { class: "novel-toc", id: "novel-toc", attrs: { "aria-labelledby": "novel-toc-title" } },
    element("div", { class: "novel-settings__header" }, element("h2", { id: "novel-toc-title", text: "Table of contents" }), closeButton),
    list);
  return {
    dialog, list, closeButton,
    render(chapters, currentIdx) {
      clearNode(list);
      for (const [position, chapter] of chapters.entries()) {
        const idx = Number(chapter.idx ?? chapter.chapter_idx ?? chapter.chapterIdx) || position + 1;
        // Blank/image-only front/back-matter rows stay visible but are not a
        // navigation target; the text badge is the non-colour cue (M3 + a11y).
        const matter = chapterMatterKind(chapters, idx);
        const label = matter ? MATTER_LABELS[matter] : null;
        const current = idx === currentIdx ? "true" : "false";
        const content = [
          element("span", { class: "novel-toc__idx", text: String(idx) }),
          element("span", { class: "novel-toc__title", text: String(chapter.title ?? `Chapter ${idx}`) }),
        ];
        if (label) content.push(element("span", { class: "novel-toc__badge", attrs: { "aria-hidden": "true" }, text: label }));
        if (!matter) {
          const button = element("button", {
            class: "novel-toc__entry", type: "button", attrs: { "aria-current": current },
            on: { click: () => { dialog.close(); onSelect(idx); } },
          }, ...content);
          list.append(element("li", {}, button));
          continue;
        }
        const title = String(chapter.title ?? `Chapter ${idx}`);
        list.append(element("li", {}, element("span", {
          class: "novel-toc__entry novel-toc__entry--blank", dataset: { blank: "true" },
          attrs: { "aria-current": current, "aria-label": `${title}: ${String(label).toLowerCase()}, no readable text` },
        }, ...content)));
      }
      if (chapters.length === 0) list.append(element("li", { class: "novel-toc__empty", text: "No chapter list available." }));
      requestAnimationFrame(() => list.querySelector('[aria-current="true"]')?.scrollIntoView({ block: "center" }));
    },
  };
}

/** Applies Reading Presets + typography custom properties to the reading surface. */
export function applyReadingSurface(shell, typography) {
  const family = typography.font_family;
  const familyVar = family === "sans" ? "sans" : family === "mono" ? "mono" : family === "dyslexic" ? "dyslexic" : "serif";
  shell.dataset.readingPreset = typography.preset;
  shell.dataset.spread = String(typography.spread === 2 ? 2 : 1);
  shell.style.setProperty("--reading-font-size", `${typography.font_size}px`);
  shell.style.setProperty("--reading-line-height", String(typography.line_height));
  shell.style.setProperty("--reading-measure", `${typography.measure}ch`);
  shell.style.setProperty("--reading-font-family", `var(--md-sys-typescale-font-family-${familyVar})`);
}

/** Mirrors the current typography into the settings sheet controls. */
export function syncSettingsControls(settings, typography) {
  for (const [value, button] of settings.presetButtons) button.setAttribute("aria-pressed", String(value === typography.preset));
  settings.familySelect.value = typography.font_family;
  for (const [row, key, unit] of [[settings.fontSizeRow, "font_size", "px"], [settings.lineHeightRow, "line_height", ""], [settings.measureRow, "measure", "ch"]]) {
    row.input.value = typography[key];
    row.output.textContent = `${key === "line_height" ? Number(typography[key]).toFixed(2) : typography[key]}${unit}`;
  }
  if (settings.spreadInput) settings.spreadInput.checked = typography.spread === 2;
}

/** Reflects reader state into the floating HUD (mode/page/percent). */
export function syncHud(refs, { mode, pageIdx, pageCount, pct, hasPrevChapter = false, hasNextChapter = false }) {
  const paginated = mode === "paginated";
  const iconName = paginated ? "pages" : "scroll";
  if (refs.modeButton.dataset.icon !== iconName) {
    refs.modeButton.replaceChildren(icon(iconName));
    refs.modeButton.dataset.icon = iconName;
  }
  refs.modeButton.setAttribute("aria-pressed", String(paginated));
  refs.modeButton.setAttribute("aria-label", paginated
    ? "Switch to continuous scroll mode" : "Switch to column paginated mode");
  refs.pageLabel.hidden = !paginated;
  refs.percentLabel.hidden = paginated;
  refs.prevPageButton.hidden = false;
  refs.nextPageButton.hidden = false;
  refs.prevPageButton.setAttribute("aria-label", paginated ? "Previous page" : "Previous chapter");
  refs.prevPageButton.setAttribute("data-tooltip", paginated ? "Previous page" : "Previous chapter");
  refs.nextPageButton.setAttribute("aria-label", paginated ? "Next page" : "Next chapter");
  refs.nextPageButton.setAttribute("data-tooltip", paginated ? "Next page" : "Next chapter");
  refs.pageLabel.textContent = `${pageIdx + 1} / ${pageCount}`;
  refs.prevPageButton.disabled = paginated ? (pageIdx <= 0 && !hasPrevChapter) : !hasPrevChapter;
  refs.nextPageButton.disabled = paginated ? (pageIdx >= pageCount - 1 && !hasNextChapter) : !hasNextChapter;
  const percent = Math.round(clampPercent(pct) * 100);
  refs.percentLabel.textContent = `${percent}%`;
  refs.percentLabel.setAttribute("aria-valuenow", String(percent));
  refs.percentLabel.setAttribute("aria-valuetext", `${percent} percent read`);
}
function clampPercent(value) {
  const number = Number(value);
  return Number.isFinite(number) ? Math.min(1, Math.max(0, number)) : 0;
}

/** Reflects chapter context into the reader header + chapter navigation. */
export function syncHeader(refs, { title, chapterIdx, chapterCount, chapterTitle, previousChapterIdx, nextChapterIdx }) {
  refs.kicker.textContent = `Chapter ${chapterIdx} of ${chapterCount}`;
  refs.title.textContent = String(title);
  refs.chapterTitle.textContent = String(chapterTitle);
  // Blank front/back-matter rows are skipped: enable each button only while a
  // readable target exists in that direction (`null` from chapterNavigation).
  const hasPrevious = previousChapterIdx === undefined ? chapterIdx > 1 : previousChapterIdx !== null;
  const hasNext = nextChapterIdx === undefined ? chapterIdx < chapterCount : nextChapterIdx !== null;
  if (refs.prevChapterButton) refs.prevChapterButton.disabled = !hasPrevious;
  if (refs.nextChapterButton) refs.nextChapterButton.disabled = !hasNext;
}

/**
 * Capture-phase shortcut claim (§B.1.4): on the reader route `/` and
 * Ctrl/Cmd+K open the in-chapter search, not the shell's global search
 * overlay. Returns true when the event was claimed.
 */
export function claimReaderShortcut(event, { ready, dialogOpen }) {
  if (event.key !== "/" && !((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k")) return false;
  const target = event.target;
  const typing = Boolean(target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable));
  if (typing || dialogOpen || !ready) return false;
  event.preventDefault(); event.stopPropagation();
  return true;
}

/** Reader-scoped desktop keyboard map (§B.1.4 "Desktop Keyboard Map"). */
export function resolveReaderKey(event) {
  if (event.key === "[") return { type: "chapter", delta: -1 };
  if (event.key === "]") return { type: "chapter", delta: 1 };
  if (event.key === " ") return { type: "page", delta: event.shiftKey ? -1 : 1 };
  if (event.key === "f" || event.key === "F") return { type: "focus" };
  if (event.key === "m" || event.key === "M") return { type: "mode" };
  if (event.key === "ArrowDown" || event.key === "j") return { type: "scroll", delta: 1 };
  if (event.key === "ArrowUp" || event.key === "k") return { type: "scroll", delta: -1 };
  if (event.key === "ArrowRight" || event.key === "l") return { type: "page", delta: 1 };
  if (event.key === "ArrowLeft" || event.key === "h") return { type: "page", delta: -1 };
  if (event.key === "PageDown") return { type: "screen", delta: 1 };
  if (event.key === "PageUp") return { type: "screen", delta: -1 };
  if (event.key === "Home") return { type: "boundary", to: "start" };
  if (event.key === "End") return { type: "boundary", to: "end" };
  return null;
}

/** Applies the `/` search ranges through the CSS Custom Highlight registry. */
export function applySearchHighlights(registry, ranges, currentRange) {
  registry.set("novel-search", new Highlight(...ranges));
  if (currentRange) registry.set("novel-search-current", new Highlight(currentRange));
  else registry.delete("novel-search-current");
}

export function clearSearchHighlights(registry) {
  if (!registry) return;
  registry.delete("novel-search");
  registry.delete("novel-search-current");
}

/** Diagnostics/integration handle returned by `mountNovelReader()`. */
export function createReaderHandle(reader) {
    return {
      element: reader.shell,
      cache: () => reader.cache,
      destroy: () => reader.destroy(),
      get state() {
        return {
          backend: reader.backend, mode: reader.mode, measured: reader.measured,
          canvasRendered: Boolean(reader.canvasActive),
          chapterIdx: reader.chapterIdx, chapterCount: reader.chapterCount(),
          blockCount: reader.chapter?.blocks.length ?? 0,
          pageIdx: reader.pageIdx, pageCount: reader.pageCount,
          anchor: reader.currentAnchor(), preset: reader.typography.preset,
          typography: { ...reader.typography }, source: reader.source, offline: reader.offline,
          searching: reader.search.open, matchCount: reader.search.hits.length, matchIndex: reader.search.index,
          workTitle: reader.work?.title ?? null, neighbors: reader.neighbors ?? null,
        };
      },
      setMode: (mode) => reader.setMode(mode),
      getMode: () => reader.mode,
      setChapter: (index) => reader.setChapter(index),
      stepAdjacent: (delta, options) => reader.stepAdjacent(delta, options),
      hasAdjacent: (delta) => reader.hasAdjacent(delta),
      goToPage: (page) => reader.goToPage(page),
      nextPage: () => reader.goToPage(reader.pageIdx + 1),
      previousPage: () => reader.goToPage(reader.pageIdx - 1),
      setReadingPreset: (preset) => reader.setReadingPreset(preset),
      setTypography: (patch) => reader.setTypography(patch),
      search: (query) => reader.runSearch(query),
      nextMatch: () => reader.jumpMatch(1),
      previousMatch: () => reader.jumpMatch(-1),
      openSearch: () => reader.openSearch(),
      closeSearch: () => reader.closeSearch(),
      openSettings: () => reader.openSettings(),
      openToc: () => reader.openToc(),
      getAnchor: () => reader.currentAnchor(),
      blockMeta: () => (reader.chapter?.blocks ?? []).map((block) => ({
        block_idx: block.block_idx, html_start: block.html_start, html_end: block.html_end,
        text_bytes: block.text_bytes, chars: block.chars, pct: block.pct, tag: block.tag,
      })),
      scrollToAnchor: (anchor) => reader.restoreAnchor(anchor),
      saveProgress: () => reader.saveProgress(),
      refresh: () => reader.refreshLayout(),
      measure: () => reader.measure(),
    };
}
