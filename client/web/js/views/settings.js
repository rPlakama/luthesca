/**
 * Luthesca — Settings (T4.3 §B.1.4/B.1.5).
 *
 * Sections: appearance (theme + M3 color knobs through the WASM palette
 * engine), reading presets and prose typography, the T5.1 text-only cache
 * ("Clear Text Cache" wired to `TextCache.clearAll()`), account summary with
 * the account switcher, and about/diagnostics.
 *
 * F1: the chapter prefetch default (`autoPrefetch = 2`) is surfaced and
 * asserted by the shell E2E test.
 * F3: replaying the offline progress queue is delegated to the app-level
 * `ctx.flushProgressQueue()` helper, which only flushes rows belonging to the
 * currently signed-in account (strict multi-account isolation).
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { declsToMap } from "./css_tokens.js";
import { createApiAccessCard } from "./settings_api.js";
import { appVersion } from "./version.js";
import {
  button,
  clear,
  formatBytes,
  formatCount,
  h,
  svg,
} from "./ui.js";
import {
  DEFAULT_PALETTE_CONTRAST,
  createThemeEngine,
  loadWasm,
  setThemePreferences,
  wasmVersion,
} from "./wasm-client.js";

const PRESETS = [
  { value: "warm-paper", label: "Warm Paper" },
  { value: "sepia", label: "Sepia" },
  { value: "soft-sage", label: "Soft Sage" },
  { value: "deep-slate", label: "Deep Slate" },
  { value: "oled-black", label: "OLED Black" },
];
const KNOWN_VARIANTS = ["smart", "vibrant", "tonal_spot", "neutral", "monochrome"];
const KNOWN_SPECS = ["dms", "2025", "2021"];
/** M3 contrast levels (M3-C08) + the blueprint §B.1.1 palette-engine default. */
const CONTRAST_LEVELS = [
  [String(DEFAULT_PALETTE_CONTRAST), "Product default (0.4)"],
  ["0", "Standard (0.0)"],
  ["0.5", "Medium (0.5)"],
  ["1", "High (1.0)"],
];
/** Representative cover seed for the live palette preview (M3 baseline primary). */
const PALETTE_PREVIEW_SEED = "#6750a4";
const THEME_COLOR_PRESETS = [
  { value: null, label: "Default (Material You 3)", hex: "#6750a4" },
  { value: "#1b6ef3", label: "Ocean Blue", hex: "#1b6ef3" },
  { value: "#006a6a", label: "Teal", hex: "#006a6a" },
  { value: "#386a20", label: "Forest Green", hex: "#386a20" },
  { value: "#8c5000", label: "Amber", hex: "#8c5000" },
  { value: "#b3261e", label: "Crimson", hex: "#b3261e" },
  { value: "#984061", label: "Rose", hex: "#984061" },
  { value: "#4c5c92", label: "Indigo", hex: "#4c5c92" },
  { value: "#526070", label: "Slate", hex: "#526070" },
];

