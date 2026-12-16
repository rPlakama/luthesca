/**
 * Luthesca — AO3 Account / Session view (`/ao3/session`) + shared AO3 UI helpers.
 *
 * Manages per-account AO3 authentication via cookie import (recommended) or
 * username/password login, displays session state & pseuds, and provides local
 * AO3 sign-out. Also exports shared, strict-CSP-safe helpers used by the other
 * `/ao3/*` views (`renderSanitizedHtml`, `confirmActionDialog`, `openBookmarkDialog`,
 * `normalizeSession`, `normalizeAo3Work`, `renderSessionBanner`, `ao3ErrorText`).
 *
 * No bundler, no framework, no inline handlers, no untrusted innerHTML.
 */

import { api } from "../api.js";
import { badge, button, clear, errorState, formatTime, h, svg } from "./ui.js";
import { importOrHandoffAo3Source } from "./ao3_session_handoff.js";

const ALLOWED_HTML_TAGS = new Set([
  "P", "BR", "EM", "I", "STRONG", "B", "U", "S", "DEL", "INS", "MARK",
  "BLOCKQUOTE", "UL", "OL", "LI", "HR", "H1", "H2", "H3", "H4", "H5", "H6",
  "SPAN", "DIV", "PRE", "CODE", "SUB", "SUP", "Q", "CITE", "ABBR", "A",
  "DL", "DT", "DD", "TABLE", "THEAD", "TBODY", "TR", "TH", "TD", "SMALL",
]);

/** User-facing error text for AO3 API calls. */
export function ao3ErrorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 401) return "Your Luthesca session expired — sign in again.";
  if (error.status === 403) return error.message || "This AO3 action is not permitted right now.";
  if (error.status === 404) return error.message || "The requested AO3 resource was not found.";
  if (error.status === 429) {
    const secs = error.retryAfterMs ? Math.max(1, Math.ceil(error.retryAfterMs / 1000)) : null;
    return secs
      ? `AO3 rate limit active — try again in ${secs}s.`
      : (error.message || "AO3 rate limit active — please wait a moment and try again.");
  }
  if (error.status === 502 || error.status === 503 || error.status === 504) {
    return error.message || "AO3 is temporarily unreachable or returned an upstream error.";
  }
  if (error.status === 0) return "The Luthesca server is unreachable.";
  return error.message || "Unexpected response from the server.";
}

/** Normalizes `GET /api/v1/ao3/session` into a consistent shape. */
export function normalizeSession(raw) {
  const src = raw?.session && typeof raw.session === "object" ? raw.session : (raw ?? {});
  const state = String(src.state ?? "logged-out").toLowerCase();
  const pseuds = Array.isArray(src.pseuds)
    ? src.pseuds.map((p) => (typeof p === "string" ? { name: p, id: null } : {
      id: p?.id ?? p?.pseud_id ?? null,
      name: String(p?.name ?? p?.pseud ?? ""),
      isDefault: Boolean(p?.is_default ?? p?.isDefault),
    })).filter((p) => p.name)
    : [];
  const username = src.ao3_username ?? src.ao3Username ?? src.username ?? null;
  return {
    accountId: src.account_id ?? src.accountId ?? null,
    username: username ? String(username) : null,
    state,
    usable: state !== "logged-out" && Boolean(username),
    pseuds,
    updatedAt: src.updated_at ?? src.updatedAt ?? null,
    verifiedAt: src.verified_at ?? src.verifiedAt ?? null,
    hasStoredCredentials: Boolean(src.has_stored_credentials ?? src.hasStoredCredentials),
  };
}

