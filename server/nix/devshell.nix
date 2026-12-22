# Developer shell for the Luthesca monorepo (imported by flake.nix).
#
# Extracted from flake.nix so the flake root stays a compact composition root
# (modularity gate: < 800 LOC). Every toolchain is pinned by the flake's
# nixpkgs input; the Android SDK/toolchain comes from client/mobile/package.nix
# so the SDK version is defined once for the shell and the APK packages.
{
  pkgs,
  mobileNix,
  nativeBuildInputs,
  buildInputs,
  libclangPath,
}:
pkgs.mkShell {
  nativeBuildInputs =
    nativeBuildInputs
    ++ (with pkgs; [
      # Rust toolchain: edition 2024 and the wasm32-unknown-unknown std.
      rustc
      cargo
      clippy
      rustfmt
      rust-analyzer
      # Zero-bundler WASM pipeline (§A.1.7): cargo build -> wasm-bindgen
      # -> wasm-opt -Oz. `llvmPackages.lld` (wasm-ld) reaches the shell through
      # nativeBuildInputs, so scripts/build-wasm.sh can link the wasm target.
      wasm-bindgen-cli
      binaryen # provides wasm-opt
      fd # library scanner
      git # shellHook repo-root detection
      # Headless-browser gates (T4.2/T4.3/T5.x/T6.2): Chromium driven over
      # CDP by the Node.js WebSocket client, plus small shell helpers.
      chromium
      nodejs
      curl
      jq
      python3
    ])
    ++ mobileNix.devShellInputs;
  inherit buildInputs;

  ANDROID_HOME = mobileNix.androidHome;
  ANDROID_SDK_ROOT = mobileNix.androidHome;
  JAVA_HOME = "${pkgs.jdk17}";

  LIBCLANG_PATH = libclangPath;
  RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
  SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
  CHROME_BIN = "${pkgs.chromium}/bin/chromium";

  shellHook = ''
    # Keep cargo's registry/cache inside the project so sandboxed runs and
    # read-only $HOME environments work. Both directories are gitignored.
    repo_root="$(git rev-parse --show-toplevel 2>/dev/null || printf '%s' "$PWD")"
    export CARGO_HOME="$repo_root/.nix-state/cargo"
    mkdir -p "$CARGO_HOME"
    echo "luthesca dev shell: $(rustc --version), $(cargo --version)"
    echo "wasm32-unknown-unknown std: $(rustc --print target-list | grep -cx wasm32-unknown-unknown) target(s)"
    # scripts/build-wasm.sh links the wasm32 target through the LLVM linker
    # (nixpkgs rustc ships no bundled rust-lld). Fail loudly at shell start
    # rather than in the middle of a WASM build if the linker disappears.
    if ! command -v wasm-ld >/dev/null 2>&1 && ! command -v lld >/dev/null 2>&1; then
      echo "luthesca dev shell: WARNING: wasm-ld/lld not on PATH; scripts/build-wasm.sh cannot link wasm32" >&2
    fi
  '';
}
