#!/usr/bin/env bash
# Release-gate smoke test for the assembled Luthesca server.
#
# Builds the real `luthesca-server` binary (via cargo's CARGO_BIN_EXE) and runs
# `tests/integration_smoke.rs`, which spawns the process against a temporary
# 0600 env.yaml, waits for /health, asserts the embedded SPA + WASM assets
# (ETag/304), the T2.2 bootstrap/login/CSRF flow, then sends a real SIGTERM and
# checks exit 0 with both SQLite -wal files truncated to 0 bytes.
#
# Usage (from anywhere):
#   scripts/integration-smoke.sh            # smoke only
#   scripts/integration-smoke.sh --help     # this text
#
# Exit status: 0 = PASS, non-zero = FAIL (cargo test status is preserved).

set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
    sed -n '2,20p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
fi

# Nix eval/build caches must stay inside the workspace (see README / T0.1).
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$repo_root/.nix-cache}"
export XDG_STATE_HOME="${XDG_STATE_HOME:-$repo_root/.nix-state}"

command=(nix develop -c cargo test -p luthesca-server --test integration_smoke -- --nocapture)

echo "== Luthesca integration smoke =="
echo "repo:    $repo_root"
echo "command: ${command[*]}"
echo

set +e
"${command[@]}"
status=$?
set -e

if [[ "$status" -eq 0 ]]; then
    echo
    echo "PASS: luthesca integration smoke (SPA + assert/ETag + auth + SIGTERM WAL truncation)"
    exit 0
fi

echo
echo "FAIL: luthesca integration smoke (cargo test exit $status)"
exit "$status"
