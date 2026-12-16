/**
 * Luthesca — tiny DOM + formatting helpers shared by T4.3 views.
 *
 * Deliberately dependency-free: `h()` builds elements with textContent (never
 * innerHTML) so untrusted catalog metadata cannot inject markup; the only
 * consumer allowed to inject HTML is the reader view, using its own explicit
 * `renderSanitizedChapter()` after the server's ammonia pass.
 *
 * No bundler, no framework, no inline scripts.
 */

import { initMenus, initSplitButtons } from "../components.js";

const SVG_NS = "http://www.w3.org/2000/svg";
const XLINK_NS = "http://www.w3.org/1999/xlink";
let splitMenuSeq = 0;

/** Create an element. Props: class, text, attrs, dataset, style (CSSOM), on. */
export function h(tag, props = {}, ...children) {
  const element = document.createElement(tag);
  applyProps(element, props);
  appendChildren(element, children);
  return element;
}

/** Create an SVG element (only used for sprite references). */
export function svg(iconName, className = "md-icon") {
  const element = document.createElementNS(SVG_NS, "svg");
  if (className) element.setAttribute("class", className);
  element.setAttribute("aria-hidden", "true");
  element.setAttribute("focusable", "false");
  const use = document.createElementNS(SVG_NS, "use");
  use.setAttributeNS(XLINK_NS, "href", `#i-${iconName}`);
  use.setAttribute("href", `#i-${iconName}`);
  element.append(use);
  return element;
}

