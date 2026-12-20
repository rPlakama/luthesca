#!/usr/bin/env bash
# Luthesca — WASM payload size gate (InitialIMPL.md §A.1.7 / T6.2).
#
# Locates the shipped `luthesca_wasm` artifact, optimises it with
# `wasm-opt -Oz` when that is not already the build pipeline's job, then
# asserts the gzip-compressed size is under 350 KiB (358 400 bytes).
#
# The zero-bundler pipeline is: cargo build --target wasm32-unknown-unknown
# --release -p luthesca-wasm  ->  wasm-bindgen --target web  ->  wasm-opt -Oz
# (all pinned in flake.nix). When `scripts/build-wasm.sh` exists this gate
# runs it, so the check measures the same artifact the server embeds.
#
# Exit status (CI distinguishes the cases):
#   0  PASS — artifact found and within budget
#   1  FAIL — artifact over budget / corrupt build / optimiser failure
#   2  SKIP — app not built yet, or the build toolchain is unavailable; the
#             gate is not runnable at this point of the milestone
#
# Usage:
#   scripts/check-wasm-size.sh                 # locate, auto-build if absent
#   scripts/check-wasm-size.sh --no-build      # locate only (CI artifact mode)
#   scripts/check-wasm-size.sh --wasm PATH     # audit an explicit artifact
#   scripts/check-wasm-size.sh --build         # force the cargo/bindgen path
#   scripts/check-wasm-size.sh --budget-kib N  # override the 350 KiB budget
#
# Environment:
#   LUTHESCA_WASM              explicit artifact path (same as --wasm)
#   LUTHESCA_WASM_BUDGET_KIB   budget in KiB (default 350)
#   CHROME_BIN / CARGO / WASM_OPT unused here; PATH is used as-is.
#
# Requires bash, gzip (or python3 as fallback) and optionally wasm-opt and the
# Rust/wasm-bindgen toolchain from `nix develop`.

set -euo pipefail
export LC_ALL=C

readonly SCRIPT_NAME="check-wasm-size"
readonly DEFAULT_BUDGET_KIB=350
readonly WASM_MAGIC="0061736d" # "\0asm"

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

budget_kib=${LUTHESCA_WASM_BUDGET_KIB:-$DEFAULT_BUDGET_KIB}
explicit_wasm=${LUTHESCA_WASM:-}
build_mode=auto # auto | force | never
opt_mode=auto  # auto | force | never
verbose=0

usage() {
    cat <<'EOF'
Usage: scripts/check-wasm-size.sh [options]

Options:
  --wasm PATH        audit this .wasm file (same as LUTHESCA_WASM)
  --build            force a build even when an artifact is already present
  --no-build         never build; use the located artifact or SKIP (exit 2)
  --no-opt           never run wasm-opt; measure the located file as-is
  --opt              force wasm-opt -Oz even for pipeline artifacts
  --budget-kib N     gzip budget in KiB (default 350)
  --verbose          print every candidate path considered
  -h, --help         show this help

Exit status: 0 pass, 1 fail (over budget/corrupt/broken build), 2 skip
(not built yet or toolchain missing). The 350 KiB budget applies to the
gzip -9 size of the optimised wasm that ships to browsers.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --wasm)
            [ "$#" -ge 2 ] || { printf '%s: --wasm needs a path\n' "$SCRIPT_NAME" >&2; exit 2; }
            explicit_wasm=$2
            shift 2
            ;;
        --wasm=*)
            explicit_wasm=${1#--wasm=}
            shift
            ;;
        --build) build_mode=force; shift ;;
        --no-build) build_mode=never; shift ;;
        --opt) opt_mode=force; shift ;;
        --no-opt) opt_mode=never; shift ;;
        --budget-kib)
            [ "$#" -ge 2 ] || { printf '%s: --budget-kib needs a value\n' "$SCRIPT_NAME" >&2; exit 2; }
            budget_kib=$2
            shift 2
            ;;
        --budget-kib=*)
            budget_kib=${1#--budget-kib=}
            shift
            ;;
        --verbose) verbose=1; shift ;;
        -h | --help) usage; exit 0 ;;
        *)
            printf '%s: unknown argument: %s (try --help)\n' "$SCRIPT_NAME" "$1" >&2
            exit 2
            ;;
    esac
done

case "$budget_kib" in
    '' | *[!0-9]*)
        printf '%s: --budget-kib must be a positive integer, got: %s\n' "$SCRIPT_NAME" "$budget_kib" >&2
        exit 2
        ;;
