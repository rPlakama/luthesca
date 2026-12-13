/**
 * Luthesca — Shared AO3 Work Cards & Clickable Tag / Author Helpers.
 *
 * Provides AO3-style work blurbs with color-coded clickable tag chips
 * (fandoms, warnings, relationships, characters, freeforms), clickable author
 * links, sanitized summaries, reading progress bars, and "+N more" tag clamp.
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { badge, button, formatCount, h, pct, progressLinear } from "./ui.js";
import { renderSanitizedHtml } from "./ao3_session.js";

const DEFAULT_VISIBLE_TAGS = 12;

/** Builds the SPA URL for browsing works under an AO3 tag. */
export function tagHref(tag) {
  return `/ao3/tags/${encodeURIComponent(String(tag ?? "").trim())}`;
}

/** Builds the SPA URL for searching AO3 works by creator/author. */
export function authorHref(author) {
  return `/ao3?tab=search&creator=${encodeURIComponent(String(author ?? "").trim())}`;
}

/** Creates a clickable AO3 tag chip `<a data-nav-link>`. */
export function renderTagChip(tag, variant = "", extraClass = "") {
  const name = String(tag ?? "").trim();
  const variantCls = variant ? ` ao3-tag-chip--${variant}` : "";
  const extra = extraClass ? ` ${extraClass}` : "";
  return h("a", {
    class: `ao3-tag-chip${variantCls}${extra}`,
    attrs: { href: tagHref(name), "data-nav-link": "" },
    text: name,
  });
}

/** Creates a clickable author line (`by Author1, Author2`) with SPA links. */
export function renderAuthorLinks(authors, { prefix = "by ", className = "ao3-work-card__author muted" } = {}) {
  const list = Array.isArray(authors) ? authors.map((a) => String(a ?? "").trim()).filter(Boolean) : [];
  const line = h("p", { class: className });
  if (prefix) line.append(document.createTextNode(prefix));
  if (list.length === 0) {
    line.append(document.createTextNode("Anonymous"));
    return line;
  }
  list.forEach((author, idx) => {
    if (idx > 0) line.append(document.createTextNode(", "));
    const lower = author.toLowerCase();
    if (lower === "anonymous" || lower === "orphan_account") {
      line.append(document.createTextNode(author));
    } else {
      line.append(
        h("a", {
          class: "ao3-author-link",
          attrs: { href: authorHref(author), "data-nav-link": "" },
          text: author,
        }),
      );
    }
  });
  return line;
}

/**
 * Renders a shared AO3 work card with clickable fandoms, color-coded clickable
 * tags clamped to 12 items with an inline "+N more" / "Show fewer" toggle,
 * clickable authors, sanitized summary, progress bar, stats, and actions.
 */
