/**
 * Luthesca — live scan HUD module (extracted from shell.js to stay within the
 * 800-LOC modularity ceiling).
 *
 * Owns the SSE-driven scan state shared by the app-bar HUD, the compact rail
 * and the drawer: event ingestion (`scan_started`, `stage_progress`,
 * `files_discovered`, warnings, `scan_completed`/`cancelled`/`failed`), the
 * human-readable "how much?" status line, a 1 s elapsed-time ticker and the
 * progress-bar painting. `shell.js` wires it to `refs` and exposes it as
 * `shell.updateScan`/`shell.scanState`.
 *
 * No bundler, no framework, no inline scripts.
 */

import { setProgress, setProgressIndeterminate } from "./components.js";

/** Idle scan snapshot (also used when a new scan starts/finishes). */
function idleScan() {
  return {
    active: false,
    pct: null,
    discovered: 0,
    updated: 0,
    thumbnails: 0,
    errors: 0,
    elapsedMs: 0,
    skipped: 0,
    stage: null,
    processed: 0,
    total: 0,
    message: "",
    libraryId: null,
    libraries: 0,
    startedAt: null,
  };
}

function numberOr(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) ? number : fallback;
}

function stageLabel(stage) {
  return ({
    discover: "discovering",
    stat: "stat gate",
    classify: "classifying",
    extract: "extracting covers",
    commit: "committing",
  })[stage] ?? String(stage ?? "scanning");
}

/** Compact elapsed span for the HUD, e.g. `12s`, `2m 07s`. */
function formatSpan(ms) {
  const seconds = Math.max(0, Math.round(Number(ms) / 1000));
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return minutes > 0 ? `${minutes}m ${String(rest).padStart(2, "0")}s` : `${rest}s`;
}

/**
 * Live status line while a scan runs. Discovery has no known total (`fd`
 * streams matches while walking), so it reports a growing "files found" count
 * with an indeterminate bar; servers that do know a discovery total (the
 * fixture does) still get the `processed/total (pct%)` form. After
 * `files_discovered` fixes the total, stat/extract/commit report
 * `processed/total (pct%)` for a determinate bar.
 */
function progressLine(scan) {
  const bits = [];
  if (scan.stage) bits.push(stageLabel(scan.stage));
  const hasTotal = scan.total > 0;
  if (hasTotal) {
    const pct = Math.max(0, Math.min(100, Math.round(scan.pct)));
    bits.push(`${scan.processed.toLocaleString()}/${scan.total.toLocaleString()} (${pct}%)`);
  } else if (scan.stage === "discover" && scan.discovered) {
    bits.push(`${scan.discovered.toLocaleString()} files found`);
  }
  if (scan.stage !== "discover" && scan.discovered) {
    bits.push(`${scan.discovered.toLocaleString()} discovered`);
  }
  if (scan.active && scan.elapsedMs > 0) bits.push(formatSpan(scan.elapsedMs));
  return bits.length > 0 ? `Scanning — ${bits.join(" · ")}` : "Scanning…";
}

/** Human label for the scan HUD. */
function scanMessage(scan) {
  if (scan.message) return scan.message;
  if (!scan.active) return scan.discovered > 0 ? "Last scan finished" : "Idle — no scan running.";
  return progressLine(scan);
}

/**
 * Create the scan HUD controller.
 *
 * @param {{ refs: object, notify: Function, onNavigate?: Function }} options
 *   `refs` are the shell element references (`scanHost`, `scanLabel`, …);
 *   `notify` raises a snackbar; `onNavigate` opens the admin console from the
 *   completion snackbar action.
 */