/** Normalizes an AO3 work object from cached/search/detail endpoints. */
export function normalizeAo3Work(raw) {
  if (!raw || typeof raw !== "object") return null;
  const src = raw.work && typeof raw.work === "object" ? raw.work : raw;
  const id = String(src.ao3_id ?? src.ao3_work_id ?? src.ao3WorkId ?? src.work_id ?? src.id ?? "").trim();
  if (!id) return null;
  const authors = Array.isArray(src.authors)
    ? src.authors.map(String).filter(Boolean)
    : (src.author ? [String(src.author)] : []);
  const chaptersRaw = Array.isArray(src.chapters) ? src.chapters : [];
  const chapterCount = Number(src.chapter_count ?? src.chapterCount ?? chaptersRaw.length ?? 1) || 1;
  const expectedChapters = src.expected_chapters ?? src.expectedChapters ?? null;
  return {
    id,
    title: String(src.title ?? `Work ${id}`),
    authors,
    authorLine: authors.length > 0 ? authors.join(", ") : "Anonymous",
    summary: src.summary_html ?? src.summaryHtml ?? src.summary ?? null,
    rating: src.rating ? String(src.rating) : null,
    warnings: asStringList(src.warnings ?? src.archive_warnings),
    categories: asStringList(src.categories),
    fandoms: asStringList(src.fandoms),
    relationships: asStringList(src.relationships),
    characters: asStringList(src.characters),
    additionalTags: asStringList(src.additional_tags ?? src.additionalTags ?? src.freeform_tags ?? src.tags),
    language: src.language ? String(src.language) : null,
    publishedAt: src.published_at ?? src.publishedAt ?? null,
    updatedAt: src.updated_at ?? src.updatedAt ?? src.revised_at ?? null,
    complete: typeof src.complete === "boolean" ? src.complete : (src.completed ?? null),
    wordCount: numOrNull(src.word_count ?? src.wordCount ?? src.words),
    kudos: numOrNull(src.kudos ?? src.kudos_count ?? src.kudosCount),
    commentCount: numOrNull(src.comment_count ?? src.commentCount ?? src.comments),
    hits: numOrNull(src.hits),
    bookmarks: numOrNull(src.bookmarks ?? src.bookmarks_count ?? src.bookmarksCount),
    chapterCount,
    expectedChapters: expectedChapters !== null && expectedChapters !== undefined ? Number(expectedChapters) || null : null,
    chapters: chaptersRaw.map((ch, i) => ({
      index: Number(ch?.index ?? ch?.chapter_idx ?? ch?.chapterIdx ?? i + 1) || (i + 1),
      title: ch?.title ? String(ch.title) : `Chapter ${Number(ch?.index ?? ch?.chapter_idx ?? i + 1) || (i + 1)}`,
      ao3Id: ch?.ao3_id ?? ch?.ao3Id ?? null,
    })),
    restricted: Boolean(src.restricted),
    commentFormPresent: src.comment_form_present !== undefined ? Boolean(src.comment_form_present) : true,
    progress: src.progress ?? raw.progress ?? null,
    userState: {
      kudosed: Boolean(src.kudosed ?? raw.user_state?.kudosed ?? src.user_state?.kudosed),
      subscribed: Boolean(src.subscribed ?? raw.user_state?.subscribed ?? src.user_state?.subscribed),
      markedForLater: Boolean(src.marked_for_later ?? raw.user_state?.marked_for_later ?? src.user_state?.marked_for_later),
      bookmarkId: src.bookmark_id ?? raw.user_state?.bookmark_id ?? src.user_state?.bookmark_id ?? null,
      bookmark: src.bookmark ?? raw.user_state?.bookmark ?? src.user_state?.bookmark ?? null,
    },
    cachedAt: src.cached_at ?? src.cachedAt ?? null,
  };
}

function asStringList(value) {
  if (Array.isArray(value)) return value.map((v) => String(v ?? "").trim()).filter(Boolean);
  return [];
}

