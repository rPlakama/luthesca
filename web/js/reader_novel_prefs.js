/**
 * Luthesca — reading preferences for the reflowable reader (`reader_novel`).
 *
 * Extracted from `reader_novel.js` to keep the orchestrator inside the
 * project's 800-LOC modularity ceiling. Applies typography presets to the
 * reading surface, re-lays out on change and debounces `PATCH /api/v1/prefs`.
 * The persisted `reader.mode` is what makes paginated mode survive a reload.
 */

import {
  CSRF_HEADER, READING_FAMILIES, READING_PRESETS, TIMINGS, TYPOGRAPHY_LIMITS, clamp,
} from "./reader_novel_config.js";
import { applyReadingSurface, syncSettingsControls } from "./reader_novel_chrome.js";

/** Applies the current typography to the reading surface + settings controls. */
export function applyReaderTypography(reader) {
  if (!reader.shell) return;
  applyReadingSurface(reader.shell, reader.typography);
  syncSettingsControls(reader.settingsRefs, reader.typography);
}

/** Applies a named reading preset and persists it. */
export function setReaderPreset(reader, preset) {
  if (!READING_PRESETS.some((entry) => entry.value === preset)) return reader.typography.preset;
  reader.typography.preset = preset;
  applyReaderTypography(reader);
  if (reader.canvasActive) reader.repaintCanvasPage();
  persistReaderPrefs(reader);
  return preset;
}

/** Applies a typography patch (validated + clamped), relayout and persistence. */
export function setReaderTypography(reader, patch = {}, { persist = true } = {}) {
  if (patch.preset && READING_PRESETS.some((entry) => entry.value === patch.preset)) reader.typography.preset = patch.preset;
  if (patch.font_family && READING_FAMILIES.some((entry) => entry.value === patch.font_family)) reader.typography.font_family = patch.font_family;
  for (const key of ["font_size", "line_height", "measure"]) {
    if (patch[key] !== undefined) reader.typography[key] = clamp(Number(patch[key]), ...TYPOGRAPHY_LIMITS[key]);
  }
  if (patch.spread !== undefined) reader.typography.spread = Number(patch.spread) === 2 ? 2 : 1;
  applyReaderTypography(reader);
  if (reader.ready && !reader.disposed) {
    clearTimeout(reader.timers.resize);
    reader.timers.resize = setTimeout(() => {
      reader.timers.resize = 0;
      void reader.refreshLayout();
    }, TIMINGS.resize);
  }
  if (persist) persistReaderPrefs(reader);
  return { ...reader.typography };
}

/** Flushes any pending debounced preference save immediately (e.g. on destroy). */
export function flushReaderPrefs(reader) {
  if (!reader.timers.prefs) return;
  clearTimeout(reader.timers.prefs);
  reader.timers.prefs = 0;
  void patchReaderPrefs(reader);
}

/** Debounced preference persistence (`PATCH /api/v1/prefs`). */
export function persistReaderPrefs(reader) {
  clearTimeout(reader.timers.prefs);
  reader.timers.prefs = setTimeout(() => {
    reader.timers.prefs = 0;
    void patchReaderPrefs(reader);
  }, TIMINGS.prefs);
}

async function patchReaderPrefs(reader) {
  if (!reader.opts.fetch) return;
  const readerPrefs = {
    preset: reader.typography.preset,
    font_family: reader.typography.font_family,
    font_size: reader.typography.font_size,
    line_height: reader.typography.line_height,
    measure: reader.typography.measure,
    spread: reader.typography.spread === 2 ? 2 : 1,
    mode: reader.mode,
  };
  const body = { reading_preset: reader.typography.preset, reader: readerPrefs };
  const headers = { "Content-Type": "application/json", Accept: "application/json" };
  if (reader.opts.csrfToken) headers[CSRF_HEADER] = reader.opts.csrfToken;
  try {
    const response = await reader.opts.fetch(`${reader.apiBase}/prefs`, {
      method: "PATCH", headers, body: JSON.stringify(body), credentials: "same-origin",
    });
    if (response && response.ok === false) throw new Error(`HTTP ${response.status}`);
    reader.onPrefs?.(body);
  } catch (error) {
    console.info("[novel] preferences were not saved:", error?.message ?? error);
  }
}
