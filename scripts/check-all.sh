#!/usr/bin/env bash
# Luthesca — release quality gate orchestrator (InitialIMPL.md T6.2).
#
# Runs every gate the T6.2 review checklist requires and prints one clear
# PASS / FAIL / SKIP table:
#
#   fmt         cargo fmt --all --check
#   clippy      cargo clippy --all-targets -- -D warnings
#   test        cargo test --workspace
#   rust-core   scripts/check-rust-core.sh    (fmt + clippy + test of the Android JNI crate
#                                              client/mobile/rust-core, which sits outside the
#                                              server Cargo workspace)
#   modularity  scripts/check-modularity.sh   (< 800 LOC incl. Kotlin, zero unwrap, no secret leaks)
#   wasm        scripts/check-wasm-size.sh    (< 350 KiB gzipped WASM)
#   visual      scripts/visual-audit.mjs      (headless Chromium responsive audit)
#
# Exit status: 0 when no gate failed (SKIPs are allowed by default and printed
# loudly; CI may distinguish them), 1 when any gate failed. `--strict` turns
# SKIP into failure for the final release run once every artifact exists.
#
# Run it inside the pinned environment:
#   nix develop -c scripts/check-all.sh
# or let it wrap missing cargo/node itself (it calls `nix develop -c` when the
# tools are not on PATH).
#
# Usage:
#   scripts/check-all.sh [options]
#
# Options:
#   --only LIST       comma-separated gates to run
#                     (fmt,clippy,test,rust-core,modularity,wasm,visual)
#   --no-tests        skip cargo test (server workspace and rust-core)
#   --no-visual       skip the browser audit
#   --build-wasm      force the WASM artifact build before measuring
#   --strict          a SKIP counts as a failure (final release gate)
#   --fail-fast       stop at the first failing gate
#   --verbose         print each gate's captured log on SKIP/success too
#   -h, --help        show this help
#
# Environment:
#   LUTHESCA_AUDIT_BASE_URL   point the visual audit at a running server
#   LUTHESCA_AUDIT_ARGS       extra arguments for scripts/visual-audit.mjs
#   LUTHESCA_WASM             explicit wasm artifact for the size gate
#   XDG_CACHE_HOME/XDG_STATE_HOME default to the repo's gitignored .nix-* dirs
#
# Gate logs are kept under `.nix-state/gate-logs/` (gitignored) so a failed CI
# run can be inspected without re-running everything.

set -euo pipefail
export LC_ALL=C

readonly SCRIPT_NAME="check-all"
readonly ALL_GATES="fmt clippy test rust-core modularity wasm visual"

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$root/.nix-cache}"
export XDG_STATE_HOME="${XDG_STATE_HOME:-$root/.nix-state}"
export CARGO_HOME="${CARGO_HOME:-$XDG_STATE_HOME/cargo}"

logdir="$XDG_STATE_HOME/gate-logs"
mkdir -p "$logdir" "$CARGO_HOME"
stamp=$(date +%Y%m%dT%H%M%S)-$$

strict=0
fail_fast=0
verbose=0
skip_tests=0
skip_visual=0
force_build_wasm=0
only=""

usage() {
    cat <<'EOF'
Usage: scripts/check-all.sh [options]

Gates: fmt, clippy, test, rust-core, modularity, wasm, visual.

Options:
  --only LIST       comma-separated gates to run
  --no-tests        skip cargo test (server workspace and rust-core)
  --no-visual       skip the headless browser audit
  --build-wasm      force a WASM build before the size check
  --strict          SKIP counts as failure (final release gate)
  --fail-fast       stop at the first failing gate
  --verbose         print captured logs for passing/skipped gates too
  -h, --help        show this help

Exit status: 0 no failures (SKIP allowed), 1 any failure (or SKIP with --strict).
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --only)
            [ "$#" -ge 2 ] || { printf '%s: --only needs a value\n' "$SCRIPT_NAME" >&2; exit 2; }
            only=$2
            shift 2
            ;;
        --only=*)
            only=${1#--only=}
            shift
            ;;
        --no-tests) skip_tests=1; shift ;;
        --no-visual) skip_visual=1; shift ;;
        --build-wasm) force_build_wasm=1; shift ;;
        --strict) strict=1; shift ;;
        --fail-fast) fail_fast=1; shift ;;
        --verbose) verbose=1; shift ;;
        -h | --help) usage; exit 0 ;;
        *)
            printf '%s: unknown argument: %s (try --help)\n' "$SCRIPT_NAME" "$1" >&2
            exit 2
            ;;
    esac
