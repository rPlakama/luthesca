/**
 * Luthesca — Admin -> External -> Metadata review tab.
 *
 * Lists all series and works currently awaiting manual metadata review
 * (`match_status = 'needs_review'`) and spawns the cherry-pick pop-up.
 */

import { admin } from "../api.js";
import { badge, button, clear, emptyState, errorState, formatCount, h } from "./ui.js";
import { openMetadataReviewDialog } from "./metadata_review_dialog.js";

/** Renders the Metadata review queue inside `host`. */
export async function renderAdminMetadataReview({ host, ctx }) {
  clear(host);
  const card = h("section", { class: "settings-card", attrs: { "aria-label": "Metadata review" } });
  const body = h("div", { class: "stack" });
  const subtitle = h("p", {
    class: "settings-card__subtitle",
    text: "Works and series whose best auto-match fell below the automatic confidence threshold.",
  });

  const refreshBtn = button("Refresh", {
    variant: "outlined",
    icon: "refresh",
    onClick: () => void load(),
  });

  card.append(
    h("div", { class: "section__header" },
      h("div", {}, h("h2", { class: "settings-card__title", text: "Metadata review" }), subtitle),
      refreshBtn,
    ),
    body,
  );
  host.append(card);

  async function load() {
    clear(body);
    body.append(h("p", { class: "muted", text: "Loading items requiring review…" }));
    let res;
    try {
      res = await admin.metadata.review.list({ signal: ctx.signal });
    } catch (err) {
      if (err?.name === "AbortError") return;
      clear(body);
      body.append(errorState({
        title: "Could not load metadata review queue",
        text: err?.message || "Unexpected error.",
        onRetry: () => void load(),
      }));
      return;
    }

    const minThreshold = typeof res?.min_threshold === "number" ? res.min_threshold : 0.4;
    const items = Array.isArray(res?.items) ? res.items : [];
    subtitle.textContent = `${formatCount(items.length)} item${items.length === 1 ? "" : "s"} awaiting review · showing candidates ≥ ${Math.round(minThreshold * 100)}% (configurable in Metadata).`;

    clear(body);
    if (items.length === 0) {
      body.append(emptyState({
        icon: "check",
        title: "Nothing to review",
        text: "All queued items have either matched automatically or been dismissed.",
      }));
      return;
    }

    const list = h("div", { class: "meta-review-queue" });
    for (const item of items) {
      const thumb = item.cover_url
        ? h("img", { class: "meta-review-row__cover", attrs: { src: item.cover_url, alt: item.title, loading: "lazy" } })
        : h("div", { class: "meta-review-row__cover meta-candidate__cover--empty", text: "—" });

      const topPct = typeof item.top_confidence === "number"
        ? `${Math.round(item.top_confidence * 100)}%`
        : "—";

      const reviewBtn = button("Review matches", { variant: "filled", icon: "search" });
      reviewBtn.type = "button";
      reviewBtn.addEventListener("click", () => {
        openMetadataReviewDialog({
          item,
          minThreshold,
          ctx,
          trigger: reviewBtn,
          onResolved: () => void load(),
        });
      });

      const lockBtn = button("Do not match", { variant: "text" });
      lockBtn.type = "button";
      lockBtn.addEventListener("click", async () => {
        lockBtn.disabled = true;
        try {
          await admin.metadata.review.dismiss(item.target_kind, item.target_id, { lock: true });
          ctx.shell?.notify(`Locked “${item.title}” (removed from review).`);
          void load();
        } catch (err) {
          ctx.shell?.reportError(err, "Could not dismiss item");
          lockBtn.disabled = false;
        }
      });

      const metaLine = `${item.library_name} · ${item.target_kind} · ${item.local_work_count} file${item.local_work_count === 1 ? "" : "s"}`;
      list.append(
        h("div", { class: "meta-review-queue-row" },
          thumb,
          h("div", { class: "meta-review-row__title-cell" },
            h("strong", { class: "meta-review-row__title", text: item.title }),
            h("span", { class: "field__hint", text: metaLine }),
          ),
          badge(`${item.candidate_count} match${item.candidate_count === 1 ? "" : "es"}`),
          badge(`Top ${topPct}`, typeof item.top_confidence === "number" && item.top_confidence >= 0.7 ? "primary" : ""),
          h("div", { class: "cluster" }, reviewBtn, lockBtn),
        ),
      );
    }
    body.append(list);
  }

  await load();
}

export default renderAdminMetadataReview;
