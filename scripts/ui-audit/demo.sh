#!/usr/bin/env bash
# Luthesca UI deep-dive — live demo deployment lifecycle (U0).
#
# Idempotently builds and runs the real luthesca-server against a synthetic,
# copyright-free demo catalog, bootstraps the admin account, triggers the real
# scanner and seeds collections + reading progress so every SPA view has
# realistic data. All state lives under the gitignored .nix-state/ui-audit/.
#
#   scripts/ui-audit/demo.sh start     # default: build + start + seed (idempotent)
#   scripts/ui-audit/demo.sh status    # health + catalog + script inventory
#   scripts/ui-audit/demo.sh stop      # graceful SIGTERM, leaves data in place
#   scripts/ui-audit/demo.sh restart   # stop + start
#   scripts/ui-audit/demo.sh seed      # re-run bootstrap/scan/collections/progress
#   scripts/ui-audit/demo.sh reset     # stop + delete the demo state (fresh start)
#   scripts/ui-audit/demo.sh logs      # tail the server log
#   scripts/ui-audit/demo.sh env       # print KEY='value' exports for scripts
#
# Environment overrides:
#   LUTHESCA_UI_AUDIT_PORT      preferred port (default 8899, next free if busy)
#   LUTHESCA_UI_AUDIT_USER      admin username (default admin)
#   LUTHESCA_UI_AUDIT_PASSWORD  admin password (default luthesca-dev)
#   LUTHESCA_UI_AUDIT_DIR       state dir (default <repo>/.nix-state/ui-audit)
#   LUTHESCA_UI_AUDIT_REBUILD=1 force a fresh `nix build .#default`
#   LUTHESCA_UI_AUDIT_FORCE_SEED=1 re-run the seeder even when state looks ready
#
# Exit codes: 0 success; 1 runtime failure; 2 usage/argument error.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
LIB="$SCRIPT_DIR/demo_lib.py"
STATE_DIR="${LUTHESCA_UI_AUDIT_DIR:-$ROOT/.nix-state/ui-audit}"
STATE_FILE="$STATE_DIR/state.json"
ENV_FILE="$STATE_DIR/env.yaml"
PID_FILE="$STATE_DIR/server.pid"
LOG_FILE="$STATE_DIR/server.log"
SEEDED_MARKER="$STATE_DIR/.seeded"

ADMIN_USER="${LUTHESCA_UI_AUDIT_USER:-admin}"
ADMIN_PASSWORD="${LUTHESCA_UI_AUDIT_PASSWORD:-luthesca-dev}"
PREFERRED_PORT="${LUTHESCA_UI_AUDIT_PORT:-8899}"

# Keep nix eval/build caches inside the repo (the sandbox cannot write $HOME).
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$ROOT/.nix-cache}"
export XDG_STATE_HOME="${XDG_STATE_HOME:-$ROOT/.nix-state}"

mkdir -p "$STATE_DIR"

log() { printf '[demo] %s\n' "$*" >&2; }
die() { log "error: $*"; exit 1; }

state_update() {
  python3 - "$STATE_FILE" "$@" <<'PY'
import json, os, sys

path = sys.argv[1]
pairs = sys.argv[2:]
data = {}
if os.path.exists(path):
    try:
        data = json.load(open(path, encoding="utf-8"))
    except (json.JSONDecodeError, OSError):
        data = {}


def coerce(value):
    if value == "true":
        return True
    if value == "false":
        return False
    if value == "null":
        return None
    try:
        return int(value)
    except ValueError:
        return value


for pair in pairs:
    key, _, value = pair.partition("=")
    data[key] = coerce(value)
tmp = path + ".tmp"
with open(tmp, "w", encoding="utf-8") as handle:
    json.dump(data, handle, indent=2)
    handle.write("\n")
os.replace(tmp, path)
PY
}

