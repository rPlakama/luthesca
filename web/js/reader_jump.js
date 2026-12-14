/**
 * Luthesca — Shared "Jump to page" modal dialog for both the Novel reader
 * (`reader_novel.js`) and the Fixed-Page Manga/PDF reader (`reader_manga.js`).
 */

/**
 * Opens a compact modal dialog allowing the user to type or scrub to a 1-based
 * page number and jump immediately.
 */
export function openJumpToPageDialog({ currentPage = 1, pageCount = 1, onJump } = {}) {
  const total = Math.max(1, Math.trunc(Number(pageCount) || 1));
  const initial = Math.min(total, Math.max(1, Math.trunc(Number(currentPage) || 1)));

  const dialog = document.createElement("dialog");
  dialog.className = "dialog reader-jump-dialog";
  dialog.setAttribute("aria-labelledby", "reader-jump-title");

  const header = document.createElement("div");
  header.className = "dialog__header";
  const heading = document.createElement("h2");
  heading.className = "dialog__heading";
  heading.id = "reader-jump-title";
  heading.textContent = "Jump to page";
  header.append(heading);

  const form = document.createElement("form");
  form.className = "dialog__body reader-jump__form";

  const label = document.createElement("label");
  label.className = "reader-jump__label";
  label.setAttribute("for", "reader-jump-input");
  label.textContent = `Page (1 – ${total})`;

  const numberInput = document.createElement("input");
  numberInput.id = "reader-jump-input";
  numberInput.className = "input reader-jump__input";
  numberInput.type = "number";
  numberInput.inputMode = "numeric";
  numberInput.min = "1";
  numberInput.max = String(total);
  numberInput.step = "1";
  numberInput.value = String(initial);

  const slider = document.createElement("input");
  slider.className = "reader-jump__slider";
  slider.type = "range";
  slider.min = "1";
  slider.max = String(total);
  slider.step = "1";
  slider.value = String(initial);
  slider.setAttribute("aria-label", "Page slider");

  slider.addEventListener("input", () => { numberInput.value = slider.value; });
  numberInput.addEventListener("input", () => {
    const val = Math.min(total, Math.max(1, Math.trunc(Number(numberInput.value) || 1)));
    slider.value = String(val);
  });

  const actions = document.createElement("div");
  actions.className = "dialog__actions";
  const cancelBtn = document.createElement("button");
  cancelBtn.className = "button button--text";
  cancelBtn.type = "button";
  cancelBtn.textContent = "Cancel";
  cancelBtn.addEventListener("click", () => dialog.close());

  const submitBtn = document.createElement("button");
  submitBtn.className = "button button--filled";
  submitBtn.type = "submit";
  submitBtn.textContent = "Jump";

  actions.append(cancelBtn, submitBtn);
  form.append(label, numberInput, slider, actions);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const target = Math.min(total, Math.max(1, Math.trunc(Number(numberInput.value) || initial)));
    dialog.close();
    onJump?.(target);
  });

  dialog.append(header, form);
  dialog.addEventListener("click", (event) => {
    if (event.target === dialog) dialog.close();
  });
  dialog.addEventListener("close", () => dialog.remove(), { once: true });
  document.body.append(dialog);
  dialog.showModal();
  requestAnimationFrame(() => {
    numberInput.focus();
    numberInput.select();
  });
}
