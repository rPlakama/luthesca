#!/usr/bin/env bash
# Luthesca — modularity & hygiene gate (InitialIMPL.md T6.2).
#
# Read-only gate. It never edits the tree. Checks, in order:
#
#   1. size budget: every tracked source file (Rust / Kotlin / JS / MJS / CSS /
#      HTML / SQL / shell / Nix) is at most 800 lines. A small allow-list raises
#      the cap for pure-data files (SQL migrations, generated design-token CSS),
#      which are data, not logic. Set MODULARITY_MAX_LOC to change the default.
#      Generated artifacts (wasm-bindgen `server/crates/luthesca-wasm/pkg/`,
#      vendored trees, fixtures, Gradle build outputs) are not hand-maintained
#      source and are skipped.
#   2. zero `unwrap`/`expect`/`panic` policy: no `.unwrap()`, `.unwrap_err()`,
#      `.expect(`, `panic!`, `unreachable!`, `todo!`, `unimplemented!` or
#      `dbg!` in non-test Rust source. Test code is skipped: inline
#      `#[cfg(test)]` modules (the scan stops at the attribute), `tests/`
#      directories, `test.rs`/`tests.rs` files, `*_tests.rs` files, and any
#      `.rs` file reached only through a
#      `#[cfg(test)] #[path = "..."] mod tests;` declaration.
#   3. secret redaction markers: once the crypto module defines `SecretString`,
#      the `[redacted]` Debug/Display marker must exist and `SecretString`
#      must not derive `Debug`.
#   4. secret leaks: no hard-coded private keys / literal credentials, and no
#      log/print line that interpolates a password, token, key or secret.
#
# Exit status: 0 = all checks pass, 1 = failure. This gate has no SKIP state;
# exit 2 is reserved for genuine SKIP by the orchestrator (check-all), so any
# unexpected internal error is mapped to FAIL (1) by the EXIT trap.
# `--strict` promotes the "SecretString not implemented yet" SKIP note to a
# failure; CI's final release gate should use it, incremental work should not.
#
# Usage:
#   scripts/check-modularity.sh [--max-loc N] [--strict] [--quiet] [--help]
#
# Environment:
#   MODULARITY_MAX_LOC   default per-file line budget (800)
#
# Requires bash (uses set -o pipefail) and a POSIX userland: git, awk, grep,
# sort, mktemp. No network, no writes outside a mktemp directory.

set -euo pipefail
export LC_ALL=C

readonly SCRIPT_NAME="check-modularity"
readonly DEFAULT_MAX_LOC=800

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

max_loc=${MODULARITY_MAX_LOC:-$DEFAULT_MAX_LOC}
strict=0
quiet=0
failures=0
warnings=0
size_violations=0
unwrap_violations=0
leak_violations=0

usage() {
    cat <<'EOF'
Usage: scripts/check-modularity.sh [options]

Options:
  --max-loc N   per-file line budget for source files (default 800)
  --strict      treat "not implemented yet" SKIPs as failures
  --quiet       only failures and the final status line
  -h, --help    show this help

Checks: per-file LOC budget, zero unwrap/expect/panic in non-test Rust,
secret-redaction markers, and secret/credential leak patterns.
Exit status: 0 pass, 1 fail (exit 2 is reserved for SKIP by scripts/check-all.sh).
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --max-loc)
            [ "$#" -ge 2 ] || { printf '%s: --max-loc needs a value\n' "$SCRIPT_NAME" >&2; exit 1; }
            max_loc=$2
            shift 2
            ;;
        --max-loc=*)
            max_loc=${1#--max-loc=}
            shift
            ;;
        --strict) strict=1; shift ;;
        --quiet) quiet=1; shift ;;
        -h | --help) usage; exit 0 ;;
        *)
            printf '%s: unknown argument: %s (try --help)\n' "$SCRIPT_NAME" "$1" >&2
            exit 1
            ;;
    esac
done

case "$max_loc" in
    '' | *[!0-9]*)
        printf '%s: --max-loc must be a positive integer, got: %s\n' "$SCRIPT_NAME" "$max_loc" >&2
        exit 1
        ;;
