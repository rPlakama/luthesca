/**
 * Luthesca — In-app API reference page (`/api`).
 *
 * Renders the server's embedded `docs/api.md` (single source of truth via
 * `GET /api/v1/api-docs`) alongside live instance details: actual base URL,
 * active API policy, and copyable `curl` snippets.
 */

import { apiKeys } from "../api_keys.js";
import { badge, button, clear, errorState, h } from "./ui.js";

const DEFAULT_EXAMPLE_ORIGIN = "http://127.0.0.1:8088";

async function copyText(text, trigger, ctx, okLabel = "Copied") {
  try {
    await navigator.clipboard.writeText(text);
    const prev = trigger.textContent;
    trigger.textContent = okLabel;
    window.setTimeout(() => {
      if (trigger.isConnected) trigger.textContent = prev;
    }, 1600);
  } catch {
    ctx.shell?.notify?.("Could not access clipboard");
  }
}

function buildQuickStartCard(origin, policy, version, ctx) {
  const apiBase = `${origin}/api/v1`;
  const curlCmd = `curl -sS "${apiBase}/client/me" \\\n  -H "Authorization: Bearer $LUTHESCA_TOKEN"`;

  const card = h("section", { class: "settings-card api-docs__live" });
  const header = h("div", { class: "api-docs__live-head" },
    h("div", {},
      h("h2", { class: "settings-card__title", text: "This instance" }),
      h("p", {
        class: "settings-card__subtitle",
        text: "Live base URL and active policy for this Luthesca server.",
      }),
    ),
    h("div", { class: "cluster" },
      policy?.enabled === false ? badge("API disabled") : badge("API enabled", "primary"),
      version ? badge(`v${version}`) : null,
    ),
  );

  const policyItems = policy
    ? [
        ["Base URL", apiBase],
        ["Rate limit", `${policy.max_requests_per_minute} req/min per key`],
        ["Max active keys", `${policy.max_keys_per_account} per account`],
        [
          "Default expiry",
          policy.default_expiry_days === 0 ? "Never" : `${policy.default_expiry_days} days`,
        ],
      ]
    : [["Base URL", apiBase]];

  const stats = h("dl", { class: "cache-stats api-docs__stats" });
  for (const [label, value] of policyItems) {
    stats.append(h("div", {}, h("dt", { text: label }), h("dd", { text: value })));
  }

  const copyBaseBtn = button("Copy base URL", {
    variant: "tonal",
    icon: "copy",
    onClick: () => { void copyText(apiBase, copyBaseBtn, ctx); },
  });
  const copyCurlBtn = button("Copy curl", {
    variant: "text",
    icon: "copy",
    onClick: () => { void copyText(curlCmd, copyCurlBtn, ctx); },
  });

  const quickPre = h("div", { class: "api-docs__code-wrap" },
    h("div", { class: "api-docs__code-bar" },
      h("span", { class: "api-docs__code-lang", text: "sh · quick check" }),
      copyCurlBtn,
    ),
    h("pre", { class: "api-docs__pre" }, h("code", { text: curlCmd })),
  );

  card.append(header, stats, quickPre, h("div", { class: "page-actions" }, copyBaseBtn));
  return card;
}

