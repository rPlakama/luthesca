/**
 * Luthesca — reusable horizontal scrolling shelf component.
 *
 * Renders one M3 section header (icon, heading/subtitle, desktop Prev/Next
 * controls) above a single-row horizontally scrollable card track with CSS
 * scroll-snap, edge-fade state attributes, RTL support, reduced-motion
 * respect, and ArrowLeft/ArrowRight (plus h/l/Home/End) keyboard traversal.
 *
 * No bundler, no framework, no inline handlers.
 */

import { h, svg } from "./ui.js";
import { prefersReducedMotion } from "./wasm-client.js";

const EDGE_EPSILON = 2;
const PAGE_OVERLAP_RATIO = 0.85;
const FALLBACK_STRIDE_PX = 168;

function safeDomId(value) {
  return String(value ?? "shelf").replace(/[^a-zA-Z0-9_-]/g, "-").slice(0, 48) || "shelf";
}

function isRtlElement(element) {
  if (!element || typeof getComputedStyle !== "function") return false;
  return getComputedStyle(element).direction === "rtl";
}

/**
 * Create one horizontal shelf section.
 *
 * @param {{id: string, title: string, subtitle?: string, icon?: string}} options
 */
export function createShelf({ id, title, subtitle = "", icon = "library" }) {
  const domId = safeDomId(id);
  const headingId = `home-shelf-heading-${domId}`;
  const trackId = `home-shelf-track-${domId}`;

  const element = h("section", {
    class: "section home-shelf",
    attrs: {
      "aria-labelledby": headingId,
      "data-shelf-id": domId,
      "data-scrollable": "false",
      "data-at-start": "true",
      "data-at-end": "true",
    },
  });

  const header = h("div", { class: "section__header home-shelf__header" });
  const headingWrap = h("div", { class: "cluster home-shelf__heading" });
  headingWrap.append(svg(icon));
  const textWrap = h("div", {});
  textWrap.append(h("h2", { class: "section__title", id: headingId, text: title }));
  if (subtitle) textWrap.append(h("p", { class: "section__subtitle", text: subtitle }));
  headingWrap.append(textWrap);

  const controls = h("div", {
    class: "home-shelf__controls",
    attrs: { role: "group", "aria-label": `${title} scroll controls` },
  });
  const prevButton = h("button", {
    class: "icon-button home-shelf__nav",
    type: "button",
    attrs: {
      "data-shelf-nav": "prev",
      "aria-label": `Scroll ${title} left`,
      "aria-controls": trackId,
      "data-tooltip": "Scroll left",
      "aria-disabled": "true",
    },
  }, svg("chevron-left"));
  prevButton.disabled = true;

  const nextButton = h("button", {
    class: "icon-button home-shelf__nav",
    type: "button",
    attrs: {
      "data-shelf-nav": "next",
      "aria-label": `Scroll ${title} right`,
      "aria-controls": trackId,
      "data-tooltip": "Scroll right",
      "aria-disabled": "true",
    },
  }, svg("chevron-right"));
  nextButton.disabled = true;

  controls.append(prevButton, nextButton);
  header.append(headingWrap, controls);

  const body = h("div", { class: "home-shelf__body" });
  const viewport = h("div", { class: "home-shelf__viewport" });
  const track = h("ul", {
    class: "home-shelf__track",
    id: trackId,
    attrs: { role: "list" },
  });
  viewport.append(track);
  element.append(header, body);

  let destroyed = false;
  let syncFrame = 0;
  let itemCount = 0;
  let state = { scrollable: false, atStart: true, atEnd: true };

  function applyState(next) {
    state = next;
    element.dataset.scrollable = String(next.scrollable);
    element.dataset.atStart = String(next.atStart);
    element.dataset.atEnd = String(next.atEnd);
    prevButton.disabled = next.atStart;
    prevButton.setAttribute("aria-disabled", String(next.atStart));
    nextButton.disabled = next.atEnd;
    nextButton.setAttribute("aria-disabled", String(next.atEnd));
  }

  function sync() {
    if (destroyed) return state;
    if (!track.isConnected || element.hidden) {
      applyState({ scrollable: false, atStart: true, atEnd: true });
      return state;
    }
    const maxScroll = Math.max(0, track.scrollWidth - track.clientWidth);
    const scrollable = maxScroll > EDGE_EPSILON;
    if (!scrollable) {
      applyState({ scrollable: false, atStart: true, atEnd: true });
      return state;
    }
    const rtl = isRtlElement(track);
    const offset = rtl ? Math.abs(track.scrollLeft) : track.scrollLeft;
    const atStart = offset <= EDGE_EPSILON;
    const atEnd = offset >= maxScroll - EDGE_EPSILON;
    applyState({ scrollable: true, atStart, atEnd });
    return state;
  }

  function scheduleSync() {
    if (destroyed || syncFrame) return;
    syncFrame = requestAnimationFrame(() => {
      syncFrame = 0;
      sync();
    });
  }

  function cardStride() {
    const first = track.firstElementChild;
    if (!first) return FALLBACK_STRIDE_PX;
    const width = first.getBoundingClientRect().width;
    const gap = Number.parseFloat(getComputedStyle(track).columnGap) || 0;
    const stride = width + gap;
    return Number.isFinite(stride) && stride > 0 ? stride : FALLBACK_STRIDE_PX;
  }

  function scrollByPage(direction) {
    if (destroyed || !track.isConnected) return;
    const step = Math.max(cardStride(), Math.floor(track.clientWidth * PAGE_OVERLAP_RATIO));
    const rtl = isRtlElement(track);
    const delta = (rtl ? -direction : direction) * step;
    const behavior = prefersReducedMotion() ? "instant" : "smooth";
    track.scrollBy({ left: delta, behavior });
    scheduleSync();
  }

  function handleTrackKeydown(event) {
    const key = event.key;
    if (!["ArrowLeft", "ArrowRight", "h", "l", "Home", "End"].includes(key)) return;
    const target = event.target;
    const currentItem = target instanceof Element ? target.closest(".home-shelf__item") : null;
    if (!currentItem || !track.contains(currentItem)) return;
    const items = [...track.querySelectorAll(":scope > .home-shelf__item")];
    const currentIndex = items.indexOf(currentItem);
    if (currentIndex < 0) return;

    const rtl = isRtlElement(track);
    let nextIndex = currentIndex;
    if (key === "Home") nextIndex = 0;
    else if (key === "End") nextIndex = items.length - 1;
    else if (key === "ArrowRight" || key === "l") nextIndex = currentIndex + (rtl ? -1 : 1);
    else if (key === "ArrowLeft" || key === "h") nextIndex = currentIndex + (rtl ? 1 : -1);

    nextIndex = Math.max(0, Math.min(items.length - 1, nextIndex));
    if (nextIndex === currentIndex) return;

    event.preventDefault();
    const nextTarget = items[nextIndex].querySelector("a[href], button") ?? items[nextIndex];
    if (typeof nextTarget.focus === "function") nextTarget.focus({ preventScroll: true });
    if (typeof items[nextIndex].scrollIntoView === "function") {
      items[nextIndex].scrollIntoView({
        block: "nearest",
        inline: "nearest",
        behavior: prefersReducedMotion() ? "instant" : "smooth",
      });
    }
    scheduleSync();
  }

  const onPrevClick = () => scrollByPage(-1);
  const onNextClick = () => scrollByPage(1);
  const onScroll = () => scheduleSync();
  const onWindowResize = () => scheduleSync();

  prevButton.addEventListener("click", onPrevClick);
  nextButton.addEventListener("click", onNextClick);
  track.addEventListener("scroll", onScroll, { passive: true });
  track.addEventListener("scrollend", onScroll, { passive: true });
  track.addEventListener("keydown", handleTrackKeydown);
  window.addEventListener("resize", onWindowResize);

  const resizeObserver = typeof ResizeObserver === "function"
    ? new ResizeObserver(() => scheduleSync())
    : null;
  if (resizeObserver) resizeObserver.observe(track);

  function setItems(cards) {
    const list = Array.isArray(cards) ? cards : [];
    itemCount = list.length;
    track.replaceChildren(...list.map((card) => h("li", { class: "home-shelf__item" }, card)));
    if (body.firstElementChild !== viewport) body.replaceChildren(viewport);
    track.scrollLeft = 0;
    sync();
    scheduleSync();
  }

  function setLoading(count = 6, label = null) {
    itemCount = 0;
    const skeleton = h("div", {
      class: "home-shelf__skeleton",
      attrs: label
        ? { role: "progressbar", "aria-label": label }
        : { "aria-hidden": "true" },
    });
    for (let index = 0; index < count; index += 1) {
      skeleton.append(h("div", { class: "skeleton skeleton-card", attrs: { "aria-hidden": "true" } }));
    }
    body.replaceChildren(skeleton);
    applyState({ scrollable: false, atStart: true, atEnd: true });
  }

  function setContent(node) {
    itemCount = 0;
    if (node) body.replaceChildren(node);
    else body.replaceChildren();
    applyState({ scrollable: false, atStart: true, atEnd: true });
  }

  function setHidden(hidden) {
    element.hidden = Boolean(hidden);
    if (element.hidden) applyState({ scrollable: false, atStart: true, atEnd: true });
    else scheduleSync();
  }

  function snapshot() {
    sync();
    return {
      id: domId,
      count: itemCount,
      scrollable: state.scrollable,
      atStart: state.atStart,
      atEnd: state.atEnd,
    };
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    if (syncFrame) {
      cancelAnimationFrame(syncFrame);
      syncFrame = 0;
    }
    prevButton.removeEventListener("click", onPrevClick);
    nextButton.removeEventListener("click", onNextClick);
    track.removeEventListener("scroll", onScroll);
    track.removeEventListener("scrollend", onScroll);
    track.removeEventListener("keydown", handleTrackKeydown);
    window.removeEventListener("resize", onWindowResize);
    if (resizeObserver) resizeObserver.disconnect();
  }

  return {
    element,
    track,
    prevButton,
    nextButton,
    setItems,
    setLoading,
    setContent,
    setHidden,
    scrollByPage,
    sync,
    snapshot,
    destroy,
  };
}

export default createShelf;
