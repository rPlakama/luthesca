#!/usr/bin/env python3
"""Luthesca moontier baseline — API client, scan measurement and collector.

Stdlib only. Subcommands (all read/write inside --state DIR):

  bootstrap  ensure an administrator exists, log in, persist session.json
  scan       POST /api/v1/admin/scan, poll diagnostics, capture SSE; JSON report
  sample     sample /proc/<pid> (RSS/CPU/threads/fds/io) into a JSONL file
  collect    page through /works, fetch details + covers + sampled media reads,
             dump both SQLite databases (read-only) and cache sizes
  status     one-shot health/diagnostics/catalog snapshot (for --status)
  flush      POST /api/v1/admin/flush (checkpoint both WALs)

The scan subcommand is the measurement core: it records the release diagnostics
`scan.last` report (discovered/changed/unchanged/non_media/errors/pruned), a
timestamped diagnostics poll series, and the admin-only SSE `scan` events
(stage_progress / files_discovered / stat_skipped / warning / scan_completed).

No file under /home/rplakama/Projects/moontier is ever written: collection
files are only opened read-only (and the browser/media collection never even
opens them; it reads the Luthesca API and DB copies).
"""

from __future__ import annotations

import argparse
import base64
import http.client
import json
import os
import signal
import sqlite3
import struct
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)
import sample  # noqa: E402 - sibling /proc sampler

SESSION_COOKIE = "luthesca_session"
CSRF_HEADER = "X-Luthesca-CSRF"


# ---------------------------------------------------------------------------
# HTTP client
# ---------------------------------------------------------------------------
class ApiError(RuntimeError):
    def __init__(self, method, path, status, body):
        super().__init__(f"{method} {path} -> HTTP {status}: {body[:400]}")
        self.status = status


class Api:
    def __init__(self, origin, state_dir):
        self.origin = origin.rstrip("/")
        self.state_dir = state_dir
        self.cookie = None
        self.csrf = None
        self.account = None
        parsed = urllib.parse.urlsplit(self.origin)
        self.host = parsed.hostname or "127.0.0.1"
        self.port = parsed.port or 80
        self.session_path = os.path.join(state_dir, "session.json")

    # -- persistence --------------------------------------------------------
    def load_session(self):
        try:
            with open(self.session_path, encoding="utf-8") as handle:
                data = json.load(handle)
        except FileNotFoundError:
            return False
        if data.get("origin") != self.origin:
            return False
        self.cookie = data.get("cookie")
        self.csrf = data.get("csrf")
        self.account = data.get("account")
        return bool(self.cookie)

    def save_session(self):
        os.makedirs(self.state_dir, exist_ok=True)
        payload = {
            "origin": self.origin,
            "cookie": self.cookie,
            "csrf": self.csrf,
            "account": self.account,
            "saved_at": time.time(),
        }
        path = self.session_path
        tmp = path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as handle:
            json.dump(payload, handle)
        os.replace(tmp, path)
        os.chmod(path, 0o600)

    # -- transport ----------------------------------------------------------
    def request(self, method, path, body=None, content_type="application/json",
                extra_headers=None, timeout=60, want_headers=False):
        data = None
        headers = {"Host": f"{self.host}:{self.port}", "Connection": "close",
                   "Accept": "*/*"}
        if body is not None:
            data = body.encode("utf-8") if isinstance(body, str) else body
            headers["Content-Type"] = content_type
            headers["Content-Length"] = str(len(data))
        if self.cookie:
            headers["Cookie"] = self.cookie
        if method not in ("GET", "HEAD", "OPTIONS"):
            headers["Origin"] = self.origin
            headers["Sec-Fetch-Site"] = "same-origin"
            if self.csrf:
                headers[CSRF_HEADER] = self.csrf
        if extra_headers:
            headers.update(extra_headers)
        conn = http.client.HTTPConnection(self.host, self.port, timeout=timeout)
        try:
            conn.request(method, path, body=data, headers=headers)
            response = conn.getresponse()
            payload = response.read()
            status = response.status
            response_headers = {name.lower(): value for name, value in response.getheaders()}
        finally:
            conn.close()
        if want_headers:
            return status, response_headers, payload
        if status >= 400:
            raise ApiError(method, path, status, payload.decode("utf-8", "replace"))
        return payload

    def get_json(self, path, **kwargs):
        return json.loads(self.request("GET", path, **kwargs).decode("utf-8"))

    def post_json(self, path, body="{}", **kwargs):
        return json.loads(self.request("POST", path, body=body, **kwargs).decode("utf-8"))

    # -- auth ---------------------------------------------------------------
    def health(self, timeout=2):
        try:
            body = self.request("GET", "/health", timeout=timeout)
            return body.decode("utf-8", "replace").strip() == "ok"
        except (OSError, ApiError, http.client.HTTPException):
            return False

    def setup_needed(self):
        return bool(self.get_json("/api/v1/setup")["needs_setup"])

    def bootstrap(self, username, password, display_name="Library Admin"):
        if self.setup_needed():
            body = json.dumps({"username": username, "display_name": display_name,
                               "password": password})
            self.post_json("/api/v1/setup", body)
            print(f"setup: created admin {username!r}")
        else:
            print("setup: administrator already exists")
        body = json.dumps({"username": username, "password": password})
        status, headers, payload = self.request(
            "POST", "/api/v1/auth/login", body=body, want_headers=True)
        parsed = json.loads(payload.decode("utf-8"))
        set_cookie = headers.get("set-cookie", "")
        cookie = set_cookie.split(";", 1)[0].strip()
        if not cookie.startswith(SESSION_COOKIE + "="):
            raise RuntimeError(f"login did not set {SESSION_COOKIE}: {set_cookie!r}")
        self.cookie = cookie
        self.csrf = parsed.get("csrf_token")
        self.account = parsed.get("account")
        if not self.csrf or len(self.csrf) != 64:
            raise RuntimeError("login did not return a 64-hex CSRF token")
        me = self.get_json("/api/v1/auth/me")
        if me.get("account", {}).get("role") != "admin":
            raise RuntimeError(f"account is not admin: {me.get('account')}")
        self.save_session()
        print(f"login: ok account={self.account.get('id')} role=admin")
        return self.account

    # -- admin --------------------------------------------------------------
    def diagnostics(self):
        return self.get_json("/api/v1/admin/diagnostics")

    def trigger_scan(self, library_id=None):
        path = "/api/v1/admin/scan"
        if library_id:
            path += "?library_id=" + urllib.parse.quote(library_id)
        return self.post_json(path)


