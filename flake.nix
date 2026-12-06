{
  description = "Luthesca — lightweight, multi-account, Linux-only self-hosted library and reader (mangas, novels, books)";

  # Pinned to the nixos-unstable revision the reference projects
  # (musika / ao3instance) lock. Its rustc (1.98.1) supports edition 2024 and
  # ships the wasm32-unknown-unknown std, so the WASM pipeline needs no extra
  # rust-overlay input.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/151fa4e8ddfdd8dd25d945ad94ed54a13de9f6e4";

  outputs =
    { self, nixpkgs }:
    let
      # Luthesca targets Linux only (InitialIMPL.md §0.1); Windows/macOS are
      # not supported and the server crate hard-fails on other OSes.
      system = "x86_64-linux";
      lib = nixpkgs.lib;

      pkgs = import nixpkgs {
        inherit system;
        config = {
          # `unrar` is the only nixpkgs package shipping libunrar.so + dll.hpp
          # (the blueprint's `libunrar`, used for RAR/CBR scanning). It carries
          # the unfree RARLab redistributable licence, so allow exactly that
          # package by name and nothing else.
          allowUnfreePredicate = pkg: lib.getName pkg == "unrar";
        };
      };

      # Packaging source allowlist: only what the build reads reaches the store
      # copy. `references/` (local read-only clones), `target/`, the Nix caches
      # and editor leftovers must never leak in. Same `cleanSourceWith` shape
      # as references/ao3instance/flake.nix (admit whole trees, not just roots).
      allowFiles = [
        "Cargo.toml"
        "Cargo.lock"
        "clippy.toml"
        "flake.nix"
        "env.yaml.example"
      ];
      allowTrees = [
        "crates"
        "nix"
        "migrations_library"
        "migrations_media"
        "web"
        "scripts"
        "tests"
      ];
      underTree =
        rel:
        builtins.any (tree: rel == tree || lib.hasPrefix (tree + "/") rel) allowTrees;
      src = lib.cleanSourceWith {
        src = ./.;
        filter =
          path: type:
          let
            rel = lib.removePrefix (toString ./. + "/") (toString path);
          in
          (type == "directory" && underTree rel)
          || (type == "regular" && (builtins.elem rel allowFiles || underTree rel));
      };

      # Native build inputs shared by the package and the dev shell. clang and
      # libclang back bindgen for the C/C++ format libraries (MuPDF, DjVuLibre,
      # libunrar); pkg-config discovers the rest.
      nativeBuildInputs = with pkgs; [
        pkg-config
        llvmPackages.clang
        llvmPackages.libclang
        # wasm32-unknown-unknown linking: the pinned rustc ships no bundled
        # rust-lld, so the LLVM linker (wasm-ld/lld) must be on PATH.
        llvmPackages.lld
      ];
      # Runtime/build inputs of the future server: OpenSSL (AES-256-GCM +
      # scrypt), SQLite (SQLx), MuPDF/DjVuLibre (book rendering), libunrar
      # (RAR archives).
      buildInputs = with pkgs; [
        openssl
        sqlite
        mupdf
        djvulibre
        unrar
        # `mupdf` bindings link/render through fontconfig + freetype.
        fontconfig
        freetype
        harfbuzz
      ];
      libclangPath = "${pkgs.llvmPackages.libclang.lib}/lib";

      # The single self-contained server binary. The web assets are embedded by
      # a later task; tests run in the dev shell / CI, not in the Nix build
      # (same split as the reference flakes).
      luthesca-server = pkgs.rustPlatform.buildRustPackage {
        pname = "luthesca-server";
        version = (lib.importTOML ./crates/luthesca-server/Cargo.toml).package.version;

        inherit src;

        cargoLock.lockFile = ./Cargo.lock;

        # Host package builds only the server; the theme/wasm crates belong to
        # the wasm32 frontend pipeline, not to the server derivation.
        buildAndTestSubdir = "crates/luthesca-server";

        inherit nativeBuildInputs buildInputs;

        LIBCLANG_PATH = libclangPath;

        doCheck = false;

        meta = {
          description = "Luthesca server (Linux-only self-hosted library and reader)";
          mainProgram = "luthesca-server";
        };
      };
    in
    {
      packages.${system} = {
        default = luthesca-server;
        inherit luthesca-server;
      };

      devShells.${system}.default = pkgs.mkShell {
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
            # -> wasm-opt -Oz.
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
          ]);
        inherit buildInputs;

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
        '';
      };
    };
}
