/**
 * Luthesca — Novel highlights & annotations via CSS Custom Highlight API (T4.4).
 */

import { rangeBetween } from "./reader_novel_engine.js";

export function attachNovelAnnotations(reader) {
  if (!reader?.prose || !reader?.opts?.workId) return { refresh: () => {}, destroy: () => {} };
  const workId = encodeURIComponent(String(reader.opts.workId));
  const apiBase = String(reader.apiBase || "/api/v1").replace(/\/$/, "");
  let annotations = [];

  const applyHighlights = () => {
    if (typeof CSS === "undefined" || !CSS.highlights || typeof Highlight === "undefined") return;
    for (let slot = 0; slot < 5; slot += 1) CSS.highlights.delete(`luthesca-hl-${slot}`);
    const bySlot = [new Highlight(), new Highlight(), new Highlight(), new Highlight(), new Highlight()];
    for (const ann of annotations) {
      if (Number(ann.chapter_idx) !== Number(reader.chapterIdx)) continue;
      const startNode = reader.blockNodes?.[ann.start_block];
      const endNode = reader.blockNodes?.[ann.end_block];
      if (!startNode || !endNode) continue;
      const range = rangeBetween(startNode, ann.start_offset, endNode, ann.end_offset);
      if (range) {
        const slot = Math.max(0, Math.min(4, Number(ann.color_slot) || 0));
        bySlot[slot].add(range);
      }
    }
    bySlot.forEach((hl, slot) => {
      if (hl.size > 0) CSS.highlights.set(`luthesca-hl-${slot}`, hl);
    });
  };

  const load = async () => {
    try {
      const resp = await reader.opts.fetch?.(`${apiBase}/works/${workId}/annotations`, {
        credentials: "same-origin",
      });
      if (!resp?.ok) return;
      const data = await resp.json();
      annotations = Array.isArray(data?.annotations) ? data.annotations : [];
      applyHighlights();
    } catch { /* optional */ }
  };

  void load();

  return {
    refresh: applyHighlights,
    reload: load,
    destroy: () => {
      if (typeof CSS !== "undefined" && CSS.highlights) {
        for (let slot = 0; slot < 5; slot += 1) CSS.highlights.delete(`luthesca-hl-${slot}`);
      }
    },
  };
}