function numOrNull(value) {
  if (value === null || value === undefined || value === "") return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

/**
 * Safely renders server-sanitized AO3 HTML (summaries, author notes, comments)
 * into `container` using `DOMParser` and an explicit tag/attribute allowlist.
 * Never assigns `innerHTML` and strips inline `style`, scripts, and `on*` attrs.
 */
export function renderSanitizedHtml(container, html) {
  clear(container);
  const raw = String(html ?? "").trim();
  if (!raw) return container;
  if (typeof DOMParser !== "function") {
    container.textContent = raw;
    return container;
  }
  const doc = new DOMParser().parseFromString(raw, "text/html");
  const frag = document.createDocumentFragment();
  for (const child of Array.from(doc.body.childNodes)) {
    const clean = cloneSafeNode(child);
    if (clean) frag.append(clean);
  }
  container.append(frag);
  return container;
}

function cloneSafeNode(node) {
  if (node.nodeType === Node.TEXT_NODE) {
    return document.createTextNode(node.nodeValue ?? "");
  }
  if (node.nodeType !== Node.ELEMENT_NODE) return null;
  const tag = node.tagName.toUpperCase();
  if (tag === "SCRIPT" || tag === "STYLE" || tag === "IFRAME" || tag === "OBJECT" || tag === "EMBED") {
    return null;
  }
  if (!ALLOWED_HTML_TAGS.has(tag)) {
    const frag = document.createDocumentFragment();
    for (const child of Array.from(node.childNodes)) {
      const clean = cloneSafeNode(child);
      if (clean) frag.append(clean);
    }
    return frag;
  }
  const el = document.createElement(tag.toLowerCase());
  if (tag === "A") {
    const href = node.getAttribute("href") ?? "";
    if (/^(https?:\/\/|\/)/i.test(href.trim())) {
      el.setAttribute("href", href.trim());
      if (/^https?:\/\//i.test(href.trim())) {
        el.setAttribute("target", "_blank");
        el.setAttribute("rel", "noopener noreferrer");
      }
    }
  } else if (tag === "ABBR") {
    const title = node.getAttribute("title");
    if (title) el.setAttribute("title", title);
  }
  for (const child of Array.from(node.childNodes)) {
    const clean = cloneSafeNode(child);
    if (clean) el.append(clean);
  }
  return el;
}

/**
 * Opens a confirmation `<dialog>` naming the target before performing a write.
 * Supports optional input fields (`extraFields`) for comments/bookmarks.
 * Resolves to `{ confirmed: true, values }` or `{ confirmed: false }`.
 */
export function confirmActionDialog({
  title = "Confirm action",
  message = "",
  targetLabel = "",
  confirmText = "Confirm",
  destructive = false,
  extraFields = [],
} = {}) {
  return new Promise((resolve) => {
    const dialog = h("dialog", { class: "dialog ao3-dialog", attrs: { "aria-labelledby": "ao3-confirm-title" } });
    const inputs = new Map();
    const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
    const body = h("div", { class: "dialog__body stack" });

    if (targetLabel) {
      body.append(h("p", { class: "ao3-confirm__target", text: targetLabel }));
    }
    if (message) {
      body.append(h("p", { class: "muted", text: message }));
    }

    for (const field of extraFields) {
      const id = `ao3-confirm-${field.name}`;
      if (field.type === "checkbox") {
        const input = h("input", { id, type: "checkbox" });
        input.checked = Boolean(field.value);
        inputs.set(field.name, { field, input });
        body.append(
          h("label", { class: "ao3-checkbox-row", attrs: { for: id } }, input, h("span", { text: field.label })),
        );
      } else if (field.type === "textarea") {
        const input = h("textarea", {
          class: "textarea-field",
          id,
          attrs: { placeholder: field.placeholder ?? "", rows: String(field.rows ?? 4) },
        });
        input.value = String(field.value ?? "");
        inputs.set(field.name, { field, input });
        body.append(
          h("div", { class: "field" },
            h("label", { class: "field__label", attrs: { for: id }, text: field.label }),
            input,
          ),
        );
      } else {
        const input = h("input", {
          class: "text-field",
          id,
          type: field.type ?? "text",
          attrs: { placeholder: field.placeholder ?? "" },
        });
        input.value = String(field.value ?? "");
        inputs.set(field.name, { field, input });
        body.append(
          h("div", { class: "field" },
            h("label", { class: "field__label", attrs: { for: id }, text: field.label }),
            input,
          ),
        );
      }
    }

    body.append(errorBox);

    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      if (dialog.open) dialog.close();
      dialog.remove();
      resolve(result);
    };

    const confirmBtn = button(confirmText, {
      variant: destructive ? "outlined" : "filled",
      className: destructive ? "ao3-btn--danger" : "",
      onClick: () => {
        const values = {};
        for (const [name, { field, input }] of inputs.entries()) {
          const val = field.type === "checkbox" ? Boolean(input.checked) : String(input.value ?? "").trim();
          if (field.required && !val) {
            errorBox.textContent = field.requiredMessage || `${field.label} is required.`;
            errorBox.hidden = false;
            input.focus();
            return;
          }
          values[name] = val;
        }
        finish({ confirmed: true, values });
      },
    });

    dialog.append(
      h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "ao3-confirm-title", text: title })),
      body,
      h("div", { class: "dialog__actions" },
        button("Cancel", { variant: "text", onClick: () => finish({ confirmed: false }) }),
        confirmBtn,
      ),
    );
    dialog.addEventListener("cancel", (event) => {
      event.preventDefault();
      finish({ confirmed: false });
    });
    document.body.append(dialog);
    dialog.showModal();
  });
}