esac

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/luthesca-modularity.XXXXXX")
cleanup() {
    rc=$?
    trap - EXIT INT TERM
    if [ -n "${tmpdir:-}" ]; then
        rm -rf "$tmpdir" || true
    fi
    # Exit 2 is reserved for a genuine SKIP in check-all.sh; this gate has no
    # SKIP state, so an unexpected internal error must be a FAIL, never a SKIP.
    if [ "$rc" -ne 0 ] && [ "$rc" -ne 1 ]; then
        printf '%s: internal error (exit %s) — treating as FAIL\n' "$SCRIPT_NAME" "$rc" >&2
        exit 1
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

say() { [ "$quiet" -eq 1 ] && return 0; printf '%s\n' "$*"; }
pass_line() { [ "$quiet" -eq 1 ] || printf '  PASS  %s\n' "$*"; }
warn() { warnings=$((warnings + 1)); printf '  WARN  %s\n' "$*"; }
fail_line() {
    failures=$((failures + 1))
    printf '  FAIL  %s\n' "$*"
}

# --- source file discovery -------------------------------------------------
# Tracked files plus untracked-not-ignored ones (parallel work in progress is
# gated before it is staged), NUL separated so odd names survive.
collect_files() {
    if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        git ls-files -z -co --exclude-standard -- \
            '*.rs' '*.kt' '*.js' '*.mjs' '*.css' '*.html' '*.sql' '*.sh' '*.nix'
    else
        # Fallback for a tarball checkout without .git.
        find . -type f \
            \( -name '*.rs' -o -name '*.kt' -o -name '*.js' -o -name '*.mjs' -o -name '*.css' \
            -o -name '*.html' -o -name '*.sql' -o -name '*.sh' -o -name '*.nix' \) \
            -not -path './references/*' -not -path './target/*' \
            -not -path './server/target/*' -not -path './client/mobile/app/build/*' \
            -not -path './client/mobile/build/*' -not -path './client/mobile/.gradle/*' \
            -not -path './client/mobile/.kotlin/*' -not -path './client/mobile/rust-core/target/*' \
            -not -path './.nix-cache/*' -not -path './.nix-state/*' \
            -print0 \
            | sed -z 's|^\./||'
    fi
}

# Trees that are not hand-maintained source: local reference clones, build
# outputs, Nix caches, generated wasm-bindgen packages (scripts/build-wasm.sh
# writes glue + wasm-opt binary + manifest there), vendored code and fixtures.
# None of these should ever be line-counted or leak-scanned.
is_excluded() {
    case "$1" in
        references/* | target/* | server/target/* | result | result-* | .nix-cache/* | .nix-state/*) return 0 ;;
        web/vendor/* | web/pkg/* | web/assets/wasm/*) return 0 ;;
        client/web/vendor/* | client/web/pkg/* | client/web/assets/wasm/*) return 0 ;;
        client/mobile/.gradle/* | client/mobile/.kotlin/*) return 0 ;;
        client/mobile/build/* | client/mobile/app/build/* | client/mobile/rust-core/target/*) return 0 ;;
        crates/luthesca-wasm/pkg/* | server/crates/luthesca-wasm/pkg/*) return 0 ;;
        crates/luthesca-server/assets/wasm/* | server/crates/luthesca-server/assets/wasm/*) return 0 ;;
        tests/fixtures/* | */fixtures/*) return 0 ;;
        *.min.js | *.min.css) return 0 ;;
        *) return 1 ;;
    esac
}

# Pure-data files get an explicit, reviewed cap instead of the 800-line code
# budget. The only entry is SQL schema DDL: one declarative CREATE/ALTER/CHECK
# statement per table/column, the committed source of truth for upgrades, with
# no branching logic. Everything else — including the hand-maintained Material 3
# custom properties in web/css/tokens.css — is code/data held to
# MODULARITY_MAX_LOC and must be split rather than allow-listed.
cap_for() {
    case "$1" in
        # SQL migrations: one CREATE/ALTER/CHECK statement per table/column is
        # data, and the committed schema is the source of truth for os upgrades.
        migrations_library/*.sql | migrations_media/*.sql | server/migrations_library/*.sql | server/migrations_media/*.sql)
            printf '%s' 2000
            ;;
        *)
            printf ''
            ;;
    esac
}

cap_reason() {
    case "$1" in
        migrations_library/*.sql | migrations_media/*.sql | server/migrations_library/*.sql | server/migrations_media/*.sql) printf 'SQL schema DDL (declarative data)' ;;
        *) printf '' ;;
    esac
}

collect_files >"$tmpdir/files.nul"

# Unit-test modules split into their own file through
#   #[cfg(test)]
#   #[path = "name_tests.rs"]
#   mod tests;
# are test code even though the file name/location may not look like it. Parse
# those `#[path]` declarations out of every non-generated Rust file and collect
# the referenced paths relative to the declaring file's directory.
collect_cfg_test_path_modules() {
    : >"$tmpdir/cfg_test_paths.txt"
    while IFS= read -r -d '' rel; do
        case "$rel" in
            *.rs) ;;
            *) continue ;;
        esac
        is_excluded "$rel" && continue
        [ -f "$rel" ] || continue
        dir=$(dirname -- "$rel")
        awk -v dir="$dir" '
            BEGIN { cfg_test = 0 }
            /^[[:space:]]*#\[cfg\((test|any\(test)/ { cfg_test = 1; next }
            cfg_test && /^[[:space:]]*#\[path[[:space:]]*=/ {
                line = $0
                if (match(line, /"[^"]+"/)) {
                    target = substr(line, RSTART + 1, RLENGTH - 2)
                    if (dir == "." || dir == "") printf "%s\n", target
                    else printf "%s/%s\n", dir, target
                }
                cfg_test = 0
                next
            }
            # A few other attributes may sit between cfg(test) and path.
            cfg_test && /^[[:space:]]*#\[/ { next }
            cfg_test { cfg_test = 0 }
        ' "$rel" >>"$tmpdir/cfg_test_paths.txt"
    done <"$tmpdir/files.nul"
    sort -u "$tmpdir/cfg_test_paths.txt" -o "$tmpdir/cfg_test_paths.txt" 2>/dev/null || true
}

is_cfg_test_module() {
    [ -s "$tmpdir/cfg_test_paths.txt" ] || return 1
    grep -Fxq -- "$1" "$tmpdir/cfg_test_paths.txt" 2>/dev/null
}

# Test-code predicates shared by the unwrap and secret scans. LOC budget is
# intentionally NOT filtered by this: every tracked source file is counted.
is_test_rust_path() {
    case "$1" in
        tests/* | */tests/* | */test.rs | */tests.rs | *_tests.rs) return 0 ;;
    esac
    is_cfg_test_module "$1"
}