state_get() {
  python3 - "$STATE_FILE" "$1" <<'PY'
import json, sys

path, key = sys.argv[1], sys.argv[2]
try:
    data = json.load(open(path, encoding="utf-8"))
except (OSError, json.JSONDecodeError):
    print("")
    raise SystemExit(0)
value = data.get(key, "")
print("" if value is None else value)
PY
}

port_free() {
  python3 - "$1" <<'PY'
import socket, sys

port = int(sys.argv[1])
sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
try:
    sock.bind(("127.0.0.1", port))
except OSError:
    raise SystemExit(1)
finally:
    sock.close()
raise SystemExit(0)
PY
}

pick_port() {
  local preferred="$1" current
  current="$(state_get port || true)"
  # Reuse the recorded port whenever it is free (or already serving our demo).
  if [ -n "$current" ] && { port_free "$current" || curl_health "$current" >/dev/null 2>&1; }; then
    printf '%s\n' "$current"
    return
  fi
  local port
  for port in $(seq "$preferred" $((preferred + 40))); do
    if port_free "$port"; then
      printf '%s\n' "$port"
      return
    fi
  done
  die "no free loopback port in range $preferred..$((preferred + 40))"
}

curl_health() {
  python3 "$LIB" health --base-url "http://127.0.0.1:$1" >/dev/null 2>&1
}

server_health() {
  local port
  port="$(state_get port || true)"
  [ -n "$port" ] && curl_health "$port"
}

server_pid() {
  local pid
  if [ -f "$PID_FILE" ]; then
    pid="$(cat "$PID_FILE" 2>/dev/null || true)"
  fi
  if [ -z "${pid:-}" ]; then
    pid="$(state_get pid || true)"
  fi
  printf '%s\n' "${pid:-}"
}

server_alive() {
  local pid
  pid="$(server_pid)"
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null
}

wait_health() {
  local port="$1" deadline=$((SECONDS + 90))
  while [ "$SECONDS" -lt "$deadline" ]; do
    if curl_health "$port"; then
      return 0
    fi
    if ! server_alive; then
      return 1
    fi
    sleep 0.4
  done
  return 1
}

resolve_server_bin() {
  local bin
  bin="$(state_get server_bin || true)"
  if [ "${LUTHESCA_UI_AUDIT_REBUILD:-0}" != "1" ] && [ -n "$bin" ] && [ -x "$bin/bin/luthesca-server" ]; then
    printf '%s\n' "$bin"
    return
  fi
  log "building the release server with nix (cached after the first run)…"
  bin="$(cd "$ROOT" && nix build .#default --no-link --print-out-paths 2>/dev/null | tail -n 1)"
  if [ -z "$bin" ] || [ ! -x "$bin/bin/luthesca-server" ]; then
    die "nix build .#default did not produce bin/luthesca-server"
  fi
  printf '%s\n' "$bin"
}

ensure_config() {
  local port="$1"
  local fd_bin
  fd_bin="$(command -v fd || true)"
  python3 "$LIB" --state-dir "$STATE_DIR" write-config --port "$port" --fd-bin "${fd_bin:-fd}" >/dev/null
  [ -f "$ENV_FILE" ] || die "env.yaml was not written"
  local mode
  mode="$(stat -c '%a' "$ENV_FILE")"
  [ "$mode" = "600" ] || die "env.yaml must be 0600, got $mode"
}

ensure_catalog() {
  local marker="$STATE_DIR/library/.catalog-v1"
  if [ -f "$marker" ]; then
    log "synthetic catalog already present ($(find "$STATE_DIR/library" -type f ! -name '.catalog-v1' | wc -l) files)"
    return
  fi
  log "generating synthetic demo catalog (covers/cbz/epub/txt/pdf)…"
  python3 "$LIB" gen-catalog --library-root "$STATE_DIR/library" >/dev/null
  log "catalog generated"
}

