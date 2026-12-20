# Hardened NixOS module for Luthesca (InitialIMPL.md §A.1.1, T6.1).
#
# `services.luthesca` runs the single self-contained server binary (embedded web
# shell + WASM client) as a dedicated system account, with the systemd sandbox
# required by the blueprint:
#
#   * dedicated `luthesca` user/group, `UMask=0077`;
#   * `ProtectSystem=strict` + `ProtectHome=true` + `PrivateTmp=true` +
#     `NoNewPrivileges=true`;
#   * `ReadWritePaths=[dataDir cacheDir]`, `ReadOnlyPaths=all declared roots`;
#   * `TimeoutStopSec=30`, which gives the ordered shutdown (§A.1.4) ample time
#     for the final `PRAGMA wal_checkpoint(TRUNCATE)` on `library.db` and
#     `media.db` after `systemctl stop` or a host poweroff.
#
# The typed `env.yaml` is generated from NixOS options by default and installed
# as a *real* file (mode 0600, owned by the service account) in
# `dataDir/env.yaml`. This matters: the S5 loader refuses symlinks and files not
# owned by the effective uid, so NixOS `environment.etc` links would be
# rejected. `LUTHESCA_CONFIG` points the loader at the private copy.
#
# Why path existence is checked in `preStart` and not in `assertions`: from Nix
# 2.14 onwards flake evaluation is pure, and `builtins.pathExists` returns
# `false` for host paths outside the store. Asserting "the library roots / the
# config file exist" at eval time would therefore break every pure
# `nixos-rebuild switch --flake` on a real host. The static properties that can
# be checked purely (absolute paths, the /var/lib + /var/cache StateDirectory
# contract, ProtectHome vs. /home roots, ...) are eval-time assertions below;
# existence and the S5 permissions are enforced by `preStart` with actionable
# startup errors. `failingAssertions` exposes the module's own assertion results
# so `nix flake check` can gate them without forcing foreign assertion messages.
{ self ? null, package ? null }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.luthesca;
  inherit (lib)
    literalExpression
    mkEnableOption
    mkIf
    mkOption
    optional
    types
    ;

  # Imperative ("UI-managed") mode. `services.luthesca.imperative = true`
  # declares that library roots are created/edited at runtime from the web UI
  # (Admin -> Libraries & Scanner) and stored in library.db. The
  # `settings.imperative = true` spelling is accepted as an alias so operators
  # can keep the whole module config under `settings`; both `imperative` and the
  # declarative `library` convenience are stripped before the typed env.yaml is
  # generated (the server schema has no such keys).
  settingsImperativeRaw = lib.attrByPath [ "imperative" ] null cfg.settings;
  settingsImperative = settingsImperativeRaw == true;
  imperative = cfg.imperative || settingsImperative;
  reservedSettings = [
    "imperative"
    "library"
  ];
  userSettings = removeAttrs cfg.settings reservedSettings;
  declarativeLibraries =
    let
      scanner = userSettings.scanner or null;
    in
    lib.isAttrs scanner && scanner ? libraries;

  # Evaluation-time syntax check for the free-form `settings` override: catches
  # unknown env.yaml sections/fields (e.g. a typo like `settings.librar`) before
  # the generated config is deployed and the service crash-loops on serde's
  # `deny_unknown_fields`.
  settingsSchema = import ./settings-schema.nix { inherit lib; };
  settingsSyntaxErrors = settingsSchema.check userSettings;

  # ---------------------------------------------------------------------------
  # Declarative libraries: `services.luthesca.settings.library` attribute set
  # ---------------------------------------------------------------------------
  # Module convenience (not an env.yaml key): one attribute per library whose
  # value declares the path(s) and, optionally, the media type/id/display name:
  #
  #   settings.library = {
  #     Mangas = "/media/literature/mangas";                       # string -> one path
  #     Novels = { type = "novel"; path = "/media/literature/novels"; };
  #     Books  = { type = "book"; paths = [ "/a" "/b" ]; };
  #     Comics = { id = "comics"; name = "Comics"; type = "manga"; paths = [ "/c" ]; };
  #   };
  #
  # The attribute name is the display name by default and its slug becomes the
  # library id; `type`/`media_type`/`mediaType` accepts manga/novel/book and
  # defaults to `libraryMediaType`. Invalid values are reported through eval
  # assertions instead of throwing halfway through the module evaluation.
  librarySlug =
    raw:
    let
      chars = lib.stringToCharacters (lib.toLower (toString raw));
      mapped = map (
        ch:
        if builtins.match "[a-z0-9]" ch != null || ch == "-" then
          ch
        else
          "-"
      ) chars;
      parts = lib.filter (part: part != "") (lib.splitString "-" (lib.concatStrings mapped));
      slug = lib.concatStringsSep "-" parts;
      bounded = if slug == "" then "library" else lib.substring 0 64 slug;
    in
    if builtins.match "[a-z0-9].*" bounded == null then "library-${bounded}" else bounded;

  libraryEntry =
    key: value:
    let
      isAttrs = builtins.isAttrs value;
      isList = builtins.isList value;
      textOrNull =
        candidate:
        if builtins.isString candidate then
          candidate
        else if builtins.isPath candidate then
          toString candidate
        else
          null;
      rawPathsCandidate =
        if builtins.isString value then
          [ value ]
        else if isList then
          value
        else if isAttrs then
          if value ? paths then
            value.paths
          else if value ? path then
            [ value.path ]
          else
            [ ]
        else
          [ ];
      pathsAreList = builtins.isList rawPathsCandidate;
      rawPaths = if pathsAreList then rawPathsCandidate else [ ];
      paths = builtins.filter builtins.isString rawPaths;
      rawType =
        if isAttrs && value ? type then
          value.type
        else if isAttrs && value ? media_type then
          value.media_type
        else if isAttrs && value ? mediaType then
          value.mediaType
        else
          cfg.libraryMediaType;
      typeText = textOrNull rawType;
      typeLower = if typeText == null then "" else lib.toLower typeText;
      mediaType =
        if builtins.elem typeLower [ "manga" "mangas" ] then
          "manga"
        else if builtins.elem typeLower [ "novel" "novels" ] then
          "novel"
        else if builtins.elem typeLower [ "book" "books" ] then
          "book"
        else
          null;
      idCandidate = if isAttrs && value ? id then textOrNull value.id else null;
      idText = if isAttrs && value ? id then idCandidate else librarySlug key;
      id = if idText == null then librarySlug key else idText;
      nameCandidate = if isAttrs && value ? name then textOrNull value.name else null;
      nameText = if isAttrs && value ? name then nameCandidate else key;
      name = if nameText == null then "" else nameText;
      pathProblems = map (
        path:
        if !(builtins.isString path) then
          "a path must be a string"
        else if !(lib.hasPrefix "/" path) then
          "path ${path} is not absolute"
        else if path == "/" then
          "path / is not allowed"
        else if path == "/home" || lib.hasPrefix "/home/" path then
          "path ${path} is under /home (the unit sets ProtectHome=true)"
        else if lib.hasPrefix "${cfg.dataDir}/" (path + "/") then
          "path ${path} is inside dataDir"
        else
          null
      ) rawPaths;
      validPaths = paths != [ ] && builtins.length paths == builtins.length rawPaths;
      problems =
        (if typeText == null then
          [ "type must be a string (manga/novel/book)" ]
        else if mediaType == null then
          [ "type must be manga, novel or book (got ${typeText})" ]
        else
          [ ])
        ++ (if pathsAreList then [ ] else [ "paths/path must be a list of path strings" ])
        ++ (if validPaths then [ ] else [ "paths must contain at least one absolute path string" ])
        ++ (lib.filter (problem: problem != null) pathProblems)
        ++ (if isAttrs && value ? id && idCandidate == null then
          [ "id must be a string" ]
        else
          [ ])
        ++ (if builtins.match "[a-z0-9][a-z0-9_-]{0,63}" id == null then
          [ "id ${id} is not a valid library id ([a-z0-9][a-z0-9_-]{0,63})" ]
        else
          [ ])
        ++ (if isAttrs && value ? name && nameCandidate == null then
          [ "name must be a string" ]
        else
          [ ])
        ++ (if name == "" then [ "display name must not be empty" ] else [ ]);
    in
    {
      inherit key name id mediaType paths problems;
      valid = problems == [ ];
    };

  rawLibraryAttr = cfg.settings.library or { };
  libraryAttrIsAttrs = builtins.isAttrs rawLibraryAttr;
  libraryEntries =
    if libraryAttrIsAttrs then lib.mapAttrsToList libraryEntry rawLibraryAttr else [ ];
  validLibraryEntries = lib.filter (entry: entry.valid) libraryEntries;
  libraryErrors =
    (if libraryAttrIsAttrs then
      [ ]
    else
      [ "services.luthesca.settings.library must be an attribute set: { \"Name\" = path | paths | { path/paths; type; id; name; }; }." ])
    ++ map (entry: "services.luthesca.settings.library.${entry.key}: ${lib.concatStringsSep "; " entry.problems}") (
      lib.filter (entry: !entry.valid) libraryEntries
    );

  # ---------------------------------------------------------------------------
  # Generated `env.yaml`
  # ---------------------------------------------------------------------------
  # Defaults mirror `env.yaml.example` and the built-in defaults of
  # `server/crates/luthesca-server/src/config/schema.rs`. Scalar options below are
  # conveniences that feed these defaults; the freeform `settings` option is
  # merged last and can override any key.
  rootLibraries = lib.imap1 (index: root: {
    id = "library-${toString index}";
    name =
      let
        base = lib.baseNameOf root;
      in
      if base == "" then "Library ${toString index}" else base;
    media_type = cfg.libraryMediaType;
    paths = [ root ];
  }) cfg.libraryRoots;

  declaredLibraryEntries = map (entry: {
    id = entry.id;
    name = entry.name;
    media_type = entry.mediaType;
    paths = entry.paths;
  }) validLibraryEntries;

  defaultLibraries = rootLibraries ++ declaredLibraryEntries;
  allLibraryPaths = lib.concatMap (library: library.paths) defaultLibraries;
  allLibraryIds = map (library: library.id) defaultLibraries;

  defaultSettings = {
    server = {
      # `openFirewall` only widens the listener; the public origin keeps the
      # operator-facing address unless `baseUrl` overrides it.
      bind = if cfg.openFirewall then "0.0.0.0" else cfg.bindAddress;
      port = cfg.port;
      base_url =
        if cfg.baseUrl != null then cfg.baseUrl else "http://${cfg.bindAddress}:${toString cfg.port}";
    };
    storage = {
      data_dir = cfg.dataDir;
      cache_dir = cfg.cacheDir;
      key_file = "${cfg.dataDir}/key";
      covers_dir = "${cfg.cacheDir}/covers";
    };
    database = {
      library_db = "${cfg.dataDir}/library.db";
      media_db = "${cfg.dataDir}/media.db";
    };
    write_batch = {
      enabled = true;
      fsync_interval_secs = 20;
      max_wal_mib = 16;
      checkpoint_on_shutdown = true;
      idle_skip_checkpoint = true;
    };
    scanner = {
      # Absolute store path: the scanner never relies on the service PATH and
      # the environment file pins the exact fd build the closure contains.
      fd_bin = "${pkgs.fd}/bin/fd";
      libraries = defaultLibraries;
    };
  };

  # Explicit options seed the defaults; `settings` wins on any overlapping key
  # (`settings.imperative` is an alias for the top-level option, not env.yaml).
  generatedSettings = lib.recursiveUpdate defaultSettings userSettings;

  yamlFormat = pkgs.formats.yaml { };

  # The generated file is world-readable in the store but never parsed directly:
  # `preStart` copies it to `configPath` with mode 0600 before the server starts,
  # so the S5 world-accessible warning can never fire for the generated
  # configuration. Exposed read-only so the flake checks (and operators) can
  # inspect the exact YAML the service will use.
  generatedConfigFile = yamlFormat.generate "luthesca-env.yaml" generatedSettings;

  configPath =
    if cfg.configFile != null then toString cfg.configFile else "${cfg.dataDir}/env.yaml";

  # ---------------------------------------------------------------------------
  # preStart: directories, config installation, library-root presence
  # ---------------------------------------------------------------------------
  preStartChecks = lib.concatStrings (
    lib.map (root: ''
      if [ ! -d ${lib.escapeShellArg root} ]; then
        echo "services.luthesca: library root ${lib.escapeShellArg root} does not exist or is not a directory" >&2
        exit 1
      fi
    '') allLibraryPaths
  );

  preStart = ''
    # StateDirectory=/CacheDirectory= already created these (mode 0700, owned by
    # the service user); re-asserting the mode keeps custom umask environments
    # from widening the data tree.
    install -d -m 0700 ${lib.escapeShellArg cfg.dataDir} ${lib.escapeShellArg cfg.cacheDir}
    ${preStartChecks}
    ${
      if cfg.configFile == null then
        ''
          # Generated configuration: a real file owned by the service account, so
          # the S5 loader accepts it (symlinks and world-writable files are refused).
          install -m 0600 ${cfg.generatedConfigFile} ${lib.escapeShellArg configPath}
        ''
      else
        ''
          # Operator-provided configuration: refuse early what the S5 loader would
          # refuse later, with a message naming the option.
          if [ ! -f ${lib.escapeShellArg configPath} ] || [ -L ${lib.escapeShellArg configPath} ]; then
            echo "services.luthesca: configFile must be a regular, non-symlink file (S5): ${lib.escapeShellArg configPath}" >&2
            exit 1
          fi
          config_mode="$(stat -c '%a' ${lib.escapeShellArg configPath})"
          if [ $(( 0$config_mode & 0o007 )) -ne 0 ]; then
            echo "services.luthesca: warning: configFile is world-accessible (mode $config_mode); chmod 0640 (S5)" >&2
          fi
        ''
    }
  '';

  # ---------------------------------------------------------------------------
  # Pure-eval assertions (see the header note for the preStart counterparts)
  # ---------------------------------------------------------------------------
  underHome = lib.any (root: root == "/home" || lib.hasPrefix "/home/" root) cfg.libraryRoots;

  assertionList = [
    {
      assertion = lib.hasPrefix "/" cfg.dataDir && lib.dirOf cfg.dataDir == "/var/lib";
      message = "services.luthesca.dataDir must be a direct child of /var/lib (e.g. /var/lib/luthesca): systemd StateDirectory= creates it before the sandbox is set up.";
    }
    {
      assertion = lib.hasPrefix "/" cfg.cacheDir && lib.dirOf cfg.cacheDir == "/var/cache";
      message = "services.luthesca.cacheDir must be a direct child of /var/cache (e.g. /var/cache/luthesca): systemd CacheDirectory= creates it before the sandbox is set up.";
    }
    {
      assertion = cfg.dataDir != cfg.cacheDir;
      message = "services.luthesca.dataDir and services.luthesca.cacheDir must differ (data is backed up, cache is disposable).";
    }
    {
      assertion = cfg.user != "" && cfg.group != "";
      message = "services.luthesca.user and services.luthesca.group must not be empty.";
    }
    {
      assertion = cfg.port != 0;
      message = "services.luthesca.port must be a valid TCP port.";
    }
    {
      assertion = lib.all (root: lib.hasPrefix "/" root) cfg.libraryRoots;
      message = "services.luthesca.libraryRoots must contain absolute paths only.";
    }
    {
      assertion = !(lib.any (root: root == "/") cfg.libraryRoots);
      message = "services.luthesca.libraryRoots must not contain the filesystem root.";
    }
    {
      # ProtectHome=true makes /home inaccessible inside the unit, so a home
      # library root could never be scanned.
      assertion = !underHome;
      message = "services.luthesca.libraryRoots must not live under /home: the unit sets ProtectHome=true (use /srv or a mount point).";
    }
    {
      assertion = !(lib.any (root: lib.hasPrefix "${cfg.dataDir}/" (root + "/")) cfg.libraryRoots);
      message = "services.luthesca.libraryRoots must not live inside dataDir: the service could write to its own library.";
    }
    {
      # `libraryRoots` entries are strings by design (host paths), so a Nix path
      # literal cannot accidentally be copied into the store.
      assertion = cfg.configFile == null || lib.hasPrefix "/" (toString cfg.configFile);
      message = "services.luthesca.configFile must be an absolute path.";
    }
    {
      assertion = settingsImperativeRaw == null || lib.isBool settingsImperativeRaw;
      message = "services.luthesca.settings.imperative must be a boolean (true/false) when set; use services.luthesca.imperative or settings.imperative = true.";
    }
    # ---------------------------------------------------------------------
    # Imperative mode: libraries are managed from the web UI, never declared.
    # ---------------------------------------------------------------------
    {
      assertion = !imperative || cfg.libraryRoots == [ ];
      message = "services.luthesca.imperative = true means library roots are managed from the web UI; remove services.luthesca.libraryRoots (or set imperative = false).";
    }
    {
      assertion = !imperative || !declarativeLibraries;
      message = "services.luthesca.imperative = true forbids declarative library config: remove settings.scanner.libraries and add roots from Admin -> Libraries & Scanner instead.";
    }
    {
      assertion = !imperative || cfg.configFile == null;
      message = "services.luthesca.imperative = true requires configFile = null: a hand-written env.yaml could declare library roots outside the web UI. Either keep the generated config or set imperative = false.";
    }
    # ---------------------------------------------------------------------
    # Declarative `settings.library` attribute set.
    # ---------------------------------------------------------------------
    {
      assertion = libraryErrors == [ ];
      message = lib.concatStringsSep " | " libraryErrors;
    }
    {
      assertion = settingsSyntaxErrors == [ ];
      message = "services.luthesca.settings is not a valid env.yaml override: "
        + lib.concatStringsSep " | " settingsSyntaxErrors
        + ". Unknown keys are rejected at evaluation time; the typed schema lives in server/crates/luthesca-server/src/config/schema.rs (see env.yaml.example), and the reserved module keys are `imperative` and `library`.";
    }
    {
      assertion = builtins.length allLibraryIds == builtins.length (lib.unique allLibraryIds);
      message = "services.luthesca library ids must be unique after slugging: rename the colliding settings.library keys or set an explicit id. Ids: ${lib.concatStringsSep ", " allLibraryIds}";
    }
    {
      assertion = !imperative || !(cfg.settings ? library);
      message = "services.luthesca.imperative = true forbids declarative library config: remove settings.library and add roots from Admin -> Libraries & Scanner instead.";
    }
    {
      assertion = !(cfg.settings ? library) || !declarativeLibraries;
      message = "services.luthesca: settings.library and settings.scanner.libraries cannot be combined — the raw env.yaml override replaces the generated library list. Use settings.library (named libraries) or settings.scanner.libraries (raw override), not both.";
    }
  ];

  failingAssertions = map (item: item.message) (
    builtins.filter (item: !item.assertion) assertionList
  );

