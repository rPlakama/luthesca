/**
 * Luthesca — Interactive EPUB internal links, footnote popovers, and image lightbox (T4.3).
 */

export function attachNovelLinkHandlers(reader) {
  if (!reader?.prose) return () => {};
  const backStack = [];
  let backChip = null;

  const showBackChip = () => {
    if (!backStack.length) {
      backChip?.remove();
      backChip = null;
      return;
    }
    const prev = backStack[backStack.length - 1];
    if (!backChip) {
      backChip = document.createElement("button");
      backChip.type = "button";
      backChip.className = "novel-back-chip";
      backChip.addEventListener("click", async () => {
        const target = backStack.pop();
        showBackChip();
        if (target) {
          await reader.setChapter(target.chapterIdx, { restore: false });
          reader.restoreAnchor?.(target);
        }
      });
      reader.shell?.append(backChip);
    }
    backChip.textContent = `Return to Ch. ${prev.chapterIdx}`;
  };

  const openPopoverDialog = (htmlContent, title = "Note") => {
    const dialog = document.createElement("dialog");
    dialog.className = "novel-popover-dialog";
    const header = document.createElement("div");
    header.className = "novel-popover-dialog__header";
    const heading = document.createElement("strong");
    heading.textContent = title;
    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.textContent = "Close";
    closeBtn.addEventListener("click", () => dialog.close());
    header.append(heading, closeBtn);
    const body = document.createElement("div");
    body.className = "novel-popover-dialog__body";
    body.innerHTML = htmlContent;
    dialog.append(header, body);
    dialog.addEventListener("click", (e) => {
      if (e.target === dialog) dialog.close();
    });
    dialog.addEventListener("close", () => dialog.remove());
    reader.shell?.append(dialog);
    dialog.showModal();
  };

  const openLightbox = (img) => {
    const dialog = document.createElement("dialog");
    dialog.className = "novel-lightbox";
    const pic = document.createElement("img");
    pic.src = img.currentSrc || img.src;
    pic.alt = img.alt || "Illustration";
    dialog.append(pic);
    dialog.addEventListener("click", () => dialog.close());
    dialog.addEventListener("close", () => dialog.remove());
    reader.shell?.append(dialog);
    dialog.showModal();
  };

  const onClick = async (event) => {
    const target = event.target instanceof Element ? event.target : null;
    if (!target) return;

    const img = target.closest("img");
    if (img && !target.closest("a") && img.complete && img.naturalWidth > 0) {
      event.preventDefault();
      openLightbox(img);
      return;
    }

    const link = target.closest("a");
    if (!link) return;

    const noteref = link.dataset.luthescaNoteref;
    if (noteref) {
      event.preventDefault();
      const targetChapter = Number(link.dataset.luthescaChapter);
      if (targetChapter && targetChapter !== reader.chapterIdx) {
        try {
          const resp = await reader.opts.fetch?.(
            `${reader.apiBase}/works/${encodeURIComponent(reader.opts.workId)}/chapters/${targetChapter}`,
            { credentials: "same-origin" },
          );
          if (resp?.ok) {
            const payload = await resp.json();
            const html = payload?.chapter?.html ?? "";
            const tpl = document.createElement("template");
            tpl.innerHTML = html;
            const el = tpl.content.querySelector(`[id="${CSS.escape(noteref)}"]`);
            if (el) {
              openPopoverDialog(el.innerHTML, "Footnote");
              return;
            }
          }
        } catch { /* fall through */ }
      }
      const local = reader.prose.querySelector(`[id="${CSS.escape(noteref)}"]`);
      if (local) {
        openPopoverDialog(local.innerHTML, "Footnote");
        return;
      }
    }

    const chapterAttr = link.dataset.luthescaChapter;
    const fragAttr = link.dataset.luthescaFragment;
    if (chapterAttr) {
      event.preventDefault();
      const current = reader.currentAnchor?.() ?? { chapterIdx: reader.chapterIdx, blockIdx: 0, charOffset: 0 };
      backStack.push({ chapterIdx: reader.chapterIdx, ...current });
      showBackChip();
      await reader.setChapter(Number(chapterAttr), { position: "start" });
      if (fragAttr) {
        const el = reader.prose.querySelector(`[id="${CSS.escape(fragAttr)}"]`);
        el?.scrollIntoView?.({ block: "start" });
      }
      return;
    }

    if (fragAttr) {
      event.preventDefault();
      const el = reader.prose.querySelector(`[id="${CSS.escape(fragAttr)}"]`);
      el?.scrollIntoView?.({ block: "start" });
    }
  };

  reader.prose.addEventListener("click", onClick);
  return () => {
    reader.prose.removeEventListener("click", onClick);
    backChip?.remove();
  };
}
