#!/usr/bin/env bash
# LIBUI task-50 — reproducible end-to-end verification driver.
#
# Runs, from the committed HEAD worktree, in this order:
#   1. release build from committed HEAD (`nix build .#default`);
#   2. synthetic fixture instance under .nix-state/libui/verify (0600 env.yaml,
#      loopback port 8912, empty data dir, one declarative scanner.libraries
#      root; synthetic CBZ/EPUB fixtures only — never the user's collection);
#   3. HTTP/API/restart verification (`verify_api.py`, checks 1–6);
#   4. real-browser UI verification (`real_browser.mjs`, check 7) against the
#      same live server, writing docs/library-admin/shots/;
#   5. final gates on HEAD: `check-all.sh --strict`, `integration-smoke.sh`,
#      `nix build .#default`.
#
# Usage (must run inside the project dev shell for fd/chromium/node/python):
#   nix develop -c scripts/library-admin-test/run_all.sh [--skip-gates] [--api-only]
#
# Exit status: 0 only when every stage passed. Logs/e of each stage are kept
# under .nix-state/libui/verify/ (never committed; .nix-state is gitignored).

set -uo pipefail
export LC_ALL=C

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$repo_root/.nix-cache}"
export XDG_STATE_HOME="${XDG_STATE_HOME:-$repo_root/.nix-state}"
export CHROME_BIN="${CHROME_BIN:-chromium}"
export NODE_BIN="${NODE_BIN:-node}"

root="$repo_root/.nix-state/libui/verify"
port=8912
skip_gates=0
api_only=0
for argument in "$@"; do
    case "$argument" in
        --skip-gates) skip_gates=1 ;;
        --api-only) api_only=1 ;;
        -h|--help) sed -n '2,24p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown argument: $argument" >&2; exit 2 ;;
    esac
done

mkdir -p "$root"
stamp=$(date +%Y%m%dT%H%M%S)
log="$root/run-$stamp.log"
echo "LIBUI verification run $stamp" | tee "$log"

failures=0
stage_results=()

stage() {
    local name="$1"
    shift
    local stage_log="$root/stage-$(echo "$name" | tr ' /' '--').log"
    echo
    echo "=== $name ===" | tee -a "$log"
    set +e
    "$@" 2>&1 | tee "$stage_log"
    local status=${PIPESTATUS[0]}
    set -e
    cat "$stage_log" >> "$log"
    if [[ $status -eq 0 ]]; then
        stage_results+=("PASS  $name")
        echo "PASS  $name" | tee -a "$log"
    else
        stage_results+=("FAIL  $name (exit $status, $stage_log)")
        echo "FAIL  $name (exit $status, $stage_log)" | tee -a "$log"
        failures=$((failures + 1))
    fi
    return 0
}

# Port must be free: this probe leaves nothing listening.
if python3 - "$port" <<'PY'
import socket, sys
sock = socket.socket()
try:
    sock.bind(("127.0.0.1", int(sys.argv[1])))
except OSError:
    sys.exit(1)
finally:
    sock.close()
PY
then
    echo "port $port is free" | tee -a "$log"
else
    echo "FAIL  port $port is already in use; stop the other server first" | tee -a "$log"
    exit 1
fi

# --- 1. release build from committed HEAD ---------------------------------
echo "HEAD: $(git rev-parse HEAD)" | tee -a "$log"
echo "tree: $(git status --porcelain | wc -l) changed path(s)" | tee -a "$log"
bin_dir=$(nix build .#default --no-link --print-out-paths 2>>"$root/build.log")
build_status=$?
if [[ $build_status -ne 0 || -z "$bin_dir" ]]; then
    echo "FAIL  nix build .#default" | tee -a "$log"
    exit 1
fi
binary="$bin_dir/bin/luthesca-server"
echo "PASS  nix build .#default -> $binary" | tee -a "$log"
echo "$binary" > "$root/binary-path.txt"

# --- 2. fixtures ----------------------------------------------------------
stage "fixtures" python3 scripts/library-admin-test/make_fixtures.py \
    --root "$root" --port "$port" --force

# --- 3+4. API + UI verification ------------------------------------------
if [[ $api_only -eq 1 ]]; then
    stage "api verification" python3 scripts/library-admin-test/verify_api.py \
        --root "$root" --bin "$binary" --only boot,1,2,3,4,5,6
else
    stage "API + UI verification" python3 scripts/library-admin-test/verify_api.py \
        --root "$root" --bin "$binary" --ui --node "$NODE_BIN"
fi

# --- 5. final gates on committed HEAD ------------------------------------
if [[ $skip_gates -eq 0 ]]; then
    stage "gate: check-all --strict" nix develop -c scripts/check-all.sh --strict
    stage "gate: integration-smoke" nix develop -c bash scripts/integration-smoke.sh
    stage "gate: nix build .#default" nix build .#default --no-link --print-out-paths
fi

# --- summary --------------------------------------------------------------
echo
echo "=== LIBUI verification summary ===" | tee -a "$log"
for result in "${stage_results[@]}"; do
    echo "$result" | tee -a "$log"
done
echo "raw evidence: $root" | tee -a "$log"
echo "shots: $repo_root/docs/library-admin/shots" | tee -a "$log"
if [[ $failures -ne 0 ]]; then
    echo "RESULT: FAIL ($failures stage(s))" | tee -a "$log"
    exit 1
fi
echo "RESULT: PASS" | tee -a "$log"
