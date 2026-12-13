/**
 * Luthesca — Virtualized Webtoon continuous vertical scroller (T2.5).
 *
 * Pre-sizes every page slot using `aspect-ratio` from `/page-manifest`, mounts
 * `<img>` elements via IntersectionObserver (`rootMargin: "250% 0px"`), and
 * unmounts images outside `[current - 6 .. current + 10]` to bound memory.
 */

const EDGE_BUCKETS = [640, 1080, 1440, 1920, 2400];

function snapEdge(edge) {
  for (const b of EDGE_BUCKETS) {
    if (edge <= b) return b;
  }
  return 2400;
}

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

    this.strip = document.createElement("div");
    this.strip.className = "manga-webtoon__strip";
    this.stage.append(this.strip);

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
      this.strip.append(slot);
      this.slots.push(slot);
    }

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
      () => this.syncActivePage(),
      { root: this.stage, threshold: [0.01, 0.25, 0.5] },
    );
    for (const slot of this.slots) {
      this.mountObserver.observe(slot);
      this.activeObserver.observe(slot);
    }
    this.onScroll = () => {
      if (!this.programmaticLock) this.syncActivePage();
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
    if (!slot || slot.querySelector("img")) return;
    const img = document.createElement("img");
    img.className = "manga-webtoon__img";
    img.decoding = "async";
    img.loading = "eager";
    img.alt = `Page ${idx + 1}`;
    img.src = this.pageUrl(idx);
    slot.append(img);
    this.evictFarSlots();
  }

  evictFarSlots() {
    const minKeep = Math.max(0, this.current - 6);
    const maxKeep = Math.min(this.pageCount - 1, this.current + 10);
    for (let i = 0; i < this.slots.length; i += 1) {
      if (i >= minKeep && i <= maxKeep) continue;
      const img = this.slots[i].querySelector("img");
      if (img) {
        img.src = "";
        img.remove();
      }
    }
  }

  syncActivePage() {
    if (this.destroyed || this.programmaticLock) return;
    const stageRect = this.stage.getBoundingClientRect();
    const lastSlot = this.slots[this.slots.length - 1];
    if (lastSlot) {
      const lastRect = lastSlot.getBoundingClientRect();
      if (lastRect.top < stageRect.bottom && lastRect.bottom <= stageRect.bottom + 2) {
        this.setCurrent(this.slots.length - 1);
        return;
      }
    }
    const bandY = stageRect.top + stageRect.height * 0.35;
    let bestIdx = this.current;
    let bestDist = Infinity;
    for (let i = 0; i < this.slots.length; i += 1) {
      const rect = this.slots[i].getBoundingClientRect();
      if (rect.bottom < stageRect.top || rect.top > stageRect.bottom) continue;
      const dist = rect.top <= bandY && rect.bottom >= bandY ? 0 : Math.abs(rect.top - bandY);
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = i;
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
    this.mountObserver.disconnect();
    this.activeObserver.disconnect();
    this.stage.removeEventListener("scroll", this.onScroll);
    for (const slot of this.slots) {
      const img = slot.querySelector("img");
      if (img) img.src = "";
    }
    this.strip.remove();
    this.slots = [];
  }
}
