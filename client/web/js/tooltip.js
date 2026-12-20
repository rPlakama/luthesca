/**
 * Luthesca — M3 plain tooltip component (U4-01, U6-15, M3-CO25, M3-A06).
 *
 * Plain tooltip per https://m3.material.io/components/tooltips: 24dp
 * container, 8dp inline padding, 4dp gap from the target, inverse-surface
 * colours, `role="tooltip"`, shown on pointer hover (after a 500ms delay) and
 * on keyboard focus, hidden 1.5s after the pointer leaves; never traps focus
 * and never replaces the accessible name.
 *
 * Markup contract — no per-element JS wiring is required (event delegation):
 *   <button class="icon-button" aria-label="Bookmark this page"></button>
 * `data-tooltip="Bookmark this page"` overrides the text; icon-only controls
 * otherwise fall back to their `aria-label`. Set `data-tooltip=""` to opt an
 * element out. The tooltip element is a single shared `role="tooltip"` node
 * appended to <body> and referenced through `aria-describedby` while shown.
 *
 * View-owner API (also re-exported from web/js/components.js):
 *   initTooltips(root = document)
 *     Idempotent delegation setup; components.init() already calls it, so
 *     views only need it for shadow/other roots.
 *   attachTooltip(element, text)
 *     Set/update the `data-tooltip` text on a dynamically created control.
 *   hideTooltip()
 *     Force-hide immediately (route changes, overlay opens, scroll).
 *
 * Touch devices do not get hover tooltips (M3 tooltips are a web hover/focus
 * affordance); keyboard focus still shows them.
 */

const TOOLTIP_ID = "luthesca-m3-tooltip";
const CANDIDATE_SELECTOR =
  '[data-tooltip], button[aria-label], a[aria-label], [role="button"][aria-label], .icon-button[aria-label], .split-button__trigger[aria-label]';
const SHOW_DELAY = 500;
const HIDE_DELAY = 1500;
const GAP = 4;
const EDGE_MARGIN = 8;

let tooltipEl = null;
let showTimer = 0;
let hideTimer = 0;
let exitTimer = 0;
let currentTarget = null;
const boundRoots = new WeakSet();
let globalsBound = false;

