#!/usr/bin/env python3
"""Post-fix spot checks for the moontier verification run.

Runs against the *live* verification server + a read-only DB dump and proves the
concrete fixes one by one (the full A1–A18 scoring lives in `verification.py`):

  CBR covers         10 sampled CBR works now serve a real thumbnail
  ComicInfo fields   10 sampled `<Genre>`/`<Language>` works persist tags/lang
  folder series      3 manga + 2 novel folders collapse into one expected series
  filename orders    10 sampled volume/part patterns persist the expected order
  Konosuba           3 previously-failing EPUBs are catalogued and readable
  series sorting     `GET /works?sort=series` is ordered and a multi-volume work
                     detail exposes its series/order
  non-media          no skipped raster/script/sqlite file is catalogued

Writes spot.json. Read-only with respect to the collection.
"""

from __future__ import annotations

import argparse
import json
import os
import sqlite3
import sys
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import client  # noqa: E402 - sibling API helper

MIB = 1024 * 1024


def norm(value):
    return " ".join(str(value or "").casefold().split())


def load_json(path, default=None):
    try:
        with open(path, encoding="utf-8") as handle:
            return json.load(handle)
    except (FileNotFoundError, json.JSONDecodeError):
        return default


def read_db(state):
    path = os.path.join(state, "data", "library.db")
    uri = "file:" + urllib.parse.quote(path) + "?mode=ro"
    conn = sqlite3.connect(uri, uri=True, timeout=30)
    conn.row_factory = sqlite3.Row
    try:
        works = [dict(row) for row in conn.execute(
            "SELECT id, library_id, series_id, series_order, media_type, format, "
            "title, author, summary, language, page_count, chapter_count, cover_id, "
            "fs_path FROM works ORDER BY library_id, title")]
        series = {row["id"]: dict(row) for row in conn.execute(
            "SELECT id, library_id, title FROM series")}
        tags = {}
        for row in conn.execute(
                "SELECT wt.work_id, t.name FROM work_tags wt "
                "JOIN tags t ON t.id = wt.tag_id"):
            tags.setdefault(row["work_id"], []).append(row["name"])
        chapters = {row["work_id"]: dict(row) for row in conn.execute(
            "SELECT work_id, COUNT(*) AS rows, SUM(word_count) AS words "
            "FROM chapters GROUP BY work_id")}
        return works, series, tags, chapters
    finally:
        conn.close()


def rel(gt, path):
    root = (gt.get("source") or {}).get("root", "").rstrip("/")
    return path[len(root) + 1:] if root and path.startswith(root + "/") else path