# ---------------------------------------------------------------------------
# scan measurement
# ---------------------------------------------------------------------------
class SseTap(threading.Thread):
    """Records admin `scan` SSE frames on a daemon thread."""

    def __init__(self, api, path):
        super().__init__(daemon=True)
        self.api = api
        self.path = path
        self.events = []
        self.done = threading.Event()
        self.connected = False
        self.error = None

    def run(self):
        conn = None
        try:
            conn = http.client.HTTPConnection(self.api.host, self.api.port, timeout=90)
            headers = {"Accept": "text/event-stream", "Cache-Control": "no-cache"}
            if self.api.cookie:
                headers["Cookie"] = self.api.cookie
            conn.request("GET", "/api/v1/events", headers=headers)
            response = conn.getresponse()
            self.connected = response.status == 200
            event_name = None
            while not self.done.is_set():
                raw = response.readline()
                if not raw:
                    break
                line = raw.decode("utf-8", "replace").rstrip("\r\n")
                if line.startswith("event:"):
                    event_name = line.split(":", 1)[1].strip()
                elif line.startswith("data:"):
                    payload = line.split(":", 1)[1].strip()
                    try:
                        parsed = json.loads(payload)
                    except json.JSONDecodeError:
                        parsed = payload
                    self.events.append({"t": time.time(), "event": event_name, "data": parsed})
                    if event_name == "scan" and isinstance(parsed, dict) \
                            and parsed.get("type") in ("scan_completed", "scan_failed"):
                        # Give the terminal frame time to reach the file, then stop.
                        time.sleep(0.5)
                        self.done.set()
        except Exception as error:  # noqa: BLE001 - measurement must never fail the run
            self.error = repr(error)
        finally:
            if conn is not None:
                try:
                    conn.close()
                except OSError:
                    pass

    def stop(self):
        self.done.set()


