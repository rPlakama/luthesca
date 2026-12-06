// Luthesca — artifact/summary writing for scripts/visual-audit.mjs.
//
// Keeps the audit entry point under the repo's 800-LOC modularity budget. All
// writes are confined to the gitignored artifact directory passed by the CLI.

import { mkdir, readdir, rm, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { relToRoot } from './audit-common.mjs';
import { describeCombo } from './audit-probes.mjs';

export function themeHashes(results) {
  const groups = new Map();
  for (const result of results) {
    if (!result.screenshotSha256) continue;
    const key = `${result.viewport}/${result.route}`;
    if (!groups.has(key)) groups.set(key, new Map());
    groups.get(key).set(result.theme, result.screenshotSha256);
  }
  return groups;
}

export function renderSummary(summary) {
  const lines = [];
  lines.push('');
  lines.push(`== luthesca visual audit (${summary.mode}${summary.baseUrl ? ` ${summary.baseUrl}` : ''})`);
  for (const result of summary.results) {
    const label = `${result.viewport} ${result.theme} ${result.route}`;
    const status = result.status.toUpperCase();
    lines.push(
      `${status.padEnd(4)} ${label.padEnd(28)} ${describeCombo(result)} ${result.durationMs}ms -> ${result.screenshot || '(no screenshot)'}`,
    );
    for (const failure of result.failures) lines.push(`     FAIL ${failure.id}: ${failure.detail}`);
    for (const warning of result.warnings.slice(0, 6)) lines.push(`     WARN ${warning}`);
  }
  for (const failure of summary.failures) lines.push(`FAIL ${failure.id}: ${failure.detail}`);
  for (const warning of summary.warnings) lines.push(`WARN ${warning}`);
  lines.push('');
  const total = summary.results.length;
  const failed = summary.results.filter((result) => result.status === 'fail').length;
  const consoleErrors = summary.results.reduce((sum, result) => sum + result.consoleErrors.length, 0);
  lines.push(
    `== visual audit: ${summary.status.toUpperCase()} (${total} combo(s), ${failed} failed, ${summary.failures.length} failure(s), ${consoleErrors} console error(s))`,
  );
  lines.push(`   artifacts: ${summary.artifacts.dir}/ (screenshots + summary.json)`);
  process.stdout.write(`${lines.join('\n')}\n`);
}

export function buildSummaryBase({ mode, baseUrl, webRoot, chrome, config, results, failures, warnings, skipped, skipReason, startedAt }) {
  return {
    schema: 1,
    tool: 'luthesca-visual-audit',
    generatedAt: new Date().toISOString(),
    startedAt,
    mode: mode.kind,
    baseUrl: baseUrl || null,
    webRoot: webRoot ? relToRoot(webRoot) : null,
    chrome: chrome || null,
    config: {
      viewports: config.viewports,
      themes: config.themes,
      routes: config.routes,
      assertions: config.assertions,
      timing: config.timing,
    },
    results: results || [],
    failures: failures || [],
    warnings: warnings || [],
    skipped: Boolean(skipped),
    skipReason: skipReason || null,
  };
}

// Remove screenshots/summary from a previous run so an old PASS cannot be
// mistaken for the current one. Only ours are removed, nothing else.
export async function prepareOutDir(outDir) {
  await mkdir(outDir, { recursive: true });
  let entries = [];
  try {
    entries = await readdir(outDir);
  } catch {
    entries = [];
  }
  for (const entry of entries) {
    if (/\.(png|json)$/i.test(entry)) {
      await rm(path.join(outDir, entry), { force: true }).catch(() => {});
    }
  }
}

export async function writeSummary(outDir, summary) {
  try {
    await mkdir(outDir, { recursive: true });
    const withArtifacts = { ...summary, artifacts: { dir: relToRoot(outDir), summary: 'summary.json' } };
    await writeFile(path.join(outDir, 'summary.json'), `${JSON.stringify(withArtifacts, null, 2)}\n`);
    return withArtifacts;
  } catch (error) {
    process.stderr.write(`visual-audit: could not write summary.json: ${error.message}\n`);
    return summary;
  }
}
