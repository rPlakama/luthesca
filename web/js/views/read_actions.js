/**
 * Luthesca — Shared Suwayomi-style read-status, selection toolbar, chapter row,
 * and overflow menu helpers for Series Detail (`/series/:id`) and Work Detail
 * (`/works/:id`).
 */

import { api } from "../api.js";
import { initMenus } from "../components.js";
import { h, svg } from "./ui.js";

let menuSeq = 0;

/** Whether a work's progress marks it as completely read. */
export function isWorkRead(work) {
  return Boolean(work?.progress?.completed);
}

/** Whether a chapter is already read given the work's progress object. */
export function isChapterRead(progress, chapter) {
  if (progress?.completed) return true;
  const active = progress?.chapterIdx ?? null;
  if (active === null) return false;
  return chapter.idx < active || (chapter.idx === active && Number(progress?.pct ?? 0) >= 0.99);
}

/** Payload for marking a single work completely read. */
export function completePayloadFor(work) {
  const isPages = work.renderPipeline === "pages";
  return isPages
    ? {
      chapter_idx: Math.max(1, work.chapterCount || 1),
      page_idx: Math.max(0, (work.pageCount || 1) - 1),
      pct: 1,
      completed: true,
    }
    : {
      chapter_idx: Math.max(1, work.chapterCount || 1),
      pct: 1,
      completed: true,
    };
}

/** Marks a whole work read or unread and updates `work.progress` in place. */
export async function setWorkReadState(work, read) {
  if (read) {
    const res = await api.progress.put(work.id, completePayloadFor(work));
    work.progress = res?.progress ?? {
      chapterIdx: Math.max(1, work.chapterCount || 1),
      pageIdx: Math.max(0, (work.pageCount || 1) - 1),
      pct: 1,
      totalPct: 1,
      completed: true,
    };
  } else {
    await api.progress.clear(work.id);
    work.progress = null;
  }
}

/**
 * Sets chapter-level read progress for a text work.
 * When rewinding a completed work (marking a chapter unread), clears the
 * sticky `completed` flag first via `DELETE /api/v1/progress/{id}`.
 */
export async function setChapterReadBoundary(work, chapters, targetIdx, { markRead }) {
  const total = chapters.length;
  const lastIdx = chapters[total - 1]?.idx ?? total;
  const wasCompleted = Boolean(work.progress?.completed);

  if (markRead) {
    const isLast = targetIdx >= lastIdx;
    const res = await api.progress.put(work.id, {
      chapter_idx: targetIdx,
      pct: 1,
      completed: isLast,
    });
    work.progress = res?.progress ?? {
      chapterIdx: targetIdx,
      pct: 1,
      totalPct: targetIdx / Math.max(1, total),
      completed: isLast,
    };
    return;
  }

  // Marking `targetIdx` unread: rewind to the chapter before `targetIdx`, or clear.
  const pos = chapters.findIndex((c) => c.idx === targetIdx);
  const prevChapter = pos > 0 ? chapters[pos - 1] : null;
  if (wasCompleted || !prevChapter) {
    await api.progress.clear(work.id);
    work.progress = null;
  }
  if (prevChapter) {
    const res = await api.progress.put(work.id, {
      chapter_idx: prevChapter.idx,
      pct: 1,
      completed: false,
    });
    work.progress = res?.progress ?? {
      chapterIdx: prevChapter.idx,
      pct: 1,
      totalPct: prevChapter.idx / Math.max(1, total),
      completed: false,
    };
  }
}

/**
 * Shared selection + bulk Mark Read / Mark Unread toolbar used by both
 * Series Detail (works) and Work Detail (chapters).
 */
