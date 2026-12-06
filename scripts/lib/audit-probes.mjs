// Luthesca — in-page probes and assertions for scripts/visual-audit.mjs.
//
// Everything here is pure: expressions evaluated inside Chromium, the adaptive
// storage/attribute hint, console classification, and the assertion table. The
// audit engine in scripts/visual-audit.mjs only drives navigation/screenshots.

import { sha256 } from './audit-common.mjs';

export function buildTargetUrl(baseUrl, route, theme, config) {
  const url = new URL(route.path, baseUrl.endsWith('/') ? baseUrl : `${baseUrl}/`);
  if (theme === 'adaptive') {
    for (const [key, value] of Object.entries(config.adaptive.query || {})) {
      url.searchParams.set(key, String(value));
    }
  }
  return url.href;
}

// The object returned by this expression is the only page data the audit
// trusts. Keep it serialisable: Runtime.evaluate returns it by value.
export function metricsExpression() {
  return `(() => {
    const documentElement = document.documentElement;
    const body = document.body;
    const viewportWidth = window.innerWidth;
    const pageWidth = Math.max(
      documentElement ? documentElement.scrollWidth : 0,
      body ? body.scrollWidth : 0,
      documentElement ? documentElement.clientWidth : 0
    );
    const offenders = [];
    for (const element of Array.from(document.querySelectorAll('body *'))) {
      const style = getComputedStyle(element);
      if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') continue;
      const rect = element.getBoundingClientRect();
      if (rect.width < 1 || rect.height < 1) continue;
      if (rect.right > viewportWidth + 1 || rect.left < -1) {
        offenders.push({
          tag: element.tagName.toLowerCase(),
          id: element.id || null,
          cls: typeof element.className === 'string' ? element.className.slice(0, 60) : null,
          left: Math.round(rect.left),
          right: Math.round(rect.right),
          width: Math.round(rect.width)
        });
        if (offenders.length >= 8) break;
      }
    }
    const navs = Array.from(document.querySelectorAll('nav, [role="navigation"]'));
    let navDestinations = 0;
    for (const nav of navs) {
      const links = Array.from(nav.querySelectorAll('a[href], button, [role="link"], [role="button"]'));
      for (const link of links) {
        const rect = link.getBoundingClientRect();
        const style = getComputedStyle(link);
        if (rect.width > 0 && rect.height > 0 && style.display !== 'none' && style.visibility !== 'hidden') navDestinations += 1;
      }
    }
    const mains = document.querySelectorAll('main, [role="main"]');
    return {
      path: location.pathname,
      url: location.href,
      title: (document.title || '').trim(),
      lang: documentElement ? (documentElement.lang || '').trim() : '',
      viewportMeta: Boolean(document.querySelector('meta[name="viewport"]')),
      pageWidth: pageWidth,
      overflowPx: pageWidth - viewportWidth,
      bodyTextLength: body ? (body.innerText || '').trim().length : 0,
      bodyChildCount: body ? body.children.length : 0,
      mainCount: mains.length,
      navCount: navs.length,
      navDestinations: navDestinations,
      reducedMotion: window.matchMedia('(prefers-reduced-motion: reduce)').matches
    };
  })()`;
}

// Cover-adaptive is a hint, not a contract: the shell may read its theme from
// localStorage, a URL query, an attribute or a window global. Seed all of them
// from tests/visual/audit.config.json so the T4.3 shell can define the real one
// without changing this harness.
export function adaptiveInitScript(adaptive) {
  const payload = {
    storage: adaptive.storage || {},
    attributes: adaptive.attributes || {},
    windowProperties: adaptive.windowProperties || {},
  };
  return `(() => {
    const config = ${JSON.stringify(payload)};
    try {
      for (const [key, value] of Object.entries(config.storage)) localStorage.setItem(key, value);
    } catch (error) { /* storage may be unavailable */ }
    try {
      for (const [key, value] of Object.entries(config.windowProperties)) window[key] = value;
    } catch (error) { /* ignore */ }
    const applyAttributes = () => {
      try {
        for (const [name, value] of Object.entries(config.attributes)) document.documentElement.setAttribute(name, value);
      } catch (error) { /* ignore */ }
    };
    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', applyAttributes, { once: true });
    else applyAttributes();
  })();`;
}

