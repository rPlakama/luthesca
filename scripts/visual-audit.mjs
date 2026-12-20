#!/usr/bin/env node
// Luthesca — headless Chromium responsive visual audit (InitialIMPL.md T6.2).
//
// Drives a real Chromium over the DevTools Protocol using only Node.js
// built-ins (global fetch + WebSocket, Node >= 22): no npm, no playwright, no
// bundled test framework. It:
//
//   1. serves a built app (static `client/web/` root, built-in static server) or
//      attaches to an already-running server (`--base-url`);
//   2. for every viewport × theme matrix entry opens the route, emulates the
//      M3 window size class and colour scheme, and checks:
//        - zero horizontal page overflow,
//        - no console errors / uncaught exceptions,
//        - semantic landmarks (<main>, <nav> with visible destinations),
//        - <html lang>, <title>, <meta name="viewport">,
//        - the page is not blank;
//   3. captures a PNG per combo under `.nix-state/visual-audit/` and writes a
//      machine-readable `summary.json`;
//   4. exits 0 on pass, 1 on assertion failure, 2 when the app/browser is not
//      runnable yet (SKIP), so CI can tell "not built" from "broken UI".
//
// Matrix (T6.2): Desktop 1440×900 + Mobile 390×844 across light / dark /
// cover-adaptive. The cover-adaptive profile is a best-effort hint: it emulates
// a light system scheme and pre-seeds the storage / attributes / query
// contract configured in tests/visual/audit.config.json so the shell can pick
// the cover-derived palette. Screenshots are for visual review; only the
// checks above are hard gates.
//
// Usage:
//   scripts/visual-audit.mjs                        # audit client/web/ via static server
//   scripts/visual-audit.mjs --base-url http://127.0.0.1:8088   # running server
//   scripts/visual-audit.mjs --web-root client/web  # explicit static root
//   scripts/visual-audit.mjs --self-test            # prove the harness on the fixture
//   scripts/visual-audit.mjs --viewports desktop --themes light,dark --routes /
//   CHROME_BIN=/path/to/chromium scripts/visual-audit.mjs
//
// Options:
//   --base-url URL      audit an already-running Luthesca server
//   --web-root DIR      static root to serve (default: client/web/)
//   --out DIR           artifact dir (default: .nix-state/visual-audit)
//   --chrome-bin PATH   Chromium binary (default: $CHROME_BIN or PATH lookup)
//   --config FILE       audit config JSON (default: tests/visual/audit.config.json)
//   --viewports LIST    comma-separated viewport names from the config
//   --themes LIST       comma-separated themes: light,dark,adaptive
//   --routes LIST       comma-separated routes (default: from the config)
//   --settle-ms N       extra settle time after load (default: config 1200)
//   --timeout-ms N      navigation timeout (default: config 45000)
//   --strict-console    treat expected static-mode network console noise as fatal
//   --self-test         run the harness against tests/visual/fixtures
//   --keep-profile      keep the temporary Chromium user-data dir (debugging)
//   --verbose           print per-check detail and console messages
//   -h, --help          show this help
//
// The static server cannot provide `/api/v1/*`; in that mode network-related
// console errors are reported as warnings (they are expected without the Rust
// server). Point `--base-url` at the real server for the strict T4.3/T6.1 gate.
//
// Implementation split (each file stays under the T6.2 800-LOC budget):
//   scripts/lib/audit-common.mjs   paths, SkipError, merge/hash/name helpers
//   scripts/lib/audit-browser.mjs  static server, Chromium launch, CDP client
//   scripts/lib/audit-probes.mjs   in-page metrics, console filter, assertions
//
// The audit is read-only: it never edits the repository. The only writes are
// PNG screenshots and summary.json in the (gitignored) artifact directory.

import { existsSync } from 'node:fs';
import { writeFile } from 'node:fs/promises';
import path from 'node:path';