export async function renderSettings(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  headerText.append(
    h("h1", { class: "page-title", text: "Settings" }),
    h("p", { class: "page-subtitle", text: "Theme, reading comfort, offline text cache and account." }),
  );
  header.append(headerText);
  page.append(header);
  const grid = h("div", { class: "settings-grid" });
  page.append(grid);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Settings");

  const state = {
    m3: { ...defaultKnobs(ctx.account?.prefs) },
    themeEngine: null,
    cacheStats: null,
  };
  const disposers = [];
  const addDisposer = (fn) => { if (typeof fn === "function") disposers.push(fn); };

  /* --------------------------------------------------------------------- */
  /* Appearance                                                            */
  /* --------------------------------------------------------------------- */
  const appearance = settingsCard("Appearance", "Theme and Material 3 dynamic color knobs. Palette updates run in WASM.");
  const themeRow = h("div", { class: "cluster", attrs: { role: "group", "aria-label": "Color theme" } });
  for (const [value, label] of [["light", "Light"], ["dark", "Dark"], ["auto", "System"]]) {
    const themeButton = h("button", {
      class: "filter-chip",
      type: "button",
      attrs: { "data-theme-choice": value },
    });
    // U2-4/M3-A10 two-cue selection: leading checkmark + tonal fill, never
    // colour alone (the checkmark CSS lives in components.css).
    themeButton.append(svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: label }));
    themeButton.addEventListener("click", () => {
      ctx.shell.applyTheme(value);
      syncThemeChips(value);
    });
    themeRow.append(themeButton);
  }
  appearance.body.append(themeRow);

  const seedRow = h("div", { class: "theme-seed-row", attrs: { role: "group", "aria-label": "Default Material 3 theme color" } });
  const seedButtons = [];
  for (const preset of THEME_COLOR_PRESETS) {
    const isDefault = preset.value === null;
    const btn = h("button", {
      class: isDefault ? "filter-chip" : "theme-seed-swatch",
      type: "button",
      attrs: {
        "aria-label": preset.label,
        "aria-pressed": "false",
        "data-tooltip": preset.label,
      },
      style: isDefault ? undefined : { "--seed-swatch-color": preset.hex },
    }, isDefault
      ? [svg("check", "filter-chip__check"), h("span", { class: "filter-chip__label", text: "Default" })]
      : svg("check"));
    btn.addEventListener("click", () => {
      void applyKnobs({ seed: preset.value });
      syncSeedControls();
    });
    seedButtons.push({ btn, value: preset.value });
    seedRow.append(btn);
  }
  const customColorInput = h("input", {
    type: "color",
    attrs: { "aria-label": "Custom theme color", value: state.m3.seed || PALETTE_PREVIEW_SEED },
  });
  customColorInput.addEventListener("input", () => {
    void applyKnobs({ seed: customColorInput.value.toLowerCase() });
    syncSeedControls();
  });
  const customColorLabel = h("label", { class: "theme-seed-custom" }, customColorInput, h("span", { text: "Custom" }));
  seedRow.append(customColorLabel);
  appearance.body.append(seedRow);

  function syncSeedControls() {
    const active = state.m3.seed ?? null;
    for (const { btn, value } of seedButtons) {
      btn.setAttribute("aria-pressed", String(active === value));
    }
    customColorInput.value = active || PALETTE_PREVIEW_SEED;
  }
  syncSeedControls();

  const knobGrid = h("div", { class: "grid-auto", attrs: {} });
  // U2-3: only M3 levels plus the engine default. The old "Low/Muted" negative
  // values sat below M3's standard floor and produced 3.01-4.02:1 text pairs;
  // the displayed default now equals the engine default (0.4), not 0.0.
  const contrast = selectField("settings-contrast", "Contrast level", CONTRAST_LEVELS, String(state.m3.contrast));
  const variant = selectField("settings-variant", "Palette variant", KNOWN_VARIANTS.map((value) => [value, prettyVariant(value)]), state.m3.variant);
  const spec = selectField("settings-spec", "Material spec", KNOWN_SPECS.map((value) => [value, value.toUpperCase()]), state.m3.spec);
  const saturation = selectField("settings-saturation", "Saturation", [
    ["-1", "Greyscale (-1.0)"], ["-0.5", "Calm (-0.5)"], ["0", "Standard (0.0)"], ["0.5", "Expressive (0.5)"], ["1", "Vivid (1.0)"],
  ], String(state.m3.saturation));
  for (const control of [contrast, variant, spec, saturation]) knobGrid.append(control.field);
  const knobHint = h("p", {
    class: "field__hint",
    text: "M3 contrast levels are standard 0.0, medium 0.5 and high 1.0; the product default 0.4 is the §B.1.1 palette-engine setting. These knobs drive cover-adaptive palettes (Library, Series detail, reader chrome) — the curated resting palette stays fixed.",
  });
  const engineNote = h("p", { class: "field__hint", text: "Applying the palette through WebAssembly…" });
  appearance.body.append(knobGrid, knobHint, engineNote, buildPalettePreview());
  grid.append(appearance.element);
  syncThemeChips(themePreference());

  const applyKnobs = async (patch) => {
    Object.assign(state.m3, patch);
    persistPrefs(ctx, { m3: state.m3 });
    // U2-3: feed the knobs to the palette bridge so cover palettes honour them
    // (previously persisted but read by nothing: the setting was a no-op).
    setThemePreferences(state.m3);
    const engine = state.themeEngine;
    if (!engine) return;
    try {
      const previewSeed = state.m3.seed || PALETTE_PREVIEW_SEED;
      engine.applySeedHex(previewSeed, 40, performance.now(), false);
      applyEngineKnobs(engine);
      paintPalettePreviewRoles();
    } catch (error) {
      console.info("[settings] palette update failed:", error?.message ?? error);
    }
  };
  contrast.select.addEventListener("change", () => applyKnobs({ contrast: Number(contrast.select.value) }));
  variant.select.addEventListener("change", () => applyKnobs({ variant: variant.select.value }));
  spec.select.addEventListener("change", () => applyKnobs({ spec: spec.select.value }));
  saturation.select.addEventListener("change", () => applyKnobs({ saturation: Number(saturation.select.value) }));

  /** Apply the persisted knobs to an engine (M3 contrast/variant/spec/saturation). */
  function applyEngineKnobs(engine) {
    const now = performance.now();
    engine.setContrast(Number(state.m3.contrast), now, false);
    engine.setSaturation(Number(state.m3.saturation), now, false);
    engine.setVariant(String(state.m3.variant), now, false);
    engine.setSpec(String(state.m3.spec), now, false);
  }

  /** Generate a representative seeded scheme and paint the preview swatches. */
  function seedPreviewEngine(engine) {
    if (!engine) return;
    try {
      // colorfulness 40 ⇒ Smart resolves to TonalSpot (blueprint §B.1.1 maps
      // 20..70 to TonalSpot), so the preview shows the representative palette
      // instead of the Monochrome branch a 0 value would select.
      engine.applySeedHex(state.m3.seed || PALETTE_PREVIEW_SEED, 40, performance.now(), false);
      applyEngineKnobs(engine);
    } catch (error) {
      console.info("[settings] palette preview unavailable:", error?.message ?? error);
    }
    paintPalettePreviewRoles();
  }

  loadWasm().then(async () => {
    state.themeEngine = await createThemeEngine(ctx.shell.currentTheme());
    if (state.themeEngine) {
      engineNote.textContent = `WASM palette engine ready — ${state.themeEngine.roleCount} M3 roles. Knobs preview below and apply to cover-adaptive pages.`;
      seedPreviewEngine(state.themeEngine);
    } else {
      engineNote.textContent = "WASM palette engine unavailable — CSS token fallbacks stay active.";
    }
  });

  /* --------------------------------------------------------------------- */
  /* Reading                                                               */
  /* --------------------------------------------------------------------- */
  const reading = settingsCard("Reading", "Reading presets and prose typography for reflowable books.");
  const presetGrid = h("div", { class: "preset-grid", attrs: { "data-preset-group": "" } });
  const activePreset = String(ctx.account?.prefs?.reading_preset ?? "warm-paper");
  /** Toggle the non-colour selection cue on the preset cards. */
  function syncPresetCue(selected) {
    for (const card of presetGrid.querySelectorAll("[data-preset]")) {
      const cue = card.querySelector("[data-preset-cue]");
      if (cue) cue.hidden = card !== selected;
    }
  }

  let activePresetCard = null;
  for (const preset of PRESETS) {
    const pressed = preset.value === activePreset;
    const presetButton = h("button", {
      class: "preset-card",
      type: "button",
      attrs: { "data-preset": preset.value, "aria-pressed": String(pressed) },
    });
    // Two-cue selection (U2-4/M3-A10): the .preset-card outline is the colour
    // cue; this checkmark is the non-colour cue. It is shown with the `hidden`
    // attribute so it works with or without new CSS.
    const cue = h("span", {
      class: "preset-card__cue",
      attrs: { "data-preset-cue": "", "aria-hidden": "true" },
    });
    const cueIcon = svg("check", "md-icon");
    cueIcon.style.inlineSize = "16px";
    cueIcon.style.blockSize = "16px";
    cueIcon.style.display = "inline-block";
    cue.append(cueIcon, h("span", { class: "visually-hidden", text: "Selected" }));
    cue.style.display = "inline-flex";
    cue.style.inlineSize = "16px";
    cue.style.blockSize = "16px";
    const labelRow = h("span", { class: "preset-card__label" });
    labelRow.append(cue, h("span", { text: preset.label }));
    presetButton.append(h("span", { class: "preset-card__swatch", text: "Aa" }), labelRow);
    cue.hidden = !pressed;
    if (pressed) activePresetCard = presetButton;
    presetButton.addEventListener("click", () => {
      activePresetCard = presetButton;
      for (const sibling of presetGrid.querySelectorAll("[data-preset]")) {
        sibling.setAttribute("aria-pressed", String(sibling === presetButton));
      }
      syncPresetCue(presetButton);
      preview.setAttribute("data-reading-preset", preset.value);
      persistPrefs(ctx, { reading_preset: preset.value });
      if (ctx.account) ctx.account.prefs.reading_preset = preset.value;
    });
    presetGrid.append(presetButton);
  }
  syncPresetCue(activePresetCard);
  const preview = h("div", { class: "reader-prose", attrs: { "data-reading-preset": activePreset, "aria-hidden": "false" } });
  preview.append(
    h("p", { text: "The quiet library hummed as pages turned. Warm paper, sepia, sage and slate keep long reading sessions comfortable — the prose surface never inherits a neon cover palette." }),
    h("p", { text: "Line length, size and spacing are persisted to your account choices and replayed on every device." }),
  );
  const typographyControls = h("div", { class: "grid-auto" });
  const fontField = rangeField("settings-font-size", "Font size", 14, 28, 1, Number(ctx.account?.prefs?.reader?.font_size ?? 18), (value) => {
    preview.style.setProperty("--reading-font-size", `${value}px`);
    updateReaderPrefs(ctx, { font_size: value });
  });
  const lineField = rangeField("settings-line-height", "Line height", 1.35, 2, 0.05, Number(ctx.account?.prefs?.reader?.line_height ?? 1.6), (value) => {
    preview.style.setProperty("--reading-line-height", String(value));
    updateReaderPrefs(ctx, { line_height: value });
  });
  const measureField = rangeField("settings-measure", "Line length (ch)", 50, 80, 1, Number(ctx.account?.prefs?.reader?.measure ?? 68), (value) => {
    preview.style.setProperty("--reading-measure", `${value}ch`);
    updateReaderPrefs(ctx, { measure: value });
  });
  for (const field of [fontField, lineField, measureField]) typographyControls.append(field.field);
  reading.body.append(presetGrid, preview, typographyControls);
  grid.append(reading.element);

  /* --------------------------------------------------------------------- */
  /* Text cache (T5.1)                                                     */
  /* --------------------------------------------------------------------- */
  const cacheCard = settingsCard("Client text cache", "Strictly text & metadata for reflowable books — images and covers are never persisted.");
  const cacheStats = h("dl", { class: "cache-stats" });
  const cacheStatus = h("p", { class: "field__hint" });
  const cacheActions = h("div", { class: "page-actions" });
  const clearButton = button("Clear Text Cache", {
    variant: "tonal",
    icon: "trash",
    onClick: () => clearTextCache(),
  });
  const syncButton = button("Sync queued progress", {
    variant: "outlined",
    icon: "refresh",
    onClick: () => syncProgressQueue(),
  });
  cacheActions.append(clearButton, syncButton);
  cacheCard.body.append(cacheStats, cacheStatus, cacheActions);
  grid.append(cacheCard.element);

  async function refreshCacheStats() {
    clear(cacheStats);
    if (!ctx.cache) {
      cacheStatus.textContent = "IndexedDB is unavailable in this browser profile — the text cache is disabled.";
      clearButton.disabled = true;
      syncButton.disabled = true;
      return;
    }
    try {
      const stats = await ctx.cache.stats();
      state.cacheStats = stats;
      const rows = [
        ["Cached chapters", formatCount(stats.chapters)],
        ["TOCs cached", formatCount(stats.tocs)],
        ["Metadata entries", formatCount(stats.metadata)],
        ["Size", `${formatBytes(stats.sizeBytes)} / ${formatBytes(stats.maxBytes)}`],
        ["Evictions", formatCount(stats.evictions)],
        ["Queued progress", formatCount(stats.pendingProgress)],
      ];
      for (const [label, value] of rows) {
        cacheStats.append(h("div", {}, h("dt", { text: label }), h("dd", { text: value })));
      }
      cacheStatus.textContent = `Prefetch: ${ctx.textCacheAutoPrefetch ?? 2} chapters ahead · ETag revalidation on every open.`;
      syncButton.disabled = stats.pendingProgress === 0;
      if (ctx.debug) ctx.debug.patch("settings", { cache: stats });
    } catch (error) {
      cacheStatus.textContent = `Could not read cache statistics: ${error?.message ?? error}`;
    }
  }

  async function clearTextCache() {
    if (!ctx.cache) return;
    clearButton.disabled = true;
    try {
      await ctx.cache.clearAll();
      await refreshCacheStats();
      ctx.shell.notify("Text cache cleared — offline progress queue kept.");
      if (ctx.debug) ctx.debug.patch("settings", { cacheClearedAt: Date.now() });
    } catch (error) {
      ctx.shell.reportError(error, "Could not clear the text cache");
    } finally {
      clearButton.disabled = false;
    }
  }

  async function syncProgressQueue() {
    syncButton.disabled = true;
    try {
      const result = await ctx.flushProgressQueue();
      await refreshCacheStats();
      if (result?.flushed > 0) ctx.shell.notify(`Synced ${result.flushed} queued progress update(s).`);
      else if (result?.blocked) ctx.shell.notify("Queued updates belong to another account — sign in as that account to sync them.");
      else if (result?.error) ctx.shell.notify(`Progress sync failed: ${result.error}`, { error: true });
      else ctx.shell.notify("No queued progress to sync.");
    } catch (error) {
      ctx.shell.reportError(error, "Could not sync queued progress");
    }
  }

  refreshCacheStats();

  /* --------------------------------------------------------------------- */
  /* Account                                                               */
  /* --------------------------------------------------------------------- */
  const account = settingsCard("Account", "Session, role and permitted libraries.");
  const accountInfo = h("dl", { class: "info-grid" });
  accountInfo.append(
    infoItem("Username", `@${ctx.account?.username ?? "—"}`),
    infoItem("Display name", ctx.account?.displayName ?? "—"),
    infoItem("Role", ctx.account?.role === "admin" ? "Administrator" : "Reader"),
    infoItem("Libraries", (ctx.libraries ?? []).map((library) => library.name).join(", ") || "All permitted roots"),
  );
  const accountActions = h("div", { class: "page-actions" });
  accountActions.append(
    button("Switch account…", { variant: "outlined", icon: "switch", onClick: () => ctx.shell.openAccountSwitcher() }),
    button("Sign out", { variant: "text", icon: "logout", onClick: () => ctx.signOut() }),
  );
  account.body.append(accountInfo, accountActions);
  grid.append(account.element);

  /* --------------------------------------------------------------------- */
  /* API access                                                            */
  /* --------------------------------------------------------------------- */
  grid.append(createApiAccessCard(ctx));

  /* --------------------------------------------------------------------- */
  /* About                                                                 */
  /* --------------------------------------------------------------------- */
  const about = settingsCard("About & offline", "Version, WASM package and the offline reading contract.");
  const aboutInfo = h("dl", { class: "cache-stats" });
  about.body.append(aboutInfo, h("p", {
    class: "field__hint",
    text: "Offline reading works for reflowable formats (EPUB/FB2/TXT/MD). Progress made offline is queued in IndexedDB and replayed through PUT /api/v1/progress when this account is active.",
  }));
  grid.append(about.element);
  wasmVersion().then((version) => {
    aboutInfo.append(
      h("div", {}, h("dt", { text: "WASM crate" }), h("dd", { text: version ?? "unavailable" })),
      h("div", {}, h("dt", { text: "App" }), h("dd", { text: `Luthesca web shell ${appVersion()}` })),
      h("div", {}, h("dt", { text: "Prefetch" }), h("dd", { text: `${ctx.textCacheAutoPrefetch ?? 2} chapters` })),
      h("div", {}, h("dt", { text: "Offline queue" }), h("dd", { text: `${formatCount(state.cacheStats?.pendingProgress ?? 0)} pending` })),
    );
  });

  /* --------------------------------------------------------------------- */
  /* Wiring helpers                                                        */
  /* --------------------------------------------------------------------- */
  /** The stored theme preference ("light" | "dark" | "auto"), not the resolved mode. */
  function themePreference() {
    const stored = document.documentElement.dataset.theme;
    return stored === "light" || stored === "dark" ? stored : "auto";
  }

  function syncThemeChips(value) {
    for (const chip of themeRow.querySelectorAll("[data-theme-choice]")) {
      chip.setAttribute("aria-pressed", String(chip.dataset.themeChoice === value));
    }
  }

  /** Paint the live preview row from the engine's generated scheme (U2-3/U6-13). */
  function paintPalettePreviewRoles() {
    const previewRow = document.getElementById("settings-palette-preview");
    const engine = state.themeEngine;
    if (!previewRow || !engine) return;
    let css = "";
    try {
      css = engine.css(performance.now());
    } catch {
      return;
    }
    const values = declsToMap(css);
    clear(previewRow);
    for (const role of ["primary", "secondary", "tertiary", "surface-container", "error"]) {
      const swatch = h("span", { class: "palette-swatch", attrs: { title: role } });
      const value = values[`--md-sys-color-${role}`];
      if (value) swatch.style.setProperty("background-color", value);
      previewRow.append(swatch);
    }
  }

  function buildPalettePreview() {
    const row = h("div", { class: "series-hero__palette", id: "settings-palette-preview", attrs: { "aria-label": "Cover-palette preview" } });
    return row;
  }

  /** Rebuild the preview engine for the newly resolved light/dark mode (U2-1/U2-2). */
  async function rebuildPreviewEngine() {
    const next = await createThemeEngine(ctx.shell.currentTheme());
    if (!next) return;
    const previous = state.themeEngine;
    state.themeEngine = next;
    seedPreviewEngine(next);
    if (previous && typeof previous.free === "function") {
      try { previous.free(); } catch { /* wasm gc */ }
    }
  }

  // Reflect the effective theme + rebuild the preview when the mode changes.
  const onThemeEvent = (event) => {
    const preference = event?.detail?.preference;
    syncThemeChips(
      preference === "light" || preference === "dark" || preference === "auto" ? preference : themePreference(),
    );
    void rebuildPreviewEngine();
  };
  window.addEventListener("luthesca:thememodechange", onThemeEvent);
  addDisposer(() => {
    window.removeEventListener("luthesca:thememodechange", onThemeEvent);
    if (state.themeEngine && typeof state.themeEngine.free === "function") {
      try { state.themeEngine.free(); } catch { /* wasm gc */ }
    }
    state.themeEngine = null;
  });

  return () => {
    for (const dispose of disposers.splice(0)) {
      try { dispose(); } catch { /* keep disposing */ }
    }
  };
}

