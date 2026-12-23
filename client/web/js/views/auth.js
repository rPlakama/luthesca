/**
 * Luthesca — `/setup` first-run bootstrap, `/login` sign-in and the
 * config-gated self-service register card (REG-FE).
 *
 * `/setup` is the clean one-time admin creation screen shown while the
 * accounts table is empty; it accepts no hardcoded credentials and locks
 * permanently once the server reports setup complete.
 *
 * `/login` advertises a secondary "Create account" option only when
 * `GET /api/v1/setup` reports `registration_enabled` (setup complete + the
 * operator enabled `security.allow_registration`). The register card reuses
 * the same auth primitives: client validation mirrors the server policy,
 * failures are mapped inline with `role=alert`/`aria-invalid` and focus moves
 * to the first invalid field, passwords never enter the URL, and a successful
 * signup auto-signs the new (role=user) account in.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { clear, h, notice, svg } from "./ui.js";

/** Legacy /setup form policy (left unchanged) vs the live server validators. */
const SETUP_USERNAME_PATTERN = /^[a-zA-Z0-9._-]{3,64}$/;
const USERNAME_MAX_LENGTH = 64;
const DISPLAY_NAME_MAX_LENGTH = 100;
const PASSWORD_MIN_LENGTH = 8;
const FORBIDDEN_USERNAME_CHARS = /[\s\u0000-\u001f\u007f]/;

function authCard({ title, subtitle, icon = "logo" }) {
  const card = h("div", { class: "auth-card" });
  const brand = h("div", { class: "auth-card__brand" });
  brand.append(svg(icon));
  card.append(
    brand,
    h("h1", { class: "auth-card__title", text: title }),
    h("p", { class: "auth-card__subtitle", text: subtitle }),
  );
  return card;
}

function field({ id, label, type = "text", autocomplete, placeholder, value = "", hint = null, minLength, maxLength }) {
  const wrapper = h("div", { class: "field" });
  wrapper.append(
    h("label", { class: "field__label", attrs: { for: id }, text: label }),
    h("input", {
      class: "text-field",
      id,
      name: id,
      type,
      value,
      autocomplete: autocomplete ?? "off",
      placeholder: placeholder ?? "",
      attrs: {
        spellcheck: "false",
        ...(minLength ? { minlength: String(minLength) } : {}),
        ...(maxLength ? { maxlength: String(maxLength) } : {}),
        ...(type === "password" ? { "aria-describedby": hint ? `${id}-hint` : null } : {}),
      },
    }),
  );
  if (hint) wrapper.append(h("p", { class: "field__hint", id: `${id}-hint`, text: hint }));
  return wrapper;
}

function submissionError(id) {
  return h("p", { class: "form-error", id, attrs: { role: "alert", hidden: true } });
}

function showError(element, message) {
  if (!element) return;
  element.textContent = message ?? "";
  element.hidden = message === null || message === undefined || message === "";
}

/** U6-21: associate the error message with the offending field. */
function markInvalid(inputs, invalidInput, errorBox) {
  const errorId = errorBox?.id;
  for (const input of inputs) {
    if (!input) continue;
    const describedBy = String(input.getAttribute("aria-describedby") ?? "").split(/\s+/).filter(Boolean);
    const withoutError = describedBy.filter((id) => id !== errorId);
    if (input === invalidInput) {
      input.setAttribute("aria-invalid", "true");
      if (errorId) input.setAttribute("aria-describedby", [...withoutError, errorId].join(" "));
    } else if (withoutError.length !== describedBy.length) {
      if (withoutError.length > 0) input.setAttribute("aria-describedby", withoutError.join(" "));
      else input.removeAttribute("aria-describedby");
    }
  }
  if (invalidInput && typeof invalidInput.focus === "function") invalidInput.focus();
}

function clearInvalid(inputs, errorBox) {
  const errorId = errorBox?.id;
  for (const input of inputs) {
    if (!input) continue;
    input.removeAttribute("aria-invalid");
    const describedBy = String(input.getAttribute("aria-describedby") ?? "").split(/\s+/).filter((id) => id && id !== errorId);
    if (describedBy.length > 0) input.setAttribute("aria-describedby", describedBy.join(" "));
    else input.removeAttribute("aria-describedby");
  }
}