import {
  EXIT_FAIL,
  EXIT_PASS,
  EXIT_SKIP,
  ROOT,
  SkipError,
  deepMerge,
  loadAuditConfig,
  relToRoot,
  routeName,
  sanitizeName,
  sha256,
  splitList,
  sleep,
  withTimeout,
} from './lib/audit-common.mjs';
import {
  closeChromium,
  evaluate,
  launchChromium,
  navigate,
  resolveChromeBin,
  startStaticServer,
} from './lib/audit-browser.mjs';
import {
  adaptiveInitScript,
  argText,
  buildChecks,
  buildCombos,
  buildTargetUrl,
  classifyConsoleEntry,
  metricsExpression,
  themeApplyScript,
  themeFingerprint,
  themeProbeExpression,
} from './lib/audit-probes.mjs';
import {
  buildSummaryBase,
  prepareOutDir,
  renderSummary,
  writeSummary,
} from './lib/audit-report.mjs';

const DEFAULT_CONFIG = {
  viewports: [
    { name: 'desktop', width: 1440, height: 900, deviceScaleFactor: 1, mobile: false },
    { name: 'mobile', width: 390, height: 844, deviceScaleFactor: 2, mobile: true },
  ],
  themes: ['light', 'dark', 'adaptive'],
  routes: [{ name: 'home', path: '/', requireNav: true }],
  timing: { navigationTimeoutMs: 45000, settleMs: 1200, themeSettleMs: 350, screenshotTimeoutMs: 20000 },
  assertions: {
    maxHorizontalOverflowPx: 1,
    requireMain: true,
    requireNav: true,
    minNavDestinations: 2,
    requireLang: true,
    requireTitle: true,
    requireViewportMeta: true,
    requireNonBlank: true,
    // T6.2 review gate: the three profiles must paint distinct palettes. A
    // harness that only screenshots identical pages is not auditing the theme
    // matrix, so this is a hard assertion by default (`--allow-identical-themes`
    // downgrades it to warnings for debugging).
    themeMatrixMustDiffer: true,
  },
  setupPages: ['/setup', '/login'],
  adaptive: {
    prefersColorScheme: 'light',
    query: { theme: 'auto' },
    storage: {
      'luthesca.theme': 'auto',
      'luthesca.theme_mode': 'auto',
      'luthesca-theme': 'auto',
      theme: 'auto',
      themeMode: 'auto',
    },
    attributes: { 'data-theme': 'auto' },
    windowProperties: { LUTHESCA_THEME: 'auto' },
  },
  static: { consoleErrorsAreWarnings: true },
  server: { host: '127.0.0.1' },
  browser: { chromeBin: null, launchTimeoutMs: 30000 },
  output: { dir: '.nix-state/visual-audit' },
};

// --- CLI -------------------------------------------------------------------
function usage() {
  const lines = [
    'Usage: scripts/visual-audit.mjs [options]',
    '',
    'Options:',
    '  --base-url URL      audit an already-running Luthesca server',
    '  --web-root DIR      static root to serve (default: client/web/)',
    '  --out DIR           artifact dir (default: .nix-state/visual-audit)',
    '  --chrome-bin PATH   Chromium binary (default: $CHROME_BIN or PATH lookup)',
    '  --config FILE       audit config JSON (default: tests/visual/audit.config.json)',
    '  --viewports LIST    comma-separated viewport names from the config',
    '  --themes LIST       comma-separated themes: light,dark,adaptive',
    '  --routes LIST       comma-separated routes (default: from the config)',
    '  --settle-ms N       extra settle time after load',
    '  --timeout-ms N      navigation timeout',
    '  --strict-console    treat expected static-mode network noise as fatal',
    '  --theme-settle-ms N wait after applying a theme before probing/screenshotting',
    '  --allow-identical-themes  downgrade identical light/dark/adaptive palettes to warnings',
    '  --self-test         run the harness against tests/visual/fixtures',
    '  --keep-profile      keep the temporary Chromium user-data dir',
    '  --verbose           per-check detail and console messages',
    '  -h, --help          show this help',
  ];
  process.stdout.write(`${lines.join('\n')}\n`);
}

