/**
 * Luthesca — Admin -> External tab (AO3 integration & translation policy).
 *
 * Manages `GET /api/v1/admin/external/ao3` and `PATCH /api/v1/admin/external/ao3`,
 * updates live shell feature flags immediately on save, and displays AO3
 * governor / cache / upstream-error / audit diagnostics.
 *
 * No bundler, no framework, no inline handlers.
 */

import { admin } from "../api.js";
import { badge, button, clear, errorState, formatCount, formatTime, h } from "./ui.js";
import { TRANSLATION_ENGINES, getEngineSpec } from "./ao3_translate.js";
import { renderAdminMetadata } from "./admin_metadata.js";
import { renderAdminMetadataReview } from "./admin_metadata_review.js";

const ENGINE_OPTIONS = [
  { value: "none", label: "None (user-configured only)" },
  ...TRANSLATION_ENGINES,
];

function parseLocalPort(url) {
  const raw = String(url ?? "").trim();
  const match = raw.match(/:(\d{1,5})(?:\/|$)/);
  if (match) {
    const n = Number(match[1]);
    if (Number.isInteger(n) && n >= 1 && n <= 65535) return n;
  }
  return 8191;
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 403) return "This account does not have administrator rights.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}

function normalizeConfig(raw) {
  const src = raw?.config && typeof raw.config === "object" ? raw.config : (raw ?? {});
  return {
    enabled: Boolean(src.enabled ?? src.ao3_enabled),
    allowWrites: Boolean(src.allow_writes ?? src.allowWrites ?? src.ao3_writes_enabled),
    baseUrl: String(src.base_url ?? src.baseUrl ?? "https://archiveofourown.org"),
    searchBaseUrl: String(src.search_base_url ?? src.searchBaseUrl ?? ""),
    workBaseUrl: String(src.work_base_url ?? src.workBaseUrl ?? ""),
    minSpacingMs: Number(src.min_spacing_ms ?? src.minSpacingMs ?? 2000) || 2000,
    cacheImages: src.cache_images !== undefined ? Boolean(src.cache_images) : (src.cacheImages !== undefined ? Boolean(src.cacheImages) : true),
    userAgent: String(src.user_agent ?? src.userAgent ?? ""),
    translationEnabled: Boolean(src.translation_enabled ?? src.translationEnabled ?? src.ao3_translation_enabled),
    allowRemoteLocalModels: Boolean(src.allow_remote_local_models ?? src.allowRemoteLocalModels),
    defaultEngine: String(src.default_translation_engine ?? src.defaultTranslationEngine ?? "none") || "none",
    defaultEndpoint: String(src.default_translation_endpoint ?? src.defaultTranslationEndpoint ?? ""),
    defaultModel: String(src.default_translation_model ?? src.defaultTranslationModel ?? ""),
    hasDefaultApiKey: Boolean(
      src.has_default_api_key ?? src.hasDefaultApiKey ?? src.default_translation_api_key_set,
    ),
    flaresolverrMode: String(src.flaresolverr_mode ?? src.flaresolverrMode ?? "off") || "off",
    flaresolverrUrl: String(src.flaresolverr_url ?? src.flaresolverrUrl ?? "http://127.0.0.1:8191") || "http://127.0.0.1:8191",
    flaresolverrAllowRemote: Boolean(src.flaresolverr_allow_remote ?? src.flaresolverrAllowRemote),
  };
}

