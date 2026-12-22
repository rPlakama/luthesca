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
          allowUnfreePredicate =
            pkg:
            builtins.match "(unrar|android.*|platform.*|build-tools.*|cmdline-tools.*|sources.*|emulator.*|tools.*)"
              (lib.getName pkg) != null;
          # The Android SDK packages are distributed under Google's SDK licence.
          android_sdk.accept_license = true;
        };
      };

      # Packaging source allowlist (keep server inputs free of local clones,
      # build outputs, Nix caches and editor leftovers).
      src = import ./server/nix/source.nix { root = ./.; inherit lib; };

      # Android client package + SDK/toolchain shared with the dev shell.
      mobileNix = import ./client/mobile/package.nix { inherit pkgs lib; };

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
      # Runtime/build inputs of the server: OpenSSL (AES-256-GCM + scrypt),
      # SQLite (SQLx), MuPDF/DjVuLibre (book rendering), libunrar (RAR archives).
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
        # Optional `webview-auth` feature (`ao3-auth-webview` helper).
        webkitgtk_4_1
        gtk3
        libsoup_3
      ];
      libclangPath = "${pkgs.llvmPackages.libclang.lib}/lib";

      # ---------------------------------------------------------------------
      # WASM client package (T4.1)
      # ---------------------------------------------------------------------
      # `server/crates/luthesca-server/build.rs` embeds the zero-bundler web
      # client at compile time. `client/web/` comes straight from `src`, but
      # the wasm-bindgen
      # package is a build artifact (`scripts/build-wasm.sh`), so it is built
      # here with the exact tools pinned by the dev shell: nixpkgs rustc
      # (wasm32-unknown-unknown std), wasm-bindgen-cli 0.2.127 (matches the
      # `=0.2.127` crate pin and Cargo.lock) and binaryen's wasm-opt.
      #
      # Reusing the script keeps one source of truth for the pipeline (opt-level
      # z, wasm-opt flag set, the 350 KiB gzipped size gate and the
      # deterministic manifest.json the embedded client serves).
      wasmAssets = pkgs.rustPlatform.buildRustPackage {
        pname = "luthesca-wasm-assets";
        version = (lib.importTOML ./server/Cargo.toml).workspace.package.version;

        inherit src;
        cargoLock.lockFile = ./server/Cargo.lock;
        # The Cargo workspace moved under `server/` in the monorepo layout.
        cargoRoot = "server";

        nativeBuildInputs =
          (with pkgs; [
            wasm-bindgen-cli # must match the luthesca-wasm `wasm-bindgen = "=0.2.127"` pin
            binaryen # wasm-opt -Oz
            llvmPackages.lld # wasm-ld for rustc's wasm32 target
          ])
          ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.gzip ];

        # The script itself runs `cargo build -p luthesca-wasm --target
        # wasm32-unknown-unknown`, then wasm-bindgen + wasm-opt, then writes the
        # size/manifest report. Keep its outputs flat in $out: build.rs expects
        # a wasm-bindgen --out-dir layout directly under LUTHESCA_WASM_PKG_DIR.
        doCheck = false;
        buildPhase = ''
          runHook preBuild
          export WASM_PKG_DIR="$PWD/wasm-pkg"
          export CARGO_TARGET_DIR="$PWD/target"
          bash scripts/build-wasm.sh
          runHook postBuild
        '';
        installPhase = ''
          runHook preInstall
          mkdir -p "$out"
          cp -r "$PWD/wasm-pkg/." "$out/"
          runHook postInstall
        '';

        meta = {
          description = "luthesca-wasm wasm-bindgen package embedded by luthesca-server (T4.1)";
        };
      };

      # ---------------------------------------------------------------------
      # Server package (T4.1 embed + T6.1 packaging)
      # ---------------------------------------------------------------------
      # One self-contained binary: the `web/` shell and the wasm-bindgen package
      # are embedded by build.rs through the T4.1 env contract:
      #   LUTHESCA_WEB_DIR       directory whose contents are served at "/"
      #   LUTHESCA_WASM_PKG_DIR  wasm-bindgen --out-dir contents served at "/wasm/"
      # Absolute store paths keep the build independent of the unpacked tree.
      luthesca-server = pkgs.rustPlatform.buildRustPackage {
        pname = "luthesca-server";
        version = (lib.importTOML ./server/Cargo.toml).workspace.package.version;

        inherit src;

        cargoLock.lockFile = ./server/Cargo.lock;
        # The Cargo workspace moved under `server/` in the monorepo layout.
        cargoRoot = "server";

        # Host package builds only the server; the theme/wasm crates belong to
        # the wasm32 frontend pipeline, not to the server derivation.
        buildAndTestSubdir = "server/crates/luthesca-server";

        inherit nativeBuildInputs buildInputs;

        LIBCLANG_PATH = libclangPath;

        # T4.1 embedded-asset contract (server/crates/luthesca-server/build.rs).
        LUTHESCA_WEB_DIR = "${src}/client/web";
        LUTHESCA_WASM_PKG_DIR = "${wasmAssets}";
        LUTHESCA_GIT_REV = self.shortRev or self.dirtyShortRev or "dev";

        # Tests run in the dev shell / CI / the NixOS VM check, not in the
        # package build (same split as the reference flakes).
        doCheck = false;

        meta = {
          description = "Luthesca server (Linux-only self-hosted library and reader)";
          mainProgram = "luthesca-server";
        };
      };

      # ---------------------------------------------------------------------
      # Module evaluation + flake checks
      # ---------------------------------------------------------------------
      # The NixOS module is the single source of truth for both the VM tests
      # and the fast module contract checks. `nixosModules.default` and the
      # checks all share this binding so they can never drift apart.
      module = import ./server/nix/module.nix { inherit self; };

      # Evaluate the NixOS module without building a full system (fast, pure):
      # `nix flake check` uses this for the module contract checks.
      evalModule =
        extra:
        (lib.nixosSystem {
          modules = [
            module
            {
              nixpkgs.hostPlatform = system;
              services.luthesca = extra;
            }
          ];
        }).config;

      # Check suites live in server/nix/ so this file stays a compact
      # composition root (modularity gate: < 800 LOC):
      #   checks-module.nix           module hardening/env.yaml/imperative/library contracts
      #   checks-vm.nix               real NixOS VM boot + HTTP + WAL truncation checks
      #   checks-settings-syntax.nix  eval-time `settings` key validation
      checks = import ./server/nix/checks-module.nix { inherit pkgs lib evalModule; };

    in
    {
      packages.${system} = {
        default = luthesca-server;
        server = luthesca-server;
        inherit (mobileNix) mobile mobile-release;
        inherit luthesca-server wasmAssets;
      };

      apps.${system} = {
        publish-mobile = {
          type = "app";
          program = "${
            mobileNix.mkPublishApp {
              name = "publish-mobile";
              pkg = mobileNix.mobile;
              apkInName = "luthesca-mobile.apk";
              variant = "debug";
            }
          }/bin/publish-mobile";
        };
        publish-mobile-release = {
          type = "app";
          program = "${
            mobileNix.mkPublishApp {
              name = "publish-mobile-release";
              pkg = mobileNix.mobile-release;
              apkInName = "luthesca-mobile-release-unsigned.apk";
              variant = "release";
              signRelease = true;
            }
          }/bin/publish-mobile-release";
        };
      };

      nixosModules.default = module;

      checks.${system} =
        checks
        // (import ./server/nix/checks-vm.nix { inherit pkgs module; })
        // (import ./server/nix/checks-settings-syntax.nix { inherit pkgs lib evalModule; });

      devShells.${system}.default = import ./server/nix/devshell.nix {
        inherit pkgs mobileNix nativeBuildInputs buildInputs libclangPath;
      };
    };
}
