/**
 * Luthesca — reflowable Novel / Book reader (T5.3, §A.1.7).
 *
 * Immersive `100dvh` reader supporting:
 *   - **Paginated** mode via native CSS Multi-Column (`column-width`,
 *     `column-gap`, `column-fill: auto`, optional 2-column spread on wide
 *     screens) with zero document scroll-fighting.
 *   - **Continuous** mode via an internal `overflow-y: auto` reading pane in
 *     the same `100dvh` shell (zero jump when toggling modes).
 *   - **Leaf-block content anchors** `(chapter_idx, block_idx, char_offset, pct)`
 *     captured and restored via exact DOM `Range` visibility sampling.
 *   - **Strict lifecycle state machine** (monotonic load/layout tokens,
 *     progress writes locked during loading/measuring/restoring) + write-ahead
 *     local progress snapshot reconciled by `updated_at` on open.
 *   - In-chapter `/` search, Reading Presets + typography (`PATCH /api/v1/prefs`),
 *     `TextCache` offline chapter caching/prefetch, and `sendBeacon` flush.
 */

import { TextCache, TextCacheOfflineError } from "./text_cache.js";
import {
  DEFAULT_TYPOGRAPHY, NOVEL_MODES, READING_FAMILIES, READING_PRESETS,
  TEXT_CACHE_AUTO_PREFETCH, TIMINGS, TYPOGRAPHY_LIMITS, chapterCountOf, chapterMetaOf, chapterNavigation,
  clamp, debounceFrame, lastReadableChapter, nextFrame, normalizeOptions, progressAnchorOf,
  resolveChapterTarget, resolveOpeningChapter, typographyFromPrefs, workProgression,
} from "./reader_novel_config.js";
import { createSession, loadNovelEngine } from "./reader_novel_engine.js";
import { detachChapterCss, loadReaderChapter, loadReaderWork, requestReaderJson } from "./reader_novel_source.js";
import { locateAnchorPosition, sampleVisibleAnchor, waitForImages } from "./reader_novel_measure.js";
import { measureReaderSurface } from "./reader_novel_canvas.js";
import { attachNovelLinkHandlers } from "./reader_novel_links.js";
import { attachNovelAnnotations } from "./reader_novel_annotations.js";
import {
  attachNovelEdgePull, hasAdjacentNovelTarget, setImmersiveDocument, stepAdjacentNovelTarget,
} from "./reader_novel_pager.js";
import {
  closeReaderSearch, clearReaderHighlights, jumpReaderMatch, openReaderSearch, runReaderSearch,
  scheduleReaderSearch,
} from "./reader_novel_search.js";
import {
  applyReaderTypography, flushReaderPrefs, persistReaderPrefs, setReaderPreset, setReaderTypography,
} from "./reader_novel_prefs.js";
import {
  flushReaderBeacon, putReaderProgress, queueReaderProgress, readLocalProgress,
  reconcileProgress, saveReaderProgress, sendReaderBeacon, writeLocalProgress,
} from "./reader_novel_progress.js";
import {
  claimReaderShortcut, clearNode, createHud, createReaderHandle,
  createSearchBar, createSettingsDialog, createTocDialog, createTopBar, element,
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
    this.neighbors = this.opts.neighbors;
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
    this.columnLayout = null;
    this.canvas = null;
    this.canvasCtx = null;
    this.canvasLayout = null;
    this.canvasActive = false;
    this.measured = false;
    this.phase = "booting";
    this.restoring = false;
    this.disposed = false;
    this.ready = false;
    this.loadSeq = 0;
    this.layoutSeq = 0;
    this.lastStageSize = { width: 0, height: 0 };
    this.effectiveProgress = reconcileProgress(
      this.opts.progress,
      readLocalProgress(this.accountId, this.opts.workId),
    );
    this.usedLocalSnapshot = Boolean(
      this.effectiveProgress && this.effectiveProgress !== this.opts.progress,
    );
    this.pendingRestore = progressAnchorOf(this.effectiveProgress);
    this.lastAnchor = null;
    this.pinnedAnchor = null;
    this.dirty = false;
    this.lastPayload = null;
    this.search = { open: false, query: "", hits: [], index: -1 };
    this.timers = { progress: 0, prefs: 0, search: 0, resize: 0, anchor: 0 };
    this.hotChapters = new Map();
    this.wrappers = [];
    this.blockNodes = [];
    this.clip = null;
    this.lastSavedKey = "";
    this.edgePull = null;
    this.resizeObserver = null;
    this.lastWheelAt = 0;
    this.onChapter = this.opts.onChapter; this.onProgress = this.opts.onProgress;
    this.onPrefs = this.opts.onPrefs; this.onStatus = this.opts.onStatus;
    this.listeners = [];
  }

  async mount() {
    const seq = ++this.loadSeq;
    this.phase = "loading";
    this.engine = await loadNovelEngine({ engine: this.opts.engine, wasmUrl: this.opts.wasmUrl });
    if (this.isStaleLoad(seq)) return;
    this.backend = this.engine.backend;
    this.session = createSession(this.engine);
    this.buildDom();
    setImmersiveDocument(document, true);
    this.applyTypography();
    this.bindEvents();
    this.disposeLinks = attachNovelLinkHandlers(this);
    this.annotationsHandle = attachNovelAnnotations(this);
    await this.attachCache();
    if (this.isStaleLoad(seq)) return;
    try {
      await this.loadWork();
      if (this.isStaleLoad(seq)) return;
      if (this.opts.initialPosition === "end") {
        this.chapterIdx = lastReadableChapter(this.work) ?? this.chapterCount();
      } else {
        const openingTarget = this.resolveInitialChapter();
        this.chapterIdx = resolveOpeningChapter(this.work, openingTarget, this.effectiveProgress);
      }
      await this.loadChapter(this.chapterIdx, { restore: true });
    } catch (error) {
      this.setStatus(this.errorText(error), { error: true });
      throw error;
    }
    if (this.isStaleLoad(seq)) return;
    await this.settleAndMeasure(seq);
    if (this.isStaleLoad(seq)) return;

    this.phase = "restoring";
    this.restoring = true;
    const deepLink = this.opts.initialAnchor;
    if (deepLink) {
      this.restoreExactAnchor(deepLink);
    } else if (this.opts.initialPosition === "end") {
      if (this.mode === "paginated") this.goToPage(this.pageCount - 1, { save: false, instant: true });
      else this.scrollToBoundary("end");
    } else {
      const anchor = this.pendingRestore;
      this.pendingRestore = null;
      if (anchor && this.progressBelongsToChapter()) this.restoreAnchor(anchor, { instant: true });
      else if (this.mode === "paginated") this.goToPage(0, { save: false, instant: true });
      else if (this.stage) this.stage.scrollTop = 0;
    }
    await nextFrame();
    await nextFrame();
    if (this.isStaleLoad(seq)) return;
    this.restoring = false;
    this.phase = "ready";
    this.ready = true;
    const settled = this.currentAnchor();
    this.lastAnchor = settled;
    this.updateHud(settled);
    this.annotationsHandle?.refresh?.();
    const requestedChapter = Math.min(Math.max(1, this.opts.chapterIdx), this.chapterCount());
    if (this.chapterIdx !== requestedChapter && !this.usedLocalChapter()) {
      this.setStatus(`No readable text in the requested chapter — opened chapter ${this.chapterIdx}.`);
    }
  }

  resolveInitialChapter() {
    if (!this.usedLocalSnapshot) return this.opts.chapterIdx;
    const saved = Number(this.effectiveProgress?.chapterIdx ?? this.effectiveProgress?.chapter_idx ?? 0);
    const server = Number(this.opts.progress?.chapterIdx ?? this.opts.progress?.chapter_idx ?? 1) || 1;
    return (saved >= 1 && this.opts.chapterIdx === server) ? saved : this.opts.chapterIdx;
  }

  usedLocalChapter() {
    if (!this.usedLocalSnapshot) return false;
    const saved = Number(this.effectiveProgress?.chapterIdx ?? this.effectiveProgress?.chapter_idx ?? 0);
    return saved >= 1 && saved === this.chapterIdx;
  }

  isStaleLoad(seq) { return this.disposed || seq !== this.loadSeq; }

  progressBelongsToChapter() {
    const chapter = Number(this.effectiveProgress?.chapterIdx ?? this.effectiveProgress?.chapter_idx ?? 0);
    return chapter === 0 || chapter === this.chapterIdx;
  }

  destroy() {
    if (this.disposed) return;
    this.disposed = true;
    this.phase = "disposed";
    this.loadSeq += 1;
    this.layoutSeq += 1;
    flushReaderPrefs(this);
    for (const timer of Object.values(this.timers)) if (timer) clearTimeout(timer);
    this.flushBeacon();
    try { this.edgePull?.destroy?.(); } catch { /* already detached */ }
    this.edgePull = null;
    try { this.disposeLinks?.(); } catch { /* already detached */ }
    try { this.annotationsHandle?.dispose?.(); } catch { /* already detached */ }
    try { detachChapterCss(this); } catch { /* already detached */ }
    try { this.resizeObserver?.disconnect(); } catch { /* already disconnected */ }
    this.resizeObserver = null;
    setImmersiveDocument(document, false);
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
    try { this.session?.free?.(); } catch { /* already freed */ }
    this.session = null;
    clearNode(this.root);
  }

  listen(target, type, handler, options) {
    if (!target) return;
    target.addEventListener(type, handler, options);
    this.listeners.push([target, type, handler, options]);
  }

  handleBack() {
    this.flushBeacon();
    if (this.opts.onBack) {
      this.opts.onBack();
      return;
    }
    try {
      if (window.history.length > 1) window.history.back();
    } catch { /* standalone mount */ }
  }

  buildDom() {
    clearNode(this.root);
    this.shell = element("div", {
      class: "novel-reader",
      dataset: { mode: this.mode, backend: this.backend, spread: String(this.typography.spread === 2 ? 2 : 1) },
    });
    const topbar = createTopBar({ onBack: () => this.handleBack(), onToc: () => this.openToc() });
    this.chromeRefs = {
      header: topbar.header,
      backButton: topbar.backButton,
      kicker: topbar.kicker,
      title: topbar.title,
      chapterTitle: topbar.chapterTitle,
    };
    this.prose = element("article", {
      class: "novel-prose", id: "novel-prose",
      attrs: { tabindex: "0", role: "document", "aria-label": "Chapter text" },
    });
    this.canvas = element("canvas", {
      class: "novel-canvas", id: "novel-canvas",
      attrs: { "aria-label": "Chapter page" },
    });
    try { this.canvasCtx = this.canvas.getContext?.("2d") ?? null; } catch { this.canvasCtx = null; }
    this.clip = element("div", { class: "novel-page-clip" }, this.canvas, this.prose);
    this.stage = element(
      "div",
      { class: `novel-stage${this.mode === "paginated" ? " novel-stage--paged" : ""}` },
      this.clip,
    );
    this.shell.classList.toggle("novel-reader--paged", this.mode === "paginated");
    this.hudRefs = createHud({
      onModeToggle: () => void this.setMode(this.mode === "paginated" ? "continuous" : "paginated"),
      onPrevPage: () => (this.mode === "paginated" ? this.turnPage(-1) : this.stepAdjacent(-1, { landAtEndOnPrev: false })),
      onNextPage: () => (this.mode === "paginated" ? this.turnPage(1) : this.stepAdjacent(1, { landAtEndOnPrev: false })),
      onJumpPage: (openJump) => openJump({ currentPage: this.pageIdx + 1, pageCount: this.pageCount, onJump: (p) => this.goToPage(p - 1) }),
      onSearch: () => this.openSearch(),
      onSettings: () => this.openSettings(),
      onToc: () => this.openToc(),
    });
    this.searchRefs = createSearchBar({
      onQuery: () => this.scheduleSearch(),
      onNext: (delta = 1) => this.jumpMatch(delta),
      onPrevious: () => this.jumpMatch(-1),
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
      topbar.header,
      this.stage,
      this.hudRefs.hud,
      this.searchRefs.form,
      this.settingsRefs.dialog,
      this.tocRefs.dialog,
      this.status,
    );
    this.root.append(this.shell);
  }

  bindEvents() {
    this.onScroll = debounceFrame(() => {
      if (this.mode !== "continuous" || this.phase !== "ready" || this.disposed) return;
      this.edgePull?.syncScrollEdge();
      if (this.pinnedAnchor && Math.abs((this.stage?.scrollTop ?? 0) - this.pinnedAnchor.scrollTop) > 2) {
        this.pinnedAnchor = null;
      }
      this.dirty = true;
      const anchor = this.currentAnchor();
      this.lastAnchor = anchor;
      this.updateHud(anchor);
      this.queueProgress(anchor);
    });
    this.listen(this.stage, "scroll", this.onScroll, { passive: true });
    this.listen(this.stage, "wheel", (event) => this.onPageWheel(event), { passive: false });
    this.listen(window, "resize", () => this.scheduleRelayout());
    if (window.visualViewport) this.listen(window.visualViewport, "resize", () => this.scheduleRelayout());
    if (typeof ResizeObserver === "function") {
      this.resizeObserver = new ResizeObserver((entries) => {
        const box = entries[0]?.contentRect;
        if (!box) return;
        const w = Math.round(box.width);
        const h = Math.round(box.height);
        if (w === this.lastStageSize.width && h === this.lastStageSize.height) return;
        this.lastStageSize = { width: w, height: h };
        if (this.phase === "ready") this.scheduleRelayout();
      });
      this.resizeObserver.observe(this.stage);
    }
    this.listen(this.prose, "load", () => { if (this.phase === "ready" || this.phase === "restoring") this.scheduleRelayout(); }, { capture: true });
    this.listen(window, "pageshow", (event) => { if (event.persisted && this.phase === "ready") this.scheduleRelayout(); });
    this.listen(document, "keydown", (event) => this.onKeyDown(event));
    this.listen(document, "keydown", (event) => {
      if (claimReaderShortcut(event, { ready: this.ready, dialogOpen: Boolean(this.settingsRefs?.dialog.open || this.tocRefs?.dialog.open) })) {
        this.openSearch();
      }
    }, { capture: true });
    this.listen(document, "visibilitychange", () => { if (document.visibilityState === "hidden") this.flushBeacon(); });
    this.listen(window, "pagehide", () => this.flushBeacon());
    this.edgePull = attachNovelEdgePull(this);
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
    if (typing || dialogOpen || !this.ready || this.phase === "loading" || this.search.open) return;
    const action = resolveReaderKey(event);
    if (!action) return;
    event.preventDefault();
    if (action.type === "chapter") this.stepAdjacent(action.delta, { landAtEndOnPrev: false });
    else if (action.type === "page") this.mode === "paginated" ? this.turnPage(action.delta) : this.scrollByViewport(action.delta);
    else if (action.type === "scroll" && this.mode === "continuous") this.stage?.scrollBy({ top: 64 * action.delta, behavior: "instant" });
    else if (action.type === "screen") this.scrollByViewport(action.delta);
    else if (action.type === "boundary") this.scrollToBoundary(action.to);
    else if (action.type === "focus") this.toggleFocusMode();
    else if (action.type === "mode") void this.setMode(this.mode === "paginated" ? "continuous" : "paginated");
  }

  scrollByViewport(direction) {
    if (this.mode === "paginated") return this.turnPage(direction);
    if (!this.stage) return undefined;
    if (direction > 0 && this.stage.scrollTop + this.stage.clientHeight >= this.stage.scrollHeight - 4) {
      if (this.stepAdjacent(1, { landAtEndOnPrev: false })) return undefined;
    } else if (direction < 0 && this.stage.scrollTop <= 4) {
      if (this.stepAdjacent(-1, { landAtEndOnPrev: true })) return undefined;
    }
    return this.stage.scrollBy({ top: Math.round(this.stage.clientHeight * 0.85) * direction, behavior: "instant" });
  }

  scrollToBoundary(where) {
    if (this.mode === "paginated") return this.goToPage(where === "start" ? 0 : this.pageCount - 1);
    if (!this.stage) return undefined;
    const top = where === "start" ? 0 : this.stage.scrollHeight;
    return this.stage.scrollTo({ top, left: 0, behavior: "instant" });
  }

  toggleFocusMode() {
    this.shell.classList.toggle("novel-reader--focus");
    if (this.phase === "ready" && !this.disposed) this.scheduleRelayout();
    return this.shell.classList.contains("novel-reader--focus");
  }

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
    if (typeof cache._sendProgressFn === "function") return;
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
    const viewportHeight = Math.max(240, Math.round(this.stage?.clientHeight || window.innerHeight));
    const viewportWidth = Math.max(160, Math.round(this.clip?.clientWidth || this.prose.clientWidth || 720));
    return [viewportHeight, viewportWidth, fontPx, this.typography.line_height, this.typography.measure, this.typography.spread === 2 ? 2 : 1];
  }

  applySessionMetrics() {
    this.session?.setMetrics(...this.metricsArgs());
  }

  async settleAndMeasure(seq) {
    this.phase = "layout";
    await this.whenFontsReady();
    if (this.isStaleLoad(seq)) return;
    await waitForImages(this.prose, 1200);
    if (this.isStaleLoad(seq)) return;
    await this.measure();
  }

  async measure() {
    await nextFrame();
    if (this.disposed || !this.chapter) return;
    this.applySessionMetrics();
    measureReaderSurface(this);
    this.lastStageSize = {
      width: Math.round(this.stage?.clientWidth || 0),
      height: Math.round(this.stage?.clientHeight || 0),
    };
    this.updateHud();
  }

  onPageWheel(event) {
    if (this.phase !== "ready" || this.disposed) return;
    if (this.settingsRefs?.dialog.open || this.tocRefs?.dialog.open || this.search.open) return;
    if (this.edgePull?.handleWheel(event)) return;
    if (this.mode !== "paginated") return;
    const delta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
    if (Math.abs(delta) < 8) return;
    event.preventDefault();
    event.stopPropagation();
    const now = Date.now();
    if (now - (this.lastWheelAt ?? 0) < 140) return;
    this.lastWheelAt = now;
    this.turnPage(delta > 0 ? 1 : -1);
  }

  scheduleRelayout() {
    clearTimeout(this.timers.resize);
    this.timers.resize = setTimeout(() => {
      this.timers.resize = 0;
      void this.refreshLayout();
    }, TIMINGS.resize);
  }

  async whenFontsReady() {
    if (typeof document.fonts?.ready?.then !== "function") return;
    await Promise.race([document.fonts.ready, new Promise((resolve) => setTimeout(resolve, TIMINGS.fonts))]);
  }

  currentAnchor() {
    if (!this.session || !this.chapter || this.chapter.blocks.length === 0) return null;
    if (this.canvasActive && typeof this.session.canvasPageAnchor === "function") {
      const anchor = this.session.canvasPageAnchor(this.pageIdx);
      if (anchor) return { block_idx: anchor.blockIdx, char_offset: anchor.charOffset, pct: anchor.pct };
    }
    if (this.mode === "continuous" && this.pinnedAnchor && this.stage
      && Math.abs(this.stage.scrollTop - this.pinnedAnchor.scrollTop) <= 2) {
      return this.pinnedAnchor.anchor;
    }
    try {
      const sampled = sampleVisibleAnchor({
        mode: this.mode,
        stage: this.stage,
        clip: this.clip,
        blockNodes: this.blockNodes,
        blocks: this.chapter.blocks,
      });
      if (sampled) {
        const anchor = this.session.anchorAt(sampled.blockIdx, sampled.charOffset);
        if (anchor) return { block_idx: anchor.blockIdx, char_offset: anchor.charOffset, pct: anchor.pct };
      }
    } catch { /* fall through */ }
    return this.lastAnchor ?? { block_idx: 0, char_offset: 0, pct: 0 };
  }

  restoreAnchor(anchor, { instant = true } = {}) {
    if (!anchor || !this.session) return null;
    const resolved = this.session.resolve(anchor.block_idx, anchor.char_offset, anchor.pct);
    if (!resolved) return null;
    const exactAnchor = { block_idx: resolved.blockIdx, char_offset: resolved.charOffset, pct: resolved.pct };
    this.pinnedAnchor = null;
    if (this.canvasActive && typeof this.session.canvasPageForAnchor === "function") {
      const targetPage = this.session.canvasPageForAnchor(resolved.blockIdx, resolved.charOffset);
      this.goToPage(targetPage, { save: false, instant: true });
      this.lastAnchor = exactAnchor;
      return resolved;
    }
    const located = locateAnchorPosition({
      mode: this.mode, stage: this.stage, prose: this.prose,
      blockNodes: this.blockNodes, blocks: this.chapter?.blocks ?? [],
      blockIdx: resolved.blockIdx, charOffset: resolved.charOffset, columnLayout: this.columnLayout,
    });
    if (this.mode === "paginated") {
      this.goToPage(located.pageIdx ?? 0, { save: false, instant });
    } else if (this.stage) {
      const targetTop = located.scrollTop ?? 0;
      this.stage.scrollTo({ top: targetTop, left: 0, behavior: "instant" });
      if (Math.abs(this.stage.scrollTop - targetTop) > 2) {
        this.pinnedAnchor = { scrollTop: this.stage.scrollTop, anchor: exactAnchor };
      }
    }
    this.lastAnchor = exactAnchor;
    return resolved;
  }

  scrollToAnchor(anchor) { return this.restoreAnchor(anchor); }

  restoreExactAnchor({ blockIdx, charOffset } = {}) {
    const exact = this.session?.anchorAt(blockIdx ?? 0, charOffset ?? 0);
    if (!exact) return null;
    return this.restoreAnchor({ block_idx: exact.blockIdx, char_offset: exact.charOffset, pct: exact.pct }, { instant: true });
  }

  async refreshLayout() {
    if (this.disposed || !this.ready || this.phase === "loading") return;
    const layoutSeq = ++this.layoutSeq;
    const anchor = this.lastAnchor ?? (this.phase === "ready" ? this.currentAnchor() : null); // DOM already reflowed; don't re-sample
    this.phase = "restoring";
    this.restoring = true;
    try {
      await this.measure();
      if (this.disposed || layoutSeq !== this.layoutSeq) return;
      if (anchor) this.restoreAnchor(anchor, { instant: true });
      await nextFrame();
    } finally {
      if (!this.disposed && layoutSeq === this.layoutSeq) {
        this.restoring = false;
        this.phase = "ready";
        this.updateHud();
      }
    }
  }

  hasAdjacent(delta) { return hasAdjacentNovelTarget(this, delta); }
  stepAdjacent(delta, opts) { return stepAdjacentNovelTarget(this, delta, opts); }

  syncPageHudFast() {
    if (!this.hudRefs) return;
    this.hudRefs.pageLabel.textContent = `${this.pageIdx + 1} / ${this.pageCount}`;
    this.hudRefs.prevPageButton.disabled = this.pageIdx <= 0 && !this.hasAdjacent(-1);
    this.hudRefs.nextPageButton.disabled = this.pageIdx >= this.pageCount - 1 && !this.hasAdjacent(1);
    this.shell.dataset.page = String(this.pageIdx + 1);
  }

  /** Defers DOM anchor sampling until rapid page flipping settles (~120 ms). */
  scheduleAnchorSync() {
    clearTimeout(this.timers.anchor);
    this.timers.anchor = setTimeout(() => {
      this.timers.anchor = 0;
      if (this.disposed || this.phase !== "ready") return;
      const anchor = this.currentAnchor();
      this.lastAnchor = anchor;
      this.updateHud(anchor);
      this.queueProgress(anchor);
    }, 200);
  }

  goToPage(page, { save = true, instant = false } = {}) {
    if (this.mode !== "paginated") return this.pageIdx;
    this.pageIdx = clamp(Math.floor(Number(page) || 0), 0, Math.max(0, this.pageCount - 1));
    const x = this.pageIdx * (this.columnLayout?.pageStride || 648);
    if (instant) this.prose.classList.add("novel-prose--instant");
    this.prose.style.transform = `translate3d(${-x}px, 0, 0)`;
    if (instant) { void this.prose.offsetWidth; this.prose.classList.remove("novel-prose--instant"); }
    this.syncPageHudFast();
    if (save) { this.dirty = true; this.scheduleAnchorSync(); }
    return this.pageIdx;
  }

  turnPage(delta = 1) {
    if (this.mode !== "paginated") return this.scrollByViewport(delta);
    const target = this.pageIdx + delta;
    if (target >= 0 && target < this.pageCount) return this.goToPage(target);
    if (this.stepAdjacent(delta, { landAtEndOnPrev: true })) return this.pageIdx;
    this.setStatus(delta > 0 ? "You have reached the end of this book." : "You are at the start of this book.");
    return this.pageIdx;
  }

  async setMode(mode, { persist = true } = {}) {
    if (!NOVEL_MODES.includes(mode) || mode === this.mode) return this.mode;
    const layoutSeq = ++this.layoutSeq;
    const anchor = this.phase === "ready" ? (this.currentAnchor() ?? this.lastAnchor) : this.lastAnchor;
    this.phase = "restoring";
    this.restoring = true;
    this.mode = mode;
    this.shell.dataset.mode = mode;
    this.shell.classList.toggle("novel-reader--paged", mode === "paginated");
    this.stage.classList.toggle("novel-stage--paged", mode === "paginated");
    if (this.stage) this.stage.scrollTop = 0;
    this.prose.style.removeProperty("--novel-page-x");
    this.prose.style.transform = "";
    await this.measure();
    if (this.disposed || layoutSeq !== this.layoutSeq) return this.mode;
    if (anchor) this.restoreAnchor(anchor, { instant: true });
    else if (mode === "paginated") this.goToPage(0, { save: false, instant: true });
    await nextFrame();
    if (this.disposed || layoutSeq !== this.layoutSeq) return this.mode;
    this.restoring = false;
    this.phase = "ready";
    this.lastAnchor = this.currentAnchor();
    this.queueProgress();
    this.updateHud();
    if (persist) this.persistPrefs();
    return this.mode;
  }

  isCompleted() {
    if (this.chapterIdx < this.chapterCount()) return false;
    if (this.mode === "paginated") return this.pageIdx >= this.pageCount - 1;
    if (!this.stage) return false;
    return this.stage.scrollTop + this.stage.clientHeight >= this.stage.scrollHeight - 16;
  }

  currentPayload(preSampledAnchor = null) {
    const anchor = preSampledAnchor ?? this.currentAnchor();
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

  queueProgress(preSampledAnchor = null) { return queueReaderProgress(this, preSampledAnchor); }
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
    const seq = ++this.loadSeq;
    const previous = this.phase === "ready" ? this.currentPayload() : this.lastPayload;
    if (previous) {
      this.lastPayload = previous;
      writeLocalProgress(this.accountId, this.opts.workId, previous);
      this.sendBeacon(previous);
    }
    this.phase = "loading";
    this.restoring = true;
    this.prose.style.removeProperty("--novel-page-x");
    this.prose.style.transform = "";
    if (this.stage) this.stage.scrollTop = 0;
    this.pageIdx = 0;
    this.lastAnchor = null;
    this.pinnedAnchor = null;
    try {
      await this.loadChapter(index, { restore: false });
      if (this.isStaleLoad(seq)) return this.chapterIdx;
      await this.settleAndMeasure(seq);
      if (this.isStaleLoad(seq)) return this.chapterIdx;
      this.phase = "restoring";
      if (this.mode === "paginated") {
        this.goToPage(position === "end" ? this.pageCount - 1 : 0, { save: false, instant: true });
      } else if (position === "end") {
        this.scrollToBoundary("end");
      } else if (this.stage) {
        this.stage.scrollTop = 0;
      }
      await nextFrame();
      if (this.isStaleLoad(seq)) return this.chapterIdx;
      this.restoring = false;
      this.phase = "ready";
      this.lastAnchor = this.currentAnchor();
      this.updateHud();
      this.queueProgress();
    } catch (error) {
      if (!this.isStaleLoad(seq)) {
        this.restoring = false;
        this.phase = "ready";
        this.setStatus(this.errorText(error), { error: true });
      }
    }
    return this.chapterIdx;
  }

  updateChrome() {
    const meta = this.chapterMeta();
    const navigation = chapterNavigation(this.work, this.chapterIdx);
    syncHeader(this.chromeRefs, {
      title: this.work?.title ?? this.opts.workId,
      chapterIdx: this.chapterIdx,
      chapterCount: this.chapterCount(),
      chapterTitle: meta?.title ?? `Chapter ${this.chapterIdx}`,
      previousChapterIdx: navigation.previous,
      nextChapterIdx: navigation.next,
    });
    this.shell.dataset.chapter = String(this.chapterIdx);
  }

  updateHud(preSampledAnchor = null) {
    if (!this.hudRefs) return;
    const anchor = preSampledAnchor ?? (this.phase === "ready" ? (this.currentAnchor() ?? this.lastAnchor) : this.lastAnchor);
    const chapterPct = clamp(anchor?.pct ?? 0, 0, 1);
    const workPct = workProgression(this.work?.chapters, this.chapterIdx, chapterPct);
    syncHud(this.hudRefs, {
      mode: this.mode, pageIdx: this.pageIdx, pageCount: this.pageCount, pct: workPct,
      hasPrevChapter: this.hasAdjacent(-1), hasNextChapter: this.hasAdjacent(1),
    });
    this.shell.dataset.page = String(this.pageIdx + 1);
  }

  setStatus(message, { error = false } = {}) {
    if (!this.status) return;
    this.status.textContent = message ?? "";
    this.status.classList.toggle("novel-status--error", Boolean(error));
    this.onStatus?.(message ?? "", { error: Boolean(error) });
  }

  errorText(error) {
    if (error instanceof TextCacheOfflineError || error?.name === "TextCacheOfflineError") {
      return "This chapter is not cached yet and you are offline.";
    }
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
