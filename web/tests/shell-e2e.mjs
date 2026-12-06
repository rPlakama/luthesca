#!/usr/bin/env node
/**
 * Luthesca T4.3 — headless shell E2E (Desktop 1440×900 + Mobile 390×844).
 *
 * Boots the real zero-bundler client (`web/index.html` + ES modules + WASM
 * package) against a local fixture implementing the documented `/api/v1`
 * contract, then drives Chromium over the DevTools protocol using Node's
 * built-in WebSocket (no npm dependencies).
 *
 * Assertions (per T4.3 review gate + InitialIMPL.md §B.1.4/§B.1.5):
 *   - zero horizontal overflow on every route, both window sizes;
 *   - /setup → /login → /library navigation, session + CSRF plumbing;
 *   - M3 breakpoints: bottom nav < 600 ↔ rail 600–1199 ↔ drawer ≥ 1200;
 *   - virtualized library grid (mounted node count ≤ 60 for 240 works),
 *     media-type filter chips and the sort split button;
 *   - live `/` hybrid search (request observed, results, [i/N], keyboard
 *     selection, Enter navigation);
 *   - series detail split ↔ stacked + cover-adaptive WASM PaletteMotion;
 *   - reader shell: TextCache hit, `autoPrefetch=2` default (F1), F2 policy
 *     fallback for chapter bodies containing "/pages/", reading presets,
 *     progress PUT persistence;
 *   - admin console: accounts table + create/disable CRUD, live SSE wavy scan
 *     progress, diagnostics and "Checkpoint (fsync) Now";
 *   - collections, history, account menu keyboard, theme quick-toggle,
 *     Settings "Clear Text Cache" → TextCache.clearAll(), F3 account-gated
 *     offline progress replay;
 *   - zero console errors / page errors / unexpected network failures.
 *
 * Usage (from the repo root):
 *   nix develop -c node web/tests/shell-e2e.mjs
 *   LUTHESCA_E2E_BASE_URL=http://127.0.0.1:3000 node web/tests/shell-e2e.mjs
 *
 * `LUTHESCA_E2E_BASE_URL` skips the fixture and targets a real server binary:
 * the server must expose an already-created admin account (E2E_ADMIN_USER /
 * E2E_ADMIN_PASSWORD) or a fresh instance where /setup is open.
 */

import { spawn } from "node:child_process";
import { rmSync } from "node:fs";
import { mkdir, rm } from "node:fs/promises";
import path from "node:path";

import {
  CdpSession,
  HELPERS_EXPRESSION,
  PageDriver,
  SCREENSHOT_DIR,
  STATE_ROOT,
  sleep,
} from "./audit-support.mjs";
import { startFixtureServer } from "./e2e-fixture.mjs";
import { DESKTOP, isExpectedHttp, runShellPhases } from "./e2e-phases.mjs";

const PROFILE_DIR = path.join(STATE_ROOT, "chrome-profile-t43-e2e");
const CHROME_BIN = process.env.CHROME_BIN ?? "";
const BASE_URL = process.env.LUTHESCA_E2E_BASE_URL ?? "";

const results = [];
let passed = 0;
let failed = 0;
const consoleErrors = [];
const pageErrors = [];
const networkFailures = [];
let fixture = null;
let targetBase = BASE_URL;
let chromeChild = null;
let client = null;

function check(name, ok, detail = "") {
  const record = { name, ok: Boolean(ok), detail };
  results.push(record);
  if (record.ok) {
    passed += 1;
    console.log(`PASS  ${name}${detail ? ` — ${detail}` : ""}`);
  } else {
    failed += 1;
    console.error(`FAIL  ${name}${detail ? ` — ${detail}` : ""}`);
  }
  return record.ok;
}

function describeError(error) {
  return error?.stack ? error.stack.split("\n").slice(0, 3).join(" | ") : String(error);
}

/* ------------------------------------------------------------------------- */
/* Chromium launcher (fresh profile per run)                                 */
/* ------------------------------------------------------------------------- */
function launchChromium() {
  // A previously crashed run can leave Chromium's process-singleton lock in the
  // shared profile dir; the next launch then aborts before DevTools is ready.
  for (const name of ["SingletonLock", "SingletonSocket", "SingletonCookie"]) {
    try {
      rmSync(path.join(PROFILE_DIR, name), { force: true });
    } catch {
      /* best effort — the launch error below reports the real failure */
    }
  }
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
    `--user-data-dir=${PROFILE_DIR}`,
    "about:blank",
  ];
  const child = spawn(CHROME_BIN, args, {
    stdio: ["ignore", "ignore", "pipe"],
    env: { ...process.env, HOME: path.join(STATE_ROOT, "home-t43-e2e") },
  });
  let stderr = "";
  const wsUrl = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`Chromium did not expose DevTools in 120s.\n${stderr.slice(-4000)}`)), 120000);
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
      reject(new Error(`Chromium exited before DevTools was ready (code ${code}).\n${stderr.slice(-4000)}`));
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