function applyProps(element, props) {
  for (const [key, value] of Object.entries(props ?? {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class" || key === "className") {
      element.className = String(value);
    } else if (key === "text") {
      element.textContent = String(value);
    } else if (key === "html") {
      // Trusted, pre-sanitized payloads only (chapter bodies).
      element.innerHTML = String(value);
    } else if (key === "dataset") {
      for (const [name, dataValue] of Object.entries(value)) {
        if (dataValue !== undefined && dataValue !== null) element.dataset[name] = String(dataValue);
      }
    } else if (key === "style") {
      // CSP style-src 'self': mutate CSSOM, never a style attribute.
      for (const [name, styleValue] of Object.entries(value)) {
        if (styleValue === undefined || styleValue === null) continue;
        element.style.setProperty(name, String(styleValue));
      }
    } else if (key === "on") {
      for (const [eventName, handler] of Object.entries(value)) {
        if (typeof handler === "function") element.addEventListener(eventName, handler);
      }
    } else if (key === "attrs") {
      for (const [attrName, attrValue] of Object.entries(value)) {
        if (attrValue === undefined || attrValue === null || attrValue === false) continue;
        element.setAttribute(attrName, attrValue === true ? "" : String(attrValue));
      }
    } else if (value === true) {
      element.setAttribute(key, "");
    } else {
      element.setAttribute(key, String(value));
    }
  }
}

function appendChildren(element, children) {
  for (let index = 0; index < children.length; index += 1) {
    const child = children[index];
    if (child === undefined || child === null || child === false) continue;
    if (Array.isArray(child)) {
      appendChildren(element, child);
    } else if (child instanceof Node) {
      element.append(child);
    } else {
      element.append(document.createTextNode(String(child)));
    }
  }
}

export function clear(node) {
  if (!node) return node;
  while (node.firstChild) node.removeChild(node.firstChild);
  return node;
}

export function replaceChildren(node, ...children) {
  clear(node);
  appendChildren(node, children);
  return node;
}

export function iconButton(iconName, label, options = {}) {
  const button = h("button", {
    class: `icon-button${options.compact ? " icon-button--compact" : ""}`,
    type: "button",
    attrs: { "aria-label": label, ...(options.attrs ?? {}) },
    on: options.onClick ? { click: options.onClick } : {},
  });
  button.append(svg(iconName));
  return button;
}

export function button(label, options = {}) {
  const variant = options.variant ? ` button--${options.variant}` : "";
  const element = h("button", {
    class: `button${variant}${options.className ? ` ${options.className}` : ""}`,
    type: options.type ?? "button",
    attrs: { ...(options.attrs ?? {}) },
    on: options.onClick ? { click: options.onClick } : {},
    text: label,
  });
  if (options.icon) element.prepend(svg(options.icon));
  return element;
}

/**
 * Shared Material 3 Expressive Split Button + Popover `.rounded-menu` builder.
 *
 * Reuses the canonical `.split-button` and `.rounded-menu` styling and
 * `components.js` keyboard/anchor/popover wiring.
 */
export function splitButtonMenu({
  id,
  variant = "filled",
  size = "m",
  className = "",
  groupLabel = "Actions",
  triggerLabel = "More actions",
  menuLabel = groupLabel,
  mainLabel,
  mainIcon = null,
  mainDisabled = false,
  onMainClick,
  items = [],
} = {}) {
  splitMenuSeq += 1;
  const menuId = id || `split-menu-${splitMenuSeq}`;

  const split = h("div", {
    class: `split-button split-button--${variant}${className ? ` ${className}` : ""}`,
    attrs: {
      "data-size": size,
      role: "group",
      "aria-label": groupLabel,
    },
  });

  const mainBtn = h("button", {
    class: "split-button__main",
    type: "button",
    attrs: { disabled: mainDisabled ? "" : null },
    on: onMainClick ? { click: onMainClick } : {},
  });
  if (mainIcon) mainBtn.append(svg(mainIcon));
  mainBtn.append(h("span", { class: "split-button__label", text: String(mainLabel ?? "") }));

  const triggerBtn = h("button", {
    class: "split-button__trigger",
    type: "button",
    attrs: {
      "data-menu-trigger": "",
      "aria-haspopup": "menu",
      "aria-expanded": "false",
      "aria-controls": menuId,
      "aria-label": triggerLabel,
    },
  }, svg("chevron", "split-button__chevron"));

  split.append(mainBtn, triggerBtn);

  const menu = h("div", {
    class: "rounded-menu",
    id: menuId,
    popover: "",
    attrs: { role: "menu", "aria-label": menuLabel },
  });

  const handlers = new Map();
  for (const entry of items) {
    if (!entry) continue;
    if (entry.divider) {
      menu.append(h("hr", { class: "menu-divider", attrs: { role: "separator" } }));
      continue;
    }
    const itemBtn = h("button", {
      class: `menu-item${entry.destructive ? " menu-item--danger" : ""}${entry.active ? " is-active" : ""}`,
      type: "button",
      attrs: {
        role: "menuitem",
        "data-value": entry.value,
        tabindex: "-1",
        "aria-disabled": entry.disabled ? "true" : null,
      },
    });
    if (entry.icon) itemBtn.append(svg(entry.icon, "menu-item__icon"));
    itemBtn.append(h("span", { class: "menu-item__text", text: String(entry.label ?? "") }));
    if (entry.trailing) {
      itemBtn.append(h("span", { class: "menu-item__shortcut", text: String(entry.trailing) }));
    }
    if (typeof entry.onSelect === "function") handlers.set(entry.value, entry.onSelect);
    menu.append(itemBtn);
  }

  menu.addEventListener("menuitemselect", (event) => {
    const fn = handlers.get(event.detail?.value);
    if (fn) void fn(event);
  });

  const owner = h("div", { class: "menu-owner" }, split, menu);
  initSplitButtons(owner);
  initMenus(owner);
  return { owner, split, mainBtn, triggerBtn, menu };
}

/* ------------------------------------------------------------------------- */
/* Status / progress fragments                                               */
/* ------------------------------------------------------------------------- */
export function badge(text, variant = "") {
  return h("span", {
    class: `badge${variant ? ` badge--${variant}` : ""}`,
    text: String(text ?? ""),
  });
}

export function bookmarksLabel(count) {
  return count === 1 ? "1 bookmark" : `${count} bookmarks`;
}

export function progressLinear(value = 0, label = "Reading progress") {
  const clamped = Math.max(0, Math.min(100, Number(value) || 0));
  const wrapper = h("div", {
    class: "progress-linear",
    attrs: {
      role: "progressbar",
      "aria-label": label,
      "aria-valuemin": "0",
      "aria-valuemax": "100",
      "aria-valuenow": String(clamped),
    },
  });
  wrapper.append(
    h("span", { class: "progress-linear__track", attrs: { "aria-hidden": "true" } },
      h("span", { class: "progress-linear__active" }),
      h("span", { class: "progress-linear__inactive" }),
      h("span", { class: "progress-linear__stop" }),
    ),
  );
  wrapper.style.setProperty("--progress", String(clamped));
  return wrapper;
}

export function wavyProgress(value = 0, label = "Scan progress", indeterminate = false) {
  const wrapper = h("div", {
    class: `progress-wavy${indeterminate ? " progress-wavy--indeterminate" : ""}`,
    attrs: {
      role: "progressbar",
      "aria-label": label,
      "aria-valuemin": "0",
      "aria-valuemax": "100",
      ...(indeterminate ? {} : { "aria-valuenow": String(Math.round(value)) }),
    },
  });
  wrapper.append(
    h("span", { class: "progress-wavy__track", attrs: { "aria-hidden": "true" } }),
    h("span", { class: "progress-wavy__clip", attrs: { "aria-hidden": "true" } },
      (() => {
        const ns = `${SVG_NS}`;
        const svgEl = document.createElementNS(ns, "svg");
        svgEl.setAttribute("class", "progress-wavy__svg");
        svgEl.setAttribute("viewBox", "0 0 800 10");
        svgEl.setAttribute("preserveAspectRatio", "none");
        svgEl.setAttribute("focusable", "false");
        const path = document.createElementNS(ns, "path");
        path.setAttribute("class", "progress-wavy__path");
        path.setAttribute("d", WAVE_PATH);
        svgEl.append(path);
        return svgEl;
      })(),
    ),
    h("span", { class: "progress-wavy__stop", attrs: { "aria-hidden": "true" } }),
  );
  if (!indeterminate) wrapper.style.setProperty("--progress", String(Math.round(value)));
  return wrapper;
}

const WAVE_PATH =
  "M0 5 Q 25 1 50 5 T 100 5 T 150 5 T 200 5 T 250 5 T 300 5 T 350 5 T 400 5 T 450 5 T 500 5 T 550 5 T 600 5 T 650 5 T 700 5 T 750 5 T 800 5";

export function updateWavy(element, value, label) {
  if (!element) return;
  const clamped = Math.max(0, Math.min(100, Math.round(Number(value) || 0)));
  element.style.setProperty("--progress", String(clamped));
  element.setAttribute("aria-valuenow", String(clamped));
  if (label) element.setAttribute("aria-label", label);
}

function circularProgressSvg() {
  const svgEl = document.createElementNS(SVG_NS, "svg");
  svgEl.setAttribute("class", "progress-circular__svg");
  svgEl.setAttribute("viewBox", "0 0 48 48");
  svgEl.setAttribute("aria-hidden", "true");
  const track = document.createElementNS(SVG_NS, "circle");
  track.setAttribute("class", "progress-circular__track");
  track.setAttribute("cx", "24");
  track.setAttribute("cy", "24");
  track.setAttribute("r", "20");
  const indicator = document.createElementNS(SVG_NS, "circle");
  indicator.setAttribute("class", "progress-circular__indicator");
  indicator.setAttribute("cx", "24");
  indicator.setAttribute("cy", "24");
  indicator.setAttribute("r", "20");
  indicator.setAttribute("pathLength", "100");
  svgEl.append(track, indicator);
  return svgEl;
}

export function circularProgress(value = 0, label = "Progress") {
  const wrapper = h("span", {
    class: "progress-circular",
    attrs: {
      role: "progressbar",
      "aria-label": label,
      "aria-valuemin": "0",
      "aria-valuemax": "100",
      "aria-valuenow": String(Math.round(value)),
    },
  });
  wrapper.append(circularProgressSvg());
  wrapper.style.setProperty("--progress", String(Math.round(value)));
  return wrapper;
}

export function spinner(label = "Loading") {
  return h(
    "span",
    { class: "progress-circular", attrs: { role: "progressbar", "aria-label": label } },
    circularProgressSvg(),
  );
}

export function emptyState({ title = "Nothing here yet", text = "", icon = "info", action = null } = {}) {
  const wrapper = h("div", { class: "empty-state" });
  wrapper.append(svg(icon), h("h2", { class: "empty-state__title", text: title }));
  if (text) wrapper.append(h("p", { class: "empty-state__text", text }));
  if (action) wrapper.append(action);
  return wrapper;
}

export function errorState({ title = "Could not load this view", text = "", onRetry = null } = {}) {
  const wrapper = h("div", { class: "error-state", attrs: { role: "alert" } });
  wrapper.append(
    svg("warning"),
    h("h2", { class: "error-state__title", text: title }),
  );
  if (text) wrapper.append(h("p", { class: "muted", text }));
  if (onRetry) wrapper.append(button("Retry", { variant: "tonal", icon: "refresh", onClick: onRetry }));
  return wrapper;
}

export function loadingSkeletonGrid(count = 12, label = null) {
  // U4-28: expose a purpose-labelled progressbar for initial loads; the
  // decorative shimmer cards themselves stay hidden from assistive tech.
  const grid = h("div", {
    class: "skeleton-grid",
    attrs: label
      ? { role: "progressbar", "aria-label": label }
      : { "aria-hidden": "true" },
  });
  for (let index = 0; index < count; index += 1) {
    grid.append(h("div", { class: "skeleton skeleton-card", attrs: { "aria-hidden": "true" } }));
  }
  return grid;
}

export function notice(message, kind = "info") {
  const cls = kind === "error" ? "form-error" : kind === "success" ? "form-success" : "muted";
  return h("p", { class: cls, attrs: { role: kind === "error" ? "alert" : "status" }, text: message });
}

/* ------------------------------------------------------------------------- */
/* Formatting                                                                */
/* ------------------------------------------------------------------------- */
export function formatBytes(bytes) {
  const value = Number(bytes);
  if (!Number.isFinite(value) || value < 0) return "—";
  if (value < 1024) return `${value} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let scaled = value / 1024;
  let unit = 0;
  while (scaled >= 1024 && unit < units.length - 1) {
    scaled /= 1024;
    unit += 1;
  }
  return `${scaled.toFixed(scaled >= 10 ? 0 : 1)} ${units[unit]}`;
}

const COUNT_FORMATTER = new Intl.NumberFormat(undefined);

export function formatCount(value) {
  const number = Number(value);
  if (!Number.isFinite(number)) return "—";
  return COUNT_FORMATTER.format(number);
}

export function formatDuration(ms) {
  const value = Number(ms);
  if (!Number.isFinite(value) || value < 0) return "—";
  if (value < 1000) return `${Math.round(value)} ms`;
  const seconds = value / 1000;
  if (seconds < 60) return `${seconds.toFixed(1)} s`;
  const minutes = Math.floor(seconds / 60);
  return `${minutes} m ${Math.round(seconds % 60)} s`;
}

export function formatTime(value, { relative = true } = {}) {
  if (value === undefined || value === null) return "—";
  const number = Number(value);
  if (!Number.isFinite(number) || number <= 0) return "—";
  // Accept unix seconds, unix milliseconds and ISO strings.
  let date;
  if (number > 1e15) date = new Date(number / 1000);
  else if (number > 1e12) date = new Date(number);
  else if (number > 1e9) date = new Date(number * 1000);
  else date = new Date(number);
  if (Number.isNaN(date.getTime())) return "—";
  if (!relative) return date.toLocaleString();
  const delta = (Date.now() - date.getTime()) / 1000;
  if (delta < 60) return "just now";
  if (delta < 3600) return `${Math.floor(delta / 60)} min ago`;
  if (delta < 86400) return `${Math.floor(delta / 3600)} h ago`;
  if (delta < 86400 * 30) return `${Math.floor(delta / 86400)} d ago`;
  return date.toLocaleDateString();
}

export function mediaTypeLabel(mediaType) {
  switch (String(mediaType)) {
    case "manga": return "Manga";
    case "novel": return "Novel";
    case "book": return "Book";
    default: return cap(String(mediaType || "Work"));
  }
}

export function formatLabel(format) {
  const value = String(format || "").replace(/^\./, "");
  const labels = {
    cbz: "CBZ", cbr: "CBR", cb7: "CB7", cbt: "CBT", img_dir: "Image folder",
    pdf: "PDF", xps: "XPS", djvu: "DjVu", epub: "EPUB", epub_fxl: "EPUB (fixed)",
    fb2: "FB2", mobi: "MOBI", azw3: "AZW3", html: "HTML", txt: "Text",
    md: "Markdown", docx: "DOCX", odt: "ODT", rtf: "RTF",
  };
  return labels[value] ?? (value ? value.toUpperCase() : "Unknown");
}

function clampPercent(value) {
  return Math.max(0, Math.min(100, Number(value) || 0));
}

/**
 * Whole-work reading progress as a 0..100 percentage.
 *
 * `totalPct` (the server-computed, chapter-length-weighted `total_pct`, 0..1)
 * is authoritative for both reflowable text and fixed-page works. Servers from
 * before the P2 contract omit it, so fall back to the legacy chapter-relative
 * `pct` (also 0..1) — last resort only, because that value under-reports the
 * whole book for text works.
 */
export function pct(progress) {
  if (!progress) return 0;
  // Accept normalized (`totalPct`) and raw snake_case progress objects.
  const rawTotal = progress.totalPct ?? progress.total_pct;
  if (rawTotal !== null && rawTotal !== undefined) {
    const total = Number(rawTotal);
    if (Number.isFinite(total)) return clampPercent(total * 100);
  }
  return chapterPct(progress);
}

/** Chapter-relative progress from the legacy `pct` field, as 0..100. */
export function chapterPct(progress) {
  if (!progress) return 0;
  const value = Number(progress.pct);
  if (!Number.isFinite(value) || value <= 0) return 0;
  return clampPercent(value * 100);
}

export function cap(value) {
  const text = String(value ?? "");
  return text === "" ? "" : text[0].toUpperCase() + text.slice(1);
}

export function initials(name) {
  const text = String(name ?? "").trim();
  if (text === "") return "?";
  const parts = text.split(/\s+/).slice(0, 2);
  return parts.map((part) => part[0]).join("").toUpperCase();
}

/** True when `ancestor` is an Element (small DOM helper for delegated events). */
export function closest(target, selector) {
  return target instanceof Element ? target.closest(selector) : null;
}
