/**
 * Luthesca — `/setup` first-run bootstrap + `/login` sign-in (T4.3 §B.1.5).
 *
 * `/setup` is the clean one-time admin creation screen shown while the
 * accounts table is empty; it accepts no hardcoded credentials and locks
 * permanently once the server reports setup complete.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { clear, h, notice, svg } from "./ui.js";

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

function field({ id, label, type = "text", autocomplete, placeholder, value = "", hint = null, minLength }) {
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
      minLength: 10,
      hint: "At least 10 characters. Stored as an OpenSSL scrypt hash.",
    }),
    field({
      id: "setup-password-confirm",
      label: "Confirm password",
      type: "password",
      autocomplete: "new-password",
      minLength: 10,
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
    if (!/^[a-zA-Z0-9._-]{3,64}$/.test(username)) {
      showError(errorBox, "Username must be 3–64 characters (letters, digits, dot, dash, underscore).");
      markInvalid(inputs, usernameInput, errorBox);
      return;
    }
    if (password.length < 10) {
      showError(errorBox, "Password must be at least 10 characters.");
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
      ctx.auth.completeSetup();
      await ctx.navigate("/login?created=1", { replace: true });
    } catch (error) {
      if (error?.status === 409 || error?.status === 410) {
        showError(errorBox, "Setup has already been completed on this server.");
        ctx.auth.markSetupComplete();
      } else {
        showError(errorBox, ctx.shell ? errorMessage(error) : String(error));
      }
      submit.disabled = false;
      submit.textContent = "Create admin account";
    }
  });

  return () => {};
}

/** Render the sign-in form. */
export async function renderLogin(ctx) {
  clear(ctx.root);
  const created = ctx.query.created === "1";
  const setupRequired = Boolean(ctx.auth?.setupRequired);
  const card = authCard({
    title: created ? "Admin account created" : "Sign in to Luthesca",
    subtitle: created
      ? "Use the credentials you just created to unlock your library."
      : "Your library, reading progress and collections are waiting.",
  });
  const prefill = String(ctx.query.username ?? ctx.shell.pendingUsername?.() ?? ctx.auth?.pendingUsername?.() ?? "");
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
  if (setupRequired) {
    const setupNote = h("p", { class: "field__hint" });
    setupNote.append("First run? ");
    const link = h("a", { href: "/setup", text: "Create the admin account" });
    setupNote.append(link);
    card.append(setupNote);
  }
  ctx.root.append(h("div", { class: "auth-layout" }, card));
  ctx.setTitle("Sign in");

  const usernameInput = form.querySelector("#login-username");
  const passwordInput = form.querySelector("#login-password");
  if (prefill) passwordInput?.focus();
  else usernameInput?.focus();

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

  return () => {};
}

function safeNext(value) {
  const raw = String(value ?? "");
  if (!raw.startsWith("/") || raw.startsWith("//") || raw.startsWith("/api/")) return "/library";
  return raw;
}

function errorMessage(error) {
  if (!error) return "Sign-in failed.";
  if (error.status === 401) return "Invalid username or password.";
  if (error.status === 403) return "This account is disabled. Ask an administrator to re-enable it.";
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

export { notice };
