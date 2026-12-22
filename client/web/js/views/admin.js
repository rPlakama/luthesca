/**
 * Luthesca — Admin console (T4.3 §B.1.5).
 *
 * Three tabs:
 *   1. Accounts      — create/disable accounts, reset passwords, grant libraries;
 *   2. Libraries     — roots, `[ Scan All | ▾ ]` split button, live SSE scan HUD;
 *   3. System        — RSS / SQLite pool / `-wal` / FsyncBatcher diagnostics and
 *                      a "Checkpoint (fsync) Now" action.
 *
 * RBAC is enforced server-side; the route guard only prevents accidental
 * navigation. Every mutation is followed by a refetch so the SSE-driven scan
 * HUD and the table never drift.
 *
 * No bundler, no framework, no inline handlers.
 */

import { admin, libraries as librariesApi } from "../api.js";
import { badge, button, clear, errorState, formatBytes, formatCount, formatDuration, formatTime, h, splitButtonMenu, svg } from "./ui.js";
import { renderAdminLibraries } from "./admin_libraries.js";
import { renderAdminExternal } from "./admin_external.js";
import { renderAdminApi } from "./admin_api.js";

const TABS = [
  { id: "accounts", label: "Accounts", icon: "account" },
  { id: "libraries", label: "Libraries & Scanner", icon: "library" },
  { id: "api", label: "API", icon: "key" },
  { id: "system", label: "System & Batch Queue", icon: "database" },
];

const EXTERNAL_SECTIONS = [
  { id: "translations", label: "Translations", icon: "translate" },
  { id: "ao3", label: "AO3", icon: "archive" },
  { id: "flaresolverr", label: "FlareSolverr", icon: "refresh" },
  { id: "metadata", label: "Metadata", icon: "search" },
  { id: "metadata_review", label: "Metadata review", icon: "check" },
];

