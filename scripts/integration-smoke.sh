#!/usr/bin/env bash
# Release-gate integration smoke for the assembled Luthesca server.
#
# One command, three gates (PASS/FAIL per gate, non-zero exit on any failure):
#
#   1. `tests/integration_smoke.rs` — spawns the real binary against a temporary
#      0600 env.yaml, waits for /health, asserts the embedded SPA + WASM assets
#      (ETag/304), the T2.2 bootstrap/login/CSRF flow, then sends a real SIGTERM
#      and checks exit 0 with both SQLite -wal files truncated to 0 bytes.
#   2. `tests/integration_e2e.rs` with `LUTHESCA_E2E_BROWSER=1` — generates a
#      synthetic catalog (multi-chapter TXT, reflowable EPUBs with embedded
#      covers, 2-page CBZ, PDF) in a temp library root, pins the T4.3 contract
#      ids, runs the real `fd` scan, asserts the assembled `/api/v1` contract
#      (catalog/detail/chapters/pages+ETag/search/progress/diagnostics/flush)
#      and the SIGTERM -wal release, then restarts the binary and drives the
#      real zero-bundler client with `client/web/tests/shell-e2e.mjs` against it
#      (`LUTHESCA_E2E_BASE_URL`, headless Chromium via the dev shell).
#   3. `client/web/tests/shell-e2e.mjs` in fixture mode — the T4.3 harness baseline
#      must stay green (no regressions in the client contract audits).
#
# Usage (from anywhere):
#   scripts/integration-smoke.sh            # all gates
#   scripts/integration-smoke.sh --help     # this text
#
# Exit status: 0 = PASS, non-zero = FAIL (any gate's status is preserved).

set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
    sed -n '2,25p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
    exit 0
fi

# Nix eval/build caches must stay inside the workspace (see README / T0.1).
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$repo_root/.nix-cache}"
export XDG_STATE_HOME="${XDG_STATE_HOME:-$repo_root/.nix-state}"

# The server embeds client/web/ at compile time. Cargo's incremental fingerprint for
# the `cargo:rerun-if-changed=<web/>` directory does not reliably notice edits
# to nested client files, which would leave a stale shell inside the binary and
# make the real-browser gate test old code. Touching build.rs forces the asset
# staging step (content unchanged; harmless in CI).
touch server/crates/luthesca-server/build.rs

# The headless shell harness resolves Chromium/Node from the dev shell PATH.
export CHROME_BIN="${CHROME_BIN:-chromium}"
export NODE_BIN="${NODE_BIN:-node}"
export LUTHESCA_E2E_BROWSER=1

failures=0
passed=0
declare -a results=()

run_gate() {
    local name="$1"
    shift
    echo
    echo "================================================================================"
    echo "== $name"
    echo "== command: $*"
    echo "================================================================================"
    set +e
    "$@"
    local status=$?
    set -e
    if [[ "$status" -eq 0 ]]; then
        passed=$((passed + 1))
        results+=("PASS  $name")
        echo
        echo "PASS: $name"
    else
        failures=$((failures + 1))
        results+=("FAIL  $name (exit $status)")
        echo
        echo "FAIL: $name (exit $status)"
    fi
}

echo "== Luthesca integration smoke =="
echo "repo:      $repo_root"
echo "chrome:    $CHROME_BIN"
echo "node:      $NODE_BIN"
echo

run_gate "assembled server smoke (SPA/assets/auth/CSRF/SIGTERM -wal)" \
    nix develop -c cargo test --manifest-path server/Cargo.toml -p luthesca-server --test integration_smoke -- --nocapture

run_gate "real-server seeded catalog + real-browser shell E2E" \
    nix develop -c cargo test --manifest-path server/Cargo.toml -p luthesca-server --test integration_e2e -- --nocapture

run_gate "fixture-mode browser shell E2E (T4.3 harness baseline)" \
    nix develop -c node client/web/tests/shell-e2e.mjs

echo
echo "================================================================================"
echo "== integration smoke summary"
echo "================================================================================"
for line in "${results[@]}"; do
    echo "  $line"
done
echo
if [[ "$failures" -eq 0 ]]; then
    echo "PASS: luthesca integration smoke — $passed/$passed gates green"
    echo "  (embedded store · seeded catalog API · real-browser shell E2E · SIGTERM -wal)"
    exit 0
fi
echo "FAIL: luthesca integration smoke — $failures gate(s) failed, $passed passed"
exit 1
