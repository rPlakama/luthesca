/**
 * AO3 session handoff UI helper.
 *
 * Routes pasted `Copy as cURL` commands and explicit handoff JSON payloads
 * (Track A WebView / Manifest V3 extension) to `POST /api/v1/ao3/session/handoff`,
 * while keeping existing cookie.txt / Cookie-Editor JSON imports on the cookie
 * import endpoint.
 */

import { api } from "../api.js";

export function parseAo3HandoffInput(raw) {
  const text = String(raw ?? "").trim();
  if (!text) return null;
  if (/^curl(?:\.exe)?\s/i.test(text)) return { curl_command: text };
  if (!text.startsWith("{")) return null;
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
  const wrapped = typeof parsed.curl === "string"
    || typeof parsed.curl_command === "string"
    || typeof parsed.curlCommand === "string"
    || typeof parsed.session === "string"
    || (parsed.session && typeof parsed.session === "object");
  const direct = typeof parsed.user_agent === "string"
    || typeof parsed.userAgent === "string"
    || typeof parsed.source === "string"
    || typeof parsed.csrf_token === "string"
    || typeof parsed.csrfToken === "string"
    || parsed.is_authenticated !== undefined
    || parsed.isAuthenticated !== undefined;
  return wrapped || direct ? parsed : null;
}

export async function importOrHandoffAo3Source(raw, usernameHint) {
  const text = String(raw ?? "").trim();
  const handoff = parseAo3HandoffInput(text);
  if (handoff) {
    if (usernameHint) handoff.username_hint = usernameHint;
    await api.ao3.session.handoff(handoff);
    return "handoff";
  }
  const payload = usernameHint ? { cookies: text, username_hint: usernameHint } : { cookies: text };
  await api.ao3.session.importCookies(payload);
  return "cookies";
}
