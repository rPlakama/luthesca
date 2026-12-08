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
  DEFAULT_TYPOGRAPHY, NOVEL_MODES, READING_FAMILIES, READING_PRESETS,
  TEXT_CACHE_AUTO_PREFETCH, TIMINGS, TYPOGRAPHY_LIMITS, chapterCountOf, chapterMetaOf, chapterNavigation,
  clamp, debounceFrame, nextFrame, normalizeOptions, progressAnchorOf,
  resolveChapterTarget, resolveOpeningChapter, typographyFromPrefs, workProgression,
} from "./reader_novel_config.js";
import { createSession, loadNovelEngine, rangeBetween, utf8ByteToUnit } from "./reader_novel_engine.js";
import {
  loadReaderChapter, loadReaderWork, requestReaderJson,
} from "./reader_novel_source.js";
import { measurePageGeometry, measureReadingBand } from "./reader_novel_measure.js";
import { attachPointerPager, pinStageToBand, setPagedDocument } from "./reader_novel_pager.js";
import {
  closeReaderSearch, clearReaderHighlights, jumpReaderMatch, openReaderSearch, runReaderSearch,
  scheduleReaderSearch,
} from "./reader_novel_search.js";
import {
  applyReaderTypography, persistReaderPrefs, setReaderPreset, setReaderTypography,
} from "./reader_novel_prefs.js";
import {
  flushReaderBeacon, putReaderProgress, queueReaderProgress, saveReaderProgress, sendReaderBeacon,
} from "./reader_novel_progress.js";
import {
  claimReaderShortcut, clearNode, createChapterNav,
  createHud, createReaderHandle, createSearchBar, createSettingsDialog, createTocDialog, element,
  resolveReaderKey, syncHeader, syncHud,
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
    this.clip = null;
    this.pageHeight = 0;
    this.pageBand = null;
    this.pageMapped = false;
    this.pageGeometry = null;
    this.lastSavedKey = "";
    this.detachPager = null;
    this.lastWheelAt = 0;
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
    if (this.mode === "paginated") this.applyPageWindow();
    await this.measure();
    if (this.disposed) return;
    const deepLink = this.opts.initialAnchor;
    if (deepLink) {
      this.restoring = true;
      this.restoreExactAnchor(deepLink);
      requestAnimationFrame(() => { this.restoring = false; this.queueProgress(); });
      this.ready = true;
      if (this.mode === "paginated") this.pinPagedScroll();
      this.updateHud();
      return;
    }
    const anchor = this.pendingRestore;
    this.pendingRestore = null;
    if (anchor && this.progressBelongsToChapter()) {
      this.restoring = true;
      this.restoreAnchor(anchor);
      requestAnimationFrame(() => { this.restoring = false; this.queueProgress(); });
    }
    this.ready = true;
    if (this.mode === "paginated") this.pinPagedScroll();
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
    try { this.detachPager?.(); } catch { /* already detached */ }
    this.detachPager = null;
    this.unpinPagedScroll();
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
    this.clip = element("div", { class: "novel-page-clip" }, this.prose);
    this.stage = element("div", { class: `novel-stage${this.mode === "paginated" ? " novel-stage--paged" : ""}` }, this.clip);
    this.shell.classList.toggle("novel-reader--paged", this.mode === "paginated");
    this.hudRefs = createHud({
      onModeToggle: () => void this.setMode(this.mode === "paginated" ? "continuous" : "paginated"),
      onPrevPage: () => this.turnPage(-1),
      onNextPage: () => this.turnPage(1),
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
    this.onScroll = debounceFrame(() => {
      this.reconcilePagedScroll();
      this.updateHud();
      this.queueProgress();
    });
    this.listen(window, "scroll", this.onScroll, { passive: true });
    this.listen(this.stage, "wheel", (event) => this.onPageWheel(event), { passive: false });
    this.listen(window, "resize", () => this.scheduleRelayout());
    if (window.visualViewport) this.listen(window.visualViewport, "resize", () => this.scheduleRelayout());
    this.listen(this.prose, "load", () => this.scheduleRelayout(), { capture: true });
    this.listen(window, "pageshow", (event) => { if (event.persisted) this.scheduleRelayout(); });
    this.listen(document, "keydown", (event) => this.onKeyDown(event));
    this.listen(document, "keydown", (event) => { if (claimReaderShortcut(event, { ready: this.ready, dialogOpen: Boolean(this.settingsRefs?.dialog.open || this.tocRefs?.dialog.open) })) this.openSearch(); }, { capture: true });
    this.listen(document, "visibilitychange", () => { if (document.visibilityState === "hidden") this.flushBeacon(); });
    this.listen(window, "pagehide", () => this.flushBeacon());
    this.detachPager = attachPointerPager({
      surface: this.stage,
      isActive: () => this.ready && !this.disposed && this.mode === "paginated",
      onTurn: (delta) => this.turnPage(delta),
      onCenterTap: () => this.toggleFocusMode(),
    });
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
    else if (action.type === "page") this.mode === "paginated" ? this.turnPage(action.delta) : this.scrollByViewport(action.delta);
    else if (action.type === "scroll" && this.mode === "continuous") window.scrollBy({ top: 64 * action.delta, behavior: "instant" });
    else if (action.type === "screen") this.scrollByViewport(action.delta);
    else if (action.type === "boundary") this.scrollToBoundary(action.to);
    else if (action.type === "focus") this.toggleFocusMode();
    else if (action.type === "mode") void this.setMode(this.mode === "paginated" ? "continuous" : "paginated");
  }

  scrollByViewport(direction) {
    if (this.mode === "paginated") return this.turnPage(direction);
    return window.scrollBy({ top: Math.round(window.innerHeight * 0.85) * direction, behavior: "instant" });
  }

  scrollToBoundary(where) {
    if (this.mode === "paginated") return this.goToPage(where === "start" ? 0 : this.pageCount - 1);
    const top = where === "start" ? 0 : this.prose.getBoundingClientRect().top + window.scrollY + this.session.contentHeight;
    return window.scrollTo({ top: Math.max(0, Math.round(top)), left: 0, behavior: "instant" });
  }

  toggleFocusMode() {
    this.shell.classList.toggle("novel-reader--focus");
    if (this.ready && !this.disposed) this.scheduleRelayout();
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

  chapterCount() { return chapterCountOf(this.work); }

  chapterMeta(chapterIdx = this.chapterIdx) { return chapterMetaOf(this.work, chapterIdx); }

  requestJson(path) { return requestReaderJson(this, path); }

  loadWork() { return loadReaderWork(this); }

  async loadChapter(chapterIdx, options = {}) { return loadReaderChapter(this, chapterIdx, options); }

  metricsArgs() {
    const fontPx = Number.parseFloat(getComputedStyle(this.prose).fontSize) || this.typography.font_size;
    const viewportHeight = this.mode === "paginated"
      ? Math.max(240, Math.round(this.pageHeight || this.stage.clientHeight || window.innerHeight))
      : Math.max(240, window.innerHeight);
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
    if (this.mode === "paginated") this.applyPageWindow();
    this.applySessionMetrics();
    const flat = new Float64Array(this.chapter.blocks.length * 2);
    for (let index = 0; index < this.chapter.blocks.length; index += 1) {
      const node = this.blockNodes[index];
      flat[index * 2] = node ? node.offsetTop : 0;
      flat[index * 2 + 1] = node ? node.offsetHeight : 0;
    }
    this.measured = Boolean(this.session.setMeasuredGeometry(flat));
    if (this.mode === "paginated") this.measurePageMap();
    this.pageCount = this.session.pageCount;
    if (this.mode === "paginated") this.goToPage(Math.min(this.pageIdx, this.pageCount - 1), { save: false });
    this.updateHud();
  }

  /** Measures the line/atomic geometry and installs the line-snapped map. */
  measurePageMap() {
    if (!this.clip || !this.prose) return;
    const previousTransform = this.prose.style.transform;
    const previousClipHeight = this.clip.style.height;
    this.prose.style.transform = "translate3d(0, 0, 0)";
    this.clip.style.height = "auto";
    try {
      const geometry = measurePageGeometry({
        prose: this.prose,
        blockNodes: this.blockNodes,
        blocks: this.chapter?.blocks ?? [],
      });
      this.pageGeometry = geometry;
      this.pageMapped = Boolean(this.session.setPageGeometry(geometry.lines, geometry.atomics, geometry.contentHeight));
    } catch (error) {
      this.pageMapped = false;
      console.info("[novel] line pagination unavailable, using block fallback:", error?.message ?? error);
    } finally {
      this.prose.style.transform = previousTransform;
      this.clip.style.height = previousClipHeight;
    }
  }

  /** Measures the visible reading band and applies the page-window height. */
  applyPageWindow() {
    const band = measureReadingBand({ shell: this.shell });
    this.pageBand = band;
    this.pageHeight = band.pageHeight;
    this.shell.style.setProperty("--novel-page-height", `${band.pageHeight}px`);
    return band;
  }

  /** Locks document scroll and parks the page window under the sticky appbar. */
  pinPagedScroll({ force = false } = {}) {
    if (this.mode !== "paginated" || !this.stage || !this.ready) return 0;
    const band = this.pageBand ?? this.applyPageWindow();
    setPagedDocument(document, true);
    const pinned = pinStageToBand({ stage: this.stage, targetTop: band.stageTopTarget });
    if (force) this.queueProgress();
    return pinned;
  }

  /** Releases document scroll ownership when leaving paginated mode. */
  unpinPagedScroll() {
    setPagedDocument(document, false);
  }

  /** Keeps the page window parked while the reader owns the document. */
  reconcilePagedScroll() {
    if (this.mode !== "paginated" || !this.ready || this.restoring || this.disposed) return;
    const band = this.pageBand ?? this.applyPageWindow();
    const rect = this.stage?.getBoundingClientRect();
    if (!rect) return;
    const expected = Math.max(0, Math.round(band.stageTopTarget));
    if (Math.abs(rect.top - expected) > 1.5) pinStageToBand({ stage: this.stage, targetTop: band.stageTopTarget });
  }

  /** Wheel page turns on the reading surface (desktop + trackpads). */
  onPageWheel(event) {
    if (this.mode !== "paginated" || !this.ready || this.disposed) return;
    if (this.settingsRefs?.dialog.open || this.tocRefs?.dialog.open || this.search.open) return;
    const delta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
    if (Math.abs(delta) < 8) return;
    event.preventDefault();
    event.stopPropagation();
    const now = Date.now();
    if (now - (this.lastWheelAt ?? 0) < 320) return;
    this.lastWheelAt = now;
    this.turnPage(delta > 0 ? 1 : -1);
  }

  /** Debounced relayout for resize/viewport/font/image/bfcache invalidations. */
  scheduleRelayout() {
    clearTimeout(this.timers.resize);
    this.timers.resize = setTimeout(() => { this.timers.resize = 0; void this.refreshLayout(); }, TIMINGS.resize);
  }

  /** Content-space y of an anchor's exact line (transform-invariant). */
  contentYForAnchor(blockIdx, charOffset) {
    const block = this.chapter?.blocks?.[blockIdx];
    const node = this.blockNodes[blockIdx];
    const proseTop = this.prose.getBoundingClientRect().top;
    if (!node) return 0;
    if (block?.text && charOffset > 0) {
      try {
        const unit = utf8ByteToUnit(block.text, charOffset);
        const rect = rangeBetween(node, unit, unit).getBoundingClientRect();
        if (rect && (rect.height > 0 || rect.width > 0)) return rect.top - proseTop;
      } catch { /* fall back to the block top */ }
    }
    return node.getBoundingClientRect().top - proseTop;
  }

  async whenFontsReady() {
    if (typeof document.fonts?.ready?.then !== "function") return;
    await Promise.race([document.fonts.ready, new Promise((resolve) => setTimeout(resolve, TIMINGS.fonts))]);
  }

  readingOffset() {
    const viewport = this.mode === "paginated"
      ? (this.pageBand?.viewportHeight ?? window.innerHeight)
      : window.innerHeight;
    return Math.round(Math.min(120, Math.max(12, viewport * 0.12)));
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
    if (this.mode === "paginated") {
      const contentY = this.contentYForAnchor(resolved.blockIdx, resolved.charOffset);
      const page = this.pageCount > 0 ? this.session.pageAt(contentY) : resolved.pageIdx;
      this.goToPage(page, { save: false });
      return resolved;
    }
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

  /** Restores an exact `(block, char)` anchor (shared links / annotations). */
  restoreExactAnchor({ blockIdx, charOffset } = {}) {
    const exact = this.session?.anchorAt(blockIdx ?? 0, charOffset ?? 0);
    if (!exact) return null;
    return this.restoreAnchor({ block_idx: exact.blockIdx, char_offset: exact.charOffset, pct: exact.pct });
  }

  async refreshLayout() {
    if (this.disposed || !this.ready) return;
    const anchor = this.currentAnchor();
    this.restoring = true;
    try {
      if (this.mode === "paginated") this.applyPageWindow();
      this.applySessionMetrics();
      await this.measure();
      if (anchor) this.restoreAnchor(anchor);
      if (this.mode === "paginated") this.pinPagedScroll();
    } finally {
      requestAnimationFrame(() => { this.restoring = false; });
    }
  }

  goToPage(page, { save = true } = {}) {
    if (this.mode !== "paginated") return this.pageIdx;
    this.pageIdx = clamp(Math.floor(Number(page) || 0), 0, Math.max(0, this.pageCount - 1));
    const start = this.session.pageTop(this.pageIdx);
    const end = this.session.pageEnd(this.pageIdx);
    this.prose.style.transform = `translate3d(0, ${-start}px, 0)`;
    if (this.clip) this.clip.style.height = `${Math.max(0, end - start)}px`;
    this.pinPagedScroll();
    this.updateHud();
    if (save) this.queueProgress();
    return this.pageIdx;
  }

  /**
   * Turns one page, crossing chapter boundaries in paginated mode. Returns the
   * (possibly unchanged) page index; chapter transitions are async.
   */
  turnPage(delta = 1) {
    if (this.mode !== "paginated") return this.scrollByViewport(delta);
    const target = this.pageIdx + delta;
    if (target >= 0 && target < this.pageCount) return this.goToPage(target);
    if (delta > 0) {
      if (this.chapterIdx < this.chapterCount()) {
        void this.setChapter(this.chapterIdx + 1, { position: "start" });
        return this.pageIdx;
      }
      this.setStatus("You have reached the end of this book.");
      return this.pageIdx;
    }
    if (this.chapterIdx > 1) {
      void this.setChapter(this.chapterIdx - 1, { position: "end" });
      return this.pageIdx;
    }
    this.setStatus("You are at the start of this book.");
    return this.pageIdx;
  }

  async setMode(mode, { persist = true } = {}) {
    if (!NOVEL_MODES.includes(mode) || mode === this.mode) return this.mode;
    const anchor = this.currentAnchor();
    const wasPaged = this.mode === "paginated";
    this.mode = mode;
    this.shell.dataset.mode = mode;
    this.shell.classList.toggle("novel-reader--paged", mode === "paginated");
    this.stage.classList.toggle("novel-stage--paged", mode === "paginated");
    this.prose.style.transform = "";
    if (this.clip) this.clip.style.height = "";
    if (wasPaged) this.unpinPagedScroll();
    if (mode === "paginated") this.applyPageWindow();
    await nextFrame();
    this.applySessionMetrics();
    await this.measure();
    if (mode === "paginated") {
      if (anchor) {
        const contentY = this.contentYForAnchor(anchor.block_idx, anchor.char_offset);
        this.goToPage(this.session.pageAt(contentY), { save: false });
      } else {
        this.goToPage(0, { save: false });
      }
      this.pinPagedScroll();
    } else if (anchor) {
      this.restoreAnchor(anchor);
    }
    this.queueProgress();
    this.updateHud();
    if (persist) this.persistPrefs();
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

  queueProgress() { return queueReaderProgress(this); }

  saveProgress() { return saveReaderProgress(this); }

  flushBeacon() { return flushReaderBeacon(this); }

  putProgress(payload, workId) { return putReaderProgress(this, payload, workId); }

  sendBeacon(payload) { return sendReaderBeacon(this, payload); }

  openSearch() { return openReaderSearch(this); }

  closeSearch() { return closeReaderSearch(this); }

  scheduleSearch() { return scheduleReaderSearch(this); }

  runSearch(query) { return runReaderSearch(this, query); }

  jumpMatch(delta) { return jumpReaderMatch(this, delta); }

  clearHighlights() { return clearReaderHighlights(this); }

  /* ---------------------------- preferences ----------------------------- */
  applyTypography() { return applyReaderTypography(this); }

  setReadingPreset(preset) { return setReaderPreset(this, preset); }

  setTypography(patch = {}, options = {}) { return setReaderTypography(this, patch, options); }

  persistPrefs() { return persistReaderPrefs(this); }

  openSettings() { if (!this.settingsRefs.dialog.open) this.settingsRefs.dialog.showModal(); }

  openToc() {
    this.tocRefs.render(Array.isArray(this.work?.chapters) ? this.work.chapters : [], this.chapterIdx);
    if (!this.tocRefs.dialog.open) this.tocRefs.dialog.showModal();
  }

  async setChapter(chapterIdx, { position = "start" } = {}) {
    const index = resolveChapterTarget(this.work, chapterIdx, chapterIdx < this.chapterIdx ? -1 : 1);
    if (index === null || index === this.chapterIdx) return this.chapterIdx;
    const previous = this.currentPayload();
    if (previous && !this.restoring) { this.lastPayload = previous; this.sendBeacon(previous); }
    if (this.mode !== "paginated") window.scrollTo({ top: 0, behavior: "instant" });
    this.prose.style.transform = "";
    if (this.clip) this.clip.style.height = "";
    this.pageIdx = 0;
    await this.loadChapter(index, { restore: false });
    await this.measure();
    if (this.mode === "paginated") {
      this.goToPage(position === "end" ? this.pageCount - 1 : 0, { save: false });
      this.pinPagedScroll();
    } else if (position === "end") {
      this.scrollToBoundary("end");
    }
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
    const anchor = this.currentAnchor();
    const chapterPct = clamp(anchor?.pct ?? 0, 0, 1);
    const workPct = workProgression(this.work?.chapters, this.chapterIdx, chapterPct);
    syncHud(this.hudRefs, { mode: this.mode, pageIdx: this.pageIdx, pageCount: this.pageCount, pct: workPct });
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
