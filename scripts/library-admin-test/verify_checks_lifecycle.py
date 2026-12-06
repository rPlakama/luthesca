#!/usr/bin/env python3
"""LIBUI task-50 — lifecycle checks 4–6: configured-root re-seed / restart persistence and the delete cascade."""

import json
import os
import signal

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
# Check 5 — configured rows are read-only (before restart)
# ---------------------------------------------------------------------------

def phase_check5a(state):
    set_group("5-configured")
    admin = state["admin"]
    fixtures = state["fixtures"]

    configured_scan, attempts = trigger_scan(admin, "configured-shelf")
    check("configured env.yaml root can still be scanned (202)",
          configured_scan.status == 202, {"status": configured_scan.status,
                                          "attempts": attempts})
    configured = wait_library(admin, "configured-shelf",
                              lambda lib: lib.get("work_count") == 1
                              and bool(lib.get("last_scan_at")),
                              label="configured scan")
    check("configured scan indexes its 1 CBZ work",
          configured.get("work_count") == 1, {"work_count": configured.get("work_count")})
    snapshot = admin_libraries(admin).json
    row = find_library_json(snapshot, "configured-shelf")

    patch = admin.send("PATCH", "/api/v1/admin/libraries/configured-shelf",
                       {"name": "Hijacked"})
    delete = admin.send("DELETE", "/api/v1/admin/libraries/configured-shelf")
    check("PATCH on a configured (env.yaml) library is 409 configured_library",
          patch.status == 409 and patch.error_code() == "configured_library",
          {"status": patch.status, "code": patch.error_code()})
    check("DELETE on a configured (env.yaml) library is 409 configured_library",
          delete.status == 409 and delete.error_code() == "configured_library",
          {"status": delete.status, "code": delete.error_code()})
    after = find_library(admin_libraries(admin), "configured-shelf")
    check("configured row is untouched by the rejected writes (name/enabled/paths)",
          after.get("name") == "Configured Shelf"
          and after.get("enabled") is True
          and after.get("paths") == [fixtures["configured_library"]]
          and after.get("configured") is True,
          {key: after.get(key) for key in ("name", "enabled", "paths", "configured")})
    check("admin list marks the env.yaml root configured:true",
          row is not None and row.get("configured") is True, {"id": "configured-shelf"})


# ---------------------------------------------------------------------------
# Check 4 — restart persistence + configured re-seed
# ---------------------------------------------------------------------------