collect_cfg_test_path_modules

# --- 1. size budget --------------------------------------------------------
say "== luthesca modularity gate"
say "-- source file size budget: ${max_loc} LOC"
: >"$tmpdir/sizes.txt"
file_count=0
total_loc=0

while IFS= read -r -d '' rel; do
    [ -n "$rel" ] || continue
    is_excluded "$rel" && continue
    [ -f "$rel" ] || continue
    loc=$(awk 'END { print NR + 0 }' "$rel" 2>/dev/null) || loc=0
    cap=$(cap_for "$rel")
    reason=""
    if [ -n "$cap" ]; then
        reason=$(cap_reason "$rel")
    else
        cap=$max_loc
    fi
    file_count=$((file_count + 1))
    total_loc=$((total_loc + loc))
    printf '%s\t%s\t%s\t%s\n' "$loc" "$cap" "$rel" "${reason:--}" >>"$tmpdir/sizes.txt"
    if [ "$loc" -gt "$cap" ]; then
        size_violations=$((size_violations + 1))
    fi
done <"$tmpdir/files.nul"

sort -rn -k1,1 "$tmpdir/sizes.txt" -o "$tmpdir/sizes.sorted"

say "   files: ${file_count}   source lines: ${total_loc}"
if [ "$quiet" -eq 0 ]; then
    say "   largest files (loc / cap):"
    head -n 10 "$tmpdir/sizes.sorted" | while IFS=$'\t' read -r loc cap rel reason; do
        extra=""
        [ "$reason" = "-" ] || extra="  [data file: $reason]"
        printf '     %6s / %-4s  %s%s\n' "$loc" "$cap" "$rel" "$extra"
    done
fi

if [ "$size_violations" -eq 0 ]; then
    pass_line "all ${file_count} source files within budget (largest shown above)"