function parseArgs(argv) {
  const args = {
    baseUrl: null,
    webRoot: null,
    outDir: null,
    chromeBin: null,
    configFile: null,
    viewports: null,
    themes: null,
    routes: null,
    settleMs: null,
    timeoutMs: null,
    themeSettleMs: null,
    strictConsole: false,
    allowIdenticalThemes: false,
    selfTest: false,
    keepProfile: false,
    verbose: false,
    help: false,
  };
  const stringFlags = {
    '--base-url': 'baseUrl',
    '--web-root': 'webRoot',
    '--out': 'outDir',
    '--chrome-bin': 'chromeBin',
    '--config': 'configFile',
    '--settle-ms': 'settleMs',
    '--timeout-ms': 'timeoutMs',
    '--theme-settle-ms': 'themeSettleMs',
  };
  const listFlags = { '--viewports': 'viewports', '--themes': 'themes', '--routes': 'routes' };
  const boolFlags = {
    '--strict-console': 'strictConsole',
    '--allow-identical-themes': 'allowIdenticalThemes',
    '--self-test': 'selfTest',
    '--keep-profile': 'keepProfile',
    '--verbose': 'verbose',
    '--help': 'help',
    '-h': 'help',
  };
  for (let index = 0; index < argv.length; index += 1) {
    let token = argv[index];
    let value = null;
    if (token.startsWith('--')) {
      const equals = token.indexOf('=');
      if (equals !== -1) {
        value = token.slice(equals + 1);
        token = token.slice(0, equals);
      }
    }
    if (Object.hasOwn(boolFlags, token)) {
      args[boolFlags[token]] = true;
      continue;
    }
    const takeValue = () => {
      if (value !== null) return value;
      index += 1;
      if (index >= argv.length) throw new Error(`${token} requires a value`);
      return argv[index];
    };
    if (Object.hasOwn(stringFlags, token)) {
      const raw = takeValue();
      const numeric = token === '--settle-ms' || token === '--timeout-ms' || token === '--theme-settle-ms';
      if (numeric && !/^\d+$/.test(raw)) throw new Error(`${token} requires a whole number, got: ${raw}`);
      args[stringFlags[token]] = numeric ? Number.parseInt(raw, 10) : raw;
      continue;
    }
    if (Object.hasOwn(listFlags, token)) {
      args[listFlags[token]] = splitList(takeValue());
      continue;
    }
    throw new Error(`unknown argument: ${token} (see --help)`);
  }
  return args;
}