/* ------------------------------------------------------------------------- */
/* Control builders                                                          */
/* ------------------------------------------------------------------------- */
function settingsCard(title, subtitle) {
  const element = h("section", { class: "settings-card" });
  element.append(
    h("h2", { class: "settings-card__title", text: title }),
    h("p", { class: "settings-card__subtitle", text: subtitle }),
  );
  const body = h("div", { class: "stack" });
  element.append(body);
  return { element, body };
}

function selectField(id, label, options, value) {
  const field = h("div", { class: "field" });
  field.append(h("label", { class: "field__label", attrs: { for: id }, text: label }));
  const select = h("select", { class: "select-field", id, name: id });
  for (const [optionValue, optionLabel] of options) {
    const option = h("option", { value: optionValue, text: optionLabel });
    if (optionValue === value) option.selected = true;
    select.append(option);
  }
  field.append(select);
  return { field, select };
}

function rangeField(id, label, min, max, step, value, onInput) {
  const field = h("div", { class: "field" });
  field.append(h("label", { class: "field__label", attrs: { for: id }, text: label }));
  const input = h("input", {
    class: "text-field",
    id,
    name: id,
    type: "range",
    value: String(value),
    attrs: { min: String(min), max: String(max), step: String(step) },
  });
  const output = h("span", { class: "field__hint", text: String(value) });
  input.addEventListener("input", () => {
    output.textContent = input.value;
    onInput(Number(input.value));
  });
  field.append(input, output);
  return { field, input };
}