in
{
  options.services.luthesca = {
    enable = mkEnableOption "Luthesca, a lightweight self-hosted library and reader";

    package = mkOption {
      type = types.package;
      default =
        if package != null then
          package
        else if self != null then
          self.packages.${pkgs.stdenv.hostPlatform.system}.default
        else
          throw "services.luthesca.package must be set explicitly when the module is imported without the Luthesca flake";
      defaultText = literalExpression "self.packages.\${system}.default";
      description = ''
        The Luthesca server package. Defaults to the flake's
        `packages.''${system}.default`, which embeds the web shell and the WASM
        client in one self-contained binary (§A.1.1).
      '';
    };

    user = mkOption {
      type = types.str;
      default = "luthesca";
      description = "System user the service runs as.";
    };

    group = mkOption {
      type = types.str;
      default = "luthesca";
      description = "System group the service runs as.";
    };

    createUser = mkOption {
      type = types.bool;
      default = true;
      description = ''
        Create `user`/`group` as dedicated system accounts. Turn this off when
        the accounts are managed elsewhere; the service still runs as them.
      '';
    };

    dataDir = mkOption {
      type = types.str;
      default = "/var/lib/luthesca";
      example = "/var/lib/luthesca";
      description = ''
        Persistent state directory (`StateDirectory=`): the SQLite databases,
        the AES key file and the generated `env.yaml`. Must be a direct child of
        `/var/lib` so systemd can create it before the sandbox mounts the
        writable paths (§A.1.1).
      '';
    };

    cacheDir = mkOption {
      type = types.str;
      default = "/var/cache/luthesca";
      example = "/var/cache/luthesca";
      description = ''
        Cache directory (`CacheDirectory=`): covers, unpacked-archive cache and
        MuPDF tiles. Must be a direct child of `/var/cache`.
      '';
    };

    bindAddress = mkOption {
      type = types.str;
      default = "127.0.0.1";
      example = "0.0.0.0";
      description = ''
        Listener address written to the generated `server.bind`. The default is
        loopback-only; see `openFirewall` before exposing the service.
      '';
    };

    port = mkOption {
      type = types.port;
      default = 8088;
      description = "TCP port the web UI and API listen on.";
    };

    baseUrl = mkOption {
      type = types.nullOr types.str;
      default = null;
      example = "https://luthesca.example.com";
      description = ''
        Public origin used in cookies/links (`server.base_url`). Defaults to
        `http://<bindAddress>:<port>`; set this when behind a reverse proxy.
      '';
    };

    openFirewall = mkOption {
      type = types.bool;
      default = false;
      description = ''
        Open `port` in the NixOS firewall and bind to all interfaces. Luthesca
        has no built-in TLS or external auth, so prefer keeping this off and
        putting it behind a reverse proxy or a private network.
      '';
    };

    libraryRoots = mkOption {
      type = types.listOf types.str;
      default = [ ];
      example = [
        "/srv/library/manga"
        "/srv/library/books"
      ];
      description = ''
        Absolute paths of the library roots to expose (read-only in the
        sandbox). Each root becomes one generated `scanner.libraries` entry with
        `libraryMediaType`. For named/per-content-type libraries use the
        attribute set `settings.library` instead (see its description and the
        NixOS section of the operator guide); both may be combined. The paths
        are checked for existence at service start, because pure flake
        evaluation cannot stat host paths.
      '';
    };

    libraryMediaType = mkOption {
      type = types.enum [
        "manga"
        "novel"
        "book"
      ];
      default = "book";
      description = ''
        `media_type` assigned to the libraries generated from `libraryRoots`.
        Override `settings.scanner.libraries` when the roots mix media types.
      '';
    };

    configFile = mkOption {
      type = types.nullOr types.str;
      default = null;
      example = "/etc/luthesca/env.yaml";
      description = ''
        Path of a hand-written `env.yaml`. The default (`null`) generates a
        configuration from the options above and installs it privately at
        `''${dataDir}/env.yaml` (mode 0600, owned by the service user) on every
        start. A custom file must be a regular file owned by the service user
        and not symlinked: the S5 loader refuses anything else.
      '';
    };

    settings = mkOption {
      type = types.attrs;
      default = { };
      example = literalExpression ''
        {
          write_batch.fsync_interval_secs = 30;
          search.nucleo_budget_mib = 32;
        }
      '';
      description = ''
        Extra/override `env.yaml` keys merged over the generated defaults. The
        value is serialized to YAML as-is, so it must match the typed schema in
        `server/crates/luthesca-server/src/config/schema.rs`. Ignored when `configFile`
        is set.

        Two reserved keys are module conveniences, **not** env.yaml keys and not
        serialized: `settings.imperative = true` (alias for the imperative
        mode) and `settings.library` (declarative named libraries, see
        `settings.library` in the documentation).

        The keys are validated at evaluation time against the typed env.yaml
        schema (sections, fields and `scanner.libraries[]` entry fields), so a
        typo like `settings.librar` or `settings.scanner.libaries` fails the
        build with an actionable message instead of crash-looping the service
        on a server-side unknown-field error. Example:

        ```nix
        settings.library = {
          Mangas = "/media/literature/mangas";
          Novels = { type = "novel"; path = "/media/literature/novels"; };
          Books = { type = "book"; paths = [ "/mnt/books/a" "/mnt/books/b" ]; };
        };
        ```
      '';
    };

    imperative = mkOption {
      type = types.bool;
      default = false;
      description = ''
        Manage library roots imperatively from the web UI instead of
        declaratively. With `true`, the admin adds/edits/removes roots under
        **Admin → Libraries & Scanner**; they are stored in
        `''${dataDir}/library.db` and survive restarts without editing
        `env.yaml`. Declarative library configuration is rejected by eval-time
        assertions (`libraryRoots`, `settings.scanner.libraries`, and
        `configFile` must all be empty/`null`) while system options such as
        `port`, `openFirewall`, `bindAddress`, `dataDir` and `cacheDir` stay
        available. The `settings.imperative = true` spelling is accepted as an
        alias and is not written to the generated `env.yaml`; both spellings are
        OR-ed, and `settings.imperative` values must be booleans.
      '';
    };

    generatedConfigFile = mkOption {
      type = types.package;
      readOnly = true;
      internal = true;
      default = generatedConfigFile;
      defaultText = literalExpression ''pkgs.formats.yaml {}.generate "luthesca-env.yaml" { ... }'';
      description = ''
        Read-only store path of the generated `env.yaml`. The service copies it
        to `''${dataDir}/env.yaml` with mode 0600 in `preStart`.
      '';
    };

    failingAssertions = mkOption {
      type = types.listOf types.str;
      readOnly = true;
      internal = true;
      default = failingAssertions;
      description = ''
        Messages of this module's failed eval-time assertions (empty when the
        configuration is valid). Internal: used by `checks`/`nix flake check`.
      '';
    };

    assertionsSatisfied = mkOption {
      type = types.bool;
      readOnly = true;
      internal = true;
      default = builtins.length failingAssertions == 0;
      description = "Whether every eval-time assertion of this module holds (internal).";
    };
  };

  config = mkIf cfg.enable {
    assertions = assertionList;

    users.groups = mkIf cfg.createUser {
      ${cfg.group} = { };
    };

    users.users = mkIf cfg.createUser {
      ${cfg.user} = {
        isSystemUser = true;
        group = cfg.group;
        home = cfg.dataDir;
        createHome = false;
        description = "Luthesca service account";
      };
    };

    networking.firewall.allowedTCPPorts = optional cfg.openFirewall cfg.port;

    systemd.services.luthesca = {
      description = "Luthesca self-hosted library and reader";
      wantedBy = [ "multi-user.target" ];
      wants = [ "network-online.target" ];
      after = [ "network-online.target" ];

      # Subprocess tools the server expects on PATH: `fd` for the scanner and
      # DjVuLibre's `ddjvu`/`djvused` command-line renderers (the DjVu adapter
      # disables itself without them). The generated env.yaml pins the absolute
      # fd store path, but PATH keeps an operator-supplied config working too.
      path = [
        pkgs.fd
        pkgs.djvulibre
        pkgs.coreutils
      ];

      environment.LUTHESCA_CONFIG = configPath;

      inherit preStart;

      serviceConfig = {
        # sd_notify() is best-effort in the server (READY=1 is not sent before
        # the HTTP listener is up yet), so a simple unit is the honest type: it
        # works with and without the notification socket.
        Type = "simple";
        ExecStart = "${cfg.package}/bin/luthesca-server";
        User = cfg.user;
        Group = cfg.group;
        WorkingDirectory = cfg.dataDir;

        # §A.1.4: SIGTERM starts the drain + final WAL TRUNCATE checkpoint; 30s
        # is the guaranteed ceiling for that ordered shutdown on stop/poweroff.
        TimeoutStopSec = 30;
        Restart = "on-failure";
        RestartSec = 5;

        # Hardening contract from §A.1.1.
        UMask = "0077";
        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        ProtectKernelTunables = true;
        ProtectKernelModules = true;
        ProtectControlGroups = true;
        LockPersonality = true;
        RestrictAddressFamilies = [
          "AF_UNIX"
          "AF_INET"
          "AF_INET6"
        ];

        StateDirectory = [ (lib.baseNameOf cfg.dataDir) ];
        CacheDirectory = [ (lib.baseNameOf cfg.cacheDir) ];
        DirectoryMode = "0700";

        ReadWritePaths = [
          cfg.dataDir
          cfg.cacheDir
        ];
        # Library roots are data, never written by the server (§A.1.1).
        # Covers both `libraryRoots` and the `settings.library` attribute set.
        ReadOnlyPaths = allLibraryPaths;
      };
    };
  };
}