/** M3 secondary affordance separated by a muted divider label. */
function authSwitch({ label, text, action, onClick }) {
  const button = h("button", {
    class: "button button--outlined",
    type: "button",
    text,
    attrs: { "data-auth-action": action },
    on: { click: onClick },
  });
  return h(
    "div",
    { class: "auth-switch" },
    h("p", { class: "auth-switch__label", text: label }),
    button,
  );
}

/** Render the one-time admin creation form. */
export async function renderSetup(ctx) {
  clear(ctx.root);
  const card = authCard({
    title: "Welcome to Luthesca",
    subtitle: "Create the first administrator account. This one-time screen locks as soon as an account exists.",
  });
  const errorBox = submissionError("setup-error");
  const form = h("form", { class: "auth-form", attrs: { novalidate: "" } });
  form.append(
    field({
      id: "setup-username",
      label: "Username",
      autocomplete: "username",
      placeholder: "admin",
      hint: "Letters, digits, dots, dashes and underscores.",
    }),
    field({
      id: "setup-display-name",
      label: "Display name",
      autocomplete: "name",
      placeholder: "Library admin",
    }),
    field({
      id: "setup-password",
      label: "Password",
      type: "password",
      autocomplete: "new-password",
      minLength: PASSWORD_MIN_LENGTH,
      hint: "At least 8 characters. Stored as an OpenSSL scrypt hash.",
    }),
    field({
      id: "setup-password-confirm",
      label: "Confirm password",
      type: "password",
      autocomplete: "new-password",
      minLength: PASSWORD_MIN_LENGTH,
    }),
    errorBox,
  );
  const submit = h("button", {
    class: "button button--filled",
    type: "submit",
    text: "Create admin account",
  });
  const actions = h("div", { class: "auth-form__actions" }, submit);
  form.append(actions);
  card.append(form);
  ctx.root.append(h("div", { class: "auth-layout" }, card));
  ctx.setTitle("Set up Luthesca");

  const usernameInput = form.querySelector("#setup-username");
  const displayInput = form.querySelector("#setup-display-name");
  const passwordInput = form.querySelector("#setup-password");
  const confirmInput = form.querySelector("#setup-password-confirm");
  usernameInput?.focus();

  const inputs = [usernameInput, displayInput, passwordInput, confirmInput];

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    showError(errorBox, null);
    clearInvalid(inputs, errorBox);
    const username = String(usernameInput?.value ?? "").trim();
    const displayName = String(displayInput?.value ?? "").trim() || username;
    const password = String(passwordInput?.value ?? "");
    const confirm = String(confirmInput?.value ?? "");
    if (!SETUP_USERNAME_PATTERN.test(username)) {
      showError(errorBox, "Username must be 3–64 characters (letters, digits, dot, dash, underscore).");
      markInvalid(inputs, usernameInput, errorBox);
      return;
    }
    if (password.length < PASSWORD_MIN_LENGTH) {
      showError(errorBox, "Password must be at least 8 characters.");
      markInvalid(inputs, passwordInput, errorBox);
      return;
    }
    if (password !== confirm) {
      showError(errorBox, "Passwords do not match.");
      markInvalid(inputs, confirmInput, errorBox);
      return;
    }
    submit.disabled = true;
    submit.textContent = "Creating…";
    try {
      const result = await api.auth.setup({ username, displayName, password }, { signal: ctx.signal });
      ctx.shell.rememberAccount(result.account);
      ctx.shell.setPendingUsername?.(username);
      ctx.shell.notify("Admin account created — sign in to continue.");
      await ctx.auth.completeSetup();
      await ctx.navigate("/login?created=1", { replace: true });
    } catch (error) {
      if (error?.status === 409 || error?.status === 410) {
        showError(errorBox, "Setup has already been completed on this server.");
        await ctx.auth.markSetupComplete();
      } else {
        showError(errorBox, ctx.shell ? errorMessage(error) : String(error));
      }
      submit.disabled = false;
      submit.textContent = "Create admin account";
    }
  });

  return () => {};
}

/**
 * Sign-in card. `registrationEnabled` adds the config-gated "Create account"
 * secondary option; `notice` carries a friendly server-config message (e.g.
 * registration was disabled mid-flight).
 */
