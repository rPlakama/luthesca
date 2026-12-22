/**
 * Luthesca — AO3 Reader (`/ao3/read/:id` and `/ao3/read/:id/:chapter`).
 *
 * Mounts Luthesca's `mountNovelReader` for chapter prose via a custom `fetch`
 * adapter hitting `/api/v1/ao3/works/:id/chapters/:idx` and saving progress via
 * `api.ao3.saveProgress`, wrapped with an AO3 overlay:
 *   - Chapter switcher
 *   - Collapsible Beginning / End Author Notes (+ chapter summary)
 *   - Gated Kudos / Subscribe / Bookmark / Mark-for-Later controls
 *   - Cached Comments drawer with confirmation-guarded Post / Reply / Edit / Delete
 *   - Translate button with live SSE `ao3_translation` progress, Cancel,
 *     machine-translation banner (`lang` attr) & Original / Translated toggle.
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { readerModeFromPrefs } from "../reader_novel_config.js";
import { badge, button, clear, emptyState, errorState, h, progressLinear, svg } from "./ui.js";
import {
  ao3ErrorText,
  confirmActionDialog,
  normalizeAo3Work,
  normalizeSession,
  openBookmarkDialog,
  renderSanitizedHtml,
} from "./ao3_session.js";
import { openTranslateSettingsDialog } from "./ao3_translate.js";
import { renderAuthorLinks, renderTagChip } from "./ao3_cards.js";

const AO3_API_BASE = "/api/v1/ao3";

function normalizeChapterData(raw, idx) {
  const ch = raw?.chapter && typeof raw.chapter === "object" ? raw.chapter : (raw ?? {});
  const tr = raw?.translation && typeof raw.translation === "object" ? raw.translation : (ch.translation ?? null);
  return {
    index: Number(ch.index ?? ch.chapter_idx ?? ch.chapterIdx ?? idx) || idx,
    title: ch.title ? String(ch.title) : `Chapter ${idx}`,
    summaryHtml: ch.summary_html ?? ch.summaryHtml ?? null,
    notesBeforeHtml: ch.notes_before_html ?? ch.notesBeforeHtml ?? null,
    notesAfterHtml: ch.notes_after_html ?? ch.notesAfterHtml ?? null,
    bodyHtml: String(ch.body_html ?? ch.bodyHtml ?? ch.html ?? ch.body ?? ""),
    translatedHtml: tr?.body_html ?? tr?.html ?? ch.translated_html ?? raw?.translated_html ?? null,
    translatedNotesBeforeHtml: tr?.notes_before_html ?? ch.translated_notes_before_html ?? null,
    translatedNotesAfterHtml: tr?.notes_after_html ?? ch.translated_notes_after_html ?? null,
    translatedSummaryHtml: tr?.summary_html ?? ch.translated_summary_html ?? null,
    translationLang: tr?.target_lang ?? tr?.lang ?? ch.translation_lang ?? raw?.translation_lang ?? null,
    translationStatus: tr?.status ?? ch.translation_status ?? raw?.translation_status ?? null,
  };
}

function adaptWorkForNovelReader(work) {
  const count = Math.max(work.chapterCount || 1, work.chapters.length || 1);
  const chapters = [];
  for (let i = 1; i <= count; i += 1) {
    const found = work.chapters.find((c) => c.index === i);
    chapters.push({
      index: i,
      chapter_idx: i,
      title: found?.title || `Chapter ${i}`,
      word_count: 1000,
    });
  }
  return {
    id: work.id,
    title: work.title,
    author: work.authorLine,
    format: "html",
    renderPipeline: "text",
    chapterCount: count,
    chapters,
    progress: work.progress,
  };
}

/** Renders `/ao3/read/:id` and `/ao3/read/:id/:chapter`. */
export async function renderAo3Reader(ctx) {
  clear(ctx.root);
  const workId = String(ctx.params.id ?? "").trim();
  const view = h("div", { class: "view reader-view ao3-reader-view" });
  ctx.root.append(view);
  ctx.setTitle("AO3 Reader");

  if (!workId) {
    view.append(errorState({ title: "Missing AO3 work ID", text: "Provide a valid AO3 work ID." }));
    return () => {};
  }

  let work = null;
  let session = normalizeSession(null);
  try {
    const [rawWork, rawSession] = await Promise.all([
      api.ao3.work(workId, { signal: ctx.signal }),
      api.ao3.session.get({ signal: ctx.signal }).catch(() => null),
    ]);
    work = normalizeAo3Work(rawWork);
    session = normalizeSession(rawSession);
  } catch (error) {
    if (error?.name === "AbortError") return () => {};
    view.append(errorState({
      title: "Could not open AO3 work",
      text: ao3ErrorText(error),
      onRetry: () => ctx.rerender(),
    }));
    return () => {};
  }

  if (!work) {
    view.append(errorState({ title: "AO3 work not found", text: "The requested work could not be loaded." }));
    return () => {};
  }
  ctx.setTitle(work.title);

  const chapterCache = new Map();
  let currentChapter = Math.max(
    1,
    Number(ctx.params.chapter ?? ctx.query?.chapter ?? work.progress?.chapter_idx ?? work.progress?.chapterIdx ?? 1) || 1,
  );
  const preferOriginal = String(ctx.query?.lang ?? "").toLowerCase() === "original";
  let showTranslated = !preferOriginal && Boolean(
    work.translation?.translatedChapters?.includes(currentChapter)
    || work.translation?.title
    || work.translation?.summaryHtml,
  );
  let userChoseLang = preferOriginal;
  let translationJob = null; // { status, pct, completedChunks, totalChunks, targetLang, error }
  let lastProgress = null;
  let readerHandle = null; let mountSeq = 0;
  let disposed = false;

  const writesAllowed = () => Boolean(ctx.features?.ao3WritesEnabled && session.usable);
  const translationAllowed = () => Boolean(ctx.features?.ao3TranslationEnabled);

  /* ---- DOM Layout: Overlay Chrome + Translation Banner + Novel Mount ---- */
  const overlayBar = h("div", { class: "ao3-reader-bar", attrs: { role: "toolbar", "aria-label": "AO3 reader controls" } });
  const trBanner = h("div", { class: "ao3-tr-banner", attrs: { role: "status" }, hidden: true });
  const notesPanel = h("section", { class: "ao3-notes-panel", attrs: { "aria-label": "Author notes" }, hidden: true });
  const mountHost = h("div", { class: "reader-mount reader-mount--text ao3-reader-mount", attrs: { "data-reader": "text" } });
  view.append(overlayBar, trBanner, notesPanel, mountHost);

  const chapterSelect = h("select", { class: "select-field ao3-chapter-select", attrs: { "aria-label": "Jump to chapter" } });
  const adaptedWork = adaptWorkForNovelReader(work);
  for (const ch of adaptedWork.chapters) {
    const opt = h("option", { value: String(ch.index), text: `${ch.index}. ${ch.title}` });
    if (ch.index === currentChapter) opt.selected = true;
    chapterSelect.append(opt);
  }
  chapterSelect.addEventListener("change", () => {
    const idx = Number(chapterSelect.value) || 1;
    if (readerHandle && idx !== currentChapter) void readerHandle.setChapter(idx);
  });

  let notesOpen = false;
  const notesToggleBtn = button("Notes", {
    variant: "outlined",
    icon: "info",
    onClick: () => {
      notesOpen = !notesOpen;
      notesPanel.hidden = !notesOpen;
      notesToggleBtn.setAttribute("aria-expanded", String(notesOpen));
    },
  });
  notesToggleBtn.setAttribute("aria-expanded", "false");

  const commentsBtn = button("Comments", {
    variant: "outlined",
    icon: "book",
    onClick: () => openCommentsDrawer(),
  });

  const writeControlsWrap = h("div", { class: "ao3-reader-writes" });
  const translateControlsWrap = h("div", { class: "ao3-reader-translate" });

  overlayBar.append(
    h("div", { class: "ao3-reader-bar__group" },
      chapterSelect,
      notesToggleBtn,
      commentsBtn,
    ),
    h("div", { class: "ao3-reader-bar__group" },
      writeControlsWrap,
      translateControlsWrap,
    ),
  );

  function renderWriteControls() {
    clear(writeControlsWrap);
    if (!writesAllowed()) return;

    const runToggle = async (btn, fn, fallbackMsg) => {
      btn.disabled = true;
      try {
        const msg = await fn();
        ctx.shell.notify(msg || fallbackMsg);
        renderWriteControls();
      } catch (error) {
        ctx.shell.notify(ao3ErrorText(error), { error: true });
        btn.disabled = false;
      }
    };

    const kudosBtn = button(work.userState.kudosed ? "Kudos ✓" : "Kudos", {
      variant: work.userState.kudosed ? "tonal" : "outlined",
      attrs: { disabled: work.userState.kudosed ? "" : null },
      onClick: () => runToggle(kudosBtn, async () => {
        const res = await api.ao3.kudos(work.id);
        work.userState.kudosed = true;
        return res?.outcome?.already ? (res?.outcome?.message || "You already left kudos on AO3") : "Kudos sent on AO3";
      }, "Kudos sent on AO3"),
    });

    const subBtn = button(work.userState.subscribed ? "Subscribed" : "Subscribe", {
      variant: work.userState.subscribed ? "tonal" : "outlined",
      onClick: () => runToggle(subBtn, async () => {
        if (work.userState.subscribed) {
          const res = await api.ao3.unsubscribe(work.id);
          work.userState.subscribed = false;
          return res?.message || "Unsubscribed from work";
        }
        const res = await api.ao3.subscribe(work.id, { title: work.title });
        work.userState.subscribed = true;
        return res?.outcome?.message || "Subscribed to work";
      }, "Subscription updated"),
    });

    const bmBtn = button(work.userState.bookmarkId ? "Bookmarked" : "Bookmark", {
      variant: work.userState.bookmarkId ? "tonal" : "outlined",
      onClick: () => openBookmarkDialog(ctx, work, {
        onChanged: (out) => {
          work.userState.bookmarkId = out?.bookmark_id ?? out?.id ?? work.userState.bookmarkId ?? "saved";
          if (out?.bookmark) work.userState.bookmark = out.bookmark;
          renderWriteControls();
        },
      }),
    });

    const laterBtn = button(work.userState.markedForLater ? "Mark Read" : "Later", {
      variant: work.userState.markedForLater ? "tonal" : "outlined",
      onClick: () => runToggle(laterBtn, async () => {
        if (work.userState.markedForLater) {
          await api.ao3.markAsRead(work.id);
          work.userState.markedForLater = false;
        } else {
          await api.ao3.markForLater(work.id);
          work.userState.markedForLater = true;
        }
      }, work.userState.markedForLater ? "Marked as read" : "Marked for later"),
    });

    writeControlsWrap.append(kudosBtn, subBtn, bmBtn, laterBtn);
  }

  function renderTranslateControls() {
    clear(translateControlsWrap);
    if (!translationAllowed()) return;
    const ch = chapterCache.get(currentChapter);
    const hasTranslation = Boolean(ch?.translatedHtml);
    const isRunning = translationJob?.status === "running" || translationJob?.status === "queued";

    if (hasTranslation) {
      const toggleBtn = button(showTranslated ? "Show Original" : "Show Translated", {
        variant: "tonal",
        icon: "switch",
        onClick: () => void toggleTranslationView(!showTranslated),
      });
      translateControlsWrap.append(toggleBtn);
    }

    const trBtn = button(isRunning ? "Translating…" : (hasTranslation ? "Retranslate" : "Translate"), {
      variant: hasTranslation ? "outlined" : "tonal",
      attrs: { disabled: isRunning ? "" : null },
      onClick: () => void startTranslation(),
    });
    const settingsBtn = button("", {
      variant: "text",
      icon: "settings",
      attrs: { "aria-label": "Translation settings" },
      onClick: () => openTranslateSettingsDialog(ctx),
    });
    translateControlsWrap.append(trBtn, settingsBtn);
  }

  function syncTranslationBanner() {
    clear(trBanner);
    const ch = chapterCache.get(currentChapter);
    const isRunning = translationJob?.status === "running" || translationJob?.status === "queued";

    if (isRunning) {
      const pctVal = Number(translationJob.pct) || 0;
      const chunkText = translationJob.totalChunks
        ? ` (${translationJob.completedChunks ?? 0}/${translationJob.totalChunks} chunks)`
        : "";
      const cancelBtn = button("Cancel", {
        variant: "outlined",
        icon: "close",
        onClick: async () => {
          cancelBtn.disabled = true;
          try {
            await api.ao3.translation.cancel(workId, currentChapter);
            translationJob = null;
            ctx.shell.notify("Translation cancelled");
            syncTranslationBanner();
            renderTranslateControls();
          } catch (error) {
            ctx.shell.notify(ao3ErrorText(error), { error: true });
            cancelBtn.disabled = false;
          }
        },
      });
      trBanner.hidden = false;
      trBanner.append(
        h("div", { class: "ao3-tr-banner__progress" },
          h("span", { text: `Translating chapter ${currentChapter}${chunkText}…` }),
          progressLinear(pctVal, "Translation progress"),
        ),
        cancelBtn,
      );
      return;
    }

    if (showTranslated && ch?.translatedHtml) {
      const lang = ch.translationLang || "translated";
      trBanner.hidden = false;
      trBanner.setAttribute("lang", lang);
      trBanner.append(
        h("div", { class: "ao3-tr-banner__info" },
          badge(`Machine translation · ${lang}`, "warn"),
          h("span", { class: "muted", text: "Automated output may contain inaccuracies." }),
        ),
        button("View Original", {
          variant: "outlined",
          icon: "switch",
          onClick: () => void toggleTranslationView(false),
        }),
      );
      return;
    }

    trBanner.hidden = true;
    trBanner.removeAttribute("lang");
  }

  function syncNotesPanel() {
    const ch = chapterCache.get(currentChapter);
    clear(notesPanel);
    const summaryHtml = (showTranslated && ch?.translatedSummaryHtml) ? ch.translatedSummaryHtml : ch?.summaryHtml;
    const beforeHtml = (showTranslated && ch?.translatedNotesBeforeHtml) ? ch.translatedNotesBeforeHtml : ch?.notesBeforeHtml;
    const afterHtml = (showTranslated && ch?.translatedNotesAfterHtml) ? ch.translatedNotesAfterHtml : ch?.notesAfterHtml;
    const hasMeta = work.authors.length > 0 || work.fandoms.length > 0 || work.relationships.length > 0 || work.additionalTags.length > 0;
    const hasNotes = Boolean(summaryHtml || beforeHtml || afterHtml || hasMeta);
    notesToggleBtn.disabled = !hasNotes;
    if (!hasNotes) {
      notesOpen = false;
      notesPanel.hidden = true;
      notesToggleBtn.setAttribute("aria-expanded", "false");
      return;
    }
    const closeNotesBtn = button("Close", {
      variant: "text", icon: "close",
      onClick: () => {
        notesOpen = false;
        notesPanel.hidden = true;
        notesToggleBtn.setAttribute("aria-expanded", "false");
      },
    });
    notesPanel.append(h("div", { class: "ao3-row-between" }, h("h2", { class: "settings-card__title", text: `Chapter ${currentChapter} info & notes` }), closeNotesBtn));
    if (hasMeta) {
      const chips = h("div", { class: "ao3-tag-flow" },
        ...work.fandoms.map((t) => renderTagChip(t, "fandom")),
        ...work.relationships.slice(0, 4).map((t) => renderTagChip(t, "relationship")),
        ...work.characters.slice(0, 4).map((t) => renderTagChip(t, "character")),
        ...work.additionalTags.slice(0, 6).map((t) => renderTagChip(t, "freeform")),
      );
      notesPanel.append(h("div", { class: "ao3-reader-work-meta" }, renderAuthorLinks(work.authors), chips));
    }
    const appendBlock = (title, html) => {
      if (!html) return;
      const body = h("div", { class: "ao3-prose-snippet" });
      renderSanitizedHtml(body, html);
      notesPanel.append(h("div", { class: "ao3-note-block" }, h("h3", { class: "field__label", text: title }), body));
    };
    appendBlock("Chapter Summary", summaryHtml);
    appendBlock("Beginning Notes", beforeHtml);
    appendBlock("End Notes", afterHtml);
  }

  function syncProseLang() {
    const prose = mountHost.querySelector("#novel-prose");
    if (!prose) return;
    const ch = chapterCache.get(currentChapter);
    const lang = showTranslated && ch?.translationLang ? ch.translationLang : work.language;
    if (lang) prose.setAttribute("lang", lang);
    else prose.removeAttribute("lang");
  }

  async function loadChapterData(idx, { forceRefresh = false } = {}) {
    if (!forceRefresh && chapterCache.has(idx)) return chapterCache.get(idx);
    const raw = await api.ao3.chapter(workId, idx, { signal: ctx.signal });
    const data = normalizeChapterData(raw, idx);
    chapterCache.set(idx, data);
    return data;
  }

  async function startTranslation() {
    translationJob = { status: "running", pct: 0, completedChunks: 0, totalChunks: 0 };
    syncTranslationBanner();
    renderTranslateControls();
    try {
      const res = await api.ao3.translation.start(workId, currentChapter, {});
      if (res?.translated_html || res?.chapter?.translated_html || res?.status === "completed") {
        translationJob = null;
        await loadChapterData(currentChapter, { forceRefresh: true });
        await toggleTranslationView(true);
      }
    } catch (error) {
      translationJob = null;
      ctx.shell.notify(ao3ErrorText(error), { error: true });
      syncTranslationBanner();
      renderTranslateControls();
    }
  }

  /* ---- SSE listener for live `ao3_translation` events ---- */
  function onSseEvent(event) {
    if (disposed) return;
    const detail = event?.detail;
    if (!detail || detail.type !== "ao3_translation") return;
    const p = detail.payload ?? {};
    const evWorkId = String(p.work_id ?? p.ao3_work_id ?? p.workId ?? "");
    const evChapter = Number(p.chapter_idx ?? p.chapterIdx ?? p.chapter ?? 0);
    if (evWorkId && evWorkId !== workId) return;
    if (evChapter && evChapter !== currentChapter) return;

    const status = String(p.status ?? p.state ?? "running").toLowerCase();
    if (status === "completed" || status === "done") {
      translationJob = null;
      ctx.shell.notify(`Chapter ${currentChapter} translation ready`);
      void (async () => {
        try {
          await loadChapterData(currentChapter, { forceRefresh: true });
          if (!disposed) await toggleTranslationView(true);
        } catch (error) {
          ctx.shell.notify(ao3ErrorText(error), { error: true });
        }
      })();
      return;
    }
    if (status === "failed" || status === "error" || status === "cancelled" || status === "canceled") {
      translationJob = null;
      if (status === "failed" || status === "error") {
        ctx.shell.notify(p.error || p.message || "Translation failed", { error: true });
      }
      syncTranslationBanner();
      renderTranslateControls();
      return;
    }

    const total = Number(p.total_chunks ?? p.totalChunks ?? 0) || 0;
    const done = Number(p.completed_chunks ?? p.completedChunks ?? 0) || 0;
    const pctVal = p.pct !== undefined ? Number(p.pct) : (total > 0 ? Math.round((done / total) * 100) : 0);
    translationJob = {
      status: "running",
      pct: Math.max(0, Math.min(100, pctVal)),
      completedChunks: done,
      totalChunks: total,
      targetLang: p.target_lang ?? p.targetLang ?? null,
    };
    syncTranslationBanner();
    renderTranslateControls();
  }
  window.addEventListener("luthesca:sse-event", onSseEvent);

  /* ---- Custom fetch adapter for mountNovelReader ---- */
  async function ao3ReaderFetch(url, init = {}) {
    const urlStr = String(url ?? "");
    const method = String(init.method ?? "GET").toUpperCase();

    // Forward reading preference saves to the account-level `/api/v1/prefs` endpoint
    if (method === "PATCH" && /\/prefs(?:\?|$)/.test(urlStr)) {
      return fetch("/api/v1/prefs", init);
    }

    // Intercept reading progress saves and forward to api.ao3.saveProgress
    if (method === "PUT" && /\/progress\//.test(urlStr)) {
      let payload = {};
      try { payload = typeof init.body === "string" ? JSON.parse(init.body) : (init.body ?? {}); } catch { payload = {}; }
      lastProgress = payload;
      await api.ao3.saveProgress(workId, payload);
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json; charset=utf-8" },
      });
    }

    // Intercept chapter loads and return Original or Translated HTML
    const chMatch = urlStr.match(/\/chapters\/(\d+)/);
    if (method === "GET" && chMatch) {
      const idx = Number(chMatch[1]) || 1;
      const ch = await loadChapterData(idx);
      if (!userChoseLang && ch.translatedHtml) {
        showTranslated = true;
      }
      const html = (showTranslated && ch.translatedHtml) ? ch.translatedHtml : ch.bodyHtml;
      if (idx === currentChapter) {
        syncNotesPanel();
        syncTranslationBanner();
        renderTranslateControls();
      }
      return new Response(JSON.stringify({ html: html || "<p>(Empty chapter)</p>", title: ch.title }), {
        status: 200,
        headers: { "content-type": "application/json; charset=utf-8" },
      });
    }

    return fetch(url, init);
  }

  /* ---- Mount / remount mountNovelReader ---- */
  async function mountEngine({ chapterIdx = currentChapter, initialAnchor = null } = {}) {
    const seq = ++mountSeq; // newest mount owns the handle; older resolves self-destruct
    if (readerHandle) { try { readerHandle.destroy(); } catch { /* ignore */ } readerHandle = null; }
    const { mountNovelReader } = await import("../reader_novel.js");
    if (seq !== mountSeq || disposed) return;
    // Per-mount slot: a superseded mount's destroy() only clears its own detached slot.
    const slot = h("div", { class: "ao3-reader-mount__slot" }); mountHost.replaceChildren(slot);
    const handle = await mountNovelReader({
      root: slot,
      apiBase: AO3_API_BASE,
      workId: work.id,
      chapterIdx,
      mode: readerModeFromPrefs(ctx.account?.prefs),
      accountId: ctx.account?.id ?? null,
      cache: null,
      csrfToken: ctx.api?.getCsrfToken?.() ?? undefined,
      work: adaptedWork,
      prefs: ctx.account?.prefs ?? null,
      progress: work.progress,
      initialAnchor,
      signal: ctx.signal,
      fetch: ao3ReaderFetch,
      onFetchImage: async (url) => {
        const res = await api.ao3.fetchImage(work.id, url);
        return res?.url ?? null;
      },
      onPrefs: (patch) => {
        if (ctx.account && patch && typeof patch === "object") {
          ctx.account.prefs = {
            ...(ctx.account.prefs ?? {}),
            ...patch,
            reader: { ...(ctx.account.prefs?.reader ?? {}), ...(patch.reader ?? {}) },
          };
        }
      },
      onProgress: (payload) => {
        if (payload) lastProgress = payload;
      },
      onChapter: (idx) => {
        currentChapter = idx;
        chapterSelect.value = String(idx);
        translationJob = null;
        try {
          history.replaceState({}, "", `/ao3/read/${encodeURIComponent(work.id)}/${idx}`);
        } catch { /* ignore */ }
        syncNotesPanel();
        syncTranslationBanner();
        renderTranslateControls();
        syncProseLang();
      },
      onBack: () => ctx.navigate(`/ao3/works/${encodeURIComponent(work.id)}`),
    });
    if (seq !== mountSeq || disposed) { try { handle.destroy?.(); } catch { /* superseded */ } return; }
    readerHandle = handle;
    syncNotesPanel();
    syncTranslationBanner();
    renderTranslateControls();
    syncProseLang();
  }

  async function toggleTranslationView(nextTranslated) {
    const anchor = readerHandle?.getAnchor?.() ?? null;
    userChoseLang = true;
    showTranslated = Boolean(nextTranslated);
    await mountEngine({
      chapterIdx: currentChapter,
      initialAnchor: anchor ? { blockIdx: anchor.block_idx ?? 0, charOffset: anchor.char_offset ?? 0 } : null,
    });
  }

  /* ---- Cached Comments Drawer ---- */
  function openCommentsDrawer() {
    const dialog = h("dialog", { class: "dialog ao3-drawer", attrs: { "aria-labelledby": "ao3-comments-title" } });
    const body = h("div", { class: "dialog__body stack" });
    const footer = h("div", { class: "dialog__actions" });
    let pageNum = 1;
    let allComments = [];
    let hasMore = false;

    const close = () => {
      if (dialog.open) dialog.close();
      dialog.remove();
    };

    const headActions = h("div", { class: "ao3-actions-row" },
      writesAllowed()
        ? button("Post comment", {
          variant: "filled",
          icon: "plus",
          onClick: () => handlePostComment(null, null),
        })
        : null,
      button("Close", { variant: "text", icon: "close", onClick: close }),
    );

    dialog.append(
      h("div", { class: "dialog__header ao3-row-between" },
        h("h2", { class: "dialog__heading", id: "ao3-comments-title", text: `Comments · Ch. ${currentChapter}` }),
        headActions,
      ),
      body,
      footer,
    );
    dialog.addEventListener("cancel", (event) => {
      event.preventDefault();
      close();
    });
    document.body.append(dialog);
    dialog.showModal();

    async function loadComments({ reset = false } = {}) {
      if (reset) {
        pageNum = 1;
        allComments = [];
      }
      if (pageNum === 1) {
        clear(body);
        body.append(h("p", { class: "muted", text: "Loading comments…" }));
      }
      try {
        const raw = await api.ao3.comments(workId, { chapter_idx: currentChapter, page: pageNum });
        const list = Array.isArray(raw) ? raw : (Array.isArray(raw?.comments) ? raw.comments : []);
        allComments = reset ? list : [...allComments, ...list];
        hasMore = Boolean(raw?.has_more ?? raw?.hasMore);
        renderComments();
      } catch (error) {
        clear(body);
        body.append(errorState({ title: "Could not load comments", text: ao3ErrorText(error), onRetry: () => loadComments({ reset: true }) }));
      }
    }

    function isOwnComment(comment) {
      if (!session.usable || !session.username) return false;
      const me = session.username.toLowerCase();
      const login = String(comment?.author_login ?? comment?.authorLogin ?? "").toLowerCase();
      const author = String(comment?.author ?? "").toLowerCase();
      return (login && login === me) || (author && (author === me || author.includes(`(${me})`)));
    }

    function commentHasReplies(comment) {
      const id = String(comment?.comment_id ?? comment?.id ?? "");
      if (!id) return false;
      return allComments.some((other) => String(other?.parent_id ?? other?.parentId ?? "") === id);
    }

    function renderComments() {
      clear(body);
      clear(footer);
      if (allComments.length === 0) {
        body.append(emptyState({
          title: "No comments yet",
          text: writesAllowed() ? "Be the first to leave a comment on this chapter." : "No cached comments found for this chapter.",
          icon: "book",
        }));
        return;
      }

      const listEl = h("ol", { class: "ao3-comment-list" });
      for (const c of allComments) {
        const cid = String(c?.comment_id ?? c?.id ?? "");
        const depth = Math.min(4, Math.max(0, Number(c?.depth) || 0));
        const author = String(c?.author ?? "Guest");
        const posted = c?.posted_at ?? c?.postedAt ?? "";
        const edited = c?.edited_at ?? c?.editedAt ?? "";
        const own = isOwnComment(c);
        const hasReplies = commentHasReplies(c);

        const bodyEl = h("div", { class: "ao3-prose-snippet" });
        renderSanitizedHtml(bodyEl, c?.body_html ?? c?.bodyHtml ?? c?.body ?? "");

        const rowActions = h("div", { class: "ao3-comment__actions" });
        if (writesAllowed() && cid) {
          rowActions.append(
            button("Reply", { variant: "text", onClick: () => handlePostComment(cid, author) }),
          );
          if (own && !hasReplies) {
            rowActions.append(
              button("Edit", { variant: "text", onClick: () => handleEditComment(cid, bodyEl.textContent || "") }),
            );
          }
          if (own) {
            rowActions.append(
              button("Delete", { variant: "text", onClick: () => handleDeleteComment(cid) }),
            );
          }
        }

        const item = h("li", { class: `ao3-comment ao3-comment--d${depth}` },
          h("div", { class: "ao3-comment__meta" },
            h("strong", { text: author }),
            own ? badge("You", "ok") : null,
            posted ? h("span", { class: "muted", text: posted }) : null,
            edited ? h("span", { class: "muted", text: `(edited ${edited})` }) : null,
          ),
          bodyEl,
          rowActions.childNodes.length > 0 ? rowActions : null,
        );
        listEl.append(item);
      }
      body.append(listEl);

      if (hasMore) {
        footer.append(button("Load more comments", {
          variant: "tonal",
          onClick: () => { pageNum += 1; void loadComments(); },
        }));
      }
    }

    async function runCommentMutation(dialogOpts, apiFn, okMsg) {
      const res = await confirmActionDialog(dialogOpts);
      if (!res.confirmed) return;
      try {
        await apiFn(res.values);
        ctx.shell.notify(okMsg);
        await loadComments({ reset: true });
      } catch (error) {
        ctx.shell.notify(ao3ErrorText(error), { error: true });
      }
    }

    const handlePostComment = (parentId, replyToAuthor) => runCommentMutation({
      title: parentId ? "Reply to comment on AO3" : "Post comment on AO3",
      targetLabel: parentId
        ? `Replying to ${replyToAuthor || "comment"} (#${parentId}) on “${work.title}”`
        : `Posting comment on “${work.title}” (Chapter ${currentChapter})`,
      message: "Confirm before submitting this comment to AO3.",
      confirmText: parentId ? "Post reply" : "Post comment",
      extraFields: [{ name: "body", type: "textarea", label: "Comment", placeholder: "Write your comment…", required: true, rows: 4 }],
    }, (v) => api.ao3.postComment(workId, { body: v.body, chapter_idx: currentChapter, ...(parentId ? { parent_id: parentId } : {}) }),
    parentId ? "Reply posted on AO3" : "Comment posted on AO3");

    const handleEditComment = (commentId, currentText) => runCommentMutation({
      title: "Edit your AO3 comment",
      targetLabel: `Editing your comment #${commentId} on “${work.title}”`,
      message: "Only comments without replies can be edited on AO3.",
      confirmText: "Save edit",
      extraFields: [{ name: "body", type: "textarea", label: "Updated comment", value: currentText, required: true, rows: 4 }],
    }, (v) => api.ao3.updateComment(commentId, { body: v.body }), "Comment updated on AO3");

    const handleDeleteComment = (commentId) => runCommentMutation({
      title: "Delete your AO3 comment",
      targetLabel: `Deleting your comment #${commentId} on “${work.title}”`,
      message: "This will permanently delete your comment on AO3.",
      confirmText: "Delete comment",
      destructive: true,
    }, () => api.ao3.deleteComment(commentId), "Comment deleted on AO3");

    void loadComments({ reset: true });
  }

  /* ---- Flush AO3 progress on pagehide / dispose ---- */
  const onPageHide = () => {
    if (!lastProgress) return;
    // Unload path: sendBeacon (+ `?csrf_token=`) cannot be aborted like a fetch.
    const token = ctx.api?.getCsrfToken?.() ?? api.getCsrfToken?.() ?? null;
    const base = `/api/v1/ao3/works/${encodeURIComponent(String(workId))}/progress`;
    const body = new Blob([JSON.stringify(lastProgress)], { type: "application/json" });
    try { if (navigator.sendBeacon?.(token ? `${base}?csrf_token=${encodeURIComponent(token)}` : base, body)) return; } catch { /* keepalive PUT */ }
    void api.ao3.saveProgress(workId, lastProgress).catch(() => {}); // keepalive: true
  };
  window.addEventListener("pagehide", onPageHide);

  const dispose = () => {
    if (disposed) return;
    disposed = true; mountSeq += 1;
    window.removeEventListener("luthesca:sse-event", onSseEvent);
    window.removeEventListener("pagehide", onPageHide);
    if (lastProgress) void api.ao3.saveProgress(workId, lastProgress).catch(() => {}); // keepalive: true
    try { readerHandle?.destroy?.(); } catch { /* ignore */ }
    readerHandle = null;
  };
  ctx.onDispose(dispose);

  renderWriteControls();
  renderTranslateControls();
  await mountEngine({ chapterIdx: currentChapter });
  return dispose;
}

export default renderAo3Reader;
