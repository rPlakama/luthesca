/**
 * Luthesca — Collections list & detail (T4.3 §B.1.5 account state).
 *
 * `/collections` lists the signed-in account's collections; `/collections/:id`
 * shows the ordering of works inside one collection. Mutations post to
 * `/api/v1/collections` (WAL commit, batched fsync) and refetch on success.
 *
 * No bundler, no framework, no inline handlers.
 */

import { api } from "../api.js";
import { initMenus } from "../components.js";
import {
  button,
  clear,
  emptyState,
  errorState,
  formatTime,
  h,
  svg,
} from "./ui.js";
import { normalizeCollection } from "./normalize.js";
import { workCard } from "./library.js";

export async function renderCollections(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  const header = h("header", { class: "page-header" });
  const headerText = h("div", { class: "page-header__text" });
  headerText.append(
    h("h1", { class: "page-title", text: "Collections" }),
    h("p", { class: "page-subtitle", text: "Curate reading orders across your libraries." }),
  );
  const actions = h("div", { class: "page-actions" });
  actions.append(button("New collection", { variant: "filled", icon: "plus", onClick: () => openCreateDialog() }));
  header.append(headerText, actions);
  page.append(header);
  const body = h("div", { class: "continue-row" });
  page.append(body);
  view.append(page);
  ctx.root.append(view);
  ctx.setTitle("Collections");

  async function load() {
    clear(body);
    body.append(h("p", { class: "muted", text: "Loading collections…" }));
    try {
      const raw = await api.collections.list({ signal: ctx.signal });
      const collections = raw.map(normalizeCollection).filter((item) => item.id);
      clear(body);
      if (collections.length === 0) {
        body.append(emptyState({
          title: "No collections yet",
          text: "Create a collection to group series, reading orders or favourites.",
          icon: "collections",
          action: button("New collection", { variant: "tonal", onClick: () => openCreateDialog() }),
        }));
      } else {
        for (const collection of collections) {
          const card = h("a", {
            class: "settings-card",
            attrs: { href: `/collections/${encodeURIComponent(collection.id)}` },
          });
          card.append(
            h("h2", { class: "settings-card__title", text: collection.name }),
            h("p", { class: "settings-card__subtitle", text: collection.description || "No description" }),
            h("p", { class: "field__hint", text: `${collection.itemCount} item${collection.itemCount === 1 ? "" : "s"} · updated ${formatTime(collection.updatedAt)}` }),
          );
          body.append(card);
        }
      }
      if (ctx.debug) ctx.debug.patch("collections", { count: collections.length });
    } catch (error) {
      clear(body);
      body.append(errorState({
        title: "Could not load collections",
        text: errorText(error),
        onRetry: () => load(),
      }));
    }
  }

  function openCreateDialog() {
    const dialog = h("dialog", { class: "dialog", attrs: { "aria-labelledby": "create-collection-title" } });
    const name = h("input", { class: "text-field", id: "collection-name", attrs: { placeholder: "Collection name", maxlength: "100" } });
    const description = h("textarea", { class: "textarea-field", id: "collection-description", attrs: { placeholder: "Optional description" } });
    const errorBox = h("p", { class: "form-error", attrs: { role: "alert" }, hidden: true });
    const bodyEl = h("div", { class: "dialog__body stack" });
    bodyEl.append(
      h("label", { class: "field__label", attrs: { for: "collection-name" }, text: "Name" }),
      name,
      h("label", { class: "field__label", attrs: { for: "collection-description" }, text: "Description" }),
      description,
      errorBox,
    );
    dialog.append(
      h("div", { class: "dialog__header" }, h("h2", { class: "dialog__heading", id: "create-collection-title", text: "New collection" })),
      bodyEl,
      h("div", { class: "dialog__actions" },
        h("button", { class: "button button--text", type: "button", text: "Cancel", on: { click: () => dialog.close() } }),
        h("button", {
          class: "button button--filled", type: "button", text: "Create",
          on: { click: async () => {
            const payload = {
              name: String(name.value ?? "").trim(),
              description: String(description.value ?? "").replace(/[\r\n\t]+/g, " ").trim(),
            };
            if (!payload.name) {
              errorBox.textContent = "Give the collection a name.";
              errorBox.hidden = false;
              return;
            }
            try {
              await api.collections.create(payload);
              dialog.close();
              ctx.shell.notify(`Collection “${payload.name}” created`);
              await load();
            } catch (error) {
              errorBox.textContent = errorText(error);
              errorBox.hidden = false;
            }
          } },
        }),
      ),
    );
    document.body.append(dialog);
    dialog.addEventListener("close", () => dialog.remove(), { once: true });
    dialog.showModal();
    name.focus();
  }

  await load();
  return () => {};
}

