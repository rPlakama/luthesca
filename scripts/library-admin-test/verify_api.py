#!/usr/bin/env python3
"""LIBUI task-50 — real-server verification of admin-managed library roots.

Drives a release `luthesca-server` binary (built from committed HEAD) against
the synthetic instance under `.nix-state/libui/verify` and proves, over HTTP:

  1. API validation/RBAC/CSRF for `POST /api/v1/admin/libraries` (+ canonical
     paths, `configured:false`, catalog list without paths, typed matrix);
  2. scan -> works/chapters/metadata/covers/page rendering, account grants;
  3. PATCH name/media_type/paths (+ second root), rescan, disable/re-enable;
  4. restart persistence of DB-managed roots and their works (same env.yaml);
  5. env.yaml roots are read-only (409 configured_library) and re-seeded at boot;
  6. DELETE reports `works_removed`, empties the catalog, keeps files, does not
     resurrect on restart and removes account grants.

It optionally runs the real-browser UI phase (check 7) as a child process while
the server is up: `node scripts/library-admin-test/real_browser.mjs ...`.

Raw evidence is written under `.nix-state/libui/verify/artifacts/`.
"""

import argparse
import json
import os
import re
import signal
import subprocess
import sys
import time

from libui_support import (  # noqa: F401
    ADMIN_PASSWORD,
    ARTIFACTS,
    Client,
    DEFAULT_ROOT,
    HTTP_CALLS,
    READER_PASSWORD,
    REPO,
    RESULTS,
    Resp,
    Server,
    admin_libraries,
    check,
    find_library,
    find_library_json,
    manifest_works,
    reset_instance,
    save_json,
    set_group,
    sha256_bytes,
    sha256_file,
    tamper_library_db,
    trigger_scan,
    wait_library,
)
from verify_checks_api import phase_check1, phase_check2, phase_check3
from verify_checks_lifecycle import phase_check4_reseed, phase_check5a, phase_check6_delete

ROOT = DEFAULT_ROOT

# ---------------------------------------------------------------------------
# Phase 0 — boot, bootstrap, admin login
# ---------------------------------------------------------------------------


def phase_boot(server, origin, state):
    set_group("boot")
    health = server.start(origin)
    check("release binary boots and /health answers 200",
          isinstance(health, dict) and health.get("status") == 200
          and health.get("body") == "ok",
          {"binary": state["binary"], "health": health, "log": server.log_path})

    anon = Client(origin, "anon")
    setup = anon.get("/api/v1/setup")
    check("GET /api/v1/setup reports needs_setup on an empty data dir",
          setup.status == 200 and setup.json == {"needs_setup": True, "registration_enabled": False},
          setup.short())

    setup_post = anon.send("POST", "/api/v1/setup",
                           {"username": "admin", "display_name": "LIBUI Admin",
                            "password": ADMIN_PASSWORD}, csrf=False, cookie=False)
    check("POST /api/v1/setup creates the first administrator (201)",
          setup_post.status == 201, setup_post.short())

    admin = Client(origin, "admin")
    login = admin.login("admin", ADMIN_PASSWORD)
    check("admin login returns a session cookie and CSRF token",
          login.status == 200 and bool(admin.cookie) and bool(admin.csrf),
          {"status": login.status, "cookie": bool(admin.cookie),
           "csrf_len": len(admin.csrf or "")})
    state["admin"] = admin

    # Reviewer note: docs/operator.md claims a scan runs at startup. Record
    # whether this build actually does that (it is a pre-existing docs claim,
    # not part of the LIBUI contract).
    time.sleep(1.5)
    listing = admin_libraries(admin)
    configured = find_library(listing, "configured-shelf")
    startup_scan = bool(configured and configured.get("last_scan_at"))
    check("startup state: env.yaml configured root is seeded and marked configured",
          bool(configured) and configured.get("configured") is True
          and configured.get("enabled") is True
          and configured.get("paths") == [state["fixtures"]["configured_library"]],
          {"configured": configured and configured.get("configured"),
           "startup_scan_observed": startup_scan})
    state["startup_scan_observed"] = startup_scan