def cmd_scan(args):
    api = Api(args.origin, args.state)
    if not api.load_session():
        api.bootstrap(args.user, args.password)
    tap = SseTap(api, args.out)
    tap.start()
    time.sleep(0.6)  # let the SSE subscription exist before the first event
    accepted = api.trigger_scan(None if args.library == "all" else args.library)
    scan_id = accepted["scan_id"]
    started = time.monotonic()
    polls = []
    report = None
    deadline = started + args.timeout
    while time.monotonic() < deadline:
        snapshot = api.diagnostics()
        scan = snapshot.get("scan", {})
        polls.append({"t": round(time.time() - args.t0, 3), "running": scan.get("running"),
                      "scan_id": scan.get("scan_id"), "last": scan.get("last")})
        last = scan.get("last") or {}
        if not scan.get("running") and last.get("scan_id") == scan_id and last.get("finished_at"):
            report = last
            break
        time.sleep(0.2)
    wall_ms = round((time.monotonic() - started) * 1000.0, 1)
    # Settle sampling happens on the bash side; this process only waits for it.
    if args.settle > 0:
        time.sleep(args.settle)
    tap.stop()
    tap.join(timeout=3)
    if report is None:
        raise RuntimeError(f"scan {scan_id} did not finish within {args.timeout}s")
    if report.get("error"):
        raise RuntimeError(f"scan failed: {report['error']}")
    payload = {
        "label": args.label,
        "library": args.library,
        "origin": args.origin,
        "accepted": accepted,
        "wall_ms": wall_ms,
        "report": report,
        "sse_connected": tap.connected,
        "sse_events": tap.events,
        "sse_error": tap.error,
        "polls": polls,
        "recorded_at": time.time(),
    }
    os.makedirs(os.path.dirname(args.out) or ".", exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, indent=1)
    summary = {
        "label": args.label,
        "library": args.library,
        "wall_ms": wall_ms,
        "duration_ms": report.get("duration_ms"),
        "discovered": report.get("discovered"),
        "changed": report.get("changed"),
        "unchanged": report.get("unchanged"),
        "updated": report.get("updated"),
        "non_media": report.get("non_media"),
        "errors": report.get("errors"),
        "pruned": report.get("pruned"),
        "aborted_roots": report.get("aborted_roots"),
        "sse_events": len(tap.events),
    }
    print(json.dumps(summary))
    return 0


# ---------------------------------------------------------------------------
# filesystem helpers
# ---------------------------------------------------------------------------
def path_size(path):
    try:
        return os.path.getsize(path)
    except FileNotFoundError:
        return 0


def dir_stats(root):
    files = 0
    total = 0
    for base, _dirs, names in os.walk(root):
        for name in names:
            try:
                total += os.path.getsize(os.path.join(base, name))
                files += 1
            except OSError:
                continue
    return {"files": files, "bytes": total}


