/**
 * Luthesca — Deterministic Material 3 tonal cover generator for AO3 and
 * coverless local works/series.
 *
 * Uses FNV-1a over the stable work/series ID so every coverless work keeps the
 * same rich tonal palette across reloads and can feed `applyWorkPalette()`.
 */

import { h } from "./ui.js";

const COVER_PALETTES = Object.freeze([
  { seed: "#6750a4", bgA: "#3d2c68", bgB: "#1d1534", fg: "#f4effa", accent: "#d0bcff" },
  { seed: "#1b6ef3", bgA: "#1c3d7a", bgB: "#102145", fg: "#edf4ff", accent: "#a8c7fa" },
  { seed: "#006a6a", bgA: "#134c4c", bgB: "#0a2929", fg: "#e6f8f8", accent: "#80d5d4" },
  { seed: "#386a20", bgA: "#274a18", bgB: "#14270c", fg: "#eef8e8", accent: "#a6d388" },
  { seed: "#8c5000", bgA: "#5f3708", bgB: "#311c04", fg: "#fff3e6", accent: "#ffb870" },
  { seed: "#b3261e", bgA: "#6e1b18", bgB: "#380d0b", fg: "#ffefee", accent: "#f2b8b5" },
  { seed: "#984061", bgA: "#63283f", bgB: "#341421", fg: "#ffedf3", accent: "#ffb1c8" },
  { seed: "#4c5c92", bgA: "#2f3a61", bgB: "#181e34", fg: "#eef2ff", accent: "#b7c4ff" },
  { seed: "#006874", bgA: "#114850", bgB: "#082529", fg: "#e6f7fa", accent: "#82d3e0" },
  { seed: "#6c5e0f", bgA: "#4b410d", bgB: "#262106", fg: "#fbf7e4", accent: "#dac66f" },
  { seed: "#7d4e7d", bgA: "#503051", bgB: "#29182a", fg: "#faeefa", accent: "#eeb6ec" },
  { seed: "#526070", bgA: "#343f4b", bgB: "#1b2127", fg: "#edf2f7", accent: "#b9c8da" },
]);

function fnv1a(input) {
  const str = String(input ?? "luthesca");
  let hash = 0x811c9dc5;
  for (let i = 0; i < str.length; i += 1) {
    hash ^= str.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

/** Returns the deterministic cover palette entry for a given work/series ID. */
export function deterministicCoverPalette(key) {
  return COVER_PALETTES[fnv1a(key) % COVER_PALETTES.length];
}

/** Returns the deterministic `#rrggbb` seed hex for cover-adaptive theming. */
export function deterministicSeedHex(key) {
  return deterministicCoverPalette(key).seed;
}

/** Renders a clean typographic book cover element with deterministic M3 tones. */
export function createGeneratedCover({ id, title = "Untitled", author = "", badgeText = "" } = {}) {
  const pal = deterministicCoverPalette(id || title);
  const cover = h("div", {
    class: "generated-cover",
    style: {
      "--gen-bg-a": pal.bgA,
      "--gen-bg-b": pal.bgB,
      "--gen-fg": pal.fg,
      "--gen-accent": pal.accent,
    },
  });
  if (badgeText) {
    cover.append(h("span", { class: "generated-cover__badge", text: badgeText }));
  }
  cover.append(h("p", { class: "generated-cover__title", text: title || "Untitled" }));
  if (author) {
    cover.append(h("p", { class: "generated-cover__author", text: author }));
  }
  return cover;
}
