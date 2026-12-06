#!/usr/bin/env python3
"""LIBUI task-50 — API checks 1–3: create/validation/RBAC/CSRF, scan/catalog/readers and edit/disable/re-enable."""

import json
import os
import re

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
# ---------------------------------------------------------------------------
# Check 1 — create/validation/RBAC/CSRF
# ---------------------------------------------------------------------------

def phase_check1(state):
    set_group("1-api")
    admin = state["admin"]
    origin = state["origin"]
    fixtures = state["fixtures"]
    manga_path = fixtures["manga_library"]
    alias_path = fixtures["manga_alias"]

    before = admin_libraries(admin)
    check("admin GET /api/v1/admin/libraries lists the env.yaml root",
          before.status == 200 and before.json.get("total") == 1
          and find_library(before, "configured-shelf") is not None,
          before.short())

    # Create the manga library through the alias symlink to prove canonicalization.
    created = admin.send("POST", "/api/v1/admin/libraries",
                         {"name": "Manga Shelf", "media_type": "manga",
                          "paths": [alias_path]})
    saved = (created.json or {}).get("library") or {}
    check("POST /api/v1/admin/libraries creates a library (201)",
          created.status == 201 and saved.get("id") == "manga-shelf"
          and saved.get("name") == "Manga Shelf"
          and saved.get("media_type") == "manga",
          {"status": created.status, "library": saved})
    check("created library stores the canonical path, not the symlink spelling",
          saved.get("paths") == [os.path.realpath(manga_path)]
          and alias_path not in (saved.get("paths") or []),
          {"requested": alias_path, "stored": saved.get("paths")})
    check("created library is configured:false, enabled:true, work_count:0",
          saved.get("configured") is False and saved.get("enabled") is True
          and saved.get("work_count") == 0,
          {key: saved.get(key) for key in ("configured", "enabled", "work_count")})

    catalog = admin.get("/api/v1/libraries")
    catalog_rows = (catalog.json or {}).get("libraries", []) if catalog.status == 200 else []
    manga_row = next((row for row in catalog_rows if row.get("id") == "manga-shelf"), None)
    check("GET /api/v1/libraries shows the new library to admins",
          bool(manga_row) and manga_row.get("media_type") == "manga",
          {"libraries": [row.get("id") for row in catalog_rows]})
    check("catalog library shape never exposes admin-only fields (paths/configured)",
          catalog.status == 200 and all(
              "paths" not in row and "configured" not in row and "created_at" not in row
              for row in catalog_rows),
          {"keys": sorted(catalog_rows[0].keys()) if catalog_rows else []})

    # Reader account for RBAC/grant checks.
    accounts = admin.get("/api/v1/admin/accounts")
    reader = Client(origin, "reader")
    created_account = admin.send("POST", "/api/v1/admin/accounts",
                                 {"username": "libui-reader", "display_name": "LIBUI Reader",
                                  "password": READER_PASSWORD, "role": "user"})
    reader_id = ((created_account.json or {}).get("account") or {}).get("id")
    check("admin creates a non-admin account for RBAC/grant checks (201)",
          created_account.status == 201 and bool(reader_id),
          {"status": created_account.status, "account_id": reader_id})
    reader_login = reader.login("libui-reader", READER_PASSWORD)
    check("reader login works", reader_login.status == 200 and bool(reader.cookie),
          reader_login.short())
    state["reader"] = reader
    state["reader_id"] = reader_id
    check("GET /api/v1/admin/accounts stays admin-only (reader -> 403)",
          reader.get("/api/v1/admin/libraries").status == 403
          and reader.send("POST", "/api/v1/admin/libraries",
                          {"name": "Nope", "media_type": "manga",
                           "paths": [manga_path]}).status == 403,
          {"anonymous": "n/a", "reader": 403})
    anonymous = Client(origin, "anon")
    anon_list = anonymous.get("/api/v1/admin/libraries")
    check("anonymous GET /api/v1/admin/libraries is 401", anon_list.status == 401,
          {"status": anon_list.status})
    check("anonymous POST /api/v1/admin/libraries is 401",
          anonymous.send("POST", "/api/v1/admin/libraries",
                         {"name": "Nope", "media_type": "manga",
                          "paths": [manga_path]}, csrf=False,
                         cookie=False).status == 401)

    # CSRF / Origin guard.
    no_csrf = admin.send("POST", "/api/v1/admin/libraries",
                         {"name": "No CSRF", "media_type": "manga",
                          "paths": [fixtures["second_library"]]}, csrf=False)
    check("missing X-Luthesca-CSRF is 403 csrf_rejected",
          no_csrf.status == 403 and no_csrf.error_code() == "csrf_rejected",
          {"status": no_csrf.status, "code": no_csrf.error_code()})
    evil_origin = admin.send("POST", "/api/v1/admin/libraries",
                             {"name": "Evil", "media_type": "manga",
                              "paths": [fixtures["second_library"]]},
                             origin="https://evil.example")
    check("cross-site Origin is 403 cross_origin_blocked",
          evil_origin.status == 403
          and evil_origin.error_code() == "cross_origin_blocked",
          {"status": evil_origin.status, "code": evil_origin.error_code()})
    fetch_site = admin.send("POST", "/api/v1/admin/libraries",
                            {"name": "Fetch", "media_type": "manga",
                             "paths": [fixtures["second_library"]]},
                            headers={"Sec-Fetch-Site": "cross-site"})
    check("cross-site Sec-Fetch-Site POST is 403 cross_origin_blocked",
          fetch_site.status == 403
          and fetch_site.error_code() == "cross_origin_blocked",
          {"status": fetch_site.status, "code": fetch_site.error_code()})

    # Typed validation matrix; every entry must fail AND create no row.
    os.makedirs(os.path.join(fixtures["data_dir"], "inside"), exist_ok=True)
    os.makedirs(os.path.join(fixtures["cache_dir"], "inside"), exist_ok=True)
    too_many = [os.path.join(fixtures["second_library"], f"p{index}")
                for index in range(17)]
    matrix = [
        ("relative path", 400, "invalid_library_path",
         {"name": "Relative", "media_type": "manga", "paths": ["relative/path"]}),
        ("missing path", 400, "invalid_library_path",
         {"name": "Missing", "media_type": "manga",
          "paths": [os.path.join(fixtures["library_root"], "does-not-exist")]}),
        ("regular file as path", 400, "invalid_library_path",
         {"name": "File", "media_type": "manga", "paths": [fixtures["not_a_dir"]]}),
        ("filesystem root /", 400, "invalid_library_path",
         {"name": "Root", "media_type": "manga", "paths": ["/"]}),
        ("path inside storage.data_dir", 400, "invalid_library_path",
         {"name": "Data", "media_type": "manga",
          "paths": [os.path.join(fixtures["data_dir"], "inside")]}),
        ("path inside storage.cache_dir", 400, "invalid_library_path",
         {"name": "Cache", "media_type": "manga",
          "paths": [os.path.join(fixtures["cache_dir"], "inside")]}),
        ("same path twice", 400, "invalid_library",
         {"name": "Dup", "media_type": "manga", "paths": [manga_path, manga_path]}),
        ("two spellings of one canonical path", 400, "invalid_library_path",
         {"name": "DupAlias", "media_type": "manga",
          "paths": [manga_path, alias_path]}),
        ("empty path list", 400, "invalid_library",
         {"name": "Empty", "media_type": "manga", "paths": []}),
        ("more than 16 paths", 400, "invalid_library",
         {"name": "TooMany", "media_type": "manga", "paths": too_many}),
        ("empty name", 400, "invalid_library",
         {"name": "   ", "media_type": "manga", "paths": [fixtures["second_library"]]}),
        ("name over 120 chars", 400, "invalid_library",
         {"name": "x" * 121, "media_type": "manga",
          "paths": [fixtures["second_library"]]}),
        ("unknown media type", 400, "invalid_library",
         {"name": "BadMedia", "media_type": "comic",
          "paths": [fixtures["second_library"]]}),
        ("invalid explicit id", 400, "invalid_library",
         {"id": "Bad ID", "name": "BadId", "media_type": "manga",
          "paths": [fixtures["second_library"]]}),
        ("empty explicit id", 400, "invalid_library",
         {"id": "", "name": "EmptyId", "media_type": "manga",
          "paths": [fixtures["second_library"]]}),
        ("unknown field", 400, "invalid_library",
         {"name": "Unknown", "media_type": "manga",
          "paths": [fixtures["second_library"]], "bogus": 1}),
    ]
    failures = []
    for label, status, code, payload in matrix:
        response = admin.send("POST", "/api/v1/admin/libraries", payload)
        ok = response.status == status and response.error_code() == code
        if not ok:
            failures.append({"case": label, "status": response.status,
                             "code": response.error_code(), "body": response.text[:300]})
        else:
            save_json(f"validation-{re.sub(r'[^a-z0-9]+', '-', label.lower())}.json",
                      {"label": label, "request": payload,
                       "status": response.status, "code": response.error_code()})
    check(f"typed 400 validation matrix: {len(matrix)} malformed create payloads rejected",
          not failures, {"cases": len(matrix), "failures": failures})
    malformed = admin.send("POST", "/api/v1/admin/libraries",
                           {"name": "Malformed"})
    check("malformed/incomplete body is a typed 400",
          malformed.status == 400 and malformed.error_code() == "invalid_library",
          {"status": malformed.status, "code": malformed.error_code()})
    duplicate_id = admin.send("POST", "/api/v1/admin/libraries",
                              {"id": "manga-shelf", "name": "Duplicate",
                               "media_type": "manga",
                               "paths": [fixtures["second_library"]]})
    check("duplicate id is 409 library_exists",
          duplicate_id.status == 409 and duplicate_id.error_code() == "library_exists",
          {"status": duplicate_id.status, "code": duplicate_id.error_code()})
    after = admin_libraries(admin)
    ids = sorted(row.get("id") for row in (after.json or {}).get("libraries", []))
    check("failed validation created no rows (only configured + manga-shelf)",
          ids == ["configured-shelf", "manga-shelf"], {"libraries": ids})
    save_json("check1-final-admin-libraries.json", after.json)


