/**
 * Luthesca — theme & reading-preset helpers (extracted from components.js).
 *
 * Keeps `components.js` under the 800-LOC modularity ceiling while preserving
 * its public surface: `components.js` re-exports every symbol below, so
 * `import { setTheme } from "./components.js"` and `components.init()` keep
 * working unchanged.
 *
 * `data-appearance="light"` is the resolved "system"/auto hint consumed by
 * `tokens.css`; explicit `data-theme="light"|"dark"` always wins and clears it.
 */

function qsa(selector, root = document) { return Array.from(root.querySelectorAll(selector)); }

const THEME_STORAGE_KEY = "luthesca.theme";

/* Theme & reading presets                                              */
function currentTheme() {
  const root = document.documentElement;
  if (root.dataset.theme === "light" || root.dataset.theme === "dark") {
    return root.dataset.theme;
  }
  if (
    typeof matchMedia === "function" &&
    matchMedia("(prefers-color-scheme: light)").matches
  ) {
    return "light";
  }
  return "dark";
}

function syncThemeToggles() {
  const theme = currentTheme();
  for (const toggle of qsa("[data-theme-toggle]")) {
    const value = toggle.getAttribute("data-theme-toggle");
    toggle.setAttribute("aria-pressed", String(value === theme));
  }
}

function persistTheme(value) {
  try {
    if (value === "auto") localStorage.removeItem(THEME_STORAGE_KEY);
    else localStorage.setItem(THEME_STORAGE_KEY, value);
  } catch {
    /* Storage can be unavailable in private mode — theming still works. */
  }
}

export function setTheme(value) {
  const root = document.documentElement;
  if (value === "light" || value === "dark") {
    root.dataset.theme = value;
  } else {
    delete root.dataset.theme;
  }
  syncAutoAppearance();
  persistTheme(value);
  syncThemeToggles();
  return currentTheme();
}

/**
 * Light-palette hint for the "system"/auto preference (tokens.css reads
 * `:root:not([data-theme])[data-appearance="light"]`). Keeping the resolved
 * OS appearance on `data-appearance` lets `tokens.css` define the warm-paper
 * palette once instead of duplicating it inside `@media (prefers-color-scheme:
 * light)`. Explicit `data-theme="light"|"dark"` always clears the hint.
 */
function syncAutoAppearance() {
  const root = document.documentElement;
  if (root.dataset.theme === "light" || root.dataset.theme === "dark") {
    delete root.dataset.appearance;
    return;
  }
  const prefersLight = typeof matchMedia === "function"
    && matchMedia("(prefers-color-scheme: light)").matches;
  if (prefersLight) root.dataset.appearance = "light";
  else delete root.dataset.appearance;
}

export function initThemeToggles() {
  try {
    const stored = localStorage.getItem(THEME_STORAGE_KEY);
    if (stored === "light" || stored === "dark") {
      document.documentElement.dataset.theme = stored;
    }
  } catch {
    /* Ignore unavailable storage. */
  }
  syncAutoAppearance();
  // Follow live OS appearance changes while the preference is "system"
  // (no explicit data-theme); explicit themes ignore OS changes.
  if (typeof matchMedia === "function") {
    try {
      const scheme = matchMedia("(prefers-color-scheme: light)");
      if (typeof scheme.addEventListener === "function") {
        scheme.addEventListener("change", syncAutoAppearance);
      }
    } catch {
      /* matchMedia listeners unavailable — initial resolution still works */
    }
  }
  for (const toggle of qsa("[data-theme-toggle]")) {
    toggle.addEventListener("click", () => {
      setTheme(toggle.getAttribute("data-theme-toggle"));
    });
  }
  syncThemeToggles();
}

export function setReadingPreset(element, preset) {
  if (!element) return;
  element.setAttribute("data-reading-preset", String(preset));
}

export function initReadingPresets(root = document) {
  for (const button of qsa("[data-preset]", root)) {
    button.addEventListener("click", () => {
      const preset = button.getAttribute("data-preset");
      const targetSelector = button.getAttribute("data-preset-target");
      const target = targetSelector
        ? document.querySelector(targetSelector)
        : root.querySelector(".reader-prose");
      if (!target) return;
      setReadingPreset(target, preset);
      const group = button.closest("[data-preset-group]");
      if (group) {
        for (const sibling of qsa("[data-preset]", group)) {
          sibling.setAttribute(
            "aria-pressed",
            String(sibling === button)
          );
        }
      }
    });
  }
}
