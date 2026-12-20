/**
 * Luthesca — M3 `<dialog>` "Identify / Match" modal for series & works.
 *
 * Allows administrators to search enabled metadata providers (or paste a
 * provider URL / ID / ISBN directly), preview covers through the SSRF-guarded
 * server proxy (preserving `img-src 'self' data:`), apply a candidate, or lock
 * the item ("Do Not Match").
 */

import { admin } from "../api.js";
import { badge, button, clear, h, iconButton, svg } from "./ui.js";

/** M3 filter chip (toggle) with a leading check; `get()` reads its state. */
function filterChip(label, initial = true) {
  const chip = h("button", {
    class: "filter-chip",
    type: "button",
    attrs: { "aria-pressed": String(initial) },
  }, svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: label }));
  chip.addEventListener("click", () => {
    chip.setAttribute("aria-pressed", String(chip.getAttribute("aria-pressed") !== "true"));
  });
  return { el: chip, get: () => chip.getAttribute("aria-pressed") === "true" };
}

/** Opens the Identify / Match modal for a series or standalone work. */
export function openMetadataMatchDialog({
  targetKind,
  targetId,
  title,
  author = "",
  mediaType = "manga",
  metadataLocked = false,
  ctx,
  trigger = null,
  onApplied = null,
}) {
  const dialog = h("dialog", {
    class: "dialog meta-match-dialog",
    attrs: { "aria-label": `Identify ${title}` },
  });

  const closeBtn = iconButton("close", "Close");
  closeBtn.type = "button";
  closeBtn.addEventListener("click", () => dialog.close());

  const header = h("div", { class: "dialog__header" },
    h("h2", { class: "dialog__heading", text: `Identify: ${title}` }),
    closeBtn,
  );

  // Lock ("Do Not Match") toggle
  const lockInput = h("input", { type: "checkbox", id: "meta-match-lock" });
  lockInput.checked = Boolean(metadataLocked);
  lockInput.addEventListener("change", async () => {
    const next = lockInput.checked;
    lockInput.disabled = true;
    try {
      await admin.metadata.updateLocks({
        target_kind: targetKind,
        target_id: targetId,
        metadata_locked: next,
      });
      ctx.shell?.notify(next ? "Locked (Do Not Match enabled)." : "Unlocked for metadata matching.");
      onApplied?.();
    } catch (err) {
      lockInput.checked = !next;
      ctx.shell?.reportError(err, "Could not update lock");
    } finally {
      lockInput.disabled = false;
    }
  });
  const lockRow = h("label", { class: "meta-match__lock", attrs: { for: "meta-match-lock" } },
    lockInput,
    h("span", { text: "Do Not Match (lock local metadata from auto-match)" }),
  );

  // Search form (title or Magic URL/ID/ISBN)
  const queryInput = h("input", {
    class: "text-field",
    type: "search",
    attrs: { placeholder: "Title, ISBN, or paste AniList / MangaDex / OpenLibrary URL…" },
  });
  queryInput.value = title || "";
  const searchBtn = button("Search", { variant: "filled", icon: "search" });
  searchBtn.type = "submit";
  const searchForm = h("form", { class: "meta-match__search" }, queryInput, searchBtn);

  // Field apply options
  const fieldCover = filterChip("Cover");
  const fieldSummary = filterChip("Description");
  const fieldTags = filterChip("Tags");
  const fieldAuthor = filterChip("Author");
  const fieldRow = h("div", { class: "meta-match__fields", attrs: { role: "group", "aria-label": "Fields to apply" } },
    h("span", { class: "meta-match__fields-label", text: "Apply fields" }),
    fieldCover.el, fieldSummary.el, fieldTags.el, fieldAuthor.el,
  );

  const statusLine = h("p", { class: "field__hint", text: "Search providers or paste a direct provider URL / ISBN." });
  const resultsHost = h("div", { class: "meta-candidate-list" });

  async function runSearch() {
    const q = String(queryInput.value ?? "").trim();
    if (!q) return;
    searchBtn.disabled = true;
    statusLine.textContent = "Searching enabled providers…";
    clear(resultsHost);
    try {
      const res = await admin.metadata.search({
        query: q,
        media_type: mediaType,
        author: author || null,
      });
      const list = Array.isArray(res?.candidates) ? res.candidates : [];
      if (list.length === 0) {
        statusLine.textContent = "No candidates found. Try a shorter title or paste a direct provider URL.";
        return;
      }
      statusLine.textContent = `${list.length} candidate${list.length === 1 ? "" : "s"} found.`;
      for (const cand of list) {
        resultsHost.append(buildCandidateCard(cand));
      }
    } catch (err) {
      statusLine.textContent = err?.message || "Search failed. Check Admin -> External -> Metadata.";
    } finally {
      searchBtn.disabled = false;
    }
  }

  function buildCandidateCard(cand) {
    const thumb = cand.cover_url
      ? h("img", {
          class: "meta-candidate__cover",
          attrs: {
            src: admin.metadata.previewImageUrl(cand.provider, cand.cover_url),
            alt: cand.title,
            loading: "lazy",
          },
        })
      : h("div", { class: "meta-candidate__cover meta-candidate__cover--empty", text: "No cover" });

    const metaBits = [badge(cand.provider, "primary")];
    if (cand.format_hint) metaBits.push(badge(cand.format_hint));
    if (cand.release_year) metaBits.push(badge(String(cand.release_year)));
    if (typeof cand.confidence === "number" && cand.confidence > 0) {
      metaBits.push(badge(`${Math.round(cand.confidence * 100)}%`));
    }

    const applyBtn = button("Apply match", { variant: "tonal", icon: "check" });
    applyBtn.type = "button";
    applyBtn.addEventListener("click", async () => {
      applyBtn.disabled = true;
      applyBtn.textContent = "Applying…";
      try {
        await admin.metadata.apply({
          target_kind: targetKind,
          target_id: targetId,
          candidate: cand,
          policy: {
            fetch_cover: fieldCover.get(),
            overwrite_cover: fieldCover.get(),
            fetch_summary: fieldSummary.get(),
            overwrite_summary: fieldSummary.get(),
            fetch_tags: fieldTags.get(),
            overwrite_tags: false,
            fetch_author: fieldAuthor.get(),
            overwrite_author: fieldAuthor.get(),
            fetch_status_year: true,
            provider_order: [],
          },
        });
        ctx.shell?.notify(`Matched “${cand.title}” from ${cand.provider}.`);
        dialog.close();
        onApplied?.();
      } catch (err) {
        ctx.shell?.reportError(err, "Could not apply metadata match");
        applyBtn.disabled = false;
        applyBtn.textContent = "Apply match";
      }
    });

    const summaryText = cand.summary
      ? (cand.summary.length > 220 ? `${cand.summary.slice(0, 220)}…` : cand.summary)
      : "No description available.";

    const cardBody = h("div", { class: "meta-candidate__body" },
      h("h3", { class: "meta-candidate__title", text: cand.title }),
      cand.author ? h("p", { class: "field__hint", text: cand.author }) : null,
      h("div", { class: "cluster" }, ...metaBits),
      h("p", { class: "meta-candidate__summary muted", text: summaryText }),
      h("div", { class: "meta-candidate__actions" }, applyBtn),
    );

    return h("article", { class: "meta-candidate-card" }, thumb, cardBody);
  }

  searchForm.addEventListener("submit", (event) => {
    event.preventDefault();
    void runSearch();
  });

  // Header stays pinned; everything else scrolls inside the dialog body.
  const body = h("div", { class: "dialog__body meta-match__body" },
    lockRow, searchForm, fieldRow, statusLine, resultsHost);
  dialog.append(header, body);
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (trigger && typeof trigger.focus === "function") trigger.focus();
  });

  document.body.append(dialog);
  dialog.showModal();
  queryInput.focus();
  void runSearch();
}
