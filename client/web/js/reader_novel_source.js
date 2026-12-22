/**
 * Luthesca — chapter/work source layer for the reflowable reader.
 *
 * Extracted from `reader_novel.js` to keep the orchestrator inside the 800-LOC
 * modularity budget. Owns the network/cache fetch, the WASM block tokenization
 * and the DOM render of one chapter; the reader keeps page geometry, chrome and
 * progress logic. Functions take the live reader instance.
 */

import { TextCacheOfflineError } from "./text_cache.js";
import { clamp, isReadableChapterAt, progressAnchorOf } from "./reader_novel_config.js";
import { byteOffsetsToUnits, tokenizeChapter } from "./reader_novel_engine.js";
import { clearNode, element } from "./reader_novel_chrome.js";

/** Authenticated JSON GET against the reader's API base. */
export async function requestReaderJson(reader, path) {
  if (!reader.opts.fetch) throw new Error("fetch is unavailable");
  const response = await reader.opts.fetch(`${reader.apiBase}${path}`, {
    headers: { Accept: "application/json" }, credentials: "same-origin", signal: reader.opts.signal ?? undefined,
  });
  if (!response || response.ok === false) throw new Error(`HTTP ${response?.status ?? "error"}`);
  return response.json();
}

/** Loads the work metadata (network, or the TextCache when offline-capable). */
export async function loadReaderWork(reader) {
  if (reader.work) { await cacheWorkMetadata(reader); return reader.work; }
  if (reader.cache && reader.accountId) {
    try {
      const cached = await reader.cache.getWorkMetadata({ accountId: reader.accountId, workId: reader.opts.workId });
      if (cached?.metadata) { reader.work = cached.metadata; reader.source = "cache-offline"; return reader.work; }
    } catch { /* cache miss */ }
  }
  const payload = await requestReaderJson(reader, `/works/${encodeURIComponent(reader.opts.workId)}`);
  reader.work = payload?.work ?? payload?.data ?? payload;
  await cacheWorkMetadata(reader);
  return reader.work;
}

async function cacheWorkMetadata(reader) {
  if (!reader.cache || !reader.accountId || !reader.work) return;
  try { await reader.cache.putWorkMetadata({ accountId: reader.accountId, workId: reader.opts.workId, metadata: reader.work }); } catch { /* best effort */ }
  try { await reader.cache.putToc({ accountId: reader.accountId, workId: reader.opts.workId, toc: reader.work.chapters ?? [] }); } catch { /* best effort */ }
}

const HOT_CHAPTER_LIMIT = 6;

function chapterUrlFor(reader, chapterIdx) {
  const base = `${reader.apiBase}/works/${encodeURIComponent(reader.opts.workId)}/chapters/${chapterIdx}`;
  const version = reader.work?.fs_mtime_ns ?? reader.work?.fsMtimeNs ?? null;
  return version ? `${base}?v=${encodeURIComponent(String(version))}` : base;
}

