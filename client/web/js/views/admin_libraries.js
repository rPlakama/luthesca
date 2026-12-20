/**
 * Luthesca — Admin → "Libraries & Scanner" panel (LIBUI).
 *
 * Split out of `views/admin.js` for the project's 800-LOC modularity ceiling
 * (same convention as `api_normalize.js` / the extracted E2E phase modules).
 * Renders the scan HUD, the runtime library root list with edit/delete
 * actions, and the M3 `<dialog>` add/edit/delete flows.
 *
 * Env.yaml-managed (`configured: true`) roots are read-only here: the server
 * rejects PATCH/DELETE with 409 `configured_library`, so the UI disables the
 * row actions and points at `scanner.libraries`.
 */

import { admin } from "../api.js";
import {
  ADMIN_LIBRARY_MEDIA_TYPES,
  CONFIGURED_BADGE,
  LIBRARY_NAME_LIMIT,
  LIBRARY_PATH_LIMIT,
  libraryErrorField,
  libraryErrorText,
  parseLibraryPaths,
  slugifyLibraryId,
  validateLibraryDraft,
} from "../api_admin.js";
import { initMenus, initSplitButtons } from "../components.js";
import {
  badge,
  button,
  clear,
  emptyState,
  errorState,
  formatCount,
  formatDuration,
  formatTime,
  h,
  mediaTypeLabel,
  svg,
  updateWavy,
  wavyProgress,
} from "./ui.js";

const SCAN_STATS = [
  ["discovered", "Discovered"],
  ["updated", "Updated"],
  ["thumbnails", "Thumbnails"],
  ["errors", "Errors"],
  ["elapsed", "Elapsed"],
];

