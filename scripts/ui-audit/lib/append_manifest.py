#!/usr/bin/env python3
"""Append one capture record (PNG stats + CDP verification) to the manifest.

Invoked by scripts/ui-audit/capture.sh. Args:
  <manifest.jsonl> <name> <route> <viewport_name> <width> <height>
  <theme> <palette> <description> <pngcheck-report.json> <cdp-status.json>
"""

import datetime
import json
import sys

(manifest, name, route, viewport_name, width, height, theme, palette, description,
 report_json, status_json) = sys.argv[1:12]
report = json.load(open(report_json, encoding="utf-8"))
status = json.load(open(status_json, encoding="utf-8")) if status_json else {}
final = status.get("final") or {}


def entry_theme(value):
    return value


entry = {
    "file": report["output"].split("/")[-1],
    "route": route,
    "url_path": final.get("pathname") or route,
    "viewport": {
        "name": viewport_name,
        "width": int(width),
        "height": int(height),
        "logical": f"{width}x{height}",
    },
    "theme": theme,
    "palette": palette,
    "description": description,
    "taken_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    "png": {
        "width": report["png_size"][0],
        "height": report["png_size"][1],
        "device_scale_factor": report["scale"],
        "bytes": report.get("bytes"),
        "sha256": report.get("sha256"),
    },
    "window": {
        "raw_capture_size": report["raw_size"],
        "content_rect": report["content_rect"],
    },
    "verification": {
        "document_title": final.get("title"),
        "pathname": final.get("pathname"),
        "theme_attr": final.get("themeAttr"),
        "signed_in": final.get("signedIn"),
        "palette_applied": bool(final.get("paletteMotion") and final.get("inlinePalette")),
        "adaptive_ok": final.get("adaptiveOk"),
        "body_background": final.get("bodyBackground"),
        "expected_background": final.get("expectedBackground"),
        "background_ok": final.get("backgroundOk"),
        "theme_asserted": final.get("backgroundOk") is not False and (final.get("themeAttr") == theme),
        "reader_pipeline": final.get("readerPipeline"),
        "device_pixel_ratio": final.get("devicePixelRatio"),
        "overlays": final.get("overlays") or [],
        "mismatches": status.get("mismatches") or [],
    },
    "quality": report.get("quality"),
    "capture_method": "niri msg action screenshot-window (Wayland clipboard, cropped to opaque window content)",
}
with open(manifest, "a", encoding="utf-8") as handle:
    handle.write(json.dumps(entry) + "\n")
