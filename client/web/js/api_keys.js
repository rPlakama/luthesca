/**
 * Luthesca — API-key management client (personal keys + admin policy).
 *
 * Personal endpoints are browser-session only and cookie/CSRF protected:
 *   GET    /api/v1/api-keys
 *   POST   /api/v1/api-keys
 *   DELETE /api/v1/api-keys/{id}
 *   POST   /api/v1/api-keys/{id}/rotate
 *   GET    /api/v1/client/me
 *
 * Admin endpoints:
 *   GET    /api/v1/admin/api/settings
 *   PATCH  /api/v1/admin/api/settings
 *   GET    /api/v1/admin/api/keys
 *   POST   /api/v1/admin/api/keys/{id}
 */

import { requestData } from "./api.js";

const enc = (value) => encodeURIComponent(String(value));

export const apiKeys = {
  list: (options = {}) => requestData("/api-keys", options),
  create: (payload, options = {}) => requestData("/api-keys", { ...options, method: "POST", body: payload }),
  revoke: (id, options = {}) => requestData(`/api-keys/${enc(id)}`, { ...options, method: "DELETE" }),
  rotate: (id, options = {}) => requestData(`/api-keys/${enc(id)}/rotate`, { ...options, method: "POST", body: {} }),
  me: (options = {}) => requestData("/client/me", options),
  docs: (options = {}) => requestData("/api-docs", options),
};

export const adminApi = {
  getSettings: (options = {}) => requestData("/admin/api/settings", options),
  patchSettings: (payload, options = {}) => requestData("/admin/api/settings", { ...options, method: "PATCH", body: payload }),
  listKeys: (query = {}, options = {}) => requestData("/admin/api/keys", { ...options, query }),
  revokeKey: (id, options = {}) => requestData(`/admin/api/keys/${enc(id)}`, { ...options, method: "POST", body: {} }),
};

export default apiKeys;