export function createSelectionToolbar({ ariaLabel, selectAllAriaLabel, onSelectAll, onMarkRead, onMarkUnread }) {
  const element = h("div", {
    class: "series-works-toolbar",
    attrs: { role: "toolbar", "aria-label": ariaLabel },
  });
  const selectAllInput = h("input", {
    class: "series-works-toolbar__checkbox",
    type: "checkbox",
    attrs: { "aria-label": selectAllAriaLabel },
  });
  const selectAllLabel = h("label", { class: "series-works-toolbar__select-all" },
    selectAllInput,
    h("span", { text: "Select all" }),
  );
  const markReadLabel = h("span", { text: "Mark all read" });
  const markReadBtn = h("button", { class: "button button--tonal", type: "button" }, svg("check"), markReadLabel);
  const markUnreadBtn = h("button", { class: "button button--text", type: "button", text: "Mark all unread" });
  element.append(selectAllLabel, markReadBtn, markUnreadBtn);

  selectAllInput.addEventListener("change", () => onSelectAll?.(selectAllInput.checked));
  markReadBtn.addEventListener("click", () => onMarkRead?.());
  markUnreadBtn.addEventListener("click", () => onMarkUnread?.());

  function sync({ totalCount, selectedCount, readCount, busy = false }) {
    selectAllInput.checked = totalCount > 0 && selectedCount === totalCount;
    selectAllInput.indeterminate = selectedCount > 0 && selectedCount < totalCount;
    if (selectedCount > 0) {
      markReadLabel.textContent = `Mark ${selectedCount} read`;
      markUnreadBtn.textContent = `Mark ${selectedCount} unread`;
    } else {
      markReadLabel.textContent = "Mark all read";
      markUnreadBtn.textContent = "Mark all unread";
    }
    markReadBtn.disabled = busy || totalCount === 0;
    markUnreadBtn.disabled = busy || (selectedCount === 0 && readCount === 0);
  }

  return { element, sync };
}

/** Shared chapter row link (`<a class="chapter-row">`) with read/current cues. */
export function buildChapterRowLink(workId, chapter, { isCurrent, isRead }) {
  const link = h("a", {
    class: "chapter-row",
    attrs: {
      href: `/reader/${encodeURIComponent(workId)}?chapter=${chapter.idx}`,
      "aria-current": isCurrent ? "true" : null,
    },
  });
  if (isCurrent) {
    link.append(svg("play", "chapter-row__cue"));
    link.append(h("span", { class: "visually-hidden", text: "Current chapter" }));
  } else if (isRead) {
    link.append(svg("check", "chapter-row__cue chapter-row__cue--read"));
  }
  link.append(h("span", { class: "chapter-row__index", text: String(chapter.idx).padStart(2, "0") }));
  link.append(h("span", { class: "chapter-row__text", text: chapter.title || `Chapter ${chapter.idx}` }));
  const meta = chapter.wordCount
    ? `${chapter.wordCount.toLocaleString()} words`
    : chapter.pageCount
      ? `${chapter.pageCount} pages`
      : "";
  if (meta) link.append(h("span", { class: "chapter-row__meta", text: meta }));
  return link;
}

/**
 * Builds a Suwayomi-style `⋮` overflow trigger + M3 `.rounded-menu` popover:
 *   - Select / Deselect
 *   - Mark as read / Mark as unread
 *   - Mark previous as read (optional)
 */
export function buildRowOverflowMenu({
  label,
  selected,
  read,
  canMarkPrevious = true,
  onSelect,
  onToggleRead,
  onMarkPreviousRead,
}) {
  menuSeq += 1;
  const menuId = `row-action-menu-${menuSeq}`;
  const trigger = h("button", {
    class: "icon-button row-menu__trigger",
    type: "button",
    attrs: {
      "data-menu-trigger": "",
      "aria-haspopup": "menu",
      "aria-expanded": "false",
      "aria-controls": menuId,
      "aria-label": `Actions for ${label}`,
      "data-tooltip": "More actions",
    },
  }, svg("dots"));

  const menu = h("div", {
    class: "rounded-menu row-menu__popover",
    id: menuId,
    popover: "",
    attrs: { role: "menu", "aria-label": `Actions for ${label}` },
  });

  const entries = [
    { value: "select", label: selected ? "Deselect" : "Select", icon: "check" },
    { value: "toggle-read", label: read ? "Mark as unread" : "Mark as read", icon: read ? "close" : "check" },
  ];
  if (canMarkPrevious) {
    entries.push({ value: "mark-prev", label: "Mark previous as read", icon: "check" });
  }

  for (const entry of entries) {
    const item = h("button", {
      class: "menu-item",
      type: "button",
      attrs: { role: "menuitem", "data-value": entry.value, tabindex: "-1" },
    }, svg(entry.icon, "menu-item__icon"), h("span", { class: "menu-item__text", text: entry.label }));
    menu.append(item);
  }

  menu.addEventListener("menuitemselect", (event) => {
    const action = event.detail?.value;
    if (action === "select") onSelect?.();
    else if (action === "toggle-read") onToggleRead?.();
    else if (action === "mark-prev") onMarkPreviousRead?.();
  });

  const owner = h("div", { class: "menu-owner row-menu" }, trigger, menu);
  if (typeof requestAnimationFrame === "function") {
    requestAnimationFrame(() => initMenus(owner));
  }
  return owner;
}