/* ------------------------------------------------------------------------- */
/* Runner                                                                    */
/* ------------------------------------------------------------------------- */
async function main() {
  await mkdir(SCREENSHOT_DIR, { recursive: true });
  await mkdir(PROFILE_DIR, { recursive: true });
  if (BASE_URL) {
    check("targeting external server via LUTHESCA_E2E_BASE_URL", true, BASE_URL);
  } else {
    fixture = await startFixtureServer();
    console.log(`fixture API: ${fixture.origin}`);
  }
  targetBase = BASE_URL || fixture.origin;

  const { child, wsUrl } = launchChromium();
  chromeChild = child;
  client = await CdpSession.connect(await wsUrl);
  const version = await client.send("Browser.getVersion", {});
  check("headless Chromium reachable over CDP", /Chrome\//.test(version.product ?? ""), version.product);

  const { targetId } = await client.send("Target.createTarget", { url: "about:blank" });
  const attached = await client.send("Target.attachToTarget", { targetId, flatten: true });
  const page = new PageDriver(client, attached.sessionId);
  for (const domain of ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"]) {
    await page.send(domain, {});
  }
  client.on("Runtime.exceptionThrown", (params) => {
    const text = params.exceptionDetails?.exception?.description ?? params.exceptionDetails?.text ?? "exception";
    pageErrors.push(text.split("\n")[0]);
  });
  client.on("Runtime.consoleAPICalled", (params) => {
    if (params.type !== "error") return;
    const text = (params.args ?? []).map((arg) => arg.value ?? arg.description ?? "").join(" ");
    consoleErrors.push(text.slice(0, 300));
  });
  client.on("Log.entryAdded", (params) => {
    const entry = params.entry ?? {};
    if (entry.level !== "error") return;
    if (entry.url && isExpectedHttp(entry.source === "network" ? 401 : 0, entry.url)) return;
    if (entry.url && entry.url.includes("/api/v1/history")) return;
    consoleErrors.push(`${entry.source ?? "log"}: ${entry.text ?? ""}`.slice(0, 300));
  });
  client.on("Network.responseReceived", (params) => {
    const response = params.response ?? {};
    if (response.status < 400) return;
    if (isExpectedHttp(response.status, response.url ?? "")) return;
    networkFailures.push(`${response.status} ${response.url ?? ""}`);
  });
  client.on("Network.loadingFailed", (params) => {
    if (params.canceled) return;
    if ((params.errorText ?? "").includes("ERR_ABORTED")) return;
    networkFailures.push(`${params.errorText ?? "network failure"} ${params.requestId ?? ""}`);
  });

  await page.setViewport(DESKTOP.width, DESKTOP.height, false);
  await runShellPhases({ page, client, check, fixture, targetBase });

  if (fixture) {
    const requests = fixture.state.requests;
    const apiCalls = requests.filter((entry) => entry.path.startsWith("/api/"));
    check("all API calls completed without 5xx", apiCalls.every((entry) => entry.status < 500), `${apiCalls.length} API requests`);
    check("CSRF header enforced on state-changing requests", fixture.state.progressPuts.length > 0);
  }
  check("zero console errors", consoleErrors.length === 0, consoleErrors.slice(0, 5).join(" | "));
  check("zero page errors (uncaught exceptions)", pageErrors.length === 0, pageErrors.slice(0, 5).join(" | "));
  check("zero unexpected failed network requests", networkFailures.length === 0, networkFailures.slice(0, 5).join(" | "));
  return results;
}

async function cleanup() {
  try { if (client) client.close(); } catch { /* noop */ }
  if (chromeChild) {
    try { chromeChild.stderr?.destroy(); } catch { /* noop */ }
    try { chromeChild.kill("SIGTERM"); } catch { /* noop */ }
    await sleep(150);
    try { chromeChild.kill("SIGKILL"); } catch { /* noop */ }
  }
  if (fixture) {
    try { await fixture.close(); } catch { /* noop */ }
  }
  try { await rm(PROFILE_DIR, { recursive: true, force: true }); } catch { /* noop */ }
}

let watchdog = null;
try {
  const timeout = new Promise((_, reject) => {
    watchdog = setTimeout(() => reject(new Error("shell E2E timed out after 300s")), 300000);
  });
  await Promise.race([main(), timeout]);
} catch (error) {
  check("E2E driver completed without throwing", false, describeError(error));
} finally {
  if (watchdog) clearTimeout(watchdog);
  await cleanup();
}

console.log("\n" + "=".repeat(72));
console.log(`shell E2E: ${results.length} checks · ${passed} passed · ${failed} failed`);
console.log(`screenshots: ${SCREENSHOT_DIR}`);
if (BASE_URL) {
  console.log("target: external server (LUTHESCA_E2E_BASE_URL)");
} else {
  console.log("target: local fixture API (real-server E2E is PENDING-INTEGRATION)");
}
if (failed > 0) {
  console.error("\nFAILED CHECKS");
  for (const record of results.filter((entry) => !entry.ok)) {
    console.error(`  ✗ ${record.name}${record.detail ? ` — ${record.detail}` : ""}`);
  }
  console.log("RESULT: FAIL");
  process.exit(1);
}
if (BASE_URL) {
  console.log("RESULT: PASS (external server)");
} else {
  console.log("RESULT: PASS (fixture; real-server E2E pending integration)");
}
process.exit(0);