done

if [ -n "$only" ]; then
    for gate in ${only//,/ }; do
        case " $ALL_GATES " in
            *" $gate "*) ;;
            *)
                printf '%s: unknown gate for --only: %s (known: %s)\n' "$SCRIPT_NAME" "$gate" "$ALL_GATES" >&2
                exit 2
                ;;
        esac
    done
fi

results_file=$(mktemp "${TMPDIR:-/tmp}/luthesca-gates.XXXXXX")
trap 'rm -f "$results_file"' EXIT INT TERM

failed=0
skipped=0
passed=0

in_only() {
    [ -z "$only" ] && return 0
    case ",$only," in
        *",$1,"*) return 0 ;;
        *) return 1 ;;
    esac
}

# run <gate> <command...>
run_gate() {
    gate=$1
    shift
    in_only "$gate" || return 0

    log="$logdir/${stamp}-${gate}.log"
    printf '\n-> %s\n' "$gate"
    printf '   $ %s\n' "$*"

    started=$(date +%s)
    set +e
    "$@" >"$log" 2>&1
    rc=$?
    set -e
    ended=$(date +%s)
    duration=$((ended - started))

    # Exit 2 is a documented SKIP only for the gates that define that
    # convention (wasm-size: "not built yet"; visual-audit: "app not runnable
    # yet"). For fmt/clippy/test/modularity any unexpected exit 2 is a FAIL —
    # otherwise a crashing gate would be reported as SKIP and check-all would
    # exit 0.
    case "$rc" in
        0)
            status=PASS
            ;;
        2)
            case "$gate" in
                wasm | visual) status=SKIP ;;
                *)
                    status=FAIL
                    printf '   note: exit 2 from a non-skippable gate is treated as FAIL\n'
                    ;;
            esac
            ;;
        *)
            status=FAIL
            ;;
    esac

    printf '   %-4s %-10s %3ss   log: %s\n' "$status" "$gate" "$duration" "${log#"$root"/}"
    if [ "$status" = "FAIL" ]; then
        printf '   --- last 40 lines of %s ---\n' "${log#"$root"/}"
        tail -n 40 "$log" | sed 's/^/   | /' || true
    fi
    if [ "$verbose" -eq 1 ] && [ "$status" != "FAIL" ]; then
        sed 's/^/   | /' "$log" || true
    fi

    printf '%s\t%s\t%s\t%s\n' "$gate" "$status" "$duration" "${log#"$root"/}" >>"$results_file"
    case "$status" in
        PASS) passed=$((passed + 1)) ;;
        SKIP) skipped=$((skipped + 1)) ;;
        FAIL)
            failed=$((failed + 1))
            if [ "$fail_fast" -eq 1 ]; then
                summarize
                exit 1
            fi
            ;;
    esac
    return 0
}

# record_skip <gate> <reason>
record_skip() {
    gate=$1
    reason=$2
    in_only "$gate" || return 0
    log="$logdir/${stamp}-${gate}.log"
    printf '%s\n' "$reason" >"$log"
    printf '\n-> %s\n   SKIP %-10s        %s\n' "$gate" "$gate" "$reason"
    printf '%s\t%s\t%s\t%s\n' "$gate" "SKIP" "0" "${log#"$root"/}" >>"$results_file"
    skipped=$((skipped + 1))
}

