#!/usr/bin/env python3
"""Generate the synthetic library + temp instance config for the LIBUI check.

Creates, under ``.nix-state/libui/verify`` (never touches real user data):

  env.yaml (mode 0600)          temporary zero-config server instance
  data/ cache/ covers/          empty server state (runner may reset these)
  library/configured/...        declarative env.yaml root (read-only row)
  library/manga/...             2 CBZ works, added via the API later
  library/novels/...            1 EPUB work, added via the API later
  library/second/...            1 EPUB work, a second root for PATCH
  library/ui-shelf/...          1 CBZ work, added/deleted through the real UI
  library/ui-second/...         1 distinct CBZ, the UI library's second root
  library/notadir.txt           a regular file, rejected by path validation
  library/manga-alias -> manga  symlink used to prove canonicalization

Fixtures are tiny but structurally valid: PNG-page CBZ archives with
ComicInfo.xml and EPUB 3 packages with OPF/DC metadata, calibre series, one
chapter and an embedded PNG cover. No third-party dependencies (stdlib only).

Usage:  python3 scripts/library-admin-test/make_fixtures.py [--root DIR]
        [--port 8912] [--force]
"""

import argparse
import json
import os
import shutil
import struct
import sys
import zipfile
import zlib

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DEFAULT_ROOT = os.path.join(REPO, ".nix-state", "libui", "verify")


def png(width, height, rgb):
    """A deterministic PNG with a subtle gradient (the palette engine dislikes
    degenerate single-colour covers, so vary the pixels slightly)."""
    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
        )

    rows = []
    for y in range(height):
        row = bytearray(b"\x00")
        for x in range(width):
            shade = ((x % 16) // 2) + ((y % 16) // 2)
            row.extend(
                bytes(
                    (
                        min(255, rgb[0] + shade),
                        min(255, rgb[1] + shade),
                        min(255, rgb[2] + shade),
                    )
                )
            )
        rows.append(bytes(row))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(b"".join(rows), 9))
        + chunk(b"IEND", b"")
    )


def comic_info(title, series, number, writer, summary):
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<ComicInfo xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" '
        'xmlns:xsd="http://www.w3.org/2001/XMLSchema">\n'
        f"  <Title>{title}</Title>\n"
        f"  <Series>{series}</Series>\n"
        f"  <Number>{number}</Number>\n"
        f"  <Volume>{number}</Volume>\n"
        f"  <Writer>{writer}</Writer>\n"
        f"  <Summary>{summary}</Summary>\n"
        "  <Genre>Fantasy</Genre>\n"
        "  <LanguageISO>en</LanguageISO>\n"
        "</ComicInfo>\n"
    )


def write_cbz(path, pages, title, series, number, writer):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    colors = [(210, 90, 60), (60, 120, 210), (90, 200, 140)][: pages]
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for index, rgb in enumerate(colors):
            archive.writestr(f"{index + 1:03d}.png", png(48, 72, rgb))
        archive.writestr(
            "ComicInfo.xml",
            comic_info(title, series, number, writer, "Synthetic LIBUI fixture."),
        )


def write_epub(path, title, author, series, series_index):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    container = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<container version="1.0" '
        'xmlns="urn:oasis:names:tc:opendocument:xmlns:container">\n'
        '  <rootfiles><rootfile full-path="OEBPS/content.opf" '
        'media-type="application/oebps-package+xml"/></rootfiles>\n'
        "</container>\n"
    )
    chapter = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        "<!DOCTYPE html>\n"
        '<html xmlns="http://www.w3.org/1999/xhtml"><head>'
        f"<title>{title}</title></head><body><h2>Chapter One</h2>"
        "<p>The quiet machines hummed in the lantern light while the harbour "
        "slept. Every hatch was battened, every logbook closed, and the tide "
        "carried the last of the day out beyond the breakwater.</p>"
        "<p>By morning the ledgers were full and the keeper signed her name.</p>"
        "</body></html>\n"
    )
    opf = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" '
        'unique-identifier="uid">\n'
        '  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">\n'
        '    <dc:identifier id="uid">urn:uuid:luthesca-libui-'
        f'{series_index}</dc:identifier>\n'
        f"    <dc:title>{title}</dc:title>\n"
        f"    <dc:creator>{author}</dc:creator>\n"
        "    <dc:language>en</dc:language>\n"
        "    <dc:description>A synthetic LIBUI verification novel.</dc:description>\n"
        f'    <meta name="calibre:series" content="{series}"/>\n'
        f'    <meta name="calibre:series_index" content="{series_index}"/>\n'
        '    <meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>\n'
        "  </metadata>\n"
        "  <manifest>\n"
        '    <item id="cover-img" href="cover.png" media-type="image/png" '
        'properties="cover-image"/>\n'
        '    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" '
        'properties="nav"/>\n'
        '    <item id="ch1" href="chapter1.xhtml" '
        'media-type="application/xhtml+xml"/>\n'
        "  </manifest>\n"
        '  <spine><itemref idref="ch1"/></spine>\n'
        "</package>\n"
    )
    nav = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<html xmlns="http://www.w3.org/1999/xhtml" '
        'xmlns:epub="http://www.idpf.org/2007/ops"><head><title>Contents</title>'
        '</head><body><nav epub:type="toc"><ol>'
        '<li><a href="chapter1.xhtml">Chapter One</a></li>'
        "</ol></nav></body></html>\n"
    )
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        # EPUB requires the mimetype entry first and stored (uncompressed).
        archive.writestr(
            zipfile.ZipInfo("mimetype"),
            "application/epub+zip",
            compress_type=zipfile.ZIP_STORED,
        )
        archive.writestr("META-INF/container.xml", container)
        archive.writestr("OEBPS/content.opf", opf)
        archive.writestr("OEBPS/nav.xhtml", nav)
        archive.writestr("OEBPS/chapter1.xhtml", chapter)
        archive.writestr("OEBPS/cover.png", png(48, 72, (120, 70, 190)))


