/**
 * Luthesca T4.3 — LIBUI E2E phase: admin library-path management.
 *
 * Extracted from `shell-e2e.mjs` / `e2e-phases.mjs` (both at the 800-LOC
 * ceiling). Runs against the local fixture only and covers:
 *   - panel header "Add library" action + library rows with metadata,
 *     work counts, path summaries, env.yaml badge and disabled states;
 *   - client-side validation (name/ID/path count/absolute/duplicate/pattern)
 *     with role=alert inline errors, focus management and zero round trips;
 *   - friendly mapping of typed server rejections (400 invalid_library_path —
 *     injected through a fetch stub so the real fixture audit stays clean);
 *   - create → list refresh → per-library scan request observed;
 *   - edit (ID immutable, media/paths/enabled) → rescan;
 *   - delete confirmation ("removes N works…files not touched"), cancel and
 *     confirm, works_removed snackbar + fixture catalogue update;
 *   - direct contract probes for 400/409/403/401 typed errors;
 *   - non-admin UI has no admin route (guard redirect + notice);
 *   - responsive 1440/390 overflow, light/dark repaint, 48dp targets, focus
 *     trap/restore, keyboard Escape;
 *   - screenshots under `.nix-state/libui/ui/`.
 *
 * Test-only module; no npm dependencies (Chromium over CDP via audit-support).
 */

import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { HELPERS_EXPRESSION, sleep } from "./audit-support.mjs";

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const SHOT_DIR = path.join(REPO_ROOT, ".nix-state", "libui", "ui");
const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };
const LIBRARY_API = "/api/v1/admin/libraries";

/* ------------------------------------------------------------------------- */
/* Helpers                                                                   */
/* ------------------------------------------------------------------------- */
async function waitForNode(fn, timeoutMs = 10000, label = "node condition") {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      if (await fn()) return true;
    } catch {
      /* keep polling */
    }
    await sleep(80);
  }
  throw new Error(`Timed out waiting for ${label}`);
}

async function setInput(page, selector, value) {
  return page.evaluate(`(() => {
    const element = document.querySelector(${JSON.stringify(selector)});
    if (!element) return false;
    element.focus();
    element.value = ${JSON.stringify(value)};
    element.dispatchEvent(new Event("input", { bubbles: true }));
    element.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  })()`);
}

async function setSelect(page, selector, value) {
  return page.evaluate(`(() => {
    const element = document.querySelector(${JSON.stringify(selector)});
    if (!element) return false;
    element.value = ${JSON.stringify(value)};
    element.dispatchEvent(new Event("input", { bubbles: true }));
    element.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  })()`);
}