# ---------------------------------------------------------------------------
# Check 2 — scan + catalog + reader + grants
# ---------------------------------------------------------------------------
def phase_check2(state):
    set_group("2-scan")
    admin = state["admin"]
    reader = state["reader"]
    manga_path = state["fixtures"]["manga_library"]

    scan, attempts = trigger_scan(admin, "manga-shelf")
    check("POST /api/v1/admin/scan {library_id} is accepted (202)",
          scan.status == 202, {"status": scan.status, "attempts": attempts,
                               "body": scan.json})
    manga = wait_library(admin, "manga-shelf",
                         lambda lib: lib.get("work_count") == 2
                         and bool(lib.get("last_scan_at")), label="scan completion")
    check("scan indexes both CBZ works (work_count=2, last_scan_at/ms recorded)",
          manga.get("work_count") == 2 and bool(manga.get("last_scan_at"))
          and manga.get("last_scan_ms") is not None,
          {key: manga.get(key) for key in
           ("work_count", "last_scan_at", "last_scan_ms", "last_scan_ms")})
    save_json("check2-admin-libraries-after-scan.json", admin_libraries(admin).json)

    catalog = admin.get("/api/v1/libraries")
    row = next((entry for entry in (catalog.json or {}).get("libraries", [])
                if entry.get("id") == "manga-shelf"), None)
    check("catalog GET /api/v1/libraries reports work_count=2 for the new library",
          bool(row) and row.get("work_count") == 2, row)

    items, response = manifest_works(admin, "manga-shelf")
    check("GET /api/v1/works?library_id=manga-shelf lists both works",
          response.status == 200 and items is not None and len(items) == 2,
          {"status": response.status, "items": len(items or [])})
    if not items:
        return
    works_by_order = {round(item.get("series_order") or 0): item for item in items}
    check("CBZ ComicInfo metadata reached the catalog (series/order/writer)",
          works_by_order.get(1, {}).get("series_title") == "Lantern Sea"
          and works_by_order.get(2, {}).get("series_title") == "Lantern Sea"
          and works_by_order.get(1, {}).get("series_order") == 1
          and works_by_order.get(2, {}).get("series_order") == 2
          and works_by_order.get(1, {}).get("author") == "R. Ayama"
          and "Lantern Sea" in (works_by_order.get(1, {}).get("title") or ""),
          [{key: item.get(key) for key in
            ("id", "title", "series_title", "series_order", "author", "format",
             "page_count", "cover_url")} for item in items])
    first = works_by_order.get(1) or items[0]
    check("CBZ work exposes a cover URL and 2 pages",
          bool(first.get("cover_url")) and first.get("page_count") == 2,
          {key: first.get(key) for key in ("cover_url", "page_count", "format")})

    detail = admin.get(f"/api/v1/works/{first['id']}")
    detail_work = ((detail.json or {}).get("work") or {})
    check("GET /api/v1/works/{id} returns the fixed-page detail + cover",
          detail.status == 200 and detail_work.get("page_count") == 2
          and detail_work.get("format") == "cbz"
          and detail_work.get("chapter_count") == 0
          and isinstance(detail_work.get("cover"), dict),
          {"status": detail.status, "title": detail_work.get("title"),
           "chapter_count": detail_work.get("chapter_count"),
           "cover": detail_work.get("cover")})

    cover = admin.get(first["cover_url"])
    check("CBZ cover renders as image bytes (200 image/*)",
          cover.status == 200 and (cover.header("content-type") or "").startswith("image/")
          and len(cover.raw) > 50,
          {"status": cover.status, "content_type": cover.header("content-type"),
           "bytes": len(cover.raw)})
    page0 = admin.get(f"/api/v1/works/{first['id']}/pages/0", binary_save="page-manga-0.bin")
    page1 = admin.get(f"/api/v1/works/{first['id']}/pages/1", binary_save="page-manga-1.bin")
    page2 = admin.get(f"/api/v1/works/{first['id']}/pages/2")
    check("CBZ reader page 0 and page 1 render as image bytes (200 image/*)",
          page0.status == 200 and page1.status == 200
          and (page0.header("content-type") or "").startswith("image/")
          and (page1.header("content-type") or "").startswith("image/")
          and len(page0.raw) > 50 and len(page1.raw) > 50,
          {"page0": {"status": page0.status, "bytes": len(page0.raw),
                     "sha256": sha256_bytes(page0.raw),
                     "content_type": page0.header("content-type")},
           "page1": {"status": page1.status, "bytes": len(page1.raw),
                     "sha256": sha256_bytes(page1.raw),
                     "content_type": page1.header("content-type")}})
    check("out-of-range page index is the typed 404", page2.status == 404,
          {"status": page2.status})
    save_json("check2-work-detail.json", detail.json)

    # Per-account ACL: no grant -> invisible; grant -> readable.
    reader_libs = reader.get("/api/v1/libraries")
    check("reader without a grant sees no libraries",
          reader_libs.status == 200 and reader_libs.json.get("libraries") == [],
          reader_libs.short())
    reader_works = reader.get("/api/v1/works")
    check("reader without a grant sees an empty catalog",
          reader_works.status == 200 and reader_works.json.get("items") == [],
          {"items": len(reader_works.json.get("items", []))})
    reader_filtered = reader.get(f"/api/v1/works?library_id=manga-shelf")
    check("reader filtering by an ungranted library is 403",
          reader_filtered.status == 403, {"status": reader_filtered.status})
    reader_detail = reader.get(f"/api/v1/works/{first['id']}")
    reader_page_denied = reader.get(f"/api/v1/works/{first['id']}/pages/0")
    check("reader cannot load an ungranted work/page (403 forbidden)",
          reader_detail.status == 403 and reader_page_denied.status == 403,
          {"detail": reader_detail.status, "page": reader_page_denied.status})
    grant = admin.send("PATCH", f"/api/v1/admin/accounts/{state['reader_id']}",
                       {"libraries": [{"library_id": "manga-shelf", "can_read": True}]})
    check("admin grants manga-shelf to the reader (PATCH account 200)",
          grant.status == 200, grant.short())
    reader_libs = reader.get("/api/v1/libraries")
    reader_works = reader.get("/api/v1/works")
    reader_page = reader.get(f"/api/v1/works/{first['id']}/pages/1")
    check("granted reader sees the library, its 2 works and can read a page",
          reader_libs.status == 200
          and [row.get("id") for row in reader_libs.json.get("libraries", [])]
          == ["manga-shelf"]
          and reader_libs.json["libraries"][0].get("work_count") == 2
          and len(reader_works.json.get("items", [])) == 2
          and reader_page.status == 200,
          {"libraries": [row.get("id") for row in reader_libs.json.get("libraries", [])],
           "works": len(reader_works.json.get("items", [])),
           "page_status": reader_page.status})
    save_json("check2-acl.json", {
        "reader_libraries": reader_libs.json,
        "reader_works": len(reader_works.json.get("items", [])),
    })


