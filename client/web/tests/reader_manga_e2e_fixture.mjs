/**
 * Fixture server + harness page for `reader_manga_e2e.mjs`.
 *
 * Extracted so the E2E runner stays inside the repo's < 800 LOC modularity
 * budget. Serves the documented media API contract from tiny in-memory PNG
 * pages (no external image assets): work metadata, page raster, PDF text boxes,
 * `page-manifest` (with page sizes + reading direction), `neighbors` (sibling
 * series volumes for FEAT-05 chaining), and progress PUT/POST.
 */

import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB_ROOT = path.resolve(HERE, "..");
const REPO_ROOT = path.resolve(WEB_ROOT, "..", "..");
export const MIB = 1024 * 1024;

/* ------------------------------------------------------------------------- */
/* Tiny zero-dependency PNG encoder + fixture pages                          */
/* ------------------------------------------------------------------------- */
const CRC_TABLE = (() => {
  const table = new Uint32Array(256); for (let n = 0; n < 256; n += 1) {
    let c = n; for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0; }
  return table; })();
function crc32(buffer) {
  let crc = 0xffffffff; for (const byte of buffer) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0; }
function pngChunk(type, data) {
  const name = Buffer.from(type, "ascii"); const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0); const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([name, data])), 0); return Buffer.concat([length, name, data, crc]);
} function makePng(width, height, painter) {
  const stride = width * 4 + 1; const raw = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y += 1) {
    const row = y * stride; raw[row] = 0;
    for (let x = 0; x < width; x += 1) {
      const [r, g, b, a = 255] = painter(x, y); const offset = row + 1 + x * 4;
      raw[offset] = r; raw[offset + 1] = g; raw[offset + 2] = b; raw[offset + 3] = a; }
  } const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0); header.writeUInt32BE(height, 4); header[8] = 8; header[9] = 6; header[10] = 0; header[11] = 0; header[12] = 0;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), pngChunk("IHDR", header),
    pngChunk("IDAT", deflateSync(raw, { level: 6 })), pngChunk("IEND", Buffer.alloc(0)),
  ]); }
/** White page with a dark inset artwork box (so the WASM crop detector trims it). */
function mangaPage(pageIndex, width = 640, height = 960) {
  const marginX = Math.round(width * 0.075); const marginY = Math.round(height * 0.07);
  const accent = [200 + (pageIndex * 7) % 55, 90 + (pageIndex * 23) % 120, 140 + (pageIndex * 31) % 100]; return makePng(width, height, (x, y) => {
    if (x >= marginX && x < width - marginX && y >= marginY && y < height - marginY) {
      const band = Math.floor(((x - marginX) / Math.max(1, width - 2 * marginX)) * 6); const ink = 18 + band * 22;
      if ((y - marginY) % 140 < 22) return accent; return [ink, ink + 6, ink + 14];
    } return [247, 247, 243];
  }); }
function pdfPage(pageIndex) {
  const width = 1024; const height = 1324;
  return makePng(width, height, (x, y) => {
    if (x > 80 && x < width - 80 && y > 120 && y < height - 120) {
      const line = Math.floor((y - 120) / 46);
      if ((y - 120) % 46 < 20 && line % 7 !== 6) return [32 + (pageIndex * 13) % 40, 34, 44 + (line * 9) % 60]; return [250, 249, 244];
    } return [250, 249, 244];
  }); }
