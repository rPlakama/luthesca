# Module contract checks for the Luthesca NixOS module (imported by flake.nix).
#
# Extracted from flake.nix so the flake root stays a compact composition root
# (modularity gate: < 800 LOC). Everything here is fast, pure evaluation:
# `evalModule` builds a NixOS configuration around `nixosModules.default` and
# the checks pin the generated env.yaml, the systemd hardening, imperative mode
# and the declarative `settings.library` attribute set. The real VM boot tests
# live in checks-vm.nix.
{ pkgs, lib, evalModule }:
let
  flatten = value: if builtins.isList value then lib.concatStringsSep " " (map toString value) else toString value;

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
}
