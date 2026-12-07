/**
 * Luthesca — reflowable Novel / Book reader (T5.3, §A.1.7).
 *
 * `mountNovelReader()` is the integration point T4.3's `/reader/:id` route (or
 * any host) calls: it owns the reading surface inside `root`, renders the
 * sanitized chapter through the deterministic WASM tokenizer, implements
 * **Continuous Scroll** and **Column Paginated** modes, in-chapter `/` search
 * with `[i/N]` jump navigation, Reading Presets + typography persisted to
 * `PATCH /api/v1/prefs`, the T5.1 `TextCache` hook (chapter/TOC/metadata cache,
 * `[N+1, N+2]` prefetch, offline reading + queued progress replay) and
 * debounced `PUT /api/v1/progress/{work_id}` with a `pagehide` `sendBeacon`
 * flush.
 *
 * Progress is **content-anchored**, never a pixel offset (ao3instance parity):
 * `(chapter_idx, block_idx, char_offset, pct)` — intra-block UTF-8 byte offset
 * plus chapter-level fallback. The engine resolves it to the exact scroll
 * offset (continuous) or page index (paginated) and clamps when the chapter
 * changed underneath it.
 *
 *   const reader = await mountNovelReader({ root, workId, chapterIdx, accountId,
 *     cache, work, prefs, progress, csrfToken, onProgress, onStatus, onChapter,
 *     fetch, isOnline, signal, mode, engine });
 *   reader.destroy();
 *
 * The host keeps its shell; this module only owns `root`'s children until
 * `destroy()`. No bundler, no framework, no inline handlers.
 */

import { TextCache, TextCacheOfflineError } from "./text_cache.js";
import {
  CSRF_HEADER, DEFAULT_TYPOGRAPHY, NOVEL_MODES, READING_FAMILIES, READING_PRESETS,
  TEXT_CACHE_AUTO_PREFETCH, TIMINGS, TYPOGRAPHY_LIMITS, chapterCountOf, chapterMetaOf, chapterNavigation,
  clamp, debounceFrame, nextFrame, normalizeOptions, progressAnchorOf,
  resolveChapterTarget, resolveOpeningChapter, typographyFromPrefs,
} from "./reader_novel_config.js";
import {
  byteOffsetsToUnits, createSession, loadNovelEngine, rangeBetween, scalarToUnit,
  tokenizeChapter, utf8ByteToUnit,
} from "./reader_novel_engine.js";
import {
  applyReadingSurface, applySearchHighlights, claimReaderShortcut, clearNode, clearSearchHighlights, createChapterNav,
  createHud, createReaderHandle, createSearchBar, createSettingsDialog, createTocDialog, element,
  resolveReaderKey, syncHeader, syncHud, syncSettingsControls,
} from "./reader_novel_chrome.js";

export { NOVEL_MODES, READING_PRESETS, READING_FAMILIES, DEFAULT_TYPOGRAPHY, TYPOGRAPHY_LIMITS, TEXT_CACHE_AUTO_PREFETCH };
class NovelReader {
  constructor(options) {
    this.opts = normalizeOptions(options);
    this.root = this.opts.root;
    this.apiBase = this.opts.apiBase;
    this.accountId = this.opts.accountId;
    this.chapterIdx = this.opts.chapterIdx;
    this.mode = this.opts.mode;
    const prefs = typographyFromPrefs(this.opts.prefs);
    this.typography = this.opts.typography ? { ...prefs, ...this.opts.typography } : prefs;
    this.work = this.opts.work;
    this.backend = "js";
    this.engine = null;
    this.session = null;
    this.cache = null;
    this.ownsCache = false;
    this.chapter = null;
    this.html = "";
    this.source = "network";
    this.offline = false;
    this.pageIdx = 0;
    this.pageCount = 1;
    this.measured = false;
    this.restoring = false;
    this.disposed = false;
    this.ready = false;
    this.pendingRestore = progressAnchorOf(this.opts.progress);
    this.lastPayload = null;
    this.search = { open: false, query: "", hits: [], index: -1 };
    this.timers = { progress: 0, prefs: 0, search: 0, resize: 0 };
    this.wrappers = [];
    this.blockNodes = [];
    this.onChapter = this.opts.onChapter; this.onProgress = this.opts.onProgress; this.onPrefs = this.opts.onPrefs; this.onStatus = this.opts.onStatus;
    this.listeners = [];
  }