const PDF_TEXT_BOXES = {
  page_idx: 0, page_width: 1024,
  page_height: 1324, boxes: [
    { text: "Hello", x: 100, y: 200, w: 130, h: 28 }, { text: "Luthesca", x: 260, y: 200, w: 190, h: 28 },
    { text: "selectable PDF text overlay", x: 100, y: 260, w: 460, h: 28 }, ],
};
/* ------------------------------------------------------------------------- */
/* Fixture server                                                            */
/* ------------------------------------------------------------------------- */
const fixture = {
  origin: null, state: { pages: [], progressPuts: [], workGets: [], textGets: [] },
  pageCache: new Map(), server: null,
}; const MIME = {
  ".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8", ".mjs": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8", ".wasm": "application/wasm", ".png": "image/png", ".svg": "image/svg+xml",
}; const WORKS = {
  "cbz-0": { id: "cbz-0", title: "Fixture CBZ Vol. 0", format: "cbz", media_type: "manga", render_pipeline: "pages", page_count: 4, chapters: [{ idx: 1, title: "Volume 0", page_count: 4 }], progress: { chapter_idx: 1, page_idx: 0, pct: 0 } },
  "cbz-1": { id: "cbz-1", title: "Fixture CBZ Vol. 1", format: "cbz", media_type: "manga", render_pipeline: "pages", page_count: 12, chapters: [{ idx: 1, title: "Volume 1", page_count: 12 }], progress: { chapter_idx: 1, page_idx: 0, pct: 0 } },
  "cbz-2": { id: "cbz-2", title: "Fixture CBZ Vol. 2", format: "cbz", media_type: "manga", render_pipeline: "pages", page_count: 6, chapters: [{ idx: 1, title: "Volume 2", page_count: 6 }], progress: { chapter_idx: 1, page_idx: 0, pct: 0 } },
  "pdf-1": { id: "pdf-1", title: "Fixture PDF", format: "pdf", media_type: "book", render_pipeline: "pages", page_count: 6, chapters: [{ idx: 1, title: "Document", page_count: 6 }], progress: { chapter_idx: 1, page_idx: 0, pct: 0 } },
};
/** Sibling series volumes for the FEAT-05 edge-pull chaining assertions. */
const NEIGHBORS = {
  "cbz-0": { prev_work_id: null, prev_title: null, next_work_id: "cbz-1", next_title: "Fixture CBZ Vol. 1" },
  "cbz-1": { prev_work_id: "cbz-0", prev_title: "Fixture CBZ Vol. 0", next_work_id: "cbz-2", next_title: "Fixture CBZ Vol. 2" },
  "cbz-2": { prev_work_id: "cbz-1", prev_title: "Fixture CBZ Vol. 1", next_work_id: null, next_title: null },
  "pdf-1": { prev_work_id: null, prev_title: null, next_work_id: null, next_title: null },
}; function workPage(kind, index) {
  const key = `${kind}/${index}`; if (!fixture.pageCache.has(key)) {
    fixture.pageCache.set(key, kind === "pdf" ? pdfPage(index) : mangaPage(index, index === 5 ? 1200 : 640, index === 5 ? 800 : 960)); }
  return fixture.pageCache.get(key); }
function json(response, status, body) {
  const payload = Buffer.from(JSON.stringify(body), "utf8");
  response.writeHead(status, { "content-type": "application/json; charset=utf-8", "content-length": payload.length, "cache-control": "no-store" });
  response.end(payload); }
