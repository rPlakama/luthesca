/**
 * Luthesca — Admin → API tab.
 *
 * Policy controls (`GET/PATCH /api/v1/admin/api/settings`) and all-account key
 * oversight (`GET /api/v1/admin/api/keys`, `POST .../keys/{id}`).
 */

import { adminApi } from "../api_keys.js";
import { badge, button, clear, errorState, formatCount, formatTime, h } from "./ui.js";

const NUMBER_FIELDS = [
  ["max_keys_per_account", "Max active keys per account", 1, 1000],
  ["max_requests_per_minute", "Requests per minute per key", 1, 100000],
  ["default_expiry_days", "Default expiry (days, 0 = never)", 0, 3650],
];

const SWITCH_FIELDS = [
  ["enabled", "Enable API access"],
  ["user_keys_enabled", "Allow reader accounts to create keys"],
  ["admin_keys_enabled", "Allow administrator accounts to create keys"],
];

function switchRow(id, label, checked) {
  const input = h("input", { class: "ao3-switch__input", id, type: "checkbox", attrs: { role: "switch" } });
  input.checked = Boolean(checked);
  const track = h("span", { class: "ao3-switch__track", attrs: { "aria-hidden": "true" } },
    h("span", { class: "ao3-switch__thumb" }),
  );
  return {
    input,
    row: h("label", { class: "ao3-switch", attrs: { for: id } },
      h("span", { class: "ao3-switch__text" }, h("span", { class: "ao3-switch__label", text: label })),
      h("span", { class: "ao3-switch__control" }, input, track),
    ),
  };
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 403) return "This account does not have administrator rights.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}