// --- audit engine ----------------------------------------------------------
async function runCombo(context, combo) {
  const { cdp, sessionId, mode, config, baseUrl, outDir, args } = context;
  const { viewport, theme, route } = combo;
  const started = Date.now();
  const consoleErrors = [];
  const warnings = [];
  const seen = new Set();
  const requestUrls = new Map();
  const offs = [];
  const staticWarnings = config.static.consoleErrorsAreWarnings !== false;
  const record = (entry) => {
    const kind = classifyConsoleEntry(entry, mode.kind === 'server' ? 'server' : 'static', {
      strictConsole: args.strictConsole,
      staticWarnings,
    });
    if (kind === 'ignore') return;
    const key = `${entry.source}|${entry.text}`;
    if (seen.has(key)) return;
    seen.add(key);
    const normalized = { source: entry.source, level: entry.level, text: String(entry.text || '').slice(0, 800), url: entry.url || null };
    if (kind === 'warning') warnings.push(`${normalized.source}: ${normalized.text}`);
    else consoleErrors.push(normalized);
  };

  offs.push(
    cdp.on(
      'Runtime.consoleAPICalled',
      (params) => {
        if (params.type !== 'error' && params.type !== 'assert') return;
        record({ source: 'console', level: params.type, text: (params.args || []).map(argText).join(' ') });
      },
      sessionId,
    ),
  );
  offs.push(
    cdp.on(
      'Runtime.exceptionThrown',
      (params) => {
        const details = params.exceptionDetails || {};
        const raw = details.exception?.description || details.text || 'uncaught exception';
        record({ source: 'exception', level: 'error', text: String(raw).split('\n')[0] });
      },
      sessionId,
    ),
  );
  offs.push(
    cdp.on(
      'Log.entryAdded',
      (params) => {
        const entry = params.entry || {};
        if (entry.level !== 'error') return;
        record({ source: 'log', level: 'error', text: entry.text, url: entry.url });
      },
      sessionId,
    ),
  );
  offs.push(
    cdp.on(
      'Network.requestWillBeSent',
      (params) => {
        requestUrls.set(params.requestId, params.request?.url || '');
      },
      sessionId,
    ),
  );
  offs.push(
    cdp.on(
      'Network.loadingFailed',
      (params) => {
        const url = requestUrls.get(params.requestId) || '';
        if (/favicon\.ico$/.test(url)) return;
        record({ source: 'network', level: 'error', text: `${params.errorText || 'network error'} ${url}`.trim(), url });
      },
      sessionId,
    ),
  );

  const result = {
    viewport: viewport.name,
    theme,
    route: route.name,
    width: viewport.width,
    height: viewport.height,
    deviceScaleFactor: viewport.deviceScaleFactor || 1,
    url: null,
    path: null,
    status: 'fail',
    failures: [],
    warnings: [],
    consoleErrors: [],
    checks: [],
    screenshot: null,
    screenshotSha256: null,
    themeApplied: null,
    themeProbe: null,
    themeFingerprint: null,
    durationMs: 0,
  };

  let adaptiveScriptId = null;
  try {
    await cdp.send(
      'Emulation.setDeviceMetricsOverride',
      {
        width: viewport.width,
        height: viewport.height,
        deviceScaleFactor: viewport.deviceScaleFactor || 1,
        mobile: Boolean(viewport.mobile),
        screenWidth: viewport.width,
        screenHeight: viewport.height,
      },
      sessionId,
    );
    await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: Boolean(viewport.mobile), maxTouchPoints: 5 }, sessionId);
    const darkScheme = theme === 'dark' || (theme === 'adaptive' && config.adaptive.prefersColorScheme === 'dark');
    await cdp.send(
      'Emulation.setEmulatedMedia',
      {
        media: 'screen',
        features: [
          { name: 'prefers-color-scheme', value: darkScheme ? 'dark' : 'light' },
          { name: 'prefers-reduced-motion', value: 'reduce' },
        ],
      },
      sessionId,
    );
    // Reset page storage between profiles so light/dark do not inherit the
    // adaptive hint from a previous combo (the profile is per-run).
    await evaluate(
      cdp,
      sessionId,
      '(() => { try { localStorage.clear(); sessionStorage.clear(); } catch (error) {} return true; })()',
      { timeoutMs: 5000 },
    ).catch(() => {});
    if (theme === 'adaptive') {
      const script = await cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: adaptiveInitScript(config.adaptive) }, sessionId);
      adaptiveScriptId = script.identifier;
    }
    const targetUrl = buildTargetUrl(baseUrl, route, theme, config);
    await navigate(cdp, sessionId, targetUrl, config.timing);
    // Exercise the matrix entry on the mounted shell: apply the theme through
    // the documented data-theme/storage/hook surface, let palette motion
    // settle, then read the colours that are actually painted. A shell that
    // ignores every hook keeps the previous palette and fails the matrix
    // assertion below instead of passing with identical screenshots.
    let themeApplied = null;
    try {
      themeApplied = await evaluate(cdp, sessionId, themeApplyScript(theme), { timeoutMs: 8000 });
    } catch (error) {
      warnings.push(`theme-apply: ${error.message}`);
    }
    if (Number(config.timing.themeSettleMs) > 0) await sleep(Number(config.timing.themeSettleMs));
    const themeProbe = await evaluate(cdp, sessionId, themeProbeExpression(), { timeoutMs: 10000 }).catch((error) => {
      warnings.push(`theme-probe: ${error.message}`);
      return null;
    });
    result.themeApplied = themeApplied;
    result.themeProbe = themeProbe;
    result.themeFingerprint = themeFingerprint(themeProbe);
    const metrics = await evaluate(cdp, sessionId, metricsExpression(), { timeoutMs: 15000 });
    result.url = metrics.url;
    result.path = metrics.path;
    const checks = buildChecks(metrics, viewport, route, config);
    for (const check of checks) {
      const serializable = { id: check.id, ok: check.ok, detail: check.detail };
      if (check.skipped) {
        serializable.skipped = true;
        warnings.push(`${check.id}: ${check.detail}`);
      }
      if (check.informational) serializable.informational = true;
      result.checks.push(serializable);
    }
    for (const check of checks) {
      if (!check.ok && !check.skipped) result.failures.push({ id: check.id, detail: check.detail });
    }
    for (const error of consoleErrors) result.failures.push({ id: 'console-error', detail: `${error.source}: ${error.text}` });
    result.consoleErrors = consoleErrors;
    result.warnings = warnings;

    const filename = `${sanitizeName(viewport.name)}-${sanitizeName(theme)}-${sanitizeName(route.name)}.png`;
    try {
      const screenshot = await withTimeout(
        cdp.send('Page.captureScreenshot', { format: 'png', fromSurface: true, captureBeyondViewport: false }, sessionId),
        config.timing.screenshotTimeoutMs,
        'Page.captureScreenshot',
      );
      const buffer = Buffer.from(screenshot.data, 'base64');
      await writeFile(path.join(outDir, filename), buffer);
      result.screenshot = filename;
      result.screenshotSha256 = sha256(buffer);
    } catch (error) {
      result.failures.push({ id: 'screenshot', detail: error.message });
    }
  } catch (error) {
    if (cdp.closed) throw error;
    result.failures.push({ id: 'navigation', detail: error.message });
  } finally {
    if (adaptiveScriptId) {
      await cdp.send('Page.removeScriptToEvaluateOnNewDocument', { identifier: adaptiveScriptId }, sessionId).catch(() => {});
    }
    for (const off of offs) off();
  }

  result.status = result.failures.length > 0 ? 'fail' : 'pass';
  result.durationMs = Date.now() - started;
  return result;
}

