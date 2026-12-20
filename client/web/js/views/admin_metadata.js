/**
 * Luthesca — Admin -> External -> Metadata Matching section.
 *
 * Opt-in global configuration, Tier 1 & Tier 2 provider toggles, Hardcover API
 * token, polite User-Agent contact, field overwrite policies, and live queue /
 * rate-limit governor HUD.
 */

import { admin } from "../api.js";
import { badge, button, clear, formatCount, h } from "./ui.js";

const PROVIDERS = [
  { id: "anilist", label: "AniList", tier: "Tier 1 · Zero-config", desc: "Manga & Light Novels (GraphQL · 25 req/min safe cap)" },
  { id: "mangadex", label: "MangaDex", tier: "Tier 1 · Zero-config", desc: "Manga, alt-titles & cross-IDs (REST · 3 req/s · local cover cache)" },
  { id: "mangaupdates", label: "MangaUpdates", tier: "Tier 1 · Zero-config", desc: "Manga, Manhwa, Manhua & Novels (REST · 1.5 req/s)" },
  { id: "ranobedb", label: "RanobeDB", tier: "Tier 1 · Zero-config", desc: "Light Novels & ISBN releases (REST · 45 req/min)" },
  { id: "openlibrary", label: "Open Library", tier: "Tier 1 · Zero-config", desc: "Books & Novels via ISBN/Title (REST · 2 req/s)" },
  { id: "hardcover", label: "Hardcover", tier: "Tier 2 · API key", desc: "Books & Novels (GraphQL · requires free personal API token)", needsKey: true },
];

function switchRow({ id, label, hint, checked }) {
  const input = h("input", {
    class: "ao3-switch__input",
    id,
    type: "checkbox",
    attrs: { role: "switch" },
  });
  input.checked = Boolean(checked);
  const track = h("span", { class: "ao3-switch__track", attrs: { "aria-hidden": "true" } },
    h("span", { class: "ao3-switch__thumb" }),
  );
  const text = h("span", { class: "ao3-switch__text" },
    h("span", { class: "ao3-switch__label", text: label }),
    hint ? h("span", { class: "ao3-switch__hint", text: hint }) : null,
  );
  const row = h("label", { class: "ao3-switch", attrs: { for: id } },
    text,
    h("span", { class: "ao3-switch__control" }, input, track),
  );
  return { row, input };
}