def phase_check4_reseed(server, state):
    set_group("4-restart")
    origin = state["origin"]
    # Fresh admin session: a UI-login earlier in the run rotates old sessions.
    admin = Client(origin, "admin")
    admin.login("admin", ADMIN_PASSWORD)
    state["admin"] = admin
    fixtures = state["fixtures"]

    before = admin_libraries(admin).json
    before_manga = find_library_json(before, "manga-shelf")
    before_novel = find_library_json(before, "novel-shelf")
    files_before = {name: sha256_file(path) for name, path in fixtures["files"].items()}

    stopped = server.stop(signal.SIGTERM)
    check("SIGTERM shutdown exits 0 (graceful)", stopped["exit_code"] == 0, stopped)
    save_json("check4-before-restart.json", before)

    # Tamper the DB-managed row? No: DB-managed roots must persist verbatim.
    # Tamper the *configured* row instead: startup must re-apply env.yaml.
    tamper = tamper_library_db(state, [
        "UPDATE library_roots SET name='Tampered Name', enabled=0 "
        "WHERE id='configured-shelf'",
    ])
    check("configured row tampered in library.db before restart (simulated drift)",
          tamper["configured_row"]["name"] == "Tampered Name"
          and tamper["configured_row"]["enabled"] == 0,
          tamper["configured_row"])

    server.start(origin)
    new_admin = Client(origin, "admin")
    state["admin"] = new_admin
    login_after = new_admin.login("admin", ADMIN_PASSWORD)
    check("server restarts on the same data dir/env.yaml and admin can sign in",
          login_after.status == 200,
          {"start": server.starts, "log": server.log_path})
    after = admin_libraries(new_admin).json
    after_manga = find_library_json(after, "manga-shelf")
    after_novel = find_library_json(after, "novel-shelf")
    after_configured = find_library_json(after, "configured-shelf")
    check("DB-managed library survives restart with its work_count and works",
          after_manga is not None and after_manga.get("configured") is False
          and after_manga.get("work_count") == before_manga.get("work_count") == 2,
          {"before": {k: before_manga.get(k) for k in
                      ("id", "work_count", "configured", "enabled")},
           "after": after_manga})
    check("edited DB-managed library survives restart (name/media/paths/works)",
          after_novel is not None and after_novel.get("name") == "Novels & Short Fiction"
          and after_novel.get("media_type") == "book"
          and after_novel.get("work_count") == before_novel.get("work_count") == 2,
          {"after": {k: after_novel.get(k) for k in
                     ("name", "media_type", "paths", "work_count")}})
    works, _ = manifest_works(new_admin)
    surviving_libraries = sorted({item.get("library_id") for item in (works or [])})
    check("catalog still lists the surviving works after restart",
          len(works or []) >= 3 and "manga-shelf" in surviving_libraries
          and "novel-shelf" in surviving_libraries,
          {"works": len(works or []), "libraries": surviving_libraries})
    check("startup re-applies the env.yaml definition for the configured root",
          after_configured is not None and after_configured.get("configured") is True
          and after_configured.get("name") == "Configured Shelf"
          and after_configured.get("enabled") is True
          and after_configured.get("paths") == [fixtures["configured_library"]],
          {key: after_configured.get(key) for key in
           ("name", "enabled", "paths", "configured", "work_count")})

    editable = new_admin.send("PATCH", "/api/v1/admin/libraries/novel-shelf",
                              {"name": "Novels & Short Fiction v2"})
    check("DB-managed library is still editable after restart (PATCH 200)",
          editable.status == 200
          and ((editable.json or {}).get("library") or {}).get("name")
          == "Novels & Short Fiction v2", editable.short())
    with open(fixtures["env_yaml"], encoding="utf-8") as handle:
        env_text = handle.read()
    check("env.yaml does not list the DB-managed ids (config file unchanged)",
          "manga-shelf" not in env_text and "novel-shelf" not in env_text,
          {"env_yaml": fixtures["env_yaml"]})
    files_after = {name: sha256_file(path) for name, path in fixtures["files"].items()}
    check("library fixture files are byte-identical after restart (read-only)",
          files_before == files_after, {"files": sorted(files_before)})
    save_json("check4-after-restart.json", after)

    # Delete the configured row entirely: startup must re-seed it from env.yaml.
    server.stop(signal.SIGTERM)
    deleted = tamper_library_db(state, [
        "DELETE FROM library_roots WHERE id='configured-shelf'",
    ])
    check("configured row deleted from library.db (re-seed precondition)",
          deleted["configured_row"] is None, {"configured_row": deleted["configured_row"]})
    server.start(origin)
    new_admin = Client(origin, "admin")
    state["admin"] = new_admin
    new_admin.login("admin", ADMIN_PASSWORD)
    after = admin_libraries(new_admin).json
    rescanned = find_library_json(after, "configured-shelf")
    check("startup re-creates the deleted configured root from env.yaml",
          rescanned is not None and rescanned.get("configured") is True
          and rescanned.get("name") == "Configured Shelf"
          and rescanned.get("paths") == [fixtures["configured_library"]],
          rescanned)
    save_json("check4-reseed.json", after)


# ---------------------------------------------------------------------------
# Check 6 — DELETE: works_removed, catalog, files, restart, grants
# ---------------------------------------------------------------------------


