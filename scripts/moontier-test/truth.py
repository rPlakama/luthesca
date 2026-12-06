#!/usr/bin/env python3
"""Independent expected-metadata extractor for the moontier collection.

Reads the *files* (never the Luthesca databases) and derives what a correct
catalog should persist, mirroring the documented container semantics:

* CBZ  — ComicInfo.xml `<Title>/<Series>/<Number>/<Volume>/<Writer>/<Summary>`,
         title falls back to the file stem, pages = sequential raster entries.
* CBR  — same, via `unrar lb` / `unrar p` (read-only listing/extraction).
* EPUB — OPF `dc:title`, `dc:creator`, `dc:language`, `dc:description`,
         `dc:subject`, `meta calibre:series*` / `belongs-to-collection`,
         chapter count = linear HTML spine items, cover = declared cover item.
* PDF  — `mutool info` page count + document metadata.
* TXT/MD/HTML/other text — title from content heuristics where cheap (the
         server falls back to the file stem); chapter split is not mirrored.

The output is deliberately an independent oracle: exact matches are reported
as coverage, mismatches are surfaced as candidate metadata gaps for manual
review (never assumed bugs on their own).

Usage:
  python3 truth.py build --out truth.json \
      --library mangas:/path/root:manga [--library ...] [--skip-pdf] [--sample N]
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
import zipfile
from xml.etree import ElementTree

# Mirrors SCAN_EXTENSIONS/FORMAT_MATRIX (formats/types.rs).
FORMAT_BY_EXT = {
    "cbz": "cbz", "zip": "generic_zip",
    "cbr": "cbr", "rar": "generic_rar",
    "cb7": "cb7", "7z": "generic_7z",
    "cbt": "cbt", "tar": "generic_tar",
    "pdf": "pdf", "xps": "xps", "oxps": "xps",
    "djvu": "djvu", "djv": "djvu",
    "epub": "epub", "fb2": "fb2",
    "mobi": "mobi", "azw": "mobi", "azw3": "azw3", "kf8": "mobi",
    "html": "html", "htm": "html", "xhtml": "html",
    "txt": "txt", "md": "md", "markdown": "md",
    "docx": "docx", "odt": "odt", "rtf": "rtf",
}
RASTER_EXTS = {"jpg", "jpeg", "png", "webp", "avif", "gif", "jxl", "bmp", "tif", "tiff"}
# Extensions fd does not discover at all (not in SCAN_EXTENSIONS).
NEVER_DISCOVERED = {"sh", "py", "sqlite3", "json", "js", "toml", "yml", "yaml", "db"}


def extension(path):
    _stem, dot, ext = os.path.basename(path).rpartition(".")
    return ext.lower() if dot else ""


def clean(text):
    return re.sub(r"\s+", " ", text or "").strip()


def xml_local(tag):
    return tag.rsplit("}", 1)[-1]


def parse_comic_info(payload):
    """ComicInfo.xml -> subset the catalog surfaces (title/series/order/author/summary)."""
    info = {}
    try:
        root = ElementTree.fromstring(payload)
    except ElementTree.ParseError:
        return info
    for child in root.iter():
        name = xml_local(child.tag)
        value = clean(child.text)
        if not value:
            continue
        if name in ("Title", "Series", "Number", "Volume", "Summary",
                    "Language"):
            info.setdefault(name.lower(), value)
        elif name in ("Writer", "Penciller"):
            info.setdefault("author", value)
        elif name in ("Genre", "Tags"):
            info.setdefault("genres", []).extend(
                part.strip() for part in value.split(",") if part.strip())
    return info


def comic_info_to_expected(info):
    """Map parsed ComicInfo fields onto the oracle schema."""
    expected = {}
    for source, target in (("title", "title"), ("series", "series"),
                           ("summary", "summary"), ("language", "language"),
                           ("author", "author"), ("genres", "tags")):
        value = info.get(source)
        if value:
            expected[target] = value
    order = info.get("number") or info.get("volume")
    if order:
        try:
            expected["series_order"] = float(order)
        except ValueError:
            pass
    return expected


# ---------------------------------------------------------------------------
# CBZ / CBR
# ---------------------------------------------------------------------------
def inspect_zip_archive(path):
    expected = {}
    with zipfile.ZipFile(path) as archive:
        names = [item.filename for item in archive.infolist() if not item.is_dir()]
        expected["page_count"] = sum(1 for name in names if extension(name) in RASTER_EXTS)
        comic_info = next((name for name in names
                           if os.path.basename(name.replace("\\", "/")).lower()
                           == "comicinfo.xml"), None)
        if comic_info:
            expected.update(comic_info_to_expected(
                parse_comic_info(archive.read(comic_info))))
            expected["has_comic_info"] = True
        else:
            expected["has_comic_info"] = False
    return expected


def inspect_rar_archive(path):
    expected = {}
    listing = subprocess.run(["unrar", "lb", "-p-", path], capture_output=True,
                             timeout=300, check=False)
    names = [line for line in listing.stdout.decode("utf-8", "replace").splitlines()
             if line.strip()]
    if listing.returncode not in (0, 1):
        raise RuntimeError(f"unrar lb rc={listing.returncode}: "
                           f"{listing.stderr.decode('utf-8', 'replace')[:200]}")
    expected["page_count"] = sum(1 for name in names if extension(name) in RASTER_EXTS)
    comic_info = next((name for name in names
                       if os.path.basename(name.replace("\\", "/")).lower()
                       == "comicinfo.xml"), None)
    expected["has_comic_info"] = bool(comic_info)
    if comic_info:
        extracted = subprocess.run(["unrar", "p", "-p-", "-inul", path, comic_info],
                                   capture_output=True, timeout=300, check=False)
        expected.update(comic_info_to_expected(
            parse_comic_info(extracted.stdout)))
    return expected


# ---------------------------------------------------------------------------
# EPUB
# ---------------------------------------------------------------------------
def inspect_epub(path):
    expected = {"has_comic_info": False}
    with zipfile.ZipFile(path) as archive:
        container = ElementTree.fromstring(archive.read("META-INF/container.xml"))
        rootfile = next((element.get("full-path") for element in container.iter()
                         if xml_local(element.tag) == "rootfile" and element.get("full-path")),
                        None)
        if not rootfile:
            raise RuntimeError("container.xml has no rootfile")
        package = ElementTree.fromstring(archive.read(rootfile))
        base = os.path.dirname(rootfile)

    manifest = {}
    spine = []
    metadata = package.find("{*}metadata") or package.find("metadata")
    if metadata is None:
        for element in package.iter():
            if xml_local(element.tag) == "metadata":
                metadata = element
                break
    for element in metadata.iter() if metadata is not None else []:
        name = xml_local(element.tag)
        attrs = element.attrib
        if name == "title" and "title" not in expected:
            expected["title"] = clean(element.text)
        elif name == "creator":
            expected.setdefault("authors", []).append(clean(element.text))
        elif name == "language" and "language" not in expected:
            expected["language"] = clean(element.text).lower()
        elif name == "description" and "summary" not in expected:
            expected["summary"] = clean(element.text)
        elif name == "subject":
            expected.setdefault("tags", []).append(clean(element.text))
        elif name == "meta":
            meta_name = (attrs.get("name") or "").lower()
            prop = (attrs.get("property") or "").lower()
            value = clean(attrs.get("content") or element.text)
            if meta_name == "calibre:series" and value:
                expected.setdefault("series", value)
            elif meta_name == "calibre:series_index" and value:
                try:
                    expected["series_order"] = float(value)
                except ValueError:
                    pass
            elif prop == "belongs-to-collection" and value:
                expected.setdefault("series", value)
            elif prop == "group-position" and value:
                try:
                    expected["series_order"] = float(value)
                except ValueError:
                    pass
            elif prop == "rendition:layout" and value.lower() == "pre-paginated":
                expected["fixed_layout"] = True
            elif prop == "dcterms:modified" and name == "meta":
                pass
            elif meta_name == "cover" and value:
                expected["cover_meta_id"] = value

    for element in package.iter():
        local = xml_local(element.tag)
        if local == "item":
            manifest[element.get("id")] = {
                "href": element.get("href") or "",
                "media_type": (element.get("media-type") or "").lower(),
                "properties": (element.get("properties") or "").lower(),
            }
        elif local == "itemref":
            spine.append({"idref": element.get("idref"),
                          "linear": (element.get("linear") or "yes").lower() != "no"})
    expected["authors"] = [author for author in expected.get("authors", []) if author]
    expected["tags"] = [tag for tag in expected.get("tags", []) if tag]

    linear = [item for item in spine if item["linear"]] or spine
    chapter_count = 0
    for itemref in linear:
        item = manifest.get(itemref["idref"]) or {}
        href = item.get("href", "")
        media_type = item.get("media_type", "")
        if "html" in media_type or href.lower().endswith((".xhtml", ".html", ".htm")):
            chapter_count += 1
    expected["chapter_count"] = chapter_count
    expected["has_cover"] = any(
        item.get("properties") == "cover-image"
        or item["href"].lower().endswith((".jpg", ".jpeg", ".png", ".webp"))
        and expected.get("cover_meta_id") == item_id
        for item_id, item in manifest.items())
    return expected


# ---------------------------------------------------------------------------
# PDF
# ---------------------------------------------------------------------------
def inspect_pdf(path):
    expected = {"has_comic_info": False}
    result = subprocess.run(["mutool", "info", path], capture_output=True,
                            timeout=120, check=False)
    output = (result.stdout + result.stderr).decode("utf-8", "replace")
    match = re.search(r"^Pages:\s*(\d+)", output, re.MULTILINE)
    if match:
        expected["page_count"] = int(match.group(1))
    for label, key in (("Title", "title"), ("Author", "author")):
        match = re.search(rf"^{label}:\s*(.+)$", output, re.MULTILINE)
        if match:
            expected[key] = clean(match.group(1))
    return expected


# ---------------------------------------------------------------------------
# plain text / markup fallbacks
# ---------------------------------------------------------------------------
def inspect_plain(path, format_id):
    expected = {"has_comic_info": False, "chapter_count": None}
    try:
        with open(path, "rb") as handle:
            head = handle.read(64 * 1024)
        text = head.decode("utf-8", "replace")
        for label, key in (("title", "title"), ("author", "author")):
            match = re.search(rf"(?im)^{label}\s*:\s*(.+)$", text)
            if match:
                expected[key] = clean(match.group(1))
    except OSError:
        pass
    return expected


# ---------------------------------------------------------------------------
# walk + build
# ---------------------------------------------------------------------------
def walk_media(root):
    media = []
    skipped = []
    errors = []
    for base, dirs, names in os.walk(root, followlinks=False):
        dirs.sort()
        for name in sorted(names):
            path = os.path.join(base, name)
            if not os.path.isfile(path) or os.path.islink(path):
                continue
            ext = extension(path)
            format_id = FORMAT_BY_EXT.get(ext)
            rel = os.path.relpath(path, root)
            if format_id is None:
                if ext in RASTER_EXTS:
                    skipped.append({"path": path, "rel": rel, "ext": ext,
                                    "reason": "raster image (img_dir grouping not implemented)"})
                elif ext in NEVER_DISCOVERED:
                    skipped.append({"path": path, "rel": rel, "ext": ext,
                                    "reason": "extension not discovered by fd (SCAN_EXTENSIONS)"})
                else:
                    skipped.append({"path": path, "rel": rel, "ext": ext,
                                    "reason": "unknown extension"})
                continue
            media.append({"path": path, "rel": rel, "ext": ext, "format": format_id,
                          "size": os.path.getsize(path)})
    return media, skipped, errors


def build_truth(libraries, skip_pdf, sample):
    started = time.time()
    result = {"generated_at": time.time(), "libraries": {}, "expected": [],
              "skipped": [], "errors": [], "pdf_available": False}
    for library_id, root, media_type in libraries:
        if not os.path.isdir(root):
            result["libraries"][library_id] = {"root": root, "readable": False}
            continue
        readable = os.access(root, os.R_OK | os.X_OK)
        media, skipped, _errors = walk_media(root)
        if sample:
            media = media[:sample]
        for entry in skipped:
            entry["library"] = library_id
            result["skipped"].append(entry)
        counts = {}
        for index, item in enumerate(media):
            format_id = item["format"]
            counts[format_id] = counts.get(format_id, 0) + 1
            record = {
                "path": item["path"],
                "rel": item["rel"],
                "library": library_id,
                "media_type": media_type,
                "format": format_id,
                "size": item["size"],
                "folder": item["rel"].split(os.sep)[0] if os.sep in item["rel"] else None,
            }
            with open(item["path"], "rb") as handle:
                magic = handle.read(8)
            if format_id in ("cbz", "cbr"):
                if magic.startswith(b"PK"):
                    record["format"] = format_id = "cbz"
                elif magic.startswith(b"Rar!"):
                    record["format"] = format_id = "cbr"
            try:
                if format_id == "cbz":
                    expected = inspect_zip_archive(item["path"])
                elif format_id == "cbr":
                    expected = inspect_rar_archive(item["path"])
                elif format_id == "epub":
                    expected = inspect_epub(item["path"])
                    if expected.get("fixed_layout"):
                        record["pipeline"] = "pages"
                        record["format"] = "epub_fxl"
                    else:
                        record["pipeline"] = "text"
                elif format_id == "pdf":
                    expected = inspect_pdf(item["path"]) if not skip_pdf else {}
                    result["pdf_available"] = "page_count" in expected
                elif format_id in ("txt", "md", "html"):
                    expected = inspect_plain(item["path"], format_id)
                else:
                    expected = {}
                record.update(expected)
            except Exception as error:  # noqa: BLE001 - one bad file must not stop the sweep
                record["extract_error"] = f"{type(error).__name__}: {error}"[:300]
                result["errors"].append({"path": item["path"],
                                         "error": record["extract_error"]})
            if not record.get("title"):
                record["title"] = os.path.splitext(os.path.basename(item["path"]))[0]
            if "pipeline" not in record:
                record["pipeline"] = ("pages" if format_id in
                                      ("cbz", "cbr", "cb7", "cbt", "pdf", "xps", "djvu")
                                      else "text")
            result["expected"].append(record)
            if (index + 1) % 100 == 0:
                print(f"truth: {library_id} {index + 1}/{len(media)}", file=sys.stderr)
        result["libraries"][library_id] = {
            "root": root,
            "media_type": media_type,
            "readable": readable,
            "media_files": len(media),
            "formats": counts,
            "skipped_files": sum(1 for entry in result["skipped"]
                                 if entry["library"] == library_id),
        }
    result["elapsed_seconds"] = round(time.time() - started, 2)
    return result


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    build = sub.add_parser("build")
    build.add_argument("--out", required=True)
    build.add_argument("--library", action="append", default=[],
                       help="id:root:media_type (repeatable)")
    build.add_argument("--skip-pdf", action="store_true")
    build.add_argument("--sample", type=int, default=0)
    args = parser.parse_args(argv)
    libraries = []
    for spec in args.library:
        parts = spec.split(":", 2)
        if len(parts) != 3:
            raise SystemExit(f"bad --library spec {spec!r}; want id:root:media_type")
        libraries.append(tuple(parts))
    truth = build_truth(libraries, args.skip_pdf, args.sample)
    os.makedirs(os.path.dirname(os.path.abspath(args.out)) or ".", exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(truth, handle)
    summary = {
        "libraries": {key: {"media_files": value.get("media_files"),
                            "formats": value.get("formats"),
                            "readable": value.get("readable")}
                      for key, value in truth["libraries"].items()},
        "expected": len(truth["expected"]),
        "skipped": len(truth["skipped"]),
        "errors": len(truth["errors"]),
        "elapsed_seconds": truth["elapsed_seconds"],
    }
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