# ---------------------------------------------------------------------------
# Check 7 — real-browser UI (child process)
# ---------------------------------------------------------------------------

def phase_ui(state, args):
    set_group("7-ui")
    if not args.ui:
        check("real-browser UI suite skipped (--ui not set)", False,
              {"skipped": True})
        return
    command = [
        args.node,
        os.path.join(REPO, "scripts", "library-admin-test", "real_browser.mjs"),
        "--base-url", state["origin"],
        "--shots", os.path.join(REPO, "docs", "library-admin", "shots"),
        "--artifacts", ARTIFACTS,
        "--username", "admin",
        "--password", ADMIN_PASSWORD,
        "--ui-library", state["fixtures"]["ui_shelf_library"],
        "--second-path", state["fixtures"]["ui_second_library"],
    ]
    print("$ " + " ".join(command), flush=True)
    env = dict(os.environ, CHROME_BIN=os.environ.get("CHROME_BIN", "chromium"),
               HOME=os.path.join(ROOT, "home-ui"))
    os.makedirs(env["HOME"], exist_ok=True)
    completed = subprocess.run(command, capture_output=True, text=True, timeout=900,
                               env=env)
    with open(os.path.join(ARTIFACTS, "ui-run.log"), "w", encoding="utf-8") as handle:
        handle.write(completed.stdout)
        handle.write("\n--- stderr ---\n")
        handle.write(completed.stderr)
    check("real-browser UI suite exited 0", completed.returncode == 0,
          {"exit_code": completed.returncode,
           "stderr_tail": completed.stderr[-1200:]})
    # Login rotates all sessions of the account (single-session policy), so the
    # API driver's admin session was revoked when the browser signed in.
    state["admin"] = Client(state["origin"], "admin")
    relogin = state["admin"].login("admin", ADMIN_PASSWORD)
    check("API driver re-authenticates after the UI login rotated the admin session",
          relogin.status == 200, {"status": relogin.status})
    ui_results_path = os.path.join(ARTIFACTS, "ui-results.json")
    if os.path.isfile(ui_results_path):
        with open(ui_results_path, "r", encoding="utf-8") as handle:
            ui_results = json.load(handle)
        for entry in ui_results.get("checks", []):
            kind = entry.get("kind", "check")
            if kind == "defect" and not entry["pass"]:
                RESULTS.append({
                    "group": "7-ui-defect",
                    "name": f"UI defect: {entry['name']}",
                    "pass": False,
                    "evidence": entry.get("evidence"),
                    "kind": "defect",
                })
                print(f"DEFECT  [7-ui-defect] UI defect: {entry['name']}  "
                      f"{json.dumps(entry.get('evidence'), ensure_ascii=False)[:700]}",
                      flush=True)
            elif kind == "defect":
                check(f"UI defect resolved: {entry['name']}", True, entry.get("evidence"))
            else:
                check(f"UI: {entry['name']}", entry["pass"], entry.get("evidence"))
    else:
        check("real-browser UI wrote ui-results.json", False,
              {"path": ui_results_path})


# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