export async function renderAdmin(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  headerText.append(
    h("h1", { class: "page-title", text: "Admin console" }),
    h("p", { class: "page-subtitle", text: "Accounts, libraries, scanning and durability diagnostics." }),
  );
  header.append(headerText);
  page.append(header);

  // ARIA tabs pattern (U4-09): one tab in the tab sequence (roving tabindex),
  // aria-selected instead of aria-pressed, Arrow/Home/End navigation and
  // aria-labelledby-linked panels.
  const tabs = h("div", { class: "admin-tabs chip-set", attrs: { role: "tablist", "aria-label": "Admin sections" } });
  const panels = h("div", { class: "admin-panel-host" });
  const panelById = new Map();
  for (const tab of TABS) {
    const selected = tab.id === "accounts";
    const tabButton = h("button", {
      class: "filter-chip admin-tab",
      type: "button",
      attrs: {
        "data-admin-tab": tab.id,
        id: `admin-tab-${tab.id}`,
        role: "tab",
        "aria-selected": selected ? "true" : "false",
        "aria-controls": `admin-panel-${tab.id}`,
        tabindex: selected ? "0" : "-1",
      },
    });
    tabButton.append(svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: tab.label }));
    tabs.append(tabButton);
    const panel = h("section", {
      class: "admin-panel",
      id: `admin-panel-${tab.id}`,
      attrs: { role: "tabpanel", "aria-labelledby": `admin-tab-${tab.id}`, tabindex: "0" },
    });
    panel.hidden = !selected;
    panelById.set(tab.id, panel);
    panels.append(panel);
  }
  page.append(tabs, panels);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Admin console");

  const state = { tab: "accounts", externalSection: "translations", scanUnsubscribe: null, diagnosticsTimer: 0 };

  // External split-button tab: main click opens Translations by default;
  // dropdown switches between Translations, AO3, FlareSolverr, Metadata, and Metadata review.
  const externalPanel = h("section", {
    class: "admin-panel",
    id: "admin-panel-external",
    attrs: { role: "tabpanel", "aria-labelledby": "admin-tab-external", tabindex: "0" },
  });
  externalPanel.hidden = true;
  panelById.set("external", externalPanel);
  panels.append(externalPanel);

  let externalSplit = null;
  const selectExternal = (sectionId, { focus = false } = {}) => {
    state.externalSection = EXTERNAL_SECTIONS.some((s) => s.id === sectionId) ? sectionId : "translations";
    return selectTab("external", { focus });
  };
  externalSplit = splitButtonMenu({
    id: "admin-external-menu",
    variant: "outlined",
    size: "s",
    className: "admin-tab-split",
    groupLabel: "External sections",
    triggerLabel: "Choose external section",
    mainLabel: "External",
    mainIcon: "archive",
    onMainClick: () => selectExternal("translations"),
    items: EXTERNAL_SECTIONS.map((sec) => ({
      value: sec.id,
      label: sec.label,
      icon: sec.icon,
      active: sec.id === state.externalSection,
      onSelect: () => selectExternal(sec.id),
    })),
  });
  externalSplit.mainBtn.id = "admin-tab-external";
  externalSplit.mainBtn.dataset.adminTab = "external";
  externalSplit.mainBtn.setAttribute("role", "tab");
  externalSplit.mainBtn.setAttribute("aria-selected", "false");
  externalSplit.mainBtn.setAttribute("aria-controls", "admin-panel-external");
  externalSplit.mainBtn.tabIndex = -1;
  tabs.append(externalSplit.owner);
  const disposers = [];
  let tabDisposers = [];
  const addDisposer = (fn) => { if (typeof fn === "function") disposers.push(fn); };
  const addTabDisposer = (fn) => { if (typeof fn === "function") tabDisposers.push(fn); };
  const clearTabDisposers = () => {
    for (const dispose of tabDisposers.splice(0)) {
      try { dispose(); } catch { /* keep disposing */ }
    }
  };

  function tabButtons() {
    return [...tabs.querySelectorAll("[data-admin-tab]")];
  }

  async function selectTab(id, { focus = false } = {}) {
    if (!panelById.has(id)) return;
    clearTabDisposers();
    state.tab = id;
    for (const [panelId, panel] of panelById) panel.hidden = panelId !== id;
    for (const tabButton of tabButtons()) {
      const selected = tabButton.dataset.adminTab === id;
      tabButton.setAttribute("aria-selected", String(selected));
      tabButton.tabIndex = selected ? 0 : -1;
      if (selected && focus) tabButton.focus();
    }
    if (externalSplit) {
      const extActive = id === "external";
      externalSplit.split.classList.toggle("is-selected", extActive);
      const sec = EXTERNAL_SECTIONS.find((s) => s.id === state.externalSection);
      const labelEl = externalSplit.mainBtn.querySelector(".split-button__label");
      if (labelEl) labelEl.textContent = extActive && sec ? `External: ${sec.label}` : "External";
      for (const item of externalSplit.menu.querySelectorAll(".menu-item")) {
        item.classList.toggle("is-active", item.dataset.value === state.externalSection);
      }
    }
    if (id === "accounts") loadAccounts(panelById.get("accounts"));
    else if (id === "libraries") {
      await renderAdminLibraries({ panel: panelById.get("libraries"), ctx, addDisposer: addTabDisposer });
    } else if (id === "api") {
      await renderAdminApi({ panel: panelById.get("api"), ctx, addDisposer: addTabDisposer });
    } else if (id === "external") {
      await renderAdminExternal({
        panel: panelById.get("external"),
        section: state.externalSection,
        ctx,
        addDisposer: addTabDisposer,
      });
    } else loadSystem(panelById.get("system"));
  }

  const onTabsClick = (event) => {
    const tabButton = event.target instanceof Element ? event.target.closest("[data-admin-tab]") : null;
    if (!tabButton || !tabs.contains(tabButton)) return;
    if (tabButton.dataset.adminTab === "external") return;
    selectTab(tabButton.dataset.adminTab);
  };

  const onTabsKeyDown = (event) => {
    const current = event.target instanceof Element ? event.target.closest("[data-admin-tab]") : null;
    if (!current || !tabs.contains(current)) return;
    const buttons = tabButtons();
    const index = buttons.indexOf(current);
    if (index < 0) return;
    let next = null;
    switch (event.key) {
      case "ArrowRight":
      case "ArrowDown":
        next = buttons[(index + 1) % buttons.length];
        break;
      case "ArrowLeft":
      case "ArrowUp":
        next = buttons[(index - 1 + buttons.length) % buttons.length];
        break;
      case "Home":
        next = buttons[0];
        break;
      case "End":
        next = buttons[buttons.length - 1];
        break;
      default:
        return;
    }
    event.preventDefault();
    selectTab(next.dataset.adminTab, { focus: true });
  };

  tabs.addEventListener("click", onTabsClick);
  tabs.addEventListener("keydown", onTabsKeyDown);
  addDisposer(() => tabs.removeEventListener("click", onTabsClick));
  addDisposer(() => tabs.removeEventListener("keydown", onTabsKeyDown));

  /* --------------------------------------------------------------------- */
  /* Accounts                                                              */
  /* --------------------------------------------------------------------- */
  async function loadAccounts(panel) {
    clear(panel);
    panel.append(h("p", { class: "muted", text: "Loading accounts…" }));
    try {
      const [accounts, librariesResult] = await Promise.all([
        admin.accounts({ signal: ctx.signal }),
        admin.libraries.list({ signal: ctx.signal }).catch(() => librariesApi.list({ signal: ctx.signal }).catch(() => [])),
      ]);
      const libraries = Array.isArray(librariesResult) ? librariesResult : librariesResult?.libraries ?? [];
      clear(panel);
      const headerRow = h("div", { class: "page-actions" });
      headerRow.append(
        button("Create account", {
          variant: "filled",
          icon: "plus",
          onClick: () => openCreateAccountDialog(accounts, libraries),
        }),
      );
      panel.append(h("div", { class: "section__header" }, h("h2", { class: "section__title", text: "Accounts" }), headerRow));
      const wrap = h("div", { class: "table-wrap" });
      const table = h("table", { class: "data-table" });
      const thead = h("thead", {});
      const headRow = h("tr", {});
      for (const label of ["Account", "Role", "Status", "Libraries", "Actions"]) {
        headRow.append(h("th", { attrs: { scope: "col" }, text: label }));
      }
      thead.append(headRow);
      const tbody = h("tbody", {});
      for (const account of accounts) {
        const normalized = normalizeAdminAccount(account);
        const row = h("tr", {});
        const nameCell = h("td", {});
        nameCell.append(
          h("strong", { text: normalized.displayName || normalized.username }),
          h("br"),
          h("span", { class: "muted", text: `@${normalized.username}` }),
        );
        const roleCell = h("td", {}, badge(normalized.role === "admin" ? "Admin" : "Reader", normalized.role === "admin" ? "primary" : ""));
        const statusCell = h("td", {}, badge(normalized.active ? "Active" : "Disabled"));
        const librariesCell = h("td", {});
        const grants = normalized.libraryIds;
        librariesCell.textContent = grants.length === 0
          ? (normalized.role === "admin" ? "All (admin)" : "—")
          : grants.map((id) => libraries.find((library) => library.id === id)?.name ?? id).join(", ");
        const actionsCell = h("td", { class: "data-table__actions" });
        actionsCell.append(
          smallButton(normalized.active ? "Disable" : "Enable", async () => {
            await mutate("Account updated", () => admin.patchAccount(normalized.id, { is_active: !normalized.active }));
          }),
          smallButton("Reset password", () => openResetPasswordDialog(normalized)),
          smallButton("Libraries", () => openGrantsDialog(normalized, libraries)),
        );
        row.append(nameCell, roleCell, statusCell, librariesCell, actionsCell);
        tbody.append(row);
      }
      table.append(thead, tbody);
      wrap.append(table);
      panel.append(wrap);
      if (ctx.debug) ctx.debug.patch("admin", { tab: "accounts", accounts: accounts.length, libraries: libraries.length });
    } catch (error) {
      clear(panel);
      panel.append(errorState({
        title: "Could not load accounts",
        text: errorText(error),
        onRetry: () => loadAccounts(panel),
      }));
    }

    async function mutate(message, action) {
      try {
        await action();
        ctx.shell.notify(message);
        await loadAccounts(panel);
      } catch (error) {
        ctx.shell.reportError(error, "Could not update the account");
      }
    }

    function openResetPasswordDialog(account) {
      const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "reset-password-title" } });
      const passwordInput = h("input", {
        class: "text-field", id: "reset-password", type: "password", autocomplete: "new-password",
        attrs: { minlength: "10", placeholder: "New password (min 10 characters)" },
      });
      const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
      dialog.append(
        h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "reset-password-title", text: `Reset password — @${account.username}` })),
        h("div", { class: "dialog__body stack" },
          h("label", { class: "field__label", attrs: { for: "reset-password" }, text: "New password" }),
          passwordInput,
          errorBox,
        ),
        h("div", { class: "dialog__actions" },
          h("button", { class: "button button--text", type: "button", text: "Cancel", on: { click: () => dialog.close() } }),
          h("button", {
            class: "button button--filled", type: "button", text: "Reset password",
            on: { click: async () => {
              const password = String(passwordInput.value ?? "");
              if (password.length < 10) {
                errorBox.textContent = "Password must be at least 10 characters.";
                errorBox.hidden = false;
                return;
              }
              try {
                await admin.patchAccount(account.id, { password });
                dialog.close();
                ctx.shell.notify(`Password reset for @${account.username}`);
              } catch (error) {
                errorBox.textContent = errorText(error);
                errorBox.hidden = false;
              }
            } },
          }),
        ),
      );
      document.body.append(dialog);
      dialog.addEventListener("close", () => dialog.remove(), { once: true });
      dialog.showModal();
      passwordInput.focus();
    }

    function openGrantsDialog(account, libraries) {
      const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "grants-title" } });
      const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
      const body = h("div", { class: "dialog__body stack" });
      const inputs = [];
      if (libraries.length === 0) body.append(h("p", { class: "muted", text: "No library roots are configured yet." }));
      for (const library of libraries) {
        const checked = account.libraryIds.includes(library.id);
        const label = h("label", { class: "checkbox-field" });
        const checkbox = h("input", { type: "checkbox", value: library.id, checked: checked ? "" : null });
        if (checked) checkbox.checked = true;
        inputs.push(checkbox);
        label.append(checkbox, h("span", { text: `${library.name} · ${library.mediaType || "library"}` }));
        body.append(label);
      }
      body.append(errorBox);
      dialog.append(
        h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "grants-title", text: `Library access — @${account.username}` })),
        body,
        h("div", { class: "dialog__actions" },
          h("button", { class: "button button--text", type: "button", text: "Cancel", on: { click: () => dialog.close() } }),
          h("button", {
            class: "button button--filled", type: "button", text: "Save access",
            on: { click: async () => {
              const libraries = inputs
                .filter((input) => input.checked)
                .map((input) => ({ library_id: input.value, can_read: true }));
              try {
                await admin.patchAccount(account.id, { libraries });
                dialog.close();
                ctx.shell.notify("Library access updated");
                await loadAccounts(panel);
              } catch (error) {
                errorBox.textContent = errorText(error);
                errorBox.hidden = false;
              }
            } },
          }),
        ),
      );
      document.body.append(dialog);
      dialog.addEventListener("close", () => dialog.remove(), { once: true });
      dialog.showModal();
    }

    function openCreateAccountDialog(existing, libraries) {
      const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "create-account-title" } });
      const username = h("input", { class: "text-field", id: "create-username", autocomplete: "off", attrs: { placeholder: "username" } });
      const display = h("input", { class: "text-field", id: "create-display", autocomplete: "off", attrs: { placeholder: "Display name" } });
      const password = h("input", { class: "text-field", id: "create-password", type: "password", autocomplete: "new-password", attrs: { minlength: "10", placeholder: "Password (min 10 characters)" } });
      const role = h("select", { class: "select-field", id: "create-role" },
        h("option", { value: "user", text: "Reader" }),
        h("option", { value: "admin", text: "Administrator" }),
      );
      const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
      const body = h("div", { class: "dialog__body stack" });
      for (const [labelText, input] of [["Username", username], ["Display name", display], ["Password", password], ["Role", role]]) {
        body.append(h("label", { class: "field__label", attrs: { for: input.id }, text: labelText }), input);
      }
      body.append(errorBox);
      dialog.append(
        h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "create-account-title", text: "Create account" })),
        body,
        h("div", { class: "dialog__actions" },
          h("button", { class: "button button--text", type: "button", text: "Cancel", on: { click: () => dialog.close() } }),
          h("button", {
            class: "button button--filled", type: "button", text: "Create account",
            on: { click: async () => {
              const payload = {
                username: String(username.value ?? "").trim(),
                display_name: String(display.value ?? "").trim() || String(username.value ?? "").trim(),
                password: String(password.value ?? ""),
                role: role.value,
              };
              if (!/^[a-zA-Z0-9._-]{3,64}$/.test(payload.username)) {
                errorBox.textContent = "Username must be 3–64 letters, digits, dot, dash or underscore.";
                errorBox.hidden = false;
                return;
              }
              if (payload.password.length < 10) {
                errorBox.textContent = "Password must be at least 10 characters.";
                errorBox.hidden = false;
                return;
              }
              try {
                await admin.createAccount(payload);
                dialog.close();
                ctx.shell.notify(`Account @${payload.username} created`);
                await loadAccounts(panel);
              } catch (error) {
                errorBox.textContent = errorText(error);
                errorBox.hidden = false;
              }
            } },
          }),
        ),
      );
      document.body.append(dialog);
      dialog.addEventListener("close", () => dialog.remove(), { once: true });
      dialog.showModal();
      username.focus();
    }
  }

  /* --------------------------------------------------------------------- */
  /* System & batch queue                                                  */
  /* --------------------------------------------------------------------- */
  async function loadSystem(panel) {
    clear(panel);
    const card = h("section", { class: "settings-card", attrs: { "aria-label": "Durability diagnostics" } });
    card.append(
      h("h2", { class: "settings-card__title", text: "Durability & batch queue" }),
      h("p", { class: "settings-card__subtitle", text: "Live RSS, SQLite pools, WAL size and FsyncBatcher state." }),
    );
    const grid = h("dl", { class: "stat-grid" });
    const refreshButton = button("Refresh", { variant: "text", icon: "refresh", onClick: () => refresh() });
    // W1-W2: keep the leading SVG icon mounted while the label flips to
    // "Checkpointing…" — setting `textContent` on the button itself would
    // delete the icon and never restore it.
    const flushLabel = h("span", { class: "button__label", text: "Checkpoint (fsync) Now" });
    const flushButton = button("", { variant: "filled", icon: "database", onClick: () => flush() });
    flushButton.append(flushLabel);
    const actions = h("div", { class: "page-actions" }, refreshButton, flushButton);
    card.append(grid, actions);
    panel.append(card);

    async function refresh() {
      try {
        const data = await admin.diagnostics({ signal: ctx.signal });
        const stats = normalizeDiagnostics(data);
        clear(grid);
        for (const [label, value] of stats) {
          const stat = h("div", { class: "stat-card" });
          stat.append(h("dt", { text: label }), h("dd", { text: value }));
          grid.append(stat);
        }
        if (ctx.debug) ctx.debug.patch("admin", { tab: "system", diagnostics: data });
      } catch (error) {
        clear(grid);
        grid.append(h("p", { class: "form-error", attrs: { role: "alert" }, text: errorText(error) }));
      }
    }

    async function flush() {
      flushButton.disabled = true;
      flushLabel.textContent = "Checkpointing…";
      try {
        await admin.flush();
        ctx.shell.notify("WAL checkpoint (fsync) completed");
        await refresh();
        if (ctx.debug) ctx.debug.patch("admin", { lastFlush: Date.now() });
      } catch (error) {
        ctx.shell.reportError(error, "Could not flush the write batch");
      } finally {
        flushButton.disabled = false;
        flushLabel.textContent = "Checkpoint (fsync) Now";
      }
    }

    await refresh();
    clearInterval(state.diagnosticsTimer);
    state.diagnosticsTimer = 0;
    state.diagnosticsTimer = setInterval(() => {
      if (state.tab === "system" && panel.isConnected) refresh();
    }, 3000);
    // W1-W2: the polling timer belongs to the System tab (cleared on every
    // tab switch and on unmount) rather than the whole view's disposers.
    addTabDisposer(() => {
      clearInterval(state.diagnosticsTimer);
      state.diagnosticsTimer = 0;
    });
  }

  /**
   * Maps `GET /api/v1/admin/diagnostics` (DiagnosticsResponse: version,
   * uptime_secs, write_epoch, rss_kib, sse_subscribers, databases{library,
   * media}, fsync, scan, formats) into display rows. Older/flatter shapes are
   * still accepted so the view survives API drift.
   */
  function normalizeDiagnostics(raw) {
    if (!raw || typeof raw !== "object") return [["Diagnostics", "Unavailable"]];
    const source = raw.diagnostics && typeof raw.diagnostics === "object" ? raw.diagnostics : raw;
    const rows = [];
    const push = (label, value) => {
      if (value === undefined || value === null || value === "") return;
      rows.push([label, typeof value === "number" && value > 1024 ? value.toLocaleString() : String(value)]);
    };
    const databases = source.databases ?? source.pool ?? source.pools ?? source.sqlite ?? {};
    const libraryDb = databases.library ?? {};
    const mediaDb = databases.media ?? {};
    const fsync = source.fsync ?? source.fsync_batch ?? source.fsync_batcher ?? {};
    const walBytes = Number(libraryDb.wal_bytes ?? 0) + Number(mediaDb.wal_bytes ?? 0);
    push("Resident set (RSS)", source.rss_kib !== undefined ? formatBytes(Number(source.rss_kib) * 1024) : source.rss);
    push("WAL size", source.wal_bytes !== undefined ? formatBytes(source.wal_bytes) : (walBytes > 0 ? formatBytes(walBytes) : undefined));
    push("Library WAL", libraryDb.wal_bytes !== undefined ? formatBytes(libraryDb.wal_bytes) : undefined);
    push("Media WAL", mediaDb.wal_bytes !== undefined ? formatBytes(mediaDb.wal_bytes) : source.media_wal_bytes !== undefined ? formatBytes(source.media_wal_bytes) : undefined);
    push("Last checkpoint", formatTime(source.last_checkpoint_at ?? source.last_checkpoint ?? fsync.last_checkpoint_unix_ms));
    push("Write epoch", source.write_epoch ?? fsync.write_epoch);
    push("Library pool", libraryDb.pool_size !== undefined ? `${libraryDb.pool_size} (${libraryDb.pool_idle ?? 0} idle)` : undefined);
    push("Media pool", mediaDb.pool_size !== undefined ? `${mediaDb.pool_size} (${mediaDb.pool_idle ?? 0} idle)` : undefined);
    push("SSE subscribers", source.sse_subscribers);
    push("Uptime", source.uptime_secs !== undefined ? formatDuration(Number(source.uptime_secs) * 1000) : undefined);
    push("Version", source.version);
    // The server's ScanSnapshot is `{running, scan_id, library_id, started_at,
    // last:{…}}`; keep tolerating the older flattened fixture fields too.
    const scanSnapshot = source.scan && typeof source.scan === "object" ? source.scan : null;
    if (scanSnapshot && typeof scanSnapshot.running === "boolean") {
      push("Scan state", scanSnapshot.running ? "running" : "idle");
      if (scanSnapshot.running) {
        push("Scan library", scanSnapshot.library_id ?? "all libraries");
        push("Scan started", formatTime(scanSnapshot.started_at));
      }
      const last = scanSnapshot.last;
      if (last && typeof last === "object") {
        push("Last scan", `${formatCount(last.discovered)} discovered · ${formatCount(last.updated)} updated · ${formatCount(last.errors)} errors`);
        push("Last scan finished", formatTime(last.finished_at));
        push("Last scan duration", formatDuration(last.duration_ms));
      }
    } else {
      push("Scan state", scanSnapshot?.state ?? source.scan_state);
      push("Works indexed", source.works ?? source.work_count ?? scanSnapshot?.works);
      push("Thumbnails cached", source.thumbnails ?? source.thumbnail_count ?? scanSnapshot?.thumbnails);
    }
    push("Formats", Array.isArray(source.formats) ? source.formats.join(", ") : undefined);
    if (rows.length === 0) {
      for (const [key, value] of Object.entries(source)) {
        if (value !== null && typeof value !== "object") push(key, value);
      }
    }
    return rows;
  }

  if (ctx.debug) ctx.debug.patch("admin", { tab: "accounts" });
  await loadAccounts(panelById.get("accounts"));

  return () => {
    clearInterval(state.diagnosticsTimer);
    clearTabDisposers();
    for (const dispose of disposers.splice(0)) {
      try { dispose(); } catch { /* keep disposing */ }
    }
  };
}

