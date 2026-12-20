/**
 * Luthesca — Virtualized Webtoon continuous vertical scroller (T2.5).
 *
 * Pre-sizes every page slot using `aspect-ratio` from `/page-manifest`, mounts
 * `<img>` elements via IntersectionObserver (`rootMargin: "250% 0px"`), and
 * unmounts images outside `[current - 6 .. current + 10]` to bound memory.
 */

import { snapEdge } from "./worker_ring.js";

export class WebtoonScroller {
  constructor({ stage, apiBase, workId, workVersion, pageCount, pages = [], initialPage = 0, onPageChange, onScroll }) {
    this.stage = stage;
    this.apiBase = String(apiBase || "/api/v1").replace(/\/$/, "");
    this.workId = String(workId);
    this.workVersion = workVersion ?? null;
    this.pageCount = Math.max(1, pageCount);
    this.pages = pages;
    this.current = Math.max(0, Math.min(initialPage, this.pageCount - 1));
    this.onPageChange = onPageChange;
    this.onScrollCallback = onScroll ?? null;
    this.destroyed = false;
    this.programmaticLock = false;
    this.slots = [];
    this.mountedSlots = new Set();
    this.syncFrame = 0;

    this.strip = document.createElement("div");
    this.strip.className = "manga-webtoon__strip";

    const fragment = document.createDocumentFragment();
    for (let i = 0; i < this.pageCount; i += 1) {
      const slot = document.createElement("div");
      slot.className = "manga-webtoon__slot";
      slot.dataset.page = String(i);
      const dim = this.pages[i];
      if (dim && dim.width > 0 && dim.height > 0) {
        slot.style.aspectRatio = `${dim.width} / ${dim.height}`;
      } else {
        slot.style.minHeight = "60vh";
      }
      fragment.append(slot);
      this.slots.push(slot);
    }
    this.strip.append(fragment);
    this.stage.append(this.strip);

    this.mountObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const idx = Number(entry.target.dataset.page);
          if (entry.isIntersecting) this.mountSlot(idx);
        }
      },
      { root: this.stage, rootMargin: "250% 0px" },
    );
    this.activeObserver = new IntersectionObserver(
      () => this.scheduleSyncActivePage(),
      { root: this.stage, threshold: [0.01, 0.25, 0.5] },
    );
    for (const slot of this.slots) {
      this.mountObserver.observe(slot);
      this.activeObserver.observe(slot);
    }
    this.onScroll = () => {
      if (!this.programmaticLock) this.scheduleSyncActivePage();
      this.onScrollCallback?.();
    };
    this.stage.addEventListener("scroll", this.onScroll, { passive: true });
    if (this.current > 0) {
      requestAnimationFrame(() => this.scrollToPage(this.current, true));
    }
  }

  pageUrl(idx) {
    const target = Math.max(640, (this.stage.clientWidth || 900) * (window.devicePixelRatio || 1));
    const bucket = snapEdge(target);
    const v = this.workVersion != null ? `&v=${encodeURIComponent(String(this.workVersion))}` : "";
    return `${this.apiBase}/works/${encodeURIComponent(this.workId)}/pages/${idx}?max_edge=${bucket}${v}`;
  }

  mountSlot(idx) {
    if (this.destroyed) return;
    const slot = this.slots[idx];
    if (!slot || this.mountedSlots.has(idx)) return;
    const img = document.createElement("img");
    img.className = "manga-webtoon__img";
    img.decoding = "async";
    img.loading = "eager";
    img.alt = `Page ${idx + 1}`;
    img.src = this.pageUrl(idx);
    slot.append(img);
    this.mountedSlots.add(idx);
    this.evictFarSlots();
  }

  evictFarSlots() {
    const minKeep = Math.max(0, this.current - 6);
    const maxKeep = Math.min(this.pageCount - 1, this.current + 10);
    for (const idx of this.mountedSlots) {
      if (idx >= minKeep && idx <= maxKeep) continue;
      const img = this.slots[idx]?.querySelector("img");
      if (img) {
        img.src = "";
        img.remove();
      }
      this.mountedSlots.delete(idx);
    }
  }

  scheduleSyncActivePage() {
    if (this.destroyed || this.programmaticLock || this.syncFrame) return;
    this.syncFrame = requestAnimationFrame(() => {
      this.syncFrame = 0;
      this.syncActivePage();
    });
  }

  syncActivePage() {
    if (this.destroyed || this.programmaticLock || this.slots.length === 0) return;
    const stageRect = this.stage.getBoundingClientRect();
    const lastIdx = this.slots.length - 1;
    const lastRect = this.slots[lastIdx].getBoundingClientRect();
    if (lastRect.top < stageRect.bottom && lastRect.bottom <= stageRect.bottom + 2) {
      this.setCurrent(lastIdx);
      return;
    }
    const bandY = stageRect.top + stageRect.height * 0.35;
    // O(log N) binary search for the first slot whose bottom reaches stageRect.top.
    let lo = 0;
    let hi = lastIdx;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (this.slots[mid].getBoundingClientRect().bottom < stageRect.top) lo = mid + 1;
      else hi = mid;
    }
    let bestIdx = this.current;
    let bestDist = Infinity;
    for (let i = lo; i <= lastIdx; i += 1) {
      const rect = this.slots[i].getBoundingClientRect();
      if (rect.top > stageRect.bottom) break;
      if (rect.bottom < stageRect.top) continue;
      const dist = rect.top <= bandY && rect.bottom >= bandY ? 0 : Math.abs(rect.top - bandY);
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = i;
        if (dist === 0) break;
      }
    }
    this.setCurrent(bestIdx);
  }

  setCurrent(idx) {
    if (idx === this.current) return;
    this.current = idx;
    this.evictFarSlots();
    this.onPageChange?.(idx);
  }

  scrollToPage(idx, instant = false) {
    const target = this.slots[Math.max(0, Math.min(idx, this.slots.length - 1))];
    if (!target) return;
    this.programmaticLock = true;
    target.scrollIntoView({ behavior: instant ? "auto" : "smooth", block: "start" });
    this.current = Number(target.dataset.page);
    this.mountSlot(this.current);
    setTimeout(() => {
      this.programmaticLock = false;
    }, instant ? 20 : 350);
  }

  tapScroll(delta) {
    const step = (this.stage.clientHeight || 600) * 0.85 * (delta >= 0 ? 1 : -1);
    this.stage.scrollBy({ top: step, behavior: "smooth" });
  }

  destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    if (this.syncFrame) {
      cancelAnimationFrame(this.syncFrame);
      this.syncFrame = 0;
    }
    this.mountObserver.disconnect();
    this.activeObserver.disconnect();
    this.stage.removeEventListener("scroll", this.onScroll);
    for (const idx of this.mountedSlots) {
      const img = this.slots[idx]?.querySelector("img");
      if (img) img.src = "";
    }
    this.mountedSlots.clear();
    this.strip.remove();
    this.slots = [];
  }
}