esac
budget_bytes=$((budget_kib * 1024))

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/luthesca-wasm-size.XXXXXX")
trap 'rm -rf "$tmpdir"' EXIT INT TERM

say() { printf '%s\n' "$*"; }
note() { printf '   %s\n' "$*"; }

human_bytes() {
    # POSIX awk keeps this portable between the dev shell and CI images.
    awk -v b="$1" 'BEGIN {
        split("B KiB MiB GiB", unit, " ");
        value = b; i = 1;
        while (value >= 1024 && i < 4) { value = value / 1024; i = i + 1 }
        if (i == 1) printf "%d %s", value, unit[i];
        else printf "%.1f %s", value, unit[i];
    }'
}

skip() {
    printf '\n== %s: SKIP — %s\n' "$SCRIPT_NAME" "$1"
    shift
    if [ "$#" -eq 0 ]; then
        printf '   hint: nix develop -c scripts/build-wasm.sh (or scripts/check-wasm-size.sh --build)\n'
    else
        while [ "$#" -gt 0 ]; do
            printf '   %s\n' "$1"
            shift
        done
    fi
    exit 2
}

# --- locate the artifact ---------------------------------------------------
# Preference order: the file the server actually embeds (client/web/ or
# screenshot asset dir), then the wasm-bindgen staging copy, then the raw cargo
# output.
locate_wasm() {
    if [ -n "$explicit_wasm" ]; then
        [ -f "$explicit_wasm" ] && printf '%s\n' "$explicit_wasm"
        return 0
    fi

    candidates_file=$tmpdir/candidates.txt
    : >"$candidates_file"
    workspace="$root/server"
    web_root="$root/client/web"
    for candidate in \
        "$workspace/crates/luthesca-wasm/pkg/luthesca_wasm_bg.wasm" \
        "$web_root/assets/wasm/luthesca_wasm_bg.wasm" \
        "$web_root/wasm/luthesca_wasm_bg.wasm" \
        "$web_root/pkg/luthesca_wasm_bg.wasm" \
        "$web_root/assets/luthesca_wasm_bg.wasm" \
        "$workspace/crates/luthesca-server/assets/wasm/luthesca_wasm_bg.wasm" \
        "$workspace/crates/luthesca-server/embedded/wasm/luthesca_wasm_bg.wasm" \
        "$root/.nix-state/wasm-bindgen/luthesca_wasm_bg.wasm" \
        "$root/.nix-state/wasm-opt/luthesca_wasm_bg.wasm"; do
        printf '%s\n' "$candidate" >>"$candidates_file"
    done
    # Any pipeline-named artifact under the shipped trees (build scripts may
    # choose a content-hashed name). Skipped when zero-bundler output moves.
    if [ -d "$web_root" ]; then
        find "$web_root" -type f -name 'luthesca*wasm*.wasm' 2>/dev/null | sort >>"$candidates_file" || true
    fi
    if [ -d "$workspace/crates/luthesca-server/assets" ]; then
        find "$workspace/crates/luthesca-server/assets" -type f -name 'luthesca*wasm*.wasm' 2>/dev/null | sort >>"$candidates_file" || true
    fi
    # Raw cargo output last: correct bytes, but not bindgen-processed.
    printf '%s\n' "$workspace/target/wasm32-unknown-unknown/release/luthesca_wasm.wasm" >>"$candidates_file"

    if [ "$verbose" -eq 1 ]; then
        note "candidate artifacts:"
        sed 's/^/     /' "$candidates_file"
    fi

    while IFS= read -r candidate; do
        [ -n "$candidate" ] || continue
        if [ -f "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done <"$candidates_file"
    return 0
}

# --- optional build ---------------------------------------------------------
# The canonical pipeline script belongs to the WASM task (T4.1); when present
# this gate runs it instead of duplicating build flags.
run_project_build() {
    build_script="$root/scripts/build-wasm.sh"
    if [ -f "$build_script" ]; then
        note "artifact missing — running scripts/build-wasm.sh"
        set +e
        (cd "$root" && bash "$build_script")
        build_rc=$?
        set -e
        case "$build_rc" in
            0) return 0 ;;
            2)
                printf '\n== %s: SKIP — build-wasm.sh reported the toolchain/artifact as unavailable\n' "$SCRIPT_NAME"
                exit 2
                ;;
            *)
                printf '\n== %s: FAIL — scripts/build-wasm.sh exited %s\n' "$SCRIPT_NAME" "$build_rc"
                exit 1
                ;;
        esac
    fi

    command -v cargo >/dev/null 2>&1 || return 2
    raw="$root/server/target/wasm32-unknown-unknown/release/luthesca_wasm.wasm"
    note "artifact missing — cargo build --target wasm32-unknown-unknown --release -p luthesca-wasm"
    set +e
    (cd "$root/server" && cargo build --target wasm32-unknown-unknown --release -p luthesca-wasm)
    build_rc=$?
    set -e
    if [ "$build_rc" -ne 0 ]; then
        printf '\n== %s: FAIL — cargo wasm build failed (exit %s)\n' "$SCRIPT_NAME" "$build_rc"
        exit 1
    fi
    [ -f "$raw" ] || return 1

    if command -v wasm-bindgen >/dev/null 2>&1; then
        bindgen_dir="$root/.nix-state/wasm-bindgen"
        mkdir -p "$bindgen_dir"
        note "wasm-bindgen --target web --no-typescript"
        set +e
        wasm-bindgen --target web --no-typescript --out-dir "$bindgen_dir" "$raw"
        bindgen_rc=$?
        set -e
        if [ "$bindgen_rc" -ne 0 ]; then
            printf '\n== %s: FAIL — wasm-bindgen failed (exit %s)\n' "$SCRIPT_NAME" "$bindgen_rc"
            exit 1
        fi
    else
        note "WARN: wasm-bindgen not in PATH; measuring the raw cargo artifact"
    fi
    return 0
}

