#!/usr/bin/env bash
# Luthesca — real-library baseline harness for /home/rplakama/Projects/moontier.
#
# One idempotent command that builds the release server, deploys a throwaway
# instance under .nix-state/moontier/test/, bootstraps the admin, runs a cold
# scan + warm per-library/all scans with resource sampling, verifies the
# persisted metadata against an independent file-derived oracle, drives the
# real readers in headless Chromium, runs the robustness checks and regenerates
# docs/moontier/baseline-report.md.
#
# The user's collection is READ-ONLY: this script never writes, chmods, moves or
# copies anything under /home/rplakama/Projects/moontier. Every byte the server
# persists (databases, covers, caches, logs) lives under
# .nix-state/moontier/test/ (gitignored). The runtime libraries are only ever
# passed to the server as configured roots.
#
# Usage:
#   scripts/moontier-test/run-baseline.sh                # full baseline (fresh)
#   scripts/moontier-test/run-baseline.sh --stage scan   # one stage
#   scripts/moontier-test/run-baseline.sh --stage prepare
#   scripts/moontier-test/run-baseline.sh --status       # instance snapshot
#   scripts/moontier-test/run-baseline.sh --stop         # graceful SIGTERM
#   scripts/moontier-test/run-baseline.sh --port 8911 --skip-readers
#
# Stages: prepare, scan, verify, readers, robustness, report, verify-report.
# The default is
# `all` (verify-report is post-fix only). Stages are resumable: existing cold-scan/readers artifacts are reused
# unless --fresh (or the stage's --force flag) is given.
#
# Environment knobs: MOONTIER_STATE (root), MOONTIER_PORT, MOONTIER_SKIP_BUILD=1.
set -euo pipefail

SCRIPT_PATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

# Nix eval/build caches must stay inside the workspace (see README/T0.1).
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$ROOT/.nix-cache}"
export XDG_STATE_HOME="${XDG_STATE_HOME:-$ROOT/.nix-state}"

# Keep Python helpers from writing __pycache__ into the (deliverable) scripts tree.
export PYTHONDONTWRITEBYTECODE=1

# The browser/media gates need the dev shell (chromium, node, fd, mutool,
# unrar, sqlite3, python3). Re-exec inside it once; the sentinel avoids a loop.
if [[ -z "${MOONTIER_IN_DEVSHELL:-}" || -z "${CHROME_BIN:-}" ]]; then
    export MOONTIER_IN_DEVSHELL=1
    mkdir -p "$XDG_CACHE_HOME" "$XDG_STATE_HOME"
    exec nix develop "$ROOT" -c "$SCRIPT_PATH" "$@"
fi

STATE="${MOONTIER_STATE:-$ROOT/.nix-state/moontier/test}"
PORT="${MOONTIER_PORT:-8910}"
ORIGIN="http://127.0.0.1:${PORT}"
COLLECTION="/home/rplakama/Projects/moontier"
LIBRARIES=(
    "mangas:$COLLECTION/mangas/mangas:manga"
    "novels:$COLLECTION/novels:novel"
    "books:$COLLECTION/books:book"
    "articles:$COLLECTION/articles:book"
)
ADMIN_USER="admin"
ADMIN_PASSWORD="moontier-admin-pw"
SETTLE_SECS=12

SHOTS_DIR="${MOONTIER_SHOTS:-$ROOT/docs/moontier/shots}"
REPORT_PATH="${MOONTIER_REPORT:-$ROOT/docs/moontier/baseline-report.md}"
EXTRA_READERS="${MOONTIER_EXTRA_READERS:-}"
SERIES_SORT="${MOONTIER_SERIES_SORT:-0}"

STAGE="all"
FRESH=0
SKIP_READERS=0
SKIP_ROBUSTNESS=0
SKIP_BUILD=0

log()  { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*"; }
die()  { printf 'error: %s\n' "$*" >&2; exit 1; }
usage() { sed -n '2,40p' "$SCRIPT_PATH" | sed 's/^# \{0,1\}//'; exit 0; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --stage) STAGE="${2:?--stage needs a value}"; shift 2 ;;
        --port) PORT="${2:?--port needs a value}"; ORIGIN="http://127.0.0.1:${PORT}"; shift 2 ;;
        --fresh) FRESH=1; shift ;;
        --skip-readers) SKIP_READERS=1; shift ;;
        --skip-robustness) SKIP_ROBUSTNESS=1; shift ;;
        --skip-build) SKIP_BUILD=1; shift ;;
        --settle) SETTLE_SECS="${2:?--settle needs a value}"; shift 2 ;;
        --stop) STAGE=stop; shift ;;
        --status) STAGE=status; shift ;;
        -h|--help) usage ;;
        *) die "unknown argument: $1 (try --help)" ;;
    esac
