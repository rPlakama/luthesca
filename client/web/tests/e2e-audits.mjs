/**
 * Luthesca T4.3 — static + contract audits for the shell E2E harness.
 *
 * Extracted from e2e-phases.mjs to respect the <800 LOC file ceiling. These
 * checks guard against drift the browser smoke cannot see:
 *   - source hygiene: <800 LOC per authored file, CSP-friendly index.html,
 *     endpoint coverage in api.js, router/shell contract markers;
 *   - fixture contract audit: no unexpected 4xx/5xx and every `/works` request
 *     uses a `sort` key the real Axum router accepts.
 *
 * Test-only module; never ships.
 */

import { readFile } from "node:fs/promises";
import path from "node:path";

const OWNED_SOURCE = [
  "client/web/index.html",
  "client/web/css/shell.css",
  "client/web/css/views.css",
  "client/web/css/surfaces.css",
  "client/web/js/api.js",
  "client/web/js/api_catalog.js",
  "client/web/js/api_ao3.js",
  "client/web/js/api_admin.js",
  "client/web/js/router.js",
  "client/web/js/shell.js",
  "client/web/js/app.js",
  "client/web/js/components.js",
  "client/web/js/views/ui.js",
  "client/web/js/views/theme.js",
  "client/web/js/views/css_tokens.js",
  "client/web/js/views/version.js",
  "client/web/js/views/wasm-client.js",
  "client/web/js/views/virtual-grid.js",
  "client/web/js/views/normalize.js",
  "client/web/js/views/auth.js",
  "client/web/js/views/home.js",
  "client/web/js/views/shelf.js",
  "client/web/js/views/library.js",
  "client/web/js/views/series.js",
  "client/web/js/views/work_detail_hero.js",
  "client/web/js/views/series_detail.js",
  "client/web/js/views/likes.js",
  "client/web/js/views/translations.js",
  "client/web/js/views/reader.js",
  "client/web/js/reader_edge_pull.js",
  "client/web/js/worker_night.js",
  "client/web/js/views/search.js",
  "client/web/js/views/admin.js",
  "client/web/js/views/settings.js",
  "client/web/js/views/collections.js",
  "client/web/js/views/history.js",
  "client/web/js/views/notfound.js",
  "client/web/js/routes/index.js",
  "client/web/css/ao3.css",
  "client/web/css/ao3_hub.css",
  "client/web/css/reader_edge_pull.css",
  "client/web/tests/e2e-library-phase.mjs",
  "client/web/tests/e2e-series-phase.mjs",
  "client/web/tests/e2e-library-separation.mjs",
  "client/web/tests/e2e-admin-libraries.mjs",
  "client/web/tests/e2e-fixture_handlers.mjs",
  "client/web/tests/reader_novel_shell_phase.mjs",
  "client/web/tests/shell-e2e.mjs",
  "client/web/tests/e2e-phases.mjs",
  "client/web/tests/e2e-fixture.mjs",
  "client/web/tests/e2e-fixture-support.mjs",
  "client/web/tests/e2e-home-phase.mjs",
  "client/web/tests/e2e-audits.mjs",
];

