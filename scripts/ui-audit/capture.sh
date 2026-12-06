#!/usr/bin/env bash
# Luthesca UI deep-dive — live niri screenshot matrix (U0).
#
# Spawns a real Chromium window through `niri msg action spawn` on a dedicated
# workspace, drives the app over the DevTools Protocol (fresh profile + one UI
# login, so the server's single-session-per-account rule is respected), and
# captures each UI state with `niri msg action screenshot-window`. The PNG is
# read back from the Wayland clipboard, cropped to the opaque window content
# (niri includes its drop shadow), validated and written to
# docs/ui-audit/screenshots/ together with screenshots.json.
#
# Prerequisites:
#   scripts/ui-audit/demo.sh start        # demo server + synthetic catalog
#   a running niri session (Wayland), chromium, node >= 22, wl-clipboard
#
# Usage:
#   scripts/ui-audit/capture.sh                     # full matrix (3 viewports)
#   scripts/ui-audit/capture.sh --groups desktop    # one group: desktop|full|mobile
#   scripts/ui-audit/capture.sh --out DIR           # alternate screenshot dir
#   scripts/ui-audit/capture.sh --base-url URL      # override demo server URL
#   scripts/ui-audit/capture.sh --keep-window       # leave the last window open (debug)
#   scripts/ui-audit/capture.sh --list              # print the matrix and exit
#
# Environment:
#   XDG_RUNTIME_DIR / WAYLAND_DISPLAY   niri session (defaults /run/user/1000, wayland-1)
#   CHROMIUM_BIN                        chromium binary (defaults to the verified nix store path)
#   WL_PASTE_BIN                        wl-paste binary (defaults to a nix-provided path lookup)
#   LUTHESCA_UI_AUDIT_DIR               demo state dir (default <repo>/.nix-state/ui-audit)
#
# Mitigations baked in:
#   * each viewport gets a fresh browser profile under .nix-state/ui-audit/;
#   * the admin session is used for capture; the `auditor` account is for the
#     read-only audit agents, so their logins never invalidate this one;
#   * a capture whose route verification fails is retried once after an
#     in-place UI re-authentication (external session rotations are survivable);
#   * windows created by this script are the only ones closed at the end, and
#     the initially focused user window/workspace is restored.
#
# Exit codes: 0 all captures valid; 1 one or more captures failed; 2 setup/usage error.

set -euo pipefail
# Never let a crashing child (or Chromium) fill the workspace with a core dump.
ulimit -c 0 2>/dev/null || true

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
LIB="$SCRIPT_DIR/demo_lib.py"
CDP="$SCRIPT_DIR/cdp.mjs"
PNGCHECK="$SCRIPT_DIR/pngcheck.py"
LIB_DIR="$SCRIPT_DIR/lib"

export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/1000}"
export WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-wayland-1}"

STATE_DIR="${LUTHESCA_UI_AUDIT_DIR:-$ROOT/.nix-state/ui-audit}"
STATE_FILE="$STATE_DIR/state.json"
OUT_DIR="$ROOT/docs/ui-audit/screenshots"
WORKSPACE_NAME="luthesca-ui-audit"
SCALE=1.25
CHROME_FALLBACK="/nix/store/pjs3c3z4kln7b54665zs78qg76qb6v44-chromium-158.0.8127.88/bin/chromium"
WL_PASTE_FALLBACK="/nix/store/ggjikg8qn4dxw9q9r3dpzz8yxn5vf1cq-wl-clipboard-2.3.0/bin/wl-paste"

GROUPS_FILTER="desktop,full,mobile"
KEEP_WINDOW=0
LIST_ONLY=0
BASE_URL_OVERRIDE=""

log() { printf '[capture] %s\n' "$*" >&2; }
warn() { printf '[capture] WARN: %s\n' "$*" >&2; }
die() { printf '[capture] error: %s\n' "$*" >&2; exit 2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --out) OUT_DIR="$2"; shift 2 ;;
    --groups) GROUPS_FILTER="$2"; shift 2 ;;
    --base-url) BASE_URL_OVERRIDE="$2"; shift 2 ;;
    --keep-window) KEEP_WINDOW=1; shift ;;
    --list) LIST_ONLY=1; shift ;;
    -h | --help)
      sed -n '2,52p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) die "unknown argument: $1" ;;
  esac
done

