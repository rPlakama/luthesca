#!/usr/bin/env python3
"""Build the capture matrix JSON for the Luthesca UI-audit niri screenshot harness.

Invoked by scripts/ui-audit/capture.sh; lives in scripts/ui-audit/lib/ so the
shell entry point stays under the repository's 800-LOC modularity budget.
Args: <state.json> <base_url> <work_dir> <groups csv>
Prints the path of the written matrix.json.
"""

import json
import sys

state_file, base_url, work_dir, groups_filter = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
state = json.load(open(state_file, encoding="utf-8"))
catalog = state.get("catalog") or {}
pick = catalog.get("pick") or {}
admin_user = state.get("admin_user") or "admin"
admin_password = state.get("admin_password") or "luthesca-dev"
search_query = pick.get("search_query") or "lantern"

groups = {
    "desktop": {
        "width": 1440,
        "height": 900,
        "cdp_port": 9300,
        "captures": [
            {"name": "desktop-light-login", "theme": "light", "expect_theme": "light", "path": "/login",
             "expect_path": "/login", "expect_title": "Sign in", "palette": "resting",
             "description": "Pre-auth sign-in screen (desktop, light)",
             "steps": [{"op": "theme", "value": "light"}, {"op": "navigate", "path": "/login"},
                       {"op": "applyTheme", "value": "light"}],
             "waits": [{"label": "login-form", "expr": "!!document.querySelector('#login-username')"}]},
        ],
    },
    "full": {"width": 1536, "height": 960, "cdp_port": 9310, "captures": []},
    "mobile": {"width": 390, "height": 844, "cdp_port": 9320, "captures": []},
}

auth_capture = {"name": "_ensure-auth", "steps": [{"op": "ensureAuth", "username": admin_user, "password": admin_password}]}


def resting(name, theme, path, expect_path, expect_title, description, waits, palette="resting"):
    return {
        "name": name,
        "theme": theme,
        "expect_theme": theme,
        "path": path,
        "expect_path": expect_path,
        "expect_title": expect_title,
        "palette": palette,
        "description": description,
        "steps": [{"op": "theme", "value": theme}, {"op": "navigate", "path": path},
                  {"op": "applyTheme", "value": theme}],
        "waits": waits,
    }


def hero(title):
    return f"document.querySelector('.series-hero__title')?.textContent?.trim() === {json.dumps(title)}"


def route_wait(selector):
    return [{"label": selector, "expr": f"!!document.querySelector({json.dumps(selector)})"}]


