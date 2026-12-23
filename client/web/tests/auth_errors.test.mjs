#!/usr/bin/env node
/**
 * Pure-Node regression gate for the `/login` error mapping.
 *
 * The sign-in form used to print "This account is disabled" for every HTTP 403,
 * even though the server reserves 401 for disabled accounts and returns 403
 * only for browser-boundary rejections (`cross_origin_blocked`,
 * `csrf_rejected`, role/ACL). This test pins the mapping so a scheme/Host
 * mismatch or stale CSRF token can never again masquerade as a disabled admin.
 *
 * Run from the repo root:
 *   nix develop -c node client/web/tests/auth_errors.test.mjs
 */
import assert from "node:assert/strict";
import { errorMessage, registerErrorMessage } from "../js/views/auth.js";

const cases = [
  [{ status: 401 }, /invalid username or password/i],
  [{ status: 401 }, /may be disabled/i],
  [{ status: 403, code: "cross_origin_blocked" }, /rejected this page's origin/i],
  [{ status: 403, code: "cross_origin_blocked" }, /server\.base_url/i],
  [{ status: 403, code: "csrf_rejected" }, /session token was out of date/i],
  [{ status: 403, code: "csrf_rejected" }, /reload the page/i],
  [{ status: 403, code: "account_disabled" }, /account is disabled/i],
  [{ status: 403, code: "forbidden", message: "forbidden" }, /forbidden/i],
  [{ status: 429, retryAfterMs: 7000 }, /retry in 7s/i],
  [{ status: 410 }, /setup locked/i],
  [{ status: 0 }, /cannot reach/i],
  [{ status: 500 }, /internal error/i],
];

for (const [error, pattern] of cases) {
  const message = errorMessage(error);
  assert.match(message, pattern, `${JSON.stringify(error)} -> ${message}`);
}

// A policy 403 must never claim the account is disabled unless the server
// explicitly says so; a generic 403 falls back to the server's message.
for (const code of ["cross_origin_blocked", "csrf_rejected", "forbidden", "api_keys_disabled"]) {
  const message = errorMessage({ status: 403, code, message: code });
  assert.doesNotMatch(message, /account is disabled/i, `${code} -> ${message}`);
}

const disabled = errorMessage({ status: 403, code: "account_disabled" });
assert.match(disabled, /ask an administrator to re-enable it/i);

// The register card had the same blanket-403 problem ("registration is
// disabled" for any 403). Only `registration_disabled` may claim that.
assert.match(
  registerErrorMessage({ status: 403, code: "registration_disabled" }),
  /self-service registration is currently disabled/i,
);
assert.match(
  registerErrorMessage({ status: 403, code: "cross_origin_blocked" }),
  /rejected this page's origin/i,
);
assert.match(
  registerErrorMessage({ status: 403, code: "csrf_rejected" }),
  /session token was out of date/i,
);
for (const code of ["cross_origin_blocked", "csrf_rejected", "forbidden"]) {
  const message = registerErrorMessage({ status: 403, code, message: code });
  assert.doesNotMatch(message, /self-service registration is currently disabled/i, `${code} -> ${message}`);
}

console.log(`auth_errors: ${cases.length + 10} assertions passed`);
