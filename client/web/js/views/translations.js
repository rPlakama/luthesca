/**
 * Luthesca — Translations view (`/translations`).
 *
 * Displays active background translation tasks (live-updated via SSE
 * `ao3_translation` events) and the per-account translation audit log
 * (including failures/errors, cancellations, and completed runs) for both
 * local library works (`local:<id>`) and AO3 works.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { badge, button, clear, emptyState, errorState, formatTime, h, progressLinear, svg } from "./ui.js";
import { ao3ErrorText } from "./ao3_session.js";
import { getEngineSpec, openTranslateSettingsDialog } from "./ao3_translate.js";

function workLinkInfo(targetId) {
  const raw = String(targetId ?? "").trim();
  if (!raw) return { label: "Unknown work", href: null, scope: "Work" };
  if (raw.startsWith("local:")) {
    const id = raw.slice("local:".length);
    return {
      label: `Library work #${id}`,
      href: `/works/${encodeURIComponent(id)}`,
      scope: "Library",
    };
  }
  return {
    label: `AO3 #${raw}`,
    href: `/ao3/works/${encodeURIComponent(raw)}`,
    scope: "AO3",
  };
}

function statusBadgeVariant(status) {
  const s = String(status ?? "").toLowerCase();
  if (s === "failed" || s === "error") return "warn";
  if (s === "done" || s === "completed") return "ok";
  return "";
}

function statusLabel(status) {
  const s = String(status ?? "").toLowerCase();
  if (s === "failed" || s === "error") return "Error";
  if (s === "done" || s === "completed") return "Done";
  if (s === "cancelled" || s === "canceled") return "Cancelled";
  if (s === "running") return "Running";
  return s || "Unknown";
}

function actionLabel(action) {
  if (action === "translate_work") return "Work translation";
  if (action === "translate_chapter") return "Chapter translation";
  return String(action || "Translation");
}

/** Renders `/translations`. */
export async function renderTranslations(ctx) {
  clear(ctx.root);
  ctx.setTitle("Translations");

  const view = h("div", { class: "view" });
  const page = h("div", { class: "page ao3-page" });
  view.append(page);
  ctx.root.append(view);

  let activeJob = null;
  let auditEntries = [];
  let prefs = null;
  let filterMode = "all"; // "all" | "failed" | "done"
  let loadError = null;
  let loading = true;
  let disposed = false;

  async function refresh() {
    loading = true;
    loadError = null;
    render();
    try {
      // W3-W1: load the per-account translation preferences alongside the job
      // queue so the page mirrors Mobile TranslationsScreen (active job +
      // preferences + audit). A prefs failure never blocks the job/audit view.
      const [data, prefsData] = await Promise.all([
        api.ao3.translation.jobs({ limit: 80 }, { signal: ctx.signal }),
        api.ao3.translation.getPrefs({ signal: ctx.signal }).catch(() => null),
      ]);
      activeJob = data?.active ?? null;
      auditEntries = Array.isArray(data?.audit) ? data.audit : [];
      prefs = prefsData ?? prefs;
    } catch (error) {
      if (error?.name === "AbortError") return;
      loadError = error;
    } finally {
      loading = false;
      if (!disposed) render();
    }
  }

  function onSseEvent(event) {
    if (disposed) return;
    const detail = event?.detail;
    if (!detail || detail.type !== "ao3_translation") return;
    const p = detail.payload ?? {};
    const status = String(p.status ?? p.state ?? "running").toLowerCase();
    activeJob = {
      work_id: p.work_id ?? p.workId ?? "",
      chapter_idx: Number(p.chapter_idx ?? p.chapterIdx ?? 1) || 1,
      target_lang: p.target_lang ?? p.targetLang ?? "",
      state: status,
      status,
      completed_chunks: Number(p.completed_chunks ?? p.done_blocks ?? 0) || 0,
      total_chunks: Number(p.total_chunks ?? p.total_blocks ?? 0) || 0,
      pct: Number(p.pct ?? 0) || 0,
      error: p.error ?? null,
      updated_at: p.updated_at ?? null,
    };
    render();
    if (status === "completed" || status === "done" || status === "failed" || status === "error" || status === "cancelled" || status === "canceled") {
      // Refresh audit log so the newly recorded entry appears immediately.
      void api.ao3.translation.jobs({ limit: 80 }, { signal: ctx.signal })
        .then((data) => {
          if (disposed) return;
          activeJob = data?.active ?? activeJob;
          auditEntries = Array.isArray(data?.audit) ? data.audit : auditEntries;
          render();
        })
        .catch(() => {});
    }
  }
  window.addEventListener("luthesca:sse-event", onSseEvent);
  ctx.onDispose(() => {
    disposed = true;
    window.removeEventListener("luthesca:sse-event", onSseEvent);
  });

  function renderActiveCard() {
    const card = h("section", { class: "settings-card stack", attrs: { "aria-label": "Active translation task" } },
      h("h2", { class: "settings-card__title", text: "Background tasks" }),
    );
    const state = String(activeJob?.state ?? activeJob?.status ?? "").toLowerCase();
    const isRunning = state === "running" || state === "queued";

    if (!activeJob || !isRunning) {
      card.append(
        h("p", {
          class: "muted",
          text: "No translation task is currently running. Start a translation from any book or AO3 work page — it will run in the background.",
        }),
      );
      return card;
    }

    const info = workLinkInfo(activeJob.work_id);
    const done = Number(activeJob.completed_chunks ?? activeJob.done_blocks ?? 0) || 0;
    const total = Number(activeJob.total_chunks ?? activeJob.total_blocks ?? 0) || 0;
    const pctVal = activeJob.pct !== undefined
      ? Number(activeJob.pct)
      : (total > 0 ? Math.round((done / total) * 100) : 0);
    const langBit = activeJob.target_lang ? ` → ${activeJob.target_lang}` : "";
    const chunkBit = total > 0 ? ` · ${done}/${total} blocks` : "";

    const titleNode = info.href
      ? h("a", {
        class: "breadcrumbs__link",
        attrs: { href: info.href },
        on: {
          click: (e) => {
            if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
            e.preventDefault();
            ctx.navigate(info.href);
          },
        },
      }, h("span", { text: `${info.label} · Ch. ${activeJob.chapter_idx}${langBit}${chunkBit}` }))
      : h("span", { text: `${info.label} · Ch. ${activeJob.chapter_idx}${langBit}${chunkBit}` });

    const cancelBtn = button("Cancel", {
      variant: "outlined",
      icon: "close",
      onClick: async () => {
        cancelBtn.disabled = true;
        try {
          await api.ao3.translation.cancelActive();
          ctx.shell.notify("Translation cancelled");
          await refresh();
        } catch (error) {
          ctx.shell.notify(ao3ErrorText(error), { error: true });
          cancelBtn.disabled = false;
        }
      },
    });

    card.append(
      h("div", { class: "ao3-tr-banner", attrs: { role: "status" } },
        h("div", { class: "ao3-tr-banner__progress" },
          titleNode,
          progressLinear(pctVal, "Translation progress"),
        ),
        cancelBtn,
      ),
    );
    return card;
  }

  function renderAuditCard() {
    const errCount = auditEntries.filter((e) => {
      const s = String(e?.status ?? "").toLowerCase();
      return s === "failed" || s === "error";
    }).length;

    const filterRow = h("div", { class: "ao3-chip-row", attrs: { role: "group", "aria-label": "Filter translation audit" } });
    const filters = [
      { id: "all", label: `All (${auditEntries.length})` },
      { id: "failed", label: `Errors (${errCount})` },
      { id: "done", label: "Completed" },
    ];
    for (const f of filters) {
      const chip = h("button", {
        class: "filter-chip",
        type: "button",
        attrs: { "aria-pressed": String(filterMode === f.id) },
        on: {
          click: () => {
            filterMode = f.id;
            render();
          },
        },
      }, h("span", { text: f.label }));
      filterRow.append(chip);
    }

    const card = h("section", { class: "settings-card stack", attrs: { "aria-label": "Translation audit log" } },
      h("div", { class: "ao3-row-between" },
        h("div", {},
          h("h2", { class: "settings-card__title", text: "Translation audit & errors" }),
          h("p", { class: "settings-card__subtitle", text: "Recent background translation tasks and any provider or validation errors." }),
        ),
        filterRow,
      ),
    );

    const filtered = auditEntries.filter((entry) => {
      const s = String(entry?.status ?? "").toLowerCase();
      if (filterMode === "failed") return s === "failed" || s === "error";
      if (filterMode === "done") return s === "done" || s === "completed";
      return true;
    });

    if (filtered.length === 0) {
      card.append(
        emptyState({
          icon: "translate",
          title: filterMode === "failed" ? "No translation errors" : "No translation history yet",
          text: filterMode === "failed"
            ? "All recent translation tasks finished without errors."
            : "Completed, cancelled, and failed translation tasks will appear here.",
        }),
      );
      return card;
    }

    const list = h("ul", { class: "ao3-errors-list" });
    for (const entry of filtered) {
      const info = workLinkInfo(entry.target_id);
      const isErr = String(entry.status ?? "").toLowerCase() === "failed"
        || String(entry.status ?? "").toLowerCase() === "error";
      const linkEl = info.href
        ? h("a", {
          class: "breadcrumbs__link",
          attrs: { href: info.href },
          on: {
            click: (e) => {
              if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
              e.preventDefault();
              ctx.navigate(info.href);
            },
          },
        }, h("span", { text: info.label }))
        : h("span", { text: info.label });

      const detailEl = entry.detail
        ? h("p", {
          class: isErr ? "form-error" : "muted",
          text: String(entry.detail),
        })
        : null;

      list.append(
        h("li", {},
          badge(statusLabel(entry.status), statusBadgeVariant(entry.status)),
          badge(info.scope),
          h("strong", { text: actionLabel(entry.action) }),
          linkEl,
          entry.created_at ? h("span", { class: "muted", text: formatTime(entry.created_at) }) : null,
          detailEl,
        ),
      );
    }
    card.append(list);
    return card;
  }

  /** Compact read-only summary of the per-account translation preferences. */
  function renderPrefsCard() {
    const src = prefs?.prefs && typeof prefs.prefs === "object" ? prefs.prefs : (prefs ?? {});
    const targetLang = String(src.target_lang ?? src.targetLang ?? "en") || "en";
    const engineKey = String(src.engine ?? src.engineKind ?? "openai_compat") || "openai_compat";
    const useDefault = src.use_admin_default !== undefined
      ? Boolean(src.use_admin_default)
      : Boolean(src.useAdminDefault);
    const adminDefault = src.admin_default_engine ?? src.adminDefaultSummary ?? prefs?.admin_default_engine ?? null;
    const translateNotes = src.translate_notes !== undefined
      ? Boolean(src.translate_notes)
      : Boolean(src.translateNotes);
    const glossary = src.glossary;
    let glossaryCount = 0;
    if (Array.isArray(glossary)) glossaryCount = glossary.length;
    else if (glossary && typeof glossary === "object") glossaryCount = Object.keys(glossary).length;
    else if (typeof glossary === "string" && glossary.trim() !== "") {
      glossaryCount = glossary.split(/\r?\n/).filter((line) => line.trim() !== "").length;
    }
    const engineLabel = useDefault
      ? `Admin default${adminDefault ? ` · ${adminDefault}` : ""}`
      : (getEngineSpec(engineKey)?.label ?? engineKey);

    const card = h("section", { class: "settings-card stack", attrs: { "aria-label": "Translation preferences" } },
      h("div", { class: "ao3-row-between" },
        h("div", {},
          h("h2", { class: "settings-card__title", text: "Translation preferences" }),
          h("p", { class: "settings-card__subtitle", text: "Target language, provider, glossary and author-note handling for your account." }),
        ),
        button("Edit preferences", {
          variant: "tonal",
          icon: "settings",
          onClick: () => openTranslateSettingsDialog(ctx, {
            onSaved: (saved) => {
              prefs = saved ?? prefs;
              render();
            },
          }),
        }),
      ),
    );
    if (!prefs) {
      card.append(h("p", { class: "muted", text: "Preferences are not available right now — open the settings dialog to retry." }));
      return card;
    }
    const details = h("dl", { class: "info-grid" });
    const addInfo = (label, value) => {
      details.append(h("div", {}, h("dt", { text: label }), h("dd", { text: String(value) })));
    };
    addInfo("Target language", targetLang);
    addInfo("Provider", engineLabel);
    addInfo("Author notes", translateNotes ? "Translated" : "Original only");
    addInfo("Glossary", glossaryCount > 0 ? `${glossaryCount} ${glossaryCount === 1 ? "term" : "terms"}` : "None");
    card.append(details);
    return card;
  }

  function render() {
    clear(page);
    const header = h("header", { class: "page-header" },
      h("div", { class: "page-header__text" },
        h("h1", { class: "page-title", text: "Translations" }),
        h("p", { class: "page-subtitle", text: "Background translation queue, audit history, and error diagnostics." }),
      ),
      h("div", { class: "page-actions" },
        button("Settings", {
          variant: "outlined",
          icon: "settings",
          onClick: () => openTranslateSettingsDialog(ctx),
        }),
        button("Refresh", {
          variant: "tonal",
          icon: "refresh",
          attrs: { disabled: loading ? "" : null },
          onClick: () => void refresh(),
        }),
      ),
    );
    page.append(header);

    if (loading && !activeJob && auditEntries.length === 0) {
      page.append(h("p", { class: "muted", text: "Loading translation tasks…" }));
      return;
    }

    if (loadError) {
      page.append(
        errorState({
          title: "Translation service unavailable",
          text: ao3ErrorText(loadError),
          onRetry: () => void refresh(),
        }),
      );
      return;
    }

    page.append(renderActiveCard(), renderPrefsCard(), renderAuditCard());
  }

  await refresh();
}

export default renderTranslations;
