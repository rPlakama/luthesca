#!/usr/bin/env python3
"""Wave-2 HTTP verification: A1–A18 unchanged + real series browsing API.

Runs against the live wave-2 server (fresh binary, reused verified catalogue —
no re-scan). It re-scores A1–A18 from a freshly collected `catalog.json` and
diffs the result against the pre-wave-2 `catalog-f7cce2b.json`, then exercises
`GET /api/v1/series` + `GET /api/v1/series/{id}` on the real 862-work catalogue:
keyset paging, ordering, unknown/unauth statuses and a real ACL-limited account.

Writes wave2-http.json.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import acceptance  # noqa: E402 - A1–A18 scoring
import client  # noqa: E402 - sibling API helper
import compare  # noqa: E402 - GT helpers
import verification  # noqa: E402 - catalog index/scan metric helpers


def load_catalog(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def score_catalog(gt, state, catalog, scan_state):
    indexed, series_rows, _db = verification.load_index(catalog)
    data = {
        "indexed": indexed,
        "series_rows": series_rows,
        "coverage": compare.coverage_for(list(indexed.values()), gt),
        "cold": verification.scan_metrics(verification.load_scan(scan_state, "cold")),
        "warm": verification.scan_metrics(verification.load_scan(scan_state, "warm-all")),
    }
    return acceptance.score_a(gt, data), data


def parse_cookie(set_cookie, name="luthesca_session"):
    for part in set_cookie.split(";"):
        part = part.strip()
        if part.startswith(name + "="):
            return part
    raise RuntimeError(f"no {name} cookie in {set_cookie!r}")


def login_as(origin, username, password):
    """Fresh authenticated client for one account (no bootstrap side effects)."""
    api = client.Api(origin, os.path.join(os.getcwd(), ".nix-state", "moontier",
                                          "verify", "acl-session"))
    api.cookie = None
    api.csrf = None
    payload = json.dumps({"username": username, "password": password})
    status, headers, body = api.request("POST", "/api/v1/auth/login",
                                        body=payload, want_headers=True)
    parsed = json.loads(body.decode("utf-8"))
    api.cookie = parse_cookie(headers.get("set-cookie", ""))
    api.csrf = parsed.get("csrf_token")
    api.account = parsed.get("account")
    return api


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--state", required=True)
    parser.add_argument("--origin", default="http://127.0.0.1:8910")
    parser.add_argument("--root", default=".")
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    gt = compare.load_ground_truth(args.root)
    if not gt:
        raise SystemExit("ground-truth.json missing")
    checks = []

    def record(name, status, detail, evidence=None):
        checks.append({"name": name, "status": status, "detail": detail,
                       "evidence": evidence})
        print(f"[{status}] {name} — {detail}")

    # ---- A1–A18 unchanged ----
    old_catalog_path = os.path.join(args.state, "catalog-f7cce2b.json")
    new_catalog_path = os.path.join(args.state, "catalog.json")
    new_rows, new_data = score_catalog(gt, args.state,
                                       load_catalog(new_catalog_path), args.state)
    if os.path.exists(old_catalog_path):
        old_rows, _old_data = score_catalog(gt, args.state,
                                            load_catalog(old_catalog_path), args.state)
    else:
        old_rows = []
    old_by_id = {row["id"]: row for row in old_rows}
    regressions = []
    unchanged = 0
    for row in new_rows:
        before = old_by_id.get(row["id"])
        if before and before["status"] == row["status"] == "PASS":
            unchanged += 1
        elif before and before["status"] != row["status"]:
            regressions.append(f"{row['id']}: {before['status']} -> {row['status']}")
    new_pass = sum(1 for row in new_rows if row["status"] == "PASS")
    record("A1–A18 unchanged on the reused catalogue",
           "PASS" if regressions == [] and new_pass == len(new_rows) else "FAIL",
           f"{new_pass}/{len(new_rows)} PASS after wave 2; wave-1 baseline "
           f"{sum(1 for row in old_rows if row['status'] == 'PASS')}/"
           f"{len(old_rows)} PASS; unchanged={unchanged}; regressions={regressions}",
           {"rows": [{key: row[key] for key in ("id", "name", "status", "actual")}
                     for row in new_rows]})
    record("catalogue unchanged (no re-scan required)",
           "PASS" if len(new_data["indexed"]) == 862 and len(new_data["series_rows"]) == 81
           else "FAIL",
           f"{len(new_data['indexed'])} works, {len(new_data['series_rows'])} series "
           f"rows on the wave-2 binary; scan artifacts untouched "
           f"(cold updated={ (new_data['cold'] or {}).get('updated') }, "
           f"errors={(new_data['cold'] or {}).get('errors') })")

    admin = client.Api(args.origin, args.state)
    if not admin.load_session():
        raise SystemExit("no admin session in state")

    # ---- series list: keyset paging + count + fields ----
    listed = []
    cursor = None
    pages = 0
    page_sizes = []
    while pages < 20:
        path = "/api/v1/series?limit=10" + (
            "&cursor=" + urllib.parse.quote(cursor) if cursor else "")
        page = admin.get_json(path)
        items = page.get("items") or []
        listed.extend(items)
        page_sizes.append(len(items))
        pages += 1
        cursor = page.get("next_cursor")
        if not cursor:
            break
    ids = [item["id"] for item in listed]
    required_fields = {"id", "library_id", "title", "work_count", "cover_work_id",
                       "cover_url", "media_types", "formats", "updated_at"}
    missing_fields = sorted({field for item in listed for field in required_fields
                             if field not in item})
    def sort_key(title):
        # Mirrors the server's `sort_title` derivation: case-folded, leading
        # article stripped — the index is ordered by sort_title, not display title.
        value = " ".join(str(title or "").casefold().split())
        for article in ("the ", "a ", "an "):
            if value.startswith(article):
                return value[len(article):]
        return value

    titles = [item["title"] for item in listed]
    sorted_ok = all(sort_key(left) <= sort_key(right)
                    for left, right in zip(titles, titles[1:]))
    record("GET /api/v1/series keyset paging over the real catalogue",
           "PASS" if len(listed) == 81 and len(set(ids)) == 81 and not missing_fields
           else "FAIL",
           f"{len(listed)} series over {pages} pages of limit=10 "
           f"(sizes {page_sizes}); unique={len(set(ids))}; "
           f"missing fields={missing_fields}; ordered={sorted_ok}",
           {"first": listed[:3], "page_sizes": page_sizes})
    record("series list is ordered by sort title",
           "PASS" if sorted_ok else "FAIL",
           f"first={titles[:3]}, last={titles[-2:]}")

    by_title = {compare.norm(item["title"]): item for item in listed}
    expected_counts = {"tokyo ghoul": 145, "centuria": 108, "the boxer": 133}
    counts_detail = {}
    for title, expected in expected_counts.items():
        item = by_title.get(title)
        counts_detail[title] = (item or {}).get("work_count")
    record("real series work counts (Tokyo Ghoul/Centuria/The Boxer)",
           "PASS" if all(counts_detail.get(title) == count
                         for title, count in expected_counts.items()) else "FAIL",
           json.dumps(counts_detail), {"counts": counts_detail})

    # ---- Tokyo Ghoul detail ordering ----
    tokyo = by_title.get("tokyo ghoul")
    ordering = {}
    if tokyo:
        detail = admin.get_json(f"/api/v1/series/{tokyo['id']}?limit=200")
        series = detail.get("series") or {}
        works = detail.get("works") or []
        orders = [work.get("series_order") for work in works]
        numeric = [float(value) for value in orders if value is not None]
        ascending = all(left <= right for left, right in zip(numeric, numeric[1:]))
        first_ten = [work.get("series_order") for work in works[:10]]
        titles_ten = [work.get("title") for work in works[:10]]
        ordering = {"series": {key: series.get(key) for key in
                               ("id", "title", "work_count", "library_id",
                                "media_types", "formats", "cover_url")},
                    "works": len(works), "next_cursor": detail.get("next_cursor"),
                    "orders": numeric, "ascending": ascending,
                    "first_ten_orders": first_ten,
                    "first_ten_titles": titles_ten}
        has_one = 1.0 in numeric
        has_one_five = 1.5 in numeric
        has_two = 2.0 in numeric
        ordered_123 = ([index for index, value in enumerate(numeric)
                        if value == 1.0][:1] + [index for index, value in
                                                 enumerate(numeric) if value == 1.5][:1]
                       + [index for index, value in enumerate(numeric)
                          if value == 2.0][:1])
        positions_ok = len(ordered_123) == 3 and ordered_123 == sorted(ordered_123)
        record("GET /api/v1/series/{id} Tokyo Ghoul ordering (1, 1.5, 2, …)",
               "PASS" if (series.get("work_count") == 145 and len(works) == 145
                          and ascending and positions_ok and has_one
                          and has_one_five and has_two) else "FAIL",
               f"work_count={series.get('work_count')}, page works={len(works)}, "
               f"ascending={ascending}, first ten orders={first_ten}, "
               f"series fields ok={bool(series.get('id') and series.get('title'))}",
               {"ordering": {key: ordering[key] for key in
                             ("series", "works", "next_cursor", "ascending",
                              "first_ten_orders", "first_ten_titles")}})

    # ---- Centuria + Boxer detail sizes ----
    for title, expected in (("centuria", 108), ("the boxer", 133)):
        item = by_title.get(title)
        if not item:
            record(f"series detail {title}", "FAIL", "series missing from list")
            continue
        detail = admin.get_json(f"/api/v1/series/{item['id']}?limit=200")
        works = detail.get("works") or []
        record(f"series detail {title} returns its {expected} works",
               "PASS" if len(works) == expected else "FAIL",
               f"{len(works)} works (series.work_count="
               f"{(detail.get('series') or {}).get('work_count')})")

    # ---- 404 / 401 / cursor-kind replay ----
    unknown = "/api/v1/series/does-not-exist"
    try:
        admin.get_json(unknown)
        unknown_status = 200
    except client.ApiError as error:
        unknown_status = error.status
    anon = client.Api(args.origin, args.state)
    anon.cookie = None
    anon.csrf = None
    try:
        anon.get_json("/api/v1/series")
        anon_list = 200
    except client.ApiError as error:
        anon_list = error.status
    try:
        anon.get_json(f"/api/v1/series/{tokyo['id']}" if tokyo else unknown)
        anon_detail = 200
    except client.ApiError as error:
        anon_detail = error.status
    record("series API statuses (unknown 404, anonymous 401)",
           "PASS" if (unknown_status == 404 and anon_list == 401
                      and anon_detail == 401) else "FAIL",
           f"unknown={unknown_status}, anonymous list={anon_list}, "
           f"anonymous detail={anon_detail}")
    cursor_replay = None
    if tokyo:
        try:
            listing = admin.get_json("/api/v1/series?limit=2")
            cursor = listing.get("next_cursor")
            admin.get_json(f"/api/v1/series/{tokyo['id']}?cursor="
                           f"{urllib.parse.quote(cursor)}")
            cursor_replay = 200
        except client.ApiError as error:
            cursor_replay = error.status
    record("series-list cursor cannot be replayed on the works page",
           "PASS" if cursor_replay == 400 else "FAIL",
           f"cross-endpoint cursor replay -> HTTP {cursor_replay} (want 400)")

    # ---- ACL-limited account ----
    acl_user = "verify-acl"
    acl_password = "verify-acl-pw-1"
    created = None
    try:
        created = admin.post_json(
            "/api/v1/admin/accounts",
            json.dumps({"username": acl_user, "display_name": "Verify ACL",
                        "password": acl_password, "role": "user",
                        "libraries": [{"library_id": "mangas", "can_read": True}]}))
    except client.ApiError as error:
        if error.status != 409:
            raise
    try:
        acl = login_as(args.origin, acl_user, acl_password)
    except RuntimeError:
        # A previous run deactivated the temp account (login refuses inactive
        # accounts): reactivate + re-grant + reset its password, then log in.
        accounts = admin.get_json("/api/v1/admin/accounts").get("accounts") or []
        acl_id = next((row["id"] for row in accounts
                       if row.get("username") == acl_user), None)
        if not acl_id:
            raise
        admin.request("PATCH", f"/api/v1/admin/accounts/{acl_id}",
                      body=json.dumps({"is_active": True, "password": acl_password,
                                       "libraries": [{"library_id": "mangas",
                                                      "can_read": True}]}))
        acl = login_as(args.origin, acl_user, acl_password)
    acl_series = acl.get_json("/api/v1/series?limit=100")
    acl_items = acl_series.get("items") or []
    acl_libraries = sorted({item["library_id"] for item in acl_items})
    novels_series = next((item for item in listed
                          if item["library_id"] == "novels"), None)
    acl_novels_status = 200
    if novels_series:
        try:
            acl.get_json(f"/api/v1/series/{novels_series['id']}")
        except client.ApiError as error:
            acl_novels_status = error.status
    acl_tokyo_status = None
    if tokyo:
        try:
            acl.get_json(f"/api/v1/series/{tokyo['id']}")
            acl_tokyo_status = 200
        except client.ApiError as error:
            acl_tokyo_status = error.status
    record("ACL-limited account sees only its library's series",
           "PASS" if (set(acl_libraries) == {"mangas"} and acl_novels_status == 404
                      and acl_tokyo_status == 200
                      and len(acl_items) == 15) else "FAIL",
           f"{len(acl_items)} series, libraries={acl_libraries}; "
           f"novels-series detail={acl_novels_status} (want 404); "
           f"mangas-series detail={acl_tokyo_status} (want 200)",
           {"acl_series": len(acl_items), "libraries": acl_libraries})
    # Neutralise the temporary account (no delete endpoint): deactivate + revoke.
    # `created` is None when the account already existed (409 on re-run), so the
    # id comes from the ACL login's own account view.
    account_id = (created or {}).get("account", {}).get("id") \
        or (acl.account or {}).get("id")
    if account_id:
        try:
            admin.request("PATCH", f"/api/v1/admin/accounts/{account_id}",
                          body=json.dumps({"is_active": False, "libraries": []}))
        except client.ApiError as error:
            print(f"cleanup warning: {error}")

    payload = {
        "generated_at": __import__("time").time(),
        "head": "0c1f6b1",
        "checks": checks,
        "series": {"total": len(listed), "page_sizes": page_sizes,
                   "tokyo_ghoul": ordering},
        "acceptance": {
            "new_pass": new_pass,
            "new_total": len(new_rows),
            "regressions": regressions,
            "rows": new_rows,
            "old_rows": [{key: row[key] for key in ("id", "name", "status", "actual")}
                         for row in old_rows],
            "old_pass": sum(1 for row in old_rows if row["status"] == "PASS"),
            "old_total": len(old_rows),
        },
    }
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(payload, handle, indent=1)
    print(json.dumps({"checks": len(checks),
                      "pass": sum(1 for row in checks if row["status"] == "PASS"),
                      "fail": sum(1 for row in checks if row["status"] != "PASS")}))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
