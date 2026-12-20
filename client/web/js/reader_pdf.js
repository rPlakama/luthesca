/**
 * Luthesca — Client-side PDF.js reader wrapper (T5.2).
 *
 * Streams raw PDFs via `/api/v1/works/{id}/file` (HTTP 206 Range requests) when
 * `pdfjs-dist` is vendored under `/vendor/pdfjs/pdf.mjs`, or delegates cleanly
 * to the server-rasterized `mountMangaReader` fallback when `pdfjs-dist` is absent.
 */

import { mountMangaReader } from "./reader_manga.js";

export async function mountPdfReader(options = {}) {
  const workId = options.workId ?? options.work?.id;
  const apiBase = String(options.apiBase ?? "/api/v1").replace(/\/$/, "");
  const pdfjsUrl = options.pdfjsUrl ?? "/vendor/pdfjs/pdf.mjs";

  if (!options.forceServerRender) {
    try {
      const pdfjs = await import(pdfjsUrl);
      if (pdfjs?.getDocument) {
        pdfjs.GlobalWorkerOptions.workerSrc = options.pdfWorkerUrl ?? "/vendor/pdfjs/pdf.worker.mjs";
        const root = options.root;
        const container = document.createElement("div");
        container.className = "pdf-reader";
        const toolbar = document.createElement("div");
        toolbar.className = "pdf-reader__toolbar";
        const pagesHost = document.createElement("div");
        pagesHost.className = "pdf-reader__pages";
        container.append(toolbar, pagesHost);
        root.replaceChildren(container);

        const loadingTask = pdfjs.getDocument({
          url: `${apiBase}/works/${encodeURIComponent(String(workId))}/file`,
          withCredentials: true,
          rangeChunkSize: 65536,
        });
        const pdfDoc = await loadingTask.promise;
        let destroyed = false;
        const renderPage = async (num) => {
          if (destroyed) return;
          const page = await pdfDoc.getPage(num);
          const viewport = page.getViewport({ scale: 1.5 });
          const canvas = document.createElement("canvas");
          canvas.width = viewport.width;
          canvas.height = viewport.height;
          pagesHost.append(canvas);
          await page.render({ canvasContext: canvas.getContext("2d"), viewport }).promise;
        };
        const initial = Math.max(1, Number(options.initialPage ?? 0) + 1);
        await renderPage(Math.min(initial, pdfDoc.numPages));
        return {
          destroy: () => {
            destroyed = true;
            void loadingTask.destroy?.();
            root.replaceChildren();
          },
        };
      }
    } catch {
      /* pdfjs-dist not vendored: fall back seamlessly to server-rendered MuPDF reader */
    }
  }
  return mountMangaReader(options);
}