desktop = groups["desktop"]["captures"]
desktop += [
    resting("desktop-light-home", "light", "/", "/", "Home",
            "Home dashboard: continue reading + recent additions (desktop, light)",
            [{"label": "page-title", "expr": "document.querySelector('.page-title')?.textContent?.trim() === 'Home'"},
             {"label": "work-cards", "expr": "document.querySelectorAll('.work-card').length > 0"}]),
    resting("desktop-light-library", "light", "/library", "/library", "Library",
            "Virtualized library grid with media-type filter chips (desktop, light)",
            [{"label": "grid", "expr": "document.querySelectorAll('.virtual-grid .work-card').length > 0"}]),
    resting("desktop-light-work", "light", f"/works/{pick.get('detail_work_id')}", f"/works/{pick.get('detail_work_id')}", "Title",
            f"Work detail (2-pane split): {pick.get('detail_work_title')} (desktop, light)",
            [{"label": "hero", "expr": hero(pick.get("detail_work_title"))}]),
    resting("desktop-light-series", "light", f"/series/{pick.get('series_work_id')}", f"/series/{pick.get('series_work_id')}", "Title",
            f"Series/work detail: {pick.get('series_work_title')} (desktop, light)",
            [{"label": "hero", "expr": hero(pick.get("series_work_title"))}]),
    resting("desktop-light-reader-text", "light", f"/reader/{pick.get('text_work_id')}?chapter=2",
            f"/reader/{pick.get('text_work_id')}", pick.get('text_work_title') or "Reader",
            f"Reflowable novel reader: {pick.get('text_work_title')} chapter 2 (desktop, light)",
            [{"label": "novel-prose", "expr": "(document.querySelector('.novel-prose')?.innerText || '').trim().length > 80"},
             {"label": "novel-title", "expr": f"(document.querySelector('.novel-reader__title')?.textContent || '').trim() === {json.dumps(pick.get('text_work_title'))}"},
             {"label": "novel-hud", "expr": "!!document.querySelector('.novel-hud')"}]),
    resting("desktop-light-reader-pages", "light", f"/reader/{pick.get('pages_work_id')}",
            f"/reader/{pick.get('pages_work_id')}", pick.get('pages_work_title') or "Reader",
            f"Fixed-page manga reader: {pick.get('pages_work_title')} (desktop, light)",
            [{"label": "manga-reader", "expr": "!!document.querySelector('.manga-reader')"},
             {"label": "manga-title", "expr": f"(document.querySelector('.manga-reader__title')?.textContent || '').trim() === {json.dumps(pick.get('pages_work_title'))}"},
             {"label": "manga-counter", "expr": "/\\d+\\s*\\/\\s*\\d+/.test(document.querySelector('.manga-reader__counter')?.textContent || '')"}]),
    resting("desktop-light-collections", "light", "/collections", "/collections", "Collections",
            "Collections index with seeded collections (desktop, light)",
            [{"label": "cards", "expr": "document.querySelectorAll('.settings-card').length >= 3"}]),
    resting("desktop-light-history", "light", "/history", "/history", "History",
            "Reading history from seeded progress (desktop, light)",
            [{"label": "rows", "expr": "document.querySelectorAll('.settings-card').length >= 2"}]),
    resting("desktop-light-admin", "light", "/admin", "/admin", "Admin console",
            "Admin console: accounts/libraries/scan/diagnostics tabs (desktop, light)",
            [{"label": "table", "expr": "!!document.querySelector('.data-table')"}]),
    resting("desktop-light-settings", "light", "/settings", "/settings", "Settings",
            "Settings: appearance, M3 palette knobs, reading presets, cache (desktop, light)",
            [{"label": "grid", "expr": "!!document.querySelector('.settings-grid')"}]),
    {
        "name": "desktop-light-search",
        "theme": "light",
        "expect_theme": "light",
        "path": "/",
        "expect_path": "/",
        "expect_title": "Home",
        "palette": "resting",
        "description": "Search overlay open with hybrid search results (desktop, light)",
        "steps": [{"op": "theme", "value": "light"}, {"op": "navigate", "path": "/"},
                  {"op": "applyTheme", "value": "light"}, {"op": "openSearch", "query": search_query}],
        "waits": [{"label": "results", "expr": "document.querySelectorAll('#search-results .search-result').length >= 1", "timeoutMs": 25000}],
    },
    {
        "name": "desktop-light-account-menu",
        "theme": "light",
        "expect_theme": "light",
        "path": "/",
        "expect_path": "/",
        "expect_title": "Home",
        "palette": "resting",
        "description": "Account switcher rounded menu open (desktop, light)",
        "steps": [{"op": "theme", "value": "light"}, {"op": "navigate", "path": "/"},
                  {"op": "applyTheme", "value": "light"}, {"op": "openAccountMenu"}],
        "waits": [],
    },
    {
        "name": "desktop-light-dialog",
        "theme": "light",
        "expect_theme": "light",
        "path": "/",
        "expect_path": "/",
        "expect_title": "Home",
        "palette": "resting",
        "description": "Account switcher <dialog> open (desktop, light)",
        "steps": [{"op": "theme", "value": "light"}, {"op": "navigate", "path": "/"},
                  {"op": "applyTheme", "value": "light"}, {"op": "openAccountDialog"}],
        "waits": [],
    },
    {
        "name": "desktop-light-series-adaptive",
        "theme": "light",
        "path": f"/series/{pick.get('series_work_id')}",
        "expect_path": f"/series/{pick.get('series_work_id')}",
        "expect_title": "Title",
        "expect_theme": "light",
        "palette": "cover-adaptive",
        "description": "Cover-adaptive M3 palette on a series detail page (light resting base)",
        "steps": [{"op": "theme", "value": "light"},
                  {"op": "navigate", "path": f"/series/{pick.get('series_work_id')}"}],
        "waits": [{"label": "hero", "expr": hero(pick.get("series_work_title"))},
                  {"label": "palette", "expr": "(() => { const r=document.documentElement; return r.classList.contains('palette-motion') && Array.from(r.style).some(n=>n.startsWith('--md-sys-color-')) })()", "timeoutMs": 25000}],
    },
    resting("desktop-dark-home", "dark", "/", "/", "Home",
            "Home dashboard (desktop, dark theme)", [{"label": "work-cards", "expr": "document.querySelectorAll('.work-card').length > 0"}]),
    resting("desktop-dark-library", "dark", "/library", "/library", "Library",
            "Library grid (desktop, dark theme)", [{"label": "grid", "expr": "document.querySelectorAll('.virtual-grid .work-card').length > 0"}]),
    {
        "name": "desktop-dark-series-adaptive",
        "theme": "dark",
        "path": f"/series/{pick.get('series_work_id')}",
        "expect_path": f"/series/{pick.get('series_work_id')}",
        "expect_title": "Title",
        "expect_theme": "dark",
        "palette": "cover-adaptive",
        "description": "Cover-adaptive M3 palette on a series detail page (dark base)",
        "steps": [{"op": "theme", "value": "dark"},
                  {"op": "navigate", "path": f"/series/{pick.get('series_work_id')}"}],
        "waits": [{"label": "hero", "expr": hero(pick.get("series_work_title"))},
                  {"label": "palette", "expr": "(() => { const r=document.documentElement; return r.classList.contains('palette-motion') && Array.from(r.style).some(n=>n.startsWith('--md-sys-color-')) })()", "timeoutMs": 25000}],
    },
]