function buildSignInCard(ctx, {
  created, prefill, setupRequired, registrationEnabled, notice: noticeMessage, onShowRegister,
}) {
  const card = authCard({
    title: created ? "Admin account created" : "Sign in to Luthesca",
    subtitle: created
      ? "Use the credentials you just created to unlock your library."
      : "Your library, reading progress and collections are waiting.",
  });
  card.dataset.authMode = "signin";
  const errorBox = submissionError("login-error");
  const form = h("form", { class: "auth-form", attrs: { novalidate: "" } });
  form.append(
    field({ id: "login-username", label: "Username", autocomplete: "username", value: prefill }),
    field({ id: "login-password", label: "Password", type: "password", autocomplete: "current-password" }),
    errorBox,
  );
  const submit = h("button", { class: "button button--filled", type: "submit", text: "Sign in" });
  form.append(h("div", { class: "auth-form__actions" }, submit));
  card.append(form);
  if (registrationEnabled) {
    card.append(authSwitch({
      label: "New to Luthesca?",
      text: "Create account",
      action: "show-register",
      onClick: () => onShowRegister(),
    }));
  }
  if (setupRequired) {
    const setupNote = h("p", { class: "field__hint" });
    setupNote.append("First run? ");
    setupNote.append(h("a", { href: "/setup", text: "Create the admin account" }));
    card.append(setupNote);
  }
  if (noticeMessage) {
    card.append(h("p", { class: "auth-notice", text: noticeMessage, attrs: { role: "status" } }));
  }
  const usernameInput = form.querySelector("#login-username");
  const passwordInput = form.querySelector("#login-password");
  const inputs = [usernameInput, passwordInput];

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    showError(errorBox, null);
    clearInvalid(inputs, errorBox);
    const username = String(usernameInput?.value ?? "").trim();
    const password = String(passwordInput?.value ?? "");
    if (!username || !password) {
      showError(errorBox, "Enter your username and password.");
      markInvalid(inputs, !username ? usernameInput : passwordInput, errorBox);
      return;
    }
    submit.disabled = true;
    submit.textContent = "Signing in…";
    try {
      const result = await api.auth.login({ username, password }, { signal: ctx.signal });
      ctx.shell.rememberAccount(result.account);
      ctx.shell.setPendingUsername?.("");
      const next = safeNext(ctx.query.next);
      await ctx.auth.completeLogin(result);
      await ctx.navigate(next, { replace: true });
    } catch (error) {
      showError(errorBox, errorMessage(error));
      submit.disabled = false;
      submit.textContent = "Sign in";
      if (passwordInput) passwordInput.value = "";
      passwordInput?.focus();
    }
  });

  return { card, usernameInput, passwordInput };
}