function infoItem(label, value) {
  return h("div", {}, h("dt", { text: label }), h("dd", { text: value }));
}

function defaultKnobs(prefs) {
  const m3 = prefs?.m3 && typeof prefs.m3 === "object" ? prefs.m3 : {};
  // U2-3: the displayed contrast default equals the engine default (0.4, the
  // §B.1.1 blueprint value), never 0.0-by-accident. Legacy negative values are
  // migrated to the M3 floor (standard 0.0); unknown values use the default.
  const allowedContrast = CONTRAST_LEVELS.map(([value]) => Number(value));
  const storedContrast = Number.isFinite(Number(m3.contrast)) ? Number(m3.contrast) : DEFAULT_PALETTE_CONTRAST;
  const contrast = allowedContrast.includes(storedContrast)
    ? storedContrast
    : Math.min(1, Math.max(0, storedContrast));
  return {
    contrast: allowedContrast.includes(contrast) ? contrast : DEFAULT_PALETTE_CONTRAST,
    saturation: Number.isFinite(Number(m3.saturation))
      ? Math.min(1, Math.max(-1, Number(m3.saturation)))
      : 0,
    variant: KNOWN_VARIANTS.includes(m3.variant) ? m3.variant : "smart",
    spec: KNOWN_SPECS.includes(m3.spec) ? m3.spec : "dms",
    seed: typeof m3.seed === "string" && /^#[0-9a-f]{6}$/i.test(m3.seed.trim()) ? m3.seed.trim().toLowerCase() : null,
  };
}

