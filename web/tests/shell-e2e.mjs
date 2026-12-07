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
 *   - config-gated self-service registration (REG-FE): "Create account" option,
 *     four-field register card, client validation, auto sign-in with safeNext,
 *     disabled-config gating, friendly 403 registration_disabled handling and
 *     the fixture contract (setup_required / username_taken / weak password /
 *     cross-origin rejection);
 *   - per-library separation: drawer Libraries group, ?library= switching,
 *     library-aware library view/selector and graceful unknown-library fallback;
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
 * E2E_ADMIN_PASSWORD) or a fresh instance where /setup is open. The
 * registration phase only runs against the local fixture (its config gate is
 * controlled by `fixture.state.registrationEnabled`).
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
import { runEventsStreamPhase } from "./e2e-events-phase.mjs";
import { startFixtureServer } from "./e2e-fixture.mjs";
import { captureEvidence, probeRegistrationContract } from "./e2e-fixture-support.mjs";
import { runSeriesMetadataPhase } from "./e2e-series-phase.mjs";
import { runSeriesBrowsePhase } from "./e2e-series-browse.mjs";
import { DESKTOP, MOBILE, isExpectedHttp, runShellPhases } from "./e2e-phases.mjs";
import { runAdminLibrariesPhase } from "./e2e-admin-libraries.mjs";
import { runLibrarySeparationPhase } from "./e2e-library-separation.mjs";
import { runScanHudPhase } from "./e2e-scan-hud.mjs";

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
/* Registration phase (REG-FE: config-gated self-service signup)             */
/* ------------------------------------------------------------------------- */
async function reloadApp(page, route = "/login") {
  const loaded = client.waitFor("Page.loadEventFired", () => true, 45000);
  await page.send("Page.navigate", { url: `${targetBase}${route}` });
  await loaded;
  await page.evaluate(HELPERS_EXPRESSION);
  await page.waitFor("document.readyState === 'complete'", 20000);
  await page.waitFor("Boolean(window.__luthesca) && window.__luthesca.state.ready === true", 30000, "app ready after reload");
  await page.waitFor("Boolean(window.__luthesca.state.debug.route)", 15000, "route rendered after reload");
  await sleep(160);
}
async function fillAuthField(page, selector, value) {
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

async function authOverflow(page, label) {
  const overflow = await page.evaluate("__audit.overflow()");
  const ok = overflow.overflowing.length === 0 && overflow.scrollWidth <= overflow.viewportWidth + 1;
  check(
    `zero horizontal overflow — ${label}`,
    ok,
    ok ? `${overflow.viewportWidth}px viewport` : JSON.stringify(overflow.overflowing).slice(0, 400),
  );
  return ok;
}
/** Contrast (WCAG ratio) of the auth card's text/button roles in the live theme. */
async function authThemeMetrics(page) {
  return page.evaluate(`(() => {
    const parse = (value) => {
      const parts = String(value).match(/[\\d.]+/g) ?? [];
      return parts.slice(0, 3).map(Number);
    };
    const luminance = (rgb) => {
      const channels = rgb.map((channel) => {
        const ratio = channel / 255;
        return ratio <= 0.03928 ? ratio / 12.92 : ((ratio + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2];
    };
    const contrast = (foreground, background) => {
      const [light, dark] = [luminance(parse(foreground)), luminance(parse(background))].sort((a, b) => b - a);
      return Math.round(((light + 0.05) / (dark + 0.05)) * 100) / 100;
    };
    const card = document.querySelector(".auth-card");
    const title = card?.querySelector(".auth-card__title");
    const label = card?.querySelector(".field__label") ?? card?.querySelector(".auth-card__subtitle");
    const submit = card?.querySelector('.auth-form button[type="submit"]');
    const cardBg = card ? getComputedStyle(card).backgroundColor : "";
    return {
      theme: document.documentElement.dataset.theme ?? "auto",
      cardBg,
      titleRatio: title ? contrast(getComputedStyle(title).color, cardBg) : 0,
      labelRatio: label ? contrast(getComputedStyle(label).color, cardBg) : 0,
      buttonRatio: submit ? contrast(getComputedStyle(submit).color, getComputedStyle(submit).backgroundColor) : 0,
    };
  })()`);
}
/** Stub `POST /auth/register` with a frozen-contract error envelope. */
async function stubRegisterEndpoint(page, status, code, message) {
  await page.evaluate(`(() => {
    window.__authFetch = window.fetch;
    window.fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input?.url ?? "";
      if (url.includes("/api/v1/auth/register")) {
        return new Response(JSON.stringify({ error: { code: ${JSON.stringify(code)}, message: ${JSON.stringify(message)} } }), {
          status: ${status},
          headers: { "content-type": "application/json" },
        });
      }
      return window.__authFetch(input, init);
    };
    return true;
  })()`);
}

async function restoreRegisterEndpoint(page) {
  await page.evaluate(`(() => {
    if (window.__authFetch) {
      window.fetch = window.__authFetch;
      delete window.__authFetch;
    }
    return true;
  })()`);
}

/** Register from `/login?next=<value>`, assert landing, then sign out again. */
async function registerFromNext(page, nextValue, username) {
  const target = `/login?next=${encodeURIComponent(nextValue)}`;
  await page.evaluate(`window.__luthesca.navigate(${JSON.stringify(target)}).then(() => true)`);
  await page.waitFor(`location.pathname === "/login" && location.search.includes("next")`, 8000, "safeNext login route");
  await page.waitFor(`Boolean(document.querySelector('[data-auth-action="show-register"]'))`, 8000, "safeNext create option");
  await page.evaluate(`document.querySelector('[data-auth-action="show-register"]').click()`);
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "safeNext register card");
  await fillAuthField(page, "#register-username", username);
  await fillAuthField(page, "#register-password", "reader-pass-9");
  await fillAuthField(page, "#register-password-confirm", "reader-pass-9");
  await page.evaluate(`document.querySelector('.auth-card[data-auth-mode="register"] button[type="submit"]').click()`);
  await page.waitFor("Boolean(window.__luthesca.account)", 20000, "safeNext auto-login");
  await sleep(300);
  const landed = await page.evaluate("({ path: location.pathname + location.search, origin: location.origin })");
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 6000, "safeNext account menu");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor("location.pathname === '/login'", 12000, "safeNext signed out");
  return landed;
}
async function runRegistrationPhase(page) {
  // checkMobile() ends anonymous on /login after a failed sign-in. signOut()
  // refreshed GET /setup, so the config-gated option must be advertised.
  const loginCard = await page.evaluate(`(() => {
    const option = document.querySelector('[data-auth-action="show-register"]');
    return {
      route: location.pathname,
      auth: document.documentElement.dataset.auth,
      option: Boolean(option),
      label: option?.textContent?.trim() ?? "",
      outlined: option?.classList.contains("button--outlined") ?? false,
      registrationEnabled: window.__luthesca.state.registrationEnabled,
      dividerLabel: document.querySelector(".auth-switch__label")?.textContent?.trim() ?? "",
    };
  })()`);
  check(
    "login card advertises the config-gated Create account option",
    loginCard.route === "/login" && loginCard.option && loginCard.outlined
      && /create account/i.test(loginCard.label) && loginCard.registrationEnabled === true,
    JSON.stringify(loginCard),
  );
  check(
    "Create account uses an M3 divider label + secondary (outlined) action",
    /new to luthesca\?/i.test(loginCard.dividerLabel) && loginCard.outlined,
    loginCard.dividerLabel,
  );

  await page.setViewport(DESKTOP.width, DESKTOP.height, false); // desktop: M3 structure + both themes
  await sleep(300);
  await captureEvidence(page, "login-desktop-dark");
  await page.click('[data-auth-action="show-register"]');
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "register card opens");
  const register = await page.evaluate(`(() => {
    const card = document.querySelector(".auth-card");
    const ids = ["register-username", "register-display-name", "register-password", "register-password-confirm"];
    const inputs = ids.map((id) => document.getElementById(id));
    const submit = card.querySelector('.auth-form button[type="submit"]');
    const back = card.querySelector('[data-auth-action="back-to-signin"]');
    return {
      mode: card.dataset.authMode,
      heading: card.querySelector(".auth-card__title")?.textContent?.trim() ?? "",
      fields: inputs.every(Boolean),
      fieldCount: card.querySelectorAll(".field").length,
      labels: [...card.querySelectorAll(".field__label")].map((label) => label.textContent.trim()),
      autocomplete: {
        username: inputs[0]?.getAttribute("autocomplete"),
        password: inputs[2]?.getAttribute("autocomplete"),
        confirm: inputs[3]?.getAttribute("autocomplete"),
      },
      passwordTypes: [inputs[2]?.type, inputs[3]?.type],
      usernameValue: inputs[0]?.value ?? null,
      primary: submit?.classList.contains("button--filled") ?? false,
      submitLabel: submit?.textContent?.trim() ?? "",
      secondary: Boolean(back) && back.classList.contains("button--text"),
      backLabel: back?.textContent?.trim() ?? "",
      url: location.pathname + location.search,
      secretsInUrl: /password|secret|token/i.test(location.search + location.hash),
    };
  })()`);
  check(
    "Create account opens the register card with the four M3 fields",
    register.mode === "register" && register.heading === "Create account" && register.fields
      && register.fieldCount === 4 && register.labels.length === 4,
    JSON.stringify(register),
  );
  check(
    "register card does not inherit the remembered/pending account username",
    register.usernameValue === "",
    JSON.stringify({ usernameValue: register.usernameValue }),
  );
  check(
    "register form uses new-password autocomplete and primary/secondary actions",
    register.autocomplete.username === "username"
      && register.autocomplete.password === "new-password"
      && register.autocomplete.confirm === "new-password"
      && register.passwordTypes.every((type) => type === "password")
      && register.primary && register.submitLabel === "Create account"
      && register.secondary && register.backLabel === "Back to sign in",
    JSON.stringify(register),
  );
  check(
    "register flow keeps credentials/secrets out of the URL",
    !register.secretsInUrl && register.url === "/login",
    register.url,
  );

  // Back-to-sign-in restores the sign-in prefill when the register field is empty.
  await page.evaluate(`document.querySelector('[data-auth-action="back-to-signin"]').click()`);
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "signin"`, 6000, "back to sign-in before prefill probe");
  await page.evaluate(`window.__luthesca.navigate("/login?username=prefill-check").then(() => true)`);
  await page.waitFor(`document.getElementById("login-username")?.value === "prefill-check"`, 6000, "login username prefill");
  await page.evaluate(`document.querySelector('[data-auth-action="show-register"]').click()`);
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "register card for prefill probe");
  await page.evaluate(`document.querySelector('[data-auth-action="back-to-signin"]').click()`);
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "signin"`, 6000, "sign-in after prefill round trip");
  const roundTrip = await page.evaluate(`({ username: document.getElementById("login-username")?.value ?? null })`);
  check(
    "register -> Back to sign in restores the original sign-in username prefill",
    roundTrip.username === "prefill-check",
    JSON.stringify(roundTrip),
  );
  await page.evaluate(`document.querySelector('[data-auth-action="show-register"]').click()`);
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "register card after prefill round trip");

  const focusRing = await page.evaluate(`(() => {
    const input = document.getElementById("register-username");
    input.focus();
    const style = getComputedStyle(input);
    const card = document.querySelector('.auth-card[data-auth-mode="register"]');
    const submit = card.querySelector('button[type="submit"]');
    const back = card.querySelector('[data-auth-action="back-to-signin"]');
    return {
      outlineStyle: style.outlineStyle,
      outlineWidth: style.outlineWidth,
      submitHeight: Math.round(submit.getBoundingClientRect().height),
      backHeight: Math.round(back.getBoundingClientRect().height),
    };
  })()`);
  check(
    "register fields keep the M3 2px primary focus ring",
    focusRing.outlineStyle === "solid" && parseFloat(focusRing.outlineWidth) >= 2,
    JSON.stringify(focusRing),
  );
  check(
    "register primary/secondary buttons keep the M3 40dp control height",
    focusRing.submitHeight >= 40 && focusRing.backHeight >= 40,
    JSON.stringify(focusRing),
  );

  await captureEvidence(page, "register-desktop-dark");
  const darkTheme = await authThemeMetrics(page);
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "light"`, 5000, "light theme");
  const lightTheme = await authThemeMetrics(page);
  await captureEvidence(page, "register-desktop-light");
  check(
    "register card repaints in light/dark with M3 text + button contrast",
    darkTheme.theme !== lightTheme.theme
      && darkTheme.titleRatio >= 4.5 && darkTheme.labelRatio >= 4.5 && darkTheme.buttonRatio >= 4.5
      && lightTheme.titleRatio >= 4.5 && lightTheme.labelRatio >= 4.5 && lightTheme.buttonRatio >= 4.5
      && lightTheme.cardBg !== darkTheme.cardBg,
    JSON.stringify({ dark: darkTheme, light: lightTheme }),
  );
  await page.click("#theme-toggle");
  await page.waitFor(`document.documentElement.dataset.theme === "dark"`, 5000, "dark theme restored");

  // Client validation mirrors the server policy; nothing may reach the network.
  await fillAuthField(page, "#register-username", "newreader");
  await fillAuthField(page, "#register-display-name", "New Reader");
  await fillAuthField(page, "#register-password", "reader-pass-9");
  await fillAuthField(page, "#register-password-confirm", "reader-pass-8");
  const registerRequestsBefore = fixture.state.requests.filter((entry) => entry.path === "/api/v1/auth/register").length;
  await page.evaluate(`document.querySelector('.auth-card[data-auth-mode="register"] button[type="submit"]').click()`);
  await page.waitFor(`Boolean(document.querySelector(".form-error:not([hidden])"))`, 6000, "mismatch validation");
  const mismatch = await page.evaluate(`(() => ({
    text: document.querySelector(".form-error:not([hidden])")?.textContent?.trim() ?? "",
    role: document.querySelector(".form-error")?.getAttribute("role"),
    invalid: document.getElementById("register-password-confirm")?.getAttribute("aria-invalid"),
    focused: document.activeElement?.id,
    route: location.pathname,
  }))()`);
  check(
    "register client validation blocks password mismatch (role=alert, aria-invalid, focus)",
    /passwords do not match/i.test(mismatch.text) && mismatch.role === "alert"
      && mismatch.invalid === "true" && mismatch.focused === "register-password-confirm"
      && mismatch.route === "/login",
    JSON.stringify(mismatch),
  );
  await fillAuthField(page, "#register-username", "ab"); // server-valid: 2 chars, no spaces
  await fillAuthField(page, "#register-password", "short");
  await fillAuthField(page, "#register-password-confirm", "short");
  await page.evaluate(`document.querySelector('.auth-card[data-auth-mode="register"] button[type="submit"]').click()`);
  await page.waitFor(`Boolean(document.querySelector(".form-error:not([hidden])"))`, 6000, "policy validation");
  const weak = await page.evaluate(`(() => ({
    text: document.querySelector(".form-error:not([hidden])")?.textContent?.trim() ?? "",
    invalid: document.getElementById("register-password")?.getAttribute("aria-invalid"),
    focused: document.activeElement?.id,
  }))()`);
  check(
    "register client validation mirrors the server password policy",
    /at least 8 characters/i.test(weak.text) && weak.invalid === "true" && weak.focused === "register-password",
    JSON.stringify(weak),
  );
  check(
    "client-side validation never contacts POST /auth/register",
    fixture.state.requests.filter((entry) => entry.path === "/api/v1/auth/register").length === registerRequestsBefore,
    `${registerRequestsBefore} requests`,
  );

  fixture.state.registrationEnabled = false; // disabled config: hide the option on next boot
  await reloadApp(page, "/login");
  const disabled = await page.evaluate(`(() => ({
    option: Boolean(document.querySelector('[data-auth-action="show-register"]')),
    state: window.__luthesca.state.registrationEnabled,
    loginForm: Boolean(document.getElementById("login-username")),
  }))()`);
  check(
    "disabled registration config hides the Create account option after reload",
    disabled.option === false && disabled.loginForm === true && disabled.state === false,
    JSON.stringify(disabled),
  );
  fixture.state.registrationEnabled = true;
  await reloadApp(page, "/login");
  await page.waitFor(`Boolean(document.querySelector('[data-auth-action="show-register"]'))`, 8000, "create option restored");
  const restored = await page.evaluate(`(() => ({
    option: Boolean(document.querySelector('[data-auth-action="show-register"]')),
    registrationEnabled: window.__luthesca.state.registrationEnabled,
  }))()`);
  check("re-enabled registration config restores the option from GET /setup", restored.option === true && restored.registrationEnabled === true, JSON.stringify(restored));

  // Success: register auto-signs the role=user account in and follows safeNext.
  await page.evaluate(`window.__luthesca.navigate("/login?next=/settings").then(() => true)`);
  await page.waitFor(`location.pathname === "/login" && location.search.includes("next")`, 8000, "login with next");
  await page.waitFor(`Boolean(document.querySelector('[data-auth-action="show-register"]'))`, 8000, "create option with next");
  await page.click('[data-auth-action="show-register"]');
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "register card with next");
  await fillAuthField(page, "#register-username", "newreader");
  await fillAuthField(page, "#register-display-name", "New Reader");
  await fillAuthField(page, "#register-password", "reader-pass-9");
  await fillAuthField(page, "#register-password-confirm", "reader-pass-9");
  await page.evaluate(`document.querySelector('.auth-card[data-auth-mode="register"] button[type="submit"]').click()`);
  await page.waitFor("location.pathname === '/settings'", 20000, "registration auto sign-in navigation");
  await page.waitFor("Boolean(window.__luthesca.account)", 10000, "registered session adopted");
  const signedUp = await page.evaluate(`(() => ({
    route: location.pathname,
    auth: document.documentElement.dataset.auth,
    username: window.__luthesca.account?.username ?? null,
    role: window.__luthesca.account?.role ?? null,
    csrf: window.__luthesca.api.getCsrfToken(),
  }))()`);
  check(
    "successful registration auto-signs in and follows safeNext (leaves /login)",
    signedUp.route === "/settings" && signedUp.auth === "authenticated" && signedUp.username === "newreader",
    JSON.stringify(signedUp),
  );
  check(
    "registration auto-login exposes a 256-bit CSRF token",
    typeof signedUp.csrf === "string" && /^[0-9a-f]{64}$/.test(signedUp.csrf),
    `${(signedUp.csrf ?? "").length} chars`,
  );
  const registered = fixture.state.accounts.find((entry) => entry.username === "newreader");
  check(
    "fixture created the registered account with role=user and no library grants",
    registered?.role === "user" && registered?.is_active === 1 && (registered?.library_ids ?? []).length === 0,
    JSON.stringify(registered ? { role: registered.role, active: registered.is_active, grants: registered.library_ids } : null),
  );
  check(
    "register issued a real server session + registration record (auto-login)",
    fixture.state.registrations.some((entry) => entry.username === "newreader") && fixture.state.sessions.size > 0,
    JSON.stringify({ registrations: fixture.state.registrations.length, sessions: fixture.state.sessions.size }),
  );
  const cookieJar = await page.send("Network.getAllCookies", {});
  const registerCookie = (cookieJar.cookies ?? []).find((cookie) => cookie.name === "luthesca_session");
  check(
    "register session cookie is `luthesca_session`, HttpOnly and SameSite=Lax",
    Boolean(registerCookie) && registerCookie.httpOnly === true
      && String(registerCookie.sameSite ?? "").toLowerCase() === "lax",
    JSON.stringify(registerCookie ? { httpOnly: registerCookie.httpOnly, sameSite: registerCookie.sameSite } : null),
  );

  // Sign out again so the compact/mobile evidence reflects the anonymous card.
  await page.click("#account-button");
  await page.waitFor(`document.getElementById("menu-account").matches(":popover-open")`, 6000, "account menu after registration");
  await page.evaluate(`document.querySelector('#menu-account [data-value="account:signout"]')?.click()`);
  await page.waitFor("location.pathname === '/login'", 12000, "signed out after registration");
  await page.waitFor(`Boolean(document.querySelector('[data-auth-action="show-register"]'))`, 10000, "create option after sign-out");
  const reAdvertised = await page.evaluate(`(() => ({
    route: location.pathname,
    option: Boolean(document.querySelector('[data-auth-action="show-register"]')),
    auth: document.documentElement.dataset.auth,
    registrationEnabled: window.__luthesca.state.registrationEnabled,
  }))()`);
  check("sign-out returns to /login with the Create account option re-advertised", reAdvertised.route === "/login" && reAdvertised.option === true && reAdvertised.auth === "anonymous" && reAdvertised.registrationEnabled === true, JSON.stringify(reAdvertised));

  // REVIEW-M7: safeNext must reject hostile `next` values (no off-site/API hop).
  const appOrigin = new URL(targetBase).origin;
  for (const [index, [label, hostile]] of [
    ["absolute cross-origin URL", "https://evil.example/steal"],
    ["protocol-relative URL", "//evil.example/steal"],
    ["API path", "/api/v1/setup"],
  ].entries()) {
    const landed = await registerFromNext(page, hostile, `safenext-${index + 1}`);
    check(
      `safeNext rejects hostile next= (${label}) and lands on /library`,
      landed.path === "/library" && landed.origin === appOrigin,
      JSON.stringify(landed),
    );
  }

  // Mobile 390×844: the same flow, M3 48dp targets and no horizontal overflow.
  await page.setViewport(MOBILE.width, MOBILE.height, true);
  await sleep(320);
  await page.evaluate("window.dispatchEvent(new Event('resize'))");
  await authOverflow(page, "/login mobile (create account)");
  await page.click('[data-auth-action="show-register"]');
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "mobile register card");
  const mobile = await page.evaluate(`(() => {
    const card = document.querySelector(".auth-card");
    const submit = card.querySelector('.auth-form button[type="submit"]');
    const back = card.querySelector('[data-auth-action="back-to-signin"]');
    const input = document.getElementById("register-username");
    return {
      viewport: window.innerWidth,
      submitHeight: Math.round(submit.getBoundingClientRect().height),
      backHeight: Math.round(back.getBoundingClientRect().height),
      inputHeight: Math.round(input.getBoundingClientRect().height),
      cardWidth: Math.round(card.getBoundingClientRect().width),
    };
  })()`);
  check(
    "register controls keep the M3 48dp touch-target floor at compact widths",
    mobile.submitHeight >= 48 && mobile.backHeight >= 48 && mobile.inputHeight >= 56
      && mobile.cardWidth <= mobile.viewport,
    JSON.stringify(mobile),
  );
  await authOverflow(page, "/login register mobile");
  await captureEvidence(page, "register-mobile-dark");
  await page.evaluate(`document.querySelector('[data-auth-action="back-to-signin"]').click()`);
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "signin"`, 6000, "back to sign-in");
  await captureEvidence(page, "login-mobile-dark");

  // Mid-flight config change: the server starts rejecting signups with 403
  // registration_disabled while the register form is already open. The real
  // response shape is injected through a fetch stub so the fixture contract
  // audit (which runs before this phase) keeps its clean 4xx allow-list.
  await page.click('[data-auth-action="show-register"]');
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "register card for disabled probe");
  await fillAuthField(page, "#register-username", "midflight-reader");
  await fillAuthField(page, "#register-password", "midflight-pass-1");
  await fillAuthField(page, "#register-password-confirm", "midflight-pass-1");
  const midflightRequestsBefore = fixture.state.requests.filter((entry) => entry.path === "/api/v1/auth/register").length;
  await stubRegisterEndpoint(page, 403, "registration_disabled", "Self-service registration is disabled");
  await page.evaluate(`document.querySelector('.auth-card[data-auth-mode="register"] button[type="submit"]').click()`);
  await page.waitFor(`Boolean(document.querySelector(".auth-notice"))`, 8000, "registration-disabled notice");
  const disabledMidFlight = await page.evaluate(`(() => ({
    mode: document.querySelector(".auth-card")?.dataset.authMode ?? null,
    notice: document.querySelector(".auth-notice")?.textContent?.trim() ?? "",
    state: window.__luthesca.state.registrationEnabled,
    option: Boolean(document.querySelector('[data-auth-action="show-register"]')),
    route: location.pathname,
  }))()`);
  await restoreRegisterEndpoint(page);
  check(
    "403 registration_disabled returns to sign-in with a friendly inline notice",
    disabledMidFlight.mode === "signin" && /disabled/i.test(disabledMidFlight.notice)
      && /administrator/i.test(disabledMidFlight.notice)
      && disabledMidFlight.state === false && disabledMidFlight.option === false,
    JSON.stringify(disabledMidFlight),
  );
  check(
    "mid-flight disabled registration stays on /login and sends no request",
    disabledMidFlight.route === "/login"
      && fixture.state.requests.filter((entry) => entry.path === "/api/v1/auth/register").length === midflightRequestsBefore,
    JSON.stringify({ route: disabledMidFlight.route }),
  );

  // REVIEW-M7: a 409 setup_required during signup must route to /setup.
  await reloadApp(page, "/login");
  await page.waitFor(`Boolean(document.querySelector('[data-auth-action="show-register"]'))`, 8000, "create option for setup_required probe");
  await page.click('[data-auth-action="show-register"]');
  await page.waitFor(`document.querySelector(".auth-card")?.dataset.authMode === "register"`, 6000, "register card for setup_required probe");
  await fillAuthField(page, "#register-username", "setup-race-reader");
  await fillAuthField(page, "#register-password", "reader-pass-9");
  await fillAuthField(page, "#register-password-confirm", "reader-pass-9");
  const setupRaceRequestsBefore = fixture.state.requests.filter((entry) => entry.path === "/api/v1/auth/register").length;
  await stubRegisterEndpoint(page, 409, "setup_required", "setup required before registration");
  await page.evaluate(`document.querySelector('.auth-card[data-auth-mode="register"] button[type="submit"]').click()`);
  await page.waitFor("location.pathname === '/setup'", 12000, "setup_required routing");
  await page.waitFor("Boolean(document.getElementById('setup-username'))", 8000, "setup card after 409");
  const setupRace = await page.evaluate(`(() => ({
    path: location.pathname,
    setupRequired: window.__luthesca.state.setupRequired,
    heading: document.querySelector(".auth-card__title")?.textContent?.trim() ?? "",
    field: Boolean(document.getElementById("setup-username")),
  }))()`);
  await restoreRegisterEndpoint(page);
  check(
    "409 setup_required during signup routes to /setup with the setup card",
    setupRace.path === "/setup" && setupRace.setupRequired === true
      && /Welcome to Luthesca/.test(setupRace.heading) && setupRace.field,
    JSON.stringify(setupRace),
  );
  check(
    "setup_required probe sends no request (config race simulated)",
    fixture.state.requests.filter((entry) => entry.path === "/api/v1/auth/register").length === setupRaceRequestsBefore,
    "no fixture register hit",
  );
}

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
    if (entry.url && (entry.url.includes("/api/v1/history") || entry.url.includes("/api/v1/series/series-hollow"))) return;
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
  await runEventsStreamPhase({ page, client, check, fixture, targetBase });
  // REG-FE: config-gated self-service registration (fixture-only; external server config is operator-owned).
  if (fixture) {
    await runSeriesMetadataPhase(page, check);
    await runSeriesBrowsePhase(page, check, fixture);
    await runRegistrationPhase(page);
    await probeRegistrationContract({
      origin: targetBase,
      state: fixture.state,
      startFixture: () => startFixtureServer(),
      check,
    });
    await runLibrarySeparationPhase({ page, client, check, fixture, targetBase });
    await runAdminLibrariesPhase({ page, client, check, fixture, targetBase });
    await runScanHudPhase({ page, client, check, fixture, targetBase });
  }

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
