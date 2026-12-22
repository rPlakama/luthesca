/**
 * Luthesca — Shared Material You 3 Expressive Stretchy Chapter Edge Pull.
 *
 * 1:1 kinematic & visual parity with Android Mobile's `ChapterEdgePullState.kt`
 * and `StretchyChapterEdgeOverlay.kt`. Reused across:
 *   - Local Novel / Book reader (paginated & continuous scroll + /neighbors)
 *   - AO3 reader (inherits mountNovelReader)
 *   - Manga / Fixed-Page reader (Single/Double LTR & RTL, Webtoon, PDF fallback)
 *
 * Supports direct 1:1 touch/pointer dragging AND desktop mouse-wheel / trackpad
 * accumulation with an edge-arrival dwell guard against inertial overshoot.
 */

const SVG_NS = "http://www.w3.org/2000/svg";
const THRESHOLD_PX = 92;
const MAX_OFFSET_PX = 74;
const DEADZONE_PROGRESS = 0.12;
const PHASE_IN_END = 0.48;
const LABEL_START = 0.48;
const LABEL_END = 0.78;
const ARM_THRESHOLD = 1.0;
const DISARM_HYSTERESIS = 0.85;
const MAX_PROGRESS = 1.35;
const MUTED_MAX_PROGRESS = 0.62;
const MUTED_RESISTANCE = 2.35;
const WHEEL_IDLE_MS = 320;
const EDGE_DWELL_MS = 220;

/** Exposed for the pure pull-math unit test (no DOM needed). */
export const EDGE_PULL_LIMITS = Object.freeze({
  THRESHOLD_PX, MAX_OFFSET_PX, DEADZONE_PROGRESS, ARM_THRESHOLD, DISARM_HYSTERESIS,
  MAX_PROGRESS, MUTED_MAX_PROGRESS, MUTED_RESISTANCE, EDGE_DWELL_MS, WHEEL_IDLE_MS,
});

const ICON_PATHS = Object.freeze({
  start: ["M19 12H5", "M12 19l-7-7 7-7"],
  end: ["M5 12h14", "M12 5l7 7-7 7"],
  top: ["M12 19V5", "M5 12l7-7 7 7"],
  bottom: ["M12 5v14", "M19 12l-7 7-7-7"],
  mutedPrev: ["M18 18V6", "M14 12 7 6v12z"],
  mutedNext: ["M5 13l4 4L19 7"],
});

const prefersReducedMotion = () =>
  typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;

const isCoarsePointer = () =>
  typeof matchMedia === "function" && matchMedia("(pointer: coarse)").matches;

/** Formats a concise label for the expanding M3 stretchy pill (matches Mobile `compactPullLabel`). */
export function compactPullLabel({ chapterIdx = null, title = "", fallback = "Next", maxChars = 20 } = {}) {
  const num = Number(chapterIdx);
  if (Number.isFinite(num) && num >= 1) return `Ch. ${Math.floor(num)}`;
  const clean = String(title ?? "").trim();
  if (clean) {
    return clean.length <= maxChars ? clean : `${clean.slice(0, maxChars - 1).trimEnd()}…`;
  }
  return fallback;
}

