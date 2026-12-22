/**
 * Luthesca — Work detail hero (`/works/:id`).
 *
 * Extracted from `series.js` to keep both modules under the 800-LOC ceiling.
 * Owns the cover/title/metadata hero, the reading-actions split button, the
 * W3-W1 like toggle and translate entry point, the "Series" metadata row, the
 * shared chapter-count helper and the Add-to-collection dialog.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { createGeneratedCover } from "./generated_cover.js";
import {
  buildTranslateMenuItems,
  openTranslateSettingsDialog,
  openTranslateWorkDialog,
} from "./ao3_translate.js";
import {
  badge,
  button,
  formatLabel,
  formatTime,
  h,
  mediaTypeLabel,
  pct,
  progressLinear,
  splitButtonMenu,
  svg,
} from "./ui.js";
import { isWorkRead, setWorkReadState } from "./read_actions.js";

export function buildHero(work, ctx, trState, likeState) {
  const hero = h("div", { class: "series-hero" });
  const cover = h("div", { class: "series-hero__cover" });
  const frame = h("div", { class: "hero-cover" });
  const activeTitle = (trState?.showTranslatedMeta && work.translation?.title) || work.title;
  frame.append(createGeneratedCover({ id: work.id, title: activeTitle, author: work.author, badgeText: formatLabel(work.format) }));
  if (work.coverUrl || work.id) {
    const revision = work.updatedAt ? String(work.updatedAt).slice(-8) : undefined;
    const image = h("img", {
      src: work.coverUrl || api.coverUrl(work.id, "full", revision),
      alt: `Cover of ${activeTitle}`,
      loading: "eager",
      decoding: "async",
    });
    image.addEventListener("error", () => image.remove(), { once: true });
    frame.append(image);
  }
  cover.append(frame);
  hero.append(cover);

  const translated = Boolean(work.translation);
  const trLang = work.translation?.targetLang ?? null;
  const heading = h("div", {});
  heading.append(h("h1", {
    class: "series-hero__title",
    text: activeTitle,
    attrs: { lang: trState?.showTranslatedMeta && work.translation?.title && trLang ? trLang : null },
  }));
  const subtitleBits = [];
  if (work.author) subtitleBits.push(work.author);
  subtitleBits.push(mediaTypeLabel(work.mediaType));
  heading.append(h("p", { class: "page-subtitle", text: subtitleBits.join(" · ") }));
  const chapterInfo = chapterSummary(work);
  const tags = h("div", { class: "tag-row" });
  tags.append(badge(formatLabel(work.format)));
  tags.append(badge(`${chapterInfo.rows} ${chapterInfo.rows === 1 ? "chapter" : "chapters"}`));
  if (work.pageCount) tags.append(badge(`${work.pageCount} pages`));
  if (work.language) tags.append(badge(work.language));
  if (translated && trState?.showTranslatedMeta) {
    tags.append(badge(trLang ? `Translated · ${trLang}` : "Translated", "primary"));
  }
  for (const tag of work.tags.slice(0, 4)) tags.append(badge(tag));
  heading.append(tags);
  hero.append(heading);

  // Continue split button (§B.1.3 L filled): [ ▶ Continue Ch. N · X% | ▾ ]
  const progress = work.progress;
  const startChapter = progress?.chapterIdx ?? 1;
  const overallPct = pct(progress);
  const continueLabel = progress && overallPct > 0
    ? `Continue Ch. ${startChapter} · ${Math.round(overallPct)}%`
    : "Start reading";
  const isPages = work.renderPipeline === "pages" && work.format !== "pdf";
  const isCompleted = Boolean(work.progress?.completed);
  const isRunning = trState?.job?.status === "running";

  const menuItems = [];
  if (translated && !isPages) {
    menuItems.push({
      value: "read-original",
      label: work.language ? `Original Language (${work.language})` : "Original Language",
      icon: "book",
      onSelect: () => ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${startChapter}&lang=original`),
    });
  }
  if (work.translation && (work.translation.title || work.translation.summaryHtml)) {
    menuItems.push({
      value: "toggle-meta-lang",
      label: trState?.showTranslatedMeta ? "Show original title & summary" : "Show translated title & summary",
      icon: "switch",
      onSelect: () => trState?.toggleMeta(),
    });
  }
  if (trState?.canTranslate) {
    if (menuItems.length > 0) menuItems.push({ divider: true });
    menuItems.push(...buildTranslateMenuItems({
      workTitle: work.title,
      chapterCount: Math.max(chapterInfo.rows || 1, work.chapterCount || 1),
      translatedChapters: work.translation?.translatedChapters ?? [],
      isTranslated: translated,
      isRunning,
      onStartScope: (scope) => void trState.start(startChapter, scope),
      onCancel: () => void trState.cancel(),
      onSettings: () => openTranslateSettingsDialog(ctx, { onSaved: () => ctx.rerender?.() }),
    }));
  }
  if (menuItems.length > 0) menuItems.push({ divider: true });
  menuItems.push(
    {
      value: "start",
      label: isPages ? "Start from Page 1" : "Start from Chapter 1",
      icon: "play",
      onSelect: () => ctx.navigate(isPages
        ? `/reader/${encodeURIComponent(work.id)}?page=0`
        : `/reader/${encodeURIComponent(work.id)}?chapter=1`),
    },
    {
      value: "jump",
      label: "Jump to chapter…",
      icon: "toc",
      onSelect: () => {
        const chapterRow = document.querySelector(".chapter-row");
        if (chapterRow) {
          chapterRow.scrollIntoView({ behavior: "smooth", block: "center" });
          chapterRow.focus({ preventScroll: true });
        } else {
          const target = work.chapters.find((chapter) => chapter.idx === startChapter) ?? work.chapters[0];
          ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${target?.idx ?? 1}`);
        }
      },
    },
    {
      value: "collect",
      label: "Add to collection…",
      icon: "collections",
      onSelect: () => void openAddToCollectionDialog(work, ctx),
    },
    {
      value: isCompleted ? "unread" : "complete",
      label: isCompleted ? "Mark as unread" : "Mark complete",
      icon: "check",
      onSelect: async () => {
        const markRead = !isCompleted;
        try {
          await setWorkReadState(work, markRead);
          ctx.shell.notify(`Marked “${work.title}” as ${markRead ? "read" : "unread"}`);
          ctx.rerender?.();
        } catch (error) {
          ctx.shell.reportError(error, `Could not mark this title ${markRead ? "complete" : "unread"}`);
        }
      },
    },
  );

  const splitMenu = splitButtonMenu({
    id: `menu-series-actions-${safeId(work.id)}`,
    variant: "filled",
    size: "l",
    groupLabel: "Reading actions",
    triggerLabel: "More reading actions",
    mainLabel: continueLabel,
    mainIcon: "play",
    onMainClick: () => ctx.navigate(`/reader/${encodeURIComponent(work.id)}?chapter=${startChapter}`),
    items: menuItems,
  });
  const completed = isWorkRead(work);
  const readToggle = h("button", {
    class: `button ${completed ? "button--tonal series-hero__read-btn is-read" : "button--outlined series-hero__read-btn"}`,
    type: "button",
    attrs: {
      "aria-pressed": String(completed),
      "aria-label": completed ? `Mark ${work.title} as unread` : `Mark ${work.title} as read`,
    },
  }, svg("check"), h("span", { text: completed ? "Read" : "Mark read" }));
  readToggle.addEventListener("click", async () => {
    readToggle.disabled = true;
    try {
      await setWorkReadState(work, !completed);
      ctx.shell.notify(`Marked “${work.title}” as ${completed ? "unread" : "read"}`);
      ctx.rerender?.();
    } catch (error) {
      ctx.shell.reportError(error, "Could not update reading status");
      readToggle.disabled = false;
    }
  });
  // W3-W1: per-account like toggle, matching Mobile's heart button on the
  // work detail hero (`GET/PUT/DELETE /api/v1/works/{id}/like`).
  const like = likeState ?? { liked: false };
  const likeButton = h("button", {
    class: "icon-button series-hero__like",
    type: "button",
    attrs: {
      "aria-pressed": String(Boolean(like.liked)),
      "aria-label": like.liked ? `Remove like from ${activeTitle}` : `Like ${activeTitle}`,
      "data-tooltip": like.liked ? "Remove like" : "Like",
    },
  }, svg(like.liked ? "heart" : "heart-outline"));
  const syncLikeButton = () => {
    const liked = Boolean(like.liked);
    const icon = likeButton.querySelector("use");
    if (icon) icon.setAttribute("href", liked ? "#i-heart" : "#i-heart-outline");
    likeButton.setAttribute("aria-pressed", String(liked));
    likeButton.setAttribute("aria-label", liked ? `Remove like from ${activeTitle}` : `Like ${activeTitle}`);
    likeButton.setAttribute("data-tooltip", liked ? "Remove like" : "Like");
  };
  likeButton.addEventListener("click", async () => {
    if (like.busy) return;
    like.busy = true;
    likeButton.disabled = true;
    const next = !like.liked;
    try {
      const res = next ? await api.works.like(work.id) : await api.works.unlike(work.id);
      like.liked = Boolean(res?.liked ?? next);
      syncLikeButton();
      ctx.shell?.notify?.(like.liked ? `Liked “${activeTitle}”` : `Removed “${activeTitle}” from Likes`);
    } catch (error) {
      ctx.shell?.reportError?.(error, "Could not update like");
    } finally {
      like.busy = false;
      likeButton.disabled = false;
    }
  });
  const actions = h("div", { class: "series-hero__actions" }, splitMenu.owner, likeButton, readToggle);
  // W3-W1: surface the translate action directly on the work hero (Mobile
  // shows a "Translate" chip) when the work is translatable and not yet
  // translated; translated works keep the re-translate/remaining menu items.
  if (trState?.canTranslate && !translated && !isRunning) {
    const count = Math.max(chapterInfo.rows || 1, work.chapterCount || 1);
    const translateBtn = button("Translate", {
      variant: "outlined",
      icon: "translate",
      onClick: () => openTranslateWorkDialog({
        workTitle: work.title,
        chapterCount: count,
        onChoose: (scope) => void trState.start(startChapter, scope),
      }),
    });
    actions.append(translateBtn);
  }
  hero.append(actions);

  const details = h("dl", { class: "info-grid" });
  const addInfo = (label, value) => {
    if (value === undefined || value === null || value === "") return;
    details.append(h("div", {}, h("dt", { text: label }), h("dd", { text: String(value) })));
  };
  const seriesRow = buildSeriesRow(work);
  if (seriesRow) details.append(seriesRow);
  addInfo("Format", formatLabel(work.format));
  addInfo("Pipeline", work.renderPipeline === "pages" ? "Fixed pages" : "Reflowable text");
  addInfo("Added", formatTime(work.addedAt, { relative: false }));
  addInfo("Updated", formatTime(work.updatedAt, { relative: false }));
  // F3 follow-up: the header chip and this row must agree. Both report the
  // materialized chapter rows (the list the reader can actually open); the raw
  // source spine count only appears when it differs, as an explicit hint.
  addInfo("Chapters", String(chapterInfo.rows || "—"));
  if (chapterInfo.delta) {
    addInfo("Source index", `${chapterInfo.raw} items (includes front/back matter)`);
  }
  if (progress) {
    addInfo("Progress", `${Math.round(overallPct)}%`);
    if (progress.updatedAt) addInfo("Last read", formatTime(progress.updatedAt));
  }
  hero.append(details);

  if (progress && overallPct > 0) {
    hero.append(progressLinear(overallPct, "Overall reading progress"));
  }
  return hero;
}

/**
 * F3/W2 — "Series" metadata row: `series_title` + a nicely formatted `#order`,
 * linked to the canonical series page (`/series/{id}`). The visible "Series"
 * label, the `#` marker and the underlined link are all non-colour cues.
 *
 * Defensive fallback: older rows without `series_id` render the same chip as
 * plain, non-interactive text instead of inventing a link target.
 */
