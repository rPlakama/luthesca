/**
 * Luthesca — M3 `<dialog>` Metadata Review / Cherry-Pick pop-up.
 *
 * Displays ranked candidate matches for one `needs_review` series or work in
 * compact rows (`<Cover> <Series title> <N chapters> <Year> <Match %>`),
 * ordered from 100% down to the configured minimum threshold (default 40%).
 */

import { admin } from "../api.js";
import { badge, button, clear, h, svg } from "./ui.js";
import { openMetadataMatchDialog } from "./metadata_match_dialog.js";

/** Opens the cherry-pick review pop-up for one item awaiting review. */
export function openMetadataReviewDialog({
  item,
  minThreshold = 0.4,
  autoSearchIfEmpty = false,
  ctx,
  trigger = null,
  onResolved = null,
}) {
  const { target_kind: targetKind, target_id: targetId, title, author, media_type: mediaType } = item;
  const dialog = h("dialog", {
    class: "dialog meta-review-dialog",
    attrs: { "aria-label": `Review matches for ${title}` },
  });

  const subtitle = h("p", {
    class: "meta-review__subtitle",
    text: `${targetKind === "series" ? "Series" : "Work"} · ${mediaType || "unknown"} · matches ≥ ${Math.round(minThreshold * 100)}%`,
  });

  const headerCloseBtn = h("button", {
    class: "icon-button",
    type: "button",
    attrs: { "aria-label": "Close dialog" },
  }, svg("close"));
  headerCloseBtn.addEventListener("click", () => dialog.close());

  const header = h("div", { class: "dialog__header" },
    h("div", { class: "meta-review__heading-wrap" },
      h("h2", { class: "dialog__heading", text: `Review: ${title}` }),
      subtitle,
    ),
    headerCloseBtn,
  );

  // Field apply options (mirrors metadata_match_dialog.js)
  const makeCheck = () => {
    const input = h("input", { class: "meta-review__check", type: "checkbox" });
    input.checked = true;
    return input;
  };
  const fieldCover = makeCheck();
  const fieldSummary = makeCheck();
  const fieldTags = makeCheck();
  const fieldAuthor = makeCheck();
  const fieldRow = h("div", { class: "meta-review__fields" },
    h("span", { class: "meta-review__fields-label", text: "Apply fields" }),
    h("label", { class: "meta-review__check-label" }, fieldCover, "Cover"),
    h("label", { class: "meta-review__check-label" }, fieldSummary, "Description"),
    h("label", { class: "meta-review__check-label" }, fieldTags, "Tags"),
    h("label", { class: "meta-review__check-label" }, fieldAuthor, "Author"),
  );

  const controls = h("div", { class: "meta-review__controls" }, fieldRow);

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
  const footerCloseBtn = button("Close", { variant: "text" });
  footerCloseBtn.type = "button";
  footerCloseBtn.addEventListener("click", () => dialog.close());

  const actions = h("div", { class: "dialog__actions meta-review__actions" },
    h("div", { class: "cluster" }, researchBtn, manualBtn),
    footerCloseBtn,
  );

  const statusLine = h("p", { class: "meta-review__status", text: "Loading candidate matches…" });
  const listHost = h("div", { class: "meta-review-list", attrs: { role: "list" } });
  const body = h("div", { class: "dialog__body meta-review__body" }, statusLine, listHost);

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

    const pctBadge = badge(`${pct}%`, pctVariant);
    pctBadge.classList.add("meta-review-row__pct");

    const chooseBtn = button("Choose", { variant: "tonal", icon: "check" });
    chooseBtn.type = "button";
    chooseBtn.addEventListener("click", async () => {
      chooseBtn.disabled = true;
      chooseBtn.textContent = "Applying…";
      try {
        const res = await admin.metadata.apply({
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
        const coverNote = fieldCover.checked && cand.cover_url
          ? (res?.outcome?.cover_updated ? " · cover updated" : " · cover download failed")
          : "";
        ctx.shell?.notify(`Matched “${cand.title}” (${pct}%) from ${cand.provider}${coverNote}.`);
        dialog.close();
        onResolved?.();
      } catch (err) {
        ctx.shell?.reportError(err, "Could not apply metadata match");
        chooseBtn.disabled = false;
        chooseBtn.textContent = "Choose";
      }
    });

    return h("div", { class: "meta-review-row", attrs: { role: "listitem" } },
      thumb,
      h("div", { class: "meta-review-row__title-cell" },
        h("strong", { class: "meta-review-row__title", text: cand.title || "Untitled", attrs: { title: cand.title || "" } }),
        h("span", { class: "meta-review-row__provider field__hint", text: cand.provider }),
      ),
      h("span", { class: "meta-review-row__chapters", text: chaptersText }),
      h("span", { class: "meta-review-row__year", text: yearText }),
      pctBadge,
      chooseBtn,
    );
  }

  async function runLiveSearch() {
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
      if (err?.name !== "AbortError") statusLine.textContent = err?.message || "Live search failed.";
    } finally {
      researchBtn.disabled = false;
    }
  }

  async function loadCached() {
    statusLine.textContent = "Loading cached candidate matches…";
    try {
      const res = await admin.metadata.review.get(targetKind, targetId, { signal: ctx.signal });
      if (typeof res?.min_threshold === "number") {
        activeThreshold = res.min_threshold;
        subtitle.textContent = `${targetKind === "series" ? "Series" : "Work"} · ${mediaType || "unknown"} · matches ≥ ${Math.round(activeThreshold * 100)}%`;
      }
      const cached = Array.isArray(res?.candidates) ? res.candidates : [];
      if (autoSearchIfEmpty && Number(res?.total_cached ?? 0) === 0 && cached.length === 0) {
        await runLiveSearch();
        return;
      }
      renderCandidates(cached);
    } catch (err) {
      if (autoSearchIfEmpty) {
        await runLiveSearch();
        return;
      }
      if (err?.name !== "AbortError") statusLine.textContent = err?.message || "Could not load candidate matches.";
    }
  }

  researchBtn.addEventListener("click", () => void runLiveSearch());

  dialog.append(header, controls, body, actions);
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