function prettyVariant(value) {
  return { smart: "Smart (auto)", vibrant: "Vibrant", tonal_spot: "Tonal Spot", neutral: "Neutral", monochrome: "Monochrome" }[value] ?? value;
}

let prefsTimer = 0;
let pendingPrefsPatch = null;
let pendingPrefsAccount = null;
/** Drops a queued debounced `PATCH /api/v1/prefs` (account boundary / sign-out). */
function cancelPendingPrefs() {
  if (prefsTimer) {
    clearTimeout(prefsTimer);
    prefsTimer = 0;
  }
  pendingPrefsPatch = null;
  pendingPrefsAccount = null;
}
if (typeof window !== "undefined") {
  window.addEventListener("luthesca:unauthorized", cancelPendingPrefs);
  window.addEventListener("luthesca:session-cleared", cancelPendingPrefs);
}
function mergePatch(base, incoming) {
  const merged = { ...(base ?? {}) };
  for (const [key, value] of Object.entries(incoming ?? {})) {
    if (value && typeof value === "object" && !Array.isArray(value) && merged[key] && typeof merged[key] === "object" && !Array.isArray(merged[key])) {
      merged[key] = { ...merged[key], ...value };
    } else {
      merged[key] = value;
    }
  }
  return merged;
}
function persistPrefs(ctx, patch) {
  const accountId = ctx.account?.id ?? null;
  if (ctx.account) {
    ctx.account.prefs = mergePatch(ctx.account.prefs, patch);
  }
  // A patch accumulated for a different account must never be merged into
  // this account's write: flush nothing across an account boundary.
  if (accountId !== pendingPrefsAccount) {
    cancelPendingPrefs();
    pendingPrefsAccount = accountId;
  }
  pendingPrefsPatch = mergePatch(pendingPrefsPatch, patch);
  clearTimeout(prefsTimer);
  prefsTimer = setTimeout(() => {
    prefsTimer = 0;
    const toSend = pendingPrefsPatch;
    pendingPrefsPatch = null;
    pendingPrefsAccount = null;
    if (!toSend) return;
    api.prefs.patch(toSend).catch(() => {
      /* preference persistence is best-effort */
    });
  }, 250);
}

function updateReaderPrefs(ctx, patch) {
  const reader = { ...((ctx.account?.prefs ?? {}).reader ?? {}), ...patch };
  if (ctx.account) {
    ctx.account.prefs = { ...(ctx.account.prefs ?? {}), reader };
  }
  persistPrefs(ctx, { reader });
}