function makeIconSvg(kind) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("class", "reader-edge-pull__icon");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  for (const d of ICON_PATHS[kind] ?? ICON_PATHS.end) {
    const path = document.createElementNS(SVG_NS, "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  return svg;
}

function clamp(v, lo, hi) {
  return Math.min(hi, Math.max(lo, v));
}

/**
 * Pure pull kinematics shared by pointer drag and wheel impulses: rubber-band
 * (asymptotic) offset, progress cap, and the arm/disarm hysteresis.
 * Mirrors Android's `ChapterEdgePullState` transfer function.
 */
export function pullProgressFor({ deltaPx = 0, baseRawPx = 0, isAvailable = true, wasArmed = false } = {}) {
  const effective = isAvailable ? (Number(deltaPx) || 0) : (Number(deltaPx) || 0) / MUTED_RESISTANCE;
  const rawPx = Math.max(0, (Number(baseRawPx) || 0) + effective);
  const cap = isAvailable ? MAX_PROGRESS : MUTED_MAX_PROGRESS;
  const progress = Math.min(cap, rawPx / THRESHOLD_PX);
  const offsetCap = isAvailable ? MAX_OFFSET_PX : MAX_OFFSET_PX * 0.45;
  const offsetPx = offsetCap * (1 - Math.exp(-rawPx / (THRESHOLD_PX * 1.15)));
  const armed = isAvailable && (wasArmed ? progress >= DISARM_HYSTERESIS : progress >= ARM_THRESHOLD);
  return { rawPx, progress, offsetPx, armed };
}

/**
 * Mounts one shared stretchy Material You 3 chapter edge-pull overlay inside `container`.
 */
export function createChapterEdgePull({ container, onCommit }) {
  const host = document.createElement("div");
  host.className = "reader-edge-pull";
  host.hidden = true;

  const live = document.createElement("span");
  live.className = "reader-edge-pull__live";
  live.setAttribute("role", "status");
  live.setAttribute("aria-live", "polite");
  live.setAttribute("aria-atomic", "true");

  const pill = document.createElement("div");
  pill.className = "reader-edge-pull__pill";
  pill.setAttribute("aria-hidden", "true");

  const iconSlot = document.createElement("span");
  const labelEl = document.createElement("span");
  labelEl.className = "reader-edge-pull__label";
  pill.append(iconSlot, labelEl);
  host.append(live, pill);
  container.append(host);

  let state = idleState();
  let currentIconKey = "";
  let lastAnnounced = "";
  let animFrame = 0;
  let wheelIdleTimer = 0;
  let edgeSince = { start: 0, end: 0, top: 0, bottom: 0 };
  let destroyed = false;

  function idleState() {
    return {
      edge: null,
      direction: null,
      target: null,
      rawPullPx: 0,
      progress: 0,
      easedOffsetPx: 0,
      phase: "idle", // idle | pulling | armed | committing | cancelling
      presence: 1,
      surge: 0,
      armedAt: 0,
    };
  }

  function stopAnim() {
    if (animFrame) {
      cancelAnimationFrame(animFrame);
      animFrame = 0;
    }
  }

  function clearWheelTimer() {
    if (wheelIdleTimer) {
      clearTimeout(wheelIdleTimer);
      wheelIdleTimer = 0;
    }
  }

  function iconKeyFor(edge, direction, target) {
    if (!target?.isAvailable) return direction === "prev" ? "mutedPrev" : "mutedNext";
    return edge;
  }

  function announce(text) {
    if (!text || text === lastAnnounced) return;
    lastAnnounced = text;
    live.textContent = text;
  }

  function render() {
    if (destroyed) return;
    if (state.phase === "idle" || !state.edge || !state.target) {
      host.hidden = true;
      pill.style.opacity = "0";
      return;
    }
    const reduced = prefersReducedMotion();
    const phaseInAlpha = clamp((state.progress - DEADZONE_PROGRESS) / (PHASE_IN_END - DEADZONE_PROGRESS), 0, 1);
    const alpha = clamp(phaseInAlpha * state.presence, 0, 1);
    if (alpha <= 0.005) {
      host.hidden = true;
      return;
    }
    host.hidden = false;

    const isArmed = state.phase === "armed" || state.phase === "committing";
    const isMuted = !state.target.isAvailable;
    const labelProgress = clamp((state.progress - LABEL_START) / (LABEL_END - LABEL_START), 0, 1);
    const showLabel = labelProgress > 0.05 && Boolean(state.target.label);

    pill.dataset.edge = state.edge;
    pill.dataset.armed = String(isArmed && !isMuted);
    pill.dataset.muted = String(isMuted);
    pill.dataset.hasLabel = String(showLabel);

    const nextIconKey = iconKeyFor(state.edge, state.direction, state.target);
    if (nextIconKey !== currentIconKey) {
      currentIconKey = nextIconKey;
      iconSlot.replaceChildren(makeIconSvg(nextIconKey));
    }

    if (labelEl.textContent !== state.target.label) {
      labelEl.textContent = state.target.label;
    }
    labelEl.style.opacity = showLabel ? String(labelProgress.toFixed(3)) : "0";

    let stretch = 1;
    if (!reduced) {
      if (isMuted) stretch = 1 + Math.min(state.progress, MUTED_MAX_PROGRESS) * 0.14;
      else if (isArmed) stretch = 1.06 + Math.max(0, state.progress - 1) * 0.16;
      else stretch = 1 + clamp(state.progress, 0, 1) * 0.34;
    }
    const crossSquash = reduced ? 1 : clamp(1 / Math.sqrt(stretch), 0.84, 1);
    const pop = isArmed && !isMuted && !reduced ? 1.06 : 1;
    const horizontal = state.edge === "start" || state.edge === "end";
    const scaleX = (horizontal ? stretch : crossSquash) * pop;
    const scaleY = (horizontal ? crossSquash : stretch) * pop;

    const travel = state.easedOffsetPx * state.presence + state.surge * 36;

    let tx = 0;
    let ty = 0;
    // Reduced motion: clean in-place crossfade pill pinned to its edge anchor
    // (the slide-in travel, spring surge and stretch are all skipped).
    if (!reduced) {
      if (state.edge === "start") { tx = travel - 12; ty = 0; }
      else if (state.edge === "end") { tx = -(travel - 12); ty = 0; }
      else if (state.edge === "top") { tx = 0; ty = travel - 12; }
      else if (state.edge === "bottom") { tx = 0; ty = -(travel - 12); }
    }

    const baseCenter = horizontal ? "translate3d(0, -50%, 0)" : "translate3d(-50%, 0, 0)";
    pill.style.opacity = String(alpha.toFixed(3));
    pill.style.transform = `${baseCenter} translate3d(${tx.toFixed(1)}px, ${ty.toFixed(1)}px, 0) scale(${scaleX.toFixed(3)}, ${scaleY.toFixed(3)})`;

    const iconSvg = iconSlot.firstElementChild;
    if (iconSvg) {
      const nudge = reduced ? 0 : clamp(state.progress, 0, 1) * 4;
      const ix = state.edge === "start" ? -nudge : state.edge === "end" ? nudge : 0;
      const iy = state.edge === "top" ? -nudge : state.edge === "bottom" ? nudge : 0;
      iconSvg.style.transform = `translate3d(${ix.toFixed(1)}px, ${iy.toFixed(1)}px, 0)`;
    }
  }

  function applyDelta(edge, direction, target, deltaPx) {
    if (destroyed || state.phase === "committing") return false;
    if (state.phase !== "idle" && state.phase !== "cancelling" && state.edge !== edge) return false;
    stopAnim();

    const baseRaw = state.edge === edge && state.phase !== "cancelling" ? state.rawPullPx : 0;
    const wasArmed = state.phase === "armed" && state.edge === edge;
    const { rawPx: nextRaw, progress, offsetPx: easedOffset, armed: nextArmed } = pullProgressFor({
      deltaPx, baseRawPx: baseRaw, isAvailable: target.isAvailable, wasArmed,
    });

    if (nextRaw <= 0.01) {
      if (state.phase !== "idle" && state.edge === edge) {
        lastAnnounced = "";
        state = idleState();
        render();
        return true;
      }
      return false;
    }

    if (nextArmed && !wasArmed) {
      if (isCoarsePointer() && typeof navigator?.vibrate === "function") {
        try { navigator.vibrate(12); } catch { /* ignore */ }
      }
      announce(`Release to open ${target.label}`);
    } else if (!target.isAvailable && progress > 0.35) {
      announce(target.label);
    }

    state = {
      edge,
      direction,
      target,
      rawPullPx: nextRaw,
      progress,
      easedOffsetPx: easedOffset,
      phase: nextArmed ? "armed" : "pulling",
      presence: 1,
      surge: 0,
      armedAt: nextArmed ? (wasArmed ? state.armedAt : performance.now()) : 0,
    };
    render();
    return true;
  }

  function animateRelease(committing) {
    stopAnim();
    const reduced = prefersReducedMotion();
    const start = performance.now();
    // Reduced motion keeps an opacity-only crossfade in place (no spring/surge).
    const duration = reduced ? (committing ? 130 : 160) : (committing ? 170 : 220);
    const step = (now) => {
      if (destroyed) return;
      const t = clamp((now - start) / duration, 0, 1);
      // Expressive ease-out curve matching M3 spatial deceleration.
      const eased = 1 - Math.pow(1 - t, 3);
      if (committing && !reduced) {
        state.surge = eased;
        state.presence = 1 - eased;
      } else {
        state.presence = 1 - eased;
      }
      render();
      if (t < 1) {
        animFrame = requestAnimationFrame(step);
      } else {
        animFrame = 0;
        lastAnnounced = "";
        state = idleState();
        render();
      }
    };
    animFrame = requestAnimationFrame(step);
  }

  function release() {
    clearWheelTimer();
    if (state.phase === "idle" || state.phase === "cancelling") return null;
    if (state.phase === "armed" && state.target?.isAvailable && state.direction) {
      const committedDir = state.direction;
      state.phase = "committing";
      animateRelease(true);
      onCommit?.(committedDir);
      return committedDir;
    }
    state.phase = "cancelling";
    animateRelease(false);
    return null;
  }

  function cancel() {
    clearWheelTimer();
    if (state.phase === "idle" || state.phase === "cancelling") return;
    state.phase = "cancelling";
    animateRelease(false);
  }

  /**
   * Tracks when a scrollable viewport first arrived at an edge so rapid inertial
   * scrolling into the bottom/top of a chapter does not accidentally trigger a switch.
   */
  function syncEdgeArrival(edge, atEdge) {
    if (atEdge) {
      if (!edgeSince[edge]) edgeSince[edge] = performance.now();
    } else {
      edgeSince[edge] = 0;
    }
  }

  function edgeDwellReady(edge) {
    return edgeSince[edge] > 0 && (performance.now() - edgeSince[edge]) >= EDGE_DWELL_MS;
  }

  /**
   * Accumulates desktop mouse wheel / trackpad impulses at a reader boundary.
   * Requires crossing the arm threshold + a brief sustain/second push so single
   * accidental scroll ticks phase in the arrow without jumping prematurely.
   */
  function wheelDelta(edge, direction, target, absDeltaPx, { requireDwell = false } = {}) {
    if (destroyed || state.phase === "committing") return false;
    if (requireDwell && !edgeDwellReady(edge)) return false;

    // Normalize high-resolution trackpad deltas vs discrete mouse wheel notches.
    const impulse = clamp(Math.abs(absDeltaPx), 14, 56) * 0.85;
    const wasArmed = state.phase === "armed" && state.edge === edge;
    const ok = applyDelta(edge, direction, target, impulse);
    if (!ok) return false;

    clearWheelTimer();
    if (wasArmed && target.isAvailable && performance.now() - state.armedAt >= 90) {
      release();
      return true;
    }
    wheelIdleTimer = setTimeout(() => {
      wheelIdleTimer = 0;
      if (state.phase === "armed" && target.isAvailable) {
        release();
      } else if (state.phase === "pulling") {
        cancel();
      }
    }, WHEEL_IDLE_MS);
    return true;
  }

  function reset() {
    stopAnim();
    clearWheelTimer();
    edgeSince = { start: 0, end: 0, top: 0, bottom: 0 };
    lastAnnounced = "";
    state = idleState();
    render();
  }

  function destroy() {
    if (destroyed) return;
    destroyed = true;
    stopAnim();
    clearWheelTimer();
    host.remove();
  }

  return {
    get isPulling() { return state.phase === "pulling" || state.phase === "armed"; },
    get activeEdge() { return state.edge; },
    dragDelta: applyDelta,
    wheelDelta,
    syncEdgeArrival,
    release,
    cancel,
    reset,
    destroy,
  };
}