# Build the artifact through the canonical pipeline (scripts/build-wasm.sh, or
# the cargo/bindgen fallback) and re-locate it. run_project_build exits 1/2 on
# its own failures; a plain return 2 here means no toolchain in PATH.
build_artifact() {
    set +e
    run_project_build
    build_state=$?
    set -e
    if [ "$build_state" -eq 2 ]; then
        skip "WASM build toolchain unavailable (cargo/wasm-bindgen not in PATH)"
    elif [ "$build_state" -ne 0 ]; then
        skip "WASM artifact still missing after the build attempt"
    fi
    wasm_path=$(locate_wasm)
    [ -n "$wasm_path" ] || skip "WASM artifact not produced by the build"
}

wasm_path=$(locate_wasm)
if [ -n "$explicit_wasm" ] && [ ! -f "$explicit_wasm" ]; then
    skip "explicit WASM path not found: ${explicit_wasm}"
fi

# `--build` forces the pipeline even when a (possibly stale) artifact is
# already present. `auto` (default) builds only when nothing was located and
# `--no-build` never builds, so `--build-wasm` in scripts/check-all.sh is a
# real rebuild request.
if [ "$build_mode" = "force" ] && [ -z "$explicit_wasm" ]; then
    if [ -n "$wasm_path" ]; then
        note "artifact present; rebuilding because --build was requested"
    else
        note "artifact missing; building"
    fi
    build_artifact
fi
if [ -z "$wasm_path" ]; then
    case "$build_mode" in
        never) skip "WASM artifact not built yet (--no-build)" ;;
        *) ;;
    esac
    note "artifact missing; building"
    build_artifact
fi

# --- validate + optimise ----------------------------------------------------
say "== luthesca WASM size gate"
note "artifact: ${wasm_path#"$root"/}"

if [ ! -s "$wasm_path" ]; then
    printf '\n== %s: FAIL — artifact is empty: %s\n' "$SCRIPT_NAME" "$wasm_path"
    exit 1
fi

magic=$(od -An -N4 -tx1 "$wasm_path" | tr -d ' \n')
if [ "$magic" != "$WASM_MAGIC" ]; then
    printf '\n== %s: FAIL — %s is not a WebAssembly module (magic %s)\n' "$SCRIPT_NAME" "$wasm_path" "$magic"
    exit 1
fi

input_bytes=$(wc -c <"$wasm_path" | tr -d ' ')
measured="$wasm_path"
opt_applied=no
opt_note=""

