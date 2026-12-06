#!/usr/bin/env python3
"""Wave-2 reader latency on the REAL moontier mount (new parse caches).

Measures raw HTTP latency of `/pages/{idx}` and `/chapters/{idx}` against the
freshly (re)started wave-2 server, so the first read per container is a cache
miss and later reads are hits:

  * CBZ   — first page read parses the zip probe (cold miss), later pages/repeats
            reuse the version-keyed `FileCache` probe;
  * EPUB  — first chapter read re-parses + sanitizes the whole book (cold miss),
            later chapters/repeats reuse the cached book skeleton;
  * PDF   — control: MuPDF rendering has no container parse cache.

Method matches the baseline harness (fresh `Connection: close` HTTP/1.1 request
per sample via `client.py`, no keep-alive), so the cold numbers are directly
comparable to the baseline report's CBZ ~821 ms / EPUB ~218 ms averages.

Writes wave2-latency.json. Run this BEFORE the catalog collection so the caches
are cold (a server restart clears them).
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
import sys
import time
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import client  # noqa: E402 - sibling API helper

ROOT = "/home/rplakama/Projects/moontier"


def read_targets(state):
    uri = "file:" + urllib.parse.quote(os.path.join(state, "data", "library.db")) + "?mode=ro"
    conn = client.sqlite3.connect(uri, uri=True, timeout=30)
    conn.row_factory = client.sqlite3.Row
    try:
        cbz = conn.execute(
            "SELECT id, title, format, page_count FROM works "
            "WHERE format='cbz' AND page_count >= 20 AND cover_id IS NOT NULL "
            "ORDER BY page_count DESC LIMIT 1").fetchone()
        cbr = conn.execute(
            "SELECT id, title, format, page_count FROM works "
            "WHERE format='cbr' AND page_count >= 20 ORDER BY page_count DESC LIMIT 1"
        ).fetchone()
        epub = conn.execute(
            "SELECT id, title, format, chapter_count FROM works "
            "WHERE format='epub' AND render_pipeline='text' AND chapter_count >= 10 "
            "ORDER BY chapter_count DESC LIMIT 1").fetchone()
        pdf = conn.execute(
            "SELECT id, title, format, page_count FROM works "
            "WHERE format='pdf' ORDER BY page_count DESC LIMIT 1").fetchone()
        return {"cbz": dict(cbz) if cbz else None,
                "cbr": dict(cbr) if cbr else None,
                "epub": dict(epub) if epub else None,
                "pdf": dict(pdf) if pdf else None}
    finally:
        conn.close()


def timed(api, path, timeout=180):
    started = time.monotonic()
    status, headers, blob = api.request("GET", path, want_headers=True, timeout=timeout)
    elapsed = round((time.monotonic() - started) * 1000.0, 1)
    return {"status": status, "bytes": len(blob), "ms": elapsed,
            "content_type": headers.get("content-type")}


def summarize(samples):
    values = [row["ms"] for row in samples]
    if not values:
        return None
    ordered = sorted(values)
    p95_index = min(len(ordered) - 1, max(0, int(round(0.95 * (len(ordered) - 1)))))
    return {"count": len(values), "min_ms": min(values),
            "median_ms": round(statistics.median(values), 1),
            "p95_ms": ordered[p95_index], "max_ms": max(values)}


def measure_pages(api, work, pages, repeats):
    requests = []
    for page in pages:
        requests.append({"page": page, **timed(api, f"/api/v1/works/{work['id']}/pages/{page}")})
    for _index in range(repeats):
        for page in pages:
            requests.append({"page": page,
                             **timed(api, f"/api/v1/works/{work['id']}/pages/{page}")})
    # Classify: the very first request of the work is the cold miss; the page
    # reads that follow reuse the parsed probe (still first read of that page).
    for position, row in enumerate(requests):
        row["phase"] = "cold-miss" if position == 0 else "cache-warm"
    cold = [row for row in requests if row.get("phase") == "cold-miss"]
    warm = [row for row in requests if row.get("phase") == "cache-warm"]
    return {"requests": requests, "cold": summarize(cold), "warm": summarize(warm)}


def measure_chapters(api, work, chapters, repeats):
    requests = []
    for chapter in chapters:
        requests.append({"chapter": chapter,
                         **timed(api, f"/api/v1/works/{work['id']}/chapters/{chapter}")})
    for index in range(repeats):
        for chapter in chapters:
            requests.append({"chapter": chapter,
                             **timed(api, f"/api/v1/works/{work['id']}/chapters/{chapter}")})
    for position, row in enumerate(requests):
        row["phase"] = "cold-miss" if position == 0 else "cache-warm"
    cold = [row for row in requests if row["phase"] == "cold-miss"][:1]
    warm = [row for row in requests if row["phase"] == "cache-warm"]
    return {"requests": requests, "cold": summarize(cold), "warm": summarize(warm)}


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--state", required=True)
    parser.add_argument("--origin", default="http://127.0.0.1:8910")
    parser.add_argument("--out", required=True)
    parser.add_argument("--repeats", type=int, default=4)
    args = parser.parse_args(argv)
    api = client.Api(args.origin, args.state)
    if not api.load_session():
        raise SystemExit("no session.json (run harness bootstrap first)")
    targets = read_targets(args.state)
    print(json.dumps({key: (value or {}).get("title") for key, value in targets.items()}))
    result = {"method": "fresh Connection: close HTTP/1.1 GET per sample via client.py; "
                        "tags: server restart before measurement, first read per "
                        "container = cache miss, repeats = cache hits; "
                        "baseline numbers: CBZ 821 ms / EPUB 218 ms (pre-cache).",
              "origin": args.origin, "generated_at": time.time(),
              "baseline_ms": {"cbz_cold_avg": 821, "epub_cold_avg": 218},
              "targets": {}}
    if targets.get("cbz"):
        result["targets"]["cbz"] = {
            "work": targets["cbz"],
            **measure_pages(api, targets["cbz"], [0, 1, 2, 10], args.repeats)}
    if targets.get("cbr"):
        result["targets"]["cbr"] = {
            "work": targets["cbr"],
            **measure_pages(api, targets["cbr"], [0, 1, 2], max(2, args.repeats // 2))}
    if targets.get("pdf"):
        result["targets"]["pdf"] = {
            "work": targets["pdf"],
            **measure_pages(api, targets["pdf"], [0, 1], max(2, args.repeats // 2))}
    if targets.get("epub"):
        result["targets"]["epub"] = {
            "work": targets["epub"],
            **measure_chapters(api, targets["epub"], [1, 2, 3], args.repeats)}
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(result, handle, indent=1)
    summary = {key: {"cold_ms": value["cold"]["min_ms"] if value.get("cold") else None,
                     "warm_median_ms": value["warm"]["median_ms"] if value.get("warm") else None,
                     "warm_p95_ms": value["warm"]["p95_ms"] if value.get("warm") else None,
                     "work": value["work"]["title"]}
               for key, value in result["targets"].items()}
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
