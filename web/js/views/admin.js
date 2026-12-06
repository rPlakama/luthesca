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
import { initMenus, initSplitButtons } from "../components.js";
import {
  badge,
  button,
  clear,
  emptyState,
  errorState,
  formatBytes,
  formatCount,
  formatDuration,
  formatTime,
  h,
  progressLinear,
  svg,
  updateWavy,
  wavyProgress,
} from "./ui.js";

const TABS = [
  { id: "accounts", label: "Accounts", icon: "account" },
  { id: "libraries", label: "Libraries & Scanner", icon: "library" },
  { id: "system", label: "System & Batch Queue", icon: "database" },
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

  const state = { tab: "accounts", scanUnsubscribe: null, diagnosticsTimer: 0 };
  const disposers = [];
  const addDisposer = (fn) => { if (typeof fn === "function") disposers.push(fn); };

  function tabButtons() {
    return [...tabs.querySelectorAll("[data-admin-tab]")];
  }

  function selectTab(id, { focus = false } = {}) {
    if (!panelById.has(id)) return;
    state.tab = id;
    for (const [panelId, panel] of panelById) panel.hidden = panelId !== id;
    for (const tabButton of tabButtons()) {
      const selected = tabButton.dataset.adminTab === id;
      tabButton.setAttribute("aria-selected", String(selected));
      tabButton.tabIndex = selected ? 0 : -1;
      if (selected && focus) tabButton.focus();
    }
    if (id === "accounts") loadAccounts(panelById.get("accounts"));
    else if (id === "libraries") loadLibraries(panelById.get("libraries"));
    else loadSystem(panelById.get("system"));
  }

  const onTabsClick = (event) => {
    const tabButton = event.target instanceof Element ? event.target.closest("[data-admin-tab]") : null;
    if (!tabButton || !tabs.contains(tabButton)) return;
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
      const [accounts, libraries] = await Promise.all([
        admin.accounts({ signal: ctx.signal }),
        librariesApi.list({ signal: ctx.signal }).catch(() => []),
      ]);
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
      dialog.append(errorBox);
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
  /* Libraries & scanner                                                   */
  /* --------------------------------------------------------------------- */
  async function loadLibraries(panel) {
    clear(panel);
    panel.append(h("p", { class: "muted", text: "Loading libraries…" }));
    try {
      const libraryList = await librariesApi.list({ signal: ctx.signal });
      clear(panel);
      const cards = h("div", { class: "settings-grid" });

      // Live scan card with SSE-driven wavy progress.
      const scanCard = h("section", { class: "admin-scan", attrs: { "aria-label": "Library scan status" } });
      const scanHeader = h("div", { class: "section__header" });
      scanHeader.append(h("h2", { class: "section__title", text: "Scanner" }));
      const scanProgressElement = wavyProgress(0, "Library scan progress");
      const scanLabel = h("p", { class: "muted", text: "Idle — no scan running." });
      const stats = h("dl", { class: "admin-scan__stats" });
      const statNodes = {};
      for (const [key, label] of [["discovered", "Discovered"], ["updated", "Updated"], ["thumbnails", "Thumbnails"], ["errors", "Errors"], ["elapsed", "Elapsed"]]) {
        const stat = h("div", { class: "admin-scan__stat" });
        const dt = h("dt", { text: label });
        const dd = h("dd", { text: "—" });
        statNodes[key] = dd;
        stat.append(dt, dd);
        stats.append(stat);
      }
      const scanActions = h("div", { class: "page-actions" });
      const split = h("div", { class: "split-button split-button--outlined", attrs: { "data-size": "m", role: "group", "aria-label": "Scan actions" } });
      const scanMain = h("button", { class: "split-button__main", type: "button" });
      scanMain.append(h("span", { class: "split-button__label", text: "Scan All" }));
      scanMain.addEventListener("click", () => triggerScan({}));
      const scanTrigger = h("button", {
        class: "split-button__trigger",
        type: "button",
        attrs: { "data-menu-trigger": "", "aria-haspopup": "menu", "aria-expanded": "false", "aria-controls": "menu-scan-actions", "aria-label": "Scan options" },
      });
      scanTrigger.append(iconSvg("chevron"));
      split.append(scanMain, scanTrigger);
      const scanMenu = h("div", { class: "rounded-menu", id: "menu-scan-actions", popover: "", attrs: { role: "menu", "aria-label": "Scan options" } });
      const scanChoices = [
        ["all", "Scan all libraries", {}],
        ...libraryList.map((library) => [library.id, `Scan ${library.name}`, { library_id: library.id }]),
        ["flush", "Flush write batch (fsync)", "flush"],
      ];
      for (const [value, label, payload] of scanChoices) {
        const item = h("button", { class: "menu-item", type: "button", attrs: { role: "menuitem", "data-value": value, "tabindex": "-1" } });
        item.append(h("span", { class: "menu-item__text", text: label }));
        item.addEventListener("click", () => {
          if (payload === "flush") flushNow();
          else triggerScan(payload);
        });
        scanMenu.append(item);
      }
      scanActions.append(split, scanMenu);
      scanCard.append(scanHeader, scanLabel, scanProgressElement, stats, scanActions);

      // Library roots card.
      const rootsCard = h("section", { class: "settings-card", attrs: { "aria-label": "Library roots" } });
      rootsCard.append(h("h2", { class: "settings-card__title", text: "Library roots" }));
      if (libraryList.length === 0) {
        rootsCard.append(emptyState({
          title: "No library roots configured",
          text: "Add library roots to env.yaml (library_roots) and restart the server, then scan.",
          icon: "library",
        }));
      } else {
        const list = h("div", { class: "stack" });
        for (const library of libraryList) {
          const row = h("div", { class: "settings-card" });
          row.append(
            h("div", { class: "cluster" },
              h("strong", { text: library.name }),
              badge(library.mediaType || "library"),
              badge(library.enabled ? "Enabled" : "Disabled"),
            ),
            h("p", {
              class: "muted",
              text: Array.isArray(library.paths)
                ? (library.paths.join(", ") || "no paths configured")
                : "Paths are managed by the server configuration (env.yaml).",
            }),
            h("p", { class: "field__hint", text: `Last scan: ${formatTime(library.lastScanAt)}${library.lastScanMs ? ` · ${formatDuration(library.lastScanMs)}` : ""}` }),
          );
          if (Array.isArray(library.paths) && library.paths.length === 0) {
            row.append(h("p", { class: "form-error", attrs: { role: "alert" }, text: "Empty root guard: this root has no paths and will not be scanned." }));
          }
          list.append(row);
        }
        rootsCard.append(list);
      }
      cards.append(scanCard, rootsCard);
      panel.append(cards);
      initMenus(panel);
      initSplitButtons(panel);

      const applyScan = (scan) => {
        updateWavy(scanProgressElement, scan.pct ?? 0);
        if (scan.pct === null || scan.pct === undefined) {
          scanProgressElement.classList.add("progress-wavy--indeterminate");
        } else {
          scanProgressElement.classList.remove("progress-wavy--indeterminate");
        }
        scanLabel.textContent = scan.active
          ? (scan.message || `Scanning… ${(scan.discovered ?? 0).toLocaleString()} discovered`)
          : (scan.discovered > 0
            ? `Last scan: ${scan.discovered.toLocaleString()} discovered · ${scan.updated.toLocaleString()} updated · ${scan.errors ?? 0} warnings`
            : "Idle — no scan running.");
        statNodes.discovered.textContent = scan.discovered ? scan.discovered.toLocaleString() : "—";
        statNodes.updated.textContent = scan.updated ? scan.updated.toLocaleString() : "—";
        statNodes.thumbnails.textContent = scan.thumbnails ? scan.thumbnails.toLocaleString() : "—";
        statNodes.errors.textContent = String(scan.errors ?? 0);
        statNodes.elapsed.textContent = scan.elapsedMs ? formatDuration(scan.elapsedMs) : "—";
        if (ctx.debug) ctx.debug.patch("admin", { tab: "libraries", scan: { ...scan } });
      };
      applyScan(ctx.shell.scanState());
      const onScan = (event) => applyScan(event.detail);
      window.addEventListener("luthesca:scan", onScan);
      addDisposer(() => window.removeEventListener("luthesca:scan", onScan));

      async function triggerScan(payload) {
        try {
          const result = await admin.scan(payload);
          ctx.shell.notify("Scan requested — live progress will appear here.");
          scanLabel.textContent = "Scan requested…";
          if (ctx.debug) ctx.debug.patch("admin", { lastScanRequest: { payload, result } });
        } catch (error) {
          ctx.shell.reportError(error, "Could not start the scan");
        }
      }

      async function flushNow() {
        try {
          const result = await admin.flush();
          ctx.shell.notify("WAL checkpoint (fsync) completed");
          if (ctx.debug) ctx.debug.patch("admin", { lastFlush: result ?? true });
        } catch (error) {
          ctx.shell.reportError(error, "Could not flush the write batch");
        }
      }
    } catch (error) {
      clear(panel);
      panel.append(errorState({
        title: "Could not load libraries",
        text: errorText(error),
        onRetry: () => loadLibraries(panel),
      }));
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
    const flushButton = button("Checkpoint (fsync) Now", { variant: "filled", icon: "database", onClick: () => flush() });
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
      flushButton.textContent = "Checkpointing…";
      try {
        await admin.flush();
        ctx.shell.notify("WAL checkpoint (fsync) completed");
        await refresh();
        if (ctx.debug) ctx.debug.patch("admin", { lastFlush: Date.now() });
      } catch (error) {
        ctx.shell.reportError(error, "Could not flush the write batch");
      } finally {
        flushButton.disabled = false;
        flushButton.textContent = "Checkpoint (fsync) Now";
      }
    }

    await refresh();
    clearInterval(state.diagnosticsTimer);
    state.diagnosticsTimer = setInterval(() => {
      if (state.tab === "system" && panel.isConnected) refresh();
    }, 3000);
    addDisposer(() => clearInterval(state.diagnosticsTimer));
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
    ?? raw.libraries?.map?.((library) => (typeof library === "string" ? library : library.id ?? library.library_id))
    ?? (raw.account_library_access ?? []).map((grant) => grant.library_id ?? grant.libraryId);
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