function reducedMotion() {
  return typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function tooltipText(element) {
  if (!element || typeof element.hasAttribute !== "function") return null;
  if (element.hasAttribute("data-tooltip")) {
    const explicit = (element.getAttribute("data-tooltip") ?? "").trim();
    return explicit || null;
  }
  const label = (element.getAttribute("aria-label") ?? "").trim();
  if (!label) return null;
  if (element.matches(".icon-button, .split-button__trigger")) return label;
  const text = (element.textContent ?? "").trim();
  return text ? null : label;
}

function ensureTooltip() {
  if (tooltipEl && tooltipEl.isConnected) return tooltipEl;
  tooltipEl = document.getElementById(TOOLTIP_ID) || document.createElement("div");
  tooltipEl.id = TOOLTIP_ID;
  tooltipEl.className = "tooltip";
  tooltipEl.setAttribute("role", "tooltip");
  tooltipEl.hidden = true;
  if (!tooltipEl.isConnected) document.body.append(tooltipEl);
  return tooltipEl;
}

function clearTimers() {
  clearTimeout(showTimer);
  clearTimeout(hideTimer);
  clearTimeout(exitTimer);
  showTimer = 0;
  hideTimer = 0;
  exitTimer = 0;
}

function describe(target) {
  const current = target.getAttribute("aria-describedby") ?? "";
  const ids = new Set(current.split(/\s+/).filter(Boolean));
  ids.add(TOOLTIP_ID);
  target.setAttribute("aria-describedby", [...ids].join(" "));
}

function undescribe(target) {
  if (!target || !target.hasAttribute("aria-describedby")) return;
  const ids = (target.getAttribute("aria-describedby") ?? "")
    .split(/\s+/)
    .filter((id) => id && id !== TOOLTIP_ID);
  if (ids.length > 0) target.setAttribute("aria-describedby", ids.join(" "));
  else target.removeAttribute("aria-describedby");
}

function position(target) {
  const tip = ensureTooltip();
  tip.hidden = false;
  tip.style.insetInlineStart = "0px";
  tip.style.insetBlockStart = "0px";
  const tipRect = tip.getBoundingClientRect();
  const targetRect = target.getBoundingClientRect();
  const viewportWidth = document.documentElement.clientWidth;
  const viewportHeight = document.documentElement.clientHeight;
  let top = targetRect.top - tipRect.height - GAP;
  if (top < EDGE_MARGIN) top = targetRect.bottom + GAP;
  top = Math.max(EDGE_MARGIN, Math.min(top, viewportHeight - tipRect.height - EDGE_MARGIN));
  let left = targetRect.left + (targetRect.width - tipRect.width) / 2;
  left = Math.max(EDGE_MARGIN, Math.min(left, viewportWidth - tipRect.width - EDGE_MARGIN));
  tip.style.insetInlineStart = `${Math.round(left)}px`;
  tip.style.insetBlockStart = `${Math.round(top)}px`;
}

function show(target) {
  const text = tooltipText(target);
  if (!text) return;
  clearTimers();
  const tip = ensureTooltip();
  tip.textContent = text;
  if (currentTarget && currentTarget !== target) undescribe(currentTarget);
  currentTarget = target;
  describe(target);
  position(target);
  // Next frame so the opacity transition can run from the hidden state.
  requestAnimationFrame(() => {
    if (currentTarget === target) tip.setAttribute("data-visible", "");
  });
}

export function hideTooltip() {
  clearTimers();
  if (currentTarget) undescribe(currentTarget);
  currentTarget = null;
  if (!tooltipEl) return;
  tooltipEl.removeAttribute("data-visible");
  exitTimer = setTimeout(() => {
    if (!currentTarget && tooltipEl) tooltipEl.hidden = true;
  }, reducedMotion() ? 0 : 140);
}

function scheduleHide(delay = HIDE_DELAY) {
  clearTimers();
  if (!currentTarget) return;
  hideTimer = setTimeout(hideTooltip, delay);
}

function candidateFrom(node) {
  if (!(node instanceof Element)) return null;
  const element = node.closest(CANDIDATE_SELECTOR);
  if (!element) return null;
  return tooltipText(element) ? element : null;
}

function onPointerOver(event) {
  if (event.pointerType === "touch") return;
  const target = candidateFrom(event.target);
  if (!target) return;
  const related = event.relatedTarget;
  if (related instanceof Node && target.contains(related)) return;
  if (target === currentTarget) return;
  clearTimers();
  showTimer = setTimeout(() => show(target), SHOW_DELAY);
}

function onPointerOut(event) {
  if (event.pointerType === "touch" || !currentTarget) return;
  const related = event.relatedTarget;
  if (related instanceof Node && currentTarget.contains(related)) return;
  if (candidateFrom(event.target) !== currentTarget) return;
  scheduleHide();
}

function onFocusIn(event) {
  const target = candidateFrom(event.target);
  if (!target) return;
  clearTimers();
  show(target);
}

function onFocusOut(event) {
  if (!currentTarget) return;
  if (candidateFrom(event.target) !== currentTarget) return;
  scheduleHide(0);
}

/** Wire tooltip delegation on `root` (idempotent). */
export function initTooltips(root = document) {
  if (!root || boundRoots.has(root)) return;
  boundRoots.add(root);
  root.addEventListener("pointerover", onPointerOver);
  root.addEventListener("pointerout", onPointerOut);
  root.addEventListener("focusin", onFocusIn);
  root.addEventListener("focusout", onFocusOut);
  if (globalsBound) return;
  globalsBound = true;
  window.addEventListener("scroll", hideTooltip, { passive: true, capture: true });
  window.addEventListener("resize", hideTooltip, { passive: true });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") hideTooltip();
  });
}

/**
 * Documented helper for dynamically rendered controls: set/update the tooltip
 * text without re-binding anything (delegation picks it up).
 */
export function attachTooltip(element, text) {
  if (!element || typeof element.setAttribute !== "function") return null;
  if (text === null || text === undefined || String(text).trim() === "") {
    element.setAttribute("data-tooltip", "");
  } else {
    element.setAttribute("data-tooltip", String(text));
  }
  return element;
}
