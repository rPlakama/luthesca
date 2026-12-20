/**
 * Luthesca — tolerant normalizers for user-state API payloads (T4.3).
 *
 * The Axum handlers for collections/history are landing in T3.6; these
 * helpers accept the plausible envelope shapes (`{ collection }`, raw row,
 * `items` / `works` arrays) so the UI never crashes on a shape variation.
 */

import { normalizeWork } from "../api.js";

export function normalizeCollection(raw) {
  if (!raw || typeof raw !== "object") return null;
  const worksRaw = Array.isArray(raw.works)
    ? raw.works
    : Array.isArray(raw.items)
      ? raw.items
      : [];
  const works = worksRaw
    .map((entry) => normalizeWork(entry?.work ?? entry))
    .filter(Boolean);
  const itemCount = Number(raw.item_count ?? raw.itemCount ?? raw.count ?? works.length) || works.length;
  return {
    id: String(raw.id ?? raw.collection_id ?? ""),
    name: String(raw.name ?? raw.title ?? "Untitled collection"),
    description: String(raw.description ?? ""),
    createdAt: raw.created_at ?? null,
    updatedAt: raw.updated_at ?? null,
    itemCount,
    works,
    items: Array.isArray(raw.items) ? raw.items : [],
  };
}

export function normalizeHistoryEntry(raw) {
  if (!raw || typeof raw !== "object") return null;
  const rawWork = raw.work ?? raw.work_meta ?? raw;
  const work = normalizeWork(rawWork);
  const sourceKind = raw.source_kind ?? raw.sourceKind ?? rawWork?.source_kind ?? rawWork?.sourceKind ?? null;
  const ao3WorkId = raw.ao3_work_id ?? raw.ao3WorkId ?? rawWork?.ao3_work_id ?? rawWork?.ao3WorkId ?? null;
  const isAo3 = Boolean(
    raw.is_ao3 || raw.isAo3 || rawWork?.is_ao3 || rawWork?.isAo3 || sourceKind === "ao3instance" || ao3WorkId,
  );
  return {
    id: raw.id ?? null,
    workId: String(raw.work_id ?? raw.workId ?? work?.id ?? ""),
    work,
    sourceKind,
    ao3WorkId: ao3WorkId ? String(ao3WorkId) : (isAo3 ? String(raw.work_id ?? raw.workId ?? work?.id ?? "") : null),
    isAo3,
    chapterIdx: Number(raw.chapter_idx ?? raw.chapterIdx ?? 1) || 1,
    pageIdx: Number(raw.page_idx ?? raw.pageIdx ?? 0) || 0,
    pct: Number(raw.pct ?? 0) || 0,
    openedAt: raw.opened_at ?? raw.openedAt ?? raw.updated_at ?? null,
  };
}

export function normalizeHistory(payload) {
  if (!payload) return [];
  if (Array.isArray(payload)) return payload.map(normalizeHistoryEntry).filter(Boolean);
  const source = payload.history ?? payload.items ?? payload.entries ?? payload.reads;
  if (!Array.isArray(source)) return [];
  return source.map(normalizeHistoryEntry).filter(Boolean);
}
