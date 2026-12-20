# Packaging source allowlist for the Cargo/WASM/server derivations.
#
# Only what the server build reads reaches the store copy. `references/`
# (local read-only clones), `target/`, the Nix caches and editor leftovers must
# never leak in. Same `cleanSourceWith` shape as
# references/ao3instance/flake.nix (admit whole trees, not just roots).
{
  lib,
  root,
}:
let
  allowFiles = [
    "server/Cargo.toml"
    "server/Cargo.lock"
    "server/clippy.toml"
    "flake.nix"
    "server/env.yaml.example"
    "docs/api.md"
  ];
  allowTrees = [
    "server/crates"
    "server/nix"
    "server/migrations_library"
    "server/migrations_media"
    "client/web"
    "scripts"
    "tests"
  ];
  underTree =
    rel:
    builtins.any (tree: rel == tree || lib.hasPrefix (tree + "/") rel) allowTrees;
in
lib.cleanSourceWith {
  src = root;
  filter =
    path: type:
    let
      rel = lib.removePrefix (toString root + "/") (toString path);
    in
    (type == "directory" && (underTree rel || builtins.elem rel [ "server" "client" "docs" ]))
    || (type == "regular" && (builtins.elem rel allowFiles || underTree rel));
}