async function fetchChapterBody(reader, chapterIdx) {
  if (!reader.opts.fetch) throw new Error("fetch is unavailable");
  const response = await reader.opts.fetch(chapterUrlFor(reader, chapterIdx), {
    headers: { Accept: "text/html, application/json;q=0.9" }, credentials: "same-origin", signal: reader.opts.signal ?? undefined,
  });
  if (!response || response.ok === false) throw new Error(`HTTP ${response?.status ?? "error"}`);
  const raw = await response.text();
  if (!/json/i.test(response.headers?.get?.("content-type") ?? "") && !/^\s*[[{]/.test(raw)) {
    return { html: raw, css: "" };
  }
  try {
    const parsed = JSON.parse(raw);
    const payload = parsed?.chapter ?? parsed?.data ?? parsed;
    const html = payload?.html ?? payload?.body ?? payload?.content
      ?? parsed?.html ?? parsed?.body ?? parsed?.content;
    const css = typeof payload?.css === "string" ? payload.css : "";
    return { html: typeof html === "string" ? html : raw, css };
  } catch { return { html: raw, css: "" }; }
}

async function fetchChapter(reader, chapterIdx, { prefetchNext = true } = {}) {
  if (reader.cache && reader.accountId) {
    try {
      const result = await reader.cache.getChapter({
        accountId: reader.accountId, workId: reader.opts.workId, chapterIdx, renderPipeline: "text",
        format: reader.work?.format ?? undefined, chapterCount: reader.chapterCount(),
        prefetchNext, cacheFirst: true,
      });
      if (result?.body) {
        return {
          body: result.body,
          css: typeof result.css === "string" ? result.css : "",
          source: result.source ?? "network",
          offline: Boolean(result.offline),
        };
      }
    } catch (error) {
      // An uncached chapter while offline must keep the dedicated message.
      if (error instanceof TextCacheOfflineError) throw error;
      console.info("[novel] text cache fallback:", error?.message ?? error);
    }
  }
  const fetched = await fetchChapterBody(reader, chapterIdx);
  return { body: fetched.html, css: fetched.css, source: "network-uncached", offline: false };
}

function rememberHotChapter(reader, chapterIdx, entry) {
  if (!reader.hotChapters) reader.hotChapters = new Map();
  reader.hotChapters.delete(chapterIdx);
  reader.hotChapters.set(chapterIdx, entry);
  while (reader.hotChapters.size > HOT_CHAPTER_LIMIT) {
    const oldest = reader.hotChapters.keys().next().value;
    reader.hotChapters.delete(oldest);
  }
}

/** Warms adjacent chapters `[N+1, N+2, N-1]` into the in-memory hot window. */
export function warmAdjacentChapters(reader, centerIdx) {
  if (reader.disposed || !reader.opts.isOnline()) return;
  const max = reader.chapterCount();
  const targets = [centerIdx + 1, centerIdx + 2, centerIdx - 1]
    .filter((idx) => idx >= 1 && idx <= max && isReadableChapterAt(reader.work, idx) && !reader.hotChapters?.has(idx));
  if (targets.length === 0) return;
  const schedule = typeof requestIdleCallback === "function"
    ? (fn) => requestIdleCallback(fn, { timeout: 600 })
    : (fn) => setTimeout(fn, 80);
  schedule(async () => {
    for (const idx of targets) {
      if (reader.disposed || reader.hotChapters?.has(idx)) continue;
      try {
        const result = await fetchChapter(reader, idx, { prefetchNext: false });
        if (reader.disposed || !result?.body) return;
        const chapter = tokenizeChapter(reader.engine, idx, result.body);
        rememberHotChapter(reader, idx, {
          html: result.body, css: result.css ?? "", source: result.source, offline: result.offline, chapter,
        });
      } catch { /* best-effort background warm-up */ }
    }
  });
}

/** Loads + tokenizes + renders one chapter into the reader's DOM. */
export async function loadReaderChapter(reader, chapterIdx, { restore = false } = {}) {
  reader.chapterIdx = clamp(Math.floor(chapterIdx), 1, reader.chapterCount());
  const hot = reader.hotChapters?.get(reader.chapterIdx) ?? null;
  if (hot) {
    rememberHotChapter(reader, reader.chapterIdx, hot);
    reader.html = hot.html;
    reader.chapterCss = hot.css ?? "";
    reader.source = hot.source;
    reader.offline = hot.offline || !reader.opts.isOnline();
    reader.chapter = hot.chapter;
  } else {
    reader.setStatus(`Loading chapter ${reader.chapterIdx}…`);
    const result = await fetchChapter(reader, reader.chapterIdx);
    if (reader.disposed) return;
    reader.html = result.body;
    reader.chapterCss = result.css ?? "";
    reader.source = result.source;
    reader.offline = result.offline || !reader.opts.isOnline();
    reader.chapter = tokenizeChapter(reader.engine, reader.chapterIdx, reader.html);
    rememberHotChapter(reader, reader.chapterIdx, {
      html: reader.html, css: reader.chapterCss, source: reader.source, offline: reader.offline, chapter: reader.chapter,
    });
  }
  reader.pageIdx = 0;
  renderReaderProse(reader);
  reader.applySessionMetrics();
  if (reader.backend === "wasm") {
    reader.session.loadChapter(reader.chapterIdx, reader.html);
  } else if (typeof reader.session.setBlocks === "function") {
    reader.session.setBlocks(reader.chapter.blocks);
  } else {
    reader.session.loadChapter(reader.chapterIdx, reader.html);
  }
  reader.pendingRestore = restore ? progressAnchorOf(reader.opts.progress) : null;
  reader.updateChrome();
  reader.closeSearch();
  reader.onChapter?.(reader.chapterIdx);
  reader.setStatus(reader.offline ? "Showing cached chapter — you are offline." : "");
  warmAdjacentChapters(reader, reader.chapterIdx);
}

/**
 * Applies the chapter's sanitized CSS without an inline `<style>` element: the
 * shell CSP is `style-src 'self'`, which logs an inline-style violation for
 * `<style>.textContent`. Constructable stylesheets are CSSOM and CSP-safe; the
 * `<style>` tag remains only as a fallback for engines without them.
 */
export function applyChapterCss(reader) {
  const css = reader.chapterCss || "";
  if (typeof CSSStyleSheet === "function" && typeof document !== "undefined" && document.adoptedStyleSheets) {
    try {
      if (!reader.chapterSheet) reader.chapterSheet = new CSSStyleSheet();
      reader.chapterSheet.replaceSync(css);
      if (!document.adoptedStyleSheets.includes(reader.chapterSheet)) {
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, reader.chapterSheet];
      }
      return;
    } catch { /* fall back to a <style> tag */ }
  }
  let styleTag = reader.shell?.querySelector("#novel-chapter-style");
  if (!styleTag && reader.shell) {
    styleTag = document.createElement("style");
    styleTag.id = "novel-chapter-style";
    reader.shell.prepend(styleTag);
  }
  if (styleTag) styleTag.textContent = css;
}

/** Removes any chapter stylesheet/tag owned by this reader instance. */
export function detachChapterCss(reader) {
  if (reader.chapterSheet && typeof document !== "undefined") {
    try { document.adoptedStyleSheets = document.adoptedStyleSheets.filter((sheet) => sheet !== reader.chapterSheet); } catch { /* already gone */ }
  }
  reader.chapterSheet = null;
  try { reader.shell?.querySelector("#novel-chapter-style")?.remove(); } catch { /* already gone */ }
}

function renderReaderProse(reader) {
  const node = reader.prose;
  applyChapterCss(reader);
  clearNode(node);
  reader.wrappers = [];
  reader.blockNodes = [];
  const html = reader.html;
  const offsets = [];
  for (const block of reader.chapter.blocks) offsets.push(block.html_start, block.html_end);
  const units = byteOffsetsToUnits(html, offsets);
  const fragment = document.createDocumentFragment();
  let cursor = 0;
  for (const block of reader.chapter.blocks) {
    const start = units.get(block.html_start) ?? 0;
    const end = Math.max(start, units.get(block.html_end) ?? html.length);
    if (start > cursor) {
      const gap = gapNode(html.slice(cursor, start), reader);
      if (gap) fragment.append(gap);
    }
    const wrapper = element("div", { class: "novel-block", dataset: { blockIdx: block.block_idx, blockTag: block.tag }, html: html.slice(start, end) });
    decorateIllustrationBlock(wrapper, reader);
    if (isOrnamentBlock(wrapper)) wrapper.classList.add("novel-block--ornament");
    fragment.append(wrapper);
    reader.wrappers.push(wrapper);
    reader.blockNodes[block.block_idx] = wrapper;
    block.node = wrapper;
    cursor = Math.max(cursor, end);
  }
  if (cursor < html.length) {
    const gap = gapNode(html.slice(cursor), reader);
    if (gap) fragment.append(gap);
  }
  if (reader.wrappers.length === 0) {
    const fallback = gapNode(html, reader);
    if (fallback) fragment.append(fallback);
  }
  node.append(fragment);
  if (reader.backend !== "wasm") syncFallbackText(reader);
}

const LETTER_OR_DIGIT = /[\p{L}\p{N}]/u;
const ORNAMENT_MAX_CHARS = 48;

/**
 * Scene breaks / dividers (`△▼△▼△`, `* * *`, `◆`): short, non-empty blocks made
 * only of symbols and punctuation. They are centered even when the source
 * publisher's stylesheet is missing or was not carried over.
 */
function isOrnamentBlock(wrapper) {
  const text = (wrapper.textContent ?? "").trim();
  if (!text || text.length > ORNAMENT_MAX_CHARS || LETTER_OR_DIGIT.test(text)) return false;
  return wrapper.querySelector?.("img, svg, table, pre, figure") == null;
}

/** Only emits a gap node when the slice has visible text or replaced elements. */
function gapNode(html, reader) {
  if (!html || !html.trim()) return null;
  const wrapper = element("div", { class: "novel-block novel-block--gap", html });
  const hasText = Boolean(wrapper.textContent && wrapper.textContent.trim());
  const hasMedia = typeof wrapper.querySelector === "function"
    && wrapper.querySelector("img, svg, hr, video, iframe, table, pre, figure") !== null;
  if (hasMedia) decorateIllustrationBlock(wrapper, reader);
  return (hasText || hasMedia) ? wrapper : null;
}

const ORNAMENT_MAX_HEIGHT = 120;
const ORNAMENT_MAX_WIDTH = 120;

function isSmallOrnamentImg(img) {
  const nw = Number(img?.naturalWidth) || 0;
  const nh = Number(img?.naturalHeight) || 0;
  if (nw > 0 && nh > 0) return nh < ORNAMENT_MAX_HEIGHT || (nw < ORNAMENT_MAX_WIDTH && nh < 180);
  const aw = Number.parseInt(img?.getAttribute?.("width") ?? "", 10);
  const ah = Number.parseInt(img?.getAttribute?.("height") ?? "", 10);
  if (Number.isFinite(aw) && Number.isFinite(ah) && aw > 0 && ah > 0) {
    return ah < ORNAMENT_MAX_HEIGHT || (aw < ORNAMENT_MAX_WIDTH && ah < 180);
  }
  return false;
}

function retryImageUrl(raw) {
  if (!raw) return raw;
  try {
    const url = new URL(raw, window.location?.href ?? "http://localhost");
    url.searchParams.set("_retry", String(Date.now()));
    return raw.startsWith("/") ? `${url.pathname}${url.search}${url.hash}` : url.href;
  } catch {
    return `${raw}${raw.includes("?") ? "&" : "?"}_retry=${Date.now()}`;
  }
}

function isExternalImageSrc(src) {
  const raw = String(src ?? "").trim();
  return /^https?:\/\//i.test(raw) || raw.startsWith("//");
}

function renderIllustrationFallback(wrapper, state, imgs, reader, onRetry) {
  let box = wrapper.querySelector(":scope > .novel-illustration-fallback");
  if (state === "loaded" || state === "demoted") {
    box?.remove();
    return;
  }
  if (!box) {
    box = element("div", { class: "novel-illustration-fallback", attrs: { role: "status" } });
    wrapper.append(box);
  }
  clearNode(box);
  const offline = reader?.opts?.isOnline ? !reader.opts.isOnline() : (typeof navigator !== "undefined" && navigator.onLine === false);
  const canManualFetch = typeof reader?.opts?.onFetchImage === "function"
    && imgs.some((el) => isExternalImageSrc(el.dataset?.origSrc || el.getAttribute?.("src") || ""));
  const label = state === "loading"
    ? (canManualFetch ? "Fetching image…" : "Loading illustration…")
    : (offline
      ? "Image unavailable offline"
      : (canManualFetch ? "External image not fetched" : "Image unavailable"));
  box.append(element("p", { class: "novel-illustration-fallback__label", text: label }));
  const alt = imgs.map((el) => (el.getAttribute?.("alt") ?? "").trim()).find(Boolean) ?? "";
  if (alt) box.append(element("p", { class: "novel-illustration-fallback__alt", text: alt }));
  if (state === "error") {
    const retry = element("button", {
      class: "novel-illustration-fallback__retry",
      text: canManualFetch && !offline ? "Fetch" : "Retry",
      attrs: { type: "button" },
    });
    retry.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      onRetry();
    });
    box.append(retry);
  }
}