# cargo/nix wrapper: works inside `nix develop -c` and from a plain shell.
# IMPORTANT: the wrapped command's exit status must be propagated verbatim —
# a wrapper that ends in `return 0` turns every fmt/clippy/test failure into a
# PASS (reviewer-m6 failure injection). Same for the nix branch.
rust() {
    if command -v cargo >/dev/null 2>&1; then
        "$@"
        return $?
    fi
    if command -v nix >/dev/null 2>&1; then
        nix develop -c "$@"
        return $?
    fi
    printf '%s: neither cargo nor nix found in PATH; run scripts/check-all.sh inside `nix develop`\n' "$SCRIPT_NAME" >&2
    return 127
}

# node wrapper: same propagation rule for the browser gate.
node_run() {
    if command -v node >/dev/null 2>&1; then
        node "$@"
        return $?
    fi
    if command -v nix >/dev/null 2>&1; then
        nix develop -c node "$@"
        return $?
    fi
    printf '%s: node not found in PATH; run inside `nix develop`\n' "$SCRIPT_NAME" >&2
    return 127
}

summarize() {
    printf '\n== luthesca check-all\n'
    if [ -s "$results_file" ]; then
        printf '   %-4s %-11s %5s  %s\n' STATUS GATE TIME LOG
        while IFS=$'\t' read -r gate status duration log; do
            printf '   %-4s %-11s %4ss  %s\n' "$status" "$gate" "$duration" "$log"
        done <"$results_file"
    fi
    total=$((passed + failed + skipped))
    printf '   %d gate(s): %d passed, %d failed, %d skipped\n' "$total" "$passed" "$failed" "$skipped"
    if [ "$strict" -eq 1 ] && [ "$skipped" -gt 0 ]; then
        printf '   --strict: SKIP counts as failure for the release gate\n'
    fi
    printf '   logs: %s\n' "${logdir#"$root"/}"
}

# --- gates -----------------------------------------------------------------
printf '== luthesca check-all (%s)\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
printf '   repo:  %s\n' "$root"
printf '   cwd:   %s\n' "$PWD"

run_gate fmt rust cargo fmt --manifest-path server/Cargo.toml --all --check
run_gate clippy rust cargo clippy --manifest-path server/Cargo.toml --all-targets -- -D warnings

if [ "$skip_tests" -eq 1 ]; then
    record_skip test "disabled by --no-tests"
else
    run_gate test rust cargo test --manifest-path server/Cargo.toml --workspace
fi

# The Android JNI crate (client/mobile/rust-core) is outside the server Cargo
# workspace, so the fmt/clippy/test gates above never touch it. scripts/check-rust-core.sh
# runs the same three checks against it with the pinned host toolchain.
rust_core_args=()
[ "$skip_tests" -eq 1 ] && rust_core_args+=(--no-tests)
run_gate rust-core bash scripts/check-rust-core.sh "${rust_core_args[@]}"

modularity_args=()
[ "$strict" -eq 1 ] && modularity_args+=(--strict)
run_gate modularity bash scripts/check-modularity.sh "${modularity_args[@]}"

wasm_args=()
[ "$force_build_wasm" -eq 1 ] && wasm_args+=(--build)
run_gate wasm bash scripts/check-wasm-size.sh "${wasm_args[@]}"

if [ "$skip_visual" -eq 1 ]; then
    record_skip visual "disabled by --no-visual"
elif ! command -v node >/dev/null 2>&1 && ! command -v nix >/dev/null 2>&1; then
    record_skip visual "node not found in PATH (run inside nix develop)"
else
    visual_args=()
    if [ -n "${LUTHESCA_AUDIT_BASE_URL:-}" ]; then
        visual_args+=(--base-url "$LUTHESCA_AUDIT_BASE_URL")
    fi
    if [ -n "${LUTHESCA_AUDIT_ARGS:-}" ]; then
        read -r -a extra_visual_args <<<"${LUTHESCA_AUDIT_ARGS}"
        visual_args+=("${extra_visual_args[@]}")
    fi
    run_gate visual node_run scripts/visual-audit.mjs "${visual_args[@]}"
fi

# --- summary ---------------------------------------------------------------
summarize
if [ "$failed" -gt 0 ]; then
    exit 1
fi
if [ "$strict" -eq 1 ] && [ "$skipped" -gt 0 ]; then
    exit 1
fi
exit 0
