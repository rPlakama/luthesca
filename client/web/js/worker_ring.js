/**
 * Pure-JS fallback for the WASM `MangaRing` when WebAssembly is unavailable.
 */

export const DEFAULT_CEILING_BYTES = 150 * 1024 * 1024; // §A.1.7 strict ceiling
// Must mirror `luthesca-wasm::manga::prefetch` (`RING_BEHIND`/`RING_AHEAD`):
// the resident ring window is `[p-1 ..= p+4]` clipped to the work.
const RING_BEHIND = 1;
const RING_AHEAD = 4;

export const EDGE_BUCKETS = [640, 1080, 1440, 1920, 2400];

/** Snaps a requested long-edge pixel count to the server's quantized bucket. */
export function snapEdge(edge) {
  const target = Number(edge) || 1080;
  for (const bucket of EDGE_BUCKETS) {
    if (target <= bucket) return bucket;
  }
  return 2400;
}

export class FallbackRing {
  constructor(pageCount, ceilingBytes, wideAt) {
    this.pageCount = pageCount;
    this.ceiling = ceilingBytes > 0 ? ceilingBytes : DEFAULT_CEILING_BYTES;
    this.wideAt = wideAt;
    this.current = 0;
    this.mode = 0;
    this.direction = 0;
    this.coverAlone = false;
    this.used = 0;
    this.clock = 0;
    this.records = new Map();
  }
  set_page_count(count) {
    this.pageCount = count;
    this.current = count === 0 ? 0 : Math.min(this.current, count - 1);
  }
  set_mode(mode) { this.mode = mode; }
  set_direction(direction) { this.direction = direction; }
  set_cover_alone(flag) { this.coverAlone = Boolean(flag); }
  set_ceiling(bytes) { if (bytes > 0) this.ceiling = bytes; }
  _ringWindow(page = this.current) {
    const count = this.pageCount;
    if (!count) return [];
    const current = Math.max(0, Math.min(page, count - 1));
    const start = Math.max(0, current - RING_BEHIND);
    const end = Math.min(count - 1, current + RING_AHEAD);
    const pages = [];
    for (let index = start; index <= end; index += 1) pages.push(index);
    return pages;
  }
  window() { return this._ringWindow(); }
  priority() {
    const window = this._ringWindow();
    if (!window.length) return [];
    const current = this.current;
    const priority = [];
    const push = (page) => {
      if (page >= 0 && page < this.pageCount && page !== current && !priority.includes(page)) {
        priority.push(page);
      }
    };
    let nextStart = current + 1;
    if (this.mode === 1) {
      const spread = this.spread(current);
      nextStart = spread.length ? spread[spread.length - 1] + 1 : current + 1;
    }
    for (let offset = 0; offset < 2; offset += 1) {
      const candidate = nextStart + offset;
      if (window.includes(candidate)) push(candidate);
    }
    if (current > 0) push(current - 1);
    for (let offset = 2; offset <= RING_AHEAD; offset += 1) {
      const candidate = nextStart + offset;
      if (window.includes(candidate)) push(candidate);
    }
    for (const page of window) push(page);
    return priority;
  }
  spread(page) {
    const count = this.pageCount;
    if (!count) return [];
    const current = Math.max(0, Math.min(page, count - 1));
    if (this.mode !== 1 || this.direction === 2) return [current];
    if (this.coverAlone && current === 0) return [current];
    const offset = this.coverAlone ? 1 : 0;
    if (current < offset) return [current];
    const pairStart = offset + Math.floor((current - offset) / 2) * 2;
    const partner = pairStart + 1;
    if (partner >= count) return [current];
    if (this.wideAt(pairStart) || this.wideAt(partner)) return [current];
    return [pairStart, partner];
  }
  set_page(page) {
    this.current = this.pageCount === 0 ? 0 : Math.max(0, Math.min(page, this.pageCount - 1));
    return this._evict(this._ringWindow(), this.current);
  }
  _evict(protectedPages, keep) {
    if (this.used <= this.ceiling) return [];
    const candidates = [...this.records.entries()]
      .filter(([page]) => page !== keep)
      .sort((a, b) => {
        const rankA = protectedPages.includes(a[0]) ? 1 : 0;
        const rankB = protectedPages.includes(b[0]) ? 1 : 0;
        if (rankA !== rankB) return rankA - rankB;
        const distA = Math.abs(a[0] - keep);
        const distB = Math.abs(b[0] - keep);
        return distB - distA || a[1].lastUsed - b[1].lastUsed;
      });
    const evicted = [];
    for (const [page, record] of candidates) {
      if (this.used <= this.ceiling) break;
      this.used -= record.bytes;
      this.records.delete(page);
      evicted.push(page);
    }
    return evicted;
  }
  insert(page, bytes) {
    if (bytes > this.ceiling) return [];
    this.clock += 1;
    const existing = this.records.get(page);
    if (existing) {
      this.used += bytes - existing.bytes;
      existing.bytes = bytes;
      existing.lastUsed = this.clock;
    } else {
      this.records.set(page, { bytes, lastUsed: this.clock });
      this.used += bytes;
    }
    return this._evict(this._ringWindow(), this.current);
  }
  evict() { return this._evict(this._ringWindow(), this.current); }
  evict_outside() { return this.set_page(this.current); }
  touch(page) {
    this.clock += 1;
    const record = this.records.get(page);
    if (record) record.lastUsed = this.clock;
  }
  remove(page) {
    const record = this.records.get(page);
    if (!record) return false;
    this.used -= record.bytes;
    this.records.delete(page);
    return true;
  }
  contains(page) { return this.records.has(page); }
  bytes_used() { return this.used; }
  bytes_ceiling() { return this.ceiling; }
  resident() { return [...this.records.keys()]; }
  free() { /* nothing native to release */ }
}