/**
 * Marks illustration-only blocks (EPUB/AO3 color inserts, figures, SVG cover
 * wrappers) so paginated mode reserves a dedicated full page for each image,
 * with loading/offline fallback UI and automatic small-ornament demotion.
 */
function decorateIllustrationBlock(wrapper, reader) {
  if (!wrapper || typeof wrapper.querySelectorAll !== "function") return;
  const imgs = [...wrapper.querySelectorAll("img")];
  const svgImages = wrapper.querySelectorAll("svg image");
  if (imgs.length === 0 && svgImages.length === 0) return;
  for (const img of imgs) {
    img.loading = "eager";
    img.decoding = "async";
  }
  const fetchHook = typeof reader?.opts?.onFetchImage === "function" ? reader.opts.onFetchImage : null;
  const textLen = (wrapper.textContent ?? "").trim().length;
  const isInlineOrOrnament = textLen > 120
    || (imgs.length > 0 && svgImages.length === 0 && imgs.every(isSmallOrnamentImg));
  if (isInlineOrOrnament) {
    if (fetchHook) {
      for (const img of imgs) {
        const orig = img.dataset.origSrc || img.getAttribute("src") || "";
        if (!isExternalImageSrc(orig)) continue;
        img.dataset.origSrc = orig;
        const fetchUrl = orig.startsWith("//") ? `https:${orig}` : orig;
        void Promise.resolve(fetchHook(fetchUrl)).then((cachedUrl) => {
          if (cachedUrl && !reader?.disposed) {
            img.dataset.origSrc = cachedUrl;
            img.src = cachedUrl;
          }
        }).catch(() => {});
      }
    }
    return;
  }

  wrapper.classList.add("novel-block--illustration");
  if (imgs.length === 0) return;

  const scheduleRelayout = () => {
    if (!reader || reader.disposed) return;
    if (reader.phase === "ready" || reader.phase === "restoring") reader.scheduleRelayout();
  };

  let fetching = false;
  const retryAll = async () => {
    if (fetching) return;
    fetching = true;
    wrapper.dataset.imgState = "loading";
    renderIllustrationFallback(wrapper, "loading", imgs, reader, retryAll);
    let failedManual = false;
    for (const img of imgs) {
      const orig = img.dataset.origSrc || img.getAttribute("src") || img.src;
      if (!orig) continue;
      img.dataset.origSrc = orig;
      if (fetchHook && isExternalImageSrc(orig)) {
        try {
          const fetchUrl = orig.startsWith("//") ? `https:${orig}` : orig;
          const cachedUrl = await fetchHook(fetchUrl);
          if (cachedUrl) {
            img.dataset.origSrc = cachedUrl;
            img.src = cachedUrl;
            continue;
          }
          failedManual = true;
        } catch {
          failedManual = true;
        }
      } else {
        img.src = retryImageUrl(orig);
      }
    }
    fetching = false;
    if (failedManual && !reader?.disposed) {
      wrapper.dataset.imgState = "error";
      renderIllustrationFallback(wrapper, "error", imgs, reader, retryAll);
    }
  };

  const syncState = (fromEvent = false) => {
    if (reader?.disposed || fetching) return;
    const anyFailed = imgs.some((el) => el.complete && el.naturalWidth === 0);
    const allLoaded = imgs.every((el) => el.complete && el.naturalWidth > 0);
    if (allLoaded) {
      if (svgImages.length === 0 && imgs.every(isSmallOrnamentImg)) {
        wrapper.classList.remove("novel-block--illustration");
        delete wrapper.dataset.imgState;
        renderIllustrationFallback(wrapper, "demoted", imgs, reader, retryAll);
        if (fromEvent) scheduleRelayout();
        return;
      }
      wrapper.dataset.imgState = "loaded";
      renderIllustrationFallback(wrapper, "loaded", imgs, reader, retryAll);
      if (fromEvent) scheduleRelayout();
      return;
    }
    if (anyFailed) {
      wrapper.dataset.imgState = "error";
      renderIllustrationFallback(wrapper, "error", imgs, reader, retryAll);
      return;
    }
    wrapper.dataset.imgState = "loading";
    renderIllustrationFallback(wrapper, "loading", imgs, reader, retryAll);
  };

  for (const img of imgs) {
    img.addEventListener("load", () => syncState(true));
    img.addEventListener("error", () => syncState(true));
  }
  const hasExternal = Boolean(fetchHook && imgs.some((el) => isExternalImageSrc(el.getAttribute("src") || "")));
  if (hasExternal) {
    void retryAll();
  } else {
    syncState(false);
  }
}

function blockProseText(node) {
  if (!node) return "";
  const fallback = node.querySelector?.(":scope > .novel-illustration-fallback");
  if (!fallback) return node.textContent ?? "";
  let out = "";
  for (const child of node.childNodes) {
    if (child !== fallback) out += child.textContent ?? "";
  }
  return out;
}

function syncFallbackText(reader) {
  const encoder = new TextEncoder();
  let cumulative = 0;
  let total = 0;
  for (const block of reader.chapter.blocks) {
    const text = blockProseText(block.node);
    block.text = text;
    block.text_bytes = encoder.encode(text).length;
    block.chars = [...text].length;
    total += block.chars;
  }
  for (const block of reader.chapter.blocks) {
    block.pct = total > 0 ? cumulative / total : 0;
    cumulative += block.chars;
  }
  reader.chapter.total_chars = total;
  reader.session.setMetrics(...reader.metricsArgs());
  if (typeof reader.session.setBlocks === "function") reader.session.setBlocks(reader.chapter.blocks);
  else reader.session.loadChapter(reader.chapterIdx, reader.html);
}