function normalizeDiagnostics(raw) {
  const diag = raw?.diagnostics && typeof raw.diagnostics === "object"
    ? raw.diagnostics
    : (raw?.stats && typeof raw.stats === "object" ? raw.stats : {});
  const gov = diag.governor && typeof diag.governor === "object" ? diag.governor : {};
  const recentErrors = Array.isArray(diag.recent_errors ?? diag.recentErrors)
    ? (diag.recent_errors ?? diag.recentErrors)
    : [];
  const solver = diag.solver && typeof diag.solver === "object" ? diag.solver : {};
  const mirrors = Array.isArray(diag.mirrors) ? diag.mirrors : [];
  return {
    governorState: String(gov.state ?? diag.governor_state ?? diag.governorState ?? "idle"),
    spacingMs: Number(gov.min_spacing_ms ?? diag.min_spacing_ms ?? raw?.config?.min_spacing_ms ?? raw?.min_spacing_ms ?? 2000) || 2000,
    cachedWorks: Number(diag.cached_works ?? diag.cachedWorks ?? 0) || 0,
    cachedImages: Number(diag.cached_images ?? diag.cachedImages ?? 0) || 0,
    knownTags: Number(diag.known_tags ?? diag.knownTags ?? 0) || 0,
    errorCount: Number(diag.recent_error_count ?? diag.recentErrorCount ?? recentErrors.length) || 0,
    recentErrors,
    auditEntries: Number(diag.audit_entries ?? diag.auditEntries ?? diag.audit_count ?? 0) || 0,
    mirrors,
    solver: {
      mode: String(solver.mode ?? raw?.config?.flaresolverr_mode ?? "off"),
      reachable: Boolean(solver.reachable),
      version: solver.version ? String(solver.version) : "",
      solvesLastHour: Number(solver.solves_last_hour ?? solver.solvesLastHour ?? 0) || 0,
      hourlyBudget: Number(solver.hourly_budget ?? solver.hourlyBudget ?? 20) || 20,
      cooldownRemainingSecs: Number(solver.cooldown_remaining_secs ?? solver.cooldownRemainingSecs ?? 0) || 0,
      lastError: solver.last_error ? String(solver.last_error) : "",
    },
  };
}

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

function textField({ id, label, value, type = "text", placeholder = "", hint = "", attrs = {} }) {
  const input = h("input", {
    class: "text-field",
    id,
    type,
    attrs: { placeholder, ...attrs },
  });
  input.value = String(value ?? "");
  const wrapper = h("div", { class: "field" },
    h("label", { class: "field__label", attrs: { for: id }, text: label }),
    input,
    hint ? h("p", { class: "field__hint", text: hint }) : null,
  );
  return { wrapper, input };
}