async function navigate(page, target) {
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(target)}).then(() => true)`);
  await page.waitFor(`location.pathname === ${JSON.stringify(target.split("?")[0])}`, 15000, `route ${target}`);
  await sleep(180);
}

async function clearSnackbars(page) {
  await page.evaluate(`(() => { window.__luthesca?.shell?.clearSnackbars?.(); return true; })()`);
}

async function snackbarText(page) {
  return page.evaluate(`document.querySelector(".snackbar .snackbar__message")?.textContent?.trim() ?? ""`);
}

async function waitSnackbar(page, pattern, label) {
  try {
    await page.waitFor(`(() => { const text = document.querySelector(".snackbar .snackbar__message")?.textContent ?? ""; return ${pattern}.test(text); })()`, 8000, label);
  } catch (error) {
    // Diagnostic: an actionable (non-dismissing) snackbar can mask the next one.
    const current = await page.evaluate(`({ message: document.querySelector(".snackbar .snackbar__message")?.textContent ?? null, state: document.querySelector(".snackbar")?.dataset?.state ?? null })`).catch(() => null);
    throw new Error(`${error?.message ?? error} | on-screen=${JSON.stringify(current)}`);
  }
  return snackbarText(page);
}

async function clickLibraryAction(page, libraryId, action) {
  return page.evaluate(`(() => {
    const row = document.querySelector('[data-library-id="' + ${JSON.stringify(libraryId)} + '"]');
    const target = row?.querySelector('[data-library-action="' + ${JSON.stringify(action)} + '"]');
    if (!target) return false;
    target.click();
    return true;
  })()`);
}

async function libraryRows(page) {
  return page.evaluate(`Array.from(document.querySelectorAll("#admin-panel-libraries [data-library-id]")).map((row) => ({
    id: row.dataset.libraryId,
    title: row.querySelector(".admin-library__title")?.textContent?.trim() ?? "",
    text: row.textContent ?? "",
    badges: Array.from(row.querySelectorAll(".badge")).map((badge) => badge.textContent.trim()),
    hint: row.querySelector(".admin-library__hint")?.textContent?.trim() ?? "",
    editDisabled: row.querySelector('[data-library-action="edit"]')?.disabled ?? null,
    deleteDisabled: row.querySelector('[data-library-action="delete"]')?.disabled ?? null,
  }))`);
}

async function dialogState(page) {
  return page.evaluate(`(() => {
    const dialog = document.getElementById("library-dialog");
    if (!dialog) return null;
    return {
      open: dialog.open === true,
      heading: dialog.querySelector(".dialog__heading")?.textContent?.trim() ?? "",
      name: dialog.querySelector("#library-name")?.value ?? null,
      id: dialog.querySelector("#library-id")?.value ?? null,
      idDisabled: dialog.querySelector("#library-id")?.disabled ?? null,
      media: dialog.querySelector("#library-media-type")?.value ?? null,
      paths: dialog.querySelector("#library-paths")?.value ?? null,
      enabled: dialog.querySelector("#library-enabled")?.checked ?? null,
      error: dialog.querySelector(".form-error:not([hidden])")?.textContent?.trim() ?? "",
      errorRole: dialog.querySelector(".form-error")?.getAttribute("role") ?? null,
      focused: document.activeElement?.id ?? null,
      actionLabels: Array.from(dialog.querySelectorAll(".dialog__actions button")).map((button) => button.textContent.trim()),
    };
  })()`);
}

async function submitDialog(page) {
  await page.evaluate(`document.querySelector('#library-dialog [data-library-action="save"]')?.click()`);
}

async function capture(page, name, { fullPage = false, resetScroll = true, settleMs = 0 } = {}) {
  await mkdir(SHOT_DIR, { recursive: true });
  await clearSnackbars(page);
  if (resetScroll) await page.evaluate("window.scrollTo(0, 0)");
  // Evidence only: drop focus + park the pointer off-control so focus/hover M3
  // tooltips (1.5 s hide delay) never bleed into the captured frame.
  await page.evaluate("document.activeElement instanceof HTMLElement && document.activeElement.blur(); true");
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none", pointerType: "mouse" });
  await sleep(settleMs || 160);
  let params = { format: "png", fromSurface: true };
  if (fullPage) {
    const metrics = await page.send("Page.getLayoutMetrics", {});
    const content = metrics.cssContentSize ?? metrics.contentSize ?? { width: DESKTOP.width, height: DESKTOP.height };
    const viewportHeight = await page.evaluate("window.innerHeight");
    const width = Math.ceil(content.width);
    const height = Math.ceil(Math.max(content.height, viewportHeight));
    params = { ...params, captureBeyondViewport: content.height > viewportHeight + 1, clip: { x: 0, y: 0, width, height, scale: 1 } };
  }
  const { data } = await page.send("Page.captureScreenshot", params);
  const file = path.join(SHOT_DIR, `${name}.png`);
  await writeFile(file, Buffer.from(data, "base64"));
  console.log(`EVIDENCE  ${file}`);
  return file;
}

async function overflowReport(page) {
  return page.evaluate("__audit.overflow()");
}

function libraryRequestCount(fixture, method = "POST") {
  return fixture.state.requests.filter((entry) => entry.path === LIBRARY_API && entry.method === method).length;
}

function scanCount(fixture) {
  return fixture.state.scans.length;
}

async function signInAs(page, username, password) {
  await page.waitFor(`Boolean(document.getElementById("login-username"))`, 15000, "login form");
  await setInput(page, "#login-username", username);
  await setInput(page, "#login-password", password);
  await page.evaluate(`document.querySelector('.auth-form button[type="submit"]')?.click()`);
  await page.waitFor(`location.pathname !== "/login"`, 20000, `sign in as ${username}`);
  await sleep(220);
}

/**
 * Full-document reload. Earlier phases can leave client-only state behind
 * (e.g. the registration phase simulates a 409 `setup_required` and sets
 * `state.setupRequired = true`), so LIBUI re-boots against the real fixture.
 */
async function hardReload(page, client, targetBase, route) {
  const loaded = client.waitFor("Page.loadEventFired", () => true, 45000);
  await page.send("Page.navigate", { url: `${targetBase}${route}` });
  await loaded;
  await page.evaluate(HELPERS_EXPRESSION);
  await page.waitFor("document.readyState === 'complete'", 20000, "document complete after reload");
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "app ready after reload");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "route rendered after reload");
  await sleep(200);
}

/** Force a known theme through the shell quick-toggle (max two clicks). */
async function ensureTheme(page, theme) {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    const current = await page.evaluate("document.documentElement.dataset.theme");
    if (current === theme) return current;
    await page.click("#theme-toggle");
    await sleep(260);
  }
  return page.evaluate("document.documentElement.dataset.theme");
}

async function signOut(page) {
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account")?.matches(":popover-open") === true`, 6000, "account menu");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor(`location.pathname === "/login"`, 12000, "signed out");
  await sleep(160);
}

/** Restore `window.fetch` after an injected contract stub. */
async function restoreFetch(page) {
  await page.evaluate(`(() => {
    if (window.__libuiFetch) { window.fetch = window.__libuiFetch; delete window.__libuiFetch; }
    return true;
  })()`);
}

