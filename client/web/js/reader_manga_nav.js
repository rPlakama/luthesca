/**
 * Luthesca — Series neighbor prefetch & chapter auto-advance helper for the
 * fixed-page manga reader (`reader_manga.js`).
 *
 * Extracted to keep `reader_manga.js` inside the 800-LOC modularity budget.
 */

const WHEEL_COOLDOWN_MS = 140;
const WEBTOON_BOTTOM_DWELL_MS = 220;
const BOTTOM_EPSILON_PX = 4;

/**
 * Manages adjacent chapter/work lookup, prefetching, wheel page turns, and
 * seamless next-chapter initiation on page-next past the final page.
 */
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
  let navigating = false;
  let lastWheelAt = 0;
  let webtoonBottomSince = 0;

  const maybePrefetchNextWork = () => {
    const view = getView();
    if (nextPrefetched || !neighbors?.next_work_id || view.page < Math.max(0, view.pageCount - 6)) return;
    nextPrefetched = true;
    const nextId = encodeURIComponent(String(neighbors.next_work_id));
    void fetch(`${base}/works/${nextId}/page-manifest`, { credentials: "same-origin" }).catch(() => {});
    for (let p = 0; p < 3; p += 1) {
      void fetch(`${base}/works/${nextId}/pages/${p}?max_edge=1440`, { credentials: "same-origin" }).catch(() => {});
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

  const isAtWebtoonBottom = () => {
    const view = getView();
    if (view.mode !== 2 || !stage) return false;
    return stage.scrollTop + stage.clientHeight >= stage.scrollHeight - BOTTOM_EPSILON_PX;
  };

  const syncWebtoonBottom = () => {
    if (isAtWebtoonBottom()) {
      if (webtoonBottomSince === 0) webtoonBottomSince = performance.now();
    } else {
      webtoonBottomSince = 0;
    }
  };

  const canAdvanceFromWebtoonBottom = () => {
    syncWebtoonBottom();
    return webtoonBottomSince > 0 && performance.now() - webtoonBottomSince >= WEBTOON_BOTTOM_DWELL_MS;
  };

  const navigate = (delta) => {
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
      });
    }
    return true;
  };

  const handleUnzoomedWheel = (event) => {
    const view = getView();
    if (view.destroyed) return false;
    if (view.mode === 2) {
      syncWebtoonBottom();
      if (event.deltaY > 0 && view.page >= view.pageCount - 1 && neighbors?.next_work_id && canAdvanceFromWebtoonBottom()) {
        event.preventDefault();
        return navigate(1);
      }
      return false;
    }
    const delta = Math.abs(event.deltaY) >= Math.abs(event.deltaX) ? event.deltaY : event.deltaX;
    if (Math.abs(delta) < 8) return false;
    event.preventDefault();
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
    canAdvanceFromWebtoonBottom,
    navigate,
    handleUnzoomedWheel,
  };
}