/** Renders the Metadata Matching card stack inside `host`. */
export async function renderAdminMetadata({ host, ctx, addDisposer }) {
  clear(host);
  const section = h("section", { class: "settings-card meta-admin", attrs: { "aria-label": "Metadata matching" } });
  section.append(
    h("h2", { class: "settings-card__title", text: "Metadata matching & auto-match" }),
    h("p", {
      class: "settings-card__subtitle",
      text: "Opt-in Kavita/Jellyfin-style provider matching for covers, tags, descriptions, and M3 cover palettes. Strictly respects provider rate limits and caches all covers locally.",
    }),
  );
  host.append(section);

  let payload;
  try {
    payload = await admin.metadata.getConfig({ signal: ctx.signal });
  } catch (error) {
    if (error?.name === "AbortError") return;
    section.append(h("p", { class: "form-error", text: error?.message || "Could not load metadata configuration." }));
    return;
  }

  let cfg = payload?.config ?? {};
  let diag = payload?.diagnostics ?? { providers: [], queue: {} };

  const form = h("form", { class: "meta-admin__form" });
  const errorBox = h("p", { class: "form-error", attrs: { role: "alert" } });
  errorBox.hidden = true;

  const enabledSwitch = switchRow({
    id: "meta-enabled",
    label: "Enable metadata matching",
    hint: "Off by default. Zero outbound requests occur until enabled here and per library (or via manual Identify).",
    checked: Boolean(cfg.enabled),
  });

  const contactInput = h("input", {
    class: "text-field",
    id: "meta-contact",
    type: "text",
    attrs: { placeholder: "admin@example.com or https://your-site (optional)" },
  });
  contactInput.value = String(cfg.contact ?? "");
  const contactField = h("div", { class: "field" },
    h("label", { class: "field__label", attrs: { for: "meta-contact" }, text: "Operator contact (User-Agent)" }),
    contactInput,
    h("p", { class: "field__hint", text: "Sent in the polite User-Agent header for Open Library & MangaUpdates etiquette." }),
  );

  // Providers checklist + live rate-limit pills + Ping button
  const enabledSet = new Set(Array.isArray(cfg.enabled_providers) ? cfg.enabled_providers : []);
  const providerCheckboxes = new Map();
  const providerStatusBadges = new Map();
  const providerList = h("div", { class: "meta-provider-list" });

  for (const spec of PROVIDERS) {
    const cb = h("input", { type: "checkbox", id: `meta-prov-${spec.id}` });
    cb.checked = enabledSet.has(spec.id);
    providerCheckboxes.set(spec.id, cb);

    const statusPill = badge("Idle");
    providerStatusBadges.set(spec.id, statusPill);

    const pingBtn = button("Test", { variant: "outlined", size: "small" });
    pingBtn.type = "button";
    pingBtn.addEventListener("click", async () => {
      pingBtn.disabled = true;
      pingBtn.textContent = "Testing…";
      try {
        const res = await admin.metadata.pingProvider(spec.id, { signal: ctx.signal });
        if (res?.reachable) {
          ctx.shell?.notify(`${spec.label} reachable (${res.latency_ms} ms)`);
        } else {
          ctx.shell?.notify(`${spec.label}: ${res?.message || "unreachable"}`, { error: true });
        }
      } catch (err) {
        ctx.shell?.reportError(err, `Could not test ${spec.label}`);
      } finally {
        pingBtn.disabled = false;
        pingBtn.textContent = "Test";
      }
    });

    const row = h("div", { class: "meta-provider-row" },
      h("label", { class: "meta-provider-row__main", attrs: { for: `meta-prov-${spec.id}` } },
        cb,
        h("span", { class: "meta-provider-row__text" },
          h("span", { class: "meta-provider-row__title" },
            h("strong", { text: spec.label }),
            " ",
            badge(spec.tier),
          ),
          h("span", { class: "field__hint", text: spec.desc }),
        ),
      ),
      h("div", { class: "cluster" }, statusPill, pingBtn),
    );
    providerList.append(row);
  }

  // Hardcover Tier-2 API Key
  const hcKeyInput = h("input", {
    class: "text-field",
    id: "meta-hc-key",
    type: "password",
    attrs: {
      autocomplete: "off",
      placeholder: cfg.has_hardcover_api_key ? "Configured (leave blank to keep)" : "Paste personal Hardcover API token (optional)",
    },
  });
  const clearHcCheckbox = h("input", { type: "checkbox", id: "meta-hc-clear" });
  const clearHcRow = h("label", { class: "field__hint", attrs: { for: "meta-hc-clear" } }, clearHcCheckbox, " Clear saved Hardcover token");
  clearHcRow.hidden = !cfg.has_hardcover_api_key;
  const hcField = h("div", { class: "field" },
    h("label", { class: "field__label", attrs: { for: "meta-hc-key" }, text: "Hardcover personal API token (Tier 2)" }),
    hcKeyInput,
    clearHcRow,
  );

  // Review minimum confidence threshold (default 40%)
  const initialReviewPct = Math.round((Number(cfg.review_min_threshold ?? 0.4) || 0.4) * 100);
  const reviewMinInput = h("input", {
    class: "text-field",
    id: "meta-review-min-pct",
    type: "number",
    attrs: { min: "0", max: "100", step: "1" },
  });
  reviewMinInput.value = String(Math.max(0, Math.min(100, initialReviewPct)));
  const reviewMinField = h("div", { class: "field" },
    h("label", { class: "field__label", attrs: { for: "meta-review-min-pct" }, text: "Review minimum match (%)" }),
    reviewMinInput,
    h("p", { class: "field__hint", text: "Minimum confidence shown in Metadata review (default 40%, cannot exceed auto-match threshold)." }),
  );

  // Default policy switches
  const policy = cfg.default_policy ?? {};
  const overwriteCoverSwitch = switchRow({
    id: "meta-overwrite-cover",
    label: "Replace embedded covers with provider covers",
    hint: "On by default — matched provider covers replace extracted file covers unless the cover field is locked.",
    checked: policy.overwrite_cover !== false,
  });
  const overwriteSummarySwitch = switchRow({
    id: "meta-overwrite-summary",
    label: "Replace existing descriptions",
    hint: "When off, descriptions are only filled when missing.",
    checked: Boolean(policy.overwrite_summary),
  });
  const overwriteTagsSwitch = switchRow({
    id: "meta-overwrite-tags",
    label: "Replace existing tags (instead of merging)",
    hint: "When off, provider genres/themes are merged alongside existing container tags.",
    checked: Boolean(policy.overwrite_tags),
  });

  const saveBtn = button("Save metadata settings", { variant: "filled" });
  saveBtn.type = "submit";
  const sweepBtn = button("Run auto-match now", { variant: "tonal", icon: "refresh" });
  sweepBtn.type = "button";
  const clearQueueBtn = button("Clear queue", { variant: "outlined" });
  clearQueueBtn.type = "button";

  const queueSummary = h("p", { class: "field__hint", text: "" });

  function paintDiagnostics() {
    const q = diag?.queue ?? {};
    queueSummary.textContent = `Queue: ${formatCount(q.pending ?? 0)} pending · ${formatCount(q.running ?? 0)} running · ${formatCount(q.done ?? 0)} done · ${formatCount(q.needs_review ?? 0)} needs review · ${formatCount(q.failed ?? 0)} failed`;
    for (const p of diag?.providers ?? []) {
      const pill = providerStatusBadges.get(p.provider);
      if (!pill) continue;
      if (p.state === "parked") {
        pill.textContent = `Parked (${p.parked_remaining_secs}s)`;
      } else if (p.state === "pacing") {
        pill.textContent = `${p.requests_last_min}/${p.max_per_min} rpm`;
      } else {
        pill.textContent = "Idle";
      }
    }
  }

  async function refreshDiagnostics() {
    try {
      const fresh = await admin.metadata.getConfig({ signal: ctx.signal });
      if (fresh?.diagnostics) {
        diag = fresh.diagnostics;
        paintDiagnostics();
      }
    } catch { /* ignore background poll errors */ }
  }

  sweepBtn.addEventListener("click", async () => {
    sweepBtn.disabled = true;
    try {
      const res = await admin.metadata.triggerMatch({}, { signal: ctx.signal });
      ctx.shell?.notify(`Queued ${formatCount(res?.enqueued ?? 0)} items for auto-match.`);
      await refreshDiagnostics();
    } catch (err) {
      ctx.shell?.reportError(err, "Could not start auto-match");
    } finally {
      sweepBtn.disabled = false;
    }
  });

  clearQueueBtn.addEventListener("click", async () => {
    clearQueueBtn.disabled = true;
    try {
      const res = await admin.metadata.clearQueue({ signal: ctx.signal });
      ctx.shell?.notify(`Cleared ${formatCount(res?.cleared ?? 0)} queued jobs.`);
      await refreshDiagnostics();
    } catch (err) {
      ctx.shell?.reportError(err, "Could not clear match queue");
    } finally {
      clearQueueBtn.disabled = false;
    }
  });

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    errorBox.hidden = true;
    const enabledProviders = [];
    for (const [id, cb] of providerCheckboxes) {
      if (cb.checked) enabledProviders.push(id);
    }
    const reviewMinPct = Number(reviewMinInput.value);
    if (!Number.isFinite(reviewMinPct) || reviewMinPct < 0 || reviewMinPct > 100) {
      errorBox.textContent = "Review minimum match must be between 0 and 100%.";
      errorBox.hidden = false;
      reviewMinInput.focus();
      return;
    }
    const patch = {
      enabled: enabledSwitch.input.checked,
      contact: String(contactInput.value ?? "").trim(),
      enabled_providers: enabledProviders,
      review_min_threshold: reviewMinPct / 100,
      default_policy: {
        ...policy,
        fetch_cover: true,
        overwrite_cover: overwriteCoverSwitch.input.checked,
        fetch_summary: true,
        overwrite_summary: overwriteSummarySwitch.input.checked,
        fetch_tags: true,
        overwrite_tags: overwriteTagsSwitch.input.checked,
        fetch_author: true,
        overwrite_author: Boolean(policy.overwrite_author),
        fetch_status_year: true,
      },
    };
    const typedKey = String(hcKeyInput.value ?? "").trim();
    if (typedKey !== "") patch.hardcover_api_key = typedKey;
    else if (clearHcCheckbox.checked) patch.clear_hardcover_api_key = true;

    saveBtn.disabled = true;
    saveBtn.textContent = "Saving…";
    try {
      const saved = await admin.metadata.patchConfig(patch, { signal: ctx.signal });
      cfg = saved?.config ?? cfg;
      diag = saved?.diagnostics ?? diag;
      hcKeyInput.value = "";
      hcKeyInput.placeholder = cfg.has_hardcover_api_key
        ? "Configured (leave blank to keep)"
        : "Paste personal Hardcover API token (optional)";
      clearHcCheckbox.checked = false;
      clearHcRow.hidden = !cfg.has_hardcover_api_key;
      paintDiagnostics();
      ctx.shell?.notify("Metadata settings saved.");
    } catch (err) {
      errorBox.textContent = err?.message || "Could not save metadata settings.";
      errorBox.hidden = false;
    } finally {
      saveBtn.disabled = false;
      saveBtn.textContent = "Save metadata settings";
    }
  });

  const timer = window.setInterval(refreshDiagnostics, 10_000);
  addDisposer?.(() => window.clearInterval(timer));

  form.append(
    enabledSwitch.row,
    contactField,
    h("h3", { class: "section__title", text: "Providers" }),
    providerList,
    hcField,
    reviewMinField,
    h("h3", { class: "section__title", text: "Default field policy" }),
    overwriteCoverSwitch.row,
    overwriteSummarySwitch.row,
    overwriteTagsSwitch.row,
    errorBox,
    queueSummary,
    h("div", { class: "page-actions" }, saveBtn, sweepBtn, clearQueueBtn),
  );
  paintDiagnostics();
  section.append(form);
}