function hydrateArticle(html, origin, ctx) {
  const article = h("article", { class: "api-docs__article settings-card" });
  const parsed = new DOMParser().parseFromString(html || "", "text/html");
  for (const node of [...parsed.body.childNodes]) {
    article.append(document.importNode(node, true));
  }

  // Replace placeholder localhost URL with this instance's origin and add Copy buttons.
  for (const pre of article.querySelectorAll("pre.api-docs__pre")) {
    const code = pre.querySelector("code");
    if (code && origin && origin !== DEFAULT_EXAMPLE_ORIGIN && code.textContent?.includes(DEFAULT_EXAMPLE_ORIGIN)) {
      code.textContent = code.textContent.replaceAll(DEFAULT_EXAMPLE_ORIGIN, origin);
    }
    const lang = pre.getAttribute("data-lang") || "text";
    const text = code?.textContent ?? pre.textContent ?? "";
    const copyBtn = button("Copy", {
      variant: "text",
      icon: "copy",
      onClick: () => { void copyText(text.trimEnd(), copyBtn, ctx); },
    });
    const wrap = h("div", { class: "api-docs__code-wrap" },
      h("div", { class: "api-docs__code-bar" },
        h("span", { class: "api-docs__code-lang", text: lang }),
        copyBtn,
      ),
    );
    pre.replaceWith(wrap);
    wrap.append(pre);
  }

  // Smooth-scroll in-page anchor links without triggering the SPA router.
  for (const anchor of article.querySelectorAll('a[href^="#"]')) {
    anchor.addEventListener("click", (event) => {
      const id = anchor.getAttribute("href")?.slice(1);
      const target = id ? article.querySelector(`#${CSS.escape(id)}`) : null;
      if (!target) return;
      event.preventDefault();
      target.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  }

  return article;
}

function buildToc(tocEntries, article) {
  const aside = h("aside", { class: "api-docs__sidebar" });
  const nav = h("nav", { class: "api-docs__toc settings-card", attrs: { "aria-label": "On this page" } });
  const filterInput = h("input", {
    class: "text-field api-docs__filter",
    type: "search",
    attrs: {
      placeholder: "Filter sections…",
      "aria-label": "Filter API reference sections",
      autocomplete: "off",
    },
  });
  const list = h("ul", { class: "api-docs__toc-list" });
  const links = [];

  for (const entry of tocEntries) {
    const link = h("a", {
      class: entry.level === 3 ? "api-docs__toc-link api-docs__toc-link--sub" : "api-docs__toc-link",
      href: `#${entry.id}`,
      text: entry.title,
    });
    link.addEventListener("click", (event) => {
      event.preventDefault();
      const target = article.querySelector(`#${CSS.escape(entry.id)}`);
      if (target) {
        target.scrollIntoView({ behavior: "smooth", block: "start" });
      }
    });
    const item = h("li", { class: "api-docs__toc-item" }, link);
    list.append(item);
    links.push({ item, title: entry.title.toLowerCase(), id: entry.id, link });
  }

  filterInput.addEventListener("input", () => {
    const query = filterInput.value.trim().toLowerCase();
    for (const row of links) {
      row.item.hidden = Boolean(query) && !row.title.includes(query);
    }
  });

  nav.append(
    h("h2", { class: "api-docs__toc-title", text: "Contents" }),
    filterInput,
    list,
  );
  aside.append(nav);
  return aside;
}

export async function renderApiDocs(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page api-docs-page" });

  const actions = h("div", { class: "page-actions" },
    button("Manage keys", {
      variant: "filled",
      icon: "key",
      onClick: () => ctx.navigate("/settings"),
    }),
  );
  if (ctx.account?.role === "admin") {
    actions.append(button("Admin policy", {
      variant: "tonal",
      icon: "admin",
      onClick: () => ctx.navigate("/admin"),
    }));
  }

  const header = h("header", { class: "page-header" },
    h("div", { class: "page-header__text" },
      h("h1", { class: "page-title", text: "API reference" }),
      h("p", {
        class: "page-subtitle",
        text: "Bearer API keys, scopes, endpoints, pagination and examples.",
      }),
    ),
    actions,
  );

  const body = h("div", { class: "stack" },
    h("p", { class: "muted", text: "Loading API documentation…" }),
  );
  page.append(header, body);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("API reference");

  let data;
  try {
    data = await apiKeys.docs({ signal: ctx.signal });
  } catch (error) {
    if (error?.name === "AbortError") return;
    clear(body);
    body.append(errorState({
      title: "Could not load API reference",
      text: error?.message || "Unexpected response from the server.",
      onRetry: () => { void renderApiDocs(ctx); },
    }));
    return;
  }

  if (data?.markdown) {
    const copyMdBtn = button("Copy Markdown", {
      variant: "text",
      icon: "copy",
      onClick: () => { void copyText(data.markdown, copyMdBtn, ctx); },
    });
    actions.append(copyMdBtn);
  }

  clear(body);
  const origin = window.location.origin;
  body.append(buildQuickStartCard(origin, data?.policy ?? null, data?.version ?? "", ctx));

  const article = hydrateArticle(data?.html ?? "", origin, ctx);
  const toc = Array.isArray(data?.toc) ? data.toc : [];
  const layout = h("div", { class: "api-docs__layout" });
  if (toc.length > 0) {
    layout.append(buildToc(toc, article));
  }
  layout.append(article);
  body.append(layout);
}
