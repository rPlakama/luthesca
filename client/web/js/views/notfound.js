/**
 * Luthesca — 404 and error views (T4.3 router fallback).
 *
 * No bundler, no framework, no inline handlers.
 */

import { button, clear, h, svg } from "./ui.js";

export function renderNotFound(ctx) {
  clear(ctx.root);
  ctx.setTitle("Not found");
  const page = h("div", { class: "page" });
  const layout = h("div", { class: "auth-layout" });
  const card = h("div", { class: "auth-card", attrs: { role: "alert" } });
  card.append(
    svg("warning"),
    h("h1", { class: "auth-card__title", text: "Page not found" }),
    h("p", { class: "auth-card__subtitle", text: `“${ctx.path}” does not exist in this Luthesca build.` }),
  );
  const actions = h("div", { class: "auth-form__actions" });
  actions.append(
    button("Go home", { variant: "filled", onClick: () => ctx.navigate("/") }),
    button("Open library", { variant: "tonal", onClick: () => ctx.navigate("/library") }),
  );
  card.append(actions);
  layout.append(card);
  page.append(layout);
  ctx.root.append(page);
  return () => {};
}

/** Inline error boundary used by app.js when a view throws during render. */
export function renderViewError(ctx, error) {
  clear(ctx.root);
  const page = h("div", { class: "page" });
  const card = h("div", { class: "error-state", attrs: { role: "alert" } });
  card.append(
    svg("warning"),
    h("h1", { class: "error-state__title", text: "This view failed to load" }),
    h("p", { class: "muted", text: error?.message ?? String(error) }),
  );
  const actions = h("div", { class: "page-actions" });
  actions.append(
    button("Retry", {
      variant: "filled",
      icon: "refresh",
      onClick: () => ctx.rerender(),
    }),
    button("Go home", { variant: "text", onClick: () => ctx.navigate("/") }),
  );
  card.append(actions);
  page.append(card);
  ctx.root.append(page);
  return () => {};
}
