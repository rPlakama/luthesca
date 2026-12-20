/**
 * Luthesca — virtualized library grid mount (T4.3 + T4.1 GridCalculator).
 *
 * Keeps only the visible window (± overscan) in the DOM: the Rust
 * `GridCalculator` computes the slice and content-space `(x, y)` coordinates,
 * this class mounts/unmounts the ~30–60 cards and keeps the spacer height in
 * sync (§A.1.7 virtualized library layout calculator).
 *
 * Scroll container defaults to the window (the app shell scrolls the document
 * so sticky app bar/rail keep working); pass `scroller` for a nested pane.
 */

import { gridLayout, prefersReducedMotion } from "./wasm-client.js";

export class VirtualGrid {
  /**
   * @param {{container: HTMLElement, renderItem: (item: any, index: number) => HTMLElement,
   *   scroller?: Window|HTMLElement, config?: object, overscanRows?: number,
   *   onNearEnd?: Function, onLayout?: Function}} options
   */
  constructor(options) {
    if (!options || !options.container) throw new TypeError("VirtualGrid: container is required");
    this.container = options.container;
    this.renderItem = options.renderItem;
    this.scroller = options.scroller ?? (typeof window !== "undefined" ? window : null);
    this.config = options.config ?? null;
    this.onNearEnd = typeof options.onNearEnd === "function" ? options.onNearEnd : null;
    this.onLayout = typeof options.onLayout === "function" ? options.onLayout : null;
    this.items = [];
    this.mounted = new Map();
    this.mountedItems = new Map();
    this.mountedLayout = new WeakMap();
    this.layoutVersion = 0;
    this.frame = 0;
    this.destroyed = false;
    this.lastGeometry = null;
    this.rows = 0;
    this.columns = 0;

    this.container.classList.add("virtual-grid");
    // U6-19: the mount is a list of link cards (virtualized window), not an
    // ARIA grid without rows. The container is the single tab stop and
    // j/k/h/l/arrow keys move roving focus between the mounted cards.
    this.container.setAttribute("role", "list");
    this.container.addEventListener("keydown", (event) => this.handleKeydown(event));

    this.onScroll = () => this.scheduleLayout();
    this.onResize = () => this.scheduleLayout(true);
    const target = this.scroller === window ? window : this.scroller;
    target.addEventListener("scroll", this.onScroll, { passive: true });
    window.addEventListener("resize", this.onResize);
    if (typeof ResizeObserver === "function") {
      this.resizeObserver = new ResizeObserver(() => this.scheduleLayout(true));
      this.resizeObserver.observe(this.container);
    }
    this.viewportProbe = this.scroller === window ? null : this.scroller;
  }

  setItems(items) {
    this.items = Array.isArray(items) ? items : [];
    return this.layout();
  }

  /** Update one item in place (e.g. progress changed) without relayout. */
  updateItem(index, item) {
    if (!this.items[index]) return;
    this.items[index] = item;
    const element = this.mounted.get(index);
    if (element) {
      const next = this.wrapItem(this.renderItem(item, index), index);
      if (!next) return;
      this.positionElement(
        next,
        this.lastPositions?.[index] ?? null,
        this.lastGeometry?.cardWidth,
        this.lastGeometry?.cardHeight,
      );
      element.replaceWith(next);
      this.mounted.set(index, next);
      this.mountedItems.set(index, item);
    }
  }

  itemCount() {
    return this.items.length;
  }

  mountedCount() {
    return this.mounted.size;
  }

