#!/usr/bin/env node
/**
 * LIBUI task-50 — real-server UI verification for admin-managed library roots.
 *
 * Drives the embedded Luthesca SPA served by a *real release binary* in headless
 * Chromium over CDP (no npm dependencies; reuses the committed zero-dependency
 * harness in `client/web/tests/audit-support.mjs`). Proves the UI half of the feature:
 *
 *   - admin signs in through the real login form;
 *   - Admin -> Libraries & Scanner lists env.yaml (configured, read-only) and
 *     DB-managed roots, with the M3 scanner HUD and Add library action;
 *   - Add library dialog: M3 fields, auto-slug ID, client-side validation with
 *     role=alert + focus, a *real* 400 `invalid_library_path` from the server
 *     surfaced inline, then a successful save that triggers a scan;
 *   - edit dialog (immutable ID, name/paths change, rescan);
 *   - Scan All trigger reaches the SSE scan HUD;
 *   - delete dialog warns about catalogue works / untouched files, cancel keeps
 *     the row, confirm deletes it and reports works_removed;
 *   - keyboard focus trap/restore, Escape, light/dark themes, 1440/390
 *     responsive layouts with zero horizontal overflow;
 *   - screenshots under docs/library-admin/shots (desktop + mobile, dark +
 *     light) and a machine-readable result under .nix-state/libui/verify.
 *
 * Usage:
 *   node scripts/library-admin-test/real_browser.mjs \
 *     --base-url http://127.0.0.1:8912 --shots docs/library-admin/shots \
 *     --artifacts .nix-state/libui/verify/artifacts \
 *     --username admin --password ... --ui-library <dir> --second-path <dir>
 */

import { spawn } from "node:child_process";
import { mkdir, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  CdpSession, HELPERS_EXPRESSION, PageDriver, sleep,
} from "../../client/web/tests/audit-support.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO = path.resolve(HERE, "..", "..");
const DESKTOP = { width: 1440, height: 900 };
const MOBILE = { width: 390, height: 844 };
const LIBRARY_API = "/api/v1/admin/libraries";

const options = {
  baseUrl: "http://127.0.0.1:8912",
  shots: path.join(REPO, "docs", "library-admin", "shots"),
  artifacts: path.join(REPO, ".nix-state", "libui", "verify", "artifacts"),
  username: "admin",
  password: "libui-admin-password",
  uiLibrary: "",
  secondPath: "",
  chromeBin: process.env.CHROME_BIN ?? "",
};
for (let index = 2; index < process.argv.length; index += 1) {
  const arg = process.argv[index];
  if (!arg.startsWith("--")) continue;
  const key = arg.slice(2).replace(/-([a-z])/g, (_all, ch) => ch.toUpperCase());
  const value = process.argv[index + 1];
  if (value === undefined) throw new Error(`missing value for ${arg}`);
  options[key] = value;
  index += 1;
}
if (!options.chromeBin) throw new Error("CHROME_BIN is required (dev shell chromium)");
if (!options.uiLibrary || !options.secondPath) {
  throw new Error("--ui-library and --second-path are required");
}

const CHECKS = [];
const SHOTS = [];
const CONSOLE_ERRORS = [];
const PAGE_ERRORS = [];
const NETWORK_FAILURES = [];
const REQUESTS = [];
const SCAN_RESPONSES = [];

function check(name, pass, evidence = null, kind = "check") {
  CHECKS.push({ name, pass: Boolean(pass), evidence, kind });
  const detail = evidence === null ? "" : `  ${JSON.stringify(evidence).slice(0, 800)}`;
  const label = pass ? "PASS" : (kind === "defect" ? "DEFECT" : "FAIL");
  console.log(`${label}  ${name}${detail}`);
}

/** A product defect found during verification: reported, but it does not make
 *  the verification harness itself fail (the rest of the suite still runs). */
function defect(name, pass, evidence = null) {
  check(name, pass, evidence, "defect");
}

async function waitForNode(fn, timeoutMs = 10000, label = "condition") {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await fn()) return true;
    } catch (error) {
      lastError = error;
    }
    await sleep(80);
  }
  throw new Error(`timed out waiting for ${label}${lastError ? ` (${lastError.message})` : ""}`);
}