/* ------------------------------------------------------------------------- */
/* Helpers                                                                   */
/* ------------------------------------------------------------------------- */
function normalizeAdminAccount(raw) {
  const libraryIds = raw.library_ids
    ?? raw.libraries
      ?.filter?.((library) => typeof library === "string" || library?.can_read !== false)
      ?.map?.((library) => (typeof library === "string" ? library : library.id ?? library.library_id))
    ?? (raw.account_library_access ?? [])
      .filter((grant) => grant?.can_read !== false)
      .map((grant) => grant.library_id ?? grant.libraryId);
  return {
    id: String(raw.id ?? raw.account_id ?? ""),
    username: String(raw.username ?? ""),
    displayName: String(raw.display_name ?? raw.displayName ?? raw.username ?? ""),
    role: String(raw.role ?? "user"),
    active: raw.is_active === undefined ? raw.active !== false : Boolean(raw.is_active),
    libraryIds: Array.isArray(libraryIds) ? libraryIds.filter(Boolean).map(String) : [],
  };
}

function smallButton(label, onClick) {
  return h("button", {
    class: "button button--text",
    type: "button",
    text: label,
    on: { click: onClick },
  });
}

function iconSvg(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "split-button__chevron");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your session expired — sign in again.";
  if (error.status === 403) return "This account does not have administrator rights.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}
