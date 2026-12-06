#!/usr/bin/env python3
"""Finalise docs/ui-audit/screenshots/screenshots.json from the capture manifest.

Invoked by scripts/ui-audit/capture.sh. Args:
  <manifest.jsonl> <screenshots.json> <base_url> <state.json>
Also prunes stale PNGs in the output directory that are not in the manifest.
"""

import datetime
import json
import os
import sys

manifest_path, output_path, base_url, state_file = sys.argv[1:5]
entries = []
if os.path.exists(manifest_path):
    with open(manifest_path, encoding="utf-8") as handle:
        for line in handle:
            line = line.strip()
            if line:
                entries.append(json.loads(line))
state = {}
try:
    state = json.load(open(state_file, encoding="utf-8"))
except (OSError, json.JSONDecodeError):
    pass
catalog = state.get("catalog") or {}
pick = catalog.get("pick") or {}
document = {
    "schema": 1,
    "tool": "luthesca-ui-audit-capture",
    "generated_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    "base_url": base_url,
    "demo": {
        "state_file": state_file,
        "works_count": catalog.get("works_count"),
        "seeded_at": catalog.get("seeded_at"),
        "pick": pick,
    },
    "environment": {
        "wayland_compositor": "niri",
        "output": "eDP-1 1536x960 logical @ scale 1.25",
        "capture_method": "niri msg action screenshot-window -> Wayland clipboard (wl-paste) -> "
                          "crop to the opaque window content (pngcheck.py)",
        "device_scale_factor": 1.25,
        "chromium": os.environ.get("CHROMIUM_BIN", "chromium"),
        "notes": "PNG dimensions are logical viewport x 1.25 (Wayland buffer scale); "
                 "the logical viewport is recorded per entry.",
    },
    "count": len(entries),
    "entries": entries,
}
with open(output_path, "w", encoding="utf-8") as handle:
    json.dump(document, handle, indent=2)
    handle.write("\n")
print(f"[capture] wrote {len(entries)} entries to {output_path}")

# Optional stale-artifact prune (only enabled for a full-matrix run so a
# partial `--groups` capture never deletes screenshots from other viewports).
if len(sys.argv) > 5 and sys.argv[5] == "prune":
    output_dir = os.path.dirname(os.path.abspath(output_path))
    keep = {entry["file"] for entry in entries}
    removed = []
    if os.path.isdir(output_dir):
        for name in sorted(os.listdir(output_dir)):
            if not name.endswith(".png") or name in keep:
                continue
            candidate = os.path.join(output_dir, name)
            if os.path.isfile(candidate):
                os.remove(candidate)
                removed.append(name)
    if removed:
        print(f"[capture] pruned {len(removed)} stale screenshot(s): {', '.join(removed[:6])}{'...' if len(removed) > 6 else ''}")