groups["full"]["captures"] = [
    resting("full-light-library", "light", "/library", "/library", "Library",
            "Library grid at the full 1536x960 logical output size (light)",
            [{"label": "grid", "expr": "document.querySelectorAll('.virtual-grid .work-card').length > 0"}]),
    resting("full-dark-home", "dark", "/", "/", "Home",
            "Home dashboard at the full 1536x960 logical output size (dark)",
            [{"label": "work-cards", "expr": "document.querySelectorAll('.work-card').length > 0"}]),
]

groups["mobile"]["captures"] = [
    resting("mobile-light-home", "light", "/", "/", "Home",
            "Home dashboard at 390x844 (compact/navigation-bar layout, light)",
            [{"label": "work-cards", "expr": "document.querySelectorAll('.work-card').length > 0"}]),
    resting("mobile-light-library", "light", "/library", "/library", "Library",
            "Library grid at 390x844 (compact, light)",
            [{"label": "grid", "expr": "document.querySelectorAll('.virtual-grid .work-card').length > 0"}]),
    resting("mobile-light-series", "light", f"/series/{pick.get('series_work_id')}",
            f"/series/{pick.get('series_work_id')}", "Title",
            f"Series detail stacked layout at 390x844: {pick.get('series_work_title')}",
            [{"label": "hero", "expr": hero(pick.get("series_work_title"))}]),
    resting("mobile-light-reader-pages", "light", f"/reader/{pick.get('pages_work_id')}",
            f"/reader/{pick.get('pages_work_id')}", pick.get('pages_work_title') or "Reader",
            "Fixed-page manga reader at 390x844 (mobile tap-zone HUD)",
            [{"label": "manga-reader", "expr": "!!document.querySelector('.manga-reader')"},
             {"label": "manga-counter", "expr": "/\\d+\\s*\\/\\s*\\d+/.test(document.querySelector('.manga-reader__counter')?.textContent || '')"}]),
    {
        "name": "mobile-light-search",
        "theme": "light",
        "expect_theme": "light",
        "path": "/",
        "expect_path": "/",
        "expect_title": "Home",
        "palette": "resting",
        "description": "Search overlay open (mobile full-screen dialog, light)",
        "steps": [{"op": "theme", "value": "light"}, {"op": "navigate", "path": "/"},
                  {"op": "openSearch", "query": search_query}],
        "waits": [{"label": "results", "expr": "document.querySelectorAll('#search-results .search-result').length >= 1", "timeoutMs": 25000}],
    },
    {
        "name": "mobile-light-dialog",
        "theme": "light",
        "expect_theme": "light",
        "path": "/",
        "expect_path": "/",
        "expect_title": "Home",
        "palette": "resting",
        "description": "Account switcher dialog (adaptive bottom sheet on compact width, light)",
        "steps": [{"op": "theme", "value": "light"}, {"op": "navigate", "path": "/"},
                  {"op": "openAccountDialog"}],
        "waits": [],
    },
    resting("mobile-dark-home", "dark", "/", "/", "Home",
            "Home dashboard at 390x844 (compact, dark theme)",
            [{"label": "work-cards", "expr": "document.querySelectorAll('.work-card').length > 0"}]),
]

selected = {}
for group in groups_filter.split(","):
    group = group.strip()
    if not group:
        continue
    if group not in groups:
        raise SystemExit(f"unknown capture group: {group}")
    selected[group] = groups[group]

# Make every filename unambiguous: <group>-<width>x<height>-<theme>-<state>.
for group_name, group_spec in selected.items():
    prefix = f"{group_name}-"
    for capture in group_spec["captures"]:
        rest = capture["name"][len(prefix):] if capture["name"].startswith(prefix) else capture["name"]
        capture["name"] = f"{group_name}-{group_spec['width']}x{group_spec['height']}-{rest}"
        # Deterministically re-apply the capture theme AFTER navigation (the
        # account's server-side prefs.theme is re-applied during session
        # restore and would otherwise override the boot-time storage hint).
        if capture.get("expect_theme") and not any(step.get("op") == "applyTheme" for step in capture["steps"]):
            capture["steps"].append({"op": "applyTheme", "value": capture["expect_theme"]})
        # Work/series detail views apply the cover-adaptive palette on mount, so
        # their body background legitimately differs from the resting token.
        if str(capture.get("path", "")).startswith(("/works/", "/series/")):
            capture["assert_background"] = False
            # The palette map is selected from the *current* theme when the view
            # mounts; re-dispatch the route after applyTheme so a light capture
            # really uses the light cover palette (and vice versa).
            capture["steps"].append({"op": "rerender"})
        capture.setdefault("overlay", capture["name"].split("-")[-1] in ("search", "menu", "dialog"))
        if capture["overlay"]:
            capture["allowed_overlays"] = []

captures = {"_ensure-auth": auth_capture}
for group_spec in selected.values():
    for capture in group_spec["captures"]:
        captures[capture["name"]] = capture

matrix = {
    "schema": 1,
    "base_url": base_url,
    "captures": captures,
    "groups": selected,
}
path = f"{work_dir}/matrix.json"
json.dump(matrix, open(path, "w", encoding="utf-8"), indent=1)
print(path)
