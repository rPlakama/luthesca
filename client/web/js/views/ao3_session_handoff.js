/**
 * AO3 session handoff UI.
 *
 * Provides the guided "Connect AO3 account" card and Material 3 dialog for
 * `Copy as cURL` pastes, cookie-file exports, and Track A WebView / extension
 * handoff JSON. Explicit handoff payloads post to
 * `POST /api/v1/ao3/session/handoff`, while cookie.txt / Cookie-Editor JSON
 * imports stay on the existing cookie-import endpoint.
 */

import { api } from "../api.js";
import { badge, button, clear, h, svg } from "./ui.js";

const CONNECT_METHODS = [
  {
    id: "curl",
    icon: "browser",
    title: "Browser session",
    description: "Copy as cURL or a Cookie header from a signed-in browser tab.",
    inputLabel: "Copy as cURL command or Cookie header",
    placeholder: "curl 'https://archiveofourown.org/' \\\n  -H 'Cookie: _otwarchive_session=...; user_credentials=1'\n\nor: _otwarchive_session=...; user_credentials=1",
    rows: 6,
    showFile: false,
    submitLabel: "Connect browser session",
  },
  {
    id: "file",
    icon: "upload",
    title: "Cookie file",
    description: "Load a cookies.txt or Cookie-Editor JSON export.",
    inputLabel: "Or paste the cookie export text",
    placeholder: "# Netscape HTTP Cookie File\n.archiveofourown.org\tTRUE\t/\tTRUE\t...\n\nor Cookie-Editor JSON / Cookie header",
    rows: 5,
    showFile: true,
    submitLabel: "Import cookie file",
  },
  {
    id: "webview",
    icon: "key",
    title: "Desktop sign-in",
    description: "Native WebKit helper or extension handoff JSON — handles Cloudflare.",
    inputLabel: "Paste the handoff JSON payload",
    placeholder: '{\n  "user_agent": "Mozilla/5.0 …",\n  "cookies": [ … ],\n  "csrf_token": "…",\n  "source": "webview"\n}',
    rows: 6,
    showFile: false,
    submitLabel: "Connect from payload",
  },
];

const DEFAULT_METHOD = "curl";
const WEBVIEW_COMMAND = "nix develop -c cargo run -p luthesca-server --features webview-auth --bin ao3-auth-webview -- --print";

function currentMethod(id) {
  return CONNECT_METHODS.find((method) => method.id === id) ?? CONNECT_METHODS[0];
}

function code(text) {
  return h("code", { text });
}

function kbd(text) {
  return h("kbd", { text });
}

function stepList(steps) {
  return h("ol", { class: "ao3-step-list" },
    steps.map((children) => h("li", {},
      h("div", { class: "ao3-step-list__content" }, children),
    )),
  );
}

function guideHead(icon, title, hint) {
  return h("div", { class: "ao3-guide__head" },
    h("span", { class: "ao3-guide__icon" }, svg(icon)),
    h("div", {},
      h("h3", { class: "ao3-guide__title", text: title }),
      h("p", { class: "ao3-guide__hint", text: hint }),
    ),
  );
}

function commandBlock(command, notify) {
  const copyBtn = h("button", { class: "button button--tonal ao3-command__copy", type: "button" },
    svg("copy"), h("span", { text: "Copy" }));
  copyBtn.addEventListener("click", async () => {
    try {
      if (!navigator.clipboard?.writeText) throw new Error("Clipboard unavailable");
      await navigator.clipboard.writeText(command);
      notify("Command copied to clipboard");
    } catch {
      notify("Could not copy the command — select it and copy manually.", { error: true });
    }
  });
  return h("div", { class: "ao3-command" },
    h("code", { class: "ao3-command__code", text: command }),
    copyBtn,
  );
}

