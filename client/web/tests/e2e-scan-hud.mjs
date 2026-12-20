/**
 * Luthesca T4.3 — scan HUD "how much?" E2E phase (extracted from shell-e2e.mjs).
 *
 * Covers the scan-progress work:
 *   - discovery has no known total: label shows a growing "files found" count,
 *     the bar is indeterminate and exposes no aria-valuenow (aria-valuetext
 *     carries the scan wording), the rail value text is scan-specific;
 *   - extraction knows the total: label shows processed/total (percent), the
 *     bar becomes determinate and drops the indeterminate classes/animation,
 *     aria-valuenow/pct match the math;
 *   - an active scan ticks elapsed time exactly once (no stacked tickers) and
 *     completion hides the HUD with a settled "last scan" state;
 *   - the idle Admin scan card announces "No scan running" instead of a scan.
 *
 * Test-only module; no npm dependencies (Chromium over CDP via audit-support).
 */

import { HELPERS_EXPRESSION, sleep } from "./audit-support.mjs";

const ADMIN_USER = process.env.E2E_ADMIN_USER ?? "admin";
const ADMIN_PASSWORD = process.env.E2E_ADMIN_PASSWORD ?? "luthesca";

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

async function signOut(page) {
  if (await page.evaluate(`location.pathname === "/login"`)) return;
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account")?.matches(":popover-open") === true`, 6000, "account menu");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor(`location.pathname === "/login"`, 12000, "signed out");
  await sleep(160);
}

async function signInAs(page, username, password) {
  await page.waitFor(`Boolean(document.getElementById("login-username"))`, 15000, "login form");
  await setInput(page, "#login-username", username);
  await setInput(page, "#login-password", password);
  await page.evaluate(`document.querySelector('.auth-form button[type="submit"]')?.click()`);
  await page.waitFor(`location.pathname !== "/login"`, 20000, `sign in as ${username}`);
  await sleep(220);
}

async function hardNavigate(page, client, url) {
  const loaded = client.waitFor("Page.loadEventFired", () => true, 30000);
  await page.send("Page.navigate", { url });
  await loaded;
  await page.waitFor("document.readyState === 'complete'", 20000, "document complete after reload");
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "app ready after reload");
  // A full document navigation drops the injected CDP helper shims; re-install
  // them before using page helpers such as click(selector).
  await page.evaluate(HELPERS_EXPRESSION);
  await sleep(200);
}