start_server() {
  local port="$1" bin="$2"
  if server_alive && curl_health "$port" >/dev/null 2>&1; then
    log "server already running on $port (pid $(server_pid))"
    return
  fi
  if server_alive; then
    log "server pid $(server_pid) is alive but unhealthy; restarting it"
    stop_server
  fi
  : >>"$LOG_FILE"
  log "starting $(basename "$bin") on 127.0.0.1:$port (log: $LOG_FILE)"
  (
    cd "$ROOT"
    nohup "$bin/bin/luthesca-server" --config "$ENV_FILE" >>"$LOG_FILE" 2>&1 &
    echo $! >"$PID_FILE"
  )
  local pid
  pid="$(cat "$PID_FILE")"
  state_update pid="$pid" port="$port" base_url="http://127.0.0.1:$port" server_bin="$bin"
  if ! wait_health "$port"; then
    log "server did not become healthy; last log lines:"
    tail -n 40 "$LOG_FILE" >&2 || true
    die "failed to start luthesca-server"
  fi
  log "server healthy (pid $pid)"
}

stop_server() {
  local pid
  pid="$(server_pid)"
  if [ -z "$pid" ] || ! kill -0 "$pid" 2>/dev/null; then
    log "no running demo server"
    rm -f "$PID_FILE"
    state_update pid=null
    return 0
  fi
  log "stopping server pid $pid (SIGTERM, graceful WAL truncation)…"
  kill -TERM "$pid" 2>/dev/null || true
  local deadline=$((SECONDS + 40))
  while kill -0 "$pid" 2>/dev/null && [ "$SECONDS" -lt "$deadline" ]; do
    sleep 0.3
  done
  if kill -0 "$pid" 2>/dev/null; then
    log "server did not exit in time; sending SIGKILL"
    kill -KILL "$pid" 2>/dev/null || true
  fi
  rm -f "$PID_FILE"
  state_update pid=null
  log "server stopped"
}

seed_catalog() {
  local base_url="$1"
  if [ -f "$SEEDED_MARKER" ] && [ -f "$STATE_DIR/data/library.db" ] \
    && [ "$(state_get catalog_seeded || true)" = "True" ] \
    && [ "${LUTHESCA_UI_AUDIT_FORCE_SEED:-0}" != "1" ]; then
    log "catalog already seeded; use LUTHESCA_UI_AUDIT_FORCE_SEED=1 to reseed"
    return
  fi
  log "bootstrapping admin + scanning + seeding collections/progress…"
  python3 "$LIB" seed \
    --base-url "$base_url" \
    --admin-user "$ADMIN_USER" \
    --admin-password "$ADMIN_PASSWORD" \
    --state-file "$STATE_FILE"
  touch "$SEEDED_MARKER"
}

print_summary() {
  local port
  port="$(state_get port || true)"
  printf '\nLuthesca UI-audit demo\n'
  printf '  PORT=%s\n' "$port"
  printf '  BASE_URL=http://127.0.0.1:%s\n' "$port"
  printf '  ADMIN_USER=%s\n' "$ADMIN_USER"
  printf '  ADMIN_PASSWORD=%s\n' "$ADMIN_PASSWORD"
  printf '  PID=%s\n' "$(server_pid)"
  printf '  STATE_DIR=%s\n' "$STATE_DIR"
  printf '  STATE_FILE=%s\n' "$STATE_FILE"
  printf '  SERVER_LOG=%s\n' "$LOG_FILE"
  printf '  CATALOG_DIR=%s\n' "$STATE_DIR/library"
  printf '\nNext: scripts/ui-audit/capture.sh   # capture docs/ui-audit/screenshots/\n'
  printf 'Stop: scripts/ui-audit/demo.sh stop\n\n'
}