function buildSeriesRow(work) {
  const title = String(work.seriesTitle ?? "").trim();
  if (!title) return null;
  const order = formatSeriesOrder(work.seriesOrder);
  const seriesId = String(work.seriesId ?? "").trim();
  const chip = seriesId
    ? h("a", {
      class: "series-link",
      attrs: {
        href: `/series/${encodeURIComponent(seriesId)}`,
        "aria-label": `Open series page: ${title}${order ? ` (${order} in the series)` : ""}`,
      },
    })
    : h("span", { class: "series-link series-link--static" });
  chip.append(svg("toc", "md-icon series-link__icon"));
  chip.append(h("span", { class: "series-link__title", text: title }));
  if (order) {
    chip.append(h("span", { class: "series-link__order", attrs: { "aria-hidden": "true" }, text: `#${order}` }));
  }
  return h("div", { class: "info-grid__row--wide" }, h("dt", { text: "Series" }), h("dd", {}, chip));
}

/**
 * Chapter count semantics (verification-report follow-up): `chapter_count` is
 * the raw source spine count and may exceed the materialized `chapters` rows
 * (image-only front/back matter). Every user-facing count reports the readable
 * rows; the raw count is surfaced only through `delta` as an explicit hint.
 */
export function chapterSummary(work) {
  const rows = Array.isArray(work.chapters) ? work.chapters.length : 0;
  const raw = Number(work.chapterCount) || 0;
  const total = rows || raw;
  return { rows: total, raw, delta: raw > rows && rows > 0 && raw !== total };
}

