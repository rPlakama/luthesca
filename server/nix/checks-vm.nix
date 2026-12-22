# NixOS VM checks for the Luthesca module and server package (imported by flake.nix).
#
# Extracted from flake.nix so the flake root stays a compact composition root
# (modularity gate: < 800 LOC). `module` is the evaluated `nixosModules.default`
# so the VM nodes and the module contract checks always exercise the same module.
{ pkgs, module }:
let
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
    imports = [ module ];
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
in
{
  # T6.1 review gate: real NixOS VM, /health + embedded UI + WAL truncation.
  "nixos-vm" = vmTest "luthesca-nixos-vm" vmHttpTestScript;

  # Same VM/hardening/shutdown evidence without the HTTP listener.
  "nixos-vm-lifecycle" = vmTest "luthesca-nixos-vm-lifecycle" vmLifecycleTestScript;
}