def main(argv=None):
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=DEFAULT_ROOT)
    parser.add_argument("--bin", default=os.environ.get("LUTHESCA_BIN", ""))
    parser.add_argument("--origin", default="")
    parser.add_argument("--no-reset", action="store_true")
    parser.add_argument("--ui", action="store_true",
                        help="run the real-browser UI phase (node/chromium needed)")
    parser.add_argument("--node", default=os.environ.get("NODE_BIN", "node"))
    parser.add_argument("--only", default="",
                        help="comma-separated phase filter (1,2,3,4,5,6,7,boot)")
    options = parser.parse_args(argv)

    global ROOT
    ROOT = os.path.abspath(options.root)
    import libui_support as support

    support.ARTIFACTS = ARTIFACTS = os.path.join(ROOT, "artifacts")
    os.makedirs(ARTIFACTS, exist_ok=True)
    with open(os.path.join(ROOT, "fixtures.json"), "r", encoding="utf-8") as handle:
        fixtures = json.load(handle)
    fixtures["library_root"] = os.path.join(ROOT, "library")
    fixtures["env_yaml"] = os.path.join(ROOT, "env.yaml")
    origin = options.origin or f"http://127.0.0.1:{fixtures['port']}"
    binary = options.bin
    if not binary:
        raise SystemExit("--bin is required (release luthesca-server binary)")
    if not os.path.isfile(binary):
        raise SystemExit(f"binary not found: {binary}")

    if not options.no_reset:
        reset_instance(ROOT)
    server = Server(binary, fixtures["env_yaml"],
                    os.path.join(ARTIFACTS, "server.log"))
    state = {"binary": binary, "origin": origin, "fixtures": fixtures,
             "root": ROOT}
    only = {part.strip() for part in options.only.split(",") if part.strip()}

    def run_phase(phase_id, function, *phase_args):
        if only and phase_id not in only and "all" not in only:
            return
        function(*phase_args)

    exit_code = 0
    try:
        run_phase("boot", phase_boot, server, origin, state)
        run_phase("1", phase_check1, state)
        run_phase("2", phase_check2, state)
        run_phase("3", phase_check3, state)
        run_phase("5", phase_check5a, state)
        run_phase("7", phase_ui, state, options)
        run_phase("4", phase_check4_reseed, server, state)
        run_phase("6", phase_check6_delete, server, state)
    except Exception as error:  # noqa: BLE001 — evidence must survive a crash
        import traceback
        traceback.print_exc()
        check(f"verification harness completed without exceptions "
              f"({type(error).__name__})", False, {"error": str(error)})
        exit_code = 1
    finally:
        if server.alive():
            stopped = server.stop(signal.SIGTERM)
            print(f"final stop: {stopped}", flush=True)

    failed = [entry for entry in RESULTS
              if not entry["pass"] and entry.get("kind") != "defect"]
    defects = [entry for entry in RESULTS
               if not entry["pass"] and entry.get("kind") == "defect"]
    total_checks = len([entry for entry in RESULTS if entry.get("kind") != "defect"])
    summary = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "binary": binary,
        "origin": origin,
        "root": ROOT,
        "total": total_checks,
        "passed": total_checks - len(failed),
        "failed": len(failed),
        "defects": [{"group": entry["group"], "name": entry["name"],
                     "evidence": entry["evidence"]} for entry in defects],
        "failures": [{"group": entry["group"], "name": entry["name"],
                      "evidence": entry["evidence"]} for entry in failed],
        "startup_scan_observed": state.get("startup_scan_observed"),
        "checks": RESULTS,
    }
    save_json("results.json", summary)
    with open(os.path.join(ARTIFACTS, "http-calls.jsonl"), "w", encoding="utf-8") as handle:
        for entry in support.HTTP_CALLS:
            handle.write(json.dumps(entry, ensure_ascii=False) + "\n")
    with open(os.path.join(ARTIFACTS, "summary.txt"), "w", encoding="utf-8") as handle:
        for entry in RESULTS:
            label = ("PASS" if entry["pass"]
                     else ("DEFECT" if entry.get("kind") == "defect" else "FAIL"))
            handle.write(f"{label}\t{entry['group']}\t{entry['name']}\n")
        handle.write(f"\n{summary['passed']}/{summary['total']} checks passed, "
                     f"{summary['failed']} failed, {len(defects)} defect(s)\n")
        for entry in defects:
            handle.write(f"DEFECT\t{entry['group']}\t{entry['name']}\n")
    print(f"\n{summary['passed']}/{summary['total']} checks passed, "
          f"{summary['failed']} failed, {len(defects)} defect(s)", flush=True)
    for entry in defects:
        print(f"DEFECT: {entry['name']}", flush=True)
    print(f"evidence: {ARTIFACTS}", flush=True)
    if failed:
        return 1
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
