/**
 * Luthesca — AO3 Work Detail view (`/ao3/works/:id`).
 *
 * Displays full AO3 work metadata, rating/warning/category/fandom/relationship/
 * character/freeform tags, sanitized summary, chapter list, "Add to Luthesca
 * Collection", "Refresh from AO3", and gated Reader Write buttons (Kudos,
 * Subscribe, Mark for Later, and confirmation-guarded Bookmark).
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { badge, button, clear, errorState, formatCount, formatTime, h, svg } from "./ui.js";
import { normalizeCollection } from "./normalize.js";
import {
  ao3ErrorText,
  confirmActionDialog,
  normalizeAo3Work,
  normalizeSession,
  openBookmarkDialog,
  renderSanitizedHtml,
  renderSessionBanner,
} from "./ao3_session.js";
import { renderAuthorLinks, renderTagChip } from "./ao3_cards.js";
import { applyWorkPalette, resolvedAppearanceMode } from "./wasm-client.js";

function tagGroup(label, tags, variant = "") {
  if (!Array.isArray(tags) || tags.length === 0) return null;
  const chips = h("div", { class: "ao3-chip-row" });
  for (const tag of tags) {
    chips.append(renderTagChip(tag, variant));
  }
  return h("div", { class: "ao3-tag-group" },
    h("span", { class: "ao3-tag-group__label", text: label }),
    chips,
  );
}

function statItem(label, value) {
  if (value === null || value === undefined || value === "") return null;
  return h("div", { class: "ao3-stat" },
    h("span", { class: "ao3-stat__value", text: String(value) }),
    h("span", { class: "ao3-stat__label", text: label }),
  );
}

async function openAddToCollectionDialog(ctx, work) {
  const dialog = h("dialog", { class: "dialog ao3-dialog", attrs: { "aria-labelledby": "ao3-col-title" } });
  const body = h("div", { class: "dialog__body stack" },
    h("p", { class: "muted", text: "Loading Luthesca collections…" }),
  );
  const close = () => {
    if (dialog.open) dialog.close();
    dialog.remove();
  };
  dialog.append(
    h("div", { class: "dialog__header" },
      h("h2", { class: "dialog__heading", id: "ao3-col-title", text: "Add to Luthesca collection" }),
    ),
    body,
    h("div", { class: "dialog__actions" },
      button("Close", { variant: "text", onClick: close }),
    ),
  );
  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  document.body.append(dialog);
  dialog.showModal();

  try {
    const raw = await api.collections.list({ signal: ctx.signal });
    const collections = raw.map(normalizeCollection).filter((c) => c.id);
    clear(body);
    if (collections.length === 0) {
      body.append(
        h("p", { class: "muted", text: "You don’t have any collections yet." }),
        button("Go to Collections", {
          variant: "tonal",
          icon: "collections",
          onClick: () => {
            close();
            ctx.navigate("/collections");
          },
        }),
      );
      return;
    }

    const list = h("div", { class: "ao3-collection-picker" });
    const ao3ItemKey = `ao3:${work.id}`;
    for (const col of collections) {
      const rowBtn = h("button", {
        class: "ao3-collection-row",
        type: "button",
        on: {
          click: async () => {
            rowBtn.disabled = true;
            try {
              const detail = await api.collections.get(col.id);
              const existing = (Array.isArray(detail?.items) ? detail.items : [])
                .map((entry) => {
                  if (typeof entry === "string") return entry;
                  const ao3Id = entry?.ao3_work_id ?? entry?.ao3WorkId;
                  if (ao3Id) return `ao3:${ao3Id}`;
                  return String(entry?.work_id ?? entry?.workId ?? entry?.id ?? "");
                })
                .filter(Boolean);
              if (existing.includes(ao3ItemKey)) {
                ctx.shell.notify(`“${work.title}” is already in “${col.name}”`);
                close();
                return;
              }
              await api.collections.patch(col.id, { items: [...existing, ao3ItemKey] });
              ctx.shell.notify(`Added “${work.title}” to “${col.name}”`);
              close();
            } catch (error) {
              ctx.shell.notify(ao3ErrorText(error), { error: true });
              rowBtn.disabled = false;
            }
          },
        },
      },
      svg("collections"),
      h("span", { class: "ao3-collection-row__name", text: col.name }),
      h("span", { class: "muted", text: `${col.itemCount} item${col.itemCount === 1 ? "" : "s"}` }),
      );
      list.append(rowBtn);
    }
    body.append(list);
  } catch (error) {
    clear(body);
    body.append(h("p", { class: "form-error", attrs: { role: "alert" }, text: ao3ErrorText(error) }));
  }
}

/** Renders `/ao3/works/:id`. */
export async function renderAo3Work(ctx) {
  clear(ctx.root);
  const workId = String(ctx.params.id ?? "").trim();
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page ao3-page" });
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("AO3 Work");

  if (!workId) {
    page.append(errorState({ title: "Missing AO3 work ID", text: "Provide a valid AO3 work ID." }));
    return;
  }

  let paletteHandle = null;
  ctx.onDispose(() => {
    paletteHandle?.destroy?.();
    paletteHandle = null;
  });
  void applyWorkPalette({ id: `ao3-${workId}` }, { mode: resolvedAppearanceMode() }).then((handle) => {
    if (ctx.signal?.aborted) { handle?.destroy?.(); return; }
    paletteHandle = handle;
  });

  let session = normalizeSession(null);
  let work = null;

  async function load({ refresh = false } = {}) {
    clear(page);
    page.append(h("p", { class: "muted", text: refresh ? "Refreshing work from AO3…" : "Loading AO3 work…" }));
    try {
      const workOpts = refresh
        ? { signal: ctx.signal, query: { refresh: "1" } }
        : { signal: ctx.signal };
      const [rawWork, rawSession] = await Promise.all([
        api.ao3.work(workId, workOpts),
        api.ao3.session.get({ signal: ctx.signal }).catch(() => null),
      ]);
      session = normalizeSession(rawSession);
      work = normalizeAo3Work(rawWork);
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(page);
      page.append(errorState({
        title: error?.status === 404 ? "AO3 work not found" : "Could not load AO3 work",
        text: ao3ErrorText(error),
        onRetry: () => load({ refresh }),
      }));
      return;
    }

    if (!work) {
      clear(page);
      page.append(errorState({ title: "Work unavailable", text: "The server returned an empty work payload." }));
      return;
    }

    ctx.setTitle(work.title);
    render();
  }

  function render() {
    clear(page);
    const writesAllowed = Boolean(ctx.features?.ao3WritesEnabled && session.usable);

    const banner = renderSessionBanner(session, ctx);
    if (banner) page.append(banner);

    const resumeChapter = Number(work.progress?.chapter_idx ?? work.progress?.chapterIdx ?? 0) || 0;
    const readHref = resumeChapter > 1
      ? `/ao3/read/${encodeURIComponent(work.id)}/${resumeChapter}`
      : `/ao3/read/${encodeURIComponent(work.id)}/1`;
    const readLabel = resumeChapter > 1 ? `Continue Ch. ${resumeChapter}` : "Read now";

    const refreshBtn = button("Refresh from AO3", {
      variant: "outlined",
      icon: "refresh",
      onClick: () => load({ refresh: true }),
    });
    const collectBtn = button("Add to collection", {
      variant: "outlined",
      icon: "collections",
      onClick: () => openAddToCollectionDialog(ctx, work),
    });

    const header = h("header", { class: "page-header" },
      h("div", { class: "page-header__text" },
        h("div", { class: "ao3-chip-row" },
          h("span", { class: "badge ao3-badge", text: `AO3 #${work.id}` }),
          work.rating ? badge(work.rating) : null,
          work.complete === true ? badge("Complete", "ok") : (work.complete === false ? badge("In progress", "warn") : null),
          work.restricted ? badge("Restricted", "warn") : null,
        ),
        h("h1", { class: "page-title", text: work.title }),
        renderAuthorLinks(work.authors, { className: "page-subtitle" }),
      ),
      h("div", { class: "page-actions" },
        button("Back", { variant: "text", icon: "back", onClick: () => ctx.navigate("/ao3") }),
        button(readLabel, { variant: "filled", icon: "play", onClick: () => ctx.navigate(readHref) }),
        collectBtn,
        refreshBtn,
      ),
    );
    page.append(header);

    // Stats strip
    const chaptersText = work.expectedChapters
      ? `${work.chapterCount} / ${work.expectedChapters}`
      : `${work.chapterCount} / ${work.complete ? work.chapterCount : "?"}`;
    const stats = h("section", { class: "ao3-stats-bar", attrs: { "aria-label": "Work statistics" } },
      statItem("Words", work.wordCount !== null ? formatCount(work.wordCount) : null),
      statItem("Chapters", chaptersText),
      statItem("Kudos", work.kudos !== null ? formatCount(work.kudos) : null),
      statItem("Bookmarks", work.bookmarks !== null ? formatCount(work.bookmarks) : null),
      statItem("Comments", work.commentCount !== null ? formatCount(work.commentCount) : null),
      statItem("Hits", work.hits !== null ? formatCount(work.hits) : null),
      statItem("Language", work.language),
      work.publishedAt ? statItem("Published", work.publishedAt) : null,
      work.updatedAt ? statItem("Updated", typeof work.updatedAt === "number" ? formatTime(work.updatedAt) : work.updatedAt) : null,
    );
    page.append(stats);

    // Reader Write bar
    if (writesAllowed) {
      page.append(buildWriteBar());
    } else if (ctx.features?.ao3WritesEnabled && !session.usable) {
      page.append(h("p", { class: "field__hint", text: "Sign in to AO3 to send kudos, bookmark, subscribe, or mark this work for later." }));
    }

    // Summary
    if (work.summary) {
      const summaryBody = h("div", { class: "ao3-prose-snippet" });
      renderSanitizedHtml(summaryBody, work.summary);
      page.append(
        h("section", { class: "settings-card", attrs: { "aria-label": "Summary" } },
          h("h2", { class: "settings-card__title", text: "Summary" }),
          summaryBody,
        ),
      );
    }

    // Tags
    const tagsCard = h("section", { class: "settings-card stack", attrs: { "aria-label": "Tags" } },
      h("h2", { class: "settings-card__title", text: "Tags & metadata" }),
      tagGroup("Rating", work.rating ? [work.rating] : [], "rating"),
      tagGroup("Archive Warnings", work.warnings, "warning"),
      tagGroup("Categories", work.categories),
      tagGroup("Fandoms", work.fandoms, "fandom"),
      tagGroup("Relationships", work.relationships, "relationship"),
      tagGroup("Characters", work.characters, "character"),
      tagGroup("Additional Tags", work.additionalTags, "freeform"),
    );
    page.append(tagsCard);

    // Chapter list
    const chapterSection = h("section", { class: "settings-card stack", attrs: { "aria-label": "Chapters" } },
      h("h2", { class: "settings-card__title", text: `Chapters (${work.chapterCount})` }),
    );
    const chapterList = h("ol", { class: "ao3-chapter-list" });
    const count = Math.max(work.chapterCount, work.chapters.length, 1);
    for (let i = 1; i <= count; i += 1) {
      const meta = work.chapters.find((c) => c.index === i);
      const label = meta?.title || `Chapter ${i}`;
      const isCurrent = resumeChapter === i;
      const item = h("li", { class: `ao3-chapter-item${isCurrent ? " is-current" : ""}` },
        h("a", {
          class: "ao3-chapter-link",
          attrs: { href: `/ao3/read/${encodeURIComponent(work.id)}/${i}` },
          on: {
            click: (event) => {
              if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
              event.preventDefault();
              ctx.navigate(`/ao3/read/${encodeURIComponent(work.id)}/${i}`);
            },
          },
        },
        h("span", { class: "ao3-chapter-link__num", text: `${i}.` }),
        h("span", { class: "ao3-chapter-link__title", text: label }),
        isCurrent ? badge("Reading", "ok") : null,
        ),
      );
      chapterList.append(item);
    }
    chapterSection.append(chapterList);
    page.append(chapterSection);
  }

  function buildWriteBar() {
    const bar = h("section", { class: "ao3-write-bar", attrs: { "aria-label": "AO3 reader actions" } });

    const kudosBtn = button(work.userState.kudosed ? "Kudos sent" : "Kudos", {
      variant: work.userState.kudosed ? "tonal" : "outlined",
      icon: "check",
      attrs: { disabled: work.userState.kudosed ? "" : null },
      onClick: async () => {
        kudosBtn.disabled = true;
        try {
          const res = await api.ao3.kudos(work.id);
          const already = Boolean(res?.outcome?.already);
          work.userState.kudosed = true;
          if (!already && work.kudos !== null) work.kudos += 1;
          ctx.shell.notify(already ? (res?.outcome?.message || "You already left kudos on AO3") : "Kudos sent on AO3");
          render();
        } catch (error) {
          ctx.shell.notify(ao3ErrorText(error), { error: true });
          kudosBtn.disabled = false;
        }
      },
    });

    const subBtn = button(work.userState.subscribed ? "Unsubscribe" : "Subscribe", {
      variant: work.userState.subscribed ? "tonal" : "outlined",
      icon: "bookmark",
      onClick: async () => {
        subBtn.disabled = true;
        try {
          if (work.userState.subscribed) {
            const res = await api.ao3.unsubscribe(work.id);
            work.userState.subscribed = false;
            ctx.shell.notify(res?.message || "Unsubscribed from work");
          } else {
            const res = await api.ao3.subscribe(work.id, { title: work.title });
            work.userState.subscribed = true;
            ctx.shell.notify(res?.outcome?.message || "Subscribed to work");
          }
          render();
        } catch (error) {
          ctx.shell.notify(ao3ErrorText(error), { error: true });
          subBtn.disabled = false;
        }
      },
    });

    const laterBtn = button(work.userState.markedForLater ? "Mark as Read" : "Mark for Later", {
      variant: work.userState.markedForLater ? "tonal" : "outlined",
      icon: "history",
      onClick: async () => {
        laterBtn.disabled = true;
        try {
          if (work.userState.markedForLater) {
            await api.ao3.markAsRead(work.id);
            work.userState.markedForLater = false;
            ctx.shell.notify("Marked as read on AO3");
          } else {
            await api.ao3.markForLater(work.id);
            work.userState.markedForLater = true;
            ctx.shell.notify("Marked for later on AO3");
          }
          render();
        } catch (error) {
          ctx.shell.notify(ao3ErrorText(error), { error: true });
          laterBtn.disabled = false;
        }
      },
    });

    const hasBookmark = Boolean(work.userState.bookmarkId);
    const bookmarkBtn = button(hasBookmark ? "Edit Bookmark" : "Bookmark", {
      variant: hasBookmark ? "tonal" : "outlined",
      icon: "bookmark",
      onClick: () => openBookmarkDialog(ctx, work, {
        onChanged: (out) => {
          work.userState.bookmarkId = out?.bookmark_id ?? out?.id ?? work.userState.bookmarkId ?? "saved";
          if (out?.bookmark) work.userState.bookmark = out.bookmark;
          render();
        },
      }),
    });

    bar.append(kudosBtn, subBtn, laterBtn, bookmarkBtn);

    if (hasBookmark) {
      const delBmBtn = button("Remove Bookmark", {
        variant: "text",
        icon: "trash",
        onClick: async () => {
          const confirmed = await confirmActionDialog({
            title: "Delete AO3 bookmark",
            targetLabel: `Target work: “${work.title}” (#${work.id})`,
            message: "This will permanently remove your bookmark for this work on AO3.",
            confirmText: "Delete bookmark",
            destructive: true,
          });
          if (!confirmed.confirmed) return;
          try {
            await api.ao3.deleteBookmark(work.userState.bookmarkId);
            work.userState.bookmarkId = null;
            work.userState.bookmark = null;
            ctx.shell.notify("AO3 bookmark removed");
            render();
          } catch (error) {
            ctx.shell.notify(ao3ErrorText(error), { error: true });
          }
        },
      });
      bar.append(delBmBtn);
    }

    return bar;
  }

  await load();
}

export default renderAo3Work;