ENV_YAML = """# LIBUI verification instance — synthetic data only, never the user library.
server:
  bind: "127.0.0.1"
  port: {port}
  base_url: "http://127.0.0.1:{port}"
  cookie_secure: false
storage:
  data_dir: "{root}/data"
  cache_dir: "{root}/cache"
  covers_dir: "{root}/covers"
  key_file: "{root}/data/key"
database:
  library_db: "{root}/data/library.db"
  media_db: "{root}/data/media.db"
scanner:
  libraries:
    - id: "configured-shelf"
      name: "Configured Shelf"
      media_type: "manga"
      paths:
        - "{root}/library/configured"
"""


def build(root, port, force):
    if force and os.path.isdir(root):
        shutil.rmtree(root)
    for name in ("data", "cache", "covers", "library", "artifacts"):
        os.makedirs(os.path.join(root, name), exist_ok=True)

    library = os.path.join(root, "library")

    write_cbz(
        os.path.join(library, "configured", "Config Series", "Config 01.cbz"),
        2,
        "Config 01 — The Ember Archive",
        "Config Series",
        "1",
        "T. Halvorsen",
    )
    write_cbz(
        os.path.join(library, "manga", "Series A", "Vol 01.cbz"),
        2,
        "Vol 01 — The Lantern Sea",
        "Lantern Sea",
        "1",
        "R. Ayama",
    )
    write_cbz(
        os.path.join(library, "manga", "Series A", "Vol 02.cbz"),
        2,
        "Vol 02 — The Lantern Sea",
        "Lantern Sea",
        "2",
        "R. Ayama",
    )
    write_epub(
        os.path.join(library, "novels", "Series B", "Book 01.epub"),
        "Book 01 — Quiet Machines",
        "M. Ferreira",
        "Series B",
        "1",
    )
    write_epub(
        os.path.join(library, "second", "Series C", "Book 02.epub"),
        "Book 02 — Glass Orchard",
        "L. Chen",
        "Series C",
        "1",
    )
    write_cbz(
        os.path.join(library, "ui-shelf", "Series U", "UI Vol 01.cbz"),
        2,
        "UI Vol 01 — Browser Shelf",
        "Browser Shelf",
        "1",
        "K. Ostrander",
    )
    # A second, content-distinct root for the UI edit test: reusing another
    # library's files would be de-duplicated by content hash (verified: the
    # scanner keeps one catalogue work per content identity), so the second
    # path must contain unique bytes to prove the multi-root scan path.
    write_cbz(
        os.path.join(library, "ui-second", "Series V", "UI Vol 02.cbz"),
        2,
        "UI Vol 02 — Browser Shelf Two",
        "Browser Shelf",
        "2",
        "K. Ostrander",
    )

    not_a_dir = os.path.join(library, "notadir.txt")
    with open(not_a_dir, "w", encoding="utf-8") as handle:
        handle.write("not a library root\n")

    alias = os.path.join(library, "manga-alias")
    if os.path.islink(alias):
        os.unlink(alias)
    os.symlink("manga", alias)

    env_path = os.path.join(root, "env.yaml")
    with open(env_path, "w", encoding="utf-8") as handle:
        handle.write(ENV_YAML.format(root=root, port=port))
    os.chmod(env_path, 0o600)

    manifest = {
        "root": root,
        "port": port,
        "env_yaml": env_path,
        "configured_library": os.path.join(library, "configured"),
        "manga_library": os.path.join(library, "manga"),
        "manga_alias": alias,
        "novels_library": os.path.join(library, "novels"),
        "second_library": os.path.join(library, "second"),
        "ui_shelf_library": os.path.join(library, "ui-shelf"),
        "ui_second_library": os.path.join(library, "ui-second"),
        "not_a_dir": not_a_dir,
        "data_dir": os.path.join(root, "data"),
        "cache_dir": os.path.join(root, "cache"),
        "covers_dir": os.path.join(root, "covers"),
        "files": {
            "manga_vol01": os.path.join(library, "manga", "Series A", "Vol 01.cbz"),
            "manga_vol02": os.path.join(library, "manga", "Series A", "Vol 02.cbz"),
            "novel_book01": os.path.join(library, "novels", "Series B", "Book 01.epub"),
            "novel_book02": os.path.join(library, "second", "Series C", "Book 02.epub"),
            "config_01": os.path.join(library, "configured", "Config Series", "Config 01.cbz"),
            "ui_vol01": os.path.join(library, "ui-shelf", "Series U", "UI Vol 01.cbz"),
            "ui_vol02": os.path.join(library, "ui-second", "Series V", "UI Vol 02.cbz"),
        },
    }
    manifest_path = os.path.join(root, "fixtures.json")
    with open(manifest_path, "w", encoding="utf-8") as handle:
        json.dump(manifest, handle, indent=2)
        handle.write("\n")
    print(f"fixtures: {manifest_path}")
    return manifest


def main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("--root", default=DEFAULT_ROOT)
    parser.add_argument("--port", type=int, default=8912)
    parser.add_argument("--force", action="store_true")
    options = parser.parse_args(argv)
    build(os.path.abspath(options.root), options.port, options.force)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