// --- lifecycle -------------------------------------------------------------
const cleanupFns = [];

async function runCleanups() {
  while (cleanupFns.length > 0) {
    const cleanup = cleanupFns.pop();
    try {
      await cleanup();
    } catch {
      // best effort
    }
  }
}

async function runAudit(context) {
  const { config, mode, outDir, args, startedAt } = context;
  const startedMs = Date.now();
  const results = [];
  const failures = [];
  const warnings = [];
  let baseUrl = mode.baseUrl;
  let chrome = null;

  // The static server / Chromium cleanup must run for EVERY exit path —
  // including the "not runnable yet" SkipError thrown before Chromium starts,
  // otherwise the HTTP server keeps the event loop alive and the SKIP exit-2
  // contract hangs (reviewer-m6).
  try {
    if (mode.kind !== 'server') {
      const server = await startStaticServer(mode.webRoot, config.server.host);
      cleanupFns.push(() => server.close());
      baseUrl = server.url;
    } else {
      let response;
      try {
        response = await fetch(baseUrl, { redirect: 'follow', signal: AbortSignal.timeout(5000) });
      } catch (error) {
        throw new SkipError(`base URL not reachable (${error.message}); is the Luthesca server running?`);
      }
      if (response.status >= 400) {
        throw new SkipError(`base URL returned HTTP ${response.status}; the app is not runnable yet`);
      }
    }

    const chromeBin = await resolveChromeBin(args, config);
    if (!chromeBin) throw new SkipError('chromium not found: set CHROME_BIN or run inside `nix develop`');
    const handle = await launchChromium(chromeBin, config);
    cleanupFns.push(() => closeChromium(handle, args.keepProfile));
    chrome = { bin: chromeBin };

    const version = await handle.cdp.send('Browser.getVersion');
    chrome.version = version.product || null;

    const target = await handle.cdp.send('Target.createTarget', { url: 'about:blank' });
    cleanupFns.push(() => handle.cdp.send('Target.closeTarget', { targetId: target.targetId }).catch(() => {}));
    const attached = await handle.cdp.send('Target.attachToTarget', { targetId: target.targetId, flatten: true });
    const sessionId = attached.sessionId;
    await handle.cdp.send('Page.enable', {}, sessionId);
    await handle.cdp.send('Runtime.enable', {}, sessionId);
    await handle.cdp.send('Log.enable', {}, sessionId);
    await handle.cdp.send('Network.enable', {}, sessionId);

    const comboContext = { cdp: handle.cdp, sessionId, mode, config, baseUrl, outDir, args };
    const combos = buildCombos(config);
    process.stdout.write(
      `visual-audit: ${mode.kind} ${baseUrl} | ${chrome.version} | ${config.viewports.length} viewport(s) × ${config.themes.length} theme(s) × ${config.routes.length} route(s)\n`,
    );
    let index = 0;
    for (const combo of combos) {
      index += 1;
      const result = await runCombo(comboContext, combo);
      results.push(result);
      process.stdout.write(`${result.status === 'fail' ? 'FAIL' : 'PASS'} ${combo.viewport.name}/${combo.theme}/${combo.route.name} ${index}/${combos.length}\n`);
      if (args.verbose) {
        for (const check of result.checks) process.stdout.write(`     ${check.ok ? 'ok  ' : 'fail'} ${check.id}: ${check.detail}\n`);
        for (const warning of result.warnings) process.stdout.write(`     warn ${warning}\n`);
      }
    }
  } finally {
    await runCleanups();
  }

  // Theme matrix assertion (T6.2 review requirement): the three profiles must
  // paint distinct palettes for the same viewport/route. `themeFingerprint()`
  // hashes only computed colours (html/body/main/nav backgrounds, foreground
  // and the M3 --md-sys-color-* variables) — the data-theme attribute and the
  // prefers-color-scheme flag are excluded, so setting an attribute without a
  // palette reaction cannot satisfy the gate.
  //   - light vs dark must differ;
  //   - cover-adaptive must differ from neutral light.
  const mustDiffer = config.assertions.themeMatrixMustDiffer !== false;
  const matrixGroups = new Map();
  for (const result of results) {
    if (!result.themeFingerprint) continue;
    const key = `${result.viewport}/${result.route}`;
    if (!matrixGroups.has(key)) matrixGroups.set(key, new Map());
    matrixGroups.get(key).set(result.theme, result);
  }
  const reportMatrix = (message) => {
    if (mustDiffer) failures.push({ id: 'theme-matrix', detail: message });
    else warnings.push(message);
  };
  for (const [key, byTheme] of matrixGroups) {
    const sample = byTheme.values().next().value;
    const routeConfig = config.routes.find((route) => route.name === (sample ? sample.route : '')) || {};
    if (routeConfig.requireThemeMatrix === false) continue;
    const light = byTheme.get('light');
    const dark = byTheme.get('dark');
    const adaptive = byTheme.get('adaptive');
    const onSetupPage = (config.setupPages || []).includes(sample ? sample.path : '');
    const compare = (left, right, label) => {
      if (!left || !right || !left.themeFingerprint || !right.themeFingerprint) return;
      if (left.themeFingerprint === right.themeFingerprint) {
        reportMatrix(`${key}: ${label} (computed palette unchanged: ${left.themeFingerprint.slice(0, 8)})`);
      }
    };
    // light vs dark is always a hard matrix assertion.
    compare(light, dark, 'light and dark paint the same palette');
    // The cover-adaptive profile must differ from the neutral light scheme.
    compare(light, adaptive, 'cover-adaptive paints the same palette as neutral light');
    // On a themed page it must also differ from the neutral dark scheme; on a
    // setup/login page there is no cover to seed a palette yet, so "auto"
    // legitimately falls back to the configured default theme. Surface that
    // fallback as a warning instead of failing the fresh-instance gate.
    if (adaptive && dark && adaptive.themeFingerprint === dark.themeFingerprint) {
      const message = `${key}: cover-adaptive paints the same palette as neutral dark`;
      if (onSetupPage) {
        warnings.push(`${message} (expected fallback on setup/login page; no cover seed)`);
      } else {
        reportMatrix(message);
      }
    }
    if (light && dark && light.themeFingerprint && dark.themeFingerprint && light.themeFingerprint !== dark.themeFingerprint) {
      if (light.screenshotSha256 && light.screenshotSha256 === dark.screenshotSha256) {
        warnings.push(`${key}: computed palettes differ but light/dark screenshots are byte-identical`);
      }
    }
  }

  const summary = buildSummaryBase({
    mode,
    baseUrl,
    webRoot: mode.webRoot,
    chrome,
    config,
    results,
    failures,
    warnings,
    skipped: false,
    skipReason: null,
    startedAt,
  });
  summary.durationMs = Date.now() - startedMs;
  summary.status = summary.failures.length > 0 || results.some((result) => result.status === 'fail') ? 'fail' : 'pass';
  const written = await writeSummary(outDir, summary);
  renderSummary(written);
  return written.status === 'pass' ? EXIT_PASS : EXIT_FAIL;
}

