// Luthesca — shared helpers for the T6.2 headless visual audit.
//
// Pure Node.js built-ins only (no npm). Kept in a small library so each file
// stays under the repo's 800-LOC modularity budget:
//   scripts/lib/audit-common.mjs   this file: paths, errors, small utilities
//   scripts/lib/audit-browser.mjs  Chromium launch + CDP client + static server
//   scripts/lib/audit-probes.mjs   page metrics, assertions and summary prose
//   scripts/visual-audit.mjs       CLI, audit engine, artifacts, exit codes

import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

export const EXIT_PASS = 0;
export const EXIT_FAIL = 1;
export const EXIT_SKIP = 2;

export class SkipError extends Error {
  constructor(message) {
    super(message);
    this.name = 'SkipError';
    this.skip = true;
  }
}

export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function withTimeout(promise, ms, label) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error(`${label} timed out after ${ms} ms`)), ms);
    Promise.resolve(promise).then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}

export function isPlainObject(value) {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function deepMerge(base, override) {
  if (!isPlainObject(base) || !isPlainObject(override)) return override === undefined ? base : override;
  const merged = { ...base };
  for (const [key, value] of Object.entries(override)) {
    merged[key] = isPlainObject(value) && isPlainObject(base[key]) ? deepMerge(base[key], value) : value;
  }
  return merged;
}

export function relToRoot(target) {
  const relative = path.relative(ROOT, target);
  return relative.startsWith('..') ? target : relative;
}

export function sha256(buffer) {
  return createHash('sha256').update(buffer).digest('hex');
}

export function sanitizeName(value) {
  return (
    String(value)
      .trim()
      .replace(/[^a-zA-Z0-9._-]+/g, '-')
      .replace(/^-+|-+$/g, '') || 'route'
  );
}

export function routeName(routePath, index) {
  const trimmed = String(routePath).replace(/^\/+|\/+$/g, '');
  if (!trimmed) return index === 0 ? 'home' : `route-${index}`;
  return trimmed.replace(/[^a-zA-Z0-9]+/g, '-').toLowerCase();
}

export function splitList(value) {
  return String(value)
    .split(',')
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

export async function loadAuditConfig(configFile) {
  let file = configFile;
  let explicit = true;
  if (!file) {
    file = path.join(ROOT, 'tests', 'visual', 'audit.config.json');
    explicit = false;
  }
  try {
    const parsed = JSON.parse(await readFile(file, 'utf8'));
    return isPlainObject(parsed) ? parsed : {};
  } catch (error) {
    if (error.code === 'ENOENT' && !explicit) return {};
    if (error.code === 'ENOENT') throw new Error(`audit config not found: ${file}`);
    throw new Error(`cannot read audit config ${file}: ${error.message}`);
  }
}