export async function runScanHudPhase({ page, client, check, targetBase }) {
  /* ---- Ensure an admin session so /admin is reachable ------------------- */
  await signOut(page);
  await page.evaluate(`window.__luthesca.navigate("/login").then(() => true)`);
  await signInAs(page, ADMIN_USER, ADMIN_PASSWORD);

  /* ---- Discovery: unknown total, growing "files found" count ------------ */
  const discovery = await page.evaluate(`(() => {
    const shell = window.__luthesca.shell;
    shell.updateScan("stage_progress", { type: "stage_progress", stage: "discover", processed: 1234, total: 0 });
    const bar = document.getElementById("scan-progress");
    const rail = document.getElementById("scan-progress-rail");
    return {
      visible: !document.getElementById("scan-status").hidden,
      label: document.getElementById("scan-status-label").textContent.trim(),
      indeterminate: bar.classList.contains("progress-linear--indeterminate")
        || bar.classList.contains("progress-wavy--indeterminate"),
      barValueNow: bar.getAttribute("aria-valuenow"),
      barValueText: bar.getAttribute("aria-valuetext"),
      railValueNow: rail.getAttribute("aria-valuenow"),
      railValueText: rail.getAttribute("aria-valuetext"),
    };
  })()`);
  check(
    "discovery HUD shows a growing files-found count while the total is unknown",
    discovery.visible
      && /discovering/i.test(discovery.label)
      && /1,234 files found/.test(discovery.label)
      && discovery.indeterminate
      && discovery.barValueNow === null
      && /discovering|scanning/i.test(discovery.barValueText ?? ""),
    JSON.stringify(discovery),
  );
  check(
    "discovery rail announces scanning text and no fabricated percentage",
    discovery.railValueNow === null && /scanning/i.test(discovery.railValueText ?? ""),
    JSON.stringify({ now: discovery.railValueNow, text: discovery.railValueText }),
  );

  /* ---- Extraction: known total, determinate bar and percent math -------- */
  const extraction = await page.evaluate(`(() => {
    const shell = window.__luthesca.shell;
    shell.updateScan("stage_progress", { type: "stage_progress", stage: "extract", processed: 256, total: 905 });
    const bar = document.getElementById("scan-progress");
    const rail = document.getElementById("scan-progress-rail");
    return {
      label: document.getElementById("scan-status-label").textContent.trim(),
      barIndeterminate: bar.classList.contains("progress-linear--indeterminate")
        || bar.classList.contains("progress-wavy--indeterminate")
        || bar.classList.contains("progress-circular--indeterminate"),
      barValueNow: bar.getAttribute("aria-valuenow"),
      barValueText: bar.getAttribute("aria-valuetext"),
      railValueNow: rail.getAttribute("aria-valuenow"),
      progressVar: bar.style.getPropertyValue("--progress"),
    };
  })()`);
  check(
    "extraction HUD shows processed/total (percent) once the total is known",
    /extracting covers/i.test(extraction.label)
      && /256\/905 \(28%\)/.test(extraction.label)
      && extraction.barValueNow === "28"
      && extraction.railValueNow === "28",
    JSON.stringify(extraction),
  );
  check(
    "determinate extraction bar drops the indeterminate classes and keeps the percentage",
    !extraction.barIndeterminate
      && /^28%$/.test(extraction.barValueText ?? "")
      && Math.round(Number(extraction.progressVar)) === 28,
    JSON.stringify({ indeterminate: extraction.barIndeterminate, text: extraction.barValueText, progress: extraction.progressVar }),
  );

  /* ---- One ticker only, then completion hides the HUD ------------------- */
  const started = await page.evaluate(`(() => {
    const shell = window.__luthesca.shell;
    shell.updateScan("scan_started", { type: "scan_started", roots: 1 });
    return document.getElementById("scan-status-label").textContent.trim();
  })()`);
  await sleep(1300);
  const afterTick = await page.evaluate(`document.getElementById("scan-status-label").textContent.trim()`);
  check(
    "active scan ticks elapsed time exactly once",
    started !== afterTick && /(\d+s|\d+m \d+s)$/.test(afterTick),
    JSON.stringify({ started, afterTick }),
  );
  const completed = await page.evaluate(`(() => {
    const shell = window.__luthesca.shell;
    shell.updateScan("scan_completed", { type: "scan_completed", discovered: 905, changed: 250, warnings: 0, duration_ms: 151000 });
    return {
      active: shell.scanState().active,
      hidden: document.getElementById("scan-status").hidden,
      label: document.getElementById("scan-status-label").textContent.trim(),
    };
  })()`);
  await sleep(1200);
  const completedLater = await page.evaluate(`document.getElementById("scan-status-label").textContent.trim()`);
  check(
    "completed scan hides the HUD and stops the ticker",
    completed.active === false && completed.hidden && completed.label === completedLater && !/scanning/i.test(completed.label),
    JSON.stringify({ ...completed, later: completedLater }),
  );

  /* ---- Fresh boot: idle Admin scan card must not announce a scan -------- */
  await hardNavigate(page, client, `${targetBase}/admin`);
  await page.click("#admin-tab-libraries");
  await page.waitFor(`Boolean(document.getElementById("admin-panel-libraries"))`, 15000, "admin libraries panel");
  await sleep(250);
  const idle = await page.evaluate(`(() => {
    const card = document.querySelector(".admin-scan");
    const bar = card?.querySelector('[role="progressbar"]');
    return {
      label: card?.querySelector("p.muted")?.textContent?.trim() ?? "",
      valueText: bar?.getAttribute("aria-valuetext") ?? "",
      valueNow: bar?.getAttribute("aria-valuenow"),
    };
  })()`);
  check(
    "idle admin HUD says no scan is running (no scanning aria text)",
    /idle|no scan running/i.test(idle.label) && !/scanning/i.test(idle.valueText) && idle.valueNow === null,
    JSON.stringify(idle),
  );
}