class Recorder:
    def __init__(self):
        self.rows = []

    def add(self, check, status, detail, evidence=None):
        self.rows.append({"check": check, "status": status, "detail": detail,
                          "evidence": evidence})
        print(f"[{status}] {check} — {detail}")


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state", required=True)
    parser.add_argument("--origin", default="http://127.0.0.1:8910")
    parser.add_argument("--root", default=".")
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)

    gt = load_json(os.path.join(args.root, "docs", "moontier",
                                "ground-truth.json"))
    if not gt:
        raise SystemExit("ground-truth.json missing")
    gt_works = {row["path"]: row for row in gt.get("works") or []}
    gt_series = gt.get("series") or {}
    api = client.Api(args.origin, args.state)
    if not api.load_session():
        raise SystemExit("no session.json in the verification state")
    works, series_rows, tags, chapters = read_db(args.state)
    by_path = {rel(gt, row["fs_path"]): row for row in works}
    rec = Recorder()

    # ---- CBR covers ----
    cbr = [row for row in works if row["format"] == "cbr"]
    checked = served = 0
    failures = []
    sample_dims = []
    for row in cbr[:10]:
        checked += 1
        try:
            status, headers, blob = api.request(
                "GET", f"/api/v1/works/{row['id']}/cover?size=thumb", want_headers=True)
        except client.ApiError as error:
            failures.append(f"{row['title']}: {error}")
            continue
        dims = client.image_dimensions(blob, headers.get("content-type", ""))
        if status == 200 and len(blob) > 1000 and row["cover_id"]:
            served += 1
            sample_dims.append({"title": row["title"], "bytes": len(blob),
                                "dims": list(dims) if dims else None})
        else:
            failures.append(f"{row['title']}: status={status} bytes={len(blob)} "
                            f"cover_id={row['cover_id']}")
    rec.add("CBR works serve a scan-time cover (10 samples)",
            "PASS" if served == checked and checked > 0 else "FAIL",
            f"{served}/{checked} thumbnails HTTP 200 with bytes; "
            f"total CBR with cover_id {sum(1 for row in cbr if row['cover_id'])}/{len(cbr)}",
            {"failures": failures, "sample": sample_dims[:3]})

    # ---- ComicInfo tags / language ----
    tag_targets = [row for row in gt.get("works") or []
                   if row["library"] == "mangas"
                   and (row.get("sources") or {}).get("tags") == "comicinfo"]
    lang_targets = [row for row in gt.get("works") or []
                    if row["library"] == "mangas"
                    and (row.get("sources") or {}).get("language") == "comicinfo"]
    tag_ok, tag_fail = 0, []
    for row in tag_targets[:10]:
        db = by_path.get(row["path"])
        expected = [norm(tag) for tag in (row["expected"].get("tags") or [])]
        actual = {norm(tag) for tag in tags.get(db["id"], [])} if db else set()
        if db and actual & set(expected):
            tag_ok += 1
        else:
            tag_fail.append(f"{row['path']}: expected={expected[:3]} actual={sorted(actual)[:3]}")
    rec.add("ComicInfo <Genre> persists tags (10 samples)",
            "PASS" if tag_ok == min(10, len(tag_targets)) and tag_targets else "FAIL",
            f"{tag_ok}/{min(10, len(tag_targets))} sampled works have a declared tag; "
            f"GT ComicInfo-tag works {len(tag_targets)}",
            {"failures": tag_fail})
    lang_ok, lang_fail = 0, []
    for row in lang_targets[:10]:
        db = by_path.get(row["path"])
        expected = norm(row["expected"].get("language"))
        if db and norm(db.get("language")) == expected:
            lang_ok += 1
        else:
            lang_fail.append(f"{row['path']}: expected={expected!r} "
                             f"actual={(db or {}).get('language')!r}")
    rec.add("ComicInfo <Language> persists language (10 samples)",
            "PASS" if lang_ok == min(10, len(lang_targets)) and lang_targets else "FAIL",
            f"{lang_ok}/{min(10, len(lang_targets))} sampled works persist the "
            f"declared language; GT ComicInfo-language works {len(lang_targets)}",
            {"failures": lang_fail})

    # ---- folder-derived series ----
    folder_ok = folder_fail = 0
    folder_examples = []
    for library in ("mangas", "novels"):
        wanted = 3 if library == "mangas" else 2
        candidates = [entry for entry in gt_series.get(library, [])
                      if entry.get("source") == "folder"
                      and entry.get("work_count", 0) >= 2]
        for entry in candidates[:wanted]:
            expected = norm(entry["expected_title"])
            rows = [by_path[row["path"]] for row in gt.get("works") or []
                    if row["library"] == library
                    and norm((row.get("expected") or {}).get("series")) == expected
                    and row["path"] in by_path]
            if not rows:
                folder_fail += 1
                folder_examples.append(f"{library}/{entry['expected_title']}: no rows")
                continue
            matched = sum(1 for db in rows
                          if db.get("series_id")
                          and norm(series_rows.get(db["series_id"], {}).get("title")) == expected)
            if matched == len(rows):
                folder_ok += 1
                folder_examples.append(f"{library}/{entry['expected_title']}: "
                                       f"{len(rows)}/{len(rows)} works grouped")
            else:
                folder_fail += 1
                folder_examples.append(f"{library}/{entry['expected_title']}: "
                                       f"{matched}/{len(rows)} grouped")
    rec.add("folder-derived series grouping (3 manga + 2 novel folders)",
            "PASS" if folder_fail == 0 and folder_ok > 0 else "FAIL",
            f"{folder_ok} folders fully grouped, {folder_fail} failed",
            {"examples": folder_examples})

    # ---- filename-derived orders across patterns ----
    patterns = [("v", r" v(\d+)"), ("vol", r"[Vv]ol\.?\s*(\d+)"),
                ("volume", r"[Vv]olume\s+(\d+)"), ("chapter", r"[Cc]hapter\s+(\d+)"),
                ("part", r"\bPart\s+(\d+)")]
    import re
    order_targets = [row for row in gt.get("works") or []
                     if (row.get("sources") or {}).get("series_order") == "filename"]
    picked, order_ok, order_fail = [], 0, []
    for label, regex in patterns:
        for row in order_targets:
            if re.search(regex, row["filename"]):
                picked.append((label, row))
                break
    for label, row in picked:
        db = by_path.get(row["path"])
        expected = row["expected"].get("series_order")
        if db and db.get("series_order") is not None and \
                abs(float(db["series_order"]) - float(expected)) < 1e-3:
            order_ok += 1
        else:
            order_fail.append(f"{label}/{row['path']}: expected={expected} "
                              f"actual={(db or {}).get('series_order')}")
    rec.add("filename-derived series_order by pattern (v/vol/volume/chapter/part)",
            "PASS" if not order_fail and order_ok > 0 else "FAIL",
            f"{order_ok}/{len(picked)} sampled patterns match "
            f"(GT filename orders {len(order_targets)} works)",
            {"failures": order_fail})

    # ---- Konosuba EPUBs (previous extraction failures) ----
    konosuba = []
    for volume in ("03", "05", "06"):
        rel_path = f"novels/Konosuba/KonoSuba - Volume {volume} [Yen Press][Kobo].epub"
        gt_row = gt_works.get(rel_path)
        db = by_path.get(rel_path)
        entry = {"path": rel_path, "catalogued": bool(db)}
        if db:
            entry.update({"title": db["title"], "chapter_count": db["chapter_count"],
                          "format": db["format"], "has_series": bool(db["series_id"])})
        if gt_row and db:
            entry["expected_chapters"] = gt_row["expected"].get("chapter_count")
        if db:
            try:
                ch = api.get_json(f"/api/v1/works/{db['id']}/chapters/2")
                html = (ch.get("chapter") or {}).get("html") or ""
                entry["chapter2_chars"] = len(re.sub(r"<[^>]+>", " ", html).strip())
            except client.ApiError as error:
                entry["chapter2_error"] = f"HTTP {error.status}"
        konosuba.append(entry)
    rec.add("previously-failing Konosuba EPUBs are catalogued + readable",
            "PASS" if all(entry.get("catalogued") and entry.get("chapter2_chars", 0) > 100
                          for entry in konosuba) else "FAIL",
            "; ".join(f"Vol {os.path.basename(entry['path']).split('Volume ')[1][:2]}: "
                      f"catalogued={entry.get('catalogued')} "
                      f"chapters={entry.get('chapter_count')} "
                      f"ch2={entry.get('chapter2_chars')}ch"
                      for entry in konosuba),
            {"works": konosuba})

    # ---- series ordering API + multi-volume detail ----
    listing = api.get_json("/api/v1/works?limit=100&sort=series")
    items = listing.get("items") or []
    ordered = True
    last = ("", -1e18)
    multi_series = {}
    for work in items:
        key = (work.get("series_title") or "", float(work.get("series_order") or 1e18))
        if key[0] < last[0] or (key[0] == last[0] and key[1] < last[1]):
            ordered = False
            break
        last = key
        if work.get("series_title"):
            multi_series.setdefault(work["series_title"], []).append(work)
    multi = {title: rows for title, rows in multi_series.items() if len(rows) > 1}
    sample_work = next(iter(multi.values()))[0] if multi else None
    detail_ok = False
    detail_note = ""
    if sample_work:
        detail = api.get_json(f"/api/v1/works/{sample_work['id']}")["work"]
        detail_ok = bool(detail.get("series_title")) and detail.get("series_order") is not None
        detail_note = (f"{sample_work['title']} series={detail.get('series_title')!r} "
                       f"order={detail.get('series_order')} books={len(multi)}")
    rec.add("GET /works?sort=series ordered + multi-volume detail exposes series/order",
            "PASS" if ordered and multi and detail_ok else "FAIL",
            f"ordered={ordered} multi_volume_series={len(multi)}; {detail_note}",
            {"first_multi": (sample_work or {}).get("title")})

    # ---- non-media never indexed ----
    bad = [row["fs_path"] for row in works
           if row["fs_path"].lower().endswith((".jpg", ".jpeg", ".png", ".webp",
                                               ".sh", ".py", ".sqlite3"))]
    rec.add("non-media files never catalogued", "PASS" if not bad else "FAIL",
            f"{len(works)} works, {len(bad)} non-media paths indexed", {"paths": bad[:10]})

    payload = {"generated_at": __import__("time").time(),
               "checks": rec.rows,
               "summary": {"pass": sum(1 for row in rec.rows if row["status"] == "PASS"),
                           "fail": sum(1 for row in rec.rows if row["status"] != "PASS")},
               "worked": works}
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, indent=1)
    print(json.dumps(payload["summary"]))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