/** Register card: same M3 fields/actions as /setup, registered as role=user. */
function buildRegisterCard(ctx, { prefill, onBack, onRegistrationDisabled }) {
  const card = authCard({
    title: "Create account",
    subtitle: "Join this Luthesca server. An administrator grants library access once your account exists.",
  });
  card.dataset.authMode = "register";
  const errorBox = submissionError("register-error");
  const form = h("form", { class: "auth-form", attrs: { novalidate: "" } });
  form.append(
    field({
      id: "register-username",
      label: "Username",
      autocomplete: "username",
      placeholder: "reader",
      value: prefill,
      maxLength: USERNAME_MAX_LENGTH,
      hint: "1–64 characters; no spaces.",
    }),
    field({
      id: "register-display-name",
      label: "Display name (optional)",
      autocomplete: "name",
      placeholder: "Reader",
      maxLength: DISPLAY_NAME_MAX_LENGTH,
    }),
    field({
      id: "register-password",
      label: "Password",
      type: "password",
      autocomplete: "new-password",
      minLength: PASSWORD_MIN_LENGTH,
      hint: "At least 8 characters.",
    }),
    field({
      id: "register-password-confirm",
      label: "Confirm password",
      type: "password",
      autocomplete: "new-password",
      minLength: PASSWORD_MIN_LENGTH,
    }),
    errorBox,
  );
  const submit = h("button", { class: "button button--filled", type: "submit", text: "Create account" });
  const back = h("button", {
    class: "button button--text",
    type: "button",
    text: "Back to sign in",
    attrs: { "data-auth-action": "back-to-signin" },
    on: { click: () => onBack() },
  });
  form.append(h("div", { class: "auth-form__actions" }, submit, back));
  card.append(form);

  const usernameInput = form.querySelector("#register-username");
  const displayInput = form.querySelector("#register-display-name");
  const passwordInput = form.querySelector("#register-password");
  const confirmInput = form.querySelector("#register-password-confirm");
  const inputs = [usernameInput, displayInput, passwordInput, confirmInput];
  const targets = { username: usernameInput, display: displayInput, password: passwordInput, confirm: confirmInput };

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    showError(errorBox, null);
    clearInvalid(inputs, errorBox);
    const username = String(usernameInput?.value ?? "").trim();
    const displayName = String(displayInput?.value ?? "").trim();
    const password = String(passwordInput?.value ?? "");
    const confirm = String(confirmInput?.value ?? "");
    const usernameProblem = usernameValidationMessage(username);
    if (usernameProblem) {
      showError(errorBox, usernameProblem);
      markInvalid(inputs, usernameInput, errorBox);
      return;
    }
    if (displayName.length > DISPLAY_NAME_MAX_LENGTH) {
      showError(errorBox, "Display name must be at most 100 characters.");
      markInvalid(inputs, displayInput, errorBox);
      return;
    }
    if (password.length < PASSWORD_MIN_LENGTH) {
      showError(errorBox, "Password must be at least 8 characters.");
      markInvalid(inputs, passwordInput, errorBox);
      return;
    }
    if (password !== confirm) {
      showError(errorBox, "Passwords do not match.");
      markInvalid(inputs, confirmInput, errorBox);
      return;
    }
    submit.disabled = true;
    submit.textContent = "Creating account…";
    try {
      const result = await api.auth.register({ username, displayName, password }, { signal: ctx.signal });
      ctx.shell.rememberAccount(result.account);
      ctx.shell.setPendingUsername?.("");
      await ctx.auth.completeLogin(result);
      await ctx.navigate(safeNext(ctx.query.next), { replace: true });
    } catch (error) {
      if (error?.name === "AbortError") return;
      const code = String(error?.code ?? "").toLowerCase();
      // Config changed mid-flight: the operator disabled registration.
      if (error?.status === 403) {
        onRegistrationDisabled(
          "Self-service registration was just disabled. Ask an administrator to create your account.",
        );
        return;
      }
      if (error?.status === 409 && code.includes("setup")) {
        ctx.auth.markSetupRequired?.();
        await ctx.navigate("/setup", { replace: true });
        return;
      }
      const target = registerInvalidTarget(error);
      showError(errorBox, registerErrorMessage(error));
      markInvalid(inputs, target ? targets[target] : null, errorBox);
      if (!target) usernameInput?.focus();
      submit.disabled = false;
      submit.textContent = "Create account";
    }
  });

  return { card, usernameInput };
}

/** Render the sign-in card, swapping in the register card when enabled. */
export async function renderLogin(ctx) {
  clear(ctx.root);
  const created = ctx.query.created === "1";
  const setupRequired = Boolean(ctx.auth?.setupRequired);
  let canRegister = Boolean(ctx.auth?.registrationEnabled) && !setupRequired;
  const initialPrefill = String(
    ctx.query.username ?? ctx.shell.pendingUsername?.() ?? ctx.auth?.pendingUsername?.() ?? "",
  );
  let usernameDraft = initialPrefill;
  const layout = h("div", { class: "auth-layout" });
  ctx.root.append(layout);

  const mount = (card, title, focusTarget) => {
    clear(layout);
    layout.append(card);
    ctx.setTitle(title);
    if (focusTarget && typeof focusTarget.focus === "function") focusTarget.focus();
  };

  const showSignIn = ({ notice: noticeMessage = null, focusPassword = false } = {}) => {
    const view = buildSignInCard(ctx, {
      created,
      prefill: usernameDraft,
      setupRequired,
      registrationEnabled: canRegister,
      notice: noticeMessage,
      onShowRegister: () => {
        usernameDraft = "";
        showRegister();
      },
    });
    mount(view.card, "Sign in", focusPassword ? view.passwordInput : view.usernameInput);
  };

  const showRegister = () => {
    const view = buildRegisterCard(ctx, {
      prefill: "",
      onBack: () => {
        // Clearing the register username falls back to the sign-in prefill.
        usernameDraft = String(view.usernameInput?.value ?? "").trim() || initialPrefill;
        showSignIn();
      },
      onRegistrationDisabled: (message) => {
        canRegister = false;
        ctx.auth.setRegistrationEnabled?.(false);
        showSignIn({ notice: message });
      },
    });
    mount(view.card, "Create account", view.usernameInput);
  };

  showSignIn({ focusPassword: Boolean(initialPrefill) });
  return () => {};
}

