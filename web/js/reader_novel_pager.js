/**
 * Luthesca — paginated-reader input + document-scroll ownership
 * (`reader_novel`, §A.1.7).
 *
 * The paged reader owns the document scroll while it shows a page window: the
 * shell appbar and the fixed compact navigation stay put, the window is locked
 * (`html.novel-paged-lock { overflow: hidden }`) and the page window is scrolled
 * under the appbar so that no part of a page is hidden behind chrome. This
 * module also implements the mobile page-turn gestures (tap zones + horizontal
 * swipe) on the reading surface; desktop keeps native text selection and uses
 * the HUD/keyboard.
 *
 * Pure DOM add-on: no framework, no inline handlers, no bundler.
 */

/** Minimum horizontal travel (CSS px) for a swipe page turn. */
const SWIPE_THRESHOLD = 36;
/** Movement above which a pointer sequence is no longer a tap. */
const TAP_SLOP = 10;
/** A press longer than this is a text selection / long-press, not a tap. */
const LONG_PRESS_MS = 500;
/** Left/right tap-zone fractions of the reading surface. */
const TAP_ZONE = 0.3;

/**
 * Attaches the pointer pager to the reading surface.
 *
 * `isActive()` gates it (paginated mode + reader ready), `onTurn(delta)` flips a
 * page (`+1` forward) and `onCenterTap()` toggles the reader chrome. Returns an
 * idempotent detach function.
 */
export function attachPointerPager({ surface, isActive, onTurn, onCenterTap = null }) {
  if (!surface || typeof surface.addEventListener !== "function") return () => {};
  const win = surface.ownerDocument?.defaultView ?? null;
  const coarseQuery = typeof win?.matchMedia === "function" ? win.matchMedia("(pointer: coarse)") : null;
  const isCoarse = () => Boolean(coarseQuery?.matches) || Boolean(win && "ontouchstart" in win);
  let gesture = null;
  let detached = false;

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

  const onPointerDown = (event) => {
    if (detached || !isActive()) return;
    if (event.button !== undefined && event.button !== 0 && event.pointerType === "mouse") return;
    if (ignoreTarget(event.target) || hasSelection()) return;
    gesture = {
      id: event.pointerId,
      pointerType: event.pointerType,
      x: event.clientX,
      y: event.clientY,
      startedAt: Date.now(),
      moved: false,
    };
    if (event.pointerType === "touch" && typeof surface.setPointerCapture === "function") {
      try { surface.setPointerCapture(event.pointerId); } catch { /* capture is best-effort */ }
    }
  };

  const onPointerMove = (event) => {
    if (!gesture || event.pointerId !== gesture.id) return;
    if (Math.abs(event.clientX - gesture.x) > TAP_SLOP || Math.abs(event.clientY - gesture.y) > TAP_SLOP) {
      gesture.moved = true;
    }
  };

  const onPointerUp = (event) => {
    if (!gesture || event.pointerId !== gesture.id) return;
    const current = gesture;
    gesture = null;
    if (detached || !isActive()) return;
    const dx = event.clientX - current.x;
    const dy = event.clientY - current.y;
    const moved = current.moved || Math.abs(dx) > TAP_SLOP || Math.abs(dy) > TAP_SLOP;

    if (!isCoarse()) return; // desktop: HUD/keyboard, native selection
    if (moved) {
      const horizontal = Math.abs(dx) >= SWIPE_THRESHOLD && Math.abs(dx) > Math.abs(dy) * 1.4;
      if (horizontal) onTurn(dx < 0 ? 1 : -1);
      return;
    }
    if (Date.now() - current.startedAt > LONG_PRESS_MS) return; // long-press selection
    const rect = surface.getBoundingClientRect();
    const ratio = rect.width > 0 ? (event.clientX - rect.left) / rect.width : 0.5;
    if (ratio <= TAP_ZONE) onTurn(-1);
    else if (ratio >= 1 - TAP_ZONE) onTurn(1);
    else if (onCenterTap) onCenterTap();
  };

  const cancel = () => { gesture = null; };

  surface.addEventListener("pointerdown", onPointerDown);
  surface.addEventListener("pointermove", onPointerMove);
  surface.addEventListener("pointerup", onPointerUp);
  surface.addEventListener("pointercancel", cancel);
  surface.addEventListener("pointerleave", cancel);

  return () => {
    if (detached) return;
    detached = true;
    gesture = null;
    surface.removeEventListener("pointerdown", onPointerDown);
    surface.removeEventListener("pointermove", onPointerMove);
    surface.removeEventListener("pointerup", onPointerUp);
    surface.removeEventListener("pointercancel", cancel);
    surface.removeEventListener("pointerleave", cancel);
  };
}

/**
 * Marks the document as owned by the paged reader.
 *
 * The class is used for CSS (`overscroll-behavior`) and diagnostics; it does
 * NOT set `overflow: hidden` because that turns the document into a scroll
 * container and breaks `position: sticky` for the appbar/HUD. The reader keeps
 * the document parked itself: `pinStageToBand()` on layout changes and a
 * snap-back in the scroll handler, with touch/wheel page turns intercepted on
 * the reading surface.
 */
export function setPagedDocument(doc, active) {
  const html = doc?.documentElement;
  if (!html) return;
  html.classList.toggle("novel-paged", Boolean(active));
}

/** `true` while the paged reader owns the document scroll. */
export function isPagedDocument(doc) {
  return Boolean(doc?.documentElement?.classList?.contains("novel-paged"));
}

/**
 * Scrolls the document so the page window starts exactly `targetTop` px below
 * the viewport top (under the sticky appbar). Returns the applied scrollTop.
 */
export function pinStageToBand({ stage, targetTop = 0 }) {
  const win = stage?.ownerDocument?.defaultView ?? null;
  if (!stage || !win) return 0;
  const rect = stage.getBoundingClientRect();
  const top = Number(win.scrollY) || 0;
  const target = Math.max(0, Math.round(top + rect.top - Math.max(0, Math.round(targetTop))));
  if (Math.abs(top - target) > 1) win.scrollTo({ top: target, left: 0, behavior: "instant" });
  return target;
}
