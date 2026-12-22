/**
 * Luthesca — immersive reader document lock, pointer/touch pager, and shared
 * Material You 3 stretchy edge-pull chapter transition binding for novels/AO3.
 */

import { compactPullLabel, createChapterEdgePull } from "./reader_edge_pull.js";
import { chapterMetaOf, chapterNavigation } from "./reader_novel_config.js";

const SWIPE_THRESHOLD = 36;
const TAP_SLOP = 10;
const LONG_PRESS_MS = 500;
const TAP_ZONE = 0.3;
const SCROLL_EPSILON_PX = 4;

/**
 * Checks whether a readable chapter or sibling series volume exists in `delta` direction.
 */
export function hasAdjacentNovelTarget(reader, delta) {
  const nav = chapterNavigation(reader.work, reader.chapterIdx);
  if (delta > 0) return nav.next !== null || Boolean(reader.opts?.onNavigateWork && reader.neighbors?.next_work_id);
  return nav.previous !== null || Boolean(reader.opts?.onNavigateWork && reader.neighbors?.prev_work_id);
}

/**
 * Navigates to the adjacent readable chapter, or chains seamlessly to the sibling series volume.
 */
export function stepAdjacentNovelTarget(reader, delta, { landAtEndOnPrev = true } = {}) {
  const nav = chapterNavigation(reader.work, reader.chapterIdx);
  if (delta > 0) {
    if (nav.next !== null) { void reader.setChapter(nav.next, { position: "start" }); return true; }
    if (reader.opts?.onNavigateWork && reader.neighbors?.next_work_id) {
      reader.flushBeacon();
      reader.opts.onNavigateWork(reader.neighbors.next_work_id, { position: "start" });
      return true;
    }
    return false;
  }
  if (nav.previous !== null) {
    void reader.setChapter(nav.previous, { position: landAtEndOnPrev ? "end" : "start" });
    return true;
  }
  if (reader.opts?.onNavigateWork && reader.neighbors?.prev_work_id) {
    reader.flushBeacon();
    reader.opts.onNavigateWork(reader.neighbors.prev_work_id, { position: landAtEndOnPrev ? "end" : "start" });
    return true;
  }
  return false;
}

/**
 * Resolves the previous & next pull targets for a Novel/AO3 reader, seamlessly
 * chaining to sibling series volumes via `reader.neighbors` at work boundaries.
 */
export function resolveNovelPullTargets(reader) {
  const nav = chapterNavigation(reader.work, reader.chapterIdx);
  const neighbors = reader.neighbors;
  const canChainWork = Boolean(reader.opts?.onNavigateWork);

  let prevTarget;
  if (nav.previous !== null) {
    const meta = chapterMetaOf(reader.work, nav.previous);
    prevTarget = {
      label: compactPullLabel({ chapterIdx: nav.previous, title: meta?.title, fallback: "Previous" }),
      isAvailable: true,
    };
  } else if (canChainWork && neighbors?.prev_work_id) {
    prevTarget = {
      label: compactPullLabel({ title: neighbors.prev_title, fallback: "Prev volume" }),
      isAvailable: true,
    };
  } else {
    prevTarget = { label: "Start", isAvailable: false };
  }

  let nextTarget;
  if (nav.next !== null) {
    const meta = chapterMetaOf(reader.work, nav.next);
    nextTarget = {
      label: compactPullLabel({ chapterIdx: nav.next, title: meta?.title, fallback: "Next" }),
      isAvailable: true,
    };
  } else if (canChainWork && neighbors?.next_work_id) {
    nextTarget = {
      label: compactPullLabel({ title: neighbors.next_title, fallback: "Next volume" }),
      isAvailable: true,
    };
  } else {
    nextTarget = { label: "Finished", isAvailable: false };
  }

  return { prevTarget, nextTarget };
}

/**
 * Attaches touch/pointer tap-zones, swipe page turns, and live stretchy M3
 * boundary edge-pull (both paginated & continuous scroll, pointer + wheel) to
 * `reader`. Returns an idempotent controller with `handleWheel`, `syncScrollEdge`,
 * `reset`, and `destroy`.
 */