async function skip(outDir, mode, config, reason) {
  process.stdout.write(`visual-audit: SKIP — ${reason}\n`);
  const summary = buildSummaryBase({
    mode,
    baseUrl: mode.baseUrl,
    webRoot: mode.webRoot,
    chrome: null,
    config,
    results: [],
    failures: [],
    warnings: [],
    skipped: true,
    skipReason: reason,
    startedAt: new Date().toISOString(),
  });
  summary.status = 'skip';
  await writeSummary(outDir, summary);
  return EXIT_SKIP;
}

// --- main ------------------------------------------------------------------
async function main() {
  let args;
  try {
    args = parseArgs(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`visual-audit: ${error.message}\n`);
    return EXIT_SKIP;
  }
  if (args.help) {
    usage();
    return EXIT_PASS;
  }
  if (typeof WebSocket === 'undefined') {
    process.stderr.write('visual-audit: SKIP — Node.js >= 22 is required (global WebSocket missing)\n');
    return EXIT_SKIP;
  }

  let config;
  try {
    config = deepMerge(DEFAULT_CONFIG, await loadAuditConfig(args.configFile));
  } catch (error) {
    process.stderr.write(`visual-audit: ${error.message}\n`);
    return EXIT_SKIP;
  }
  if (args.settleMs !== null) config.timing.settleMs = args.settleMs;
  if (args.timeoutMs !== null) config.timing.navigationTimeoutMs = args.timeoutMs;
  if (args.themeSettleMs !== null) config.timing.themeSettleMs = args.themeSettleMs;
  if (args.allowIdenticalThemes) config.assertions.themeMatrixMustDiffer = false;
  if (args.viewports) {
    const selected = new Set(args.viewports);
    config.viewports = config.viewports.filter((viewport) => selected.has(viewport.name));
    if (config.viewports.length === 0) {
      process.stderr.write(`visual-audit: no configured viewport matched ${args.viewports.join(',')}\n`);
      return EXIT_SKIP;
    }
  }
  if (args.themes) {
    const selected = new Set(args.themes);
    for (const theme of selected) {
      if (!['light', 'dark', 'adaptive'].includes(theme)) {
        process.stderr.write(`visual-audit: unknown theme "${theme}" (known: light,dark,adaptive)\n`);
        return EXIT_SKIP;
      }
    }
    config.themes = config.themes.filter((theme) => selected.has(theme));
    if (config.themes.length === 0) {
      process.stderr.write(`visual-audit: no configured theme matched ${args.themes.join(',')}\n`);
      return EXIT_SKIP;
    }
  }
  if (args.routes) {
    config.routes = args.routes.map((routePath, index) => ({
      name: routeName(routePath, index),
      path: routePath.startsWith('/') ? routePath : `/${routePath}`,
      requireNav: true,
    }));
  }

  // Mode resolution: explicit --base-url wins; --self-test serves the fixture;
  // otherwise serve client/web/ and SKIP when the shell has not been built yet.
  let mode;
  if (args.selfTest) {
    const webRoot = path.join(ROOT, 'tests', 'visual', 'fixtures');
    const routes = args.routes ? config.routes : [{ name: 'home', path: '/shell.html', requireNav: true }];
    mode = { kind: 'self-test', webRoot, baseUrl: null, routes };
  } else if (args.baseUrl) {
    mode = { kind: 'server', webRoot: null, baseUrl: args.baseUrl, routes: config.routes };
  } else {
    mode = { kind: 'static', webRoot: path.resolve(ROOT, args.webRoot || 'client/web'), baseUrl: null, routes: config.routes };
  }
  config.routes = mode.routes;

  const outDir = path.resolve(ROOT, args.outDir || (args.selfTest ? path.join(DEFAULT_CONFIG.output.dir, 'self-test') : config.output.dir));
  await prepareOutDir(outDir);

  if (mode.kind === 'static' || mode.kind === 'self-test') {
    if (!existsSync(mode.webRoot)) {
      return skip(outDir, mode, config, `static root does not exist: ${relToRoot(mode.webRoot)}`);
    }
    const entry = mode.kind === 'self-test' ? path.join(mode.webRoot, 'shell.html') : path.join(mode.webRoot, 'index.html');
    if (!existsSync(entry)) {
      return skip(
        outDir,
        mode,
        config,
        `${relToRoot(entry)} not found — the UI is not built yet (T4.2/T4.3); re-run once client/web/ lands or pass --base-url`,
      );
    }
  }

  try {
    return await runAudit({ config, mode, outDir, args, startedAt: new Date().toISOString() });
  } catch (error) {
    const reason = error instanceof SkipError || error.skip ? error.message : null;
    if (reason) {
      process.stderr.write(`visual-audit: SKIP — ${reason}\n`);
      const summary = buildSummaryBase({
        mode,
        baseUrl: mode.baseUrl,
        webRoot: mode.webRoot,
        chrome: null,
        config,
        results: [],
        failures: [],
        warnings: [],
        skipped: true,
        skipReason: reason,
        startedAt: new Date().toISOString(),
      });
      summary.status = 'skip';
      await writeSummary(outDir, summary);
      return EXIT_SKIP;
    }
    process.stderr.write(`visual-audit: FAIL — unexpected harness error: ${error.stack || error.message}\n`);
    const summary = buildSummaryBase({
      mode,
      baseUrl: mode.baseUrl,
      webRoot: mode.webRoot,
      chrome: null,
      config,
      results: [],
      failures: [{ id: 'harness', detail: error.message }],
      warnings: [],
      skipped: false,
      skipReason: null,
      startedAt: new Date().toISOString(),
    });
    summary.status = 'fail';
    await writeSummary(outDir, summary);
    return EXIT_FAIL;
  }
}

process.once('SIGINT', async () => {
  await runCleanups();
  process.exit(130);
});
process.once('SIGTERM', async () => {
  await runCleanups();
  process.exit(143);
});

try {
  process.exitCode = await main();
} catch (error) {
  process.stderr.write(`visual-audit: FAIL — ${error.stack || error.message}\n`);
  process.exitCode = EXIT_FAIL;
}