/** Render the whole Libraries & Scanner panel into `panel`. */
export async function renderAdminLibraries({ panel, ctx, addDisposer }) {
  clear(panel);
  panel.append(h("p", { class: "muted", text: "Loading libraries…" }));
  let libraryList;
  try {
    const result = await admin.libraries.list({ signal: ctx.signal });
    libraryList = result.libraries;
  } catch (error) {
    clear(panel);
    panel.append(errorState({
      title: "Could not load libraries",
      text: libraryErrorText(error),
      onRetry: () => reload(),
    }));
    return;
  }
  clear(panel);

  const localDisposers = [];
  const addLocal = (fn) => {
    localDisposers.push(fn);
    addDisposer(fn);
  };
  /** Re-render the panel (after a mutation or the Retry action). */
  async function reload() {
    for (const dispose of localDisposers.splice(0)) {
      try { dispose(); } catch { /* keep disposing */ }
    }
    await renderAdminLibraries({ panel, ctx, addDisposer });
  }

  // Header: title + primary "Add library" action (M3 filled button).
  const header = h("div", { class: "section__header" });
  const addButton = button("Add library", { variant: "filled", icon: "plus" });
  addButton.dataset.adminAction = "add-library";
  addButton.addEventListener("click", () => openLibraryDialog(null, addButton));
  header.append(h("h2", { class: "section__title", text: "Libraries & Scanner" }), h("div", { class: "page-actions" }, addButton));
  panel.append(header);

  const cards = h("div", { class: "settings-grid" });
  const hud = buildScanCard(libraryList);
  cards.append(hud.element, buildLibrariesCard(libraryList));
  panel.append(cards);
  initMenus(panel);
  initSplitButtons(panel);

  // Live scan HUD (SSE scan events bubbled by app.js through the shell).
  applyScan(ctx.shell.scanState());
  const onScan = (event) => applyScan(event.detail);
  window.addEventListener("luthesca:scan", onScan);
  addLocal(() => window.removeEventListener("luthesca:scan", onScan));

  /** Paint the scan HUD from a `shell.scanState()` / `luthesca:scan` payload. */
  function applyScan(state) {
    const indeterminate = state.pct === null || state.pct === undefined;
    updateWavy(hud.progress, state.pct ?? 0);
    if (indeterminate) {
      // Discovery has no known total: keep the bar indeterminate and drop the
      // misleading aria-valuenow (an indeterminate progressbar has no value).
      // The idle HUD (no scan running) must not announce a scan either.
      hud.progress.classList.add("progress-wavy--indeterminate");
      hud.progress.removeAttribute("aria-valuenow");
      hud.progress.setAttribute(
        "aria-valuetext",
        state.active ? "Scanning — discovering files" : "No scan running",
      );
    } else {
      hud.progress.classList.remove("progress-wavy--indeterminate");
      hud.progress.setAttribute("aria-valuenow", String(Math.round(state.pct)));
      hud.progress.setAttribute("aria-valuetext", `${Math.round(state.pct)}%`);
    }
    hud.label.textContent = state.active
      ? (state.message || `Scanning… ${(state.discovered ?? 0).toLocaleString()} discovered`)
      : (state.discovered > 0
        ? `Last scan: ${state.discovered.toLocaleString()} discovered · ${state.updated.toLocaleString()} updated · ${state.errors ?? 0} warnings`
        : "Idle — no scan running.");
    hud.values.discovered.textContent = state.discovered ? state.discovered.toLocaleString() : "—";
    hud.values.updated.textContent = state.updated ? state.updated.toLocaleString() : "—";
    hud.values.thumbnails.textContent = state.thumbnails ? state.thumbnails.toLocaleString() : "—";
    hud.values.errors.textContent = String(state.errors ?? 0);
    hud.values.elapsed.textContent = state.elapsedMs ? formatDuration(state.elapsedMs) : "—";
    if (ctx.debug) ctx.debug.patch("admin", { tab: "libraries", scan: { ...state } });
  }

  async function triggerScan(payload) {
    try {
      const result = await admin.scan(payload);
      ctx.shell.notify("Scan requested — live progress will appear here.");
      // Do not write hud.label here: the scan can complete before this line
      // runs (fast libraries), and an unconditional "Scan requested…" would
      // then overwrite the SSE "scan_completed" state with a stale label.
      if (ctx.debug) ctx.debug.patch("admin", { lastScanRequest: { payload, result } });
      return result;
    } catch (error) {
      ctx.shell.reportError(error, "Could not start the scan");
      return null;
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

  /** Scanner card: [ Scan All | ▾ ] split button + wavy SSE progress HUD. */
  function buildScanCard(libraries) {
    const element = h("section", { class: "admin-scan", attrs: { "aria-label": "Library scan status" } });
    element.append(h("div", { class: "section__header" }, h("h2", { class: "section__title", text: "Scanner" })));
    const label = h("p", { class: "muted", text: "Idle — no scan running." });
    const progress = wavyProgress(0, "Library scan progress");
    const values = {};
    const stats = h("dl", { class: "admin-scan__stats" });
    for (const [key, text] of SCAN_STATS) {
      const stat = h("div", { class: "admin-scan__stat" });
      const dd = h("dd", { text: "—" });
      values[key] = dd;
      stat.append(h("dt", { text }), dd);
      stats.append(stat);
    }
    const actions = h("div", { class: "page-actions" });
    const split = h("div", { class: "split-button split-button--outlined", attrs: { "data-size": "m", role: "group", "aria-label": "Scan actions" } });
    const main = h("button", { class: "split-button__main", type: "button" });
    main.append(h("span", { class: "split-button__label", text: "Scan All" }));
    main.addEventListener("click", () => triggerScan({}));
    const trigger = h("button", {
      class: "split-button__trigger",
      type: "button",
      attrs: {
        "data-menu-trigger": "",
        "aria-haspopup": "menu",
        "aria-expanded": "false",
        "aria-controls": "menu-scan-actions",
        "aria-label": "Scan options",
      },
    });
    trigger.append(svg("chevron", "split-button__chevron"));
    split.append(main, trigger);
    const menu = h("div", { class: "rounded-menu", id: "menu-scan-actions", popover: "", attrs: { role: "menu", "aria-label": "Scan options" } });
    const choices = [
      ["all", "Scan all libraries", {}],
      ...libraries.filter((library) => library.enabled).map((library) => [library.id, `Scan ${library.name}`, { library_id: library.id }]),
      ["flush", "Flush write batch (fsync)", "flush"],
    ];
    for (const [value, text, payload] of choices) {
      const item = h("button", { class: "menu-item", type: "button", attrs: { role: "menuitem", "data-value": value, tabindex: "-1" } });
      item.append(h("span", { class: "menu-item__text", text }));
      item.addEventListener("click", () => {
        if (payload === "flush") flushNow();
        else triggerScan(payload);
      });
      menu.append(item);
    }
    actions.append(split, menu);
    element.append(label, progress, stats, actions);
    return { element, label, progress, values };
  }

  /** Library root list card with per-row Edit/Delete actions. */
  function buildLibrariesCard(libraries) {
    const card = h("section", { class: "settings-card admin-libraries", attrs: { "aria-label": "Library roots" } });
    card.append(
      h("h2", { class: "settings-card__title", text: "Library roots" }),
      h("p", {
        class: "settings-card__subtitle",
        text: "Runtime roots persist in the database across restarts. env.yaml roots are declarative and read-only here.",
      }),
    );
    if (libraries.length === 0) {
      const cta = button("Add library", { variant: "tonal", icon: "plus" });
      cta.dataset.adminAction = "add-library-empty";
      cta.addEventListener("click", () => openLibraryDialog(null, cta));
      card.append(emptyState({
        title: "No libraries yet",
        text: "Add an absolute directory path the service user can read to start scanning works.",
        icon: "library",
        action: cta,
      }));
      return card;
    }
    const list = h("div", { class: "admin-library-list" });
    for (const library of libraries) {
      list.append(buildLibraryRow(library));
    }
    card.append(list);
    return card;
  }

  function buildLibraryRow(library) {
    const row = h("article", {
      class: `admin-library${library.enabled ? "" : " admin-library--disabled"}${library.configured ? " admin-library--configured" : ""}`,
      attrs: { "data-library-id": library.id, "aria-label": `Library ${library.name}` },
    });
    const titleBlock = h("div", { class: "admin-library__title-block" },
      h("h3", { class: "admin-library__title", text: library.name }),
      h("code", { class: "admin-library__id", text: library.id }),
    );
    const statusBadge = badge(library.enabled ? "Enabled" : "Disabled");
    if (!library.enabled) statusBadge.classList.add("badge--disabled");
    const badges = h("div", { class: "cluster" },
      badge(mediaTypeLabel(library.mediaType)),
      statusBadge,
      ...(library.configured ? [badge(CONFIGURED_BADGE, "primary")] : []),
    );
    const paths = Array.isArray(library.paths) ? library.paths.filter(Boolean) : [];
    const pathWord = paths.length === 1 ? "path" : "paths";
    const summary = paths.length === 0
      ? "no paths configured"
      : `${paths[0]}${paths.length > 1 ? ` +${paths.length - 1} more` : ""}`;
    const meta = h("p", {
      class: "admin-library__meta",
      text: `${formatCount(library.workCount)} ${library.workCount === 1 ? "work" : "works"} · ${paths.length} ${pathWord} · ${summary}`,
    });
    const scanLine = h("p", {
      class: "field__hint",
      text: `Last scan: ${formatTime(library.lastScanAt)}${library.lastScanMs ? ` · ${formatDuration(library.lastScanMs)}` : ""}`,
    });
    row.append(h("div", { class: "admin-library__head" }, titleBlock, badges), meta, scanLine);

    const hintId = `env-hint-${library.id}`;
    if (library.configured) {
      row.append(h("p", {
        class: "admin-library__hint",
        id: hintId,
        text: "Managed by env.yaml (scanner.libraries) — edit the server configuration to change this root. Scanning stays available.",
      }));
    } else if (paths.length === 0) {
      row.append(h("p", { class: "form-error", attrs: { role: "alert" }, text: "Empty root guard: this library has no paths and will not be scanned." }));
    }

    const autoMatchToggle = h("input", {
      type: "checkbox",
      id: `lib-automatch-${library.id}`,
      attrs: { role: "switch" },
    });
    autoMatchToggle.checked = Boolean(library.autoMatch);
    autoMatchToggle.addEventListener("change", async () => {
      const next = autoMatchToggle.checked;
      autoMatchToggle.disabled = true;
      try {
        await admin.metadata.patchLibrary(library.id, { auto_match: next }, { signal: ctx.signal });
        library.autoMatch = next;
        ctx.shell?.notify(next ? `Auto-match enabled for ${library.name}.` : `Auto-match disabled for ${library.name}.`);
      } catch (err) {
        autoMatchToggle.checked = !next;
        ctx.shell?.reportError(err, "Could not update auto-match setting");
      } finally {
        autoMatchToggle.disabled = false;
      }
    });
    const autoMatchLabel = h("label", {
      class: "admin-library__automatch",
      attrs: { for: `lib-automatch-${library.id}` },
    }, autoMatchToggle, h("span", { text: "Auto-match metadata" }));

    const matchNow = button("Match unmatched", { variant: "tonal" });
    matchNow.dataset.libraryAction = "match-unmatched";
    matchNow.addEventListener("click", async () => {
      matchNow.disabled = true;
      try {
        const res = await admin.metadata.triggerMatch({ library_id: library.id }, { signal: ctx.signal });
        ctx.shell?.notify(`Queued ${formatCount(res?.enqueued ?? 0)} items in ${library.name} for matching.`);
      } catch (err) {
        ctx.shell?.reportError(err, "Could not start metadata matching");
      } finally {
        matchNow.disabled = false;
      }
    });

    const edit = button("Edit", { variant: "outlined" });
    edit.dataset.libraryAction = "edit";
    edit.addEventListener("click", () => openLibraryDialog(library, edit));
    const remove = button("Delete", { variant: "text", className: "button--danger-text" });
    remove.dataset.libraryAction = "delete";
    remove.addEventListener("click", () => openDeleteDialog(library, remove));
    if (library.configured) {
      for (const action of [edit, remove]) {
        action.disabled = true;
        action.title = "Defined in env.yaml — read-only in the web UI";
        action.setAttribute("aria-describedby", hintId);
      }
    }
    row.append(
      autoMatchLabel,
      h("div", { class: "admin-library__actions page-actions" }, matchNow, edit, remove),
    );
    return row;
  }

  /** Shared field row: label + control + optional hint (M3 form). */
  function field(labelText, control, { hint = "" } = {}) {
    const wrapper = h("div", { class: "field" });
    if (labelText) wrapper.append(h("label", { class: "field__label", attrs: { for: control.id }, text: labelText }));
    wrapper.append(control);
    if (hint) wrapper.append(h("p", { class: "field__hint", text: hint }));
    return wrapper;
  }

  function controlById(dialog, fieldName, fallback) {
    const map = { name: "library-name", id: "library-id", paths: "library-paths", media_type: "library-media-type" };
    return dialog.querySelector(`#${map[fieldName] ?? ""}`) ?? fallback;
  }

  /** Show a role=alert error and move focus to the offending control. */
  function showDialogError(errorBox, message, control, dialog) {
    errorBox.textContent = message;
    errorBox.hidden = false;
    if (control && dialog.contains(control)) {
      control.setAttribute("aria-invalid", "true");
      control.focus();
    }
  }

  function clearDialogErrors(errorBox, dialog) {
    errorBox.hidden = true;
    for (const control of dialog.querySelectorAll("[aria-invalid]")) control.removeAttribute("aria-invalid");
  }

  /** M3 add/edit dialog. `existing` is null for create. */
  function openLibraryDialog(existing, opener = null) {
    const editing = Boolean(existing);
    if (editing && existing.configured) return;
    const dialog = h("dialog", { class: "dialog library-dialog", id: "library-dialog", attrs: { "aria-labelledby": "library-dialog-title" } });
    const nameInput = h("input", {
      class: "text-field",
      id: "library-name",
      type: "text",
      autocomplete: "off",
      attrs: { maxlength: String(LIBRARY_NAME_LIMIT), placeholder: "e.g. Manga shelf" },
    });
    const idInput = h("input", {
      class: "text-field",
      id: "library-id",
      type: "text",
      autocomplete: "off",
      attrs: { maxlength: "64", placeholder: "auto-generated from the name", ...(editing ? { disabled: true } : {}) },
    });
    const mediaSelect = h("select", { class: "select-field", id: "library-media-type" },
      ...ADMIN_LIBRARY_MEDIA_TYPES.map((value) => h("option", { value, text: mediaTypeLabel(value) })),
    );
    const pathsArea = h("textarea", {
      class: "textarea-field",
      id: "library-paths",
      attrs: { rows: "4", spellcheck: "false", placeholder: "/mnt/library/manga\n/mnt/library/manga-extra" },
    });
    const enabledInput = editing
      ? h("input", { type: "checkbox", id: "library-enabled" })
      : null;
    if (editing) {
      nameInput.value = existing.name ?? "";
      idInput.value = existing.id ?? "";
      mediaSelect.value = ADMIN_LIBRARY_MEDIA_TYPES.includes(existing.mediaType) ? existing.mediaType : ADMIN_LIBRARY_MEDIA_TYPES[0];
      pathsArea.value = (existing.paths ?? []).join("\n");
      enabledInput.checked = existing.enabled !== false;
    }
    const errorBox = h("p", { class: "form-error", id: "library-dialog-error", attrs: { role: "alert" }, hidden: true });
    const body = h("div", { class: "dialog__body stack" });
    body.append(
      field("Name", nameInput),
      field("ID", idInput, { hint: editing ? "The ID is immutable after creation." : "Auto-generated from the name; used in URLs and the API." }),
      field("Media type", mediaSelect),
      field("Paths", pathsArea, {
        hint: `One absolute directory per line (1–${LIBRARY_PATH_LIMIT}). The path must exist on the server and be readable by the service user.`,
      }),
    );
    if (editing) {
      const toggle = h("label", { class: "checkbox-field" });
      toggle.append(enabledInput, h("span", { text: "Enabled (included in scans and the catalogue)" }));
      body.append(toggle);
    }
    body.append(errorBox);
    const cancel = button("Cancel", { variant: "text" });
    cancel.addEventListener("click", () => dialog.close());
    const save = button(editing ? "Save changes" : "Add library", { variant: "filled" });
    save.dataset.libraryAction = "save";
    dialog.append(
      h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "library-dialog-title", text: editing ? `Edit library — ${existing.name}` : "Add library" })),
      body,
      h("div", { class: "dialog__actions" }, cancel, save),
    );

    // Auto-slug the ID from the name until the operator edits the ID directly.
    let idTouched = editing;
    idInput.addEventListener("input", () => { idTouched = true; });
    nameInput.addEventListener("input", () => {
      if (editing || idTouched) return;
      idInput.value = slugifyLibraryId(nameInput.value);
    });

    async function submit() {
      clearDialogErrors(errorBox, dialog);
      const draft = {
        editing,
        name: nameInput.value,
        id: idInput.value.trim(),
        mediaType: mediaSelect.value,
        paths: parseLibraryPaths(pathsArea.value),
      };
      const invalid = validateLibraryDraft(draft);
      if (invalid) {
        showDialogError(errorBox, invalid.message, controlById(dialog, invalid.field, nameInput), dialog);
        return;
      }
      const payload = editing
        ? { name: draft.name.trim(), media_type: draft.mediaType, paths: draft.paths, enabled: Boolean(enabledInput?.checked) }
        : { id: draft.id, name: draft.name.trim(), media_type: draft.mediaType, paths: draft.paths };
      save.disabled = true;
      save.textContent = editing ? "Saving…" : "Adding…";
      let saved = null;
      try {
        saved = editing ? await admin.libraries.update(existing.id, payload) : await admin.libraries.create(payload);
      } catch (error) {
        const control = controlById(dialog, libraryErrorField(error), nameInput);
        showDialogError(errorBox, libraryErrorText(error), control, dialog);
        return;
      } finally {
        save.disabled = false;
        save.textContent = editing ? "Save changes" : "Add library";
      }
      dialog.close();
      const libraryId = saved?.id ?? existing?.id ?? draft.id;
      const shouldScan = !editing || payload.enabled !== false;
      ctx.shell.notify(
        editing
          ? (shouldScan ? `Library “${payload.name}” updated — scanning…` : `Library “${payload.name}” updated.`)
          : "Library added — scanning…",
      );
      await Promise.all([reload(), ctx.refreshLibraries?.()]);
      if (shouldScan) {
        try {
          await admin.scan({ library_id: libraryId });
        } catch (error) {
          ctx.shell.reportError(error, "The library was saved but the scan could not be started");
        }
      }
    }
    save.addEventListener("click", submit);
    nameInput.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && event.target === nameInput) { event.preventDefault(); submit(); }
    });

    document.body.append(dialog);
    dialog.addEventListener("close", () => {
      dialog.remove();
      if (opener?.isConnected) opener.focus({ preventScroll: true });
    }, { once: true });
    dialog.showModal();
    nameInput.focus();
  }

  /** Destructive confirmation dialog: catalogue rows go, files stay. */
  function openDeleteDialog(library, opener = null) {
    if (library.configured) return;
    const dialog = h("dialog", { class: "dialog library-delete-dialog", id: "library-delete-dialog", attrs: { "aria-labelledby": "library-delete-title" } });
    const works = formatCount(library.workCount);
    const warning = h("p", { class: "form-error library-delete__warning", attrs: { role: "alert" } });
    warning.textContent = `This removes ${works} ${library.workCount === 1 ? "work" : "works"} from the catalogue; files on disk are not touched.`;
    const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
    const cancel = button("Cancel", { variant: "text" });
    cancel.addEventListener("click", () => dialog.close());
    const confirm = button("Delete library", { variant: "filled", className: "button--danger" });
    confirm.dataset.libraryAction = "confirm-delete";
    dialog.append(
      h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "library-delete-title", text: `Delete “${library.name}”?` })),
      h("div", { class: "dialog__body stack" },
        h("p", { text: `Deleting the library root “${library.id}” cannot be undone.` }),
        warning,
        h("p", { class: "field__hint", text: "Works already granted to accounts lose access; the directory itself stays on disk." }),
        errorBox,
      ),
      h("div", { class: "dialog__actions" }, cancel, confirm),
    );
    confirm.addEventListener("click", async () => {
      confirm.disabled = true;
      confirm.textContent = "Deleting…";
      let result = null;
      try {
        result = await admin.libraries.remove(library.id);
      } catch (error) {
        errorBox.textContent = libraryErrorText(error);
        errorBox.hidden = false;
        confirm.disabled = false;
        confirm.textContent = "Delete library";
        return;
      }
      dialog.close();
      const removed = result?.worksRemoved ?? 0;
      ctx.shell.notify(`Library “${library.name}” deleted — ${removed} ${removed === 1 ? "work" : "works"} removed from the catalogue.`);
      await Promise.all([reload(), ctx.refreshLibraries?.()]);
    });
    document.body.append(dialog);
    dialog.addEventListener("close", () => {
      dialog.remove();
      if (opener?.isConnected) opener.focus({ preventScroll: true });
    }, { once: true });
    dialog.showModal();
  }
}