/* ------------------------------------------------------------------------- */
/* Phase                                                                     */
/* ------------------------------------------------------------------------- */
export async function runAdminLibrariesPhase({ page, client, check, fixture, targetBase }) {
  if (!fixture) {
    check("admin library management phase skipped (external server)", true, "fixture-only phase");
    return;
  }

  /* ---- Authenticate + open Admin → Libraries & Scanner ------------------ */
  await hardReload(page, client, targetBase, "/login");
  await signInAs(page, "admin", "luthesca");
  await navigate(page, "/admin");
  await page.waitFor(`Boolean(document.getElementById("admin-tab-libraries"))`, 15000, "admin tabs");
  await page.click('[data-admin-tab="libraries"]');
  await page.waitFor(`document.getElementById("admin-panel-libraries")?.hidden === false`, 15000, "libraries tab");
  await page.waitFor(`document.querySelectorAll("#admin-panel-libraries [data-library-id]").length >= 4`, 15000, "library rows");

  const header = await page.evaluate(`(() => {
    const panel = document.getElementById("admin-panel-libraries");
    const add = panel.querySelector('[data-admin-action="add-library"]');
    return {
      add: Boolean(add),
      filled: add?.classList.contains("button--filled") ?? false,
      label: add?.textContent?.trim() ?? "",
      split: Boolean(panel.querySelector(".split-button__main")),
      wavy: Boolean(panel.querySelector(".progress-wavy")),
      rows: panel.querySelectorAll("[data-library-id]").length,
    };
  })()`);
  check(
    "admin Libraries panel exposes the M3 filled Add library action + scanner HUD",
    header.add && header.filled && /add library/i.test(header.label) && header.split && header.wavy,
    JSON.stringify(header),
  );

  let rows = await libraryRows(page);
  check(
    "admin library list renders every root with name/metadata/work counts",
    rows.length === fixture.state.libraries.length
      && rows.every((row) => row.id && row.title && /\,?\d+ works?/.test(row.text) && /Last scan:/.test(row.text)),
    JSON.stringify(rows.map((row) => row.id)),
  );
  const extras = rows.find((row) => row.id === "lib-extras");
  check(
    "DB-managed row shows path summary (+N more) and editable actions",
    Boolean(extras) && /2 paths/.test(extras.text) && /\+1 more/.test(extras.text)
      && extras.editDisabled === false && extras.deleteDisabled === false,
    JSON.stringify({ id: extras?.id, editDisabled: extras?.editDisabled, deleteDisabled: extras?.deleteDisabled }),
  );
  const configured = rows.find((row) => row.id === "lib-manga");
  check(
    "env.yaml row carries the env.yaml badge, help text and disabled edit/delete",
    Boolean(configured) && configured.badges.includes("env.yaml")
      && /env\.yaml/.test(configured.hint) && configured.editDisabled === true && configured.deleteDisabled === true,
    JSON.stringify({ badges: configured?.badges, hint: configured?.hint?.slice(0, 80) }),
  );
  const paused = rows.find((row) => row.id === "lib-paused");
  check(
    "disabled library row is visibly badged Disabled",
    Boolean(paused) && paused.badges.includes("Disabled"),
    JSON.stringify(paused?.badges),
  );

  /* ---- Add dialog: M3 fields, auto-slug ID, focus ---------------------- */
  await clearSnackbars(page);
  await page.click('[data-admin-action="add-library"]');
  await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 6000, "add dialog opens");
  let dialog = await dialogState(page);
  check(
    "Add library opens the M3 dialog with Name/ID/media/paths, focused Name",
    dialog.open && /add library/i.test(dialog.heading)
      && dialog.name === "" && dialog.media === "manga"
      && dialog.actionLabels.includes("Cancel") && dialog.actionLabels.includes("Add library")
      && dialog.focused === "library-name",
    JSON.stringify(dialog),
  );
  await setInput(page, "#library-name", "New Manga Shelf");
  const slug = await page.evaluate(`document.getElementById("library-id")?.value ?? null`);
  check("create dialog auto-slugs the ID from the name", slug === "new-manga-shelf", String(slug));

  /* ---- Client validation mirrors the backend, zero round trips --------- */
  const postsBefore = libraryRequestCount(fixture);
  await setInput(page, "#library-name", "");
  await submitDialog(page);
  await page.waitFor(`Boolean(document.querySelector('#library-dialog .form-error:not([hidden])'))`, 5000, "name validation");
  dialog = await dialogState(page);
  check(
    "client validation: empty Name shows role=alert error and focuses Name",
    /name is required/i.test(dialog.error) && dialog.errorRole === "alert" && dialog.focused === "library-name",
    JSON.stringify({ error: dialog.error, focused: dialog.focused }),
  );

  await setInput(page, "#library-name", "Validation shelf");
  await setInput(page, "#library-paths", "relative/path");
  await submitDialog(page);
  await page.waitFor(`document.querySelector('#library-dialog .form-error:not([hidden])')?.textContent?.includes("absolute") === true`, 5000, "relative path validation");
  dialog = await dialogState(page);
  check(
    "client validation: relative path rejected inline and focuses Paths",
    /absolute/i.test(dialog.error) && dialog.focused === "library-paths",
    JSON.stringify({ error: dialog.error, focused: dialog.focused }),
  );

  await setInput(page, "#library-paths", "/srv/library/a\n/srv/library/a");
  await submitDialog(page);
  await page.waitFor(`document.querySelector('#library-dialog .form-error:not([hidden])')?.textContent?.includes("twice") === true`, 5000, "duplicate path validation");
  check("client validation: duplicate paths rejected inline", true);

  await setInput(page, "#library-paths", Array.from({ length: 17 }, (_, index) => `/srv/library/p${index}`).join("\n"));
  await submitDialog(page);
  await page.waitFor(`document.querySelector('#library-dialog .form-error:not([hidden])')?.textContent?.includes("At most 16") === true`, 5000, "path limit validation");
  check("client validation: 1–16 path limit enforced", true);

  await setInput(page, "#library-paths", "/srv/library/valid");
  await page.evaluate(`(() => { const input = document.getElementById("library-id"); input.value = "Bad ID"; input.dispatchEvent(new Event("input", { bubbles: true })); return true; })()`);
  await submitDialog(page);
  await page.waitFor(`document.querySelector('#library-dialog .form-error:not([hidden])')?.textContent?.includes("ID must start") === true`, 5000, "id pattern validation");
  dialog = await dialogState(page);
  check(
    "client validation: ID pattern rejected inline and focuses ID",
    /ID must start/i.test(dialog.error) && dialog.focused === "library-id",
    JSON.stringify({ error: dialog.error, focused: dialog.focused }),
  );
  await setInput(page, "#library-id", "server-rejection-shelf");
  check(
    "client-side validation never contacts POST /api/v1/admin/libraries",
    libraryRequestCount(fixture) === postsBefore,
    `${libraryRequestCount(fixture)} requests`,
  );

  /* ---- Typed server rejection surfaces inline (400 invalid_library_path) */
  await page.evaluate(`(() => {
    window.__libuiFetch = window.fetch;
    window.fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input?.url ?? "";
      const method = String(init?.method ?? "GET").toUpperCase();
      if (url.includes(${JSON.stringify(LIBRARY_API)}) && method === "POST") {
        return new Response(JSON.stringify({ error: {
          code: "invalid_library_path",
          message: "path '/srv/library/blocked' is not readable by the service user",
        } }), { status: 400, headers: { "content-type": "application/json" } });
      }
      return window.__libuiFetch(input, init);
    };
    return true;
  })()`);
  await setInput(page, "#library-name", "Server rejection shelf");
  await setInput(page, "#library-paths", "/srv/library/blocked");
  const postsBeforeStub = libraryRequestCount(fixture);
  await submitDialog(page);
  await page.waitFor(`document.querySelector('#library-dialog .form-error:not([hidden])')?.textContent?.includes("not readable") === true`, 6000, "400 mapping");
  dialog = await dialogState(page);
  check(
    "400 invalid_library_path is surfaced inline (backend message preserved, focuses Paths)",
    /Path rejected/i.test(dialog.error) && /not readable by the service user/.test(dialog.error)
      && dialog.focused === "library-paths" && dialog.open === true,
    JSON.stringify({ error: dialog.error, focused: dialog.focused }),
  );
  await restoreFetch(page);
  check(
    "server-error probe is fully stubbed (no real POST reached the fixture)",
    libraryRequestCount(fixture) === postsBeforeStub,
    `${libraryRequestCount(fixture)} requests`,
  );

  /* ---- Successful create → refresh → per-library scan ------------------ */
  await clearSnackbars(page);
  await setSelect(page, "#library-media-type", "novel");
  await setInput(page, "#library-paths", "/srv/library/created");
  const scansBeforeCreate = scanCount(fixture);
  await submitDialog(page);
  await page.waitFor(`!document.getElementById("library-dialog")`, 8000, "create dialog closes");
  const createdSnack = await waitSnackbar(page, /Library added/, "create snackbar");
  check("create success shows the “Library added — scanning…” snackbar", /scanning/i.test(createdSnack), createdSnack);
  await waitForNode(() => fixture.state.libraries.some((library) => library.id === "server-rejection-shelf"), 8000, "fixture library row");
  await waitForNode(() => fixture.state.scans.length > scansBeforeCreate, 8000, "per-library scan POST");
  const createdScan = fixture.state.scans.at(-1);
  check(
    "create triggers POST /admin/scan for the new library id",
    createdScan?.payload?.library_id === "server-rejection-shelf",
    JSON.stringify(createdScan?.payload ?? null),
  );
  await waitForNode(async () => (await page.evaluate("window.__luthesca?.shell?.scanState?.().discovered ?? 0")) > 0, 8000, "scan progress HUD");
  // LIBUI-D1 regression: a fast scan may complete before triggerScan() returns;
  // the HUD must never be left with the stale "Scan requested…" label.
  await waitForNode(async () => (await page.evaluate("window.__luthesca?.shell?.scanState?.().active ?? true")) === false, 10000, "scan completion");
  const settledLabel = await page.evaluate("document.querySelector('.admin-scan .muted')?.textContent ?? ''");
  check(
    "scan HUD does not stay at 'Scan requested…' after a fast scan completes",
    !/Scan requested/.test(settledLabel),
    settledLabel,
  );
  const hudProgress = await page.evaluate(`(() => ({
    discovered: window.__luthesca?.shell?.scanState?.().discovered ?? 0,
    label: document.querySelector("#admin-panel-libraries .admin-scan .muted")?.textContent?.trim() ?? "",
    aria: document.querySelector("#admin-panel-libraries .progress-wavy")?.getAttribute("aria-valuenow") ?? null,
  }))()`);
  check(
    "per-library scan progress reaches the shared wavy HUD",
    hudProgress.discovered > 0 && /discovered|scanning/i.test(hudProgress.label) && hudProgress.aria !== null,
    JSON.stringify(hudProgress),
  );
  check(
    "create persisted name/media/paths through the frozen contract",
    fixture.state.libraries.some((library) => library.id === "server-rejection-shelf"
      && library.name === "Server rejection shelf" && library.media_type === "novel"
      && library.paths.join() === "/srv/library/created" && Boolean(library.enabled)),
    JSON.stringify(fixture.state.libraries.find((library) => library.id === "server-rejection-shelf")?.paths ?? null),
  );
  await page.waitFor(`Boolean(document.querySelector('[data-library-id="server-rejection-shelf"]'))`, 8000, "created row rendered");
  rows = await libraryRows(page);
  const createdRow = rows.find((row) => row.id === "server-rejection-shelf");
  check(
    "created row appears with 0 works and editable actions",
    Boolean(createdRow) && /0 works/.test(createdRow.text) && createdRow.editDisabled === false,
    JSON.stringify(createdRow ?? null),
  );

  /* ---- Edit dialog: immutable ID, media/paths/enabled ------------------ */
  await clearSnackbars(page);
  await clickLibraryAction(page, "server-rejection-shelf", "edit");
  await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 6000, "edit dialog opens");
  dialog = await dialogState(page);
  check(
    "Edit dialog prefills the row, disables the immutable ID and offers Enabled",
    /edit library/i.test(dialog.heading) && dialog.idDisabled === true && dialog.id === "server-rejection-shelf"
      && dialog.name === "Server rejection shelf" && dialog.enabled === true && dialog.actionLabels.includes("Save changes"),
    JSON.stringify({ heading: dialog.heading, idDisabled: dialog.idDisabled, enabled: dialog.enabled }),
  );
  const scansBeforeEdit = scanCount(fixture);
  await setInput(page, "#library-name", "Renamed shelf");
  await setSelect(page, "#library-media-type", "book");
  await setInput(page, "#library-paths", "/srv/library/created\n/srv/library/created-2");
  await submitDialog(page);
  await page.waitFor(`!document.getElementById("library-dialog")`, 8000, "edit dialog closes");
  const editedSnack = await waitSnackbar(page, /updated/, "edit snackbar");
  check("edit success notifies and rescans", /scanning/i.test(editedSnack), editedSnack);
  await waitForNode(() => fixture.state.scans.length > scansBeforeEdit, 8000, "rescan after edit");
  const edited = fixture.state.libraries.find((library) => library.id === "server-rejection-shelf");
  check(
    "edit persists name/media/paths and triggers a rescan of the same id",
    edited?.name === "Renamed shelf" && edited?.media_type === "book"
      && edited?.paths.length === 2 && Boolean(edited?.enabled) === true
      && fixture.state.scans.at(-1)?.payload?.library_id === "server-rejection-shelf",
    JSON.stringify({ name: edited?.name, media: edited?.media_type, paths: edited?.paths?.length, enabled: edited?.enabled }),
  );
  await page.waitFor(`document.querySelector('[data-library-id="server-rejection-shelf"]')?.textContent?.includes("Renamed shelf") === true`, 8000, "edited row rendered");
  rows = await libraryRows(page);
  const editedRow = rows.find((row) => row.id === "server-rejection-shelf");
  check(
    "edited row reflects the new name/path count",
    /Renamed shelf/.test(editedRow?.text ?? "") && /2 paths/.test(editedRow?.text ?? ""),
    JSON.stringify(editedRow?.badges ?? null),
  );
  // Wait for the edit rescan + its actionable "scan complete" snackbar to settle before the next notify.
  await waitForNode(async () => (await page.evaluate("window.__luthesca?.shell?.scanState?.().active ?? true")) === false, 10000, "edit rescan settled");

  /* ---- Disabling an existing library must persist without starting a scan. */
  const scansBeforeDisable = scanCount(fixture);
  await clearSnackbars(page);
  await page.waitFor("!document.querySelector('.snackbar .snackbar__message')", 4000, "snackbars cleared").catch(() => {});
  await clickLibraryAction(page, "server-rejection-shelf", "edit");
  await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 6000, "second edit dialog");
  await page.evaluate(`(() => { const box = document.getElementById("library-enabled"); box.checked = false; box.dispatchEvent(new Event("change", { bubbles: true })); return true; })()`);
  await submitDialog(page);
  await page.waitFor(`!document.getElementById("library-dialog")`, 8000, "second edit dialog closes");
  const disabledSnack = await waitSnackbar(page, /updated/, "disable snackbar");
  check("disabling an edited library notifies without claiming a scan", /updated\./i.test(disabledSnack) && !/scanning/i.test(disabledSnack), disabledSnack);
  await waitForNode(() => Boolean(fixture.state.libraries.find((library) => library.id === "server-rejection-shelf")?.enabled) === false, 8000, "library disabled");
  check("disabling persists and does not start a scan", fixture.state.scans.length === scansBeforeDisable, `${fixture.state.scans.length - scansBeforeDisable} scans`);
  await waitForNode(async () => {
    const currentRows = await libraryRows(page);
    return currentRows.find((row) => row.id === "server-rejection-shelf")?.badges?.includes("Disabled") === true;
  }, 8000, "disabled badge rendered");
  rows = await libraryRows(page);
  const disabledRow = rows.find((row) => row.id === "server-rejection-shelf");
  check("disabled row shows the Disabled badge", Boolean(disabledRow) && disabledRow.badges.includes("Disabled"), JSON.stringify(disabledRow?.badges ?? null));

  /* ---- Delete: confirmation warning, cancel, confirm, works_removed ---- */
  await clearSnackbars(page);
  const worksBeforeDelete = fixture.state.works.length;
  await clickLibraryAction(page, "lib-extras", "delete");
  await page.waitFor(`document.getElementById("library-delete-dialog")?.open === true`, 6000, "delete dialog opens");
  const deletion = await page.evaluate(`(() => {
    const dialog = document.getElementById("library-delete-dialog");
    return {
      heading: dialog.querySelector(".dialog__heading")?.textContent?.trim() ?? "",
      warning: dialog.querySelector(".library-delete__warning")?.textContent?.trim() ?? "",
      role: dialog.querySelector(".library-delete__warning")?.getAttribute("role") ?? null,
      labels: Array.from(dialog.querySelectorAll(".dialog__actions button")).map((button) => button.textContent.trim()),
    };
  })()`);
  check(
    "delete confirmation warns about catalogue works + untouched files",
    /delete/i.test(deletion.heading) && /2 works/.test(deletion.warning)
      && /catalogue/i.test(deletion.warning) && /files on disk are not touched/.test(deletion.warning)
      && deletion.role === "alert" && deletion.labels.includes("Cancel"),
    JSON.stringify(deletion),
  );
  await page.evaluate(`[...document.querySelectorAll('#library-delete-dialog .dialog__actions button')].find((button) => button.textContent.trim() === "Cancel")?.click()`);
  await page.waitFor(`!document.getElementById("library-delete-dialog")`, 6000, "delete dialog cancelled");
  check(
    "cancelling the delete dialog keeps the library",
    fixture.state.libraries.some((library) => library.id === "lib-extras"),
  );
  await clickLibraryAction(page, "lib-extras", "delete");
  await page.waitFor(`document.getElementById("library-delete-dialog")?.open === true`, 6000, "delete dialog reopens");
  await page.evaluate(`document.querySelector('#library-delete-dialog [data-library-action="confirm-delete"]')?.click()`);
  await page.waitFor(`!document.getElementById("library-delete-dialog")`, 8000, "delete dialog closes");
  const deleteSnack = await waitSnackbar(page, /deleted/, "delete snackbar");
  check(
    "delete snackbar reports works_removed from the catalogue",
    /2 works removed from the catalogue/.test(deleteSnack),
    deleteSnack,
  );
  check(
    "DELETE removes the runtime library and cascades its works (files untouched contract)",
    !fixture.state.libraries.some((library) => library.id === "lib-extras")
      && fixture.state.works.length === worksBeforeDelete - 2
      && !fixture.state.works.some((work) => work.library_id === "lib-extras"),
    JSON.stringify({ worksBeforeDelete, worksNow: fixture.state.works.length }),
  );
  await page.waitFor(`!document.querySelector('[data-library-id="lib-extras"]')`, 8000, "deleted row removed");

  /* ---- Direct contract probes (Node fetch: no browser console noise) --- */
  const cookieJar = await page.send("Network.getAllCookies", {});
  const sessionCookie = (cookieJar.cookies ?? []).find((cookie) => cookie.name === "luthesca_session");
  const csrf = await page.evaluate("window.__luthesca.api.getCsrfToken()");
  const adminHeaders = {
    cookie: `luthesca_session=${sessionCookie?.value ?? ""}`,
    "x-luthesca-csrf": String(csrf ?? ""),
    "content-type": "application/json",
  };
  const probe = async (method, pathSuffix, payload) => {
    const response = await fetch(`${targetBase}${LIBRARY_API}${pathSuffix}`, {
      method,
      headers: adminHeaders,
      body: payload === undefined ? undefined : JSON.stringify(payload),
    });
    return { status: response.status, body: await response.json().catch(() => null) };
  };
  const duplicate = await probe("POST", "", { id: "lib-manga", name: "Dup", media_type: "manga", paths: ["/srv/library/dup"] });
  check(
    "fixture contract: duplicate id returns 409 library_exists",
    duplicate.status === 409 && duplicate.body?.error?.code === "library_exists",
    `${duplicate.status} ${duplicate.body?.error?.code ?? ""}`,
  );
  const badPath = await probe("POST", "", { id: "probe-bad-path", name: "Bad path", media_type: "book", paths: ["relative/path"] });
  check(
    "fixture contract: relative path returns 400 invalid_library_path",
    badPath.status === 400 && badPath.body?.error?.code === "invalid_library_path",
    `${badPath.status} ${badPath.body?.error?.code ?? ""}`,
  );
  const configuredPatch = await probe("PATCH", "/lib-novels", { name: "Nope" });
  check(
    "fixture contract: env.yaml library PATCH returns 409 configured_library",
    configuredPatch.status === 409 && configuredPatch.body?.error?.code === "configured_library",
    `${configuredPatch.status} ${configuredPatch.body?.error?.code ?? ""}`,
  );
  const configuredDelete = await probe("DELETE", "/lib-novels");
  check(
    "fixture contract: env.yaml library DELETE returns 409 configured_library",
    configuredDelete.status === 409 && configuredDelete.body?.error?.code === "configured_library",
    `${configuredDelete.status} ${configuredDelete.body?.error?.code ?? ""}`,
  );
  const anonymous = await fetch(`${targetBase}${LIBRARY_API}`);
  check("fixture contract: anonymous GET /admin/libraries returns 401", anonymous.status === 401, String(anonymous.status));
  const readerLogin = await fetch(`${targetBase}/api/v1/auth/login`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ username: "newreader", password: "reader-pass-9" }),
  });
  const readerCookie = /luthesca_session=([0-9a-f]{64})/.exec(readerLogin.headers.get("set-cookie") ?? "")?.[1] ?? "";
  const readerList = await fetch(`${targetBase}${LIBRARY_API}`, { headers: { cookie: `luthesca_session=${readerCookie}` } });
  check("fixture contract: non-admin GET /admin/libraries returns 403", readerList.status === 403, String(readerList.status));

  /* ---- Empty state with CTA (fetch stub) ------------------------------- */
  await page.evaluate(`(() => {
    window.__libuiFetch = window.fetch;
    window.fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input?.url ?? "";
      if (url.includes(${JSON.stringify(LIBRARY_API)}) && String(init?.method ?? "GET").toUpperCase() === "GET") {
        return new Response(JSON.stringify({ libraries: [], total: 0 }), { status: 200, headers: { "content-type": "application/json" } });
      }
      return window.__libuiFetch(input, init);
    };
    return true;
  })()`);
  await page.click('[data-admin-tab="system"]');
  await page.click('[data-admin-tab="libraries"]');
  await page.waitFor(`Boolean(document.querySelector("#admin-panel-libraries .empty-state"))`, 8000, "empty state");
  const empty = await page.evaluate(`(() => ({
    title: document.querySelector("#admin-panel-libraries .empty-state__title")?.textContent?.trim() ?? "",
    cta: document.querySelector('#admin-panel-libraries [data-admin-action="add-library-empty"]')?.textContent?.trim() ?? "",
    rows: document.querySelectorAll("#admin-panel-libraries [data-library-id]").length,
  }))()`);
  check(
    "empty state offers the Add library CTA",
    empty.rows === 0 && /no libraries yet/i.test(empty.title) && /add library/i.test(empty.cta),
    JSON.stringify(empty),
  );
  await restoreFetch(page);
  await page.click('[data-admin-tab="system"]');
  await page.click('[data-admin-tab="libraries"]');
  await page.waitFor(`document.querySelectorAll("#admin-panel-libraries [data-library-id]").length >= 3`, 10000, "rows restored");

  /* ---- Theme, responsive + M3 metrics ---------------------------------- */
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(260);
  await ensureTheme(page, "dark");
  const darkTheme = await page.evaluate(`(() => {
    const card = document.querySelector("#admin-panel-libraries .admin-library");
    const add = document.querySelector('[data-admin-action="add-library"]');
    const edit = document.querySelector('[data-library-action="edit"]');
    const outline = getComputedStyle(document.querySelector("#admin-panel-libraries .admin-library")).borderColor;
    const style = getComputedStyle(card);
    return {
      theme: document.documentElement.dataset.theme,
      cardBg: style.backgroundColor,
      outline,
      addHeight: Math.round(add?.getBoundingClientRect().height ?? 0),
      editHeight: Math.round(edit?.getBoundingClientRect().height ?? 0),
      focusRing: getComputedStyle(add, ":focus-visible").outlineWidth,
    };
  })()`);
  check(
    "library rows keep the M3 token surface + ≥40dp visual controls (48dp hit area)",
    darkTheme.cardBg !== "rgba(0, 0, 0, 0)" && darkTheme.addHeight >= 40 && darkTheme.editHeight >= 40,
    JSON.stringify(darkTheme),
  );
  await capture(page, "admin-libraries-desktop-dark", { fullPage: true });
  const desktopOverflow = await overflowReport(page);
  check(
    "zero horizontal overflow — /admin libraries desktop 1440",
    desktopOverflow.overflowing.length === 0 && desktopOverflow.scrollWidth <= desktopOverflow.viewportWidth + 1,
    `${desktopOverflow.viewportWidth}px viewport`,
  );

  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "light"`, 5000, "light theme");
  const lightTheme = await page.evaluate(`(() => {
    const card = document.querySelector("#admin-panel-libraries .admin-library");
    return {
      theme: document.documentElement.dataset.theme,
      cardBg: getComputedStyle(card).backgroundColor,
      surface: getComputedStyle(document.documentElement).getPropertyValue("--md-sys-color-surface").trim(),
    };
  })()`);
  check(
    "library panel repaints in light/dark with token surfaces",
    lightTheme.theme === "light" && lightTheme.cardBg !== darkTheme.cardBg,
    JSON.stringify({ dark: darkTheme.cardBg, light: lightTheme.cardBg }),
  );
  await capture(page, "admin-libraries-desktop-light", { fullPage: true, settleMs: 1750 });
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 5000, "dark theme restored");

  /* ---- Dialogs: screenshots, keyboard/focus trap + restore ------------- */
  await clearSnackbars(page);
  await page.click('[data-admin-action="add-library"]');
  await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 6000, "dialog for evidence");
  await capture(page, "admin-libraries-add-dialog-desktop-dark");
  await setInput(page, "#library-name", "Focus trap shelf");
  await setInput(page, "#library-paths", "relative");
  await submitDialog(page);
  await page.waitFor(`Boolean(document.querySelector('#library-dialog .form-error:not([hidden])'))`, 5000, "validation error evidence");
  await capture(page, "admin-libraries-validation-error-desktop-dark");
  for (let press = 0; press < 8; press += 1) await page.pressKey("Tab");
  const trapped = await page.evaluate(`document.getElementById("library-dialog")?.contains(document.activeElement) === true`);
  check("dialog keeps keyboard focus inside the modal (native focus trap)", trapped === true);
  await page.pressKey("Escape");
  await page.waitFor(`!document.getElementById("library-dialog")`, 5000, "Escape closes dialog");
  const restored = await page.evaluate(`document.activeElement?.dataset?.adminAction ?? document.activeElement?.id ?? null`);
  check("closing the dialog restores focus to the Add library button", restored === "add-library", String(restored));

  await clickLibraryAction(page, "lib-paused", "edit");
  await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 6000, "edit dialog for evidence");
  await capture(page, "admin-libraries-edit-dialog-desktop-dark");
  await page.pressKey("Escape");
  await page.waitFor(`!document.getElementById("library-dialog")`, 5000, "edit dialog closed");
  await clickLibraryAction(page, "lib-paused", "delete");
  await page.waitFor(`document.getElementById("library-delete-dialog")?.open === true`, 6000, "delete dialog for evidence");
  await capture(page, "admin-libraries-delete-confirm-desktop-dark");
  await page.pressKey("Escape");
  await page.waitFor(`!document.getElementById("library-delete-dialog")`, 5000, "delete dialog closed");

  /* ---- Mobile 390: overflow, stacking, dialog width -------------------- */
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await sleep(320);
  const mobile = await page.evaluate(`(() => {
    const panel = document.getElementById("admin-panel-libraries");
    const row = panel.querySelector(".admin-library");
    const actions = panel.querySelector(".admin-library__actions");
    return {
      viewport: window.innerWidth,
      rows: panel.querySelectorAll("[data-library-id]").length,
      actionsWidth: Math.round(actions?.getBoundingClientRect().width ?? 0),
      rowWidth: Math.round(row?.getBoundingClientRect().width ?? 0),
      windowSize: document.documentElement.dataset.windowSize,
    };
  })()`);
  check(
    "admin library list stays compact (rows within the 390px viewport)",
    mobile.windowSize === "compact" && mobile.rows >= 3 && mobile.rowWidth <= mobile.viewport && mobile.actionsWidth > 0,
    JSON.stringify(mobile),
  );
  const mobileOverflow = await overflowReport(page);
  check(
    "zero horizontal overflow — /admin libraries mobile 390",
    mobileOverflow.overflowing.length === 0 && mobileOverflow.scrollWidth <= mobileOverflow.viewportWidth + 1,
    `${mobileOverflow.viewportWidth}px viewport`,
  );
  await capture(page, "admin-libraries-mobile-dark");
  await page.evaluate(`document.querySelector("#admin-panel-libraries .admin-libraries")?.scrollIntoView({ block: "start" })`);
  await sleep(260);
  await capture(page, "admin-libraries-mobile-roots-dark", { resetScroll: false });
  await page.evaluate("window.scrollTo(0, 0)");
  await page.click('[data-admin-action="add-library"]');
  await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 6000, "mobile dialog");
  const mobileDialog = await page.evaluate(`(() => {
    const dialog = document.getElementById("library-dialog");
    const rect = dialog.getBoundingClientRect();
    const input = document.getElementById("library-paths");
    return { width: Math.round(rect.width), viewport: window.innerWidth, inputHeight: Math.round(input.getBoundingClientRect().height), focused: document.activeElement?.id ?? null };
  })()`);
  check(
    "mobile add dialog fits 390px, focuses Name and keeps a ≥56dp paths field",
    mobileDialog.width <= mobileDialog.viewport && mobileDialog.focused === "library-name" && mobileDialog.inputHeight >= 56,
    JSON.stringify(mobileDialog),
  );
  const mobileDialogOverflow = await overflowReport(page);
  check(
    "zero horizontal overflow — mobile add dialog open",
    mobileDialogOverflow.overflowing.length === 0 && mobileDialogOverflow.scrollWidth <= mobileDialogOverflow.viewportWidth + 1,
    `${mobileDialogOverflow.viewportWidth}px viewport`,
  );
  await capture(page, "admin-libraries-add-dialog-mobile-dark");
  await page.pressKey("Escape");
  await page.waitFor(`!document.getElementById("library-dialog")`, 5000, "mobile dialog closed");
  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await sleep(200);

  /* ---- Non-admin UI: the admin route guard has no admin surface -------- */
  await signOut(page);
  await signInAs(page, "newreader", "reader-pass-9");
  await clearSnackbars(page);
  await page.evaluate(`window.__luthesca.navigate("/admin").then(() => true)`);
  await page.waitFor(`location.pathname === "/"`, 12000, "non-admin admin-route redirect");
  await sleep(250);
  const nonAdmin = await page.evaluate(`(() => ({
    path: location.pathname,
    notice: document.querySelector(".snackbar .snackbar__message")?.textContent?.trim() ?? "",
    adminTab: Boolean(document.getElementById("admin-tab-libraries")),
  }))()`);
  check(
    "non-admin UI has no admin route (guard redirects with an explanatory notice)",
    nonAdmin.path === "/" && /Administrator access is required/i.test(nonAdmin.notice) && nonAdmin.adminTab === false,
    JSON.stringify(nonAdmin),
  );
}