export function classifyConsoleEntry(entry, mode, { strictConsole = false, staticWarnings = true } = {}) {
  const text = entry.text || '';
  if (/favicon\.ico|devtools:\/\/|chrome-extension:\/\/|net::ERR_ABORTED|ERR_BLOCKED_BY_CLIENT/i.test(`${text} ${entry.url || ''}`)) {
    return 'ignore';
  }
  const networkish =
    entry.source === 'network' ||
    /Failed to load resource|Failed to fetch|net::ERR_|NetworkError|Load failed|fetch failed/i.test(text);
  if (mode === 'static' && staticWarnings && !strictConsole && networkish) return 'warning';
  return 'error';
}

export function argText(arg) {
  if (!arg) return '';
  if (Object.hasOwn(arg, 'value')) return String(arg.value);
  if (Object.hasOwn(arg, 'unserializableValue')) return String(arg.unserializableValue);
  return String(arg.description || arg.type || '');
}

// Apply one matrix entry from inside the mounted page. The shell documents a
// `data-theme` attribute on <html> plus the storage preferences below; a shell
// that keeps its palette in JS state is reached through the small hook set
// (`Luthesca.setTheme`, `luthesca.setTheme`, `luthesca:theme` CustomEvent).
// This is best effort by design: the assertion below compares *computed*
// colours, so a shell that ignores every hook fails the matrix assertion
// instead of silently passing with identical screenshots.
export function themeApplyScript(theme) {
  const value = theme === 'adaptive' ? 'auto' : theme;
  return `(() => {
    const value = ${JSON.stringify(value)};
    const root = document.documentElement;
    try {
      for (const key of ['luthesca.theme', 'luthesca.theme_mode', 'luthesca-theme', 'theme', 'themeMode']) localStorage.setItem(key, value);
    } catch (error) { /* storage may be unavailable */ }
    if (root) {
      root.setAttribute('data-theme', value);
      root.setAttribute('data-color-scheme', value);
    }
    try { window.LUTHESCA_THEME = value; } catch (error) { /* ignore */ }
    for (const name of ['Luthesca', 'luthesca', '__luthesca', '__LUTHESCA__']) {
      try {
        const api = window[name];
        if (!api) continue;
        if (typeof api.setTheme === 'function') api.setTheme(value);
        if (typeof api.applyTheme === 'function') api.applyTheme(value);
        if (api.theme && typeof api.theme.set === 'function') api.theme.set(value);
      } catch (error) { /* ignore a broken hook */ }
    }
    for (const type of ['luthesca:theme', 'luthesca:theme-change', 'luthesca-theme-change']) {
      try { document.dispatchEvent(new CustomEvent(type, { bubbles: true, detail: { theme: value, mode: value } })); } catch (error) { /* ignore */ }
    }
    return value;
  })()`;
}

// Read the colours actually painted after applying a theme. `themeAttribute`
// and `prefersDark` are reported for diagnostics but deliberately excluded
// from themeFingerprint(): setting an attribute alone must not fake a
// distinct palette.
export function themeProbeExpression() {
  return `(() => {
    const root = document.documentElement;
    const pick = (element, properties) => {
      if (!element) return null;
      const style = getComputedStyle(element);
      const picked = {};
      for (const property of properties) picked[property] = style.getPropertyValue(property).trim();
      return picked;
    };
    const variableNames = ['--md-sys-color-background', '--md-sys-color-surface', '--md-sys-color-on-surface', '--md-sys-color-primary', '--md-sys-color-surface-container', '--md-sys-color-on-primary'];
    const variables = {};
    const rootStyle = root ? getComputedStyle(root) : null;
    for (const name of variableNames) variables[name] = rootStyle ? rootStyle.getPropertyValue(name).trim() : '';
    return {
      html: pick(root, ['background-color', 'color']),
      body: pick(document.body, ['background-color', 'color']),
      main: pick(document.querySelector('main, [role="main"]'), ['background-color', 'color']),
      nav: pick(document.querySelector('nav, [role="navigation"]'), ['background-color', 'color']),
      variables: variables,
      themeAttribute: root ? root.getAttribute('data-theme') || '' : '',
      prefersDark: window.matchMedia('(prefers-color-scheme: dark)').matches
    };
  })()`;
}