async function serveStatic(response, pathname) {
  const relative = pathname.startsWith("/wasm/") ? `server/crates/luthesca-wasm/pkg/${pathname.slice(6)}` : `client/web${pathname}`;
  const file = path.resolve(REPO_ROOT, relative); if (!file.startsWith(REPO_ROOT + path.sep)) { response.writeHead(403).end(); return; }
  try {
    const body = await readFile(file);
    response.writeHead(200, { "content-type": MIME[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-store", "content-length": body.length });
    response.end(body); } catch {
    response.writeHead(404, { "content-type": "text/plain" }).end("not found"); }
} function startFixture() {
  fixture.server = createServer(async (request, response) => {
    const url = new URL(request.url, "http://127.0.0.1"); const pathname = decodeURIComponent(url.pathname);
    try {
      if (pathname === "/api/v1/works") { /* not used by the reader */ } const workMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)$/);
      if (workMatch) {
        fixture.state.workGets.push(workMatch[1]); const work = WORKS[workMatch[1]];
        if (!work) return json(response, 404, { error: { code: "not_found", message: "unknown work" } }); return json(response, 200, work);
      } const pageMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/pages\/(\d+)$/);
      if (pageMatch) {
        const [, id, rawIndex] = pageMatch; const index = Number(rawIndex);
        const kind = id === "pdf-1" ? "pdf" : "cbz";
        if (!WORKS[id] || index >= WORKS[id].page_count) return json(response, 404, { error: { code: "page_out_of_range" } });
        fixture.state.pages.push({ id, index, maxEdge: Number(url.searchParams.get("max_edge")) || 0, at: Date.now() });
        const body = workPage(kind, index);
        response.writeHead(200, { "content-type": "image/png", "cache-control": "no-store", "content-length": body.length, etag: `"fixture-${kind}-${index}"` });
        return response.end(request.method === "HEAD" ? undefined : body); }
      const textMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/pages\/(\d+)\/text$/); if (textMatch) {
        fixture.state.textGets.push({ id: textMatch[1], index: Number(textMatch[2]) });
        return json(response, 200, textMatch[1] === "pdf-1" ? PDF_TEXT_BOXES : { page_idx: Number(textMatch[2]), page_width: 640, page_height: 960, boxes: [] });
      } const manifestMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/page-manifest$/);
      if (manifestMatch) {
        const work = WORKS[manifestMatch[1]];
        if (!work) return json(response, 404, { error: { code: "not_found" } });
        return json(response, 200, {
          work_id: work.id, page_count: work.page_count, reading_direction: "ltr",
          pages: Array.from({ length: work.page_count }, (_, idx) => ({ idx, width: 640, height: 960, is_wide: false })),
          double_pairs_cover_alone: [], double_pairs_no_cover: [],
        });
      } const neighborsMatch = pathname.match(/^\/api\/v1\/works\/([\w-]+)\/neighbors$/);
      if (neighborsMatch) {
        fixture.state.neighborGets = (fixture.state.neighborGets ?? []).concat(neighborsMatch[1]);
        return json(response, 200, NEIGHBORS[neighborsMatch[1]] ?? { prev_work_id: null, prev_title: null, next_work_id: null, next_title: null });
      } const progressMatch = pathname.match(/^\/api\/v1\/progress\/([\w-]+)$/);
      if (progressMatch && (request.method === "PUT" || request.method === "POST")) {
        const chunks = []; for await (const chunk of request) chunks.push(chunk);
        let body = {}; try { body = JSON.parse(Buffer.concat(chunks).toString("utf8") || "{}"); } catch { body = { parse_error: true }; }
        fixture.state.progressPuts.push({ workId: progressMatch[1], method: request.method, body, at: Date.now() });
        return json(response, 200, { ok: true }); }
      if (pathname === "/favicon.ico") { response.writeHead(204).end(); return; } if (pathname === "/" || pathname === "/harness.html") {
        const body = Buffer.from(HARNESS_HTML, "utf8");
        response.writeHead(200, { "content-type": "text/html; charset=utf-8", "content-length": body.length, "cache-control": "no-store" });
        return response.end(body); }
      if (pathname.startsWith("/api/")) return json(response, 404, { error: { code: "not_found" } }); return serveStatic(response, pathname);
    } catch (error) {
      response.writeHead(500, { "content-type": "text/plain" }).end(String(error?.message ?? error)); }
  }); return new Promise((resolve, reject) => {
    fixture.server.once("error", reject); fixture.server.listen(0, "127.0.0.1", () => {
      fixture.origin = `http://127.0.0.1:${fixture.server.address().port}`; resolve(fixture.origin);
    }); });
}

const HARNESS_HTML = `<!doctype html>
<html lang="en" data-theme="dark"><head>
<meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover" />
<meta http-equiv="Content-Security-Policy" content="default-src 'self'; base-uri 'none'; script-src 'self' 'wasm-unsafe-eval' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; worker-src 'self'; object-src 'none'; form-action 'none'" />
<title>T5.2 reader harness</title>
<link rel="stylesheet" href="/css/tokens.css" />
<link rel="stylesheet" href="/css/components.css" />
<link rel="stylesheet" href="/css/reader_manga.css" />
<link rel="stylesheet" href="/css/reader_edge_pull.css" />
<style>html,body{margin:0;height:100%;background:#141218;color:#e6e0e9}#root{position:fixed;inset:0}</style>
</head><body>
<div id="root"></div>
<script type="module">
import { mountMangaReader } from "/js/reader_manga.js";
window.__manga = {
  handle: null, error: null, mounts: 0, nav: null,
  async mount(options = {}) {
    if (this.handle) { try { this.handle.destroy(); } catch {} }
    this.handle = null;
    this.mounts += 1;
    this.nav = null;
    this.handle = await mountMangaReader({
      root: document.getElementById("root"), ...options,
      onNavigateWork: (targetWorkId, navState = {}) => { this.nav = { targetWorkId, ...navState }; },
    });
    return true;
  },
  state() { return this.handle ? this.handle.getState() : null; },
  async debug() { return this.handle ? await this.handle.getDebugState() : null; },
  hello() { return "manga-reader-harness"; },
};
window.__pagehideCount = 0;
window.addEventListener("pagehide", () => { window.__pagehideCount += 1; });
const params = new URLSearchParams(location.search);
window.__manga.autoReady = window.__manga.mount({ workId: params.get("work") ?? "cbz-1" })
  .catch((error) => { window.__manga.error = String(error?.stack ?? error); });
</script></body></html>`;

/** Page indices requested for one fixture work (in request order). */
export function pageFetches(id) {
  return fixture.state.pages.filter((entry) => entry.id === id).map((entry) => entry.index);
}

export { PDF_TEXT_BOXES, fixture, HARNESS_HTML, startFixture };
