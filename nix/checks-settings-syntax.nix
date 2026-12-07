# Flake contract check for the module's evaluation-time `settings` syntax check.
#
# `settings` is a free-form env.yaml override; without this check a typo such as
# `settings.librar` or `settings.scanner.libaries` would deploy successfully and
# only fail when the server starts (serde `deny_unknown_fields`). The module now
# validates keys against the typed schema at eval time; this check pins the
# positive cases (known fields, reserved module keys) and the rejection cases
# with actionable messages.
{ pkgs, lib, evalModule }:
let
  schema = import ./settings-schema.nix { inherit lib; };

  # Every known env.yaml key, so allow-list drift is caught by the flake check
  # (scalar values are not validated here; the point is key coverage).
  allKnownSettings = lib.mapAttrs (section: fields: lib.genAttrs fields (_: null)) schema.sections;
  allKnownSettingsWithLibraries = allKnownSettings // {
    scanner = allKnownSettings.scanner // {
      libraries = [
        {
          id = "mangas";
          name = "Mangas";
          media_type = "manga";
          paths = [ "/srv/library/mangas" ];
        }
      ];
    };
  };

  base = {
    enable = true;
    dataDir = "/var/lib/luthesca-syntax";
    cacheDir = "/var/cache/luthesca-syntax";
  };

  evaluated =
    extra:
    evalModule (
      base
      // {
        settings = extra;
      }
    );

  syntaxOkEvaluated = evaluated {
    server = {
      port = 1234;
      bind = "127.0.0.1";
      shutdown_drain_secs = 5;
    };
    storage.data_dir = "/var/lib/luthesca-syntax";
    database.read_pool_max = 4;
    write_batch.fsync_interval_secs = 30;
    scanner = {
      parallel_workers = 2;
      libraries = [
        {
          id = "mangas";
          name = "Mangas";
          media_type = "manga";
          paths = [ "/srv/library/mangas" ];
        }
      ];
    };
    search.nucleo_budget_mib = 16;
    security.allow_registration = false;
    ui.default_theme = "dark";
  };
  syntaxOk = syntaxOkEvaluated.services.luthesca.assertionsSatisfied;

  allKnownEvaluated = evalModule (
    base
    // {
      settings = allKnownSettingsWithLibraries;
    }
  );
  allKnownOk = allKnownEvaluated.services.luthesca.assertionsSatisfied;
  allKnownFailing = allKnownEvaluated.services.luthesca.failingAssertions;

  typoEvaluated = evaluated {
    librar = { };
    scanner.libaries = [ ];
  };
  typoFailing = typoEvaluated.services.luthesca.failingAssertions;
  typoRejected = lib.any (
    message: lib.hasInfix "settings.librar: unknown env.yaml key" message
  ) typoFailing;
  nestedTypoRejected = lib.any (
    message: lib.hasInfix "settings.scanner.libaries: unknown field" message
  ) typoFailing;

  # Unknown top-level keys must never be dereferenced through the section
  # allow-list, even when their value is not an attrset (regression for the
  # `error: attribute 'librar' missing` eval crash).
  unknownTopValueEvaluated = evaluated {
    librar = 42;
    scaner = {
      parallel_workers = 2;
    };
  };
  unknownTopValueFailing = unknownTopValueEvaluated.services.luthesca.failingAssertions;
  unknownTopValueRejected = lib.any (
    message: lib.hasInfix "settings.librar: unknown env.yaml key" message
  ) unknownTopValueFailing;
  unknownTopNestedRejected = lib.any (
    message: lib.hasInfix "settings.scaner: unknown env.yaml key" message
  ) unknownTopValueFailing;

  unknownTopStringEvaluated = evaluated {
    scaner = "typo";
  };
  unknownTopStringRejected = lib.any (
    message: lib.hasInfix "settings.scaner: unknown env.yaml key" message
  ) unknownTopStringEvaluated.services.luthesca.failingAssertions;

  badSectionEvaluated = evaluated {
    server = 42;
  };
  badSectionRejected = lib.any (
    message: lib.hasInfix "settings.server must be an attribute set" message
  ) badSectionEvaluated.services.luthesca.failingAssertions;

  badLibraryEvaluated = evaluated {
    scanner.libraries = [
      {
        id = "typo";
        name = "Typo";
        media_type = "manga";
        # typo: should be `paths`
        path = [ "/srv/library/typo" ];
      }
    ];
  };
  badLibraryFailing = badLibraryEvaluated.services.luthesca.failingAssertions;
  badLibraryRejected = lib.any (
    message: lib.hasInfix "settings.scanner.libraries[0].path: unknown field" message
  ) badLibraryFailing;
  missingLibraryFieldRejected = lib.any (
    message: lib.hasInfix "settings.scanner.libraries[0].paths: required field is missing" message
  ) badLibraryFailing;

  reservedEvaluated = evalModule (
    base
    // {
      settings.library = {
        Mangas = {
          type = "manga";
          path = "/srv/library/mangas";
        };
      };
    }
  );
  reservedOk = reservedEvaluated.services.luthesca.assertionsSatisfied;

  values = pkgs.writeText "luthesca-module-settings-syntax-values.txt" ''
    SYNTAX_OK=${lib.boolToString syntaxOk}
    ALL_KNOWN_OK=${lib.boolToString allKnownOk}
    ALL_KNOWN_FAILING=${lib.concatStringsSep "|" allKnownFailing}
    UNKNOWN_TOP_VALUE_REJECTED=${lib.boolToString unknownTopValueRejected}
    UNKNOWN_TOP_NESTED_REJECTED=${lib.boolToString unknownTopNestedRejected}
    UNKNOWN_TOP_STRING_REJECTED=${lib.boolToString unknownTopStringRejected}
    TOP_TYPO_REJECTED=${lib.boolToString typoRejected}
    NESTED_TYPO_REJECTED=${lib.boolToString nestedTypoRejected}
    BAD_SECTION_REJECTED=${lib.boolToString badSectionRejected}
    BAD_LIBRARY_FIELD_REJECTED=${lib.boolToString badLibraryRejected}
    MISSING_LIBRARY_FIELD_REJECTED=${lib.boolToString missingLibraryFieldRejected}
    RESERVED_KEYS_ACCEPTED=${lib.boolToString reservedOk}
    VALID_FAILING_ASSERTIONS=${lib.concatStringsSep "|" syntaxOkEvaluated.services.luthesca.failingAssertions}
  '';
in
{
  "module-settings-syntax" = pkgs.runCommand "check-luthesca-module-settings-syntax" { } ''
    set -eu
    cat ${values} > "$out"
    grep -qx 'SYNTAX_OK=true' "$out"
    grep -qx 'ALL_KNOWN_OK=true' "$out"
    grep -qx 'ALL_KNOWN_FAILING=' "$out"
    grep -qx 'UNKNOWN_TOP_VALUE_REJECTED=true' "$out"
    grep -qx 'UNKNOWN_TOP_NESTED_REJECTED=true' "$out"
    grep -qx 'UNKNOWN_TOP_STRING_REJECTED=true' "$out"
    grep -qx 'TOP_TYPO_REJECTED=true' "$out"
    grep -qx 'NESTED_TYPO_REJECTED=true' "$out"
    grep -qx 'BAD_SECTION_REJECTED=true' "$out"
    grep -qx 'BAD_LIBRARY_FIELD_REJECTED=true' "$out"
    grep -qx 'MISSING_LIBRARY_FIELD_REJECTED=true' "$out"
    grep -qx 'RESERVED_KEYS_ACCEPTED=true' "$out"
    grep -qx 'VALID_FAILING_ASSERTIONS=' "$out"
    touch "$out"
  '';
}