function renderMethodGuide(methodId, notify) {
  if (methodId === "file") {
    return h("div", { class: "ao3-guide stack" },
      guideHead("upload", "Export your signed-in browser cookies", "The file stays between your browser and this Luthesca server."),
      stepList([
        ["Export cookies for ", code("archiveofourown.org"), " with ", h("strong", { text: "Cookie-Editor" }),
          " (Export → JSON or Header String) or ", h("strong", { text: "Get cookies.txt LOCALLY" }),
          " (", code("cookies.txt"), ")."],
        ["Choose the exported file below, or paste its contents into the text box."],
        ["Keep both ", code("_otwarchive_session"), " and ", code("user_credentials"),
          " in the export; Cloudflare cookies are welcome too."],
      ]),
    );
  }
  if (methodId === "webview") {
    const stepsEl = h("ol", { class: "ao3-step-list" },
      h("li", {},
        h("div", { class: "ao3-step-list__content stack ao3-guide__command-step" },
          h("span", { text: "Run the native sign-in helper in a terminal:" }),
          commandBlock(WEBVIEW_COMMAND, notify),
        ),
      ),
      h("li", {},
        h("div", { class: "ao3-step-list__content" },
          "Sign in to AO3 in the window that opens. The real WebKit browser handles Cloudflare challenges.",
        ),
      ),
      h("li", {},
        h("div", { class: "ao3-step-list__content" },
          "Copy the printed JSON handoff and paste it below — or let the helper POST directly with ",
          code("--session-cookie"), " and ", code("--csrf-token"), ".",
        ),
      ),
    );
    return h("div", { class: "ao3-guide stack" },
      guideHead("key", "Use the native WebView helper or handoff JSON", "Best when Cloudflare rejects ordinary browser exports."),
      stepsEl,
      h("p", { class: "ao3-guide__note" }, svg("info"),
        h("span", { text: "Track A WebView, Manifest V3 extension, and raw session-handoff JSON payloads are all accepted here." }),
      ),
    );
  }
  return h("div", { class: "ao3-guide stack" },
    guideHead("browser", "Copy a signed-in request from DevTools", "No extension required."),
    stepList([
      ["Sign in to ", code("archiveofourown.org"), " in your browser and tick ", h("strong", { text: "Remember Me" }), "."],
      ["Open Developer Tools (", kbd("F12"), " / ", kbd("Ctrl+Shift+I"), " / ", kbd("Cmd+Option+I"),
        ") and switch to the ", h("strong", { text: "Network" }), " tab."],
      ["Reload the AO3 page, then right-click the top ", code("archiveofourown.org"),
        " document request and choose ", h("strong", { text: "Copy → Copy as cURL" }), "."],
      ["Paste below. Prefer the full cURL command — it also carries your browser's User-Agent. A raw ",
        code("Cookie"), " header works too."],
    ]),
    h("p", { class: "ao3-guide__note" }, svg("info"),
      h("span", { text: "The handoff must include _otwarchive_session and user_credentials=1. cf_clearance and other AO3 cookies are kept when present." }),
    ),
  );
}

/** Detects cURL commands and explicit handoff JSON payloads. */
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

function fallbackErrorText(error) {
  if (!error) return "Could not connect the AO3 session.";
  if (error.status === 401) return "Your Luthesca session expired — sign in again.";
  if (error.status === 429) return error.message || "AO3 rate limit active — try again in a moment.";
  return error.message || "Could not connect the AO3 session.";
}

/**
 * Renders the `/ao3/session` connect card with three guided method entries.
 * Each entry opens the full sign-in dialog pre-selected to that method.
 */
export function renderAo3ConnectCard(ctx, {
  signedIn = false,
  onConnected,
  errorText = fallbackErrorText,
} = {}) {
  const card = h("section", { class: "settings-card ao3-connect-card", attrs: { "aria-label": "Connect AO3 account" } });
  const grid = h("div", { class: "ao3-method-grid", attrs: { role: "group", "aria-label": "Ways to connect AO3" } });

  for (const method of CONNECT_METHODS) {
    const tile = h("button", {
      class: "ao3-method-tile",
      type: "button",
      attrs: { "aria-haspopup": "dialog" },
    },
      h("span", { class: "ao3-method-tile__icon" }, svg(method.icon)),
      h("span", { class: "ao3-method-tile__body" },
        h("span", { class: "ao3-method-tile__title", text: method.title }),
        h("span", { class: "ao3-method-tile__desc", text: method.description }),
      ),
      svg("chevron-right", "ao3-method-tile__arrow"),
    );
    tile.addEventListener("click", () => openAo3ConnectDialog(ctx, {
      method: method.id,
      onConnected,
      errorText,
      opener: tile,
    }));
    grid.append(tile);
  }

  card.append(
    h("div", { class: "ao3-row-between" },
      h("div", {},
        h("h2", { class: "settings-card__title", text: "Connect AO3 account" }),
        h("p", {
          class: "settings-card__subtitle",
          text: signedIn
            ? "Already connected — choose a method to replace the saved AO3 session."
            : "Choose how to hand off a signed-in AO3 session. No password needed, and Cloudflare cookies are kept.",
        }),
      ),
      badge("Recommended", "ok"),
    ),
    grid,
    h("p", { class: "ao3-connect__foot" }, svg("info"),
      h("span", { text: "Cookies, User-Agent and CSRF token are encrypted per Luthesca account and removed when you log out of AO3." }),
    ),
  );
  return card;
}