cmd_start() {
  local port bin
  port="$(pick_port "$PREFERRED_PORT")"
  state_update port="$port" base_url="http://127.0.0.1:$port" admin_user="$ADMIN_USER" admin_password="$ADMIN_PASSWORD"
  ensure_config "$port"
  ensure_catalog
  bin="$(resolve_server_bin)"
  start_server "$port" "$bin"
  seed_catalog "http://127.0.0.1:$port"
  local works_count
  works_count="$(python3 "$LIB" summary --state-file "$STATE_FILE" 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin).get("works_count") or 0)' 2>/dev/null || echo 0)"
  if [ "${works_count:-0}" -lt 12 ] 2>/dev/null; then
    log "warning: catalog has ${works_count:-0} works; inspect $LOG_FILE"
  fi
  print_summary
}

cmd_stop() {
  stop_server
}

cmd_status() {
  local port alive healthy works
  port="$(state_get port || true)"
  if server_alive; then alive="yes (pid $(server_pid))"; else alive="no"; fi
  if [ -n "$port" ] && curl_health "$port" >/dev/null 2>&1; then healthy="yes"; else healthy="no"; fi
  printf 'Luthesca UI-audit demo status\n'
  printf '  state_dir:   %s\n' "$STATE_DIR"
  printf '  port:        %s\n' "${port:-<none>}"
  printf '  server:      %s\n' "$alive"
  printf '  /health:     %s\n' "$healthy"
  printf '  server_log:  %s\n' "$LOG_FILE"
  printf '  env.yaml:    %s (%s)\n' "$ENV_FILE" "$(stat -c '%a' "$ENV_FILE" 2>/dev/null || echo missing)"
  printf '  catalog dir: %s\n' "$STATE_DIR/library"
  if [ -f "$STATE_FILE" ]; then
    python3 "$LIB" summary --state-file "$STATE_FILE" 2>/dev/null | python3 -c '
import json, sys
try:
    data = json.load(sys.stdin)
except Exception:
    raise SystemExit(0)
print(f"  base_url:    {data.get(\"base_url\")}")
print(f"  works:       {data.get(\"works_count\")}")
print(f"  seeded_at:   {data.get(\"seeded_at\")}")
pick = data.get("pick") or {}
for key in ("pages_work_id", "text_work_id", "series_work_id", "detail_work_id"):
    print(f"  {key}: {pick.get(key)}")
' 2>/dev/null || true
    if [ -n "$port" ] && ! curl_health "$port" >/dev/null 2>&1; then
      printf '\nlast server log lines:\n'
      tail -n 15 "$LOG_FILE" 2>/dev/null || true
    fi
  fi
}

cmd_seed() {
  local port
  port="$(state_get port || true)"
  [ -n "$port" ] || die "no demo state yet; run: scripts/ui-audit/demo.sh start"
  server_alive || die "server is not running; run: scripts/ui-audit/demo.sh start"
  LUTHESCA_UI_AUDIT_FORCE_SEED=1 seed_catalog "http://127.0.0.1:$port"
  print_summary
}

cmd_restart() {
  stop_server
  cmd_start
}

cmd_reset() {
  stop_server
  log "removing $STATE_DIR"
  rm -rf -- "$STATE_DIR"
  mkdir -p "$STATE_DIR"
  log "demo state removed; run: scripts/ui-audit/demo.sh start"
}

cmd_logs() {
  [ -f "$LOG_FILE" ] || die "no server log at $LOG_FILE"
  tail -n "${2:-80}" "$LOG_FILE"
}

cmd_env() {
  [ -f "$STATE_FILE" ] || die "no demo state yet; run: scripts/ui-audit/demo.sh start"
  python3 "$LIB" emit-shell --state-file "$STATE_FILE"
}

usage() {
  sed -n '2,32p' "$0" | sed 's/^# \{0,1\}//'
}

command="${1:-start}"
case "$command" in
  start) cmd_start ;;
  stop) cmd_stop ;;
  status) cmd_status ;;
  seed) cmd_seed ;;
  restart) cmd_restart ;;
  reset) cmd_reset ;;
  logs) cmd_logs "$@" ;;
  env) cmd_env ;;
  -h | --help | help) usage; exit 0 ;;
  *)
    log "unknown command: $command"
    usage >&2
    exit 2
    ;;
esac
