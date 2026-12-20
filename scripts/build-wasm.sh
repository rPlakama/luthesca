#!/usr/bin/env bash
# Zero-bundler WASM pipeline (InitialIMPL.md §A.1.7, T4.1).
#
#   cargo build --target wasm32-unknown-unknown --release
#     -> wasm-bindgen --target web --no-typescript
#     -> wasm-opt -Oz
#     -> gzip size gate (< 350 KiB) + content hashes
#
# Produces the static ES-module package embedded by `luthesca-server`
# (`server/crates/luthesca-server/src/server/assets.rs`):
#
#   server/crates/luthesca-wasm/pkg/luthesca_wasm.js        ES module glue
#   server/crates/luthesca-wasm/pkg/luthesca_wasm_bg.wasm   optimized wasm binary
#   server/crates/luthesca-wasm/pkg/manifest.json           deterministic hashes/sizes
#
# The script is reproducible: no timestamps are written, outputs are gzipped
# with `-n`, and `opt-level=z` + the workspace `release` profile (fat LTO,
# 1 codegen unit) are forced so the bundle stays inside the size gate.
#
# Usage:
#   nix develop -c scripts/build-wasm.sh
#   scripts/build-wasm.sh                 # any environment with the tools
#
# Toolchain requirements (all pinned by flake.nix): cargo/rustc with the
# wasm32-unknown-unknown std, wasm-bindgen CLI matching the crate pin
# (=0.2.127), binaryen's wasm-opt and a linker (`wasm-ld`/`lld`).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE="$ROOT/server"
PKG_DIR="${WASM_PKG_DIR:-$WORKSPACE/crates/luthesca-wasm/pkg}"
TARGET_DIR="${CARGO_TARGET_DIR:-$WORKSPACE/target}"
TARGET="wasm32-unknown-unknown"
PROFILE="release"
CRATE="luthesca-wasm"
WASM_NAME="luthesca_wasm"
SIZE_LIMIT=$((350 * 1024)) # §A.1.7: luthesca_wasm_bg.wasm < 350 KiB gzipped
EXPECTED_WASM_BINDGEN="0.2.127"

log() { printf 'build-wasm: %s\n' "$*" >&2; }
fail() {
  printf 'build-wasm: error: %s\n' "$*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || fail "$2"
}

# --- Toolchain checks -------------------------------------------------------
need cargo "cargo not found (run inside 'nix develop')"
need rustc "rustc not found (run inside 'nix develop')"
need wasm-bindgen "wasm-bindgen CLI not found (nix develop provides wasm-bindgen-cli)"
need wasm-opt "wasm-opt not found (nix develop provides binaryen)"
need gzip "gzip not found"
need sha256sum "sha256sum not found"

if ! rustc --print target-list | grep -qx "$TARGET"; then
  fail "rustc has no $TARGET target (the pinned devShell includes its std)"
fi
if ! command -v wasm-ld >/dev/null 2>&1 && ! command -v lld >/dev/null 2>&1; then
  fail "wasm linker not found: rustc needs 'wasm-ld'/'lld' to link $TARGET.
       nixpkgs rustc does not ship the vendored rust-lld; add
       'llvmPackages.lld' to the devShell nativeBuildInputs (flake.nix),
       or install lld system-wide. On this checkout the pinned package was
       verified at 'nix build ...#llvmPackages.lld'."
fi

ACTUAL_BINDGEN="$(wasm-bindgen --version | awk '{print $2}')"
if [[ "$ACTUAL_BINDGEN" != "$EXPECTED_WASM_BINDGEN" ]]; then
  fail "wasm-bindgen CLI $ACTUAL_BINDGEN does not match the crate pin
       =$EXPECTED_WASM_BINDGEN (Cargo.toml); the CLI rejects artifacts built
       by a different bindgen schema"
fi
WASM_OPT_VERSION="$(wasm-opt --version | awk '{print $3}')"

log "root=$ROOT"
log "cargo=$(cargo --version)"
log "rustc=$(rustc --version)"
log "wasm-bindgen=$ACTUAL_BINDGEN wasm-opt=$WASM_OPT_VERSION"
log "profile=$PROFILE target=$TARGET opt-level=z"

# --- Build the cdylib -------------------------------------------------------
# `opt-level=z` shrinks the theme engine noticeably; the workspace `release`
# profile still applies fat LTO + codegen-units=1.
CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-z}" \
  cargo build --manifest-path "$WORKSPACE/Cargo.toml" -p "$CRATE" --target "$TARGET" --release --quiet

RAW_WASM="$TARGET_DIR/$TARGET/$PROFILE/$WASM_NAME.wasm"
[[ -f "$RAW_WASM" ]] || fail "cargo did not produce $RAW_WASM"