/**
 * Opens the guided Material 3 "Connect AO3 account" modal dialog.
 */
export function openAo3ConnectDialog(ctx, {
  method = DEFAULT_METHOD,
  onConnected,
  errorText = fallbackErrorText,
  opener = null,
} = {}) {
  if (document.getElementById("ao3-connect-dialog")) return;
  let activeId = currentMethod(method).id;
  const notify = (message, options = {}) => ctx.shell?.notify?.(message, options);
  const labelError = typeof errorText === "function" ? errorText : fallbackErrorText;

  const titleId = "ao3-connect-title";
  const textareaId = "ao3-connect-input";
  const usernameId = "ao3-connect-username";
  const fileId = "ao3-connect-file";

  const guideHost = h("div", { class: "ao3-connect__guide", id: "ao3-connect-guide" });
  const methodButtons = new Map();
  const methodGrid = h("div", {
    class: "ao3-method-grid ao3-method-grid--dialog",
    attrs: { role: "group", "aria-label": "Connection method" },
  });
  for (const entry of CONNECT_METHODS) {
    const btn = h("button", {
      class: "ao3-method-tile",
      type: "button",
      attrs: { "aria-pressed": "false" },
    },
      h("span", { class: "ao3-method-tile__icon" }, svg(entry.icon)),
      h("span", { class: "ao3-method-tile__body" },
        h("span", { class: "ao3-method-tile__title", text: entry.title }),
        h("span", { class: "ao3-method-tile__desc", text: entry.description }),
      ),
      svg("check", "ao3-method-tile__check"),
    );
    btn.addEventListener("click", () => selectMethod(entry.id));
    methodButtons.set(entry.id, btn);
    methodGrid.append(btn);
  }

  const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
  const userInput = h("input", {
    class: "text-field",
    id: usernameId,
    type: "text",
    attrs: {
      placeholder: "Optional — skips live username lookup if AO3 is rate-limiting",
      autocomplete: "username",
    },
  });
  const textarea = h("textarea", {
    class: "textarea-field ao3-mono",
    id: textareaId,
    attrs: { rows: "6", spellcheck: "false" },
  });
  textarea.addEventListener("input", () => { errorBox.hidden = true; });

  const fileInput = h("input", {
    class: "visually-hidden",
    id: fileId,
    type: "file",
    attrs: { accept: ".txt,.json,text/plain,application/json", tabindex: "-1" },
  });
  const fileName = h("span", { class: "ao3-file-name", text: "No file selected" });
  const chooseFileBtn = button("Choose file", {
    variant: "outlined",
    icon: "upload",
    onClick: () => fileInput.click(),
  });
  fileInput.addEventListener("change", async () => {
    const file = fileInput.files?.[0];
    if (!file) {
      fileName.textContent = "No file selected";
      return;
    }
    fileName.textContent = file.name;
    try {
      textarea.value = await file.text();
      errorBox.hidden = true;
    } catch {
      fileName.textContent = "Could not read file";
      notify("Could not read cookie file", { error: true });
    }
  });
  const fileField = h("div", { class: "field" },
    h("span", { class: "field__label", text: "Cookie export file (optional)" }),
    h("div", { class: "ao3-file-row" }, fileInput, chooseFileBtn, fileName),
    h("span", { class: "field__hint", text: "Accepted: Netscape cookies.txt, Cookie-Editor JSON, or handoff JSON." }),
  );

  const inputLabel = h("label", { class: "field__label", attrs: { for: textareaId } });
  const cancelBtn = button("Cancel", { variant: "text" });
  const submitBtn = h("button", { class: "button button--filled", type: "submit" },
    svg("account"), h("span", { text: "Connect account" }));
  const submitLabel = submitBtn.querySelector("span");
  let submitting = false;

  function selectMethod(id) {
    activeId = currentMethod(id).id;
    const entry = currentMethod(activeId);
    for (const [methodId, btn] of methodButtons) {
      btn.setAttribute("aria-pressed", String(methodId === activeId));
    }
    clear(guideHost);
    guideHost.append(renderMethodGuide(entry.id, notify));
    inputLabel.textContent = entry.inputLabel;
    textarea.setAttribute("placeholder", entry.placeholder);
    textarea.setAttribute("rows", String(entry.rows));
    fileField.hidden = !entry.showFile;
    errorBox.hidden = true;
    submitLabel.textContent = entry.submitLabel;
  }

  const dialog = h("dialog", {
    class: "dialog ao3-dialog ao3-connect-dialog",
    id: "ao3-connect-dialog",
    attrs: { "aria-labelledby": titleId },
  });
  const close = () => {
    if (dialog.open) dialog.close();
  };
  cancelBtn.addEventListener("click", close);
  const closeBtn = h("button", {
    class: "icon-button",
    type: "button",
    attrs: { "aria-label": "Close connection dialog" },
    on: { click: close },
  }, svg("close"));

  const header = h("div", { class: "dialog__header ao3-connect__header" },
    h("div", { class: "ao3-connect__heading" },
      h("span", { class: "ao3-connect__icon" }, svg("account")),
      h("div", {},
        h("h2", { class: "dialog__heading", id: titleId, text: "Connect AO3 account" }),
        h("p", {
          class: "ao3-connect__subtitle",
          text: "Use a browser where you are already signed in. Luthesca never sees your password.",
        }),
      ),
    ),
    closeBtn,
  );

  const body = h("div", { class: "dialog__body stack" },
    methodGrid,
    guideHost,
    fileField,
    h("div", { class: "field" }, inputLabel, textarea),
    h("div", { class: "field" },
      h("label", { class: "field__label", attrs: { for: usernameId }, text: "AO3 username (optional)" }),
      userInput,
      h("span", { class: "field__hint", text: "Only needed if AO3 rate-limits the live username lookup." }),
    ),
    errorBox,
  );

  const form = h("form", { class: "ao3-connect__form", attrs: { novalidate: "" } },
    body,
    h("div", { class: "dialog__actions" }, cancelBtn, submitBtn),
  );

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (submitting) return;
    errorBox.hidden = true;
    const raw = String(textarea.value ?? "").trim();
    const usernameHint = String(userInput.value ?? "").trim();
    if (!raw) {
      errorBox.textContent = activeId === "file"
        ? "Choose a cookie file or paste its contents first."
        : activeId === "webview"
          ? "Paste the handoff JSON printed by the helper first."
          : "Paste a Copy as cURL command or AO3 Cookie header first.";
      errorBox.hidden = false;
      textarea.focus();
      return;
    }

    submitting = true;
    submitBtn.disabled = true;
    submitLabel.textContent = "Connecting…";
    let mode;
    try {
      mode = await importOrHandoffAo3Source(raw, usernameHint);
    } catch (error) {
      if (!dialog.isConnected) return;
      errorBox.textContent = labelError(error);
      errorBox.hidden = false;
      submitting = false;
      submitBtn.disabled = false;
      submitLabel.textContent = currentMethod(activeId).submitLabel;
      errorBox.scrollIntoView?.({ block: "nearest" });
      return;
    }
    if (!dialog.isConnected) return;
    dialog.close();
    notify(mode === "handoff" ? "AO3 session handed off" : "AO3 cookies saved");
    try {
      await onConnected?.();
    } catch (error) {
      notify(labelError(error), { error: true });
    }
  });

  dialog.addEventListener("cancel", (event) => {
    event.preventDefault();
    close();
  });
  dialog.addEventListener("click", (event) => {
    if (event.target !== dialog) return;
    const rect = dialog.getBoundingClientRect();
    const outside = event.clientX < rect.left || event.clientX > rect.right
      || event.clientY < rect.top || event.clientY > rect.bottom;
    if (outside) close();
  });
  dialog.addEventListener("close", () => {
    dialog.remove();
    if (opener?.isConnected) opener.focus({ preventScroll: true });
  }, { once: true });

  selectMethod(activeId);
  dialog.append(header, form);
  document.body.append(dialog);
  dialog.showModal();
  textarea.focus({ preventScroll: true });
}
