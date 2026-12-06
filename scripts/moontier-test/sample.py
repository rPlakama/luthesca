#!/usr/bin/env python3
"""`/proc/<pid>` sampler for the moontier baseline (stdlib only).

Samples RSS/HWM, CPU ticks, thread count, open fds and any readable `/proc/io`
counters every `--interval` seconds into a JSONL file, and writes a rollup next
to it (`<out>.summary.json`) when it exits — either because `--stop-file`
appeared, the target process died, `--max-seconds` elapsed, or SIGTERM arrived.

Kept in its own module to hold `client.py` inside the <800 LOC ceiling.
"""

from __future__ import annotations

import argparse
import json
import os
import signal
import sys
import time


def read_proc(pid):
    sample = {"t": round(time.time(), 3), "pid": pid}
    try:
        with open(f"/proc/{pid}/status", encoding="utf-8") as handle:
            for line in handle:
                if line.startswith("VmRSS:"):
                    sample["rss_kib"] = int(line.split()[1])
                elif line.startswith("VmHWM:"):
                    sample["hwm_kib"] = int(line.split()[1])
                elif line.startswith("Threads:"):
                    sample["threads"] = int(line.split()[1])
                elif line.startswith("VmSize:"):
                    sample["vmsize_kib"] = int(line.split()[1])
    except FileNotFoundError:
        return None
    try:
        with open(f"/proc/{pid}/stat", encoding="utf-8") as handle:
            fields = handle.read().rsplit(") ", 1)[1].split()
        sample["utime_ticks"] = int(fields[11])
        sample["stime_ticks"] = int(fields[12])
        sample["rss_pages"] = int(fields[21])
    except (FileNotFoundError, IndexError, ValueError):
        pass
    try:
        sample["fds"] = len(os.listdir(f"/proc/{pid}/fd"))
    except (FileNotFoundError, PermissionError):
        pass
    try:
        with open(f"/proc/{pid}/io", encoding="utf-8") as handle:
            for line in handle:
                key, value = line.split(":", 1)
                if key in ("read_bytes", "write_bytes", "rchar", "wchar"):
                    sample[key] = int(value.strip())
    except (FileNotFoundError, PermissionError, ValueError):
        pass
    return sample


def cpu_percent(samples, ticks_per_second):
    if len(samples) < 2:
        return 0.0
    first, last = samples[0], samples[-1]
    if "utime_ticks" not in first or "utime_ticks" not in last:
        return 0.0
    wall = last["t"] - first["t"]
    if wall <= 0:
        return 0.0
    busy = ((last["utime_ticks"] + last["stime_ticks"])
            - (first["utime_ticks"] + first["stime_ticks"])) / ticks_per_second
    return round(100.0 * busy / wall, 2)


def summarize(samples, ticks):
    if not samples:
        return {}
    rss = [row.get("rss_kib", 0) for row in samples]
    return {
        "samples": len(samples),
        "first_rss_kib": rss[0],
        "peak_rss_kib": max(rss),
        "final_rss_kib": rss[-1],
        "peak_hwm_kib": max(row.get("hwm_kib", 0) for row in samples),
        "peak_threads": max(row.get("threads", 0) for row in samples),
        "final_threads": samples[-1].get("threads", 0),
        "peak_fds": max(row.get("fds", 0) for row in samples),
        "final_fds": samples[-1].get("fds", 0),
        "cpu_percent_avg": cpu_percent(samples, ticks),
        "read_bytes_delta": (samples[-1].get("read_bytes", 0)
                             - samples[0].get("read_bytes", 0)),
        "write_bytes_delta": (samples[-1].get("write_bytes", 0)
                              - samples[0].get("write_bytes", 0)),
    }


def cmd_sample(args):
    ticks = os.sysconf("SC_CLK_TCK")
    samples = []
    stop_path = args.stop_file
    deadline = time.monotonic() + args.max_seconds
    stop_requested = {"value": False}

    def request_stop(_signum=None, _frame=None):
        stop_requested["value"] = True

    signal.signal(signal.SIGTERM, request_stop)
    signal.signal(signal.SIGINT, request_stop)
    while time.monotonic() < deadline and not stop_requested["value"]:
        sample = read_proc(args.pid)
        if sample is None:
            break
        samples.append(sample)
        with open(args.out + ".tmp", "w", encoding="utf-8") as handle:
            for row in samples:
                handle.write(json.dumps(row) + "\n")
        os.replace(args.out + ".tmp", args.out)
        for _ in range(int(max(1, args.interval * 10))):
            if stop_requested["value"] or (stop_path and os.path.exists(stop_path)):
                break
            time.sleep(0.1)
        if stop_path and os.path.exists(stop_path):
            break
    summary = summarize(samples, ticks)
    summary["pid"] = args.pid
    summary["stop_file_seen"] = bool(stop_path and os.path.exists(stop_path))
    with open(args.out + ".summary.json", "w", encoding="utf-8") as handle:
        json.dump({"summary": summary, "samples": samples}, handle, indent=1)
    print(json.dumps(summary))
    return 0


def add_arguments(sub):
    parser = sub.add_parser("sample", help="sample /proc/<pid> into JSONL")
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--interval", type=float, default=1.0)
    parser.add_argument("--max-seconds", type=float, default=3600)
    parser.add_argument("--stop-file", default=None)
    parser.set_defaults(func=cmd_sample)
    return parser


if __name__ == "__main__":
    # Standalone usage is handy for debugging: sample.py --pid N --out f.jsonl
    cli = argparse.ArgumentParser(description=__doc__)
    add_arguments(cli.add_subparsers(dest="command"))
    args = cli.parse_args()
    sys.exit(cmd_sample(args))