/**
 * Confirmation dialog for creating, editing, or deleting an AO3 bookmark.
 * Always names the target work before sending the write request.
 */
export async function openBookmarkDialog(ctx, work, { onChanged } = {}) {
  const existingId = work.userState?.bookmarkId ?? work.userState?.bookmark?.id ?? null;
  const existing = work.userState?.bookmark ?? {};
  const isEdit = Boolean(existingId);

  const res = await confirmActionDialog({
    title: isEdit ? "Update AO3 bookmark" : "Bookmark on AO3",
    targetLabel: `Target work: “${work.title}” (#${work.id})`,
    message: isEdit
      ? "Review your changes before updating this bookmark on AO3."
      : "This will create a bookmark on your AO3 account.",
    confirmText: isEdit ? "Save bookmark" : "Create bookmark",
    extraFields: [
      { name: "notes", type: "textarea", label: "Bookmark notes", value: existing.notes ?? "", placeholder: "Optional notes…", rows: 3 },
      { name: "tags", type: "text", label: "Your tags (comma-separated)", value: Array.isArray(existing.tags) ? existing.tags.join(", ") : (existing.tags ?? ""), placeholder: "e.g. reread, favorite" },
      { name: "private", type: "checkbox", label: "Private bookmark", value: Boolean(existing.private) },
      { name: "rec", type: "checkbox", label: "Recommend (Rec)", value: Boolean(existing.rec) },
    ],
  });
  if (!res.confirmed) return null;

  const tags = res.values.tags
    ? res.values.tags.split(",").map((t) => t.trim()).filter(Boolean)
    : [];
  const payload = {
    notes: res.values.notes || "",
    tags,
    private: Boolean(res.values.private),
    rec: Boolean(res.values.rec),
  };

  try {
    const out = isEdit
      ? await api.ao3.updateBookmark(existingId, payload)
      : await api.ao3.bookmark(work.id, payload);
    ctx.shell.notify(isEdit ? "AO3 bookmark updated" : "Bookmarked on AO3");
    onChanged?.(out);
    return out;
  } catch (error) {
    ctx.shell.notify(ao3ErrorText(error), { error: true });
    return null;
  }
}

/** Runs `POST /api/v1/ao3/session/ping` and returns a normalized `{ ok, message, latencyMs, verifiedAt }`. */
export async function runAo3Ping() {
  const res = await api.ao3.session.ping();
  const ping = res?.ping ?? res ?? {};
  const ok = Boolean(ping.ok);
  const latencyMs = Number.isFinite(Number(ping.latency_ms)) ? Math.round(Number(ping.latency_ms)) : null;
  const baseMsg = String(ping.message || (ok ? "AO3 connection OK" : "AO3 connection check failed"));
  const text = latencyMs !== null ? `${baseMsg} (${latencyMs} ms)` : baseMsg;
  return { ok, message: baseMsg, text, latencyMs, verifiedAt: ping.verified_at ?? null };
}