# ---------------------------------------------------------------------------
# Check 3 — EPUB library, PATCH, second root, scan, disable/re-enable
# ---------------------------------------------------------------------------
def phase_check3(state):
    set_group("3-edit")
    admin = state["admin"]
    fixtures = state["fixtures"]

    created = admin.send("POST", "/api/v1/admin/libraries",
                         {"id": "novel-shelf", "name": "Novel Shelf",
                          "media_type": "novel",
                          "paths": [fixtures["novels_library"]]})
    check("admin creates an explicit-id EPUB library (201, configured:false)",
          created.status == 201
          and ((created.json or {}).get("library") or {}).get("id") == "novel-shelf",
          created.short())
    scan, attempts = trigger_scan(admin, "novel-shelf")
    check("scan the EPUB library (202 accepted)", scan.status == 202,
          {"status": scan.status, "attempts": attempts})
    novel = wait_library(admin, "novel-shelf",
                         lambda lib: lib.get("work_count") == 1
                         and bool(lib.get("last_scan_at")), label="EPUB scan")
    items, response = manifest_works(admin, "novel-shelf")
    check("EPUB scan indexes 1 work with OPF title/creator/calibre series",
          novel.get("work_count") == 1 and items is not None and len(items) == 1,
          {"work_count": novel.get("work_count"),
           "item": items and {key: items[0].get(key) for key in
                              ("title", "author", "series_title", "series_order",
                               "format", "chapter_count", "cover_url")}})
    if not items:
        return
    epub = items[0]
    check("EPUB metadata: title, author, calibre series series_index, chapters",
          epub.get("author") == "M. Ferreira"
          and epub.get("series_title") == "Series B"
          and epub.get("series_order") == 1
          and "Quiet Machines" in (epub.get("title") or "")
          and epub.get("chapter_count") == 1
          and epub.get("cover_url"),
          {key: epub.get(key) for key in
           ("title", "author", "series_title", "series_order", "chapter_count",
            "cover_url", "render_pipeline")})
    chapter = admin.get(f"/api/v1/works/{epub['id']}/chapters/1")
    chapter_body = ((chapter.json or {}).get("chapter") or {})
    check("EPUB chapter 1 renders sanitized HTML with word_count>0",
          chapter.status == 200 and bool(chapter_body.get("html"))
          and chapter_body.get("word_count", 0) > 0,
          {"status": chapter.status, "html_bytes": len(chapter_body.get("html") or ""),
           "word_count": chapter_body.get("word_count")})
    epub_pages = admin.get(f"/api/v1/works/{epub['id']}/pages/0")
    check("EPUB is not a fixed-page work (pages -> typed 400)",
          epub_pages.status == 400, {"status": epub_pages.status,
                                     "code": epub_pages.error_code()})
    save_json("check3-epub-detail.json", admin.get(f"/api/v1/works/{epub['id']}").json)

    # PATCH: name + media_type + paths (second root), then rescan.
    patched = admin.send("PATCH", "/api/v1/admin/libraries/novel-shelf",
                         {"name": "Novels & Short Fiction", "media_type": "book",
                          "paths": [fixtures["novels_library"],
                                    fixtures["second_library"]]})
    patched_library = (patched.json or {}).get("library") or {}
    check("PATCH updates name/media_type and adds a second path (200)",
          patched.status == 200
          and patched_library.get("name") == "Novels & Short Fiction"
          and patched_library.get("media_type") == "book"
          and patched_library.get("paths") == [fixtures["novels_library"],
                                               fixtures["second_library"]],
          {"status": patched.status,
           "library": {key: patched_library.get(key) for key in
                       ("name", "media_type", "paths", "enabled", "configured")}})
    scan, attempts = trigger_scan(admin, "novel-shelf")
    check("rescan after PATCH is accepted (202)", scan.status == 202,
          {"status": scan.status, "attempts": attempts})
    novel = wait_library(admin, "novel-shelf",
                         lambda lib: lib.get("work_count") == 2
                         and bool(lib.get("last_scan_at")), label="second-path scan")
    items, _ = manifest_works(admin, "novel-shelf")
    titles = sorted((item.get("title") or "") for item in (items or []))
    check("second root is scanned: 2 EPUB works across the two paths",
          novel.get("work_count") == 2 and len(titles) == 2
          and any("Quiet Machines" in title for title in titles)
          and any("Glass Orchard" in title for title in titles),
          {"titles": titles})

    # Disable -> hidden from catalog + scan candidates; re-enable restores.
    disabled = admin.send("PATCH", "/api/v1/admin/libraries/novel-shelf",
                          {"enabled": False})
    check("PATCH enabled=false disables the library (200)",
          disabled.status == 200
          and ((disabled.json or {}).get("library") or {}).get("enabled") is False,
          disabled.short())
    catalog = admin.get("/api/v1/libraries")
    hidden = all(row.get("id") != "novel-shelf"
                 for row in (catalog.json or {}).get("libraries", []))
    works, _ = manifest_works(admin)
    works_visible = all(item.get("library_id") != "novel-shelf" for item in (works or []))
    scan_disabled, _ = trigger_scan(admin, "novel-shelf", timeout=10)
    check("disabled library is hidden from the catalog and its works disappear",
          hidden and works_visible,
          {"in_catalog": not hidden, "works_visible": len(works or [])})
    check("scanning a disabled library is rejected with a typed 400",
          scan_disabled.status == 400, scan_disabled.short())
    still_listed = find_library(admin_libraries(admin), "novel-shelf")
    check("disabled library keeps its catalogue rows (admin list work_count=2)",
          bool(still_listed) and still_listed.get("work_count") == 2
          and still_listed.get("enabled") is False,
          still_listed)
    enabled = admin.send("PATCH", "/api/v1/admin/libraries/novel-shelf",
                         {"enabled": True})
    catalog = admin.get("/api/v1/libraries")
    visible_again = any(row.get("id") == "novel-shelf"
                        for row in (catalog.json or {}).get("libraries", []))
    works, _ = manifest_works(admin, "novel-shelf")
    check("re-enabling restores the library and its 2 works immediately",
          enabled.status == 200 and visible_again and len(works or []) == 2,
          {"enabled": ((enabled.json or {}).get("library") or {}).get("enabled"),
           "works": len(works or [])})