json_get() {
  python3 - "$1" "$2" <<'PY'
import json, sys

path, expression = sys.argv[1], sys.argv[2]
try:
    data = json.load(open(path, encoding="utf-8"))
except (OSError, json.JSONDecodeError):
    raise SystemExit(1)
value = data
for part in expression.split("."):
    if isinstance(value, dict):
        value = value.get(part)
    elif isinstance(value, list) and part.isdigit():
        value = value[int(part)]
    else:
        value = None
    if value is None:
        break
print("" if value is None else value)
PY
}

# ---------------------------------------------------------------------------
# Preconditions
# ---------------------------------------------------------------------------
[ -f "$STATE_FILE" ] || die "demo state missing at $STATE_FILE — run scripts/ui-audit/demo.sh start first"
[ -x "$(command -v node 2>/dev/null || true)" ] || die "node >= 22 is required for the CDP driver"
[ "$(node -e 'process.stdout.write(String(process.versions.node.split(".")[0]))')" -ge 22 ] \
  || die "node >= 22 is required (global WebSocket)"

eval "$(python3 "$LIB" emit-shell --state-file "$STATE_FILE")"
if [ -n "$BASE_URL_OVERRIDE" ]; then BASE_URL="$BASE_URL_OVERRIDE"; fi
# Ids in state.json are only a cache: re-read the live catalog (works/series/
# collections) by title and rewrite the pick block before planning routes.
# This logs in as admin, rotating only the admin session (auditor-* accounts
# used by the five audit agents are separate and stay valid).
log "refreshing catalog ids from the live API"
python3 "$LIB" refresh-state --base-url "$BASE_URL" --admin-user "$ADMIN_USER" \
  --admin-password "$ADMIN_PASSWORD" --state-file "$STATE_FILE" >/dev/null \
  || die "could not refresh the catalog ids from $BASE_URL/api/v1/works"
eval "$(python3 "$LIB" emit-shell --state-file "$STATE_FILE")"
[ -n "${BASE_URL:-}" ] || die "could not read BASE_URL from $STATE_FILE"
[ -n "${ADMIN_USER:-}" ] || die "no admin_user in $STATE_FILE"
[ -n "${PAGES_WORK_ID:-}" ] || die "no catalog ids in $STATE_FILE — run demo.sh seed"
HEALTH_URL="$BASE_URL/health"
if ! curl -fsS --max-time 5 "$HEALTH_URL" >/dev/null 2>&1; then
  die "demo server is not healthy at $HEALTH_URL — run scripts/ui-audit/demo.sh start"
fi

CHROME_BIN="${CHROMIUM_BIN:-}"
if [ -z "$CHROME_BIN" ]; then
  for candidate in "$CHROME_FALLBACK" "$(command -v chromium 2>/dev/null || true)" \
                   "$(command -v chromium-browser 2>/dev/null || true)"; do
    if [ -n "$candidate" ] && [ -x "$candidate" ]; then CHROME_BIN="$candidate"; break; fi
  done
fi
[ -n "$CHROME_BIN" ] && [ -x "$CHROME_BIN" ] || die "no chromium binary found (set CHROMIUM_BIN)"

WL_PASTE_BIN="${WL_PASTE_BIN:-}"
if [ -z "$WL_PASTE_BIN" ]; then
  if [ -x "$WL_PASTE_FALLBACK" ]; then
    WL_PASTE_BIN="$WL_PASTE_FALLBACK"
  elif command -v wl-paste >/dev/null 2>&1; then
    WL_PASTE_BIN="$(command -v wl-paste)"
  else
    die "wl-paste not found (set WL_PASTE_BIN or install wl-clipboard)"
  fi
fi

