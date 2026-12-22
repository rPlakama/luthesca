#!/usr/bin/env bash
# Luthesca — mobile `rust-core` gate (W2-X1 / W3-X1).
#
# `client/mobile/rust-core` is a standalone crate (the Android JNI `cdylib` /
# `rlib` behind `RustBackendBridge`) deliberately kept OUTSIDE the server Cargo
# workspace:
#
#   * it builds for Android targets (`aarch64-linux-android`,
#     `x86_64-linux-android`) through `cargo ndk`, not for the Linux host
#     server, and keeps its own `Cargo.lock`;
#   * it stays on edition 2021 and has its own dependency graph (`jni`,
#     `rusqlite` bundled, `reqwest` rustls) so the server's edition-2024
#     workspace lints/toolchain pin never leak into the Android build.
#
# Because `scripts/check-all.sh` runs `cargo --manifest-path server/Cargo.toml`,
# the crate would otherwise never be formatted, linted or tested by the quality
# gates. This gate closes that gap with the host toolchain from `nix develop`
# (Android cross-compilation is a separate, opt-in release step; see
# docs/release-hardening.md).
#
# Checks, in order:
#   1. cargo fmt --all --check
#   2. cargo clippy --all-targets -- -D warnings
#   3. cargo test (skipped with --no-tests)
#
# Read-only with respect to the working tree (`target/` and the cargo registry
# are build caches); `--locked` keeps `Cargo.lock` authoritative, so a stale
# lockfile fails the gate instead of being rewritten silently.
#
# Usage:
#   scripts/check-rust-core.sh [--no-tests] [--quiet] [--help]
#
# Exit status: 0 = all checks pass, 1 = failure.

set -euo pipefail
export LC_ALL=C

readonly SCRIPT_NAME="check-rust-core"
readonly MANIFEST="client/mobile/rust-core/Cargo.toml"

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

skip_tests=0
quiet=0
failures=0

usage() {
    cat <<'EOF'
Usage: scripts/check-rust-core.sh [options]

Runs fmt, clippy and tests for the standalone Android JNI crate
client/mobile/rust-core (outside the server Cargo workspace).

Options:
  --no-tests    skip cargo test
  --quiet       only failures and the final status line
  -h, --help    show this help

Exit status: 0 pass, 1 fail.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --no-tests) skip_tests=1; shift ;;
        --quiet) quiet=1; shift ;;
        -h | --help) usage; exit 0 ;;
        *)
            printf '%s: unknown argument: %s (try --help)\n' "$SCRIPT_NAME" "$1" >&2
            exit 1
            ;;
    esac
done

[ -f "$MANIFEST" ] || {
    printf '%s: missing %s (run from the repo root)\n' "$SCRIPT_NAME" "$MANIFEST" >&2
    exit 1
}

# Run cargo from the dev shell, or wrap it with `nix develop -c` when this gate
# is invoked from a plain shell (same contract as scripts/check-all.sh).
cargo_run() {
    if command -v cargo >/dev/null 2>&1; then
        cargo "$@"
        return $?
    fi
    if command -v nix >/dev/null 2>&1; then
        nix develop -c cargo "$@"
        return $?
    fi
    printf '%s: neither cargo nor nix found in PATH; run inside `nix develop`\n' "$SCRIPT_NAME" >&2
    return 127
}

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/luthesca-rust-core.XXXXXX")
cleanup() {
    rc=$?
    trap - EXIT INT TERM
    if [ -n "${tmpdir:-}" ]; then
        rm -rf "$tmpdir" || true
    fi
    if [ "$rc" -ne 0 ] && [ "$rc" -ne 1 ]; then
        printf '%s: internal error (exit %s) — treating as FAIL\n' "$SCRIPT_NAME" "$rc" >&2
        exit 1
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# run_step <label> <command...>
run_step() {
    label=$1
    shift
    log="$tmpdir/${label}.log"
    if [ "$quiet" -eq 0 ]; then
        printf -- '-- %s\n' "$label"
    fi
    set +e
    if [ "$quiet" -eq 1 ]; then
        "$@" >"$log" 2>&1
    else
        "$@" 2>&1 | tee "$log"
    fi
    rc=${PIPESTATUS[0]}
    set -e
    if [ "$rc" -eq 0 ]; then
        [ "$quiet" -eq 1 ] || printf '  PASS  %s\n' "$label"
        return 0
    fi
    failures=$((failures + 1))
    printf '  FAIL  %s (exit %s)\n' "$label" "$rc"
    if [ "$quiet" -eq 1 ]; then
        sed 's/^/  | /' "$log" || true
    fi
    return 0
}

printf '== luthesca rust-core gate (%s)\n' "$MANIFEST"
printf -- '-- cargo fmt --all --check\n'
run_step "fmt" cargo_run fmt --manifest-path "$MANIFEST" --all --check
printf -- '-- cargo clippy --all-targets -- -D warnings\n'
run_step "clippy" cargo_run clippy --manifest-path "$MANIFEST" --all-targets --locked -- -D warnings
if [ "$skip_tests" -eq 1 ]; then
    printf -- '-- cargo test (skipped by --no-tests)\n'
else
    printf -- '-- cargo test\n'
    run_step "test" cargo_run test --manifest-path "$MANIFEST" --locked
fi

if [ "$failures" -eq 0 ]; then
    printf '\n== %s: PASS\n' "$SCRIPT_NAME"
    exit 0
fi
printf '\n== %s: FAIL (%d failure(s))\n' "$SCRIPT_NAME" "$failures"
exit 1
