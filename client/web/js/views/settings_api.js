/**
 * Luthesca — Settings → API access card.
 *
 * Lets the signed-in account create, inspect, rotate and revoke personal API
 * keys. The plaintext token is shown exactly once in a modal dialog; later
 * listings expose only the public `ltc_<prefix>` identifier.
 */

import { apiKeys } from "../api_keys.js";
import { badge, button, clear, formatTime, h } from "./ui.js";

const EXPIRY_OPTIONS = [
  ["", "Account policy default"],
  ["30", "30 days"],
  ["90", "90 days"],
  ["180", "180 days"],
  ["365", "1 year"],
  ["0", "Never expires"],
];

const DEFAULT_SCOPES = ["catalog:read", "media:read", "progress:read", "progress:write"];

export function createApiAccessCard(ctx) {
  const element = h("section", { class: "settings-card" });
  element.append(
    h("div", { class: "section__header" },
      h("div", {},
        h("h2", { class: "settings-card__title", text: "API access" }),
        h("p", {
          class: "settings-card__subtitle",
          text: "Personal Bearer tokens for third-party clients. Keys inherit this account's current role and library access.",
        }),
      ),
      button("API reference", {
        variant: "tonal",
        icon: "book",
        onClick: () => ctx.navigate?.("/api"),
      }),
    ),
  );
  const body = h("div", { class: "stack" });
  element.append(body);
  const status = h("p", { class: "field__hint", text: "Loading API keys…" });
  const content = h("div", { class: "stack" });
  body.append(status, content);

  const isAdmin = ctx.account?.role === "admin";
  let scopes = [];
  let canCreate = false;
  let policy = null;

  async function load() {
    status.hidden = false;
    status.textContent = "Loading API keys…";
    try {
      const data = await apiKeys.list({ signal: ctx.signal });
      canCreate = Boolean(data?.can_create);
      policy = data?.policy ?? null;
      scopes = Array.isArray(data?.scopes) ? data.scopes : [];
      renderKeyList(Array.isArray(data?.keys) ? data.keys : []);
      renderCreateForm();
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(content);
      status.textContent = `Could not load API keys: ${error?.message ?? error}`;
      status.setAttribute("role", "alert");
    }
  }

  function renderKeyList(keys) {
    clear(content);
    status.hidden = false;
    const policyText = policy
      ? `${policy.max_requests_per_minute} requests/min · up to ${policy.max_keys_per_account} active keys per account · default expiry ${policy.default_expiry_days === 0 ? "never" : `${policy.default_expiry_days} days`}`
      : "";
    status.textContent = canCreate
      ? `API keys are enabled. ${policyText}`
      : `Key creation is currently disabled by administrator policy. ${policyText}`;

    if (keys.length === 0) {
      content.append(h("p", { class: "muted", text: "No API keys yet." }));
    } else {
      const wrap = h("div", { class: "table-wrap" });
      const table = h("table", { class: "data-table" });
      table.append(h("thead", {}, h("tr", {},
        ...["Key", "Scopes", "Created", "Last used", "Expires", "Actions"].map((label) =>
          h("th", { attrs: { scope: "col" }, text: label })),
      )));
      const tbody = h("tbody", {});
      for (const key of keys) {
        const nameCell = h("td", {});
        nameCell.append(
          h("strong", { text: key.name || "Unnamed key" }),
          h("br"),
          h("code", { class: "muted", text: key.prefix }),
        );
        const scopesCell = h("td", {});
        for (const scope of key.scopes ?? []) {
          scopesCell.append(badge(scope));
        }
        const statusBadge = key.revoked_at
          ? badge("Revoked")
          : (key.active ? badge("Active", "primary") : badge("Expired"));
        const expiresCell = h("td", {},
          key.expires_at ? formatTime(key.expires_at, { relative: false }) : "Never");
        const actionsCell = h("td", { class: "data-table__actions" });
        if (key.active) {
          actionsCell.append(
            button("Rotate", { variant: "text", onClick: () => rotateKey(key) }),
            button("Revoke", { variant: "text", onClick: () => revokeKey(key) }),
          );
        } else {
          actionsCell.append(statusBadge);
        }
        tbody.append(h("tr", {},
          nameCell,
          scopesCell,
          h("td", { text: formatTime(key.created_at) }),
          h("td", { text: key.last_used_at ? formatTime(key.last_used_at) : "Never" }),
          expiresCell,
          actionsCell,
        ));
      }
      table.append(tbody);
      wrap.append(table);
      content.append(wrap);
    }
  }

  function renderCreateForm() {
    if (!canCreate) return;
    const form = h("form", { class: "stack", attrs: { novalidate: "" } });
    const nameInput = h("input", {
      class: "text-field",
      id: "api-key-name",
      type: "text",
      attrs: { maxlength: "80", placeholder: "e.g. Kobo sync", autocomplete: "off" },
    });
    const expirySelect = h("select", { class: "select-field", id: "api-key-expiry" });
    for (const [value, label] of EXPIRY_OPTIONS) {
      expirySelect.append(h("option", { value, text: label }));
    }
    const fields = h("div", { class: "grid-auto" },
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "api-key-name" }, text: "Key name" }),
        nameInput,
      ),
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "api-key-expiry" }, text: "Expiry" }),
        expirySelect,
      ),
    );

    const availableScopes = scopes.filter((scope) => isAdmin || !scope.admin_only);
    const scopeGrid = h("div", { class: "grid-auto", attrs: { role: "group", "aria-label": "Key scopes" } });
    const checkboxByScope = new Map();
    for (const scope of availableScopes) {
      const checkbox = h("input", {
        type: "checkbox",
        id: `api-scope-${scope.id}`,
        value: scope.id,
      });
      checkbox.checked = DEFAULT_SCOPES.includes(scope.id);
      checkboxByScope.set(scope.id, checkbox);
      // Valid label structure (W2-X2): one real `<label class="field__label">`
      // owns the checkbox; the hint sits next to it in a `div.field` instead of
      // nesting label-ish elements inside an outer `<label for=…>`.
      scopeGrid.append(h("div", { class: "field" },
        h("label", {
          class: "field__label",
          attrs: { for: `api-scope-${scope.id}`, title: scope.description },
        },
          checkbox,
          ` ${scope.label}`,
        ),
        h("span", { class: "field__hint", text: `${scope.id} — ${scope.description}` }),
      ));
    }

    const errorText = h("p", { class: "form-error", attrs: { role: "alert" } });
    errorText.hidden = true;
    const createButton = button("Create key", { variant: "filled", icon: "plus", type: "submit" });
    form.append(
      fields,
      h("div", { class: "field" },
        h("span", { class: "field__label", text: "Scopes" }),
        scopeGrid,
      ),
      errorText,
      h("div", { class: "page-actions" }, createButton),
    );
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      const name = nameInput.value.trim();
      const selected = [...checkboxByScope.entries()].filter(([, box]) => box.checked).map(([id]) => id);
      if (!name) {
        errorText.textContent = "Enter a name for this key.";
        errorText.hidden = false;
        return;
      }
      if (selected.length === 0) {
        errorText.textContent = "Select at least one scope.";
        errorText.hidden = false;
        return;
      }
      errorText.hidden = true;
      createButton.disabled = true;
      try {
        const payload = { name, scopes: selected };
        const days = expirySelect.value === "" ? null : Number(expirySelect.value);
        if (days !== null) payload.expires_in_days = days;
        const result = await apiKeys.create(payload);
        nameInput.value = "";
        ctx.shell.notify(`API key “${name}” created`);
        await load();
        showTokenDialog(result?.token, "Copy this token now");
      } catch (error) {
        errorText.textContent = error?.message || "Could not create the API key.";
        errorText.hidden = false;
      } finally {
        createButton.disabled = false;
      }
    });
    content.append(form);
  }

  async function revokeKey(key) {
    try {
      await apiKeys.revoke(key.id);
      ctx.shell.notify(`API key “${key.name}” revoked`);
      await load();
    } catch (error) {
      ctx.shell.reportError(error, "Could not revoke the API key");
    }
  }

  async function rotateKey(key) {
    try {
      const result = await apiKeys.rotate(key.id);
      ctx.shell.notify(`API key “${key.name}” rotated`);
      await load();
      showTokenDialog(result?.token, "Old token revoked");
    } catch (error) {
      ctx.shell.reportError(error, "Could not rotate the API key");
    }
  }

  function showTokenDialog(token, title) {
    if (!token) return;
    const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "api-token-title" } });
    const tokenField = h("input", {
      class: "text-field",
      type: "text",
      value: token,
      attrs: { readonly: true, "aria-label": "API key token" },
    });
    const copyButton = button("Copy token", {
      variant: "filled",
      icon: "copy",
      onClick: async () => {
        try {
          await navigator.clipboard.writeText(token);
          copyButton.textContent = "Copied";
        } catch {
          tokenField.select();
        }
      },
    });
    dialog.append(
      h("div", { class: "dialog__header" },
        h("h2", { class: "dialog__heading", id: "api-token-title", text: title }),
      ),
      h("div", { class: "dialog__body stack" },
        h("p", {
          class: "field__hint",
          text: "This is the only time the full key is shown. Store it somewhere safe; only a hash remains on the server.",
        }),
        tokenField,
      ),
      h("div", { class: "dialog__actions" },
        button("Done", { variant: "text", onClick: () => dialog.close() }),
        copyButton,
      ),
    );
    document.body.append(dialog);
    dialog.addEventListener("close", () => dialog.remove(), { once: true });
    dialog.showModal();
    tokenField.focus();
    tokenField.select();
  }

  void load();
  return element;
}