done

BIN_PATH_FILE="$STATE/binary.path"
CONFIG="$STATE/env.yaml"
PID_FILE="$STATE/server.pid"
LOG_FILE="$STATE/server.log"
STOP_FILE="$STATE/sampler.stop"
PREPARE_MARKER="$STATE/.prepared"

client() { python3 "$SCRIPT_DIR/client.py" --state "$STATE" --origin "$ORIGIN" \
              --user "$ADMIN_USER" --password "$ADMIN_PASSWORD" "$@"; }

# ---------------------------------------------------------------------------
# Build / config / process lifecycle
# ---------------------------------------------------------------------------
pick_free_port() {
    local port="$1"
    if (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
        exec 3>&- 2>/dev/null || true
        return 1
    fi
    return 0
}

stage_build() {
    mkdir -p "$STATE"
    if [[ "$SKIP_BUILD" -eq 1 ]]; then
        [[ -x "$(cat "$BIN_PATH_FILE" 2>/dev/null || true)" ]] || die "--skip-build but no binary.path"
        log "build: reusing $(cat "$BIN_PATH_FILE")"
        return
    fi
    if [[ "$FRESH" -eq 0 && -s "$BIN_PATH_FILE" ]]; then
        local cached
        cached="$(cat "$BIN_PATH_FILE")"
        if [[ -x "$cached" ]]; then
            log "build: reusing $cached (delete $BIN_PATH_FILE or pass --fresh to rebuild)"
            return
        fi
    fi
    log "build: nix build .#default (release server)"
    local out
    out="$(nix build "$ROOT#default" --no-link --print-out-paths 2>&1 | tail -1)"
    [[ -x "$out/bin/luthesca-server" ]] || die "build produced no server binary: $out"
    printf '%s' "$out" > "$BIN_PATH_FILE"
    log "build: $out/bin/luthesca-server"
}

write_config() {
    local fd_bin
    fd_bin="$(command -v fd)" || die "fd not found on PATH (dev shell broken?)"
    local libraries="" entry id root media_type
    for entry in "${LIBRARIES[@]}"; do
        IFS=':' read -r id root media_type <<<"$entry"
        libraries+="    - id: \"$id\""$'\n'
        libraries+="      name: \"moontier ${id}\""$'\n'
        libraries+="      media_type: ${media_type}"$'\n'
        libraries+="      paths:"$'\n'
        libraries+="        - \"${root}\""$'\n'
    done
    local tmp="$CONFIG.tmp"
    cat >"$tmp" <<EOF
# Throwaway moontier baseline deployment (mode 0600 enforced below).
server:
  bind: "127.0.0.1"
  port: ${PORT}
  base_url: "${ORIGIN}"
  shutdown_drain_secs: 10
storage:
  data_dir: "${STATE}/data"
  cache_dir: "${STATE}/cache"
  key_file: "${STATE}/data/key"
  covers_dir: "${STATE}/cache/covers"
  unpacked_archive_cache_mib: 512
  pdf_tile_cache_mib: 256
database:
  library_db: "${STATE}/data/library.db"
  media_db: "${STATE}/data/media.db"
write_batch:
  enabled: true
  fsync_interval_secs: 20
  max_wal_mib: 16
  checkpoint_on_shutdown: true
  idle_skip_checkpoint: true
scanner:
  fd_bin: "${fd_bin}"
  parallel_workers: 4
  follow_symlinks: false
  min_scan_interval_secs: 60
  empty_root_abort_guard: true
  libraries:
${libraries}
EOF
    chmod 600 "$tmp"
    mv -f "$tmp" "$CONFIG"
    log "config: $CONFIG (libs: ${LIBRARIES[*]})"
}

server_pid() {
    local pid
    pid="$(cat "$PID_FILE" 2>/dev/null || true)"
    [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null && printf '%s' "$pid"
}

server_healthy() {
    curl -fsS --max-time 2 "$ORIGIN/health" 2>/dev/null | grep -qx 'ok'
}

start_server() {
    if server_pid >/dev/null && server_healthy; then
        log "server: already running pid $(server_pid)"
        return
    fi
    if server_pid >/dev/null; then
        log "server: stale pid $(server_pid) without health; restarting"
        stop_server quiet
    fi
    pick_free_port "$PORT" || die "port $PORT is already in use"
    log "server: starting $(cat "$BIN_PATH_FILE")/bin/luthesca-server on $ORIGIN"
    (
        cd "$STATE"
        nohup "$(cat "$BIN_PATH_FILE")/bin/luthesca-server" --config "$CONFIG" \
            >>"$LOG_FILE" 2>&1 &
        echo $! >"$PID_FILE"
    )
    local waited=0
    while [[ $waited -lt 1800 ]]; do
        if server_healthy; then
            log "server: healthy pid $(server_pid) after $((waited / 10))s"
            return
        fi
        sleep 0.1
        waited=$((waited + 1))
    done
    die "server did not become healthy; see $LOG_FILE"
}

stop_server() {
    local quiet="${1:-}"
    local pid
    pid="$(server_pid || true)"
    if [[ -z "$pid" ]]; then
        [[ "$quiet" == quiet ]] || log "server: not running"
        rm -f "$PID_FILE"
        return
    fi
    log "server: SIGTERM pid $pid (graceful drain)"
    kill -TERM "$pid" 2>/dev/null || true
    local waited=0
    while [[ $waited -lt 600 ]]; do
        if ! kill -0 "$pid" 2>/dev/null; then
            break
        fi
        sleep 0.1
        waited=$((waited + 1))
    done
    if kill -0 "$pid" 2>/dev/null; then
        log "server: did not exit in 60s; SIGKILL"
        kill -KILL "$pid" 2>/dev/null || true
    fi
    rm -f "$PID_FILE"
    for name in library media; do
        local db="$STATE/data/$name.db" wal
        wal="$db-wal"
        log "server: stopped; $(basename "$db")=$(stat -c%s "$db" 2>/dev/null || echo 0)B wal=$(stat -c%s "$wal" 2>/dev/null || echo 0)B"
    done
}

stage_prepare() {
    mkdir -p "$STATE/data" "$STATE/cache" "$STATE/logs" "$SHOTS_DIR"
    [[ -d "$COLLECTION" ]] || die "collection not found: $COLLECTION"
    stage_build
    if [[ "$FRESH" -eq 1 ]]; then
        log "fresh: stopping server and wiping instance state"
        stop_server quiet
        rm -rf "$STATE/data" "$STATE/cache" "$STATE"/scan-*.json \
               "$STATE"/sample-*.jsonl "$STATE"/sample-*.summary.json \
               "$STATE"/catalog.json "$STATE"/truth.json "$STATE"/readers.json \
               "$STATE"/robustness.json "$STATE/server.log"
        mkdir -p "$STATE/data" "$STATE/cache"
    fi
    write_config
    start_server
    client bootstrap
    touch "$PREPARE_MARKER"
}

# ---------------------------------------------------------------------------
# Scans with resource sampling
# ---------------------------------------------------------------------------
run_scan() {
    local label="$1" library="$2" sample_flag="${3:-yes}"
    local out="$STATE/scan-$label.json"
    if [[ -s "$out" && "$FRESH" -eq 0 && "${FORCE_SCAN:-0}" -eq 0 ]]; then
        log "scan[$label]: reusing $out (pass --fresh to re-run)"
        return
    fi
    local pid sampler_pid=""
    pid="$(server_pid)" || die "server not running"
    rm -f "$STOP_FILE"
    if [[ "$sample_flag" == yes ]]; then
        client sample --pid "$pid" --out "$STATE/sample-$label.jsonl" \
            --interval 1.0 --max-seconds 3600 --stop-file "$STOP_FILE" \
            >"$STATE/logs/sample-$label.out" 2>&1 &
        sampler_pid=$!
        sleep 0.3
    fi
    log "scan[$label]: library=$library trigger + poll"
    client scan --label "$label" --library "$library" --out "$out" \
        --settle "$SETTLE_SECS" --t0 0 | tee "$STATE/logs/scan-$label.summary"
    if [[ -n "$sampler_pid" ]]; then
        touch "$STOP_FILE"
        wait "$sampler_pid" || true
        rm -f "$STOP_FILE"
        log "scan[$label]: $(cat "$STATE/sample-$label.jsonl.summary.json" | jq -c '.summary | {peak_rss_kib, final_rss_kib, peak_threads, peak_fds, cpu_percent_avg}')"
    fi
    log "scan[$label]: done"
}

stage_scan() {
    client bootstrap >/dev/null
    FORCE_SCAN="${FORCE_SCAN:-0}"
    if [[ ! -s "$STATE/scan-cold.json" || "$FRESH" -eq 1 ]]; then
        run_scan cold all yes
    else
        log "scan: cold artifact present; reusing (use --fresh for a new cold run)"
    fi
    # Warm per-library scans give the per-root warm timing; the final all-libs
    # scan is the stat-gate A/B companion to the cold run.
    local entry id
    for entry in "${LIBRARIES[@]}"; do
        IFS=':' read -r id _root _media <<<"$entry"
        run_scan "warm-$id" "$id" no
    done
    run_scan warm-all all yes
    client flush >"$STATE/logs/flush.json" || true
    # Idle settle sample: RSS/CPU/threads/fds of the fresh instance at rest.
    local pid
    pid="$(server_pid)" || die "server not running"
    rm -f "$STOP_FILE"
    client sample --pid "$pid" --out "$STATE/sample-idle.jsonl" --interval 1.0 \
        --max-seconds 60 --stop-file "$STOP_FILE" >"$STATE/logs/sample-idle.out" 2>&1 &
    local idle_pid=$!
    sleep 16
    touch "$STOP_FILE"
    wait "$idle_pid" || true
    rm -f "$STOP_FILE"
    log "scan: all scans complete (idle sample captured)"
}

# ---------------------------------------------------------------------------
# Verification / readers / robustness / report
# ---------------------------------------------------------------------------
truth_args=()
for entry in "${LIBRARIES[@]}"; do
    truth_args+=(--library "$entry")
done

stage_verify() {
    client bootstrap >/dev/null
    log "verify: independent metadata oracle from the collection files"
    python3 "$SCRIPT_DIR/truth.py" build --out "$STATE/truth.json" "${truth_args[@]}" \
        | tee "$STATE/logs/truth.summary"
    log "verify: catalog + details + covers + read-only DB dump"
    client collect --out "$STATE" | tee "$STATE/logs/collect.summary"
}

stage_readers() {
    if [[ "$SKIP_READERS" -eq 1 ]]; then
        log "readers: skipped (--skip-readers)"
        return
    fi
    client bootstrap >/dev/null
    log "readers: headless Chromium CDP run"
    local extras_args=()
    [[ -n "$EXTRA_READERS" ]] && extras_args+=(--extra-readers "$EXTRA_READERS")
    [[ "$SERIES_SORT" == "1" ]] && extras_args+=(--series-sort)
    node "$SCRIPT_DIR/readers.mjs" --state "$STATE" --origin "$ORIGIN" \
        --session "$STATE/session.json" --chrome-bin "$CHROME_BIN" \
        --shots "$SHOTS_DIR" --out "$STATE/readers.json" \
        "${extras_args[@]}" | tee "$STATE/logs/readers.summary"
}

stage_robustness() {
    if [[ "$SKIP_ROBUSTNESS" -eq 1 ]]; then
        log "robustness: skipped (--skip-robustness)"
        return
    fi
    log "robustness: guard/non-media/stat-gate checks on a temp instance"
    python3 "$SCRIPT_DIR/robust.py" --state "$STATE/robustness" \
        --bin "$(cat "$BIN_PATH_FILE")/bin/luthesca-server" \
        --port "$((PORT + 1))" --out "$STATE/robustness.json" \
        | tee "$STATE/logs/robustness.summary"
}

stage_verify_report() {
    log "verify-report: docs/moontier/verification-report.md"
    python3 "$SCRIPT_DIR/verification.py" --state "$STATE" --root "$ROOT" \
        --report "$REPORT_PATH" --baseline-state "${MOONTIER_BASELINE_STATE:-$ROOT/.nix-state/moontier/test}" \
        | tee "$STATE/logs/verification.summary"
}

stage_report() {
    log "report: docs/moontier/baseline-report.md"
    python3 "$SCRIPT_DIR/report.py" --state "$STATE" --root "$ROOT" \
        --report "$REPORT_PATH" | tee "$STATE/logs/report.summary"
}

stage_status() {
    echo "state:  $STATE"
    echo "origin: $ORIGIN"
    echo "pid:    $(server_pid || echo '<none>')"
    echo "log:    $LOG_FILE"
    echo
    client status
}

case "$STAGE" in
    all)
        stage_prepare
        stage_scan
        stage_verify
        stage_readers
        stage_robustness
        stage_report
        ;;
    prepare) stage_prepare ;;
    scan) stage_prepare; stage_scan ;;
    verify) stage_verify ;;
    readers) stage_readers ;;
    robustness) stage_robustness ;;
    report) stage_report ;;
    verify-report) stage_verify_report ;;
    stop) stop_server ;;
    status) stage_status ;;
    *) die "unknown stage: $STAGE" ;;
esac

log "done. artifacts: $STATE  report: $REPORT_PATH"
[[ "$STAGE" == stop ]] && log "server stopped"
exit 0