  async mount() {
    this.engine = await loadNovelEngine({ engine: this.opts.engine, wasmUrl: this.opts.wasmUrl });
    this.backend = this.engine.backend;
    this.session = createSession(this.engine);
    this.buildDom();
    this.bindEvents();
    await this.attachCache();
    try {
      await this.loadWork();
      this.chapterIdx = resolveOpeningChapter(this.work, this.chapterIdx, this.opts.progress);
      await this.loadChapter(this.chapterIdx, { restore: true });
    } catch (error) {
      this.setStatus(this.errorText(error), { error: true });
      throw error;
    }
    if (this.disposed) return;
    this.applyTypography();
    await this.measure();
    if (this.disposed) return;
    const anchor = this.pendingRestore;
    this.pendingRestore = null;
    if (anchor && this.progressBelongsToChapter()) {
      this.restoring = true;
      this.restoreAnchor(anchor);
      requestAnimationFrame(() => { this.restoring = false; this.queueProgress(); });
    }
    this.ready = true;
    this.updateHud();
    if (!this.restoring) this.queueProgress();
    const requestedChapter = Math.min(Math.max(1, this.opts.chapterIdx), this.chapterCount());
    // Blank/image-only front/back matter is skipped by the resolver; announce it.
    if (this.chapterIdx !== requestedChapter) this.setStatus(`No readable text in the requested chapter — opened chapter ${this.chapterIdx}.`);
  }

  progressBelongsToChapter() {
    const chapter = Number(this.opts.progress?.chapterIdx ?? this.opts.progress?.chapter_idx ?? 0);
    return chapter === 0 || chapter === this.chapterIdx; }

  destroy() {
    if (this.disposed) return; this.disposed = true;
    for (const timer of Object.values(this.timers)) if (timer) clearTimeout(timer);
    this.flushBeacon();
    for (const [target, type, handler, options] of this.listeners.splice(0)) {
      try { target.removeEventListener(type, handler, options); } catch { /* already gone */ }
    }
    this.clearHighlights();
    for (const dialog of [this.settingsRefs?.dialog, this.tocRefs?.dialog]) {
      if (dialog?.open) { try { dialog.close(); } catch { /* not modal */ } }
    }
    if (this.ownsCache && this.cache) {
      try { this.cache.stopProgressReplay?.(); void this.cache.close?.(); } catch { /* best effort */ }
    }
    try { this.session?.free?.(); } catch { /* already freed */ } this.session = null; clearNode(this.root);
  }

  listen(target, type, handler, options) {
    if (!target) return;
    target.addEventListener(type, handler, options);
    this.listeners.push([target, type, handler, options]);
  }

  buildDom() {
    clearNode(this.root);
    this.shell = element("div", { class: "novel-reader", dataset: { mode: this.mode, backend: this.backend } });
    this.chromeRefs = {
      kicker: element("p", { class: "novel-reader__kicker" }),
      title: element("h1", { class: "novel-reader__title" }),
      chapterTitle: element("p", { class: "novel-reader__chapter" }),
    };
    this.prose = element("article", { class: "novel-prose", id: "novel-prose", attrs: { tabindex: "0", role: "document", "aria-label": "Chapter text" } });
    this.stage = element("div", { class: "novel-stage" }, this.prose);
    this.hudRefs = createHud({
      onModeToggle: () => void this.setMode(this.mode === "paginated" ? "continuous" : "paginated"),
      onPrevPage: () => this.goToPage(this.pageIdx - 1),
      onNextPage: () => this.goToPage(this.pageIdx + 1),
      onSearch: () => this.openSearch(),
      onSettings: () => this.openSettings(),
      onToc: () => this.openToc(),
    });
    this.navRefs = createChapterNav({ onPrevious: () => void this.setChapter(this.chapterIdx - 1), onNext: () => void this.setChapter(this.chapterIdx + 1) });
    this.chromeRefs.prevChapterButton = this.navRefs.prevButton;
    this.chromeRefs.nextChapterButton = this.navRefs.nextButton;
    this.searchRefs = createSearchBar({
      onQuery: () => this.scheduleSearch(),
      onNext: (delta = 1) => this.jumpMatch(delta), onPrevious: () => this.jumpMatch(-1),
      onClose: () => this.closeSearch(),
    });
    this.settingsRefs = createSettingsDialog({
      presets: READING_PRESETS, families: READING_FAMILIES, typography: this.typography, limits: TYPOGRAPHY_LIMITS,
    }, {
      onPreset: (preset) => this.setReadingPreset(preset),
      onTypography: (patch) => this.setTypography(patch),
      onLiveTypography: (patch) => this.setTypography(patch, { persist: false }),
      onClose: () => this.settingsRefs.dialog.close(),
    });
    this.tocRefs = createTocDialog((idx) => void this.setChapter(idx));
    this.status = element("p", { class: "novel-status", attrs: { role: "status", "aria-live": "polite" } });
    this.shell.append(
      element("header", { class: "novel-reader__chrome" }, this.chromeRefs.kicker, this.chromeRefs.title, this.chromeRefs.chapterTitle),
      this.stage, this.navRefs.nav, this.hudRefs.hud, this.searchRefs.form, this.settingsRefs.dialog, this.tocRefs.dialog, this.status);
    this.root.append(this.shell);
  }

