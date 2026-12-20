# Evaluation-time syntax check for `services.luthesca.settings`.
#
# The free-form `settings` option is merged over the generated `env.yaml` and
# deserialized by the server with `#[serde(deny_unknown_fields)]`, so a typo or
# a field from a newer/older server revision would otherwise deploy fine and
# only fail at service start ("unknown field ..., expected one of ...").
#
# This module checks the *keys* of the settings attrset against the typed schema
# in `server/crates/luthesca-server/src/config/schema.rs` (top-level sections and their
# fields; `scanner.libraries[]` entry fields too). Values/type errors are still
# left to the server's serde validation; the goal is to turn obvious key
# mistakes (e.g. `settings.librar`, `settings.scanner.libaries`) into an
# actionable Nix evaluation error instead of a crash-looping service.
#
# Keep this list in sync with `Config`/`*Config` in
# `server/crates/luthesca-server/src/config/schema.rs` when the schema changes.
{ lib }:
let
  inherit (builtins)
    attrNames
    concatMap
    concatStringsSep
    elem
    filter
    isAttrs
    isList
    isString
    ;

  sections = {
    server = [
      "bind"
      "port"
      "base_url"
      "trust_proxy"
      "cookie_secure"
      "max_upload_mib"
      "shutdown_drain_secs"
    ];
    storage = [
      "data_dir"
      "cache_dir"
      "key_file"
      "covers_dir"
      "unpacked_archive_cache_mib"
      "pdf_tile_cache_mib"
      "thumbnail_max_edge"
      "cover_max_edge"
    ];
    database = [
      "library_db"
      "media_db"
      "read_pool_max"
      "media_pool_max"
      "cache_size_kib"
      "mmap_size_mib"
      "journal_size_limit_mib"
      "busy_timeout_ms"
    ];
    write_batch = [
      "enabled"
      "fsync_interval_secs"
      "max_wal_mib"
      "checkpoint_on_shutdown"
      "idle_skip_checkpoint"
    ];
    scanner = [
      "fd_bin"
      "parallel_workers"
      "follow_symlinks"
      "min_scan_interval_secs"
      "empty_root_abort_guard"
      "libraries"
    ];
    search = [
      "engine"
      "nucleo_budget_mib"
    ];
    security = [
      "scrypt_log_n"
      "scrypt_r"
      "scrypt_p"
      "max_concurrent_kdf"
      "session_ttl_days"
      "login_rate_limit_per_min"
      "allow_registration"
    ];
    ui = [
      "default_theme"
      "color_spec"
      "color_variant"
      "color_contrast"
      "dynamic_cover_color"
      "client_text_cache_mib"
    ];
  };

  sectionNames = attrNames sections;

  libraryFields = [
    "id"
    "name"
    "media_type"
    "paths"
  ];

  show = values: concatStringsSep ", " (map (value: "`${value}`") values);

  unknownFields =
    where: allowed: attrs:
    let
      unknown = filter (name: !(elem name allowed)) (attrNames attrs);
    in
    map (name: "${where}.${name}: unknown field (allowed: ${show allowed})") unknown;

  validate-library =
    index: value:
    if !(isAttrs value) then
      [ "settings.scanner.libraries[${toString index}] must be an attribute set" ]
    else
      (unknownFields "settings.scanner.libraries[${toString index}]" libraryFields value)
      ++ (concatMap (
        field:
        let
          present = value ? ${field};
        in
        if !present then [ "settings.scanner.libraries[${toString index}].${field}: required field is missing" ] else [ ]
      ) libraryFields)
      ++ (lib.optionals (value ? paths && !(isList value.paths)) [
        "settings.scanner.libraries[${toString index}].paths must be a list of absolute path strings"
      ])
      ++ (lib.optionals (value ? id && !(isString value.id)) [
        "settings.scanner.libraries[${toString index}].id must be a string"
      ])
      ++ (lib.optionals (value ? name && !(isString value.name)) [
        "settings.scanner.libraries[${toString index}].name must be a string"
      ])
      ++ (lib.optionals (value ? media_type && !(isString value.media_type)) [
        "settings.scanner.libraries[${toString index}].media_type must be a string"
      ]);

  validate-section =
    name: value:
    if !(isAttrs value) then
      [ "settings.${name} must be an attribute set (${show (sections.${name} or [ ])})" ]
    else
      (unknownFields "settings.${name}" (sections.${name} or [ ]) value)
      ++ (lib.optionals (name == "scanner" && value ? libraries) (
        if !(isList value.libraries) then
          [ "settings.scanner.libraries must be a list of { id, name, media_type, paths } entries" ]
        else
          lib.concatLists (lib.imap0 (index: value: validate-library index value) value.libraries)
      ));
in
{
  inherit sections sectionNames libraryFields;
  # Returns a (possibly empty) list of actionable syntax errors.
  check =
    settings:
    let
      names = attrNames settings;
      unknownTop = filter (name: !(elem name sectionNames)) names;
      known = filter (name: elem name sectionNames) names;
    in
    map (name: "settings.${name}: unknown env.yaml key (expected one of: ${show sectionNames})") unknownTop
    ++ (concatMap (name: validate-section name settings.${name}) known);
}