export async function renderAdminApi({ panel, ctx, addDisposer } = {}) {
  clear(panel);
  panel.append(h("p", { class: "muted", text: "Loading API policy…" }));
  let settings;
  let keys = [];
  try {
    const [settingsResult, keysResult] = await Promise.all([
      adminApi.getSettings({ signal: ctx.signal }),
      adminApi.listKeys({}, { signal: ctx.signal }),
    ]);
    settings = settingsResult;
    keys = Array.isArray(keysResult?.keys) ? keysResult.keys : [];
  } catch (error) {
    if (error?.name === "AbortError") return;
    clear(panel);
    panel.append(errorState({
      title: "Could not load API administration",
      text: errorText(error),
      onRetry: () => { void renderAdminApi({ panel, ctx, addDisposer }); },
    }));
    return;
  }
  clear(panel);

  let policy = settings?.policy ?? {};
  const stats = settings?.stats ?? {};

  const header = h("div", { class: "section__header" });
  header.append(
    h("h2", { class: "section__title", text: "API access" }),
    button("API reference", {
      variant: "tonal",
      icon: "book",
      onClick: () => ctx.navigate?.("/api"),
    }),
  );
  panel.append(header);

  const summary = h("div", { class: "cache-stats" });
  const statRows = [
    ["Total keys", stats.total ?? 0],
    ["Active", stats.active ?? 0],
    ["Revoked", stats.revoked ?? 0],
    ["Expired", stats.expired ?? 0],
    ["Accounts", stats.accounts ?? 0],
  ];
  for (const [label, value] of statRows) {
    summary.append(h("div", {}, h("dt", { text: label }), h("dd", { text: formatCount(value) })));
  }
  panel.append(summary);

  const policyCard = h("section", { class: "settings-card" });
  policyCard.append(
    h("h2", { class: "settings-card__title", text: "Instance policy" }),
    h("p", { class: "settings-card__subtitle", text: "Limits apply to existing keys immediately; creation switches gate new keys only." }),
  );
  const form = h("form", { class: "stack", attrs: { novalidate: "" } });
  const switchInputs = {};
  for (const [key, label] of SWITCH_FIELDS) {
    const row = switchRow(`admin-api-${key}`, label, policy[key]);
    switchInputs[key] = row.input;
    form.append(row.row);
  }
  const numberInputs = {};
  const numberGrid = h("div", { class: "grid-auto" });
  for (const [key, label, min, max] of NUMBER_FIELDS) {
    const input = h("input", {
      class: "text-field",
      id: `admin-api-${key}`,
      type: "number",
      value: String(policy[key] ?? 0),
      attrs: { min: String(min), max: String(max), step: "1" },
    });
    numberInputs[key] = input;
    numberGrid.append(h("div", { class: "field" },
      h("label", { class: "field__label", attrs: { for: `admin-api-${key}` }, text: label }),
      input,
    ));
  }
  form.append(numberGrid);
  const policyError = h("p", { class: "form-error", attrs: { role: "alert" } });
  policyError.hidden = true;
  const saveButton = button("Save policy", { variant: "filled", type: "submit" });
  form.append(policyError, h("div", { class: "page-actions" }, saveButton));
  const onSubmit = async (event) => {
    event.preventDefault();
    const patch = {};
    for (const [key] of SWITCH_FIELDS) patch[key] = Boolean(switchInputs[key].checked);
    for (const [key, label, min, max] of NUMBER_FIELDS) {
      const value = Number(numberInputs[key].value);
      if (!Number.isInteger(value) || value < min || value > max) {
        policyError.textContent = `${label} must be between ${min} and ${max}.`;
        policyError.hidden = false;
        return;
      }
      patch[key] = value;
    }
    policyError.hidden = true;
    saveButton.disabled = true;
    try {
      await adminApi.patchSettings(patch);
      ctx.shell.notify("API policy updated");
      await renderAdminApi({ panel, ctx, addDisposer });
    } catch (error) {
      policyError.textContent = errorText(error);
      policyError.hidden = false;
      saveButton.disabled = false;
    }
  };
  form.addEventListener("submit", onSubmit);
  // W1-W2: tab switches clear the panel; detach the listener so a stale
  // handler/closure never survives the rebuilt API tab.
  addDisposer?.(() => form.removeEventListener("submit", onSubmit));
  policyCard.append(form);
  panel.append(policyCard);

  const keysCard = h("section", { class: "settings-card" });
  keysCard.append(
    h("h2", { class: "settings-card__title", text: "All API keys" }),
    h("p", { class: "settings-card__subtitle", text: "Secrets and hashes are never exposed; revoking a key takes effect immediately." }),
  );
  if (keys.length === 0) {
    keysCard.append(h("p", { class: "muted", text: "No accounts have created API keys." }));
  } else {
    const wrap = h("div", { class: "table-wrap" });
    const table = h("table", { class: "data-table" });
    table.append(h("thead", {}, h("tr", {},
      ...["Account", "Key", "Scopes", "Status", "Created", "Last used", "Expires", "Actions"].map((label) =>
        h("th", { attrs: { scope: "col" }, text: label })),
    )));
    const tbody = h("tbody", {});
    for (const key of keys) {
      const accountCell = h("td", {},
        h("strong", { text: key.display_name || key.username }),
        h("br"),
        h("span", { class: "muted", text: `@${key.username} · ${key.role}` }),
      );
      const keyCell = h("td", {}, h("strong", { text: key.name }), h("br"), h("code", { class: "muted", text: key.prefix }));
      const scopesCell = h("td", {});
      for (const scope of key.scopes ?? []) scopesCell.append(badge(scope));
      const statusCell = h("td", {},
        key.revoked_at ? badge("Revoked") : (key.active ? badge("Active", "primary") : badge("Expired")),
      );
      const actionsCell = h("td", { class: "data-table__actions" });
      if (key.active) {
        actionsCell.append(button("Revoke", {
          variant: "text",
          onClick: async () => {
            try {
              await adminApi.revokeKey(key.id);
              ctx.shell.notify(`Key “${key.name}” revoked`);
              await renderAdminApi({ panel, ctx, addDisposer });
            } catch (error) {
              ctx.shell.reportError(error, "Could not revoke the key");
            }
          },
        }));
      }
      tbody.append(h("tr", {},
        accountCell,
        keyCell,
        scopesCell,
        statusCell,
        h("td", { text: formatTime(key.created_at) }),
        h("td", { text: key.last_used_at ? formatTime(key.last_used_at) : "Never" }),
        h("td", { text: key.expires_at ? formatTime(key.expires_at, { relative: false }) : "Never" }),
        actionsCell,
      ));
    }
    table.append(tbody);
    wrap.append(table);
    keysCard.append(wrap);
  }
  panel.append(keysCard);
  if (ctx.debug) ctx.debug.patch("admin", { tab: "api", keys: keys.length });
}
