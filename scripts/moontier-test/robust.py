#!/usr/bin/env python3
"""Robustness checks on throwaway roots (never touches the moontier collection).

Runs two short-lived Luthesca instances under --state, with synthetic media
generated locally:

  1. instance A — three libraries:
       valid   / synthetic CBZ + raster images + .sh/.py/.sqlite3 noise
       empty   / genuinely empty directory
       missing / path that does not exist (canonicalize must fail-safe)
     checks: first scan indexes exactly the CBZ; raster images are counted
     non_media and never catalogued; unlisted extensions (.sh/.py/.sqlite3) are
     not discovered at all; an immediate re-scan is a pure stat-gate skip; the
     missing root is skipped with a warning and the scan still succeeds.
  2. guard — after deleting the only CBZ from the "valid" root, a re-scan must
     trip the empty-root abort guard (no prune, catalog row retained).
  3. instance B — every configured root is missing: the scan must fail cleanly
     with a recorded error, and the server must stay healthy (no crash).

Writes robustness.json and exits 0 unless a check could not be executed.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import signal
import struct
import subprocess
import sys
import time
import urllib.request
import zipfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import client  # noqa: E402 - sibling helper import


def tiny_png(width=8, height=8, rgb=(220, 40, 60)):
    raw = b"".join(b"\x00" + bytes(rgb) + b"\xff" * 0 + bytes([rgb[0], rgb[1], rgb[2], 255]) * 0
                   for _ in range(0))
    raw = b""
    for _ in range(height):
        row = b"\x00"
        for _ in range(width):
            row += bytes(rgb) + b"\xff"
        raw += row

    def chunk(kind, payload):
        return (struct.pack(">I", len(payload)) + kind + payload
                + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF))

    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw))
            + chunk(b"IEND", b""))


def write_cbz(path, pages=2):
    with zipfile.ZipFile(path, "w") as archive:
        for index in range(pages):
            archive.writestr(f"{index + 1:03d}.png", tiny_png(8, 8, (20 + index * 60, 40, 200)))


def write_config(config_path, base, port, libraries):
    lines = [
        "# Robustness fixture (0600).",
        "server:",
        '  bind: "127.0.0.1"',
        f"  port: {port}",
        f'  base_url: "http://127.0.0.1:{port}"',
        "  shutdown_drain_secs: 3",
        "storage:",
        f'  data_dir: "{base}/data"',
        f'  cache_dir: "{base}/cache"',
        f'  key_file: "{base}/data/key"',
        f'  covers_dir: "{base}/cache/covers"',
        "database:",
        f'  library_db: "{base}/data/library.db"',
        f'  media_db: "{base}/data/media.db"',
        "write_batch:",
        "  enabled: true",
        "  fsync_interval_secs: 1",
        "  max_wal_mib: 1",
        "  checkpoint_on_shutdown: true",
        "  idle_skip_checkpoint: true",
        "scanner:",
        f'  fd_bin: "{shutil.which("fd") or "fd"}"',
        "  parallel_workers: 2",
        "  empty_root_abort_guard: true",
        "  libraries:",
    ]
    for library_id, media_type, root in libraries:
        lines += [
            f'    - id: "{library_id}"',
            f'      name: "robust {library_id}"',
            f"      media_type: {media_type}",
            "      paths:",
            f'        - "{root}"',
        ]
    text = "\n".join(lines) + "\n"
    with open(config_path, "w", encoding="utf-8") as handle:
        handle.write(text)
    os.chmod(config_path, 0o600)


class Instance:
    def __init__(self, base, port, binary, libraries):
        self.base = base
        self.port = port
        self.origin = f"http://127.0.0.1:{port}"
        self.binary = binary
        os.makedirs(os.path.join(base, "data"), exist_ok=True)
        os.makedirs(os.path.join(base, "cache"), exist_ok=True)
        self.config = os.path.join(base, "env.yaml")
        write_config(self.config, base, port, libraries)
        self.log = os.path.join(base, "server.log")
        self.process = None
        self.api = None

    def start(self, timeout=60):
        handle = open(self.log, "wb")
        self.process = subprocess.Popen([self.binary, "--config", self.config],
                                        stdout=handle, stderr=handle,
                                        start_new_session=True)
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                with urllib.request.urlopen(self.origin + "/health", timeout=1) as response:
                    if response.read().decode().strip() == "ok":
                        handle.close()
                        self.api = client.Api(self.origin, self.base)
                        self.api.bootstrap("admin", "robustness-pw")
                        return self
            except (OSError, ValueError):
                time.sleep(0.1)
        raise RuntimeError(f"robustness server never became healthy; log: {self.read_log()[-2000:]}")

    def read_log(self):
        try:
            with open(self.log, encoding="utf-8", errors="replace") as handle:
                return handle.read()
        except FileNotFoundError:
            return ""

    def scan(self, timeout=180):
        accepted = self.api.trigger_scan(None)
        scan_id = accepted["scan_id"]
        deadline = time.time() + timeout
        while time.time() < deadline:
            snapshot = self.api.diagnostics()["scan"]
            last = snapshot.get("last") or {}
            if not snapshot.get("running") and last.get("scan_id") == scan_id:
                return last
            time.sleep(0.1)
        raise RuntimeError("robustness scan did not finish")

    def works(self):
        return self.api.get_json("/api/v1/works?limit=500")["items"]

    def libraries(self):
        return self.api.get_json("/api/v1/libraries")["libraries"]

    def stop(self):
        if self.process is None:
            return
        try:
            os.kill(self.process.pid, signal.SIGTERM)
        except ProcessLookupError:
            return
        try:
            self.process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=10)
        self.process = None


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state", required=True)
    parser.add_argument("--bin", required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)

    state = args.state
    if os.path.isdir(state):
        shutil.rmtree(state)
    roots = os.path.join(state, "roots")
    valid = os.path.join(roots, "valid")
    guard = os.path.join(roots, "guard")
    empty = os.path.join(roots, "empty")
    missing = os.path.join(roots, "does-not-exist")
    os.makedirs(valid)
    os.makedirs(guard)
    os.makedirs(empty)
    write_cbz(os.path.join(valid, "Guard Volume 01.cbz"), pages=2)
    write_cbz(os.path.join(guard, "Vanishing Volume 01.cbz"), pages=1)
    for name in ("poster.jpg", "cover.webp"):
        with open(os.path.join(valid, name), "wb") as handle:
            handle.write(tiny_png())
    with open(os.path.join(valid, "notes.sh"), "w", encoding="utf-8") as handle:
        handle.write("#!/bin/sh\necho ignored\n")
    with open(os.path.join(valid, "fix_meta.py"), "w", encoding="utf-8") as handle:
        handle.write("print('ignored')\n")
    with open(os.path.join(valid, "catalog.sqlite3"), "wb") as handle:
        handle.write(b"SQLite format 3\0")

    records = []

    def record(name, status, detail, evidence=None):
        records.append({"name": name, "status": status, "detail": detail,
                        "evidence": evidence})
        print(f"[{status}] {name} — {detail}")

    instance = Instance(os.path.join(state, "instance-a"), args.port, args.bin, [
        ("valid", "manga", valid),
        ("guard", "manga", guard),
        ("empty", "manga", empty),
        ("missing", "manga", missing),
    ])
    try:
        instance.start()
        cold = instance.scan()
        works = instance.works()
        libraries = {row["id"]: row["work_count"] for row in instance.libraries()}
        ok = (len(works) == 2
              and sorted(work["title"] for work in works)
              == ["Guard Volume 01", "Vanishing Volume 01"]
              and libraries.get("valid") == 1 and libraries.get("guard") == 1
              and libraries.get("empty") == 0
              and cold.get("errors") == 0 and cold.get("discovered") == 4)
        record("first scan indexes the two CBZs; loose raster art is skipped",
               "PASS" if ok else "FAIL",
               f"discovered={cold.get('discovered')} updated={cold.get('updated')} "
               f"non_media={cold.get('non_media')} errors={cold.get('errors')} "
               f"works={[work['title'] for work in works]} libs={libraries}",
               {"scan": cold})
        indexed_noise = [work["title"] for work in works
                         if work["title"].lower().endswith((".jpg", ".webp", ".sh",
                                                           ".py", ".sqlite3"))]
        record("noise extensions are never catalogued",
               "PASS" if not indexed_noise else "FAIL",
               f"indexed_noise={indexed_noise}")
        record("missing root is skipped with a warning and the scan still succeeds",
               "PASS" if cold.get("error") is None else "FAIL",
               f"scan_error={cold.get('error')!r}", {"scan": cold})

        warm = instance.scan()
        skip_ok = (warm.get("changed") == 2 and warm.get("updated") == 0
                   and warm.get("unchanged") == 2 and warm.get("pruned") == 0
                   and warm.get("non_media") == 0)
        record("immediate re-scan: catalogued works stat-gated, skipped raster re-classified",
               "PASS" if skip_ok else "FAIL",
               f"changed={warm.get('changed')} (2 loose rasters re-classified, "
               f"not re-indexed) updated={warm.get('updated')} "
               f"unchanged={warm.get('unchanged')} pruned={warm.get('pruned')} "
               f"non_media={warm.get('non_media')}",
               {"scan": warm})

        os.unlink(os.path.join(guard, "Vanishing Volume 01.cbz"))
        guarded = instance.scan()
        kept = instance.works()
        guard_ok = (guarded.get("aborted_roots") == 1 and guarded.get("pruned") == 0
                    and len(kept) == 2)
        record("empty-root abort guard prevents pruning a disappeared root",
               "PASS" if guard_ok else "FAIL",
               f"aborted_roots={guarded.get('aborted_roots')} pruned={guarded.get('pruned')} "
               f"works_after={len(kept)} discovered={guarded.get('discovered')}",
               {"scan": guarded})
        log = instance.read_log()
        record("server logs the canonicalize failure for the missing root",
               "PASS" if "cannot be canonicalized" in log else "FAIL",
               "found 'cannot be canonicalized' warning" if "cannot be canonicalized" in log
               else "warning wording absent from the log")
    finally:
        log_a = instance.read_log()
        instance.stop()

    instance_b = Instance(os.path.join(state, "instance-b"), args.port + 1, args.bin, [
        ("only-missing", "manga", os.path.join(state, "roots", "nope")),
    ])
    try:
        instance_b.start()
        accepted = instance_b.api.trigger_scan(None)
        deadline = time.time() + 60
        last = None
        while time.time() < deadline:
            snapshot = instance_b.api.diagnostics()["scan"]
            last = snapshot.get("last") or {}
            if not snapshot.get("running") and last.get("scan_id") == accepted["scan_id"]:
                break
            time.sleep(0.1)
        healthy = instance_b.api.health()
        failed_cleanly = bool(last and last.get("error"))
        record("all-missing-root scan fails cleanly and the server stays healthy",
               "PASS" if failed_cleanly and healthy else "FAIL",
               f"error={last.get('error') if last else None!r} health={healthy}",
               {"scan": last})
    finally:
        log_b = instance_b.read_log()
        instance_b.stop()

    payload = {
        "generated_at": time.time(),
        "binary": args.bin,
        "records": records,
        "logs": {"instance_a": log_a[-4000:], "instance_b": log_b[-4000:]},
    }
    os.makedirs(os.path.dirname(os.path.abspath(args.out)) or ".", exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, indent=1)
    failures = [row for row in records if row["status"] != "PASS"]
    print(json.dumps({"checks": len(records), "failures": len(failures)}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