# ---------------------------------------------------------------------------
# collect: HTTP catalog + direct DB dump
# ---------------------------------------------------------------------------
def image_dimensions(blob, content_type):
    """Best-effort width/height for the cover bytes the server returns."""
    try:
        if blob[:8] == b"\x89PNG\r\n\x1a\n" and len(blob) >= 24:
            width, height = struct.unpack(">II", blob[16:24])
            return int(width), int(height)
        if blob[:2] == b"\xff\xd8":
            index = 2
            while index + 9 < len(blob):
                if blob[index] != 0xFF:
                    index += 1
                    continue
                marker = blob[index + 1]
                if marker in (0xC0, 0xC1, 0xC2, 0xC3):
                    height, width = struct.unpack(">HH", blob[index + 5:index + 9])
                    return int(width), int(height)
                length = struct.unpack(">H", blob[index + 2:index + 4])[0]
                index += 2 + length
            return None
        if blob[:4] == b"RIFF" and blob[8:12] == b"WEBP":
            kind = blob[12:16]
            if kind == b"VP8X":
                width = int.from_bytes(blob[24:27], "little") + 1
                height = int.from_bytes(blob[27:30], "little") + 1
                return width, height
            if kind == b"VP8 ":
                width = int.from_bytes(blob[26:28], "little") & 0x3FFF
                height = int.from_bytes(blob[28:30], "little") & 0x3FFF
                return width, height
            if kind == b"VP8L":
                bits = int.from_bytes(blob[21:25], "little")
                return (bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1
        if blob[:6] in (b"GIF87a", b"GIF89a"):
            width, height = struct.unpack("<HH", blob[6:10])
            return int(width), int(height)
        if blob[:2] == b"BM" and len(blob) >= 26:
            width, height = struct.unpack("<ii", blob[18:26])
            return int(width), int(abs(height))
    except (struct.error, IndexError):
        return None
    return None


def fetch_cover(api, work_id, size):
    started = time.monotonic()
    status, headers, blob = api.request(
        "GET", f"/api/v1/works/{work_id}/cover?size={size}", want_headers=True, timeout=90)
    elapsed = round((time.monotonic() - started) * 1000.0, 1)
    dims = image_dimensions(blob, headers.get("content-type", ""))
    return {
        "status": status,
        "elapsed_ms": elapsed,
        "content_type": headers.get("content-type"),
        "bytes": len(blob),
        "sha256": base64.b16encode(__import__("hashlib").sha256(blob).digest()).decode().lower(),
        "width": dims[0] if dims else None,
        "height": dims[1] if dims else None,
    }


def fetch_media_samples(api, works):
    """Per-format sampled proof that page/chapter endpoints really render."""
    samples = {}
    by_format = {}
    for work in works:
        by_format.setdefault(work["format"], []).append(work)
    for format_id, group in sorted(by_format.items()):
        chosen = group[:6]
        results = []
        for work in chosen:
            entry = {"work_id": work["id"], "format": format_id,
                     "render_pipeline": work["render_pipeline"],
                     "page_count": work["page_count"], "chapter_count": work["chapter_count"]}
            if work["render_pipeline"] == "pages":
                for page_idx in (0, min(1, max(0, work["page_count"] - 1))):
                    try:
                        page_started = time.monotonic()
                        status, headers, blob = api.request(
                            "GET", f"/api/v1/works/{work['id']}/pages/{page_idx}",
                            want_headers=True, timeout=120)
                        entry[f"page_{page_idx}"] = {
                            "status": status,
                            "elapsed_ms": round((time.monotonic() - page_started) * 1000.0, 1),
                            "content_type": headers.get("content-type"),
                            "bytes": len(blob),
                            "x_page_count": headers.get("x-page-count"),
                        }
                    except ApiError as error:
                        entry[f"page_{page_idx}"] = {"status": error.status,
                                                     "error": str(error)[:200]}
                if format_id in ("pdf", "xps") or work["render_pipeline"] == "pages":
                    try:
                        status, headers, blob = api.request(
                            "GET", f"/api/v1/works/{work['id']}/pages/0/text",
                            want_headers=True, timeout=120)
                        text = json.loads(blob.decode("utf-8"))
                        entry["page_text"] = {"status": status,
                                              "boxes": len(text.get("boxes", []))}
                    except (ApiError, json.JSONDecodeError) as error:
                        entry["page_text"] = {"status": getattr(error, "status", None),
                                              "error": str(error)[:200]}
            else:
                for chapter_idx in (1, min(2, max(1, work["chapter_count"]))):
                    try:
                        chapter_started = time.monotonic()
                        status, headers, blob = api.request(
                            "GET", f"/api/v1/works/{work['id']}/chapters/{chapter_idx}",
                            want_headers=True, timeout=120)
                        chapter = json.loads(blob.decode("utf-8")).get("chapter", {})
                        html = chapter.get("html") or ""
                        entry[f"chapter_{chapter_idx}"] = {
                            "status": status,
                            "elapsed_ms": round((time.monotonic() - chapter_started) * 1000.0, 1),
                            "html_chars": len(html),
                            "script_tag": "<script" in html.lower(),
                            "blocks": len(chapter.get("blocks") or []),
                        }
                    except (ApiError, json.JSONDecodeError) as error:
                        entry[f"chapter_{chapter_idx}"] = {
                            "status": getattr(error, "status", None),
                            "error": str(error)[:200]}
            results.append(entry)
        samples[format_id] = results
    return samples


def dump_db(path, queries):
    uri = "file:" + urllib.parse.quote(path) + "?mode=ro"
    conn = sqlite3.connect(uri, uri=True, timeout=30)
    try:
        conn.row_factory = sqlite3.Row
        result = {}
        for name, sql in queries.items():
            result[name] = [dict(row) for row in conn.execute(sql)]
        return result
    finally:
        conn.close()


LIBRARY_QUERIES = {
    "libraries": "SELECT id, name, media_type, paths_json, enabled, last_scan_at, "
                 "last_scan_ms, created_at FROM library_roots ORDER BY id",
    "works": "SELECT id, library_id, series_id, series_order, media_type, format, "
             "render_pipeline, title, sort_title, author, summary, language, fs_path, "
             "fs_inode, fs_size, fs_mtime_ns, content_hash, page_count, chapter_count, "
             "cover_id, source_kind, added_at, updated_at FROM works ORDER BY library_id, title",
    "series": "SELECT id, library_id, title, sort_title, author, summary, cover_id, "
              "updated_at FROM series ORDER BY library_id, title",
    "work_tags": "SELECT wt.work_id, t.kind, t.name FROM work_tags wt "
                 "JOIN tags t ON t.id = wt.tag_id ORDER BY wt.work_id, t.name",
    "chapter_stats": "SELECT work_id, COUNT(*) AS chapters, SUM(page_count) AS page_sum, "
                     "SUM(word_count) AS word_sum, MIN(idx) AS min_idx, MAX(idx) AS max_idx "
                     "FROM chapters GROUP BY work_id",
    "meta": "SELECT key, value FROM meta WHERE key LIKE 'scan.%' ORDER BY key",
    "accounts": "SELECT id, username, role FROM accounts",
}

MEDIA_QUERIES = {
    "covers": "SELECT id, file_orig, file_thumb, hash, width, height, mime, size_bytes, "
              "fetched_at FROM covers",
    "cover_colors": "SELECT cover_id, scheme, seed, colorfulness, generator, role_hash, "
                    "generated_at FROM cover_color",
    "archive_entries": "SELECT work_id, COUNT(*) AS pages, SUM(byte_size) AS bytes, "
                       "SUM(CASE WHEN width IS NOT NULL THEN 1 ELSE 0 END) AS with_dims "
                       "FROM archive_entries GROUP BY work_id",
    "media_meta": "SELECT key, value FROM media_meta ORDER BY key",
}


def cmd_collect(args):
    api = Api(args.origin, args.state)
    if not api.load_session():
        api.bootstrap(args.user, args.password)
    started = time.time()
    libraries = api.get_json("/api/v1/libraries")["libraries"]

    works = []
    cursor = None
    pages = 0
    while True:
        path = "/api/v1/works?limit=500&sort=title"
        if cursor:
            path += "&cursor=" + urllib.parse.quote(cursor)
        page = api.get_json(path)
        works.extend(page.get("items") or [])
        pages += 1
        cursor = page.get("next_cursor")
        if not cursor or pages > 20:
            break
    print(f"collect: {len(works)} works over {pages} keyset page(s)", file=sys.stderr)

    details = {}
    details_errors = {}
    for index, work in enumerate(works):
        try:
            details[work["id"]] = api.get_json(f"/api/v1/works/{work['id']}")["work"]
        except ApiError as error:
            details_errors[work["id"]] = f"HTTP {error.status}"
        if (index + 1) % 100 == 0:
            print(f"collect: detail {index + 1}/{len(works)}", file=sys.stderr)

    covers = {}
    full_sample = 0
    for index, work in enumerate(works):
        if not work.get("cover_id"):
            continue
        try:
            covers[work["id"]] = fetch_cover(api, work["id"], "thumb")
            if full_sample < 12:
                covers[work["id"]]["full"] = fetch_cover(api, work["id"], "full")
                full_sample += 1
        except ApiError as error:
            covers[work["id"]] = {"status": error.status, "error": str(error)[:300]}
        if (index + 1) % 150 == 0:
            print(f"collect: cover {index + 1}/{len(works)}", file=sys.stderr)

    media_samples = fetch_media_samples(api, works)

    state = args.state
    db_files = {}
    for name in ("library.db", "media.db"):
        path = os.path.join(state, "data", name)
        db_files[name] = {
            "bytes": path_size(path),
            "wal_bytes": path_size(path + "-wal"),
            "shm_bytes": path_size(path + "-shm"),
        }
    cache_dir = os.path.join(state, "cache")
    cache_stats = {
        "covers": dir_stats(os.path.join(cache_dir, "covers")),
        "covers_thumbs": dir_stats(os.path.join(cache_dir, "covers", "thumbs")),
        "unpacked": dir_stats(os.path.join(cache_dir, "unpacked")),
        "whole_cache": dir_stats(cache_dir),
    }

    db = dump_db(os.path.join(state, "data", "library.db"), LIBRARY_QUERIES)
    media = dump_db(os.path.join(state, "data", "media.db"), MEDIA_QUERIES)

    payload = {
        "collected_at": time.time(),
        "collect_seconds": round(time.time() - started, 2),
        "libraries": libraries,
        "works": works,
        "details": details,
        "detail_errors": details_errors,
        "covers": covers,
        "media_samples": media_samples,
        "db": db,
        "media_db": media,
        "db_files": db_files,
        "cache_stats": cache_stats,
    }
    os.makedirs(args.out, exist_ok=True)
    path = os.path.join(args.out, "catalog.json")
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(payload, handle)
    print(json.dumps({
        "works": len(works),
        "details": len(details),
        "covers": len(covers),
        "library_rows": len(db.get("libraries", [])),
        "series_rows": len(db.get("series", [])),
        "duration_s": payload["collect_seconds"],
        "db_files": db_files,
        "cache_stats": cache_stats,
    }))


# ---------------------------------------------------------------------------
# status / flush
# ---------------------------------------------------------------------------
def cmd_status(args):
    api = Api(args.origin, args.state)
    api.load_session()
    out = {"origin": args.origin, "health": api.health(), "running": False}
    if out["health"]:
        out["running"] = True
        if api.cookie:
            try:
                diag = api.diagnostics()
                out["scan"] = diag.get("scan")
                out["rss_kib"] = diag.get("rss_kib")
                out["uptime_secs"] = diag.get("uptime_secs")
                out["databases"] = diag.get("databases")
                out["formats"] = diag.get("formats")
                out["sse_subscribers"] = diag.get("sse_subscribers")
                out["libraries"] = api.get_json("/api/v1/libraries")["libraries"]
            except (ApiError, OSError) as error:
                out["error"] = str(error)
    state = args.state
    out["db_files"] = {
        name: {"bytes": path_size(os.path.join(state, "data", name)),
               "wal_bytes": path_size(os.path.join(state, "data", name + "-wal"))}
        for name in ("library.db", "media.db")}
    print(json.dumps(out, indent=1))
    return 0


def cmd_flush(args):
    api = Api(args.origin, args.state)
    if not api.load_session():
        api.bootstrap(args.user, args.password)
    result = api.post_json("/api/v1/admin/flush")
    print(json.dumps(result))
    return 0


def cmd_bootstrap(args):
    api = Api(args.origin, args.state)
    deadline = time.time() + args.timeout
    while time.time() < deadline and not api.health():
        time.sleep(0.5)
    if not api.health():
        raise SystemExit(f"server not healthy at {args.origin} after {args.timeout}s")
    api.bootstrap(args.user, args.password)
    return 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--state", default=os.environ.get("MOONTIER_STATE", "."))
    parser.add_argument("--origin", default=os.environ.get("MOONTIER_ORIGIN",
                                                           "http://127.0.0.1:8910"))
    parser.add_argument("--user", default="admin")
    parser.add_argument("--password", default="moontier-admin-pw")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("bootstrap")
    p.add_argument("--timeout", type=float, default=180)
    p.set_defaults(func=cmd_bootstrap)

    p = sub.add_parser("scan")
    p.add_argument("--label", required=True)
    p.add_argument("--library", default="all")
    p.add_argument("--out", required=True)
    p.add_argument("--timeout", type=float, default=3600)
    p.add_argument("--settle", type=float, default=0)
    p.add_argument("--t0", type=float, default=0)
    p.set_defaults(func=cmd_scan)

    sample.add_arguments(sub)

    p = sub.add_parser("collect")
    p.add_argument("--out", required=True)
    p.set_defaults(func=cmd_collect)

    p = sub.add_parser("status")
    p.set_defaults(func=cmd_status)

    p = sub.add_parser("flush")
    p.set_defaults(func=cmd_flush)

    args = parser.parse_args(argv)
    return args.func(args) or 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except KeyboardInterrupt:
        sys.exit(130)
    except (ApiError, RuntimeError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        sys.exit(1)