export async function renderAdminExternal({ panel, section = "translations", ctx, addDisposer }) {
  clear(panel);
  if (section === "metadata") {
    const host = h("div", { class: "meta-admin-host" });
    panel.append(host);
    await renderAdminMetadata({ host, ctx, addDisposer });
    if (ctx.debug) ctx.debug.patch("admin", { tab: "external", section });
    return;
  }
  if (section === "metadata_review") {
    const host = h("div", { class: "meta-admin-host" });
    panel.append(host);
    await renderAdminMetadataReview({ host, ctx });
    if (ctx.debug) ctx.debug.patch("admin", { tab: "external", section });
    return;
  }

  panel.append(h("p", { class: "muted", text: "Loading external integration settings…" }));

  let payload;
  try {
    payload = await admin.external.ao3.get({ signal: ctx.signal });
  } catch (error) {
    if (error?.name === "AbortError") return;
    clear(panel);
    panel.append(errorState({
      title: "Could not load external settings",
      text: errorText(error),
      onRetry: () => renderAdminExternal({ panel, section, ctx, addDisposer }),
    }));
    return;
  }

  let cfg = normalizeConfig(payload);
  let diag = normalizeDiagnostics(payload);

  clear(panel);
  const form = h("form", { class: "stack", attrs: { novalidate: "" } });

  // 1. AO3 Integration Card
  const ao3Card = h("section", { class: "settings-card", attrs: { "aria-label": "AO3 integration" } });
  ao3Card.append(
    h("h2", { class: "settings-card__title", text: "AO3 integration" }),
    h("p", { class: "settings-card__subtitle", text: "Configure Archive of Our Own browsing, caching, and reader write permissions." }),
  );

  const enabledSwitch = switchRow({
    id: "ao3-enabled",
    label: "Enable AO3",
    hint: "Shows the AO3 destination in navigation, Home Continue reading, and Global Search.",
    checked: cfg.enabled,
  });
  const writesSwitch = switchRow({
    id: "ao3-allow-writes",
    label: "Allow reader writes",
    hint: "Allows signed-in AO3 readers to send kudos, post/edit/delete comments, manage bookmarks, subscribe, and mark works for later.",
    checked: cfg.allowWrites,
  });
  const cacheImagesSwitch = switchRow({
    id: "ao3-cache-images",
    label: "Cache embedded images",
    hint: "Proxies and caches work images locally to avoid leaking reader IP addresses to third-party image hosts.",
    checked: cfg.cacheImages,
  });

  const AO3_MIRRORS = [
    { value: "https://archiveofourown.org", label: "archiveofourown.org (Official primary)" },
    { value: "https://archiveofourown.gay", label: "archiveofourown.gay (Official mirror)" },
    { value: "https://ao3.org", label: "ao3.org (Official short domain)" },
    { value: "https://archive.transformativeworks.org", label: "archive.transformativeworks.org (OTW mirror)" },
    { value: "__custom__", label: "Custom URL…" },
  ];

  const baseUrlField = textField({
    id: "ao3-base-url",
    label: "Actions / Primary Mirror URL",
    type: "url",
    value: cfg.baseUrl,
    placeholder: "https://archiveofourown.org",
    hint: "Primary mirror for signed-in actions, writes, personal lists, and restricted works.",
  });
  const searchBaseUrlField = textField({
    id: "ao3-search-base-url",
    label: "Search / Browse Mirror URL",
    type: "url",
    value: cfg.searchBaseUrl,
    placeholder: "https://archiveofourown.gay (default)",
    hint: "Optional override for Search, Tags, and Autocomplete. Leave blank for automatic mirror splitting.",
  });
  const workBaseUrlField = textField({
    id: "ao3-work-base-url",
    label: "Work / Fanfic Load Mirror URL",
    type: "url",
    value: cfg.workBaseUrl,
    placeholder: "https://archive.transformativeworks.org (default)",
    hint: "Optional override for Work & Chapter loads. Leave blank for automatic mirror splitting.",
  });
  const normalizedInitUrl = cfg.baseUrl.trim().replace(/\/+$/, "");
  const matchedMirror = AO3_MIRRORS.find((m) => m.value === normalizedInitUrl)?.value ?? "__custom__";
  const mirrorSelect = h("select", { class: "select", id: "ao3-mirror-preset", attrs: { "aria-label": "AO3 mirror preset" } },
    ...AO3_MIRRORS.map((m) => h("option", { value: m.value, text: m.label, selected: m.value === matchedMirror })),
  );
  mirrorSelect.value = matchedMirror;
  mirrorSelect.addEventListener("change", () => {
    if (mirrorSelect.value !== "__custom__") {
      baseUrlField.input.value = mirrorSelect.value;
    } else {
      baseUrlField.input.focus();
    }
  });
  baseUrlField.input.addEventListener("input", () => {
    const cur = baseUrlField.input.value.trim().replace(/\/+$/, "");
    mirrorSelect.value = AO3_MIRRORS.find((m) => m.value === cur)?.value ?? "__custom__";
  });
  const mirrorField = h("div", { class: "field" },
    h("label", { class: "field__label", attrs: { for: "ao3-mirror-preset" }, text: "AO3 Mirror" }),
    mirrorSelect,
    h("p", { class: "field__hint", text: "Choose an official AO3 mirror or enter a custom origin below." }),
  );
  const spacingField = textField({
    id: "ao3-min-spacing",
    label: "Min request spacing (ms)",
    type: "number",
    value: String(cfg.minSpacingMs),
    placeholder: "2000",
    hint: "Minimum polite delay between upstream requests (default 2000 ms).",
    attrs: { min: "500", max: "60000", step: "100" },
  });

  const solverEnabledSwitch = switchRow({
    id: "ao3-flaresolverr-enabled",
    label: "Enable FlareSolverr",
    hint: "Use local FlareSolverr on the server to bypass Cloudflare challenges for AO3 reads.",
    checked: cfg.flaresolverrMode !== "off",
  });
  const solverPortField = textField({
    id: "ao3-flaresolverr-port",
    label: "FlareSolverr local port",
    type: "number",
    value: String(parseLocalPort(cfg.flaresolverrUrl)),
    placeholder: "8191",
    hint: "Local port on this server where FlareSolverr is running (http://127.0.0.1:<port>).",
    attrs: { min: "1", max: "65535", step: "1" },
  });
  const pingStatus = h("span", { class: "muted", attrs: { role: "status", "aria-live": "polite" } });
  const pingButton = button("Ping FlareSolverr", {
    variant: "outlined",
    icon: "refresh",
    onClick: async () => {
      const port = Number(solverPortField.input.value);
      if (!Number.isInteger(port) || port < 1 || port > 65535) {
        pingStatus.textContent = "Enter a valid port between 1 and 65535.";
        solverPortField.input.focus();
        return;
      }
      pingButton.disabled = true;
      pingStatus.textContent = `Pinging 127.0.0.1:${port}…`;
      try {
        const res = await admin.external.ao3.pingFlaresolverr(port, { signal: ctx.signal });
        if (res?.reachable) {
          const ver = res.version ? `v${res.version}` : "ok";
          const ms = Number.isFinite(res.latency_ms) ? `${res.latency_ms} ms` : "";
          pingStatus.textContent = ["Reachable", ver, ms].filter(Boolean).join(" · ");
        } else {
          pingStatus.textContent = res?.error || `Unreachable at 127.0.0.1:${port}.`;
        }
      } catch (error) {
        if (error?.name !== "AbortError") pingStatus.textContent = errorText(error);
      } finally {
        pingButton.disabled = false;
      }
    },
  });
  const solverPingRow = h("div", { class: "ao3-actions-row" }, pingButton, pingStatus);

  const upstreamGrid = h(
    "div",
    { class: "ao3-form-grid" },
    mirrorField,
    baseUrlField.wrapper,
    searchBaseUrlField.wrapper,
    workBaseUrlField.wrapper,
    spacingField.wrapper,
  );
  ao3Card.append(
    enabledSwitch.row,
    writesSwitch.row,
    upstreamGrid,
    cacheImagesSwitch.row,
  );

  // 1b. FlareSolverr Card
  const solverCard = h("section", { class: "settings-card", attrs: { "aria-label": "FlareSolverr" } });
  solverCard.append(
    h("h2", { class: "settings-card__title", text: "FlareSolverr" }),
    h("p", { class: "settings-card__subtitle", text: "Optional local Cloudflare solver used by AO3 requests." }),
    solverEnabledSwitch.row,
    solverPortField.wrapper,
    solverPingRow,
  );

  // 2. Translation Policy & Default Engine Card
  const trCard = h("section", { class: "settings-card", attrs: { "aria-label": "Translation policy and default engine" } });
  trCard.append(
    h("h2", { class: "settings-card__title", text: "Translation policy & default engine" }),
    h("p", { class: "settings-card__subtitle", text: "Control translation for local books and AO3 works, and optionally provide a server-wide default engine." }),
  );

  const trEnabledSwitch = switchRow({
    id: "ao3-translation-enabled",
    label: "Enable translation",
    hint: "Allows readers to translate work titles, summaries, and chapters (local books and AO3).",
    checked: cfg.translationEnabled,
  });
  const remoteLocalSwitch = switchRow({
    id: "ao3-remote-local-models",
    label: "Allow remote local-model URLs",
    hint: "Permits non-loopback endpoints for Ollama or LibreTranslate (e.g. a LAN host).",
    checked: cfg.allowRemoteLocalModels,
  });

  const engineSelect = h("select", { class: "select-field", id: "ao3-default-engine" },
    ...ENGINE_OPTIONS.map((opt) => h("option", { value: opt.value, text: opt.label })),
  );
  const resolvedInitial = getEngineSpec(cfg.defaultEngine)?.value
    ?? (ENGINE_OPTIONS.some((opt) => opt.value === cfg.defaultEngine) ? cfg.defaultEngine : "none");
  engineSelect.value = resolvedInitial;
  const engineField = h("div", { class: "field" },
    h("label", { class: "field__label", attrs: { for: "ao3-default-engine" }, text: "Admin default engine" }),
    engineSelect,
  );

  const endpointField = textField({
    id: "ao3-default-endpoint",
    label: "Endpoint URL",
    type: "url",
    value: cfg.defaultEndpoint,
    placeholder: "http://127.0.0.1:5000",
  });
  const modelField = textField({
    id: "ao3-default-model",
    label: "Model name",
    value: cfg.defaultModel,
    placeholder: "e.g. gpt-4o-mini",
  });
  const apiKeyField = textField({
    id: "ao3-default-api-key",
    label: "API key",
    type: "password",
    value: "",
    placeholder: cfg.hasDefaultApiKey ? "Configured (leave blank to keep)" : "Enter API key (optional)",
    attrs: { autocomplete: "new-password" },
  });

  const clearKeyCheckbox = h("input", { type: "checkbox", id: "ao3-clear-api-key" });
  const clearKeyRow = h("label", { class: "checkbox-field", attrs: { for: "ao3-clear-api-key" } },
    clearKeyCheckbox,
    h("span", { text: "Clear saved API key" }),
  );
  const engineHint = h("p", { class: "field__hint" });

  const trPingStatus = h("span", { class: "muted", attrs: { role: "status", "aria-live": "polite" } });
  const trPingButton = button("Ping translation engine", {
    variant: "outlined",
    icon: "refresh",
    onClick: async () => {
      const engine = engineSelect.value;
      if (!engine || engine === "none") {
        trPingStatus.textContent = "Select a translation engine first.";
        return;
      }
      trPingButton.disabled = true;
      const spec = getEngineSpec(engine);
      const targetLabel = String(endpointField.input.value ?? "").trim() || spec?.endpointPlaceholder || engine;
      trPingStatus.textContent = `Pinging ${targetLabel}…`;
      try {
        const res = await admin.external.ao3.pingTranslation({
          engine,
          endpoint: String(endpointField.input.value ?? "").trim(),
          allow_remote: remoteLocalSwitch.input.checked,
        }, { signal: ctx.signal });
        if (res?.reachable) {
          const ms = Number.isFinite(res.latency_ms) ? `${res.latency_ms} ms` : "";
          trPingStatus.textContent = ["Reachable", res.detail, ms].filter(Boolean).join(" · ");
        } else {
          trPingStatus.textContent = res?.error || `Unreachable at ${targetLabel}.`;
        }
      } catch (error) {
        if (error?.name !== "AbortError") trPingStatus.textContent = errorText(error);
      } finally {
        trPingButton.disabled = false;
      }
    },
  });
  const trPingRow = h("div", { class: "ao3-actions-row" }, trPingButton, trPingStatus);

  const syncEngineFields = () => {
    const val = engineSelect.value;
    const spec = getEngineSpec(val);
    const isNone = val === "none" || !spec;
    endpointField.wrapper.hidden = isNone;
    modelField.wrapper.hidden = isNone || !spec.needsModel;
    apiKeyField.wrapper.hidden = isNone || spec.apiKeyMode === "none";
    clearKeyRow.hidden = isNone || !cfg.hasDefaultApiKey || spec.apiKeyMode === "none";
    trPingRow.hidden = isNone;
    trPingStatus.textContent = "";
    if (!isNone) {
      endpointField.input.placeholder = spec.endpointPlaceholder;
      if (spec.needsModel) modelField.input.placeholder = spec.modelPlaceholder || "Model name";
      apiKeyField.input.placeholder = cfg.hasDefaultApiKey
        ? "Configured (leave blank to keep)"
        : (spec.apiKeyMode === "required" ? "Enter API key" : "Enter API key (optional)");
      engineHint.textContent = spec.hint || "";
      engineHint.hidden = !spec.hint;
    } else {
      engineHint.textContent = "Each user configures their own translation engine in Translation settings.";
      engineHint.hidden = false;
    }
  };
  syncEngineFields();
  engineSelect.addEventListener("change", syncEngineFields);

  const trGrid = h("div", { class: "ao3-form-grid" },
    engineField,
    endpointField.wrapper,
    modelField.wrapper,
    apiKeyField.wrapper,
  );
  trCard.append(trEnabledSwitch.row, remoteLocalSwitch.row, trGrid, engineHint, clearKeyRow, trPingRow);

  const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
  const saveButton = button("Save settings", { variant: "filled", icon: "check", type: "submit" });
  const saveActions = h("div", { class: "page-actions" }, saveButton);

  if (section === "ao3") {
    form.append(ao3Card, errorBox, saveActions);
  } else if (section === "flaresolverr") {
    form.append(solverCard, errorBox, saveActions);
  } else {
    form.append(trCard, errorBox, saveActions);
  }

  // 3. AO3 Diagnostics Card
  const diagCard = h("section", { class: "settings-card", attrs: { "aria-label": "AO3 diagnostics" } });
  const diagGrid = h("dl", { class: "stat-grid" });
  const errorsHost = h("div", {});
  const refreshButton = button("Refresh", {
    variant: "text",
    icon: "refresh",
    onClick: () => refreshDiagnostics(),
  });
  const exportKnownTagsLink = h("a", {
    class: "button button--outlined",
    attrs: {
      href: admin.external.ao3.knownTagsExportUrl(),
      download: "ao3_known_tags.db",
    },
    text: "Export ao3_known_tags.db",
  });
  const importFileInput = h("input", {
    type: "file",
    hidden: true,
    attrs: { accept: ".db,.sqlite,.sqlite3,application/vnd.sqlite3", "aria-label": "Import ao3_known_tags.db" },
  });
  const importKnownTagsBtn = button("Import tags .db", {
    variant: "tonal",
    onClick: () => {
      importFileInput.value = "";
      importFileInput.click();
    },
  });
  importFileInput.addEventListener("change", async () => {
    const file = importFileInput.files?.[0];
    if (!file) return;
    importKnownTagsBtn.disabled = true;
    importKnownTagsBtn.textContent = "Importing…";
    try {
      const res = await admin.external.ao3.importKnownTags(file, { signal: ctx.signal });
      const imported = Number(res?.imported ?? 0);
      const total = Number(res?.total ?? 0);
      ctx.shell?.notify(`Merged ${formatCount(imported)} known tags (${formatCount(total)} total).`);
      await refreshDiagnostics();
    } catch (error) {
      if (error?.name !== "AbortError") ctx.shell?.reportError(error, "Could not import ao3_known_tags.db");
    } finally {
      importKnownTagsBtn.disabled = false;
      importKnownTagsBtn.textContent = "Import tags .db";
    }
  });
  const knownTagsActions = h("div", { class: "ao3-actions-row", hidden: !cfg.enabled },
    exportKnownTagsLink,
    importKnownTagsBtn,
    importFileInput,
  );
  diagCard.append(
    h("div", { class: "section__header" },
      h("div", {},
        h("h2", { class: "settings-card__title", text: "AO3 diagnostics" }),
        h("p", { class: "settings-card__subtitle", text: "Governor spacing, local cache counts, shareable Known Tags database, recent HTTP errors, and audit activity." }),
      ),
      refreshButton,
    ),
    diagGrid,
    knownTagsActions,
    errorsHost,
  );

  function formatSolverSummary(solver) {
    if (!solver || solver.mode === "off") return "off";
    const reach = solver.reachable
      ? (solver.version ? `reachable (${solver.version})` : "reachable")
      : "unreachable";
    const parts = [
      "on",
      reach,
      `${formatCount(solver.solvesLastHour)}/${formatCount(solver.hourlyBudget)} hr`,
    ];
    if (solver.cooldownRemainingSecs > 0) parts.push(`cooldown ${solver.cooldownRemainingSecs}s`);
    if (solver.lastError) parts.push(`err: ${solver.lastError}`);
    return parts.join(" · ");
  }

  function renderDiagnostics() {
    clear(diagGrid);
    const stats = [
      ["Governor", `${diag.governorState} · ${formatCount(diag.spacingMs)} ms`],
      ["FlareSolverr", formatSolverSummary(diag.solver)],
      ["Cached works", formatCount(diag.cachedWorks)],
      ["Cached images", formatCount(diag.cachedImages)],
      ["Known tags", formatCount(diag.knownTags)],
      ["Recent HTTP errors", formatCount(diag.errorCount)],
      ["Audit log entries", formatCount(diag.auditEntries)],
    ];
    for (const m of diag.mirrors) {
      const laneName = String(m?.lane ?? "mirror").replace(/^./, (c) => c.toUpperCase());
      const host = String(m?.origin ?? "").replace(/^https?:\/\//, "");
      const statusText = m?.healthy
        ? (m?.last_status ? `ok (${m.last_status})` : "ready")
        : `cooldown ${Number(m?.cooldown_remaining_secs ?? 0)}s`;
      stats.push([`Mirror (${laneName})`, `${host} · ${statusText}`]);
    }
    for (const [label, value] of stats) {
      diagGrid.append(h("div", { class: "stat-card" }, h("dt", { text: label }), h("dd", { text: value })));
    }
    clear(errorsHost);
    if (diag.recentErrors.length > 0) {
      const details = h("details", { class: "ao3-errors-details" });
      details.append(h("summary", { text: `Recent upstream HTTP errors (${diag.recentErrors.length})` }));
      const list = h("ul", { class: "ao3-errors-list" });
      for (const err of diag.recentErrors) {
        const status = err?.status ?? err?.http_status ?? "ERR";
        const path = err?.path ?? err?.url ?? "";
        const message = err?.message ?? err?.error ?? "";
        const at = err?.at ?? err?.timestamp ?? err?.created_at ?? null;
        list.append(h("li", {},
          badge(`HTTP ${status}`),
          path ? h("code", { text: String(path) }) : null,
          message ? h("span", { text: String(message) }) : null,
          at ? h("span", { class: "muted", text: formatTime(at) }) : null,
        ));
      }
      details.append(list);
      errorsHost.append(details);
    }
  }

  async function refreshDiagnostics() {
    refreshButton.disabled = true;
    try {
      const fresh = await admin.external.ao3.get({ signal: ctx.signal });
      diag = normalizeDiagnostics(fresh);
      renderDiagnostics();
    } catch (error) {
      if (error?.name !== "AbortError") ctx.shell?.reportError(error, "Could not refresh AO3 diagnostics");
    } finally {
      refreshButton.disabled = false;
    }
  }

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    errorBox.hidden = true;
    const baseUrl = String(baseUrlField.input.value ?? "").trim() || "https://archiveofourown.org";
    const minSpacingMs = Number(spacingField.input.value);
    if (!Number.isFinite(minSpacingMs) || minSpacingMs < 500) {
      errorBox.textContent = "Minimum request spacing must be at least 500 ms.";
      errorBox.hidden = false;
      spacingField.input.focus();
      return;
    }
    const solverPort = Number(solverPortField.input.value);
    if (!Number.isInteger(solverPort) || solverPort < 1 || solverPort > 65535) {
      errorBox.textContent = "FlareSolverr local port must be between 1 and 65535.";
      errorBox.hidden = false;
      solverPortField.input.focus();
      return;
    }
    const patchBody = {
      enabled: enabledSwitch.input.checked,
      allow_writes: writesSwitch.input.checked,
      base_url: baseUrl,
      search_base_url: String(searchBaseUrlField.input.value ?? "").trim(),
      work_base_url: String(workBaseUrlField.input.value ?? "").trim(),
      min_spacing_ms: Math.round(minSpacingMs),
      cache_images: cacheImagesSwitch.input.checked,
      translation_enabled: trEnabledSwitch.input.checked,
      allow_remote_local_models: remoteLocalSwitch.input.checked,
      default_translation_engine: engineSelect.value,
      default_translation_endpoint: engineSelect.value === "none" ? "" : String(endpointField.input.value ?? "").trim(),
      default_translation_model: getEngineSpec(engineSelect.value)?.needsModel
        ? String(modelField.input.value ?? "").trim()
        : "",
      flaresolverr_mode: solverEnabledSwitch.input.checked ? "auto" : "off",
      flaresolverr_url: `http://127.0.0.1:${solverPort}`,
      flaresolverr_allow_remote: false,
    };
    const typedKey = String(apiKeyField.input.value ?? "").trim();
    if (typedKey !== "") {
      patchBody.default_translation_api_key = typedKey;
    } else if (clearKeyCheckbox.checked) {
      patchBody.clear_default_translation_api_key = true;
    }

    saveButton.disabled = true;
    saveButton.textContent = "Saving…";
    try {
      const saved = await admin.external.ao3.patch(patchBody, { signal: ctx.signal });
      cfg = normalizeConfig(saved ?? patchBody);
      diag = normalizeDiagnostics(saved ?? payload);
      apiKeyField.input.value = "";
      apiKeyField.input.placeholder = cfg.hasDefaultApiKey ? "Configured (leave blank to keep)" : "Enter API key (optional)";
      clearKeyCheckbox.checked = false;
      clearKeyRow.hidden = !cfg.hasDefaultApiKey;
      ctx.setFeatures?.({
        ao3Enabled: cfg.enabled,
        ao3WritesEnabled: cfg.allowWrites,
        ao3TranslationEnabled: cfg.translationEnabled,
      });
      renderDiagnostics();
      knownTagsActions.hidden = !cfg.enabled;
      ctx.shell?.notify("Settings Saved");
      await refreshDiagnostics();
    } catch (error) {
      if (error?.name === "AbortError") return;
      errorBox.textContent = errorText(error);
      errorBox.hidden = false;
    } finally {
      saveButton.disabled = false;
      saveButton.textContent = "Save settings";
    }
  });

  renderDiagnostics();
  if (section === "ao3") {
    panel.append(form, diagCard);
  } else {
    panel.append(form);
  }
  if (ctx.debug) ctx.debug.patch("admin", { tab: "external", section, ao3Enabled: cfg.enabled });
}

export default renderAdminExternal;