  bindEvents() {
    this.onScroll = debounceFrame(() => { this.updateHud(); this.queueProgress(); });
    this.listen(window, "scroll", this.onScroll, { passive: true });
    this.listen(window, "resize", () => {
      clearTimeout(this.timers.resize);
      this.timers.resize = setTimeout(() => { this.timers.resize = 0; void this.refreshLayout(); }, TIMINGS.resize);
    });
    this.listen(document, "keydown", (event) => this.onKeyDown(event));
    this.listen(document, "keydown", (event) => { if (claimReaderShortcut(event, { ready: this.ready, dialogOpen: Boolean(this.settingsRefs?.dialog.open || this.tocRefs?.dialog.open) })) this.openSearch(); }, { capture: true });
    this.listen(document, "visibilitychange", () => { if (document.visibilityState === "hidden") this.flushBeacon(); });
    this.listen(window, "pagehide", () => this.flushBeacon());
    if (this.opts.signal) {
      if (this.opts.signal.aborted) this.destroy();
      else this.listen(this.opts.signal, "abort", () => this.destroy(), { once: true });
    }
  }

  onKeyDown(event) {
    const target = event.target;
    const typing = Boolean(target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable));
    const dialogOpen = Boolean(this.settingsRefs?.dialog.open || this.tocRefs?.dialog.open);
    if (event.key === "/" && !typing && !dialogOpen) { event.preventDefault(); this.openSearch(); return; }
    if (event.key === "Escape" && this.search.open) { event.preventDefault(); this.closeSearch(); return; }
    if (typing || dialogOpen || !this.ready || this.search.open) return;
    const action = resolveReaderKey(event);
    if (!action) return;
    event.preventDefault();
    if (action.type === "chapter") void this.setChapter(this.chapterIdx + action.delta);
    else if (action.type === "page") this.mode === "paginated" ? this.goToPage(this.pageIdx + action.delta) : this.scrollByViewport(action.delta);
    else if (action.type === "scroll" && this.mode === "continuous") window.scrollBy({ top: 64 * action.delta, behavior: "instant" });
    else if (action.type === "screen") this.scrollByViewport(action.delta);
    else if (action.type === "boundary") this.scrollToBoundary(action.to);
    else if (action.type === "focus") this.toggleFocusMode();
    else if (action.type === "mode") void this.setMode(this.mode === "paginated" ? "continuous" : "paginated");
  }

  scrollByViewport(direction) {
    if (this.mode === "paginated") return this.goToPage(this.pageIdx + direction);
    return window.scrollBy({ top: Math.round(window.innerHeight * 0.85) * direction, behavior: "instant" });
  }

  scrollToBoundary(where) {
    if (this.mode === "paginated") return this.goToPage(where === "start" ? 0 : this.pageCount - 1);
    const top = where === "start" ? 0 : this.prose.getBoundingClientRect().top + window.scrollY + this.session.contentHeight;
    return window.scrollTo({ top: Math.max(0, Math.round(top)), left: 0, behavior: "instant" });
  }

  toggleFocusMode() {
    this.shell.classList.toggle("novel-reader--focus");
    return this.shell.classList.contains("novel-reader--focus"); }

  async attachCache() {
    if (this.opts.cache !== undefined) {
      this.cache = this.opts.cache;
      this.wireHostCacheProgress();
      return;
    }
    if (!this.accountId || typeof TextCache !== "function") return;
    try {
      this.cache = new TextCache({ autoPrefetch: this.opts.autoPrefetch, sendProgress: (workId, payload) => this.putProgress(payload, workId) });
      this.ownsCache = true;
    } catch (error) {
      console.info("[novel] text cache unavailable:", error?.message ?? error);
      this.cache = null;
    }
  }

  wireHostCacheProgress() {
    const cache = this.cache;
    if (!cache || typeof cache.flushProgressQueue !== "function") return;
    if (typeof cache._sendProgressFn === "function" || typeof cache._sendProgress === "function") return;
    const send = (workId, payload) => this.putProgress(payload, workId ?? this.opts.workId);
    cache._sendProgressFn = send;
  }

  async requestJson(path) {
    if (!this.opts.fetch) throw new Error("fetch is unavailable");
    const response = await this.opts.fetch(`${this.apiBase}${path}`, { headers: { Accept: "application/json" }, credentials: "same-origin", signal: this.opts.signal ?? undefined });
    if (!response || response.ok === false) throw new Error(`HTTP ${response?.status ?? "error"}`);
    return response.json();
  }

  async loadWork() {
    if (this.work) { await this.cacheWorkMetadata(); return this.work; }
    if (this.cache && this.accountId) {
      try {
        const cached = await this.cache.getWorkMetadata({ accountId: this.accountId, workId: this.opts.workId });
        if (cached?.metadata) { this.work = cached.metadata; this.source = "cache-offline"; return this.work; }
      } catch { /* cache miss */ }
    }
    const payload = await this.requestJson(`/works/${encodeURIComponent(this.opts.workId)}`);
    this.work = payload?.work ?? payload?.data ?? payload;
    await this.cacheWorkMetadata();
    return this.work;
  }

  async cacheWorkMetadata() {
    if (!this.cache || !this.accountId || !this.work) return;
    try { await this.cache.putWorkMetadata({ accountId: this.accountId, workId: this.opts.workId, metadata: this.work }); } catch { /* best effort */ }
    try { await this.cache.putToc({ accountId: this.accountId, workId: this.opts.workId, toc: this.work.chapters ?? [] }); } catch { /* best effort */ }
  }

  async fetchChapterBody(chapterIdx) {
    if (!this.opts.fetch) throw new Error("fetch is unavailable");
    const response = await this.opts.fetch(`${this.apiBase}/works/${encodeURIComponent(this.opts.workId)}/chapters/${chapterIdx}`, {
      headers: { Accept: "text/html, application/json;q=0.9" }, credentials: "same-origin", signal: this.opts.signal ?? undefined,
    });
    if (!response || response.ok === false) throw new Error(`HTTP ${response?.status ?? "error"}`);
    const raw = await response.text();
    if (!/json/i.test(response.headers?.get?.("content-type") ?? "") && !/^\s*[[{]/.test(raw)) return raw;
    try {
      const parsed = JSON.parse(raw);
      const payload = parsed?.chapter ?? parsed?.data ?? parsed;
      const html = payload?.html ?? payload?.body ?? payload?.content
        ?? parsed?.html ?? parsed?.body ?? parsed?.content;
      return typeof html === "string" ? html : raw;
    } catch { return raw; }
  }

  async fetchChapter(chapterIdx) {
    if (this.cache && this.accountId) {
      try {
        // TextCache.getChapter(options) owns its fetch; abort signals are handled by
        // the reader's `disposed`/`signal` checks after the await (T5.1 API is single-arg).
        const result = await this.cache.getChapter({
          accountId: this.accountId, workId: this.opts.workId, chapterIdx, renderPipeline: "text",
          format: this.work?.format ?? undefined, chapterCount: this.chapterCount(), prefetchNext: true,
        });
        if (result?.body) return { body: result.body, source: result.source ?? "network", offline: Boolean(result.offline) };
      } catch (error) {
        // An uncached chapter while offline must keep the dedicated message; falling
        // through to the network fetch would replace it with a generic error.
        if (error instanceof TextCacheOfflineError) throw error;
        console.info("[novel] text cache fallback:", error?.message ?? error);
      }
    }
    return { body: await this.fetchChapterBody(chapterIdx), source: "network-uncached", offline: false };
  }

  chapterCount() { return chapterCountOf(this.work); }

  chapterMeta(chapterIdx = this.chapterIdx) { return chapterMetaOf(this.work, chapterIdx); }

  async loadChapter(chapterIdx, { restore = false } = {}) {
    this.chapterIdx = clamp(Math.floor(chapterIdx), 1, this.chapterCount());
    this.setStatus(`Loading chapter ${this.chapterIdx}…`);
    const result = await this.fetchChapter(this.chapterIdx);
    if (this.disposed) return;
    this.html = result.body;
    this.source = result.source;
    this.offline = result.offline || !this.opts.isOnline();
    this.chapter = tokenizeChapter(this.engine, this.chapterIdx, this.html);
    this.pageIdx = 0;
    this.renderProse();
    this.applySessionMetrics();
    if (this.backend === "wasm") this.session.loadChapter(this.chapterIdx, this.html);
    this.pendingRestore = restore ? progressAnchorOf(this.opts.progress) : null;
    this.updateChrome();
    this.closeSearch();
    this.onChapter?.(this.chapterIdx);
    this.setStatus(this.offline ? "Showing cached chapter — you are offline." : "");
  }

  renderProse() {
    clearNode(this.prose);
    this.wrappers = [];
    this.blockNodes = [];
    const html = this.html;
    const offsets = [];
    for (const block of this.chapter.blocks) offsets.push(block.html_start, block.html_end);
    const units = byteOffsetsToUnits(html, offsets);
    let cursor = 0;
    for (const block of this.chapter.blocks) {
      const start = units.get(block.html_start) ?? 0;
      const end = Math.max(start, units.get(block.html_end) ?? html.length);
      if (start > cursor) this.prose.append(this.gapNode(html.slice(cursor, start)));
      const node = element("div", { class: "novel-block", dataset: { blockIdx: block.block_idx, blockTag: block.tag }, html: html.slice(start, end) });
      this.prose.append(node);
      this.wrappers.push(node);
      this.blockNodes[block.block_idx] = node;
      block.node = node;
      cursor = Math.max(cursor, end);
    }
    if (cursor < html.length) this.prose.append(this.gapNode(html.slice(cursor)));
    if (this.wrappers.length === 0) this.prose.append(this.gapNode(html));
    if (this.backend !== "wasm") this.syncFallbackText();
  }

  gapNode(html) {
    return element("div", { class: "novel-block novel-block--gap", html });
  }

  syncFallbackText() {
    const encoder = new TextEncoder();
    let cumulative = 0;
    let total = 0;
    for (const block of this.chapter.blocks) {
      const text = block.node?.textContent ?? "";
      block.text = text;
      block.text_bytes = encoder.encode(text).length;
      block.chars = [...text].length;
      total += block.chars;
    }
    for (const block of this.chapter.blocks) {
      block.pct = total > 0 ? cumulative / total : 0;
      cumulative += block.chars;
    }
    this.chapter.total_chars = total;
    this.session.setMetrics(...this.metricsArgs());
    if (typeof this.session.setBlocks === "function") this.session.setBlocks(this.chapter.blocks);
    else this.session.loadChapter(this.chapterIdx, this.html);
  }

  metricsArgs() {
    const fontPx = Number.parseFloat(getComputedStyle(this.prose).fontSize) || this.typography.font_size;
    const viewportHeight = this.mode === "paginated" ? Math.max(240, this.stage.clientHeight) : Math.max(240, window.innerHeight);
    return [viewportHeight, Math.max(160, this.prose.clientWidth || 720), fontPx, this.typography.line_height, this.typography.measure, 1];
  }

  applySessionMetrics() {
    this.session?.setMetrics(...this.metricsArgs());
  }

  async measure() {
    await this.whenFontsReady();
    await nextFrame();
    await nextFrame();
    if (this.disposed) return;
    this.applySessionMetrics();
    const flat = new Float64Array(this.chapter.blocks.length * 2);
    for (let index = 0; index < this.chapter.blocks.length; index += 1) {
      const node = this.blockNodes[index];
      flat[index * 2] = node ? node.offsetTop : 0;
      flat[index * 2 + 1] = node ? node.offsetHeight : 0;
    }
    this.measured = Boolean(this.session.setMeasuredGeometry(flat));
    this.pageCount = this.session.pageCount;
    if (this.mode === "paginated") this.goToPage(Math.min(this.pageIdx, this.pageCount - 1), { save: false });
    this.updateHud();
  }

  async whenFontsReady() {
    if (typeof document.fonts?.ready?.then !== "function") return;
    await Promise.race([document.fonts.ready, new Promise((resolve) => setTimeout(resolve, TIMINGS.fonts))]);
  }

  readingOffset() {
    return Math.round(Math.min(120, Math.max(12, window.innerHeight * 0.12)));
  }

  readingContentY() {
    return Math.max(0, window.scrollY + this.readingOffset() - (this.prose.getBoundingClientRect().top + window.scrollY));
  }

  currentAnchor() {
    if (!this.session || !this.chapter || this.chapter.blocks.length === 0) return null;
    try {
      if (this.mode === "paginated") {
        const anchor = this.session.pageAnchor(this.pageIdx);
        if (anchor) return { block_idx: anchor.blockIdx, char_offset: anchor.charOffset, pct: anchor.pct };
        return null;
      }
      const position = this.session.positionAt(this.readingContentY());
      if (position) return { block_idx: position.blockIdx, char_offset: position.charOffset, pct: position.pct };
    } catch { /* fall through */ }
    return { block_idx: 0, char_offset: 0, pct: 0 };
  }

  restoreAnchor(anchor) {
    if (!anchor) return null;
    const resolved = this.session.resolve(anchor.block_idx, anchor.char_offset, anchor.pct);
    if (this.mode === "paginated") { this.goToPage(resolved.pageIdx, { save: false }); return resolved; }
    const node = this.blockNodes[resolved.blockIdx];
    let top = null;
    if (node) {
      if (resolved.charOffset > 0) {
        const unit = utf8ByteToUnit(this.chapter.blocks[resolved.blockIdx].text, resolved.charOffset);
        const rect = rangeBetween(node, unit, unit).getBoundingClientRect();
        if (rect && (rect.height > 0 || rect.width > 0)) top = rect.top + window.scrollY;
      }
      if (top === null) top = node.getBoundingClientRect().top + window.scrollY;
    }
    if (top === null) top = this.prose.getBoundingClientRect().top + window.scrollY + resolved.contentY;
    window.scrollTo({ top: Math.max(0, Math.round(top - this.readingOffset())), left: 0, behavior: "instant" });
    return resolved;
  }

  scrollToAnchor(anchor) { return this.restoreAnchor(anchor); }

  async refreshLayout() {
    if (this.disposed || !this.ready) return;
    const anchor = this.currentAnchor();
    this.restoring = true;
    try {
      this.applySessionMetrics();
      await this.measure();
      if (anchor) this.restoreAnchor(anchor);
    } finally {
      requestAnimationFrame(() => { this.restoring = false; });
    }
  }

  goToPage(page, { save = true } = {}) {
    if (this.mode !== "paginated") return this.pageIdx;
    this.pageIdx = clamp(Math.floor(Number(page) || 0), 0, Math.max(0, this.pageCount - 1));
    this.prose.style.transform = `translate3d(0, ${-this.session.pageTop(this.pageIdx)}px, 0)`;
    this.updateHud();
    if (save) this.queueProgress();
    return this.pageIdx;
  }

  async setMode(mode) {
    if (!NOVEL_MODES.includes(mode) || mode === this.mode) return this.mode;
    const anchor = this.currentAnchor();
    this.mode = mode;
    this.shell.dataset.mode = mode;
    this.stage.classList.toggle("novel-stage--paged", mode === "paginated");
    if (mode === "continuous") this.prose.style.transform = "";
    await nextFrame();
    this.applySessionMetrics();
    await this.measure();
    if (anchor) this.restoreAnchor(anchor);
    else if (mode === "paginated") this.goToPage(0, { save: false });
    this.queueProgress();
    this.updateHud();
    return this.mode;
  }

  isCompleted() {
    if (this.chapterIdx < this.chapterCount()) return false;
    if (this.mode === "paginated") return this.pageIdx >= this.pageCount - 1;
    return this.readingContentY() + window.innerHeight >= this.session.contentHeight - 8;
  }

  currentPayload() {
    const anchor = this.currentAnchor();
    if (!anchor) return null;
    return {
      chapter_idx: this.chapterIdx,
      page_idx: this.mode === "paginated" ? this.pageIdx : 0,
      block_idx: anchor.block_idx,
      char_offset: anchor.char_offset,
      pct: Math.round(clamp(anchor.pct, 0, 1) * 1e6) / 1e6,
      completed: this.isCompleted(),
      updated_at: Date.now(),
    };
  }

  queueProgress() {
    if (!this.ready || this.restoring || this.disposed) return;
    clearTimeout(this.timers.progress);
    this.timers.progress = setTimeout(() => { this.timers.progress = 0; void this.saveProgress(); }, TIMINGS.progress);
  }

  async saveProgress() {
    const payload = this.currentPayload();
    if (!payload) return;
    this.lastPayload = payload;
    this.onProgress?.(payload);
    try {
      await this.putProgress(payload);
      this.setStatus("");
    } catch (error) {
      if (this.cache && this.accountId) {
        try {
          await this.cache.enqueueProgress({ accountId: this.accountId, workId: this.opts.workId, payload });
          this.setStatus("Offline — reading progress queued locally.");
          return;
        } catch { /* fall through */ }
      }
      console.info("[novel] progress save failed:", error?.message ?? error);
      this.setStatus("Reading progress could not be saved.", { error: true });
    }
  }

  flushBeacon() {
    const payload = this.currentPayload() ?? this.lastPayload;
    if (!payload) return;
    this.lastPayload = payload;
    this.onProgress?.(payload);
    this.sendBeacon(payload);
  }

  async putProgress(payload, workId = this.opts.workId) {
    if (!this.opts.fetch) throw new Error("fetch is unavailable");
    const headers = { "Content-Type": "application/json", Accept: "application/json" };
    if (this.opts.csrfToken) headers[CSRF_HEADER] = this.opts.csrfToken;
    const response = await this.opts.fetch(`${this.apiBase}/progress/${encodeURIComponent(workId)}`, {
      method: "PUT", headers, body: JSON.stringify(payload), credentials: "same-origin", keepalive: true,
    });
    if (!response || response.ok === false) throw new Error(`progress HTTP ${response?.status ?? "error"}`);
    return response;
  }

  sendBeacon(payload) {
    if (!payload) return;
    const token = this.opts.csrfToken;
    // `navigator.sendBeacon` cannot set headers: the server's CSRF guard reads the
    // `?csrf_token=` query parameter for this POST. The keepalive-fetch fallback
    // below carries `X-Luthesca-CSRF` instead, so the JSON body stays clean.
    const query = token ? `?csrf_token=${encodeURIComponent(token)}` : "";
    const url = `${this.apiBase}/progress/${encodeURIComponent(this.opts.workId)}${query}`;
    const body = JSON.stringify(payload);
    try {
      if (typeof navigator !== "undefined" && typeof navigator.sendBeacon === "function"
        && navigator.sendBeacon(url, new Blob([body], { type: "application/json" }))) return;
    } catch { /* fall through */ }
    try {
      const headers = { "Content-Type": "application/json" };
      if (this.opts.csrfToken) headers[CSRF_HEADER] = this.opts.csrfToken;
      void this.opts.fetch?.(url, { method: "PUT", headers, body, credentials: "same-origin", keepalive: true });
    } catch { /* best effort on unload */ }
  }

  openSearch() {
    this.searchRefs.form.hidden = false;
    this.search.open = true;
    this.searchRefs.input.focus();
    this.searchRefs.input.select();
    this.setStatus("Type to search this chapter; Enter jumps to the next match, Escape closes.");
  }

  closeSearch() {
    if (!this.searchRefs) return;
    this.searchRefs.form.hidden = true;
    this.search.open = false;
    this.search.query = "";
    this.search.hits = [];
    this.search.index = -1;
    this.searchRefs.input.value = "";
    this.searchRefs.count.textContent = "0/0";
    this.clearHighlights();
    this.setStatus("");
  }

  scheduleSearch() {
    clearTimeout(this.timers.search);
    this.timers.search = setTimeout(() => { this.timers.search = 0; this.runSearch(this.searchRefs.input.value); }, TIMINGS.search);
  }

  runSearch(query) {
    this.search.query = String(query ?? "");
    this.search.hits = [];
    this.search.index = -1;
    if (!this.search.query.trim() || !this.session) { this.updateSearchCount(); this.clearHighlights(); return 0; }
    const hits = this.session.search(this.search.query, this.opts.searchLimit);
    this.search.hits = Array.isArray(hits) ? [...hits] : [];
    this.search.index = this.search.hits.length > 0 ? 0 : -1;
    this.updateSearchCount();
    this.applyHighlights(); if (this.search.index >= 0) this.jumpToHit(this.search.hits[this.search.index]);
    return this.search.hits.length;
  }

  updateSearchCount() {
    const total = this.search.hits.length;
    this.searchRefs.count.textContent = `${total === 0 ? 0 : this.search.index + 1}/${total}`;
  }

  jumpMatch(delta) {
    const total = this.search.hits.length;
    if (total === 0) return;
    this.search.index = (this.search.index + delta + total) % total;
    this.updateSearchCount();
    this.applyHighlights();
    this.jumpToHit(this.search.hits[this.search.index]);
  }

  jumpToHit(hit) {
    if (!hit) return;
    if (this.mode === "paginated") {
      const resolved = this.session.resolve(hit.blockIdx, hit.byteStart, hit.pct ?? 0);
      this.goToPage(resolved.pageIdx, { save: false });
      return;
    }
    const range = this.rangeForHit(hit);
    if (!range) return;
    const top = range.getBoundingClientRect().top + window.scrollY - this.readingOffset();
    window.scrollTo({ top: Math.max(0, Math.round(top)), left: 0, behavior: "instant" });
  }

  rangeForHit(hit) {
    const block = this.chapter?.blocks?.[hit.blockIdx];
    const node = this.blockNodes[hit.blockIdx];
    if (!block || !node) return null;
    const from = this.backend === "wasm" ? scalarToUnit(block.text, hit.charStart) : hit.charStart;
    const to = Math.max(from, this.backend === "wasm" ? scalarToUnit(block.text, hit.charEnd) : hit.charEnd);
    return rangeBetween(node, from, to);
  }

  applyHighlights() {
    const registry = globalThis.CSS?.highlights;
    if (!registry || typeof globalThis.Highlight !== "function") return;
    const ranges = this.search.hits.map((hit) => this.rangeForHit(hit)).filter(Boolean);
    const current = this.search.index >= 0 ? this.rangeForHit(this.search.hits[this.search.index]) : null;
    applySearchHighlights(registry, ranges, current);
  }

  clearHighlights() { clearSearchHighlights(globalThis.CSS?.highlights); }

  /* ---------------------------- preferences ----------------------------- */
  applyTypography() {
    if (!this.shell) return;
    applyReadingSurface(this.shell, this.typography);
    syncSettingsControls(this.settingsRefs, this.typography);
  }

  setReadingPreset(preset) {
    if (!READING_PRESETS.some((entry) => entry.value === preset)) return this.typography.preset;
    this.typography.preset = preset;
    this.applyTypography();
    this.persistPrefs();
    return preset;
  }

  setTypography(patch = {}, { persist = true } = {}) {
    if (patch.preset && READING_PRESETS.some((entry) => entry.value === patch.preset)) this.typography.preset = patch.preset;
    if (patch.font_family && READING_FAMILIES.some((entry) => entry.value === patch.font_family)) this.typography.font_family = patch.font_family;
    for (const key of ["font_size", "line_height", "measure"]) {
      if (patch[key] !== undefined) this.typography[key] = clamp(Number(patch[key]), ...TYPOGRAPHY_LIMITS[key]);
    }
    this.applyTypography();
    if (this.ready && !this.disposed) { clearTimeout(this.timers.resize); this.timers.resize = setTimeout(() => { this.timers.resize = 0; void this.refreshLayout(); }, TIMINGS.resize); }
    if (persist) this.persistPrefs();
    return { ...this.typography };
  }

  persistPrefs() {
    clearTimeout(this.timers.prefs);
    this.timers.prefs = setTimeout(() => { this.timers.prefs = 0; void this.patchPrefs(); }, TIMINGS.prefs);
  }

  async patchPrefs() {
    if (!this.opts.fetch) return;
    const reader = {
      preset: this.typography.preset, font_family: this.typography.font_family,
      font_size: this.typography.font_size, line_height: this.typography.line_height, measure: this.typography.measure,
    };
    const body = { reading_preset: this.typography.preset, reader };
    const headers = { "Content-Type": "application/json", Accept: "application/json" };
    if (this.opts.csrfToken) headers[CSRF_HEADER] = this.opts.csrfToken;
    try {
      const response = await this.opts.fetch(`${this.apiBase}/prefs`, { method: "PATCH", headers, body: JSON.stringify(body), credentials: "same-origin" });
      if (response && response.ok === false) throw new Error(`HTTP ${response.status}`);
      this.onPrefs?.(body);
    } catch (error) {
      console.info("[novel] preferences were not saved:", error?.message ?? error);
    }
  }

  openSettings() { if (!this.settingsRefs.dialog.open) this.settingsRefs.dialog.showModal(); }

  openToc() {
    this.tocRefs.render(Array.isArray(this.work?.chapters) ? this.work.chapters : [], this.chapterIdx);
    if (!this.tocRefs.dialog.open) this.tocRefs.dialog.showModal();
  }

  async setChapter(chapterIdx) {
    const index = resolveChapterTarget(this.work, chapterIdx, chapterIdx < this.chapterIdx ? -1 : 1);
    if (index === null || index === this.chapterIdx) return this.chapterIdx;
    const previous = this.currentPayload();
    if (previous && !this.restoring) { this.lastPayload = previous; this.sendBeacon(previous); }
    window.scrollTo({ top: 0, behavior: "instant" });
    this.prose.style.transform = "";
    this.pageIdx = 0;
    await this.loadChapter(index, { restore: false });
    await this.measure();
    this.updateHud(); this.queueProgress();
    return this.chapterIdx;
  }

  updateChrome() {
    const meta = this.chapterMeta();
    const navigation = chapterNavigation(this.work, this.chapterIdx);
    syncHeader(this.chromeRefs, {
      title: this.work?.title ?? this.opts.workId, chapterIdx: this.chapterIdx,
      chapterCount: this.chapterCount(), chapterTitle: meta?.title ?? `Chapter ${this.chapterIdx}`,
      previousChapterIdx: navigation.previous, nextChapterIdx: navigation.next,
    });
    this.shell.dataset.chapter = String(this.chapterIdx);
  }

  updateHud() {
    if (!this.hudRefs) return;
    this.pageCount = this.session?.pageCount ?? this.pageCount ?? 1;
    syncHud(this.hudRefs, { mode: this.mode, pageIdx: this.pageIdx, pageCount: this.pageCount, pct: clamp(this.currentAnchor()?.pct ?? 0, 0, 1) });
    this.shell.dataset.page = String(this.pageIdx + 1);
  }

  setStatus(message, { error = false } = {}) {
    if (!this.status) return;
    this.status.textContent = message ?? "";
    this.status.classList.toggle("novel-status--error", Boolean(error));
    this.onStatus?.(message ?? "", { error: Boolean(error) });
  }

  errorText(error) {
    if (error instanceof TextCacheOfflineError || error?.name === "TextCacheOfflineError") return "This chapter is not cached yet and you are offline.";
    if (error?.status === 404) return "This chapter does not exist.";
    if (error?.status === 403) return "You do not have access to this library.";
    return error?.message ?? "The chapter could not be loaded.";
  }

  handle() {
    return createReaderHandle(this);
  }
}
export async function mountNovelReader(options) {
  const reader = new NovelReader(options);
  await reader.mount();
  return reader.handle();
}
export default mountNovelReader;
