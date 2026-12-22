/**
 * Luthesca — web shell app version.
 *
 * The server is the source of truth (`CARGO_PKG_VERSION`, currently 0.1.6).
 * It is reported by the `/api/v1/events` SSE `hello` payload (recorded by
 * `app.js` in `window.__luthesca.debug.sseHello`) and by
 * `GET /api/v1/admin/diagnostics`; `/api/v1/api-docs` carries it too. Before
 * any of those arrive, fall back to the release this shell shipped with so
 * the UI never renders a stale placeholder or an empty string.
 *
 * Keeping the constant in one module (rather than duplicating it in
 * `app.js` and `settings.js`) means a release bump only touches this file.
 */

/** Build-time fallback matching `server/Cargo.toml` (workspace version). */
export const APP_VERSION = "0.1.6";

function cleanVersion(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim().replace(/^v/i, "");
  return trimmed === "" ? null : trimmed;
}

/**
 * Resolve the current app version: the server-reported version when already
 * observed, otherwise the bundled fallback.
 *
 * @returns {string}
 */
export function appVersion() {
  try {
    const debug = globalThis.window?.__luthesca?.debug ?? {};
    const fromSse = cleanVersion(debug.sseHello?.version);
    if (fromSse) return fromSse;
    const fromDiagnostics = cleanVersion(debug.admin?.diagnostics?.version ?? debug.admin?.diagnostics?.diagnostics?.version);
    if (fromDiagnostics) return fromDiagnostics;
  } catch {
    /* debug surface is best-effort diagnostic state */
  }
  return APP_VERSION;
}

/** `v0.1.6` badge text; used by API reference and settings. */
export function appVersionLabel() {
  return `v${appVersion()}`;
}

export default appVersion;