export function attachNovelEdgePull(reader) {
  const surface = reader.stage;
  if (!surface || typeof surface.addEventListener !== "function") {
    return {
      handleWheel: () => false,
      syncScrollEdge: () => {},
      reset: () => {},
      destroy: () => {},
    };
  }
  const win = surface.ownerDocument?.defaultView ?? null;
  const coarseQuery = typeof win?.matchMedia === "function" ? win.matchMedia("(pointer: coarse)") : null;
  const isCoarse = () => Boolean(coarseQuery?.matches) || Boolean(win && "ontouchstart" in win);

  const edgePull = createChapterEdgePull({
    container: reader.shell,
    onCommit: (direction) => {
      reader.stepAdjacent(direction === "next" ? 1 : -1, { landAtEndOnPrev: true });
    },
  });

  let gesture = null;
  let detached = false;

  const isReady = () => reader.phase === "ready" && !reader.disposed && !detached;
  const dialogOpen = () => Boolean(reader.settingsRefs?.dialog?.open || reader.tocRefs?.dialog?.open || reader.search?.open);

  const ignoreTarget = (target) => {
    if (!target || typeof target.closest !== "function") return true;
    return target.closest("a, button, input, select, textarea, summary, [contenteditable='true']") !== null;
  };

  const hasSelection = () => {
    try {
      const selection = win?.getSelection?.();
      return Boolean(selection && String(selection.toString()).trim() !== "");
    } catch {
      return false;
    }
  };

  const atScrollTop = () => surface.scrollTop <= SCROLL_EPSILON_PX;
  const atScrollBottom = () => surface.scrollTop + surface.clientHeight >= surface.scrollHeight - SCROLL_EPSILON_PX;

  const syncScrollEdge = () => {
    if (reader.mode !== "continuous") return;
    edgePull.syncEdgeArrival("top", atScrollTop());
    edgePull.syncEdgeArrival("bottom", atScrollBottom());
  };

  const onPointerDown = (event) => {
    if (!isReady() || dialogOpen()) return;
    if (event.button !== undefined && event.button !== 0 && event.pointerType === "mouse") return;
    if (ignoreTarget(event.target) || hasSelection()) return;
    if (event.pointerType === "mouse" && !isCoarse()) return;
    gesture = {
      id: event.pointerId,
      pointerType: event.pointerType,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      startedAt: Date.now(),
      moved: false,
      pullingEdge: null,
    };
  };

  const onPointerMove = (event) => {
    if (!gesture || event.pointerId !== gesture.id) return;
    if (!isReady() || hasSelection()) {
      if (gesture.pullingEdge) edgePull.cancel();
      gesture = null;
      return;
    }
    const stepDx = event.clientX - gesture.lastX;
    const stepDy = event.clientY - gesture.lastY;
    const totalDx = event.clientX - gesture.startX;
    const totalDy = event.clientY - gesture.startY;
    gesture.lastX = event.clientX;
    gesture.lastY = event.clientY;
    if (Math.abs(totalDx) > TAP_SLOP || Math.abs(totalDy) > TAP_SLOP) {
      gesture.moved = true;
    }

    const { prevTarget, nextTarget } = resolveNovelPullTargets(reader);

    if (gesture.pullingEdge) {
      const edge = gesture.pullingEdge;
      const isHoriz = edge === "start" || edge === "end";
      const dir = edge === "start" || edge === "top" ? "prev" : "next";
      const stepPrimary = isHoriz ? stepDx : stepDy;
      const signedStep = edge === "start" || edge === "top" ? stepPrimary : -stepPrimary;
      const target = dir === "prev" ? prevTarget : nextTarget;
      const consumed = edgePull.dragDelta(edge, dir, target, signedStep);
      if (!consumed) gesture.pullingEdge = null;
      return;
    }

    if (reader.mode === "paginated") {
      if (Math.abs(totalDx) > TAP_SLOP && Math.abs(totalDx) > Math.abs(totalDy) * 1.15) {
        if (totalDx > 0 && reader.pageIdx <= 0) {
          if (edgePull.dragDelta("start", "prev", prevTarget, totalDx)) gesture.pullingEdge = "start";
        } else if (totalDx < 0 && reader.pageIdx >= reader.pageCount - 1) {
          if (edgePull.dragDelta("end", "next", nextTarget, -totalDx)) gesture.pullingEdge = "end";
        }
      }
    } else if (Math.abs(totalDy) > TAP_SLOP && Math.abs(totalDy) > Math.abs(totalDx) * 1.15) {
      if (totalDy > 0 && atScrollTop()) {
        if (edgePull.dragDelta("top", "prev", prevTarget, totalDy)) gesture.pullingEdge = "top";
      } else if (totalDy < 0 && atScrollBottom()) {
        if (edgePull.dragDelta("bottom", "next", nextTarget, -totalDy)) gesture.pullingEdge = "bottom";
      }
    }
  };

  const onPointerUp = (event) => {
    if (!gesture || event.pointerId !== gesture.id) return;
    const current = gesture;
    gesture = null;
    if (current.pullingEdge) {
      edgePull.release();
      return;
    }
    if (!isReady() || reader.mode !== "paginated" || !isCoarse()) return;
    const dx = event.clientX - current.startX;
    const dy = event.clientY - current.startY;
    const moved = current.moved || Math.abs(dx) > TAP_SLOP || Math.abs(dy) > TAP_SLOP;
    if (moved) {
      if (Math.abs(dx) >= SWIPE_THRESHOLD && Math.abs(dx) > Math.abs(dy) * 1.4) {
        reader.turnPage(dx < 0 ? 1 : -1);
      }
      return;
    }
    if (Date.now() - current.startedAt > LONG_PRESS_MS) return;
    const rect = surface.getBoundingClientRect();
    const ratio = rect.width > 0 ? (event.clientX - rect.left) / rect.width : 0.5;
    if (ratio <= TAP_ZONE) reader.turnPage(-1);
    else if (ratio >= 1 - TAP_ZONE) reader.turnPage(1);
    else reader.toggleFocusMode();
  };

  const onCancel = () => {
    if (gesture?.pullingEdge) edgePull.cancel();
    gesture = null;
  };

  const handleWheel = (event) => {
    if (!isReady() || dialogOpen()) return false;
    const { prevTarget, nextTarget } = resolveNovelPullTargets(reader);

    if (reader.mode === "paginated") {
      const delta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
      if (Math.abs(delta) < 6) return false;
      const atStart = reader.pageIdx <= 0 && delta < 0;
      const atEnd = reader.pageIdx >= reader.pageCount - 1 && delta > 0;
      // Dwell guard: inertial/wheel momentum that merely turns onto an edge
      // page must not arm the pull until the reader rests there briefly.
      edgePull.syncEdgeArrival("start", atStart);
      edgePull.syncEdgeArrival("end", atEnd);
      if (atStart || atEnd) {
        event.preventDefault();
        event.stopPropagation();
        const edge = atStart ? "start" : "end";
        const dir = atStart ? "prev" : "next";
        edgePull.wheelDelta(edge, dir, atStart ? prevTarget : nextTarget, Math.abs(delta), { requireDwell: true });
        return true;
      }
      return false;
    }

    // Continuous scroll mode: accumulate overscroll past top/bottom after brief dwell guard.
    if (Math.abs(event.deltaY) < 6 || Math.abs(event.deltaX) > Math.abs(event.deltaY)) return false;
    syncScrollEdge();
    if (event.deltaY < 0 && atScrollTop()) {
      if (edgePull.wheelDelta("top", "prev", prevTarget, Math.abs(event.deltaY), { requireDwell: true })) {
        event.preventDefault();
        return true;
      }
    } else if (event.deltaY > 0 && atScrollBottom()) {
      if (edgePull.wheelDelta("bottom", "next", nextTarget, Math.abs(event.deltaY), { requireDwell: true })) {
        event.preventDefault();
        return true;
      }
    }
    return false;
  };

  surface.addEventListener("pointerdown", onPointerDown);
  surface.addEventListener("pointermove", onPointerMove);
  surface.addEventListener("pointerup", onPointerUp);
  surface.addEventListener("pointercancel", onCancel);
  surface.addEventListener("pointerleave", onCancel);

  return {
    handleWheel,
    syncScrollEdge,
    reset: () => edgePull.reset(),
    destroy: () => {
      if (detached) return;
      detached = true;
      gesture = null;
      surface.removeEventListener("pointerdown", onPointerDown);
      surface.removeEventListener("pointermove", onPointerMove);
      surface.removeEventListener("pointerup", onPointerUp);
      surface.removeEventListener("pointercancel", onCancel);
      surface.removeEventListener("pointerleave", onCancel);
      edgePull.destroy();
    },
  };
}

/** Locks/unlocks underlying document scroll while the immersive reader is mounted. */
export function setImmersiveDocument(doc, active) {
  const html = doc?.documentElement;
  if (!html) return;
  html.classList.toggle("novel-reader-open", Boolean(active));
}