niri msg --json workspaces >/dev/null 2>&1 || die "cannot talk to niri over WAYLAND_DISPLAY=$WAYLAND_DISPLAY"
mkdir -p "$OUT_DIR" "$STATE_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
WORK_DIR="$STATE_DIR/capture"
mkdir -p "$WORK_DIR"
rm -f "$WORK_DIR"/*.png "$WORK_DIR"/*.raw.png "$WORK_DIR"/*.json "$WORK_DIR"/*.jsonl 2>/dev/null || true

# ---------------------------------------------------------------------------
# niri workspace / window management
# ---------------------------------------------------------------------------
INITIAL_WINDOW="$(niri msg --json windows | python3 -c 'import json,sys; print(next((w["id"] for w in json.load(sys.stdin) if w.get("is_focused")), ""))')"
CREATE_WORKSPACE=0
AUDIT_WS_ID=""
AUDIT_WS_IDX=""

find_audit_workspace() {
  local payload
  payload="$(niri msg --json workspaces)"
  AUDIT_WS_ID="$(printf '%s' "$payload" | python3 -c '
import json, sys
name = sys.argv[1]
for workspace in json.load(sys.stdin):
    if workspace.get("name") == name:
        print(workspace["id"]); break
' "$WORKSPACE_NAME")"
  AUDIT_WS_IDX="$(printf '%s' "$payload" | python3 -c '
import json, sys
name = sys.argv[1]
for workspace in json.load(sys.stdin):
    if workspace.get("name") == name:
        print(workspace["idx"]); break
' "$WORKSPACE_NAME")"
}

ensure_workspace() {
  find_audit_workspace
  if [ -n "$AUDIT_WS_ID" ]; then
    niri msg action focus-workspace "$AUDIT_WS_IDX" >/dev/null || true
    sleep 0.3
    return
  fi
  local next_index
  next_index="$(niri msg --json workspaces | python3 -c '
import json, sys
workspaces = json.load(sys.stdin)
print(max(workspace["idx"] for workspace in workspaces) + 1)
')"
  log "creating dedicated workspace '$WORKSPACE_NAME' (index $next_index)"
  niri msg action focus-workspace "$next_index" >/dev/null 2>&1 || true
  sleep 0.4
  niri msg action set-workspace-name "$WORKSPACE_NAME" >/dev/null
  CREATE_WORKSPACE=1
  sleep 0.3
  find_audit_workspace
  [ -n "$AUDIT_WS_ID" ] || die "could not create the dedicated niri workspace"
}

cleanup_audit_windows() {
  # Close stale chromium windows from earlier aborted runs that already live on
  # the dedicated audit workspace; never touch windows on user workspaces.
  local ids
  ids="$(niri msg --json windows | python3 -c '
import json, sys
workspace = sys.argv[1]
windows = json.load(sys.stdin)
for window in windows:
    app_id = str(window.get("app_id") or "")
    if window.get("workspace_id") and str(window.get("workspace_id")) == workspace and app_id.startswith("chrome-"):
        print(window["id"])
' "$AUDIT_WS_ID")"
  for id in $ids; do
    log "closing stale audit window $id"
    niri msg action close-window --id "$id" >/dev/null 2>&1 || true
  done
}

cleanup_audit_processes() {
  local pids
  pids="$(pgrep -f "$STATE_DIR/chrome-profile" 2>/dev/null || true)"
  for pid in $pids; do
    kill -TERM "$pid" 2>/dev/null || true
  done
}

restore_user_focus() {
  if [ -n "$INITIAL_WINDOW" ]; then
    niri msg action focus-window --id "$INITIAL_WINDOW" >/dev/null 2>&1 || true
  fi
}

cleanup_all() {
  local status=$?
  trap - EXIT
  log "cleaning up browser windows"
  for id in "${CURRENT_WINDOW_IDS[@]:-}"; do
    niri msg action close-window --id "$id" >/dev/null 2>&1 || true
  done
  cleanup_audit_processes
  sleep 0.4
  # Remove the dedicated workspace when it is empty (niri drops empty
  # workspaces once the name is cleared). Poll briefly: window close is
  # asynchronous, and clearing the name on a focused empty workspace needs the
  # user focus restored afterwards.
  sleep 0.5
  find_audit_workspace
  if [ -n "$AUDIT_WS_ID" ]; then
    local remaining="" deadline=$((SECONDS + 10))
    while [ "$SECONDS" -lt "$deadline" ]; do
      remaining="$(niri msg --json windows | python3 -c '
import json, sys
workspace = sys.argv[1]
print(sum(1 for window in json.load(sys.stdin) if str(window.get("workspace_id") or "") == workspace))
' "$AUDIT_WS_ID")"
      [ "$remaining" = "0" ] && break
      sleep 0.3
    done
    if [ "$remaining" = "0" ]; then
      niri msg action focus-workspace "$AUDIT_WS_IDX" >/dev/null 2>&1 || true
      sleep 0.4
      niri msg action unset-workspace-name >/dev/null 2>&1 || true
      sleep 0.2
    fi
  fi
  restore_user_focus
  exit "$status"
}
trap cleanup_all EXIT INT TERM

# ---------------------------------------------------------------------------
# Chromium spawn / sizing / CDP readiness
# ---------------------------------------------------------------------------
CDP_PORT_SEQ="${CDP_PORT_BASE:-9300}"
declare -a CURRENT_WINDOW_IDS=()
declare -a PROFILE_DIRS=()

spawn_browser() {
  local group="$1" width="$2" height="$3" port="$4"
  local profile="$STATE_DIR/chrome-profile-$group"
  rm -rf "$profile"
  mkdir -p "$profile"
  PROFILE_DIRS+=("$profile")
  # Disable the password manager / save-password bubble and first-run UI in
  # the throwaway profile before Chromium ever starts.
  python3 - "$profile" <<'PY'
import json
import os
import sys

profile = sys.argv[1]
preferences = {
    "credentials_enable_service": False,
    "profile": {
        "password_manager_enabled": False,
        "password_manager_leak_detection": False,
        "exit_type": "Normal",
        "exited_cleanly": True,
    },
    "autofill": {"profile_enabled": False, "credit_card_enabled": False},
}
os.makedirs(profile, exist_ok=True)
with open(os.path.join(profile, "Preferences"), "w", encoding="utf-8") as handle:
    json.dump(preferences, handle)
PY
  local before after window_id=""
  before="$(niri msg --json windows | python3 -c 'import json,sys; print(" ".join(str(w["id"]) for w in json.load(sys.stdin)))')"
  log "spawning chromium $group: ${width}x${height} (cdp $port, profile $profile)"
  niri msg action spawn -- "$CHROME_BIN" \
    --app="$BASE_URL/login" \
    --window-size="$width,$height" \
    --user-data-dir="$profile" \
    --remote-debugging-port="$port" \
    --no-first-run \
    --no-default-browser-check \
    --disable-default-apps \
    --disable-save-password-bubble \
    --disable-infobars \
    --disable-session-crashed-bubble \
    --hide-crash-restore-bubble \
    --password-store=basic \
    --deny-permission-prompts \
    --disable-features=Translate,MediaRouter,PasswordManagerOnboarding,PasswordLeakDetection,AutofillServerCommunication,SearchEngineChoice \
    >/dev/null 2>&1 || die "niri spawn failed for chromium"
  local deadline=$((SECONDS + 40))
  while [ "$SECONDS" -lt "$deadline" ] && [ -z "$window_id" ]; do
    sleep 0.35
    window_id="$(niri msg --json windows | python3 -c '
import json, sys
before = set(int(part) for part in sys.argv[1].split() if part)
windows = json.load(sys.stdin)
new = [window for window in windows if int(window["id"]) not in before and str(window.get("app_id") or "").startswith("chrome")]
print(new[-1]["id"] if new else "")
' "$before")"
  done
  [ -n "$window_id" ] || die "chromium window did not appear within 40s"
  CURRENT_WINDOW_IDS+=("$window_id")
  WINDOW_ID="$window_id"

  # Make sure the window lives on the dedicated workspace.
  local window_ws
  window_ws="$(niri msg --json windows | python3 -c '
import json, sys
target = int(sys.argv[1])
for window in json.load(sys.stdin):
    if int(window["id"]) == target:
        print(window.get("workspace_id") or ""); break
' "$window_id")"
  if [ -n "$window_ws" ] && [ "$window_ws" != "$AUDIT_WS_ID" ]; then
    niri msg action move-window-to-workspace --window-id "$window_id" "$AUDIT_WS_IDX" >/dev/null 2>&1 \
      || niri msg action move-window-to-workspace --window-id "$window_id" "$AUDIT_WS_ID" >/dev/null 2>&1 || true
    sleep 0.4
  fi

  niri msg action focus-window --id "$window_id" >/dev/null
  sleep 0.25
  size_window "$width" "$height"
  wait_cdp "$port"
  local ping
  ping="$(node "$CDP" ping --port "$port")" || die "CDP ping failed for $group"
  local inner
  inner="$(printf '%s' "$ping" | python3 -c 'import json,sys; i=json.load(sys.stdin)["info"]; print(i["innerWidth"], "x", i["innerHeight"], sep="")')"
  if [ "$inner" != "${width}x${height}" ]; then
    warn "viewport reported ${inner}, expected ${width}x${height}; resizing once"
    size_window "$width" "$height"
    sleep 0.4
  fi
  log "window $window_id ready (viewport ${inner})"
}

size_window() {
  local width="$1" height="$2"
  # niri 26.x exposes set-window-width / set-window-height (logical px). The
  # window must be floating so niri preserves the requested size.
  local floating
  floating="$(niri msg --json windows | python3 -c '
import json, sys
target = int(sys.argv[1])
for window in json.load(sys.stdin):
    if int(window["id"]) == target:
        print("true" if window.get("is_floating") else "false"); break
' "${WINDOW_ID}")"
  if [ "$floating" != "true" ]; then
    niri msg action toggle-window-floating --id "$WINDOW_ID" >/dev/null
    sleep 0.35
  fi
  niri msg action set-window-width --id "$WINDOW_ID" "$width" >/dev/null 2>&1 || true
  niri msg action set-window-height --id "$WINDOW_ID" "$height" >/dev/null 2>&1 || true
  local deadline=$((SECONDS + 10))
  while [ "$SECONDS" -lt "$deadline" ]; do
    local actual
    actual="$(niri msg --json windows | python3 -c '
import json, sys
target = int(sys.argv[1])
for window in json.load(sys.stdin):
    if int(window["id"]) == target:
        size = window.get("layout", {}).get("window_size") or [0, 0]
        print(f"{size[0]}x{size[1]}"); break
' "$WINDOW_ID")"
    if [ "$actual" = "${width}x${height}" ]; then
      log "window size verified: $actual (floating)"
      return 0
    fi
    sleep 0.2
    niri msg action set-window-width --id "$WINDOW_ID" "$width" >/dev/null 2>&1 || true
    niri msg action set-window-height --id "$WINDOW_ID" "$height" >/dev/null 2>&1 || true
  done
  die "window $WINDOW_ID did not reach ${width}x${height}"
}

wait_cdp() {
  local port="$1" deadline=$((SECONDS + 40))
  while [ "$SECONDS" -lt "$deadline" ]; do
    if curl -fsS --max-time 2 "http://127.0.0.1:$port/json/version" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.25
  done
  die "chromium CDP endpoint on port $port did not come up"
}

close_browser() {
  local id="$1"
  niri msg action close-window --id "$id" >/dev/null 2>&1 || true
  sleep 0.6
  local deadline=$((SECONDS + 20))
  while [ "$SECONDS" -lt "$deadline" ]; do
    if ! niri msg --json windows | python3 -c '
import json, sys
target = int(sys.argv[1])
raise SystemExit(0 if any(int(w["id"]) == target for w in json.load(sys.stdin)) else 1)
' "$id"; then
      return 0
    fi
    sleep 0.3
  done
  warn "window $id did not close in time"
}

# ---------------------------------------------------------------------------
# Matrix definition
# ---------------------------------------------------------------------------
build_matrix() {
  local groups="$1"
  python3 "$LIB_DIR/build_matrix.py" "$STATE_FILE" "$BASE_URL" "$WORK_DIR" "$groups"
}


# ---------------------------------------------------------------------------
# One capture: prepare (CDP) -> verify -> niri screenshot -> png validate/crop
# ---------------------------------------------------------------------------
append_entry() {
  python3 "$LIB_DIR/append_manifest.py" "$WORK_DIR/manifest.jsonl" "$1" "$2" "$3" \
    "$4" "$5" "$6" "$7" "$8" "$9" "${10}"
}

prepare_capture() {
  local capture_name="$1" port="$2"
  node "$CDP" run --port "$port" --matrix "$WORK_DIR/matrix.json" --capture "$capture_name" \
    --settle-ms "${SETTLE_MS:-400}" --result "$WORK_DIR/$capture_name.status.json" \
    >"$WORK_DIR/$capture_name.log" 2>&1
}

ensure_auth() {
  local port="$1"
  if node "$CDP" run --port "$port" --matrix "$WORK_DIR/matrix.json" --capture "_ensure-auth" \
      --settle-ms 0 --result "$WORK_DIR/_ensure-auth.status.json" >"$WORK_DIR/_ensure-auth.log" 2>&1; then
    return 0
  fi
  warn "could not re-authenticate the capture browser: $(tail -n 2 "$WORK_DIR/_ensure-auth.log" | head -n 1)"
  return 1
}

capture_one() {
  local capture_name="$1" viewport_name="$2" width="$3" height="$4" route="$5" theme="$6" palette="$7" description="$8" port="$9"
  local attempt=0 max_attempts=3
  while :; do
    attempt=$((attempt + 1))
    if prepare_capture "$capture_name" "$port"; then
      break
    fi
    local snapshot
    snapshot="$(python3 -c '
import json, sys
try:
    data = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    data = {}
snapshot = data.get("snapshot") or {}
print(json.dumps({"signedIn": snapshot.get("signedIn"), "href": snapshot.get("href"), "error": data.get("error")}))
' "$WORK_DIR/$capture_name.status.json" 2>/dev/null || echo '{}')"
    if [ "$attempt" -ge "$max_attempts" ]; then
      warn "prepare failed for $capture_name (attempt $attempt): $(python3 -c '
import json, sys
try:
    data = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    data = {}
print(data.get("error"))
' "$WORK_DIR/$capture_name.status.json" 2>/dev/null) snapshot=$snapshot"
      CAPTURE_FAILURES=$((CAPTURE_FAILURES + 1))
      return 1
    fi
    warn "prepare failed for $capture_name (attempt $attempt): $snapshot — re-authenticating and retrying"
    ensure_auth "$port" || true
  done

  local raw="$WORK_DIR/$capture_name.raw.png"
  local final_png="$OUT_DIR/$capture_name.png"
  local report="$WORK_DIR/$capture_name.pngcheck.json"
  local shot_attempt=0 shot_ok=0
  while [ "$shot_attempt" -lt 3 ]; do
    shot_attempt=$((shot_attempt + 1))
    niri msg action focus-window --id "$WINDOW_ID" >/dev/null
    sleep 0.25
    niri msg action screenshot-window --id "$WINDOW_ID" >/dev/null
    sleep 0.35
    if "$WL_PASTE_BIN" --type image/png >"$raw" 2>/dev/null && [ -s "$raw" ]; then
      if python3 "$PNGCHECK" --input "$raw" --output "$final_png" \
          --viewport "${width}x${height}" --scale "$SCALE" --json "$report" >"$WORK_DIR/$capture_name.pngcheck.log" 2>&1; then
        shot_ok=1
        break
      fi
      warn "PNG validation failed for $capture_name (attempt $shot_attempt): $(cat "$WORK_DIR/$capture_name.pngcheck.log" | tail -n 1)"
    else
      warn "empty clipboard read for $capture_name (attempt $shot_attempt)"
    fi
    sleep 0.4
  done
  if [ "$shot_ok" -ne 1 ]; then
    CAPTURE_FAILURES=$((CAPTURE_FAILURES + 1))
    warn "no valid screenshot for $capture_name"
    return 1
  fi
  append_entry "$capture_name" "$route" "$viewport_name" "$width" "$height" "$theme" "$palette" \
    "$description" "$report" "$WORK_DIR/$capture_name.status.json"
  local bytes dims
  bytes="$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["bytes"])' "$report")"
  dims="$(python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["png_size"][0], "x", d["png_size"][1], sep="")' "$report")"
  log "captured $capture_name.png (${dims}px, ${bytes} bytes, viewport ${width}x${height}, $theme)"
}

# ---------------------------------------------------------------------------
# Matrix runner
# ---------------------------------------------------------------------------
MATRIX_FILE="$(build_matrix "$GROUPS_FILTER")"
if [ "$LIST_ONLY" -eq 1 ]; then
  python3 - "$MATRIX_FILE" <<'PY'
import json
import sys

matrix = json.load(open(sys.argv[1], encoding="utf-8"))
for group, spec in matrix["groups"].items():
    print(f"# {group}: {spec['width']}x{spec['height']} (cdp {spec['cdp_port']})")
    for capture in spec["captures"]:
        print(f"  {capture['name']:<36} {capture['theme']:<6} {capture['path']}")
PY
  exit 0
fi

ensure_workspace
cleanup_audit_windows
cleanup_audit_processes
sleep 0.4

CAPTURE_FAILURES=0
CAPTURE_OK=0

GROUP_LIST="$(python3 - "$MATRIX_FILE" <<'PY'
import json
import sys
print(" ".join(json.load(open(sys.argv[1], encoding="utf-8"))["groups"].keys()))
PY
)"
for group in $GROUP_LIST; do
  read -r width height port < <(python3 - "$MATRIX_FILE" "$group" <<'PY'
import json
import sys

matrix = json.load(open(sys.argv[1], encoding="utf-8"))
spec = matrix["groups"][sys.argv[2]]
print(spec["width"], spec["height"], spec["cdp_port"])
PY
)
  log "=== group $group: ${width}x${height} (CDP $port) ==="
  spawn_browser "$group" "$width" "$height" "$port"
  if [ "$group" = "desktop" ]; then
    # First capture is the pre-auth /login screenshot (fresh profile).
    :
  else
    ensure_auth "$port" || die "could not sign in the capture browser for group $group"
  fi
  entry_count="$(python3 - "$MATRIX_FILE" "$group" <<'PY'
import json
import sys

matrix = json.load(open(sys.argv[1], encoding="utf-8"))
print(len(matrix["groups"][sys.argv[2]]["captures"]))
PY
)"
  index=0
  while [ "$index" -lt "$entry_count" ]; do
    index=$((index + 1))
    line="$(python3 - "$MATRIX_FILE" "$group" "$index" <<'PY'
import json
import sys

matrix = json.load(open(sys.argv[1], encoding="utf-8"))
spec = matrix["groups"][sys.argv[2]]
capture = spec["captures"][int(sys.argv[3]) - 1]
route = capture["expect_path"]
print(json.dumps({
    "name": capture["name"],
    "route": route,
    "theme": capture["theme"],
    "palette": capture.get("palette", "resting"),
    "description": capture.get("description", ""),
}))
PY
)"
    name="$(printf '%s' "$line" | python3 -c 'import json,sys;print(json.load(sys.stdin)["name"])')"
    route="$(printf '%s' "$line" | python3 -c 'import json,sys;print(json.load(sys.stdin)["route"])')"
    theme="$(printf '%s' "$line" | python3 -c 'import json,sys;print(json.load(sys.stdin)["theme"])')"
    palette="$(printf '%s' "$line" | python3 -c 'import json,sys;print(json.load(sys.stdin)["palette"])')"
    description="$(printf '%s' "$line" | python3 -c 'import json,sys;print(json.load(sys.stdin)["description"])')"
    if capture_one "$name" "$group" "$width" "$height" "$route" "$theme" "$palette" "$description" "$port"; then
      CAPTURE_OK=$((CAPTURE_OK + 1))
      # After the login shot authenticate once for the rest of the viewport.
      if [ "$index" -eq 1 ] && [ "$group" = "desktop" ]; then
        ensure_auth "$port" || die "could not sign in after the login screenshot"
      fi
    fi
  done
  if [ "$KEEP_WINDOW" -eq 1 ] && [ "$group" = "$(python3 - "$MATRIX_FILE" <<'PY'
import json
import sys
print(list(json.load(open(sys.argv[1], encoding="utf-8"))["groups"].keys())[-1])
PY
)" ]; then
    log "keeping window $WINDOW_ID open for inspection (--keep-window)"
  else
    close_browser "$WINDOW_ID"
  fi
done

# ---------------------------------------------------------------------------
# Finalise screenshots.json
# ---------------------------------------------------------------------------
PRUNE_ARG=""
if printf '%s' "$GROUPS_FILTER" | grep -q "desktop" && printf '%s' "$GROUPS_FILTER" | grep -q "full" \
  && printf '%s' "$GROUPS_FILTER" | grep -q "mobile"; then
  PRUNE_ARG="prune"
fi
python3 "$LIB_DIR/finalize_manifest.py" "$WORK_DIR/manifest.jsonl" \
  "$OUT_DIR/screenshots.json" "$BASE_URL" "$STATE_FILE" "$PRUNE_ARG"

echo
log "capture matrix finished: $CAPTURE_OK screenshots captured, $CAPTURE_FAILURES failures"
python3 - "$OUT_DIR/screenshots.json" <<'PY'
import json
import sys

document = json.load(open(sys.argv[1], encoding="utf-8"))
print(f"[capture] screenshots.json: {document['count']} entries")
by_viewport = {}
for entry in document["entries"]:
    viewport = entry["viewport"]["logical"]
    by_viewport.setdefault(viewport, []).append(entry)
for viewport, entries in sorted(by_viewport.items()):
    themes = sorted({entry["theme"] for entry in entries})
    print(f"  {viewport:<12} {len(entries):>2} shot(s)  themes: {', '.join(themes)}")
PY
if [ "$CAPTURE_FAILURES" -ne 0 ]; then
  exit 1
fi
exit 0
