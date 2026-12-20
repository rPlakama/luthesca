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
      # Module / VM check helpers
      # ---------------------------------------------------------------------
      # Evaluate the NixOS module without building a full system (fast, pure):
      # `nix flake check` uses this for the module contract checks.
      evalModule =
        extra:
        (lib.nixosSystem {
          modules = [
            self.nixosModules.default
            {
              nixpkgs.hostPlatform = system;
              services.luthesca = extra;
            }
          ];
        }).config;

      flatten = value: if builtins.isList value then lib.concatStringsSep " " (map toString value) else toString value;

      # A synthetic, immutable library root for the VM check: a store path is
      # readable from inside the VM (the generated env.yaml references it, so it
      # is part of the system closure) and needs no fixture staging.
      testLibrary = pkgs.runCommand "luthesca-test-library" { } ''
        mkdir -p "$out/manga"
        printf '%s\n' '{"series":"Synthetic VM Fixture","volume":1}' > "$out/manga/comic-info.json"
        printf 'synthetic fixture, not a real manga page\n' > "$out/manga/README.txt"
      '';

      # Shared VM node: dedicated user, temp state/cache dirs, synthetic root.
      vmNode = {
        imports = [ self.nixosModules.default ];
        services.luthesca = {
          enable = true;
          dataDir = "/var/lib/luthesca-test";
          cacheDir = "/var/cache/luthesca-test";
          libraryRoots = [ "${testLibrary}/manga" ];
          libraryMediaType = "manga";
        };
        # curl is the HTTP probe; jq documents the API bodies in failure logs.
        environment.systemPackages = [
          pkgs.curl
          pkgs.jq
        ];
        virtualisation.memorySize = 1536;
      };

      # Shutdown assertions shared by both VM checks (§A.1.4): after
      # `systemctl stop` the final `wal_checkpoint(TRUNCATE)` must leave both
      # -wal files at 0 bytes and the unit must exit 0 with Result=success.
      vmShutdownAsserts = ''
        machine.succeed("systemctl stop luthesca.service")
        machine.succeed("test ! -s /var/lib/luthesca-test/library.db-wal")
        machine.succeed("test ! -s /var/lib/luthesca-test/media.db-wal")
        machine.succeed("systemctl show luthesca.service -p Result --value | grep -qx success")
        machine.succeed("systemctl show luthesca.service -p ExecMainStatus --value | grep -qx 0")
      '';

      # The spec gate (T6.1): boot, /health, embedded UI, then clean stop with
      # WAL truncation. Requires the HTTP listener (main.rs wiring, integration
      # agent); it is the real review gate.
      vmHttpTestScript = ''
        start_all()
        machine.wait_for_unit("luthesca.service")
        # Fetch to files instead of piping into `grep -q`: grep exits as soon as
        # it matches, which can kill curl with SIGPIPE on a larger body
        # ("Failed writing body", exit 23) and make the probe flaky.
        machine.wait_until_succeeds(
            "curl -fsS http://127.0.0.1:8088/health -o /tmp/health.txt && grep -qx ok /tmp/health.txt",
            timeout=60,
        )
        machine.wait_for_open_port(8088)
        machine.succeed("curl -fsS http://127.0.0.1:8088/ -o /tmp/luthesca-index.html")
        machine.succeed("grep -qi '<html' /tmp/luthesca-index.html")
        # Hardened unit parameters really applied to the running process.
        machine.succeed("systemctl show luthesca.service -p ProtectSystem --value | grep -qx strict")
        machine.succeed("systemctl show luthesca.service -p ProtectHome --value | grep -qx yes")
        machine.succeed("systemctl show luthesca.service -p PrivateTmp --value | grep -qx yes")
        machine.succeed("systemctl show luthesca.service -p NoNewPrivileges --value | grep -qx yes")
        machine.succeed("systemctl show luthesca.service -p UMask --value | grep -qx 0077")
        # The generated env.yaml and the AES key are installed privately (S5:
        # no world-accessible warning, key created atomically with 0600).
        machine.succeed("stat -c '%a' /var/lib/luthesca-test/env.yaml | grep -qx 600")
        machine.succeed("stat -c '%a' /var/lib/luthesca-test/key | grep -qx 600")
        # The embedded WASM client is actually served from the single binary.
        machine.succeed("curl -fsS -o /dev/null -w '%{http_code}' http://127.0.0.1:8088/wasm/luthesca_wasm_bg.wasm | grep -qx 200")
        # DjVuLibre's CLI renderers must be on the service PATH (T3.3 adapter).
        machine.succeed("systemctl show luthesca.service -p Environment --value | grep -q djvulibre")
        # Startup migrations were written straight into the WALs, so the
        # truncation below is a real checkpoint and not a no-op.
        machine.succeed("test -s /var/lib/luthesca-test/library.db-wal")
        ${vmShutdownAsserts}
      '';

      # Harness evidence while the HTTP listener is still being wired: the same
      # VM boot + hardened unit + clean SIGTERM shutdown/WAL truncation, without
      # the HTTP assertions. Kept as its own check so the VM environment, the
      # systemd unit and the graceful-shutdown path stay independently gated.
      vmLifecycleTestScript = ''
        start_all()
        machine.wait_for_unit("luthesca.service")
        # Type=simple marks the unit active right after exec, so wait for the
        # startup migrations to hit the WAL before asserting on the files.
        machine.wait_until_succeeds("test -s /var/lib/luthesca-test/library.db-wal", timeout=60)
        machine.wait_until_succeeds("test -s /var/lib/luthesca-test/media.db-wal", timeout=60)
        # The signal handlers are installed right after the databases open; the
        # minimal settle window makes the SIGTERM land in the graceful path.
        machine.sleep(1)
        machine.succeed("systemctl show luthesca.service -p ProtectSystem --value | grep -qx strict")
        machine.succeed("systemctl show luthesca.service -p UMask --value | grep -qx 0077")
        machine.succeed("stat -c '%a' /var/lib/luthesca-test/env.yaml | grep -qx 600")
        machine.succeed("stat -c '%a' /var/lib/luthesca-test/key | grep -qx 600")
        ${vmShutdownAsserts}
      '';

      vmTest = name: testScript: pkgs.testers.runNixOSTest {
        inherit name;
        nodes.machine = vmNode;
        inherit testScript;
      };

      # ---- Module contract checks (fast, pure evaluation) ------------------
      moduleEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-test";
        cacheDir = "/var/cache/luthesca-test";
        libraryRoots = [ "/srv/library/manga" ];
        libraryMediaType = "manga";
        settings = {
          scanner.parallel_workers = 2;
          write_batch.fsync_interval_secs = 30;
        };
      };

      moduleService = moduleEvaluated.systemd.services.luthesca;
      moduleServiceConfig = moduleService.serviceConfig;

      # The module exposes its own assertion results, so the checks never force
      # foreign (lazily-broken) assertion messages from other NixOS modules.
      moduleAssertionsOk = moduleEvaluated.services.luthesca.assertionsSatisfied;
      moduleFailingAssertions = moduleEvaluated.services.luthesca.failingAssertions;
      badEvaluated = evalModule {
        enable = true;
        dataDir = "/srv/luthesca-bad";
        cacheDir = "/srv/luthesca-bad-cache";
      };
      badFailingAssertions = badEvaluated.services.luthesca.failingAssertions;
      badDataDirFails = lib.any (message: lib.hasInfix "services.luthesca.dataDir" message) badFailingAssertions;

      # Imperative ("UI-managed libraries") contract: `imperative = true`
      # generates a config without declarative roots and rejects any library
      # declaration; `settings.imperative = true` is accepted as an alias.
      imperativeEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        imperative = true;
        openFirewall = true;
        port = 9099;
      };
      imperativeOk = imperativeEvaluated.services.luthesca.assertionsSatisfied;
      imperativeAliasEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        settings.imperative = true;
        settings.write_batch.fsync_interval_secs = 30;
      };
      imperativeAliasOk = imperativeAliasEvaluated.services.luthesca.assertionsSatisfied;
      imperativeRootsEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        imperative = true;
        libraryRoots = [ "/srv/library/manga" ];
      };
      imperativeRootsFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true means library roots" message
      ) imperativeRootsEvaluated.services.luthesca.failingAssertions;
      imperativeLibrariesEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        imperative = true;
        settings.scanner.libraries = [
          {
            id = "declared";
            name = "Declared";
            media_type = "manga";
            paths = [ "/srv/library/declared" ];
          }
        ];
      };
      imperativeLibrariesFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true forbids declarative library config" message
      ) imperativeLibrariesEvaluated.services.luthesca.failingAssertions;
      imperativeConfigFileEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        imperative = true;
        configFile = "/etc/luthesca/env.yaml";
      };
      imperativeConfigFileFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true requires configFile = null" message
      ) imperativeConfigFileEvaluated.services.luthesca.failingAssertions;
      imperativeAliasRootsEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        settings.imperative = true;
        libraryRoots = [ "/srv/library/manga" ];
      };
      imperativeAliasRootsFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true means library roots" message
      ) imperativeAliasRootsEvaluated.services.luthesca.failingAssertions;
      imperativeAliasLibrariesEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        settings.imperative = true;
        settings.scanner.libraries = [
          {
            id = "declared";
            name = "Declared";
            media_type = "manga";
            paths = [ "/srv/library/declared" ];
          }
        ];
      };
      imperativeAliasLibrariesFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true forbids declarative library config" message
      ) imperativeAliasLibrariesEvaluated.services.luthesca.failingAssertions;
      imperativeAliasConfigFileEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        settings.imperative = true;
        configFile = "/etc/luthesca/env.yaml";
      };
      imperativeAliasConfigFileFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true requires configFile = null" message
      ) imperativeAliasConfigFileEvaluated.services.luthesca.failingAssertions;
      imperativeBothFlagsEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        imperative = true;
        settings.imperative = false;
        libraryRoots = [ "/srv/library/manga" ];
      };
      imperativeBothFlagsFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true means library roots" message
      ) imperativeBothFlagsEvaluated.services.luthesca.failingAssertions;
      imperativeEmptyLibrariesEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        imperative = true;
        settings.scanner.libraries = [ ];
      };
      imperativeEmptyLibrariesFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true forbids declarative library config" message
      ) imperativeEmptyLibrariesEvaluated.services.luthesca.failingAssertions;
      imperativeBadAliasTypeEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-imperative";
        cacheDir = "/var/cache/luthesca-imperative";
        settings.imperative = "true";
      };
      imperativeBadAliasTypeFails = lib.any (
        message: lib.hasInfix "services.luthesca.settings.imperative must be a boolean" message
      ) imperativeBadAliasTypeEvaluated.services.luthesca.failingAssertions;
      imperativeModuleValues = pkgs.writeText "luthesca-module-imperative-values.txt" ''
        ASSERTIONS_OK=${lib.boolToString imperativeOk}
        ALIAS_OK=${lib.boolToString imperativeAliasOk}
        ROOTS_REJECTED=${lib.boolToString imperativeRootsFails}
        LIBRARIES_REJECTED=${lib.boolToString imperativeLibrariesFails}
        CONFIGFILE_REJECTED=${lib.boolToString imperativeConfigFileFails}
        ALIAS_ROOTS_REJECTED=${lib.boolToString imperativeAliasRootsFails}
        ALIAS_LIBRARIES_REJECTED=${lib.boolToString imperativeAliasLibrariesFails}
        ALIAS_CONFIGFILE_REJECTED=${lib.boolToString imperativeAliasConfigFileFails}
        BOTH_FLAGS_REJECTED=${lib.boolToString imperativeBothFlagsFails}
        EMPTY_LIBRARIES_REJECTED=${lib.boolToString imperativeEmptyLibrariesFails}
        BAD_ALIAS_TYPE_REJECTED=${lib.boolToString imperativeBadAliasTypeFails}
      '';

      # Declarative `settings.library` attribute set: string / { path } /
      # { paths } / { id,name,type } forms, type aliases, slug ids, combined
      # with libraryRoots, generated env.yaml and ReadOnlyPaths; invalid values,
      # colliding slugs and imperative+declarative mixes are rejected.
      libraryEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-libraries";
        cacheDir = "/var/cache/luthesca-libraries";
        libraryRoots = [ "/srv/legacy-root" ];
        libraryMediaType = "manga";
        settings.library = {
          Mangas = "/media/literature/mangas";
          Novels = {
            type = "novel";
            path = "/media/literature/novels";
          };
          Books = {
            type = "book";
            paths = [
              "/media/literature/books-a"
              "/media/literature/books-b"
            ];
          };
          "Light Novels" = {
            media_type = "novels";
            name = "Light Novels (JP)";
            id = "light-novels";
            path = "/media/literature/light-novels";
          };
        };
      };
      libraryOk = libraryEvaluated.services.luthesca.assertionsSatisfied;
      libraryFailing = libraryEvaluated.services.luthesca.failingAssertions;
      libraryInvalidEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-libraries";
        cacheDir = "/var/cache/luthesca-libraries";
        settings.library = {
          Bad = 42;
          Relative = "relative/path";
          "Bad type" = {
            type = "comics";
            path = "/srv/libraries/bad-type";
          };
          MalformedPaths = {
            paths = 42;
          };
          MalformedType = {
            type = { };
            path = "/srv/libraries/malformed-type";
          };
          MalformedId = {
            id = { };
            path = "/srv/libraries/malformed-id";
          };
          MalformedName = {
            name = [ ];
            path = "/srv/libraries/malformed-name";
          };
          "Collide A" = "/srv/libraries/a";
          "Collide-A" = "/srv/libraries/b";
        };
      };
      libraryInvalidFailing = libraryInvalidEvaluated.services.luthesca.failingAssertions;
      libraryInvalidFails = lib.any (
        message: lib.hasInfix "services.luthesca.settings.library" message
      ) libraryInvalidFailing;
      libraryDuplicateFails = lib.any (
        message: lib.hasInfix "library ids must be unique" message
      ) libraryInvalidFailing;
      libraryMalformedFails = lib.any (
        message: lib.hasInfix "services.luthesca.settings.library.MalformedPaths" message
      ) libraryInvalidFailing;
      libraryConflictEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-libraries";
        cacheDir = "/var/cache/luthesca-libraries";
        settings.library.Conflicting = "/srv/libraries/from-attrset";
        settings.scanner.libraries = [
          {
            id = "raw-root";
            name = "Raw";
            media_type = "book";
            paths = [ "/srv/libraries/raw" ];
          }
        ];
      };
      libraryConflictFails = lib.any (
        message: lib.hasInfix "settings.library and settings.scanner.libraries cannot be combined" message
      ) libraryConflictEvaluated.services.luthesca.failingAssertions;
      libraryImperativeEvaluated = evalModule {
        enable = true;
        dataDir = "/var/lib/luthesca-libraries";
        cacheDir = "/var/cache/luthesca-libraries";
        imperative = true;
        settings.library.Mangas = "/srv/libraries/mangas";
      };
      libraryImperativeFails = lib.any (
        message: lib.hasInfix "services.luthesca.imperative = true forbids declarative library config" message
      ) libraryImperativeEvaluated.services.luthesca.failingAssertions;
      libraryValues = pkgs.writeText "luthesca-module-libraries-values.txt" ''
        ASSERTIONS_OK=${lib.boolToString libraryOk}
        INVALID_REJECTED=${lib.boolToString libraryInvalidFails}
        MALFORMED_REJECTED=${lib.boolToString libraryMalformedFails}
        DUPLICATE_REJECTED=${lib.boolToString libraryDuplicateFails}
        IMPERATIVE_REJECTED=${lib.boolToString libraryImperativeFails}
        CONFLICT_REJECTED=${lib.boolToString libraryConflictFails}
        READ_ONLY_PATHS=${flatten libraryEvaluated.systemd.services.luthesca.serviceConfig.ReadOnlyPaths}
        VALID_FAILING_ASSERTIONS=${lib.concatStringsSep "|" libraryFailing}
      '';

      # ExecStart is the only value carrying a derivation string context; it is
      # checked structurally at eval time so the fast module checks never have
      # to build the server package (the VM checks build it once and reuse it).
      execStartValue = flatten moduleServiceConfig.ExecStart;
      execStartOk =
        lib.hasPrefix "/nix/store/" execStartValue
        && lib.hasSuffix "/bin/luthesca-server" execStartValue;

      moduleValues = pkgs.writeText "luthesca-module-values.txt" ''
        EXEC_START_OK=${lib.boolToString execStartOk}
        EXEC_START_BIN=${builtins.baseNameOf (builtins.unsafeDiscardStringContext execStartValue)}
        USER=${flatten moduleServiceConfig.User}
        GROUP=${flatten moduleServiceConfig.Group}
        U_MASK=${flatten moduleServiceConfig.UMask}
        PROTECT_SYSTEM=${flatten moduleServiceConfig.ProtectSystem}
        PROTECT_HOME=${lib.boolToString moduleServiceConfig.ProtectHome}
        PRIVATE_TMP=${lib.boolToString moduleServiceConfig.PrivateTmp}
        NO_NEW_PRIVILEGES=${lib.boolToString moduleServiceConfig.NoNewPrivileges}
        TIMEOUT_STOP=${flatten moduleServiceConfig.TimeoutStopSec}
        RESTART=${flatten moduleServiceConfig.Restart}
        STATE_DIRECTORY=${flatten moduleServiceConfig.StateDirectory}
        CACHE_DIRECTORY=${flatten moduleServiceConfig.CacheDirectory}
        READ_WRITE_PATHS=${flatten moduleServiceConfig.ReadWritePaths}
        READ_ONLY_PATHS=${flatten moduleServiceConfig.ReadOnlyPaths}
        LUTHESCA_CONFIG=${flatten moduleService.environment.LUTHESCA_CONFIG}
        PRE_START_HAS_CONFIG_COPY=${
          lib.boolToString (lib.hasInfix "install -m 0600" moduleService.preStart)
        }
        PRE_START_HAS_ROOT_CHECK=${
          lib.boolToString (lib.hasInfix "library root" moduleService.preStart)
        }
        ASSERTIONS_OK=${lib.boolToString moduleAssertionsOk}
        ASSERTIONS_BAD_DATA_DIR=${lib.boolToString badDataDirFails}
        VALID_FAILING_ASSERTIONS=${lib.concatStringsSep "|" moduleFailingAssertions}
        BAD_FAILING_ASSERTIONS=${lib.concatStringsSep "|" badFailingAssertions}
      '';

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
              apkInName = "luthesca-mobile-release.apk";
              variant = "release";
            }
          }/bin/publish-mobile-release";
        };
      };

      nixosModules.default = import ./server/nix/module.nix { inherit self; };

      checks.${system} = {
        # Systemd hardening / ownership contract of the module.
        "module-hardening" = pkgs.runCommand "check-luthesca-module-hardening" { } ''
          set -eu
          cat ${moduleValues} > "$out"
          grep -qx 'EXEC_START_OK=true' "$out"
          grep -qx 'EXEC_START_BIN=luthesca-server' "$out"
          grep -qx 'USER=luthesca' "$out"
          grep -qx 'GROUP=luthesca' "$out"
          grep -qx 'U_MASK=0077' "$out"
          grep -qx 'PROTECT_SYSTEM=strict' "$out"
          grep -qx 'PROTECT_HOME=true' "$out"
          grep -qx 'PRIVATE_TMP=true' "$out"
          grep -qx 'NO_NEW_PRIVILEGES=true' "$out"
          grep -qx 'TIMEOUT_STOP=30' "$out"
          grep -qx 'RESTART=on-failure' "$out"
          grep -qx 'STATE_DIRECTORY=luthesca-test' "$out"
          grep -qx 'CACHE_DIRECTORY=luthesca-test' "$out"
          grep -qx 'READ_WRITE_PATHS=/var/lib/luthesca-test /var/cache/luthesca-test' "$out"
          grep -qx 'READ_ONLY_PATHS=/srv/library/manga' "$out"
          grep -qx 'LUTHESCA_CONFIG=/var/lib/luthesca-test/env.yaml' "$out"
          grep -qx 'PRE_START_HAS_CONFIG_COPY=true' "$out"
          grep -qx 'PRE_START_HAS_ROOT_CHECK=true' "$out"
          grep -qx 'ASSERTIONS_OK=true' "$out"
          grep -qx 'ASSERTIONS_BAD_DATA_DIR=true' "$out"
          grep -qx 'VALID_FAILING_ASSERTIONS=' "$out"
          grep -q '^BAD_FAILING_ASSERTIONS=.*services\.luthesca\.dataDir must be a direct child of /var/lib' "$out"
        '';

        # Generated env.yaml contract: ports, dirs, libraries, write batch and
        # the `settings` override all reach the serialized configuration.
        "module-config" = pkgs.runCommand "check-luthesca-module-config" { } ''
          set -eu
          config='${moduleEvaluated.services.luthesca.generatedConfigFile}'
          test -f "$config"
          grep -q 'bind: 127.0.0.1' "$config"
          grep -q 'port: 8088' "$config"
          grep -q 'data_dir: /var/lib/luthesca-test' "$config"
          grep -q 'cache_dir: /var/cache/luthesca-test' "$config"
          grep -q 'key_file: /var/lib/luthesca-test/key' "$config"
          grep -q 'covers_dir: /var/cache/luthesca-test/covers' "$config"
          grep -q 'library_db: /var/lib/luthesca-test/library.db' "$config"
          grep -q 'media_db: /var/lib/luthesca-test/media.db' "$config"
          grep -q 'fsync_interval_secs: 30' "$config"
          grep -q 'max_wal_mib: 16' "$config"
          grep -q 'checkpoint_on_shutdown: true' "$config"
          grep -q 'parallel_workers: 2' "$config"
          grep -q 'media_type: manga' "$config"
          grep -q '/srv/library/manga' "$config"
          grep -q '/bin/fd' "$config"
          touch "$out"
        '';

        # Imperative-mode contract: valid config with no declarative roots, the
        # settings.imperative alias, and the three rejected declarations.
        "module-imperative" = pkgs.runCommand "check-luthesca-module-imperative" { } ''
          set -eu
          cat ${imperativeModuleValues} > "$out"
          grep -qx 'ASSERTIONS_OK=true' "$out"
          grep -qx 'ALIAS_OK=true' "$out"
          grep -qx 'ROOTS_REJECTED=true' "$out"
          grep -qx 'LIBRARIES_REJECTED=true' "$out"
          grep -qx 'CONFIGFILE_REJECTED=true' "$out"
          grep -qx 'ALIAS_ROOTS_REJECTED=true' "$out"
          grep -qx 'ALIAS_LIBRARIES_REJECTED=true' "$out"
          grep -qx 'ALIAS_CONFIGFILE_REJECTED=true' "$out"
          grep -qx 'BOTH_FLAGS_REJECTED=true' "$out"
          grep -qx 'EMPTY_LIBRARIES_REJECTED=true' "$out"
          grep -qx 'BAD_ALIAS_TYPE_REJECTED=true' "$out"
          config='${imperativeEvaluated.services.luthesca.generatedConfigFile}'
          grep -q 'bind: 0.0.0.0' "$config"
          grep -q 'port: 9099' "$config"
          grep -q 'libraries: \[\]' "$config"
          ! grep -q 'id: library-' "$config"
          ! grep -q 'imperative' "$config"
          alias_config='${imperativeAliasEvaluated.services.luthesca.generatedConfigFile}'
          grep -q 'fsync_interval_secs: 30' "$alias_config"
          grep -q 'libraries: \[\]' "$alias_config"
          ! grep -q 'imperative' "$alias_config"
          touch "$out"
        '';

        # Declarative `settings.library` attribute-set contract: all value
        # forms reach env.yaml with the right ids/names/types/paths, generated
        # ReadOnlyPaths covers every root, and the invalid/duplicate/imperative
        # cases fail their assertions with actionable messages.
        "module-libraries" = pkgs.runCommand "check-luthesca-module-libraries" { } ''
          set -eu
          cat ${libraryValues} > "$out"
          grep -qx 'ASSERTIONS_OK=true' "$out"
          grep -qx 'INVALID_REJECTED=true' "$out"
          grep -qx 'MALFORMED_REJECTED=true' "$out"
          grep -qx 'DUPLICATE_REJECTED=true' "$out"
          grep -qx 'IMPERATIVE_REJECTED=true' "$out"
          grep -qx 'CONFLICT_REJECTED=true' "$out"
          grep -qx 'VALID_FAILING_ASSERTIONS=' "$out"
          grep -q '^READ_ONLY_PATHS=.*/srv/legacy-root' "$out"
          grep -q '^READ_ONLY_PATHS=.*/media/literature/mangas' "$out"
          grep -q '^READ_ONLY_PATHS=.*/media/literature/novels' "$out"
          grep -q '^READ_ONLY_PATHS=.*/media/literature/books-a' "$out"
          grep -q '^READ_ONLY_PATHS=.*/media/literature/books-b' "$out"
          grep -q '^READ_ONLY_PATHS=.*/media/literature/light-novels' "$out"
          config='${libraryEvaluated.services.luthesca.generatedConfigFile}'
          grep -q 'id: library-1' "$config"
          grep -q 'id: mangas' "$config"
          grep -q 'name: Mangas' "$config"
          grep -q 'media_type: manga' "$config"
          grep -q '/media/literature/mangas' "$config"
          grep -q 'id: novels' "$config"
          grep -q 'media_type: novel' "$config"
          grep -q '/media/literature/novels' "$config"
          grep -q 'id: books' "$config"
          grep -q 'media_type: book' "$config"
          grep -q '/media/literature/books-a' "$config"
          grep -q '/media/literature/books-b' "$config"
          grep -q 'id: light-novels' "$config"
          grep -q 'name: Light Novels (JP)' "$config"
          # The module convenience is not serialized as an env.yaml key.
          ! grep -q '^library:' "$config"
          ! grep -q '^imperative:' "$config"
          touch "$out"
        '';

        # T6.1 review gate: real NixOS VM, /health + embedded UI + WAL truncation.
        "nixos-vm" = vmTest "luthesca-nixos-vm" vmHttpTestScript;

        # Same VM/hardening/shutdown evidence without the HTTP listener.
        "nixos-vm-lifecycle" = vmTest "luthesca-nixos-vm-lifecycle" vmLifecycleTestScript;
      } // (import ./server/nix/checks-settings-syntax.nix { inherit pkgs lib evalModule; });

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
        '';
      };
    };
}
