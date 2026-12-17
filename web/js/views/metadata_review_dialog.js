/**
 * Luthesca — M3 `<dialog>` Metadata Review / Cherry-Pick pop-up.
 *
 * Displays ranked candidate matches for one `needs_review` series or work in
 * compact rows (`<Cover> <Series title> <N chapters> <Year> <Match %>`),
 * ordered from 100% down to the configured minimum threshold (default 40%).
 */

import { admin } from "../api.js";
import { badge, button, clear, h } from "./ui.js";
import { openMetadataMatchDialog } from "./metadata_match_dialog.js";

/** Opens the cherry-pick review pop-up for one item awaiting review. */
export function openMetadataReviewDialog({
  item,
  minThreshold = 0.4,
  ctx,
  trigger = null,
  onResolved = null,
}) {
  const { target_kind: targetKind, target_id: targetId, title, author, media_type: mediaType } = item;
  const dialog = h("dialog", {
    class: "dialog meta-match-dialog meta-review-dialog",
    attrs: { "aria-label": `Review matches for ${title}` },
  });

  const closeBtn = button("Close", { variant: "text", icon: "close" });
  closeBtn.type = "button";
  closeBtn.addEventListener("click", () => dialog.close());

  const header = h("div", { class: "dialog__header" },
    h("div", {},
      h("h2", { class: "dialog__title", text: `Review: ${title}` }),
      h("p", {
        class: "field__hint",
        text: `${targetKind === "series" ? "Series" : "Work"} · ${mediaType || "unknown"} · showing matches ≥ ${Math.round(minThreshold * 100)}%`,
      }),
    ),
    closeBtn,
  );

  // Field apply options (mirrors metadata_match_dialog.js)
  const fieldCover = h("input", { type: "checkbox" });
  fieldCover.checked = true;
  const fieldSummary = h("input", { type: "checkbox" });
  fieldSummary.checked = true;
  const fieldTags = h("input", { type: "checkbox" });
  fieldTags.checked = true;
  const fieldAuthor = h("input", { type: "checkbox" });
  fieldAuthor.checked = true;
  const fieldRow = h("div", { class: "cluster meta-match__fields" },
    h("span", { class: "field__hint", text: "Apply fields:" }),
    h("label", {}, fieldCover, " Cover"),
    h("label", {}, fieldSummary, " Description"),
    h("label", {}, fieldTags, " Tags"),
    h("label", {}, fieldAuthor, " Author"),
  );

  const researchBtn = button("Re-search live", { variant: "outlined", icon: "refresh" });
  researchBtn.type = "button";
  const manualBtn = button("Manual identify…", { variant: "text", icon: "search" });
  manualBtn.type = "button";
  manualBtn.addEventListener("click", () => {
    dialog.close();
    openMetadataMatchDialog({
      targetKind,
      targetId,
      title,
      author: author || "",
      mediaType: mediaType || "manga",
      ctx,
      trigger,
      onApplied: onResolved,
    });
  });

  const toolbar = h("div", { class: "cluster meta-review__toolbar" }, fieldRow, h("div", { class: "cluster" }, researchBtn, manualBtn));
  const statusLine = h("p", { class: "field__hint", text: "Loading candidate matches…" });
  const listHost = h("div", { class: "meta-review-list" });

  let activeThreshold = minThreshold;

  function renderCandidates(list) {
    clear(listHost);
    const filtered = (Array.isArray(list) ? list : [])
      .filter((c) => typeof c.confidence === "number" && Number.isFinite(c.confidence) && c.confidence >= activeThreshold)
      .sort((a, b) => (b.confidence ?? 0) - (a.confidence ?? 0) || String(a.title ?? "").localeCompare(String(b.title ?? "")));

    if (filtered.length === 0) {
      statusLine.textContent = `No matches at or above ${Math.round(activeThreshold * 100)}%. Try Re-search live or Manual identify.`;
      return;
    }
    statusLine.textContent = `${filtered.length} match${filtered.length === 1 ? "" : "es"} ordered by confidence (100% → ${Math.round(activeThreshold * 100)}%).`;
    for (const cand of filtered) {
      listHost.append(buildMatchRow(cand));
    }
  }

  function buildMatchRow(cand) {
    const thumb = cand.cover_url
      ? h("img", {
          class: "meta-review-row__cover",
          attrs: {
            src: admin.metadata.previewImageUrl(cand.provider, cand.cover_url),
            alt: cand.title || "Cover",
            loading: "lazy",
          },
        })
      : h("div", { class: "meta-review-row__cover meta-candidate__cover--empty", text: "—" });

    const chaptersText = typeof cand.chapter_count === "number" && cand.chapter_count > 0
      ? `${cand.chapter_count} ch`
      : "—";
    const yearText = cand.release_year ? String(cand.release_year) : "—";
    const pct = Math.round(Math.max(0, Math.min(1, Number(cand.confidence ?? 0))) * 100);
    const pctVariant = pct >= 80 ? "primary" : (pct >= 60 ? "tonal" : "");

    const chooseBtn = button("Choose", { variant: "tonal", icon: "check" });
    chooseBtn.type = "button";
    chooseBtn.addEventListener("click", async () => {
      chooseBtn.disabled = true;
      chooseBtn.textContent = "Applying…";
      try {
        await admin.metadata.apply({
          target_kind: targetKind,
          target_id: targetId,
          candidate: cand,
          policy: {
            fetch_cover: fieldCover.checked,
            overwrite_cover: fieldCover.checked,
            fetch_summary: fieldSummary.checked,
            overwrite_summary: fieldSummary.checked,
            fetch_tags: fieldTags.checked,
            overwrite_tags: false,
            fetch_author: fieldAuthor.checked,
            overwrite_author: fieldAuthor.checked,
            fetch_status_year: true,
            provider_order: [],
          },
        });
        ctx.shell?.notify(`Matched “${cand.title}” (${pct}%) from ${cand.provider}.`);
        dialog.close();
        onResolved?.();
      } catch (err) {
        ctx.shell?.reportError(err, "Could not apply metadata match");
        chooseBtn.disabled = false;
        chooseBtn.textContent = "Choose";
      }
    });

    return h("div", { class: "meta-review-row" },
      thumb,
      h("div", { class: "meta-review-row__title-cell" },
        h("strong", { class: "meta-review-row__title", text: cand.title || "Untitled" }),
        h("span", { class: "meta-review-row__provider field__hint", text: cand.provider }),
      ),
      h("span", { class: "meta-review-row__chapters", text: chaptersText }),
      h("span", { class: "meta-review-row__year", text: yearText }),
      badge(`${pct}%`, pctVariant),
      chooseBtn,
    );
  }

  async function loadCached() {
    statusLine.textContent = "Loading cached candidate matches…";
    try {
      const res = await admin.metadata.review.get(targetKind, targetId, { signal: ctx.signal });
      if (typeof res?.min_threshold === "number") activeThreshold = res.min_threshold;
      renderCandidates(res?.candidates ?? []);
    } catch (err) {
      statusLine.textContent = err?.message || "Could not load candidate matches.";
    }
  }

  researchBtn.addEventListener("click", async () => {
    researchBtn.disabled = true;
    statusLine.textContent = "Searching enabled providers live…";
    try {
      const res = await admin.metadata.search({
        query: title,
        media_type: mediaType || "manga",
        author: author || null,
      }, { signal: ctx.signal });
      renderCandidates(res?.candidates ?? []);
    } catch (err) {
      statusLine.textContent = err?.message || "Live search failed.";
    } finally {
      researchBtn.disabled = false;
    }
  });

  dialog.append(header, toolbar, statusLine, listHost);
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (trigger && typeof trigger.focus === "function") trigger.focus();
  });
  document.body.append(dialog);
  dialog.showModal();
  void loadCached();
  return dialog;
}

export default openMetadataReviewDialog;