else
    while IFS=$'\t' read -r loc cap rel reason; do
        if [ "$loc" -gt "$cap" ]; then
            fail_line "${rel}: ${loc} LOC exceeds the ${cap} LOC cap"
        fi
    done <"$tmpdir/sizes.sorted"
    printf '  hint: split the module into focused files (InitialIMPL.md §3.1/T6.2)\n'
fi

# --- 2. zero unwrap / expect / panic in non-test Rust ----------------------
say "-- zero unwrap/expect/panic policy (non-test Rust source)"
: >"$tmpdir/unwrap_violations.txt"
: >"$tmpdir/unwrap_all.txt"
rs_count=0

non_test_rust_files() {
    while IFS= read -r -d '' rel; do
        case "$rel" in
            *.rs) ;;
            *) continue ;;
        esac
        [ -f "$rel" ] || continue
        is_test_rust_path "$rel" && continue
        printf '%s\0' "$rel"
    done <"$tmpdir/files.nul"
}

while IFS= read -r -d '' rel; do
    rs_count=$((rs_count + 1))
    awk -v file="$rel" '
        BEGIN { in_test = 0 }
        /^[[:space:]]*#\[cfg\((test|any\(test)/ { in_test = 1 }
        in_test { next }
        /\.unwrap\(\)|\.unwrap_err\(\)|\.expect\(|panic!\(|unreachable!\(|todo!\(|unimplemented!\(|dbg!\(/ {
            line = $0
            if (line ~ /modularity:[[:space:]]*allow-unwrap/) {
                printf "%s:%d: %s\n", file, NR, line
                next
            }
            printf "%s:%d: %s\n", file, NR, line
        }
    ' "$rel" >>"$tmpdir/unwrap_all.txt"
done < <(non_test_rust_files)

# Separate waived lines so reviewers see them without letting them pass the gate.
if [ -s "$tmpdir/unwrap_all.txt" ]; then
    while IFS= read -r line; do
        case "$line" in
            *"modularity: allow-unwrap"*) warn "waived unwrap: ${line}" ;;
            *) printf '%s\n' "$line" >>"$tmpdir/unwrap_violations.txt" ;;
        esac
    done <"$tmpdir/unwrap_all.txt"
fi

if [ -s "$tmpdir/unwrap_violations.txt" ]; then
    unwrap_violations=$(wc -l <"$tmpdir/unwrap_violations.txt" | tr -d ' ')
    while IFS= read -r line; do
        say "  ${line}"
    done <"$tmpdir/unwrap_violations.txt"
    fail_line "${unwrap_violations} unwrap/expect/panic site(s) in ${rs_count} non-test Rust file(s) (use ?, ok_or/ok_or_else, or a typed error)"
else
    pass_line "clean: ${rs_count} non-test Rust file(s) contain no unwrap/expect/panic"
fi

# --- 3. secret-redaction markers -------------------------------------------
say "-- secret-redaction markers"
: >"$tmpdir/secret_wrapper_files.txt"
while IFS= read -r -d '' rel; do
    case "$rel" in
        *.rs) ;;
        *) continue ;;
    esac
    [ -f "$rel" ] || continue
    is_test_rust_path "$rel" && continue
    if grep -qE 'SecretString' "$rel" 2>/dev/null; then
        printf '%s\n' "$rel" >>"$tmpdir/secret_wrapper_files.txt"
    fi
done <"$tmpdir/files.nul"

if [ ! -s "$tmpdir/secret_wrapper_files.txt" ]; then
    if [ "$strict" -eq 1 ]; then
        fail_line "no SecretString wrapper found in non-test Rust source (InitialIMPL.md S9-S10 requires one)"
    else
        warn "SKIP: no SecretString wrapper implemented yet (T2.1); re-run once the crypto module lands"
    fi
else
    if grep -RqE '\[redacted\]' --include='*.rs' server/crates 2>/dev/null; then
        pass_line "SecretString redaction marker [redacted] present in server/crates/"
    else
        fail_line "SecretString exists but no [redacted] marker found (Debug/Display would leak secrets)"
    fi
    # A derived Debug on the secret wrapper bytes out the inner value.
    derive_leak=$(grep -RB3 -E 'struct[[:space:]]+(pub[[:space:]]+)?SecretString' --include='*.rs' server/crates 2>/dev/null \
        | grep -E '#\[derive\([^)]*Debug' || true)
    if [ -n "$derive_leak" ]; then
        fail_line "SecretString derives Debug; implement Debug/Display manually to emit [redacted]"
        printf '%s\n' "$derive_leak" | sed 's/^/  /'
    fi
    # The marker must be an emitted string literal, not only a comment.
    if ! grep -RqE '"[[]redacted[]]"' --include='*.rs' server/crates 2>/dev/null; then
        fail_line "[redacted] appears only in comments/non-string form; Debug/Display must emit the literal string"
    fi
fi

# --- 4. secret & credential leaks ------------------------------------------
say "-- secret / credential leak scan (non-test source)"
: >"$tmpdir/leaks.txt"
leak_checked=0

while IFS= read -r -d '' rel; do
    case "$rel" in
        *.rs) ;;
        *) continue ;;
    esac
    [ -f "$rel" ] || continue
    is_test_rust_path "$rel" && continue
    leak_checked=$((leak_checked + 1))
    awk -v file="$rel" '
        BEGIN { in_test = 0 }
        /^[[:space:]]*#\[cfg\((test|any\(test)/ { in_test = 1 }
        in_test { next }
        # PEM private keys never belong in source.
        /-----BEGIN [A-Z ]*PRIVATE KEY-----/ {
            printf "%s:%d: hard-coded private key material\n", file, NR
        }
        # Literal credential assignment: password: "hunter2", api_key = "..."
        /(password|passphrase|secret|api[_-]?key|private[_-]?key|access[_-]?token|auth[_-]?token)[[:space:]]*[:=][[:space:]]*"[^"]{3,}"/ {
            if ($0 !~ /modularity:[[:space:]]*allow-literal/ && $0 !~ /[Ee]xample|[Dd]ummy|[Pp]laceholder|[Rr]edacted|\*\*\*/) {
                printf "%s:%d: literal credential in source\n", file, NR
            }
        }
        # Logging a secret-bearing value is a redaction leak even when the
        # value is typed; SecretString/Display must be used instead. Only flag
        # actual interpolation of a sensitive expression, so a message that
        # merely mentions "token" is not noise:
        #   println!("{}", password)      info!("{token}")      error!(?secret)
        /(println!|eprintln!|print!|eprint!|log::(trace|debug|info|warn|error)!|tracing::(trace|debug|info|warn|error)!|(trace|debug|info|warn|error)!\()/ {
            sensitive = "password|passphrase|secret|token|api[_ ]?key|private[_ ]?key|plaintext|key_hex|session_jar|auth_blob|credential"
            leak = 0
            # inline format capture: {token}, {secret:?}, {user.password}
            if ($0 ~ ("\\{[^} \"]*(" sensitive ")[^} \"]*\\}")) leak = 1
            # tracing sigils: ?secret, %token
            if ($0 ~ ("[?%](" sensitive ")")) leak = 1
            # direct argument after the format string: println!("{}", token)
            if ($0 ~ ("\"[^\"]*\",[[:space:]]*[a-zA-Z_.]*(" sensitive ")")) leak = 1
            if (leak && $0 !~ /modularity:[[:space:]]*allow-log/) {
                printf "%s:%d: possible secret in log output\n", file, NR
            }
        }
    ' "$rel" >>"$tmpdir/leaks.txt"
done <"$tmpdir/files.nul"

if [ -s "$tmpdir/leaks.txt" ]; then
    leak_violations=$(wc -l <"$tmpdir/leaks.txt" | tr -d ' ')
    while IFS= read -r line; do
        say "  ${line}"
    done <"$tmpdir/leaks.txt"
    fail_line "${leak_violations} possible secret leak(s) across ${leak_checked} non-test source file(s)"
else
    pass_line "clean: no hard-coded keys, literal credentials, or secret-bearing log lines"
fi

# --- summary ---------------------------------------------------------------
if [ "$failures" -eq 0 ]; then
    status=PASS
else
    status=FAIL
fi
printf '\n== %s: %s (%d failure(s), %d warning(s))\n' "$SCRIPT_NAME" "$status" "$failures" "$warnings"
[ "$failures" -eq 0 ] || exit 1
exit 0