# The zero-bundler pipeline (`scripts/build-wasm.sh`, T4.1) already runs
# wasm-opt -Oz and writes the embedded `server/crates/luthesca-wasm/pkg/` artifact.
# Only raw cargo output / bindgen staging needs optimising here; `--opt`
# forces a re-run and `--no-opt` never touches the file.
wasm_opt_bin=$(command -v wasm-opt 2>/dev/null || true)
# rustc emits post-MVP wasm features; binaryen needs them enabled explicitly
# (same set as scripts/build-wasm.sh). `--all-features` is the fallback.
WASM_OPT_FEATURES=(
    --enable-reference-types
    --enable-bulk-memory
    --enable-multivalue
    --enable-sign-ext
    --enable-nontrapping-float-to-int
    --enable-mutable-globals
)
needs_opt=0
case "$wasm_path" in
    */target/wasm32-*/release/*.wasm | */.nix-state/wasm-bindgen/*) needs_opt=1 ;;
esac
case "$opt_mode" in
    force) needs_opt=1 ;;
    never) needs_opt=0 ;;
    auto) ;;
esac

if [ "$needs_opt" -eq 1 ] && [ -z "$wasm_opt_bin" ]; then
    note "WARN: wasm-opt not in PATH; measuring without binaryen optimisation"
    needs_opt=0
fi
if [ "$needs_opt" -eq 0 ] && [ "$opt_mode" != "never" ] && [ -n "$wasm_opt_bin" ]; then
    note "artifact is the build pipeline output (already wasm-opt -Oz); pass --opt to re-run"
fi

if [ "$needs_opt" -eq 1 ]; then
    opt_dir="$root/.nix-state/wasm-size"
    mkdir -p "$opt_dir"
    opt_out="$opt_dir/luthesca_wasm_bg.wasm"
    note "wasm-opt -Oz --strip-debug ($("$wasm_opt_bin" --version 2>/dev/null | head -n 1))"
    set +e
    "$wasm_opt_bin" -Oz --strip-debug "${WASM_OPT_FEATURES[@]}" -o "$opt_out" "$wasm_path"
    opt_rc=$?
    if [ "$opt_rc" -ne 0 ]; then
        note "wasm-opt rejected the explicit feature set; retrying with --all-features"
        "$wasm_opt_bin" -Oz --strip-debug --all-features -o "$opt_out" "$wasm_path"
        opt_rc=$?
    fi
    set -e
    if [ "$opt_rc" -ne 0 ]; then
        # A pipeline artifact that binaryen refuses is a hard failure: the
        # shipped bundle must be optimisable (the review gate expects it).
        printf '\n== %s: FAIL — wasm-opt -Oz failed (exit %s); artifact: %s\n' "$SCRIPT_NAME" "$opt_rc" "$wasm_path"
        exit 1
    fi
    input_bytes=$(wc -c <"$wasm_path" | tr -d ' ')
    opt_bytes=$(wc -c <"$opt_out" | tr -d ' ')
    if [ "$opt_bytes" -lt "$input_bytes" ]; then
        measured="$opt_out"
        opt_applied=yes
        opt_note="$(human_bytes "$input_bytes") -> $(human_bytes "$opt_bytes")"
    else
        opt_applied=no
        opt_note="already optimal ($(human_bytes "$opt_bytes"))"
    fi
fi

# --- gzip measurement -------------------------------------------------------
gzip_bytes() {
    if command -v gzip >/dev/null 2>&1; then
        gzip -9 -n -c "$1" | wc -c | tr -d ' '
        return 0
    fi
    if command -v python3 >/dev/null 2>&1; then
        python3 - "$1" <<'PY'
import gzip
import sys

with open(sys.argv[1], "rb") as handle:
    data = handle.read()
print(len(gzip.compress(data, 9, mtime=0)))
PY
        return 0
    fi
    return 1
}

set +e
gzip_size=$(gzip_bytes "$measured")
gzip_rc=$?
set -e
if [ "$gzip_rc" -ne 0 ]; then
    skip "gzip measurement unavailable (no gzip or python3 in PATH)"
fi

raw_bytes=$(wc -c <"$measured" | tr -d ' ')

note "wasm size:            $(human_bytes "$raw_bytes") (${raw_bytes} B)"
if [ "$opt_applied" = "yes" ] || [ -n "$opt_note" ]; then
    note "wasm-opt -Oz:         ${opt_note}"
fi
note "gzip -9 size:         $(human_bytes "$gzip_size") (${gzip_size} B)"
note "budget:               $(human_bytes "$budget_bytes") (${budget_kib} KiB gzipped)"

if [ "$gzip_size" -gt "$budget_bytes" ]; then
    over=$((gzip_size - budget_bytes))
    printf '\n== %s: FAIL — gzip size exceeds the %s KiB budget by %s\n' \
        "$SCRIPT_NAME" "$budget_kib" "$(human_bytes "$over")"
    printf '   shrink the WASM core: drop unused crates, enable size optimisations,\n'
    printf '   keep the PDF/DjVu engines server-side (InitialIMPL.md §A.1.7).\n'
    exit 1
fi

headroom=$((budget_bytes - gzip_size))
printf '\n== %s: PASS — gzip %s of %s KiB budget (%s headroom)\n' \
    "$SCRIPT_NAME" "$(human_bytes "$gzip_size")" "$budget_kib" "$(human_bytes "$headroom")"
exit 0