export async function checkSourceHygiene(check) {
  const repoRoot = path.resolve(path.dirname(new URL(import.meta.url).pathname), "..", "..", "..");
  const locs = [];
  let overflow = null;
  for (const relative of OWNED_SOURCE) {
    const body = await readFile(path.join(repoRoot, relative), "utf8");
    const loc = body.split("\n").length;
    locs.push({ relative, loc });
    if (loc >= 800) overflow = { relative, loc };
  }
  check(
    "every T4.3 source file stays under the 800 LOC modularity ceiling",
    overflow === null,
    overflow ? `${overflow.relative}: ${overflow.loc} LOC` : `max ${Math.max(...locs.map((entry) => entry.loc))} LOC / ${locs.length} files`,
  );

  const indexHtml = await readFile(path.join(repoRoot, "client/web/index.html"), "utf8");
  check(
    "index.html has no inline event handlers or inline style attributes (CSP-friendly)",
    !/\son[a-z]+\s*=/i.test(indexHtml) && !/\sstyle\s*=/i.test(indexHtml),
  );
  check(
    "index.html bootstraps <html data-theme> before app.js runs",
    /<html[^>]*data-theme="(dark|light)"/.test(indexHtml) && /<script type="module" src="\/js\/app\.js">/.test(indexHtml),
  );

  // The API layer was split into core/catalog/AO3/admin modules for the LOC
  // ceiling; the endpoint coverage audit must read all of them as one layer.
  const apiModules = ["api.js", "api_catalog.js", "api_ao3.js", "api_admin.js"];
  const apiSource = (await Promise.all(
    apiModules.map((name) => readFile(path.join(repoRoot, "client/web/js", name), "utf8")),
  )).join("\n");
  const endpoints = [
    "/setup", "/auth/login", "/auth/logout", "/auth/me", "/libraries", "/works",
    "/progress/", "/bookmarks", "/collections", "/prefs", "/search",
    "/admin/accounts", "/admin/scan", "/admin/flush", "/admin/diagnostics", "/events",
  ];
  const missing = endpoints.filter((endpoint) => !apiSource.includes(endpoint));
  check("api.js covers every §3.2 endpoint family", missing.length === 0, missing.join(", "));
  check(
    "api.js uses same-origin credentials, X-Luthesca-CSRF and ETag revalidation",
    apiSource.includes('credentials: "same-origin"') && apiSource.includes("X-Luthesca-CSRF") && apiSource.includes("If-None-Match"),
  );

  const routerSource = await readFile(path.join(repoRoot, "client/web/js/router.js"), "utf8");
  const shellSource = await readFile(path.join(repoRoot, "client/web/js/shell.js"), "utf8");
  check("router implements history-based navigation + guards", routerSource.includes("pushState") && routerSource.includes("popstate") && routerSource.includes("guards"));
  check("shell implements the three M3 navigation surfaces", shellSource.includes("nav-rail") && shellSource.includes("nav-drawer") && shellSource.includes("bottom-nav"));
}

/**
 * Guards against client↔server drift the browser smoke cannot see:
 *   - every fixture API response is 2xx/304 or one of the documented expected
 *     statuses (boot 401, wrong-password/disabled-login 401, /history 404);
 *   - every `/api/v1/works` request sends a server-accepted `sort` key and the
 *     UI actually exercised `sort=updated` (the "Recent" order).
 */
export async function checkFixtureContractAudit({ fixture, check }) {
  if (!fixture) return;
  const acceptedSorts = new Set(["title", "added", "updated", "series"]);
  const allowedStatus = (entry) => {
    if (entry.status < 400) return true;
    if (entry.status === 401 && entry.path === "/api/v1/auth/me") return true;
    if (entry.status === 401 && entry.path === "/api/v1/auth/login") return true;
    if (entry.status === 404 && entry.path === "/api/v1/history") return true;
    if (entry.status === 410 && entry.path === "/api/v1/setup") return true;
    return false;
  };
  const apiCalls = fixture.state.requests.filter((entry) => entry.path.startsWith("/api/"));
  const unexpected = apiCalls.filter((entry) => !allowedStatus(entry));
  check(
    "no unexpected 4xx/5xx on any fixture API call (sort validation enforced)",
    unexpected.length === 0,
    unexpected.slice(0, 5).map((entry) => `${entry.status} ${entry.method} ${entry.path}${entry.query ?? ""}`).join(" | "),
  );

  const workRequests = apiCalls.filter((entry) => entry.method === "GET" && entry.path === "/api/v1/works");
  const sorts = workRequests.map((entry) => new URLSearchParams(entry.query ?? "").get("sort")).filter(Boolean);
  const invalid = sorts.filter((sort) => !acceptedSorts.has(sort));
  check(
    "every catalog request uses a server-accepted sort key",
    invalid.length === 0 && sorts.includes("updated"),
    invalid.length > 0 ? `invalid: ${[...new Set(invalid)].join(", ")}` : `used: ${[...new Set(sorts)].join(", ")}`,
  );
}