export function renderAo3WorkCard(work, ctx, opts = {}) {
  const maxVisible = Number.isFinite(opts.maxVisibleTags) ? opts.maxVisibleTags : DEFAULT_VISIBLE_TAGS;
  const resumeCh = Number(work.progress?.chapter_idx ?? work.progress?.chapterIdx ?? 0) || 0;
  const progressVal = pct(work.progress);
  const workHref = `/ao3/works/${encodeURIComponent(work.id)}`;
  const readHref = `/ao3/read/${encodeURIComponent(work.id)}/${resumeCh > 0 ? resumeCh : 1}`;

  const card = h("article", { class: "ao3-work-card" });

  // Header: Title + clickable authors + rating/status/restricted badges
  const titleLink = h("a", {
    class: "ao3-work-card__title",
    attrs: { href: workHref, "data-nav-link": "" },
    text: work.title,
  });

  const badges = h("div", { class: "ao3-chip-row" },
    work.rating ? renderTagChip(work.rating, "rating") : null,
    work.complete === true ? badge("Complete", "ok") : (work.complete === false ? badge("WIP", "warn") : null),
    work.restricted ? badge("Restricted", "warn") : null,
  );

  card.append(
    h("div", { class: "ao3-work-card__head" },
      h("div", { class: "ao3-work-card__titles" },
        titleLink,
        renderAuthorLinks(work.authors),
      ),
      badges,
    ),
  );

  // Clickable Fandoms
  if (Array.isArray(work.fandoms) && work.fandoms.length > 0) {
    const fandomRow = h("div", { class: "ao3-fandom-row", attrs: { "aria-label": "Fandoms" } });
    for (const fandom of work.fandoms) {
      fandomRow.append(renderTagChip(fandom, "fandom"));
    }
    card.append(fandomRow);
  }

  // Color-coded clickable tag flow (warnings, relationships, characters, freeforms)
  const typedTags = [
    ...(work.warnings ?? []).map((t) => ({ name: t, variant: "warning" })),
    ...(work.relationships ?? []).map((t) => ({ name: t, variant: "relationship" })),
    ...(work.characters ?? []).map((t) => ({ name: t, variant: "character" })),
    ...(work.additionalTags ?? []).map((t) => ({ name: t, variant: "freeform" })),
  ];

  if (typedTags.length > 0) {
    const tagFlow = h("div", { class: "ao3-tag-flow", attrs: { "aria-label": "Tags" } });
    const overflowChips = [];

    typedTags.forEach((entry, idx) => {
      const hidden = idx >= maxVisible;
      const chip = renderTagChip(entry.name, entry.variant, hidden ? "ao3-tag-chip--hidden" : "");
      if (hidden) overflowChips.push(chip);
      tagFlow.append(chip);
    });

    if (overflowChips.length > 0) {
      let expanded = false;
      const moreBtn = h("button", {
        class: "ao3-tag-more-btn",
        type: "button",
        attrs: { "aria-expanded": "false" },
        text: `+${overflowChips.length} more`,
        on: {
          click: () => {
            expanded = !expanded;
            for (const chip of overflowChips) {
              chip.classList.toggle("ao3-tag-chip--hidden", !expanded);
            }
            moreBtn.setAttribute("aria-expanded", String(expanded));
            moreBtn.textContent = expanded ? "Show fewer" : `+${overflowChips.length} more`;
          },
        },
      });
      tagFlow.append(moreBtn);
    }

    card.append(tagFlow);
  }

  // Sanitized summary snippet (click-to-expand when truncated)
  if (work.summary) {
    let expanded = false;
    const summaryWrap = h("div", { class: "ao3-work-card__summary-wrap" });
    const snippet = h("div", { class: "ao3-work-card__summary" });
    renderSanitizedHtml(snippet, work.summary);

    const toggleBtn = h("button", {
      class: "ao3-work-card__summary-toggle",
      type: "button",
      attrs: { "aria-expanded": "false" },
      text: "Show more",
      hidden: true,
    });

    const syncSummaryState = () => {
      summaryWrap.classList.toggle("is-expanded", expanded);
      toggleBtn.setAttribute("aria-expanded", String(expanded));
      toggleBtn.textContent = expanded ? "Show less" : "Show more";
    };

    const toggleSummary = () => {
      if (!summaryWrap.classList.contains("is-expandable") && !expanded) return;
      expanded = !expanded;
      syncSummaryState();
    };

    const measureOverflow = () => {
      if (expanded) return;
      const overflows = snippet.scrollHeight > snippet.clientHeight + 2;
      summaryWrap.classList.toggle("is-expandable", overflows);
      toggleBtn.hidden = !overflows;
    };

    toggleBtn.addEventListener("click", (event) => {
      event.stopPropagation();
      toggleSummary();
    });

    snippet.addEventListener("click", (event) => {
      if (event.target instanceof Element && event.target.closest("a")) return;
      const sel = typeof window !== "undefined" ? window.getSelection?.() : null;
      if (sel && String(sel).trim().length > 0) return;
      toggleSummary();
    });

    summaryWrap.append(snippet, toggleBtn);
    card.append(summaryWrap);

    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(measureOverflow);
    }
    if (typeof ResizeObserver === "function") {
      const ro = new ResizeObserver(measureOverflow);
      ro.observe(snippet);
    }
  }

  // Reading progress bar
  if (progressVal > 0 || resumeCh > 0) {
    card.append(
      h("div", { class: "ao3-work-card__progress" },
        progressLinear(progressVal, `Reading progress for ${work.title}`),
        h("span", { class: "muted", text: resumeCh > 0 ? `Ch. ${resumeCh}` : `${Math.round(progressVal)}%` }),
      ),
    );
  }

  // Footer: stats + Details & Read/Continue actions
  const chaptersText = work.expectedChapters
    ? `${work.chapterCount}/${work.expectedChapters} ch.`
    : `${work.chapterCount}${work.complete === false ? "/?" : ""} ch.`;

  const metaParts = [];
  if (work.wordCount !== null) metaParts.push(`${formatCount(work.wordCount)} words`);
  metaParts.push(chaptersText);
  if (work.kudos !== null) metaParts.push(`${formatCount(work.kudos)} kudos`);
  if (work.bookmarks !== null) metaParts.push(`${formatCount(work.bookmarks)} bookmarks`);
  if (work.hits !== null) metaParts.push(`${formatCount(work.hits)} hits`);
  if (work.language) metaParts.push(work.language);

  card.append(
    h("div", { class: "ao3-work-card__foot" },
      h("span", { class: "muted", text: metaParts.join(" · ") }),
      h("div", { class: "ao3-actions-row" },
        button("Details", { variant: "text", onClick: () => ctx.navigate(workHref) }),
        button(resumeCh > 1 ? `Continue Ch. ${resumeCh}` : "Read", {
          variant: "tonal",
          icon: "play",
          onClick: () => ctx.navigate(readHref),
        }),
      ),
    ),
  );

  return card;
}