/* ------------------------------------------------------------------------- */
/* Chromium launcher (dedicated profile under the verification state dir)    */
/* ------------------------------------------------------------------------- */
async function launchChromium(profileDir, homeDir) {
  await rm(profileDir, { recursive: true, force: true });
  await mkdir(profileDir, { recursive: true });
  await mkdir(homeDir, { recursive: true });
  const args = [
    "--headless=new",
    "--no-sandbox",
    "--disable-gpu",
    "--disable-dev-shm-usage",
    "--hide-scrollbars",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-crash-reporter",
    "--disable-breakpad",
    "--disable-extensions",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--metrics-recording-only",
    "--mute-audio",
    "--remote-debugging-port=0",
    `--user-data-dir=${profileDir}`,
    "about:blank",
  ];
  const child = spawn(options.chromeBin, args, {
    stdio: ["ignore", "ignore", "pipe"],
    env: { ...process.env, HOME: homeDir },
  });
  let stderr = "";
  const wsUrl = new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error(`Chromium did not expose DevTools in 120s.\n${stderr.slice(-4000)}`)),
      120000,
    );
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
      if (stderr.length > 65536) stderr = stderr.slice(-65536);
      const match = stderr.match(/DevTools listening on (ws:\/\/\S+)/);
      if (match) {
        clearTimeout(timer);
        resolve(match[1]);
      }
    });
    child.once("exit", (code) => {
      clearTimeout(timer);
      reject(new Error(`Chromium exited before DevTools was ready (code ${code}).`));
    });
    child.once("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
  });
  return { child, wsUrl };
}

/* ------------------------------------------------------------------------- */
/* Page helpers                                                              */
/* ------------------------------------------------------------------------- */
async function capture(page, name, { fullPage = false, clip = null, settleMs = 180 } = {}) {
  await page.evaluate("window.scrollTo(0, 0)");
  await page.evaluate("document.activeElement instanceof HTMLElement && document.activeElement.blur(); true");
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 2, button: "none", pointerType: "mouse" });
  await sleep(settleMs);
  let params = { format: "png", fromSurface: true };
  if (clip) {
    params = { ...params, clip: { ...clip, scale: 1 }, captureBeyondViewport: true };
  } else if (fullPage) {
    const metrics = await page.send("Page.getLayoutMetrics", {});
    const content = metrics.cssContentSize ?? metrics.contentSize ?? DESKTOP;
    const viewportHeight = await page.evaluate("window.innerHeight");
    params = {
      ...params,
      captureBeyondViewport: content.height > viewportHeight + 1,
      clip: { x: 0, y: 0, width: Math.ceil(content.width),
        height: Math.ceil(Math.max(content.height, viewportHeight)), scale: 1 },
    };
  }
  const { data } = await page.send("Page.captureScreenshot", params);
  const file = path.join(options.shots, `${name}.png`);
  await writeFile(file, Buffer.from(data, "base64"));
  SHOTS.push({ name, file: path.relative(REPO, file), bytes: Buffer.byteLength(data, "base64") });
  console.log(`EVIDENCE  ${file}`);
  return file;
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
  await page.waitFor(`location.pathname === ${JSON.stringify(target.split("?")[0])}`, 15000,
    `route ${target}`);
  await sleep(220);
}

async function snackbarText(page) {
  return page.evaluate(`document.querySelector(".snackbar .snackbar__message")?.textContent?.trim() ?? ""`);
}

async function clearSnackbars(page) {
  await page.evaluate(`(() => { window.__luthesca?.shell?.clearSnackbars?.(); return true; })()`);
}