def phase_check6_delete(server, state):
    set_group("6-delete")
    admin = state["admin"]
    reader = state["reader"]
    fixtures = state["fixtures"]

    manga = find_library(admin_libraries(admin), "manga-shelf")
    works_before, _ = manifest_works(admin)
    manga_works = [item for item in (works_before or [])
                   if item.get("library_id") == "manga-shelf"]
    files_before = {name: sha256_file(path) for name, path in fixtures["files"].items()}
    check("delete precondition: manga-shelf has 2 catalogued works",
          manga is not None and manga.get("work_count") == 2
          and len(manga_works) == 2,
          {"work_count": manga and manga.get("work_count"),
           "listed_works": len(manga_works)})

    deleted = admin.send("DELETE", "/api/v1/admin/libraries/manga-shelf")
    body = deleted.json or {}
    check("DELETE returns 200 {deleted:true, works_removed:2}",
          deleted.status == 200 and body.get("deleted") is True
          and body.get("works_removed") == 2, deleted.short())
    check("works_removed equals the actual number of catalogued works",
          body.get("works_removed") == len(manga_works),
          {"works_removed": body.get("works_removed"), "actual": len(manga_works)})
    catalog = admin.get("/api/v1/libraries")
    check("deleted library disappears from GET /api/v1/libraries",
          all(row.get("id") != "manga-shelf"
              for row in (catalog.json or {}).get("libraries", [])),
          {"libraries": [row.get("id") for row in
                         (catalog.json or {}).get("libraries", [])]})
    works_after, _ = manifest_works(admin)
    manga_left = [item for item in (works_after or [])
                  if item.get("library_id") == "manga-shelf"]
    check("catalog no longer contains any manga-shelf works",
          manga_left == [] and len(works_after or []) == len(works_before or []) - 2,
          {"works_before": len(works_before or []),
           "works_after": len(works_after or []),
           "manga_left": len(manga_left)})
    deleted_detail = admin.get(f"/api/v1/works/{manga_works[0]['id']}")
    check("deleted works are 404 through the catalog API",
          deleted_detail.status == 404, {"status": deleted_detail.status})
    files_after = {name: sha256_file(path) for name, path in fixtures["files"].items()}
    check("files on disk are untouched by DELETE (sha256 identical)",
          files_before == files_after,
          {"files": {name: files_after[name][:16] for name in files_after}})
    second_delete = admin.send("DELETE", "/api/v1/admin/libraries/manga-shelf")
    check("second DELETE is 404 not_found",
          second_delete.status == 404 and second_delete.error_code() == "not_found",
          {"status": second_delete.status, "code": second_delete.error_code()})

    # Grants for the deleted root are gone (admin account view + reader token).
    accounts = admin.get("/api/v1/admin/accounts")
    reader_view = next((entry for entry in
                        (accounts.json or {}).get("accounts", [])
                        if entry.get("id") == state["reader_id"]), None)
    check("the deleted library's account grants are gone",
          reader_view is not None
          and all(grant.get("library_id") != "manga-shelf"
                  for grant in reader_view.get("libraries", [])),
          {"reader_grants": reader_view and reader_view.get("libraries")})
    reader_after = Client(state["origin"], "reader")
    reader_after.login("libui-reader", READER_PASSWORD)
    reader_libraries = reader_after.get("/api/v1/libraries")
    check("reader sees no library/work after the grant was cascaded away",
          reader_libraries.status == 200
          and reader_libraries.json.get("libraries") == [],
          {"libraries": reader_libraries.json.get("libraries")})

    # Restart: deleted root must not resurrect.
    stopped = server.stop(signal.SIGTERM)
    check("SIGTERM before delete-persistence restart exits 0",
          stopped["exit_code"] == 0, stopped)
    server.start(state["origin"])
    state["admin"] = Client(state["origin"], "admin")
    state["admin"].login("admin", ADMIN_PASSWORD)
    final = admin_libraries(state["admin"]).json
    ids = sorted(row.get("id") for row in final.get("libraries", []))
    check("deleted library does not resurrect after restart",
          "manga-shelf" not in ids and ids == ["configured-shelf", "novel-shelf"],
          {"libraries": ids})
    works_final, _ = manifest_works(state["admin"])
    check("deleted library's works stay gone after restart",
          all(item.get("library_id") != "manga-shelf"
              for item in (works_final or [])),
          {"works": len(works_final or [])})
    files_final = {name: sha256_file(path) for name, path in fixtures["files"].items()}
    check("files on disk are still untouched after the restart",
          files_before == files_final, {"files": len(files_final)})
    save_json("check6-after-delete.json", {"admin_libraries": final,
                                           "works": len(works_final or [])})