export async function renderCollectionDetail(ctx) {
  clear(ctx.root);
  const view = h("div", { class: "view" });
  const page = h("div", { class: "page" });
  view.append(page);
  ctx.root.append(view);
  const loading = h("p", { class: "muted", text: "Loading collection…" });
  page.append(loading);
  ctx.setTitle("Collection");

  try {
    const raw = await api.collections.get(ctx.params.id, { signal: ctx.signal });
    const collection = normalizeCollection(
      raw?.collection ? { ...raw.collection, works: raw.works ?? raw.items ?? raw.collection.works } : raw,
    );
    loading.remove();
    ctx.setTitle(collection.name);
    const header = h("header", { class: "page-header" });
    const headerText = h("div", { class: "page-header__text" });
    headerText.append(
      h("h1", { class: "page-title", text: collection.name }),
      h("p", { class: "page-subtitle", text: collection.description || "No description" }),
    );
    const actions = h("div", { class: "page-actions" });
    actions.append(
      h("a", { class: "button button--text", href: "/collections", text: "All collections" }),
      button("Remove collection", {
        variant: "outlined",
        icon: "trash",
        onClick: async () => {
          try {
            await api.collections.remove(collection.id);
            ctx.shell.notify(`Collection “${collection.name}” removed`);
            ctx.navigate("/collections");
          } catch (error) {
            ctx.shell.reportError(error, "Could not remove the collection");
          }
        },
      }),
    );
    header.append(headerText, actions);
    page.append(header);

    const rawEntries = Array.isArray(raw?.works)
      ? raw.works
      : Array.isArray(raw?.items)
        ? raw.items
        : Array.isArray(raw?.collection?.works)
          ? raw.collection.works
          : Array.isArray(raw?.collection?.items)
            ? raw.collection.items
            : [];
    const works = collection.works;
    if (works.length === 0 && rawEntries.length === 0) {
      page.append(emptyState({
        title: "This collection is empty",
        text: "Open a title and add it to this collection from its actions menu.",
        icon: "collections",
      }));
    } else {
      const grid = h("div", { class: "continue-row" });
      const itemsToRender = rawEntries.length === works.length ? rawEntries : works;
      itemsToRender.forEach((rawItem, idx) => {
        const work = works[idx] ?? rawItem?.work ?? rawItem;
        const sourceKind = rawItem?.source_kind ?? rawItem?.sourceKind ?? rawItem?.work?.source_kind ?? work?.sourceKind ?? null;
        const ao3WorkId = rawItem?.ao3_work_id ?? rawItem?.ao3WorkId ?? rawItem?.work?.ao3_work_id ?? work?.ao3WorkId ?? null;
        const isAo3 = Boolean(rawItem?.is_ao3 ?? rawItem?.isAo3 ?? rawItem?.work?.is_ao3 ?? sourceKind === "ao3instance" ?? ao3WorkId);
        if (isAo3) {
          grid.append(ao3CollectionCard(work, ao3WorkId || work?.id));
        } else if (work) {
          grid.append(workCard(work));
        }
      });
      page.append(grid);
    }
    if (ctx.debug) ctx.debug.patch("collections", { detail: { id: collection.id, works: works.length } });
  } catch (error) {
    loading.remove();
    page.append(errorState({
      title: error?.status === 404 ? "Collection not found" : "Could not load the collection",
      text: errorText(error),
      onRetry: () => renderCollectionDetail(ctx),
    }));
  }
  initMenus(page);
  return () => {};
}

function ao3CollectionCard(work, ao3WorkId) {
  const title = String(work?.title ?? "Untitled");
  const author = work?.author ?? (Array.isArray(work?.authors) ? work.authors.join(", ") : "");
  const card = h("a", {
    class: "work-card ao3-card",
    attrs: {
      href: `/ao3/works/${encodeURIComponent(String(ao3WorkId ?? ""))}`,
      "aria-label": `${title}${author ? ` by ${author}` : ""} — AO3`,
    },
  });
  card.append(
    h("div", { class: "work-card__cover ao3-card__cover" },
      h("div", { class: "ao3-card__emblem", attrs: { "aria-hidden": "true" } }, svg("archive")),
      h("span", { class: "work-card__badge badge ao3-badge", text: "AO3" }),
    ),
    h("div", { class: "work-card__body" },
      h("span", { class: "work-card__title", text: title }),
      author ? h("span", { class: "work-card__author", text: author }) : null,
    ),
  );
  return card;
}

function errorText(error) {
  if (!error) return "Unknown error";
  if (error.status === 403) return "This collection belongs to another account.";
  if (error.status === 404) return "That collection does not exist.";
  if (error.status === 0) return "The server is unreachable.";
  return error.message || "Unexpected response from the server.";
}
