/**
 * Luthesca — immersive reader document lock & pointer/touch pager.
 *
 * Manages:
 *  - `setImmersiveDocument(doc, active)` — locks underlying document scroll
 *    while the `100dvh` fixed novel reader overlay is mounted.
 *  - `attachPointerPager()` — left/right tap zones, center tap (Focus mode),
 *    and horizontal swipe page turns on coarse/touch pointers while preserving
 *    native text selection on desktop.
 */

const SWIPE_THRESHOLD = 36;
const TAP_SLOP = 10;
const LONG_PRESS_MS = 500;
const TAP_ZONE = 0.3;

/**
 * Attaches touch/pointer tap-zone and horizontal-swipe page turns to `surface`.
 * Returns an idempotent detach function.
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

    if (!isCoarse()) return;
    if (moved) {
      const horizontal = Math.abs(dx) >= SWIPE_THRESHOLD && Math.abs(dx) > Math.abs(dy) * 1.4;
      if (horizontal) onTurn(dx < 0 ? 1 : -1);
      return;
    }
    if (Date.now() - current.startedAt > LONG_PRESS_MS) return;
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

/** Locks/unlocks underlying document scroll while the immersive reader is mounted. */
export function setImmersiveDocument(doc, active) {
  const html = doc?.documentElement;
  if (!html) return;
  html.classList.toggle("novel-reader-open", Boolean(active));
}