export function createScanHud({ refs, notify, onNavigate }) {
  let scan = idleScan();
  let ticker = null;

  function emit() {
    try {
      window.dispatchEvent(new CustomEvent("luthesca:scan", { detail: { ...scan } }));
    } catch {
      /* ignore — listeners are best effort */
    }
  }

  // SSE events are sparse during a long `fd` walk (and even sparser while the
  // server is busy), so a 1 s client ticker keeps the elapsed time moving and
  // repaints the HUD between events.
  function stopTicker() {
    if (ticker !== null) {
      clearInterval(ticker);
      ticker = null;
    }
  }

  function startTicker() {
    stopTicker();
    ticker = setInterval(() => {
      if (!scan.active) {
        stopTicker();
        return;
      }
      scan = { ...scan, elapsedMs: Math.max(0, Date.now() - (scan.startedAt ?? Date.now())) };
      scan.message = scanProgressLine(scan);
      render();
      emit();
    }, 1000);
  }

  /** Derived line with the ticking elapsed time folded in. */
  function scanProgressLine(value) {
    return progressLine(value);
  }

  /** Paint the live HUD in the app bar, rail and drawer. */
  function render() {
    const show = Boolean(scan.active);
    const label = scanMessage(scan);
    for (const host of [refs.scanHost, refs.scanDrawer, refs.scanRail]) {
      if (host) host.hidden = !show;
    }
    if (refs.scanLabel) refs.scanLabel.textContent = label;
    if (refs.scanDrawerLabel) refs.scanDrawerLabel.textContent = label;
    const knownPct = scan.pct !== null && scan.pct !== undefined;
    for (const bar of [refs.scanProgress, refs.scanDrawerProgress]) {
      if (!bar) continue;
      if (knownPct) {
        // Clear the discovery-phase indeterminate classes/wavy animation before
        // painting a determinate value; otherwise the bar keeps animating as if
        // the total were unknown even though the percentage is known.
        setProgressIndeterminate(bar, false);
        setProgress(bar, scan.pct);
      } else {
        setProgressIndeterminate(bar, true);
        // The shared helper uses a generic "Loading" text for indeterminate
        // bars; the scan HUD can say what is actually happening.
        bar.setAttribute("aria-valuetext", "Scanning — discovering files");
      }
    }
    if (refs.scanRailProgress) {
      if (knownPct) {
        refs.scanRailProgress.style.setProperty("--progress", String(Math.round(scan.pct)));
        refs.scanRailProgress.setAttribute("aria-valuenow", String(Math.round(scan.pct)));
        refs.scanRailProgress.setAttribute("aria-valuetext", `${Math.round(scan.pct)}%`);
      } else {
        refs.scanRailProgress.removeAttribute("aria-valuenow");
        refs.scanRailProgress.setAttribute("aria-valuetext", "Scanning — discovering files");
      }
    }
  }

  /**
   * Feed one scanner event into the HUD. The server publishes one SSE family
   * (`event: scan`) whose payload is an internally tagged ScanProgress
   * (`scan_started`, `stage_progress`, `files_discovered`, `scan_completed`,
   * `scan_cancelled`, `scan_failed`, plus warnings). The older
   * `scan-start`/`scan-progress`/`scan-complete` names stay supported for the
   * local fixture and other early servers.
   */
  function updateScan(subtype, payload) {
    const kind = String(subtype ?? payload?.type ?? "scan");
    const data = payload && typeof payload === "object" ? payload : {};
    const completed = kind.includes("completed") || kind.includes("complete") || kind === "scan-done";
    const failed = kind.includes("failed") || kind === "scan-error";
    const cancelled = kind.includes("cancel");
    const started = kind.includes("started") || kind === "scan-start" || kind === "scan_start";
    if (started) {
      scan = {
        ...idleScan(),
        active: true,
        libraryId: data.library_id ?? data.libraryId ?? null,
        libraries: numberOr(data.roots, 0),
        startedAt: Date.now(),
        message: data.roots ? `Scanning ${data.roots} librar${data.roots === 1 ? "y" : "ies"}…` : "Scan started…",
      };
      startTicker();
      render();
      emit();
      return;
    }
    if (completed) {
      stopTicker();
      scan = {
        ...scan,
        active: false,
        pct: 100,
        discovered: numberOr(data.discovered, scan.discovered),
        updated: numberOr(data.changed, scan.updated),
        errors: scan.errors + numberOr(data.warnings, 0),
        elapsedMs: numberOr(data.duration_ms, scan.elapsedMs),
        message: "",
      };
      render();
      emit();
      const count = scan.discovered > 0 ? ` — ${scan.discovered.toLocaleString()} works discovered` : "";
      notify(`Library scan complete${count}`, {
        actionLabel: "Open admin",
        onAction: () => onNavigate?.("/admin"),
      });
      return;
    }
    if (failed || cancelled) {
      stopTicker();
      scan = {
        ...scan,
        active: false,
        message: failed ? String(data.message ?? "Scan failed") : "Scan cancelled",
      };
      render();
      emit();
      notify(failed ? `Library scan failed: ${data.message ?? "unknown error"}` : "Library scan cancelled",
        { error: failed });
      return;
    }
    // Progress-ish payloads (stage_progress / files_discovered / warnings …).
    const next = { ...scan, active: true };
    if (kind === "stage_progress") {
      const processed = numberOr(data.processed, 0);
      const total = numberOr(data.total, 0);
      next.stage = data.stage ?? next.stage;
      next.processed = processed;
      next.total = total;
      if (next.stage === "discover") {
        // Discovery has no known total yet; the processed counter is the live
        // "files found" number, so surface it in the Discovered stat. A server
        // that reports a partial total still gets a determinate percentage.
        next.discovered = Math.max(numberOr(next.discovered, 0), processed);
        next.pct = total > 0 ? Math.max(0, Math.min(100, (processed / total) * 100)) : null;
      } else {
        // No total means the bar must go back to indeterminate (this also
        // clears a percentage left over from a previous scan/stage).
        next.pct = total > 0 ? Math.max(0, Math.min(100, (processed / total) * 100)) : null;
      }
      next.message = "";
    } else if (kind === "files_discovered") {
      next.discovered = numberOr(data.count, next.discovered);
      next.message = "";
    } else if (kind === "stat_skipped") {
      next.skipped = numberOr(data.count, next.skipped);
    } else if (kind === "warning") {
      next.errors = next.errors + 1;
      next.message = String(data.message ?? data.code ?? "Scan warning");
    } else if (kind === "root_empty_aborted") {
      next.errors = next.errors + 1;
      next.message = `Empty-root guard aborted ${data.root ?? "a root"} (${numberOr(data.existing_works, 0)} existing works kept)`;
    }
    if (next.message === "") next.message = progressLine(next);
    scan = next;
    render();
    emit();
  }

  /** Reset the HUD (e.g. on sign-out) without emitting a stale "Scanning…". */
  function reset() {
    stopTicker();
    if (!scan.active) return;
    scan = idleScan();
    render();
  }

  return {
    updateScan,
    render,
    reset,
    scanState: () => ({ ...scan }),
  };
}