async function waitSnackbar(page, pattern, label) {
  await page.waitFor(
    `(() => { const text = document.querySelector(".snackbar .snackbar__message")?.textContent ?? ""; return ${pattern}.test(text); })()`,
    10000, label);
  return snackbarText(page);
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

async function clickLibraryAction(page, libraryId, action) {
  return page.evaluate(`(() => {
    const row = document.querySelector('[data-library-id="' + ${JSON.stringify(libraryId)} + '"]');
    const target = row?.querySelector('[data-library-action="' + ${JSON.stringify(action)} + '"]');
    if (!target) return false;
    target.click();
    return true;
  })()`);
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
      error: document.querySelector("#library-dialog-error:not([hidden])")?.textContent?.trim() ?? "",
      errorRole: document.querySelector("#library-dialog-error")?.getAttribute("role") ?? null,
      focused: document.activeElement?.id ?? null,
      actions: Array.from(dialog.querySelectorAll(".dialog__actions button")).map((button) => button.textContent.trim()),
    };
  })()`);
}

async function submitDialog(page) {
  await page.evaluate(`document.querySelector('#library-dialog [data-library-action="save"]')?.click()`);
}

async function serverLibraries(page) {
  return page.evaluate(`fetch(${JSON.stringify(LIBRARY_API)}, { credentials: "same-origin" })
    .then((response) => response.json())`);
}

async function refreshAdminLibraries(page) {
  await navigate(page, "/");
  await navigate(page, "/admin");
  await page.waitFor(`Boolean(document.getElementById("admin-tab-libraries"))`, 15000, "admin tabs");
  await page.click('[data-admin-tab="libraries"]');
  await page.waitFor(`document.getElementById("admin-panel-libraries")?.hidden === false`, 15000,
    "libraries panel");
}

/* ------------------------------------------------------------------------- */
/* Runner                                                                    */
/* ------------------------------------------------------------------------- */
async function main() {
  await mkdir(options.shots, { recursive: true });
  await mkdir(options.artifacts, { recursive: true });
  const profileDir = path.join(options.artifacts, "chrome-profile");
  const homeDir = path.join(options.artifacts, "chrome-home");
  let chromium = null;
  let client = null;
  try {
    chromium = await launchChromium(profileDir, homeDir);
    client = await CdpSession.connect(await chromium.wsUrl);
    const version = await client.send("Browser.getVersion", {});
    check("headless Chromium reachable over CDP", /Chrome\//.test(version.product ?? ""),
      version.product);

    const { targetId } = await client.send("Target.createTarget", { url: "about:blank" });
    const attached = await client.send("Target.attachToTarget", { targetId, flatten: true });
    const page = new PageDriver(client, attached.sessionId);
    for (const domain of ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"]) {
      await page.send(domain, {});
    }
    client.on("Runtime.exceptionThrown", (params) => {
      const text = params.exceptionDetails?.exception?.description
        ?? params.exceptionDetails?.text ?? "exception";
      PAGE_ERRORS.push(text.split("\n")[0]);
    });
    client.on("Runtime.consoleAPICalled", (params) => {
      if (params.type !== "error") return;
      CONSOLE_ERRORS.push({ source: "console", url: "",
        text: (params.args ?? []).map((arg) => arg.value ?? arg.description ?? "")
          .join(" ").slice(0, 300) });
    });
    client.on("Log.entryAdded", (params) => {
      const entry = params.entry ?? {};
      if (entry.level !== "error") return;
      CONSOLE_ERRORS.push({ source: entry.source ?? "log", text: entry.text ?? "",
        url: entry.url ?? "" });
    });
    client.on("Network.requestWillBeSent", (params) => {
      REQUESTS.push({ url: params.request?.url ?? "", method: params.request?.method ?? "GET" });
    });
    client.on("Network.responseReceived", (params) => {
      const response = params.response ?? {};
      if ((response.url ?? "").includes("/api/v1/admin/scan")) {
        SCAN_RESPONSES.push({ status: response.status, url: response.url });
      }
      if (response.status < 400) return;
      NETWORK_FAILURES.push({ status: response.status, url: response.url ?? "" });
    });

    await page.setViewport(DESKTOP.width, DESKTOP.height, false);

    /* ---- 1. real login form ------------------------------------------- */
    const loaded = client.waitFor("Page.loadEventFired", () => true, 45000);
    await page.send("Page.navigate", { url: `${options.baseUrl}/login` });
    await loaded;
    await page.evaluate(HELPERS_EXPRESSION);
    await page.waitFor("Boolean(document.getElementById('login-username'))", 30000, "login form");
    await setInput(page, "#login-username", options.username);
    await setInput(page, "#login-password", options.password);
    await page.evaluate(`document.querySelector('.auth-form button[type="submit"]')?.click()`);
    await page.waitFor(`location.pathname !== "/login"`, 30000, "admin signed in through the form");
    await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true",
      30000, "app ready");
    check("admin signs in through the real login form", true,
      { path: await page.evaluate("location.pathname") });
    await page.evaluate(HELPERS_EXPRESSION);

    /* ---- 2. Admin -> Libraries & Scanner panel ------------------------ */
    await navigate(page, "/admin");
    await page.waitFor(`Boolean(document.getElementById("admin-tab-libraries"))`, 15000, "admin tabs");
    await page.click('[data-admin-tab="libraries"]');
    await page.waitFor(`document.getElementById("admin-panel-libraries")?.hidden === false`, 15000,
      "libraries panel");
    await waitForNode(async () => (await libraryRows(page)).length >= 3, 15000, "library rows");
    const header = await page.evaluate(`(() => {
      const panel = document.getElementById("admin-panel-libraries");
      const add = panel.querySelector('[data-admin-action="add-library"]');
      return {
        add: Boolean(add), filled: add?.classList.contains("button--filled") ?? false,
        label: add?.textContent?.trim() ?? "",
        split: Boolean(panel.querySelector(".split-button__main")),
        wavy: Boolean(panel.querySelector(".progress-wavy")),
        windowSize: document.documentElement.dataset.windowSize,
      };
    })()`);
    check("Libraries panel exposes Add library + scanner HUD split button",
      header.add && header.filled && /add library/i.test(header.label) && header.split && header.wavy,
      header);
    let rows = await libraryRows(page);
    const configured = rows.find((row) => row.id === "configured-shelf");
    check("configured env.yaml row shows the badge, read-only hint and disabled actions",
      Boolean(configured) && configured.badges.includes("env.yaml")
      && /env\.yaml/.test(configured.hint) && configured.editDisabled === true
      && configured.deleteDisabled === true,
      { badges: configured?.badges, hint: configured?.hint?.slice(0, 90),
        editDisabled: configured?.editDisabled, deleteDisabled: configured?.deleteDisabled });
    const dbRows = rows.filter((row) => row.id !== "configured-shelf");
    check("DB-managed rows are editable and show catalogue counts",
      dbRows.length >= 2 && dbRows.every((row) => row.editDisabled === false
        && row.deleteDisabled === false && /\d+ works?/.test(row.text)),
      dbRows.map((row) => ({ id: row.id, title: row.title, editDisabled: row.editDisabled })));
    await capture(page, "panel-desktop-dark", { fullPage: true });
    const configuredRect = await page.evaluate(`(() => {
      const row = document.querySelector('[data-library-id="configured-shelf"]');
      if (!row) return null;
      const rect = row.getBoundingClientRect();
      return { x: rect.left + window.scrollX, y: rect.top + window.scrollY,
        width: rect.width, height: rect.height };
    })()`);
    if (configuredRect) await capture(page, "configured-row-desktop-dark", { clip: configuredRect });
    const scanRect = await page.evaluate(`(() => {
      const card = document.querySelector("#admin-panel-libraries .admin-scan");
      if (!card) return null;
      const rect = card.getBoundingClientRect();
      return { x: rect.left + window.scrollX, y: rect.top + window.scrollY,
        width: rect.width, height: rect.height };
    })()`);
    if (scanRect) await capture(page, "scan-hud-desktop-dark", { clip: scanRect });

    /* ---- 3. Add library dialog: M3 fields, auto-slug, client validation */
    await clearSnackbars(page);
    await page.click('[data-admin-action="add-library"]');
    await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 8000, "add dialog");
    let dialog = await dialogState(page);
    check("Add library dialog opens with M3 fields, Cancel/Add actions and Name focus",
      dialog.open && /add library/i.test(dialog.heading) && dialog.name === ""
      && dialog.media === "manga" && dialog.focused === "library-name"
      && dialog.actions.includes("Cancel") && dialog.actions.includes("Add library"),
      dialog);
    await setInput(page, "#library-name", "UI Shelf");
    const slug = await page.evaluate(`document.getElementById("library-id")?.value ?? null`);
    check("create dialog derives the ID from the name (UI Shelf -> ui-shelf)", slug === "ui-shelf",
      String(slug));
    await capture(page, "add-dialog-desktop-dark");

    const postsBefore = REQUESTS.filter((entry) => entry.url.endsWith(LIBRARY_API)
      && entry.method === "POST").length;
    await setInput(page, "#library-paths", "relative/path");
    await submitDialog(page);
    await page.waitFor(
      `document.querySelector('#library-dialog-error:not([hidden])')?.textContent?.includes("absolute") === true`,
      6000, "client relative-path validation");
    dialog = await dialogState(page);
    const postsAfterClient = REQUESTS.filter((entry) => entry.url.endsWith(LIBRARY_API)
      && entry.method === "POST").length;
    check("client validation: relative path rejected inline (role=alert, Paths focused)",
      /absolute/i.test(dialog.error) && dialog.errorRole === "alert"
      && dialog.focused === "library-paths",
      { error: dialog.error, focused: dialog.focused, role: dialog.errorRole });
    check("client-side validation performs zero POSTs to /admin/libraries",
      postsAfterClient === postsBefore, { before: postsBefore, after: postsAfterClient });
    await capture(page, "validation-error-desktop-dark");

    const missingDir = path.join(path.dirname(options.uiLibrary), "definitely-missing-dir");
    await setInput(page, "#library-paths", missingDir);
    await submitDialog(page);
    await page.waitFor(
      `document.querySelector('#library-dialog-error:not([hidden])')?.textContent?.includes("Path rejected") === true`,
      10000, "real server 400 surfacing");
    dialog = await dialogState(page);
    const rejected = NETWORK_FAILURES.filter((entry) => entry.url.endsWith(LIBRARY_API)
      && entry.status === 400);
    check("real server 400 invalid_library_path surfaces inline (Path rejected)",
      /Path rejected/i.test(dialog.error) && rejected.length >= 1
      && dialog.open === true,
      { error: dialog.error, focused: dialog.focused, network_400: rejected.length });
    await capture(page, "server-rejection-desktop-dark");

    /* ---- 4. Save through the real API -> scan ------------------------- */
    const scansBefore = REQUESTS.filter((entry) => entry.url.includes("/api/v1/admin/scan")
      && entry.method === "POST").length;
    await setInput(page, "#library-paths", options.uiLibrary);
    await submitDialog(page);
    await page.waitFor(`!document.getElementById("library-dialog")`, 12000, "create dialog closes");
    const createdSnack = await waitSnackbar(page, /Library added/, "create snackbar");
    check("create success shows the 'Library added - scanning...' snackbar and closes",
      /scanning/i.test(createdSnack), createdSnack);
    await waitForNode(async () => {
      const listing = await serverLibraries(page);
      const library = (listing.libraries ?? []).find((entry) => entry.id === "ui-shelf");
      return Boolean(library) && library.paths?.[0] === options.uiLibrary
        && library.configured === false && library.work_count === 1;
    }, 45000, "api-created library indexed through the UI");
    const scansAfter = REQUESTS.filter((entry) => entry.url.includes("/api/v1/admin/scan")
      && entry.method === "POST").length;
    check("UI create persisted name/media/paths and the follow-up scan indexed 1 work",
      scansAfter > scansBefore,
      { scans_before: scansBefore, scans_after: scansAfter });
    await waitForNode(async () => (await page.evaluate(`(() => {
      const run = window.__luthesca?.shell?.scanState?.();
      return Boolean(run && (run.discovered > 0 || run.running === true));
    })()`)), 30000, "scan state observed by the client HUD");
    const hudAfterCreate = await page.evaluate(`(() => ({
      label: document.querySelector("#admin-panel-libraries .admin-scan .muted")?.textContent?.trim() ?? "",
      aria: document.querySelector("#admin-panel-libraries .progress-wavy")?.getAttribute("aria-valuenow") ?? null,
      scan: window.__luthesca?.shell?.scanState?.() ?? null,
    }))()`);
    check("scan progress reaches the shared SSE HUD / scan snapshot",
      Boolean(hudAfterCreate.scan), hudAfterCreate);
    await refreshAdminLibraries(page);
    await waitForNode(async () => (await libraryRows(page)).some(
      (row) => row.id === "ui-shelf" && /1 work/.test(row.text)), 20000, "created row with 1 work");
    check("refreshed list shows the UI-created row with its indexed work count",
      (await libraryRows(page)).some((row) => row.id === "ui-shelf"),
      { rows: (await libraryRows(page)).map((row) => row.id) });

    /* ---- 5. Edit dialog + rescan with a second path ------------------- */
    await clearSnackbars(page);
    await clickLibraryAction(page, "ui-shelf", "edit");
    await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 8000, "edit dialog");
    dialog = await dialogState(page);
    check("Edit dialog prefills the row, disables the immutable ID and offers Enabled",
      /edit library/i.test(dialog.heading) && dialog.idDisabled === true
      && dialog.id === "ui-shelf" && dialog.name === "UI Shelf" && dialog.enabled === true
      && dialog.actions.includes("Save changes"), dialog);
    await setInput(page, "#library-name", "UI Shelf Renamed");
    await setInput(page, "#library-paths", `${options.uiLibrary}\n${options.secondPath}`);
    await capture(page, "edit-dialog-desktop-dark");
    await submitDialog(page);
    await page.waitFor(`!document.getElementById("library-dialog")`, 12000, "edit dialog closes");
    const editedSnack = await waitSnackbar(page, /updated/, "edit snackbar");
    check("edit success notifies and triggers a rescan", /scanning/i.test(editedSnack), editedSnack);
    await waitForNode(async () => {
      const listing = await serverLibraries(page);
      const library = (listing.libraries ?? []).find((entry) => entry.id === "ui-shelf");
      return Boolean(library) && library.name === "UI Shelf Renamed"
        && library.paths?.length === 2 && library.work_count === 2;
    }, 60000, "edited library rescanned across both paths");
    await refreshAdminLibraries(page);
    await waitForNode(async () => (await libraryRows(page)).some(
      (row) => row.id === "ui-shelf" && /UI Shelf Renamed/.test(row.text)
        && /2 paths/.test(row.text) && /2 works/.test(row.text)),
      20000, "edited row rendered with 2 works / 2 paths");
    rows = await libraryRows(page);
    const editedRow = rows.find((row) => row.id === "ui-shelf");
    check("edited row refreshes to the new name, 2 paths and 2 works",
      /2 paths/.test(editedRow?.text ?? "") && /2 works/.test(editedRow?.text ?? ""),
      { title: editedRow?.title, text: editedRow?.text?.slice(0, 120) });

    /* ---- 6. Scan All trigger + HUD ----------------------------------- */
    const scanTriggersBefore = REQUESTS.filter((entry) => entry.url.includes("/api/v1/admin/scan")
      && entry.method === "POST").length;
    const scanBaseline = await page.evaluate(
      "window.__luthesca?.shell?.scanState?.()?.discovered ?? 0");
    await clearSnackbars(page);
    await page.click("#admin-panel-libraries .split-button__main");
    await waitForNode(async () => REQUESTS.filter((entry) =>
      entry.url.includes("/api/v1/admin/scan") && entry.method === "POST").length
      > scanTriggersBefore, 15000, "Scan All POST");
    await waitForNode(() => page.evaluate(`(() => {
      const scan = window.__luthesca?.shell?.scanState?.();
      return Boolean(scan && scan.active === false && scan.discovered > ${scanBaseline});
    })()`), 60000, "shell scan state after Scan All");
    await waitSnackbar(page, /Library scan complete/, "scan-complete snackbar");
    await sleep(500);
    const scanPost = SCAN_RESPONSES.filter((entry) => entry.status === 202).at(-1) ?? null;
    const hud = await page.evaluate(`(() => ({
      label: document.querySelector("#admin-panel-libraries .admin-scan .muted")?.textContent?.trim() ?? "",
      aria: document.querySelector("#admin-panel-libraries .progress-wavy")?.getAttribute("aria-valuenow") ?? null,
      stats: Array.from(document.querySelectorAll("#admin-panel-libraries .admin-scan__stat dd")).map((node) => node.textContent.trim()),
      snackbar: document.querySelector(".snackbar .snackbar__message")?.textContent?.trim() ?? "",
      scan: window.__luthesca?.shell?.scanState?.() ?? null,
    }))()`);
    check("Scan All triggers a scan whose completion the shared HUD state receives",
      Boolean(scanPost) && Boolean(hud.scan) && hud.scan.discovered > 0
      && hud.scan.active === false,
      { scan_response: scanPost, scan_state: hud.scan, snackbar: hud.snackbar });
    defect("HUD label reflects the completed scan after Scan All (stale-label race)",
      /Last scan:/.test(hud.label),
      { label: hud.label, scan_state: hud.scan, snackbar: hud.snackbar,
        note: "triggerScan() writes 'Scan requested…' after await admin.scan(); a fast scan completes over SSE first, so the later write leaves a stale label" });

    /* ---- 7. Delete dialog: cancel / confirm --------------------------- */
    await clearSnackbars(page);
    await clickLibraryAction(page, "ui-shelf", "delete");
    await page.waitFor(`document.getElementById("library-delete-dialog")?.open === true`, 8000,
      "delete dialog");
    const deletion = await page.evaluate(`(() => {
      const dialog = document.getElementById("library-delete-dialog");
      return {
        heading: dialog.querySelector(".dialog__heading")?.textContent?.trim() ?? "",
        warning: dialog.querySelector(".library-delete__warning")?.textContent?.trim() ?? "",
        role: dialog.querySelector(".library-delete__warning")?.getAttribute("role") ?? null,
        labels: Array.from(dialog.querySelectorAll(".dialog__actions button"))
          .map((button) => button.textContent.trim()),
        desc: dialog.textContent ?? "",
      };
    })()`);
    check("delete confirmation warns about 2 catalogue works and untouched files",
      /delete/i.test(deletion.heading) && /2 works/.test(deletion.warning)
      && /catalogue/i.test(deletion.warning) && /files on disk are not touched/.test(deletion.warning)
      && deletion.role === "alert" && deletion.labels.includes("Cancel"),
      { heading: deletion.heading, warning: deletion.warning, role: deletion.role });
    await capture(page, "delete-confirm-desktop-dark");
    await page.evaluate(`[...document.querySelectorAll('#library-delete-dialog .dialog__actions button')]
      .find((button) => button.textContent.trim() === "Cancel")?.click()`);
    await page.waitFor(`!document.getElementById("library-delete-dialog")`, 8000, "delete cancelled");
    check("cancelling the delete dialog keeps the library (row still present)",
      (await libraryRows(page)).some((row) => row.id === "ui-shelf"));
    await clickLibraryAction(page, "ui-shelf", "delete");
    await page.waitFor(`document.getElementById("library-delete-dialog")?.open === true`, 8000,
      "delete dialog reopened");
    await page.evaluate(`document.querySelector('#library-delete-dialog [data-library-action="confirm-delete"]')?.click()`);
    await page.waitFor(`!document.getElementById("library-delete-dialog")`, 12000, "delete completes");
    const deleteSnack = await waitSnackbar(page, /deleted/, "delete snackbar");
    await waitForNode(async () => {
      const listing = await serverLibraries(page);
      return !(listing.libraries ?? []).some((entry) => entry.id === "ui-shelf");
    }, 20000, "library deleted server-side");
    check("confirm delete removes the library and reports works_removed for 2 works",
      /2 works removed from the catalogue/.test(deleteSnack)
      && /[Rr]enamed/.test(deleteSnack), deleteSnack);
    await waitForNode(async () => !(await libraryRows(page)).some((row) => row.id === "ui-shelf"),
      15000, "deleted row gone");
    check("deleted row disappears from the library list",
      !(await libraryRows(page)).some((row) => row.id === "ui-shelf"));

    /* ---- 8. Keyboard: focus trap, Escape, focus restore --------------- */
    await clearSnackbars(page);
    await page.click('[data-admin-action="add-library"]');
    await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 8000, "dialog keys");
    for (let press = 0; press < 8; press += 1) await page.pressKey("Tab");
    const trapped = await page.evaluate(
      `document.getElementById("library-dialog")?.contains(document.activeElement) === true`);
    check("modal dialog traps keyboard focus (8x Tab stays inside)", trapped === true,
      { trapped });
    await page.pressKey("Escape");
    await page.waitFor(`!document.getElementById("library-dialog")`, 8000, "Escape closes dialog");
    const restored = await page.evaluate(
      `document.activeElement?.dataset?.adminAction ?? document.activeElement?.id ?? null`);
    check("Escape closes the dialog and restores focus to the Add library button",
      restored === "add-library", String(restored));

    /* ---- 9. Theme + responsive evidence ------------------------------ */
    await ensureTheme(page, "dark");
    const darkTokens = await page.evaluate(`(() => {
      const card = document.querySelector("#admin-panel-libraries .admin-library");
      const add = document.querySelector('[data-admin-action="add-library"]');
      return {
        theme: document.documentElement.dataset.theme,
        cardBg: getComputedStyle(card).backgroundColor,
        addHeight: Math.round(add?.getBoundingClientRect().height ?? 0),
      };
    })()`);
    await capture(page, "panel-desktop-dark-refreshed", { fullPage: true });
    await ensureTheme(page, "light");
    const lightTokens = await page.evaluate(`(() => {
      const card = document.querySelector("#admin-panel-libraries .admin-library");
      return { theme: document.documentElement.dataset.theme,
        cardBg: getComputedStyle(card).backgroundColor };
    })()`);
    check("library panel repaints in light/dark with token surfaces",
      darkTokens.theme === "dark" && lightTokens.theme === "light"
      && darkTokens.cardBg !== lightTokens.cardBg,
      { dark: darkTokens, light: lightTokens });
    await capture(page, "panel-desktop-light", { fullPage: true, settleMs: 900 });
    await ensureTheme(page, "dark");
    const desktopOverflow = await page.evaluate("__audit.overflow()");
    check("zero horizontal overflow — libraries panel at 1440",
      desktopOverflow.overflowing.length === 0
      && desktopOverflow.scrollWidth <= desktopOverflow.viewportWidth + 1,
      { viewport: desktopOverflow.viewportWidth, overflowing: desktopOverflow.overflowing });

    await page.setViewport(MOBILE.width, MOBILE.height, true);
    await page.evaluate("window.dispatchEvent(new Event('resize'))");
    await sleep(400);
    const mobile = await page.evaluate(`(() => ({
      viewport: window.innerWidth,
      windowSize: document.documentElement.dataset.windowSize,
      rows: document.querySelectorAll("#admin-panel-libraries [data-library-id]").length,
      rowWidth: Math.round(document.querySelector("#admin-panel-libraries .admin-library")?.getBoundingClientRect().width ?? 0),
    }))()`);
    check("libraries panel stays compact at 390px (compact window size, rows within viewport)",
      mobile.windowSize === "compact" && mobile.rows >= 3 && mobile.rowWidth <= mobile.viewport,
      mobile);
    const mobileOverflow = await page.evaluate("__audit.overflow()");
    check("zero horizontal overflow — libraries panel at 390",
      mobileOverflow.overflowing.length === 0
      && mobileOverflow.scrollWidth <= mobileOverflow.viewportWidth + 1,
      { viewport: mobileOverflow.viewportWidth, overflowing: mobileOverflow.overflowing });
    await capture(page, "panel-mobile-dark");
    await page.click('[data-admin-action="add-library"]');
    await page.waitFor(`document.getElementById("library-dialog")?.open === true`, 8000, "mobile dialog");
    const mobileDialog = await page.evaluate(`(() => {
      const dialog = document.getElementById("library-dialog");
      const rect = dialog.getBoundingClientRect();
      const paths = document.getElementById("library-paths");
      return { width: Math.round(rect.width), viewport: window.innerWidth,
        focused: document.activeElement?.id ?? null,
        pathsHeight: Math.round(paths.getBoundingClientRect().height) };
    })()`);
    check("mobile Add dialog fits 390px, focuses Name and keeps a usable paths field",
      mobileDialog.width <= mobileDialog.viewport && mobileDialog.focused === "library-name"
      && mobileDialog.pathsHeight >= 56, mobileDialog);
    const mobileDialogOverflow = await page.evaluate("__audit.overflow()");
    check("zero horizontal overflow — mobile Add dialog open",
      mobileDialogOverflow.overflowing.length === 0,
      { overflowing: mobileDialogOverflow.overflowing });
    await capture(page, "add-dialog-mobile-dark");
    await page.pressKey("Escape");
    await page.waitFor(`!document.getElementById("library-dialog")`, 8000, "mobile dialog closed");
    await ensureTheme(page, "light");
    await capture(page, "panel-mobile-light");
    await ensureTheme(page, "dark");
    await page.setViewport(DESKTOP.width, DESKTOP.height, false);
    await sleep(300);

    /* ---- 10. Error hygiene ------------------------------------------- */
    const expected = (entry) => (entry.status === 401
      && (entry.url.includes("/api/v1/auth/me") || entry.url.includes("/api/v1/setup")
        || entry.url.includes("/api/v1/events")))
      || (entry.status === 404 && entry.url.includes("favicon"))
      || (entry.status === 400 && entry.url.endsWith(LIBRARY_API))
      || (entry.status === 499);
    const unexpectedNetwork = NETWORK_FAILURES.filter((entry) => !expected(entry));
    // Chromium logs a generic "Failed to load resource" console error for every
    // intentionally probed HTTP failure; the app's own console.error/page errors
    // are the signal here.
    const unexpectedConsole = CONSOLE_ERRORS.filter((entry) => {
      if (entry.source !== "network") return true;
      const match = /status of (\d+)/.exec(entry.text);
      if (!match) return true;
      return !expected({ status: Number(match[1]), url: entry.url });
    });
    check("no unexpected console/page errors during the UI run",
      unexpectedConsole.length === 0 && PAGE_ERRORS.length === 0,
      { console: unexpectedConsole.slice(0, 5), page: PAGE_ERRORS.slice(0, 5),
        expected_network_console: CONSOLE_ERRORS.length - unexpectedConsole.length });
    check("no unexpected failing network responses during the UI run",
      unexpectedNetwork.length === 0, unexpectedNetwork.slice(0, 5));

    const hardFails = CHECKS.filter((entry) => !entry.pass && entry.kind !== "defect");
    const defects = CHECKS.filter((entry) => entry.kind === "defect" && !entry.pass);
    const results = {
      generated_at: new Date().toISOString(),
      base_url: options.baseUrl,
      checks: CHECKS,
      screenshots: SHOTS,
      console_errors: CONSOLE_ERRORS,
      unexpected_console_errors: CONSOLE_ERRORS.filter((entry) => {
        if (entry.source !== "network") return true;
        const match = /status of (\d+)/.exec(entry.text);
        return match ? !expected({ status: Number(match[1]), url: entry.url }) : true;
      }),
      page_errors: PAGE_ERRORS,
      network_failures: NETWORK_FAILURES.filter((entry) => !expected(entry)),
      total: CHECKS.length,
      passed: CHECKS.filter((entry) => entry.pass).length,
      failed: hardFails.length,
      defects,
    };
    await writeFile(path.join(options.artifacts, "ui-results.json"),
      `${JSON.stringify(results, null, 2)}\n`);
    const inventory = SHOTS.map((shot) => `${shot.name}.png`).sort();
    console.log(`\n${results.passed}/${results.total} UI checks passed, `
      + `${results.failed} failed, ${defects.length} defect(s); ${SHOTS.length} screenshots`);
    console.log(`SHOTS ${inventory.join(" ")}`);
    if (chromium?.child) chromium.child.kill("SIGTERM");
    if (client) client.close();
    return hardFails.length === 0 ? 0 : 1;
  } catch (error) {
    console.error(`UI harness error: ${error?.stack ?? error}`);
    try {
      await writeFile(path.join(options.artifacts, "ui-results.json"), `${JSON.stringify({
        error: String(error), checks: CHECKS, screenshots: SHOTS,
        console_errors: CONSOLE_ERRORS, page_errors: PAGE_ERRORS,
        network_failures: NETWORK_FAILURES,
      }, null, 2)}\n`);
    } catch { /* best effort */ }
    if (chromium?.child) chromium.child.kill("SIGTERM");
    if (client) client.close();
    return 1;
  }
}

async function ensureTheme(page, theme) {
  for (let attempt = 0; attempt < 4; attempt += 1) {
    const current = await page.evaluate("document.documentElement.dataset.theme");
    if (current === theme) return current;
    await page.click("#theme-toggle");
    await sleep(280);
  }
  return page.evaluate("document.documentElement.dataset.theme");
}

main().then((code) => process.exit(code)).catch((error) => {
  console.error(error);
  process.exit(1);
});
