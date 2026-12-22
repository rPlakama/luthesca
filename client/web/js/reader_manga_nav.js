/**
 * Luthesca — Series neighbor prefetch, boundary navigation, and shared Material
 * You 3 stretchy edge-pull chapter transition controller for the fixed-page
 * manga reader (`reader_manga.js`).
 *
 * Extracted to keep `reader_manga.js` inside the 800-LOC modularity budget and
 * inherit the shared `reader_edge_pull.js` primitive.
 */

import { compactPullLabel, createChapterEdgePull } from "./reader_edge_pull.js";

const WHEEL_COOLDOWN_MS = 140;
const EDGE_EPSILON_PX = 4;
const DRAG_SLOP_PX = 10;

export function createMangaNeighborController({
  apiBase,
  workId,
  element,
  stage,
  signal,
  getView,
  getModeId,
  flushProgress,
  onNavigateWork,
  nextPage,
  previousPage,
}) {
  const base = String(apiBase || "/api/v1").replace(/\/$/, "");
  let neighbors = null;
  let nextPrefetched = false;
  let prevPrefetched = false;
  let navigating = false;
  let lastWheelAt = 0;
  let dragState = null;

  const getSpreadBounds = () => {
    const view = getView();
    const pages = view.spread?.read?.length ? view.spread.read : [view.page];
    return {
      minPage: Math.min(...pages),
      maxPage: Math.max(...pages),
      pageCount: Math.max(1, view.pageCount),
    };
  };

  const getTargets = () => ({
    prevTarget: neighbors?.prev_work_id
      ? { label: compactPullLabel({ title: neighbors.prev_title, fallback: "Previous" }), isAvailable: true }
      : { label: "Start", isAvailable: false },
    nextTarget: neighbors?.next_work_id
      ? { label: compactPullLabel({ title: neighbors.next_title, fallback: "Next" }), isAvailable: true }
      : { label: "Finished", isAvailable: false },
  });

  const navigate = (delta, { fromEnd = false } = {}) => {
    const view = getView();
    if (view.destroyed || navigating) return false;
    const targetId = delta > 0 ? neighbors?.next_work_id : neighbors?.prev_work_id;
    element.dispatchEvent(new CustomEvent("luthesca:chapter-nav", {
      bubbles: true,
      detail: { delta, chapter: 1, workId: targetId ?? null },
    }));
    if (!targetId) return false;
    navigating = true;
    flushProgress();
    if (typeof onNavigateWork === "function") {
      onNavigateWork(targetId, {
        mode: getModeId(),
        direction: view.direction === 1 ? "rtl" : "ltr",
        coverAlone: view.coverAlone,
        night: view.night,
        fromEnd: delta < 0 && Boolean(fromEnd),
      });
    }
    return true;
  };

  const edgePull = createChapterEdgePull({
    container: element,
    onCommit: (direction) => {
      navigate(direction === "next" ? 1 : -1, { fromEnd: direction === "prev" });
    },
  });

  const maybePrefetchNextWork = () => {
    const view = getView();
    if (!nextPrefetched && neighbors?.next_work_id && view.page >= Math.max(0, view.pageCount - 6)) {
      nextPrefetched = true;
      const nextId = encodeURIComponent(String(neighbors.next_work_id));
      void fetch(`${base}/works/${nextId}/page-manifest`, { credentials: "same-origin" }).catch(() => {});
      for (let p = 0; p < 3; p += 1) {
        void fetch(`${base}/works/${nextId}/pages/${p}?max_edge=1440`, { credentials: "same-origin" }).catch(() => {});
      }
    }
    if (!prevPrefetched && neighbors?.prev_work_id && view.page <= 2) {
      prevPrefetched = true;
      const prevId = encodeURIComponent(String(neighbors.prev_work_id));
      // Backward transitions land on the previous volume's LAST page: warm the
      // manifest, then the final pages once the page count is known.
      void fetch(`${base}/works/${prevId}/page-manifest`, { credentials: "same-origin" })
        .then((resp) => (resp.ok ? resp.json() : null))
        .then((manifest) => {
          const count = Math.max(0, Number(manifest?.page_count) || 0);
          for (let p = Math.max(0, count - 3); p < count; p += 1) {
            void fetch(`${base}/works/${prevId}/pages/${p}?max_edge=1440`, { credentials: "same-origin" }).catch(() => {});
          }
        })
        .catch(() => {});
    }
  };

  const neighborsUrl = `${base}/works/${encodeURIComponent(String(workId))}/neighbors`;
  void fetch(neighborsUrl, { credentials: "same-origin", signal })
    .then((resp) => (resp.ok ? resp.json() : null))
    .then((data) => {
      if (data && !getView().destroyed) {
        neighbors = data;
        maybePrefetchNextWork();
      }
    })
    .catch(() => {});

  const isAtWebtoonTop = () => {
    const view = getView();
    if (view.mode !== 2 || !stage) return false;
    return stage.scrollTop <= EDGE_EPSILON_PX;
  };

  const isAtWebtoonBottom = () => {
    const view = getView();
    if (view.mode !== 2 || !stage) return false;
    return stage.scrollTop + stage.clientHeight >= stage.scrollHeight - EDGE_EPSILON_PX;
  };

  const syncWebtoonBottom = () => {
    const view = getView();
    if (view.mode !== 2) return;
    edgePull.syncEdgeArrival("top", isAtWebtoonTop());
    edgePull.syncEdgeArrival("bottom", isAtWebtoonBottom());
  };

  const handlePointerDown = (event) => {
    const view = getView();
    if (view.destroyed) return;
    dragState = {
      id: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      pullingEdge: null,
    };
  };

  const handlePointerMove = (event, { isUnzoomed = true } = {}) => {
    if (!dragState || event.pointerId !== dragState.id) return false;
    const view = getView();
    if (view.destroyed || !isUnzoomed) {
      if (dragState.pullingEdge) {
        edgePull.cancel();
        dragState.pullingEdge = null;
      }
      return false;
    }

    const stepDx = event.clientX - dragState.lastX;
    const stepDy = event.clientY - dragState.lastY;
    const totalDx = event.clientX - dragState.startX;
    const totalDy = event.clientY - dragState.startY;
    dragState.lastX = event.clientX;
    dragState.lastY = event.clientY;

    const { prevTarget, nextTarget } = getTargets();
    const isRtl = view.direction === 1;

    if (dragState.pullingEdge) {
      const edge = dragState.pullingEdge;
      const isHoriz = edge === "start" || edge === "end";
      const stepPrimary = isHoriz ? stepDx : stepDy;
      const signedStep = edge === "start" || edge === "top" ? stepPrimary : -stepPrimary;
      const dir = isHoriz
        ? ((edge === "start") === isRtl ? "next" : "prev")
        : (edge === "top" ? "prev" : "next");
      const target = dir === "prev" ? prevTarget : nextTarget;
      const consumed = edgePull.dragDelta(edge, dir, target, signedStep);
      if (!consumed) dragState.pullingEdge = null;
      return true;
    }

    if (view.mode === 2) {
      if (Math.abs(totalDy) > DRAG_SLOP_PX && Math.abs(totalDy) > Math.abs(totalDx) * 1.15) {
        if (totalDy > 0 && isAtWebtoonTop()) {
          if (edgePull.dragDelta("top", "prev", prevTarget, totalDy)) {
            dragState.pullingEdge = "top";
            return true;
          }
        } else if (totalDy < 0 && isAtWebtoonBottom()) {
          if (edgePull.dragDelta("bottom", "next", nextTarget, -totalDy)) {
            dragState.pullingEdge = "bottom";
            return true;
          }
        }
      }
      return false;
    }

    // Single / Double horizontal paged modes.
    if (Math.abs(totalDx) > DRAG_SLOP_PX && Math.abs(totalDx) > Math.abs(totalDy) * 1.15) {
      const { minPage, maxPage, pageCount } = getSpreadBounds();
      const atStart = minPage <= 0;
      const atEnd = maxPage >= pageCount - 1;
      if (totalDx > 0) {
        // Dragging right pulls from the left ("start") edge: PREV in LTR, NEXT in RTL.
        const dir = isRtl ? "next" : "prev";
        const atBoundary = dir === "prev" ? atStart : atEnd;
        if (atBoundary) {
          const target = dir === "prev" ? prevTarget : nextTarget;
          if (edgePull.dragDelta("start", dir, target, totalDx)) {
            dragState.pullingEdge = "start";
            return true;
          }
        }
      } else if (totalDx < 0) {
        // Dragging left pulls from the right ("end") edge: NEXT in LTR, PREV in RTL.
        const dir = isRtl ? "prev" : "next";
        const atBoundary = dir === "prev" ? atStart : atEnd;
        if (atBoundary) {
          const target = dir === "prev" ? prevTarget : nextTarget;
          if (edgePull.dragDelta("end", dir, target, -totalDx)) {
            dragState.pullingEdge = "end";
            return true;
          }
        }
      }
    }
    return false;
  };

  const handlePointerUp = (event) => {
    if (!dragState || event.pointerId !== dragState.id) return false;
    const wasPulling = Boolean(dragState.pullingEdge);
    dragState = null;
    if (wasPulling) {
      edgePull.release();
      return true;
    }
    return false;
  };

  const handlePointerCancel = () => {
    if (dragState?.pullingEdge) edgePull.cancel();
    dragState = null;
  };

  const handleUnzoomedWheel = (event) => {
    const view = getView();
    if (view.destroyed) return false;
    const { prevTarget, nextTarget } = getTargets();

    if (view.mode === 2) {
      syncWebtoonBottom();
      if (event.deltaY < 0 && isAtWebtoonTop()) {
        if (edgePull.wheelDelta("top", "prev", prevTarget, Math.abs(event.deltaY), { requireDwell: true })) {
          event.preventDefault();
          return true;
        }
      } else if (event.deltaY > 0 && isAtWebtoonBottom()) {
        if (edgePull.wheelDelta("bottom", "next", nextTarget, Math.abs(event.deltaY), { requireDwell: true })) {
          event.preventDefault();
          return true;
        }
      }
      return false;
    }

    const delta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
    if (Math.abs(delta) < 6) return false;
    event.preventDefault();

    const { minPage, maxPage, pageCount } = getSpreadBounds();
    const isRtl = view.direction === 1;
    const atEnd = delta > 0 && maxPage >= pageCount - 1;
    const atStart = delta < 0 && minPage <= 0;
    // Track edge arrival so inertial trackpad momentum after turning onto the
    // boundary page cannot arm the stretchy pull before the dwell guard passes.
    const edge = delta > 0 ? (isRtl ? "start" : "end") : (isRtl ? "end" : "start");
    edgePull.syncEdgeArrival(edge, delta > 0 ? atEnd : atStart);
    if (atEnd) {
      edgePull.wheelDelta(edge, "next", nextTarget, Math.abs(delta), { requireDwell: true });
      return true;
    }
    if (atStart) {
      edgePull.wheelDelta(edge, "prev", prevTarget, Math.abs(delta), { requireDwell: true });
      return true;
    }

    const now = Date.now();
    if (now - lastWheelAt < WHEEL_COOLDOWN_MS) return true;
    lastWheelAt = now;
    if (delta > 0) nextPage();
    else previousPage();
    return true;
  };

  return {
    get neighbors() { return neighbors; },
    hasNext: () => Boolean(neighbors?.next_work_id),
    hasPrev: () => Boolean(neighbors?.prev_work_id),
    maybePrefetchNextWork,
    syncWebtoonBottom,
    navigate,
    handlePointerDown,
    handlePointerMove,
    handlePointerUp,
    handlePointerCancel,
    handleUnzoomedWheel,
    destroy: () => {
      dragState = null;
      edgePull.destroy();
    },
  };
}