  scheduleLayout(force = false) {
    if (this.destroyed) return;
    if (this.frame && !force) return;
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.layout().catch(() => {});
    });
  }

  measure() {
    const containerRect = this.container.getBoundingClientRect();
    let viewportWidth = 0;
    let viewportHeight = 0;
    let scrollTop = 0;
    if (this.scroller === window) {
      viewportWidth = this.container.clientWidth || containerRect.width;
      viewportHeight = window.innerHeight;
      const containerTop = containerRect.top + (window.scrollY || window.pageYOffset || 0);
      scrollTop = Math.max(0, (window.scrollY || 0) - containerTop);
    } else {
      viewportWidth = this.scroller.clientWidth;
      viewportHeight = this.scroller.clientHeight;
      scrollTop = this.scroller.scrollTop;
    }
    return { viewportWidth, viewportHeight, scrollTop };
  }

  async layout() {
    if (this.destroyed) return;
    const version = ++this.layoutVersion;
    const { viewportWidth, viewportHeight, scrollTop } = this.measure();
    if (viewportWidth <= 0) return;
    // A function config is re-evaluated per layout so responsive hand-offs
    // (e.g. the large/XL minCardWidth switch) track live window resizes.
    const config = typeof this.config === "function" ? this.config() : this.config;
    const slice = await gridLayout(
      this.items.length,
      viewportWidth,
      viewportHeight,
      scrollTop,
      { config: config ?? undefined },
    );
    if (this.destroyed || version !== this.layoutVersion) return;
    this.lastGeometry = slice;
    this.columns = slice.columns;
    this.rows = slice.rows;
    const heightPx = `${Math.max(0, slice.totalHeight)}px`;
    if (this.lastTotalHeightPx !== heightPx) {
      this.lastTotalHeightPx = heightPx;
      this.container.style.setProperty("block-size", heightPx);
    }
    if (slice.cardWidth > 0) {
      const cardWidthPx = `${slice.cardWidth}px`;
      if (this.lastCardWidthPx !== cardWidthPx) {
        this.lastCardWidthPx = cardWidthPx;
        this.container.style.setProperty("--lib-card-width", cardWidthPx);
      }
    }
    for (const [index, element] of this.mounted) {
      if (index < slice.start || index >= slice.end) {
        element.remove();
        this.mounted.delete(index);
        this.mountedItems.delete(index);
      }
    }
    const positions = {};
    const fragment = document.createDocumentFragment();
    let appended = 0;
    for (let offset = 0; offset < slice.length; offset += 1) {
      const index = slice.start + offset;
      const pos = [slice.positions[offset * 2], slice.positions[offset * 2 + 1]];
      positions[index] = pos;
      const item = this.items[index];
      if (!item) continue;
      let element = this.mounted.get(index);
      if (element && this.mountedItems.get(index) !== item) {
        element.remove();
        this.mounted.delete(index);
        this.mountedItems.delete(index);
        element = null;
      }
      if (!element) {
        element = this.wrapItem(this.renderItem(item, index), index);
        if (!element) continue;
        this.mounted.set(index, element);
        this.mountedItems.set(index, item);
        fragment.append(element);
        appended += 1;
      }
      this.positionElement(element, pos, slice.cardWidth, slice.cardHeight);
    }
    if (appended > 0) this.container.append(fragment);
    this.lastPositions = positions;
    if (this.onLayout) this.onLayout(slice);
    this.maybeAskForMore(slice, scrollTop, viewportHeight);
  }

  /** Wrap a rendered card in the positioned list item (roving card list). */
  wrapItem(rendered, index) {
    if (!(rendered instanceof HTMLElement)) return null;
    const wrapper = document.createElement("div");
    wrapper.className = "virtual-grid__item";
    wrapper.dataset.index = String(index);
    wrapper.setAttribute("role", "listitem");
    // The container owns the single tab stop; cards are focus targets for the
    // j/k/h/l roving model only.
    for (const node of rendered.querySelectorAll("a[href], button")) node.tabIndex = -1;
    if (rendered.matches("a[href], button")) rendered.tabIndex = -1;
    wrapper.append(rendered);
    return wrapper;
  }

  positionElement(element, position, cardWidth, cardHeight) {
    if (!position) return;
    const x = Math.round(position[0]);
    const y = Math.round(position[1]);
    const prev = this.mountedLayout.get(element);
    if (prev && prev.x === x && prev.y === y && prev.w === cardWidth && prev.h === cardHeight) {
      return;
    }
    if (!prev || prev.x !== x || prev.y !== y) {
      element.style.setProperty("transform", `translate3d(${x}px, ${y}px, 0)`);
    }
    if (cardWidth > 0 && (!prev || prev.w !== cardWidth)) {
      element.style.setProperty("inline-size", `${cardWidth}px`);
    }
    if (cardHeight > 0 && (!prev || prev.h !== cardHeight)) {
      element.style.setProperty("block-size", `${cardHeight}px`);
    }
    this.mountedLayout.set(element, { x, y, w: cardWidth, h: cardHeight });
  }

  maybeAskForMore(slice, scrollTop, viewportHeight) {
    if (!this.onNearEnd || this.items.length === 0) return;
    const nearEnd = scrollTop + viewportHeight >= slice.totalHeight - 640;
    if (nearEnd) this.onNearEnd(this.items.length);
  }

  /** Focus the card at `index`, scrolling it into view when unmounted/offscreen. */
  focusIndex(index) {
    const count = this.items.length;
    if (count === 0) return;
    const target = Math.min(count - 1, Math.max(0, index));
    this.activeIndex = target;
    const element = this.mounted.get(target);
    if (element) {
      const focusable = element.querySelector("a, button") ?? element;
      if (typeof focusable.focus === "function") focusable.focus({ preventScroll: false });
      return;
    }
    // Not mounted: adopt the closest mounted neighbour's geometry to scroll there.
    const geometry = this.lastGeometry;
    if (!geometry || geometry.rows === 0) return;
    const columns = Math.max(1, this.columns);
    const row = Math.floor(target / columns);
    const rowHeight = geometry.cardHeight + 12;
    const containerTop = this.scroller === window
      ? this.container.getBoundingClientRect().top + (window.scrollY || 0)
      : null;
    const y = 16 + row * rowHeight;
    const reduceMotion = prefersReducedMotion();
    const behavior = reduceMotion ? "instant" : "smooth";
    if (this.scroller === window) {
      window.scrollTo({ top: containerTop + y - 96, behavior });
    } else {
      this.scroller.scrollTo({ top: y - 96, behavior });
    }
    setTimeout(() => {
      const late = this.mounted.get(target);
      if (late) {
        const focusable = late.querySelector("a, button") ?? late;
        if (focusable && typeof focusable.focus === "function") focusable.focus({ preventScroll: true });
      }
    }, reduceMotion ? 0 : 240);
  }

  /** j/k/↑/↓ move by a row, h/l/←/→ by a column (§B.1.4 keyboard map). */
  handleKeydown(event) {
    const key = event.key;
    const columns = Math.max(1, this.columns);
    const active = this.activeIndex ?? 0;
    let next = null;
    if (key === "j" || key === "ArrowDown") next = active + columns;
    else if (key === "k" || key === "ArrowUp") next = active - columns;
    else if (key === "h" || key === "ArrowLeft") next = active - 1;
    else if (key === "l" || key === "ArrowRight") next = active + 1;
    else if (key === "Home") next = 0;
    else if (key === "End") next = this.items.length - 1;
    else if (key === "Enter" || key === " ") {
      const element = this.mounted.get(active);
      const link = element ? element.querySelector("a[href]") : null;
      if (link) {
        event.preventDefault();
        link.click();
        return;
      }
      return;
    }
    if (next === null) return;
    event.preventDefault();
    this.focusIndex(next);
  }

  destroy() {
    this.destroyed = true;
    if (this.frame) cancelAnimationFrame(this.frame);
    const target = this.scroller === window ? window : this.scroller;
    target.removeEventListener("scroll", this.onScroll);
    window.removeEventListener("resize", this.onResize);
    if (this.resizeObserver) this.resizeObserver.disconnect();
    for (const element of this.mounted.values()) element.remove();
    this.mounted.clear();
    this.mountedItems.clear();
    this.container.removeAttribute("role");
    this.container.style.removeProperty("block-size");
  }
}

export default VirtualGrid;