function safeNext(value) {
  const raw = String(value ?? "");
  if (!raw.startsWith("/") || raw.startsWith("//") || raw.startsWith("/api/")) return "/library";
  return raw;
}

export function errorMessage(error) {
  if (!error) return "Sign-in failed.";
  const code = String(error.code ?? "").toLowerCase();
  if (error.status === 401) {
    return (
      "Invalid username or password. If your password is correct, the account may be disabled — " +
      "ask an administrator to re-enable it."
    );
  }
  if (error.status === 403) {
    // 403 is a policy rejection (Origin/CSRF/role), never proof that the
    // account itself is disabled: disabled accounts answer 401 on login.
    if (code === "account_disabled") {
      return "This account is disabled. Ask an administrator to re-enable it.";
    }
    const boundary = browserBoundaryMessage(code);
    if (boundary) return boundary;
    return error.message || "The server refused this sign-in (403).";
  }
  if (error.status === 429) {
    const seconds = error.retryAfterMs ? Math.ceil(error.retryAfterMs / 1000) : null;
    return seconds ? `Too many attempts — retry in ${seconds}s.` : "Too many attempts — please wait a moment.";
  }
  if (error.status === 404 || error.status === 410) {
    return "The server is not accepting sign-ins right now (setup locked).";
  }
  if (error.status === 0) return "Cannot reach the Luthesca server.";
  if (error.status >= 500) return "The server reported an internal error.";
  return error.message || "Sign-in failed.";
}

/** Shared explanation for the two browser-boundary 403 codes. */
function browserBoundaryMessage(code) {
  if (code === "cross_origin_blocked") {
    return (
      "The server rejected this page's origin (403). Open the app at the address in server.base_url, " +
      "or set server.base_url (and trust_proxy behind a reverse proxy) to match the URL in your browser."
    );
  }
  if (code === "csrf_rejected") {
    return "Your session token was out of date (403). Reload the page and try again.";
  }
  return null;
}

/** Mirror the server's `validate_username` rules for the client pre-check. */
function usernameValidationMessage(username) {
  if (username === "") return "Enter a username.";
  if (username.length > USERNAME_MAX_LENGTH) return "Username must be at most 64 characters.";
  if (FORBIDDEN_USERNAME_CHARS.test(username)) return "Username must not contain spaces or control characters.";
  return null;
}

/** Map a typed register failure onto the offending input (if any). */
function registerInvalidTarget(error) {
  if (!error) return null;
  const code = String(error.code ?? "").toLowerCase();
  const message = String(error.message ?? "").toLowerCase().replace(/_/g, " ");
  if (error.status === 409 && !code.includes("setup")) return "username";
  if (code.includes("display") || message.includes("display name")) return "display";
  if (code.includes("password") || message.includes("password")) return "password";
  if (code.includes("username") || message.includes("username")) return "username";
  return null;
}

/** Inline messages for POST /auth/register failures (frozen API contract). */
export function registerErrorMessage(error) {
  if (!error) return "Account creation failed.";
  const code = String(error.code ?? "").toLowerCase();
  if (error.status === 403) {
    if (code === "registration_disabled") {
      return "Self-service registration is currently disabled. Ask an administrator to create your account.";
    }
    const boundary = browserBoundaryMessage(code);
    if (boundary) return boundary;
    return error.message || "The server refused this registration (403).";
  }
  if (error.status === 409) {
    if (code.includes("setup")) return "Setup is not complete on this server yet.";
    return "That username is already taken.";
  }
  if (error.status === 400 || error.status === 422) {
    if (code.includes("display")) return "That display name is not allowed.";
    if (code.includes("password")) return "Password must be at least 8 characters.";
    if (code.includes("username")) return "Username must be 1–64 characters with no spaces.";
    return error.message || "Check the form and try again.";
  }
  if (error.status === 429) {
    const seconds = error.retryAfterMs ? Math.ceil(error.retryAfterMs / 1000) : null;
    return seconds ? `Too many sign-up attempts — retry in ${seconds}s.` : "Too many sign-up attempts — please wait a moment.";
  }
  if (error.status === 0) return "Cannot reach the Luthesca server.";
  if (error.status >= 500) return "The server reported an internal error — try again.";
  return error.message || "Account creation failed.";
}

export { notice };