export function themeFingerprint(probe) {
  if (!probe) return null;
  const colours = {
    html: probe.html || null,
    body: probe.body || null,
    main: probe.main || null,
    nav: probe.nav || null,
    variables: probe.variables || {},
  };
  return sha256(JSON.stringify(colours));
}

export function buildCombos(config) {
  const combos = [];
  for (const viewport of config.viewports) {
    for (const route of config.routes) {
      for (const theme of config.themes) {
        combos.push({ viewport, route, theme });
      }
    }
  }
  return combos;
}

export function buildChecks(metrics, viewport, route, config) {
  const assertions = config.assertions;
  const checks = [];
  const add = (id, ok, detail) => checks.push({ id, ok: Boolean(ok), detail: detail || '' });
  const onSetupPage = (config.setupPages || []).includes(metrics.path);
  const overflow = Number(metrics.overflowPx) || 0;
  const limit = Number(assertions.maxHorizontalOverflowPx ?? 1);
  const widest = (metrics.offenders || [])
    .slice(0, 4)
    .map((item) => `${item.tag}${item.id ? `#${item.id}` : ''} ${item.left}..${item.right}`)
    .join(', ');
  add(
    'horizontal-overflow',
    overflow <= limit,
    `page width ${metrics.pageWidth}px vs viewport ${viewport.width}px (overflow ${overflow}px)${widest ? `; widest: ${widest}` : ''}`,
  );
  if (assertions.requireLang) add('html-lang', metrics.lang.length > 0, metrics.lang ? `lang="${metrics.lang}"` : 'missing <html lang>');
  if (assertions.requireTitle) add('document-title', metrics.title.length > 0, metrics.title || 'missing <title>');
  if (assertions.requireViewportMeta) {
    add('viewport-meta', metrics.viewportMeta, metrics.viewportMeta ? 'meta[name=viewport] present' : 'missing <meta name="viewport">');
  }
  if (assertions.requireMain) add('main-landmark', metrics.mainCount > 0, `main/[role=main] landmarks: ${metrics.mainCount}`);
  if (assertions.requireNonBlank) {
    add(
      'non-blank',
      metrics.bodyTextLength > 0 || metrics.bodyChildCount > 1,
      `body text ${metrics.bodyTextLength} chars, ${metrics.bodyChildCount} children`,
    );
  }
  const wantsNav = assertions.requireNav && route.requireNav !== false;
  if (wantsNav) {
    if (onSetupPage) {
      checks.push({ id: 'nav-landmark', ok: true, skipped: true, detail: `not asserted on setup/login page (${metrics.path})` });
    } else {
      const minDestinations = Number(assertions.minNavDestinations ?? 2);
      add(
        'nav-landmark',
        metrics.navCount > 0 && metrics.navDestinations >= minDestinations,
        `nav landmarks: ${metrics.navCount}, visible destinations: ${metrics.navDestinations} (min ${minDestinations})`,
      );
    }
  }
  checks.push({
    id: 'reduced-motion-emulated',
    ok: metrics.reducedMotion === true,
    informational: true,
    detail: `prefers-reduced-motion matches in the harness: ${metrics.reducedMotion}`,
  });
  return checks;
}

export function describeCombo(result) {
  const navCheck = result.checks.find((check) => check.id === 'nav-landmark');
  const overflowCheck = result.checks.find((check) => check.id === 'horizontal-overflow');
  const mainCheck = result.checks.find((check) => check.id === 'main-landmark');
  const overflowDetail = overflowCheck ? (overflowCheck.ok ? 'ok' : overflowCheck.detail) : 'n/a';
  let navDetail = 'n/a';
  if (navCheck) {
    if (navCheck.skipped) navDetail = 'skipped';
    else if (!navCheck.ok) navDetail = 'missing';
    else navDetail = navCheck.detail.match(/visible destinations: \d+/)?.[0] || 'ok';
  }
  const mainDetail = mainCheck ? (mainCheck.ok ? 'ok' : 'missing') : 'n/a';
  const theme = result.themeFingerprint ? result.themeFingerprint.slice(0, 8) : '-';
  return `overflow=${overflowDetail} nav=${navDetail} main=${mainDetail} theme=${theme} console=${result.consoleErrors.length}`;
}