# --- wasm-bindgen + wasm-opt ------------------------------------------------
rm -rf "$PKG_DIR"
mkdir -p "$PKG_DIR"
wasm-bindgen \
  --target web \
  --no-typescript \
  --out-dir "$PKG_DIR" \
  --out-name "$WASM_NAME" \
  "$RAW_WASM"

WASM_FILE="$PKG_DIR/${WASM_NAME}_bg.wasm"
JS_FILE="$PKG_DIR/${WASM_NAME}.js"
[[ -f "$WASM_FILE" ]] || fail "wasm-bindgen did not produce $WASM_FILE"
[[ -f "$JS_FILE" ]] || fail "wasm-bindgen did not produce $JS_FILE"

# Binaryen needs the post-MVP features rustc emits for wasm32 by default
# (reference-types, bulk-memory, multivalue, sign-ext, …).
WASM_OPT_FLAGS=(
  -Oz
  --strip-debug
  --strip-dwarf
  --strip-producers
  --enable-reference-types
  --enable-bulk-memory
  --enable-multivalue
  --enable-sign-ext
  --enable-nontrapping-float-to-int
  --enable-mutable-globals
)
OPT_TMP="$PKG_DIR/.${WASM_NAME}_bg.wasm.opt"
wasm-opt "${WASM_OPT_FLAGS[@]}" -o "$OPT_TMP" "$WASM_FILE"
mv "$OPT_TMP" "$WASM_FILE"

# --- Size gate + hashes -----------------------------------------------------
RAW_BYTES="$(wc -c <"$WASM_FILE" | tr -d ' ')"
GZIP_BYTES="$(gzip -9 -n -c "$WASM_FILE" | wc -c | tr -d ' ')"
WASM_SHA256="$(sha256sum "$WASM_FILE" | awk '{print $1}')"
JS_BYTES="$(wc -c <"$JS_FILE" | tr -d ' ')"
JS_SHA256="$(sha256sum "$JS_FILE" | awk '{print $1}')"

if ((GZIP_BYTES >= SIZE_LIMIT)); then
  fail "gzipped wasm is $GZIP_BYTES bytes >= the $SIZE_LIMIT-byte (350 KiB) gate"
fi

PERMILLE=$((GZIP_BYTES * 1000 / SIZE_LIMIT))
printf -v PCT '%d.%d' $((PERMILLE / 10)) $((PERMILLE % 10))

# Deterministic manifest (sorted keys, no timestamps): the server embedder and
# CI read this instead of guessing hashes from filenames.
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$WORKSPACE/crates/$CRATE/Cargo.toml" | head -n1)"
MANIFEST="$PKG_DIR/manifest.json"
{
  printf '{\n'
  printf '  "crate": "%s",\n' "$CRATE"
  printf '  "version": "%s",\n' "$VERSION"
  printf '  "target": "%s",\n' "$TARGET"
  printf '  "profile": "%s",\n' "$PROFILE"
  printf '  "opt_level": "z",\n'
  printf '  "wasm_bindgen": "%s",\n' "$ACTUAL_BINDGEN"
  printf '  "wasm_opt": "%s",\n' "$WASM_OPT_VERSION"
  printf '  "size_gate_bytes": %d,\n' "$SIZE_LIMIT"
  printf '  "files": [\n'
  printf '    {"path": "%s.js", "bytes": %s, "sha256": "%s"},\n' "$WASM_NAME" "$JS_BYTES" "$JS_SHA256"
  printf '    {"path": "%s_bg.wasm", "bytes": %s, "gzip_bytes": %s, "sha256": "%s"}\n' \
    "$WASM_NAME" "$RAW_BYTES" "$GZIP_BYTES" "$WASM_SHA256"
  printf '  ]\n'
  printf '}\n'
} >"$MANIFEST"

log "wasm raw:  $RAW_BYTES bytes"
log "wasm gzip: $GZIP_BYTES bytes (${PCT}% of the $SIZE_LIMIT-byte / 350 KiB gate) — PASS"
log "wasm sha256: $WASM_SHA256"
log "js sha256:   $JS_SHA256"
log "pkg dir: $PKG_DIR"

# Stable machine-readable lines for `scripts/check-*.sh` and CI logs.
printf 'WASM_RAW_BYTES=%s\n' "$RAW_BYTES"
printf 'WASM_GZIP_BYTES=%s\n' "$GZIP_BYTES"
printf 'WASM_SHA256=%s\n' "$WASM_SHA256"
printf 'WASM_JS_SHA256=%s\n' "$JS_SHA256"
printf 'PKG_DIR=%s\n' "$PKG_DIR"