/** Renders a non-blocking "Sign in to AO3" banner when not signed in. */
export function renderSessionBanner(session, ctx) {
  if (session?.usable) return null;
  const stateText = "Sign in to AO3 to access restricted works, personal lists, and reader actions.";
  return h("aside", { class: "ao3-banner", attrs: { role: "status" } },
    h("div", { class: "ao3-banner__content" },
      svg("info"),
      h("div", { class: "ao3-banner__text" },
        h("strong", { text: "Browsing AO3 anonymously" }),
        h("p", { class: "muted", text: stateText }),
      ),
    ),
    button("Sign in to AO3", {
      variant: "tonal",
      icon: "account",
      onClick: () => ctx.navigate("/ao3/session"),
    }),
  );
}

function sessionStateBadge(state) {
  switch (state) {
    case "active": return badge("Active", "ok");
    case "imported": return badge("Imported", "ok");
    case "session-incomplete": return badge("Incomplete", "warn");
    case "blocked": return badge("Blocked", "error");
    default: return badge("Signed out");
  }
}

/** Renders `/ao3/session` — AO3 account status, cookie import, and password login. */
export async function renderAo3Session(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page ao3-page" });
  ctx.root.append(view);
  view.append(page);
  ctx.setTitle("AO3 Account");

  const header = h("header", { class: "page-header" },
    h("div", { class: "page-header__text" },
      h("h1", { class: "page-title", text: "AO3 Account" }),
      h("p", { class: "page-subtitle", text: "Connect your Archive of Our Own account for restricted works, live lists, and optional reader writes." }),
    ),
    h("div", { class: "page-actions" },
      button("Back to AO3", { variant: "outlined", icon: "back", onClick: () => ctx.navigate("/ao3") }),
    ),
  );
  const content = h("div", { class: "stack" });
  page.append(header, content);

  async function load() {
    clear(content);
    content.append(h("p", { class: "muted", text: "Checking AO3 session…" }));
    let session;
    try {
      const raw = await api.ao3.session.get({ signal: ctx.signal });
      session = normalizeSession(raw);
    } catch (error) {
      if (error?.name === "AbortError") return;
      clear(content);
      content.append(errorState({
        title: "Could not check AO3 session",
        text: ao3ErrorText(error),
        onRetry: () => load(),
      }));
      return;
    }

    clear(content);

    // 1. Current session status card
    const statusCard = h("section", { class: "settings-card", attrs: { "aria-label": "AO3 session status" } });
    const storedNote = session.hasStoredCredentials
      ? "Stored securely for this Luthesca account — you can refresh your token anytime."
      : "Your AO3 cookies are encrypted per Luthesca account and stay saved until you log out.";
    const subtitleEl = h("p", {
      class: "settings-card__subtitle",
      text: session.verifiedAt
        ? `Last verified ${formatTime(session.verifiedAt)}. ${storedNote}`
        : storedNote,
    });
    const statusHead = h("div", { class: "ao3-row-between" },
      h("div", {},
        h("h2", { class: "settings-card__title", text: session.username ? `Signed in as ${session.username}` : "Not signed in to AO3" }),
        subtitleEl,
      ),
      sessionStateBadge(session.state),
    );
    statusCard.append(statusHead);

    if (session.pseuds.length > 0) {
      const pseudRow = h("div", { class: "ao3-chip-row" });
      for (const pseud of session.pseuds) {
        pseudRow.append(badge(pseud.isDefault ? `${pseud.name} (default)` : pseud.name));
      }
      statusCard.append(h("p", { class: "field__label", text: "Pseuds" }), pseudRow);
    }

    const pingStatusWrap = h("div", { class: "ao3-chip-row", attrs: { role: "status", "aria-live": "polite" }, hidden: true });
    statusCard.append(pingStatusWrap);

    const isSignedIn = session.state !== "logged-out";
    if (isSignedIn) {
      const pingBtn = button("Ping account", {
        variant: "tonal",
        icon: "check",
        onClick: async () => {
          pingBtn.disabled = true;
          clear(pingStatusWrap);
          pingStatusWrap.hidden = false;
          pingStatusWrap.append(h("span", { class: "muted", text: "Pinging AO3 account…" }));
          try {
            const r = await runAo3Ping();
            clear(pingStatusWrap);
            pingStatusWrap.append(
              badge(r.ok ? "Connected" : "Check failed", r.ok ? "ok" : "error"),
              h("span", { text: r.text }),
            );
            if (r.verifiedAt) subtitleEl.textContent = `Last verified ${formatTime(r.verifiedAt)}. ${storedNote}`;
            ctx.shell.notify(r.text, { error: !r.ok });
          } catch (error) {
            const msg = ao3ErrorText(error);
            clear(pingStatusWrap);
            pingStatusWrap.append(badge("Check failed", "error"), h("span", { text: msg }));
            ctx.shell.notify(msg, { error: true });
          } finally {
            pingBtn.disabled = false;
          }
        },
      });
      const tokenBtn = button("Get new token", {
        variant: "filled",
        icon: "refresh",
        onClick: async () => {
          tokenBtn.disabled = true;
          clear(pingStatusWrap);
          pingStatusWrap.hidden = false;
          pingStatusWrap.append(h("span", { class: "muted", text: "Requesting a new AO3 token…" }));
          try {
            const res = await api.ao3.session.refreshToken();
            const tok = res?.token ?? res ?? {};
            const msg = String(tok.message || "Obtained a new AO3 token");
            clear(pingStatusWrap);
            pingStatusWrap.append(
              badge("Token updated", "ok"),
              h("span", { text: msg }),
            );
            if (tok.verified_at) {
              subtitleEl.textContent = `Last verified ${formatTime(tok.verified_at)}. ${storedNote}`;
            }
            ctx.shell.notify(msg);
          } catch (error) {
            const msg = ao3ErrorText(error);
            clear(pingStatusWrap);
            pingStatusWrap.append(badge("Token refresh failed", "error"), h("span", { text: msg }));
            ctx.shell.notify(msg, { error: true });
          } finally {
            tokenBtn.disabled = false;
          }
        },
      });
      const logoutBtn = button("Log out", {
        variant: "outlined",
        icon: "logout",
        onClick: async () => {
          logoutBtn.disabled = true;
          try {
            await api.ao3.session.logout();
            ctx.shell.notify("Logged out of AO3");
            await load();
          } catch (error) {
            ctx.shell.notify(ao3ErrorText(error), { error: true });
            logoutBtn.disabled = false;
          }
        },
      });
      statusCard.append(h("div", { class: "ao3-actions-row" }, pingBtn, tokenBtn, logoutBtn));
    }
    content.append(statusCard);

    // 2. Recommended: Cookie Import card
    const cookieCard = h("section", { class: "settings-card", attrs: { "aria-label": "Import AO3 cookies" } });
    cookieCard.append(
      h("div", { class: "ao3-row-between" },
        h("h2", { class: "settings-card__title", text: "Import AO3 cookies" }),
        badge("Recommended", "ok"),
      ),
      h("p", {
        class: "settings-card__subtitle",
        text: "Paste a Netscape cookies.txt export, Cookie-Editor JSON export, raw Cookie header, or a DevTools Copy as cURL command from an already signed-in browser session. This avoids submitting your password and works reliably behind anti-bot checks.",
      }),
    );

    const cookieGuide = h("details", { class: "ao3-cookie-guide", attrs: isSignedIn ? {} : { open: "" } },
      h("summary", { class: "ao3-cookie-guide__summary", text: "How to get your AO3 cookies (step-by-step)" }),
      h("div", { class: "ao3-cookie-guide__body stack" },
        h("p", { class: "field__label", text: "Option 1 — Browser DevTools (no extension needed)" }),
        h("ol", { class: "ao3-steps" },
          h("li", {},
            "Sign in to ",
            h("code", { text: "archiveofourown.org" }),
            " in your browser and check ",
            h("strong", { text: "Remember Me" }),
            ".",
          ),
          h("li", {},
            "Open Developer Tools with ",
            h("kbd", { text: "F12" }),
            " (or ",
            h("kbd", { text: "Ctrl+Shift+I" }),
            " / ",
            h("kbd", { text: "Cmd+Option+I" }),
            ").",
          ),
          h("li", {},
            "Switch to the ",
            h("strong", { text: "Network" }),
            " tab, reload the AO3 page (",
            h("kbd", { text: "F5" }),
            "), and click the top ",
            h("code", { text: "archiveofourown.org" }),
            " document request.",
          ),
          h("li", {},
            "Scroll to ",
            h("strong", { text: "Request Headers" }),
            " and copy the entire ",
            h("code", { text: "Cookie" }),
            " header value (make sure it contains both ",
            h("code", { text: "_otwarchive_session" }),
            " and ",
            h("code", { text: "user_credentials" }),
            ").",
          ),
          h("li", {},
            "Paste it into the ",
            h("strong", { text: "Cookies text or Cookie header" }),
            " box (or right-click the request and choose Copy → Copy as cURL and paste the command), then click ",
            h("strong", { text: "Import cookies" }),
            ".",
          ),
        ),
        h("p", { class: "field__label", text: "Option 2 — Browser extension or Storage tab" }),
        h("ul", { class: "ao3-steps" },
          h("li", {},
            h("strong", { text: "Cookie-Editor" }),
            ": open the extension on ",
            h("code", { text: "archiveofourown.org" }),
            ", click ",
            h("strong", { text: "Export → Header String" }),
            " (or ",
            h("strong", { text: "JSON" }),
            "), and paste below.",
          ),
          h("li", {},
            h("strong", { text: "Get cookies.txt LOCALLY" }),
            ": export ",
            h("code", { text: "cookies.txt" }),
            " for ",
            h("code", { text: "archiveofourown.org" }),
            " and upload or paste it below.",
          ),
          h("li", {},
            h("strong", { text: "Application / Storage tab" }),
            ": under ",
            h("strong", { text: "Cookies → https://archiveofourown.org" }),
            ", copy ",
            h("code", { text: "_otwarchive_session" }),
            " and ",
            h("code", { text: "user_credentials" }),
            ", then paste as ",
            h("code", { text: "_otwarchive_session=VALUE; user_credentials=1" }),
            ".",
          ),
        ),
      ),
    );
    cookieCard.append(cookieGuide);

    const cookieUserInput = h("input", {
      class: "text-field",
      id: "ao3-cookies-user",
      type: "text",
      attrs: { placeholder: "Optional AO3 username (skips live lookup if rate-limited)", autocomplete: "username" },
    });
    const cookieInput = h("textarea", {
      class: "textarea-field ao3-mono",
      id: "ao3-cookies-input",
      attrs: {
        rows: "6",
        placeholder: "# Netscape HTTP Cookie File\n.archiveofourown.org\tTRUE\t/\tTRUE\t...\n\nor: _otwarchive_session=...; user_credentials=1\n\nor Copy as cURL: curl 'https://archiveofourown.org/' -H 'Cookie: ...'",
        spellcheck: "false",
      },
    });
    const fileInput = h("input", {
      class: "ao3-file-input",
      id: "ao3-cookies-file",
      type: "file",
      attrs: { accept: ".txt,.json,text/plain,application/json" },
    });
    fileInput.addEventListener("change", async () => {
      const file = fileInput.files?.[0];
      if (!file) return;
      try {
        cookieInput.value = await file.text();
      } catch {
        ctx.shell.notify("Could not read cookie file", { error: true });
      }
    });

    const cookieError = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
    const importBtn = button("Import cookies", { variant: "filled", icon: "upload", type: "submit" });
    const cookieForm = h("form", { class: "stack", attrs: { novalidate: "" } },
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "ao3-cookies-user" }, text: "AO3 username (optional)" }),
        cookieUserInput,
      ),
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "ao3-cookies-file" }, text: "Load cookies.txt or JSON file (optional)" }),
        fileInput,
      ),
      h("div", { class: "field" },
        h("label", { class: "field__label", attrs: { for: "ao3-cookies-input" }, text: "Cookies text or Cookie header" }),
        cookieInput,
      ),
      cookieError,
      h("div", { class: "ao3-actions-row" }, importBtn),
    );
    cookieForm.addEventListener("submit", async (event) => {
      event.preventDefault();
      cookieError.hidden = true;
      const raw = String(cookieInput.value ?? "").trim();
      const usernameHint = String(cookieUserInput.value ?? "").trim();
      if (!raw) {
        cookieError.textContent = "Paste your AO3 cookies, Copy as cURL command, or handoff JSON first.";
        cookieError.hidden = false;
        cookieInput.focus();
        return;
      }
      importBtn.disabled = true;
      try {
        const mode = await importOrHandoffAo3Source(raw, usernameHint);
        cookieInput.value = "";
        cookieUserInput.value = "";
        ctx.shell.notify(mode === "handoff" ? "AO3 session handed off" : "AO3 cookies saved");
        await load();
      } catch (error) {
        cookieError.textContent = ao3ErrorText(error);
        cookieError.hidden = false;
      } finally {
        importBtn.disabled = false;
      }
    });
    cookieCard.append(cookieForm);

    // 3. Password Login card
    const loginCard = h("section", { class: "settings-card", attrs: { "aria-label": "AO3 password login" } });
    loginCard.append(
      h("h2", { class: "settings-card__title", text: "Sign in with AO3 username & password" }),
      h("p", {
        class: "settings-card__subtitle",
        text: "Your AO3 account is stored encrypted under your Luthesca account so you can refresh your token anytime, and is wiped when you log out.",
      }),
    );

    const userInput = h("input", {
      class: "text-field",
      id: "ao3-login-user",
      type: "text",
      attrs: { autocomplete: "username", placeholder: "AO3 username or email" },
    });
    const passInput = h("input", {
      class: "text-field",
      id: "ao3-login-pass",
      type: "password",
      attrs: { autocomplete: "current-password", placeholder: "AO3 password" },
    });
    const loginError = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
    const loginBtn = button("Sign in to AO3", { variant: "tonal", icon: "account", type: "submit" });
    const loginForm = h("form", { class: "stack", attrs: { novalidate: "" } },
      h("div", { class: "ao3-form-grid" },
        h("div", { class: "field" },
          h("label", { class: "field__label", attrs: { for: "ao3-login-user" }, text: "Username or email" }),
          userInput,
        ),
        h("div", { class: "field" },
          h("label", { class: "field__label", attrs: { for: "ao3-login-pass" }, text: "Password" }),
          passInput,
        ),
      ),
      loginError,
      h("div", { class: "ao3-actions-row" }, loginBtn),
    );
    loginForm.addEventListener("submit", async (event) => {
      event.preventDefault();
      loginError.hidden = true;
      const username = String(userInput.value ?? "").trim();
      const password = String(passInput.value ?? "");
      if (!username || !password) {
        loginError.textContent = "Enter both your AO3 username and password.";
        loginError.hidden = false;
        return;
      }
      loginBtn.disabled = true;
      try {
        await api.ao3.session.login({ username, password });
        passInput.value = "";
        ctx.shell.notify("Signed in to AO3");
        await load();
      } catch (error) {
        loginError.textContent = ao3ErrorText(error);
        loginError.hidden = false;
      } finally {
        loginBtn.disabled = false;
      }
    });
    loginCard.append(loginForm);

    if (isSignedIn) {
      const switchWrap = h("details", { class: "settings-card" },
        h("summary", { class: "settings-card__title", text: "Switch AO3 account or import cookies" }),
        h("div", { class: "stack" }, loginCard, cookieCard),
      );
      content.append(switchWrap);
    } else {
      content.append(cookieCard, loginCard);
    }
  }

  await load();
}

export default renderAo3Session;