/** 2 → "2", 13.5 → "13.5"; null/zero, f64 noise and the 1e18 sort sentinel are dropped. */
function formatSeriesOrder(value) {
  if (value === null || value === undefined || value === "") return null;
  const order = Number(value);
  if (!Number.isFinite(order) || order === 0 || Math.abs(order) >= 1e6) return null;
  return String(Number(order.toFixed(2)));
}

async function openAddToCollectionDialog(work, ctx) {
  let rawCollections = [];
  try {
    rawCollections = await api.collections.list({ signal: ctx.signal });
  } catch (error) {
    ctx.shell.reportError(error, "Could not load your collections");
    return;
  }
  const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "add-collection-title" } });
  const body = h("div", { class: "dialog__body stack" });
  if (rawCollections.length === 0) {
    body.append(h("p", { class: "muted", text: "You have no collections yet. Create one on the Collections page first." }));
  } else {
    for (const col of rawCollections) {
      const row = h("button", {
        class: "button button--tonal",
        type: "button",
        text: String(col.name ?? col.title ?? "Untitled collection"),
        on: {
          click: async () => {
            try {
              const detail = await api.collections.get(col.id, { signal: ctx.signal });
              const existing = (Array.isArray(detail?.items) ? detail.items : [])
                .map((entry) => String(entry.work_id ?? entry.workId ?? entry.id ?? ""))
                .filter(Boolean);
              if (existing.includes(work.id)) {
                dialog.close();
                ctx.shell.notify(`“${work.title}” is already in “${col.name}”`);
                return;
              }
              await api.collections.patch(col.id, { items: [...existing, work.id] });
              dialog.close();
              ctx.shell.notify(`Added “${work.title}” to “${col.name}”`);
            } catch (error) {
              ctx.shell.reportError(error, "Could not update collection");
            }
          },
        },
      });
      body.append(row);
    }
  }
  dialog.append(
    h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "add-collection-title", text: "Add to collection" })),
    body,
    h("div", { class: "dialog__actions" }, h("button", { class: "button button--text", type: "button", text: "Close", on: { click: () => dialog.close() } })),
  );
  document.body.append(dialog);
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  dialog.showModal();
}

function safeId(value) {
  return String(value ?? "").replace(/[^a-zA-Z0-9_-]/g, "").slice(0, 48) || "work";
}
