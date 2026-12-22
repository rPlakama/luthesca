/**
 * Luthesca — shared helpers for the theme engine's emitted CSS token stream.
 *
 * `wasm-client.js` (painting cover-adaptive palettes) and `settings.js`
 * (live preview swatches) both need to parse the `--md-sys-color-*: #hex;`
 * declarations returned by the WASM engine. Keeping the parser here avoids
 * two drifting copies while staying inside the zero-bundler ES-module setup.
 */

/** Prefix of the engine-emitted color role custom properties. */
export const THEME_ROLE_PREFIX = "--md-sys-color-";

/**
 * Parse `--md-sys-color-*: #hex;` declarations into a `{ name: value }` map.
 * Non-color declarations and malformed chunks are ignored.
 *
 * @param {string} css
 * @returns {Record<string, string>}
 */
export function declsToMap(css) {
  const map = {};
  if (typeof css !== "string") return map;
  for (const chunk of css.split(";")) {
    const index = chunk.indexOf(":");
    if (index < 0) continue;
    const name = chunk.slice(0, index).trim();
    const value = chunk.slice(index + 1).trim();
    if (name.startsWith(THEME_ROLE_PREFIX) && value) map[name] = value;
  }
  return map;
}

export default declsToMap;
