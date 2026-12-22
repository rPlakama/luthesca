#!/usr/bin/env bash
# Luthesca — sign the Nix-built unsigned Android release APK (W3-X1).
#
# The Nix release package (`nix build .#mobile-release`) is deliberately
# UNSIGNED: keystore material and passwords must never enter the world-readable
# Nix store, and release artifacts must not fall back to the public debug key.
# This script signs an unsigned APK outside the sandbox with the operator
# keystore supplied through the same environment variables the Gradle release
# build reads (`client/mobile/app/build.gradle.kts`):
#
#   LUTHESCA_RELEASE_STORE_FILE      path to the keystore (.jks/.keystore)
#   LUTHESCA_RELEASE_STORE_PASSWORD  keystore password
#   LUTHESCA_RELEASE_KEY_ALIAS       signing key alias
#   LUTHESCA_RELEASE_KEY_PASSWORD    key password (defaults to the store password)
#
# Tooling comes from the pinned Android SDK build-tools (zipalign + apksigner)
# and the Nix dev-shell JDK. Run inside `nix develop` (or set ANDROID_HOME and
# JAVA_HOME). Passwords are passed to apksigner through `env:` references so
# they never appear in the process argument list.
#
# Usage:
#   scripts/sign-mobile-release.sh <unsigned.apk> [output.apk]
#
# With no output path, `<dir>/<name>-signed.apk` is written next to the input
# (a trailing `-unsigned` in the file name is replaced by `-signed`). The
# signature is verified with `apksigner verify` before the script succeeds.
#
# Exit status: 0 = signed and verified, 1 = failure.

set -euo pipefail
export LC_ALL=C

readonly SCRIPT_NAME="sign-mobile-release"

usage() {
    cat <<'EOF'
Usage: scripts/sign-mobile-release.sh <unsigned.apk> [output.apk]

Signs a Nix-built unsigned release APK with the operator keystore from the
LUTHESCA_RELEASE_* environment variables (see the script header).

Environment:
  LUTHESCA_RELEASE_STORE_FILE      keystore path (required)
  LUTHESCA_RELEASE_STORE_PASSWORD  keystore password (required)
  LUTHESCA_RELEASE_KEY_ALIAS       signing key alias (required)
  LUTHESCA_RELEASE_KEY_PASSWORD    key password (defaults to store password)
  ANDROID_HOME                     Android SDK root (defaults to $ANDROID_SDK_ROOT)
  JAVA_HOME                        JDK 17 home (java must be on PATH)

Exit status: 0 signed and verified, 1 failure.
EOF
}

fail() {
    printf '%s: %s\n' "$SCRIPT_NAME" "$*" >&2
    exit 1
}

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    usage >&2
    exit 1
fi
case "$1" in
    -h | --help)
        usage
        exit 0
        ;;
esac

in_apk=$1
out_apk=${2:-}
[ -f "$in_apk" ] || fail "input APK not found: $in_apk"

[ -n "${LUTHESCA_RELEASE_STORE_FILE:-}" ] || fail "LUTHESCA_RELEASE_STORE_FILE is not set"
[ -n "${LUTHESCA_RELEASE_STORE_PASSWORD:-}" ] || fail "LUTHESCA_RELEASE_STORE_PASSWORD is not set"
[ -n "${LUTHESCA_RELEASE_KEY_ALIAS:-}" ] || fail "LUTHESCA_RELEASE_KEY_ALIAS is not set"
[ -f "$LUTHESCA_RELEASE_STORE_FILE" ] || fail "keystore not found: $LUTHESCA_RELEASE_STORE_FILE"

# Key password defaults to the store password (the common single-password
# keystore layout); export it so apksigner's `env:` reference can read it.
if [ -z "${LUTHESCA_RELEASE_KEY_PASSWORD:-}" ]; then
    LUTHESCA_RELEASE_KEY_PASSWORD=$LUTHESCA_RELEASE_STORE_PASSWORD
fi
export LUTHESCA_RELEASE_KEY_PASSWORD

if [ -z "${ANDROID_HOME:-}" ] && [ -n "${ANDROID_SDK_ROOT:-}" ]; then
    ANDROID_HOME=$ANDROID_SDK_ROOT
fi

# Locate a build-tools binary (newest installed version wins), falling back to
# PATH so a host SDK/tool installation also works.
find_sdk_tool() {
    tool=$1
    if [ -n "${ANDROID_HOME:-}" ] && [ -d "$ANDROID_HOME/build-tools" ]; then
        for d in "$ANDROID_HOME"/build-tools/*/; do
            if [ -x "${d}${tool}" ]; then
                printf '%s\n' "${d}${tool}"
            fi
        done | sort -V | tail -n 1
    fi
    command -v "$tool" 2>/dev/null || true
}

apksigner=$(find_sdk_tool apksigner | tail -n 1)
[ -n "$apksigner" ] || fail "apksigner not found: set ANDROID_HOME (or ANDROID_SDK_ROOT) to an Android SDK with build-tools, or run inside nix develop"
zipalign=$(find_sdk_tool zipalign | tail -n 1)

if [ -z "$out_apk" ]; then
    dir=$(dirname -- "$in_apk")
    base=$(basename -- "$in_apk" .apk)
    base=${base%-unsigned}
    out_apk="$dir/${base}-signed.apk"
fi
[ "$out_apk" != "$in_apk" ] || fail "output APK must differ from the input APK"
mkdir -p "$(dirname -- "$out_apk")"

tmpdir=$(mktemp -d "${TMPDIR:-/tmp}/luthesca-sign.XXXXXX")
cleanup() {
    rc=$?
    trap - EXIT INT TERM
    if [ -n "${tmpdir:-}" ]; then
        rm -rf "$tmpdir" || true
    fi
    if [ "$rc" -ne 0 ] && [ "$rc" -ne 1 ]; then
        printf '%s: internal error (exit %s) - treating as FAIL\n' "$SCRIPT_NAME" "$rc" >&2
        exit 1
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# 1. Align (apksigner preserves alignment; zipalign -p also page-aligns native
#    libraries, required for Android 15+ 16 KB page support).
aligned="$tmpdir/aligned.apk"
if [ -n "$zipalign" ]; then
    "$zipalign" -f -p 4 "$in_apk" "$aligned"
else
    cp -f "$in_apk" "$aligned"
fi

# 2. Sign with the operator keystore. `--v4-signing-enabled` is left at its
#    default; v1/v2/v3 are enabled by default for minSdk 26.
signed="$tmpdir/signed.apk"
"$apksigner" sign \
    --ks "$LUTHESCA_RELEASE_STORE_FILE" \
    --ks-pass "env:LUTHESCA_RELEASE_STORE_PASSWORD" \
    --ks-key-alias "$LUTHESCA_RELEASE_KEY_ALIAS" \
    --key-pass "env:LUTHESCA_RELEASE_KEY_PASSWORD" \
    --out "$signed" \
    "$aligned"

# 3. Verify before publishing anything: apksigner fails on a bad signature or a
#    mismatched keystore/key alias.
printf -- '-> verifying signature of %s\n' "$out_apk"
if ! "$apksigner" verify --verbose --print-certs "$signed"; then
    fail "apksigner verify failed for $in_apk"
fi

mv -f "$signed" "$out_apk"
printf 'Signed: %s\n' "$out_apk"
