#!/usr/bin/env python3
"""Luthesca UI deep-dive — demo deployment helpers.

This module owns the parts of the live demo that are awkward in shell:

  * ``gen-catalog``   writes a synthetic, copyright-free demo library
                      (gradient/geometric PNG covers, multi-page CBZ comics,
                      minimal EPUB 3 novels, multi-chapter TXT novels and a
                      small vector PDF) under ``<state-dir>/library``.
  * ``write-config``  writes the private 0600 ``env.yaml`` for the demo server.
  * ``seed``          bootstraps the admin account, logs in, triggers a real
                      scan, waits for the catalog, then creates collections,
                      reading progress and writes catalog ids into ``state.json``.
  * ``emit-shell``    prints ``KEY='value'`` assignments for bash consumers.
  * ``health`` / ``works-count`` / ``summary`` small status probes.

Everything is deterministic, idempotent and confined to the gitignored
``.nix-state/ui-audit`` directory. Stdlib only; no network access beyond the
loopback demo server. Sprint: UI deep-dive U0 (screenshot harness support).
"""

from __future__ import annotations

import argparse
import http.cookiejar
import json
import math
import os
import platform
import shlex
import shutil
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_STATE_DIR = REPO_ROOT / ".nix-state" / "ui-audit"

# ---------------------------------------------------------------------------
# Tiny RGB canvas + PNG encoder (no third-party imaging dependencies).
# ---------------------------------------------------------------------------


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def mix(c0: tuple[int, int, int], c1: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    return (
        max(0, min(255, round(lerp(c0[0], c1[0], t)))),
        max(0, min(255, round(lerp(c0[1], c1[1], t)))),
        max(0, min(255, round(lerp(c0[2], c1[2], t)))),
    )


class Canvas:
    """A mutable RGB image with a handful of vector-ish primitives."""

    def __init__(self, width: int, height: int, fill: tuple[int, int, int] = (0, 0, 0)) -> None:
        self.w = width
        self.h = height
        self.px = bytearray(bytes(fill) * (width * height))

    # -- low level ---------------------------------------------------------
    def blend(self, x: int, y: int, color: tuple[int, int, int], alpha: float = 1.0) -> None:
        if x < 0 or y < 0 or x >= self.w or y >= self.h or alpha <= 0.0:
            return
        index = (y * self.w + x) * 3
        if alpha >= 0.999:
            self.px[index] = color[0]
            self.px[index + 1] = color[1]
            self.px[index + 2] = color[2]
            return
        inverse = 1.0 - alpha
        self.px[index] = round(self.px[index] * inverse + color[0] * alpha)
        self.px[index + 1] = round(self.px[index + 1] * inverse + color[1] * alpha)
        self.px[index + 2] = round(self.px[index + 2] * inverse + color[2] * alpha)

    # -- fills -------------------------------------------------------------
    def vertical_gradient(self, top: tuple[int, int, int], bottom: tuple[int, int, int]) -> None:
        stride = self.w * 3
        for y in range(self.h):
            color = mix(top, bottom, y / max(1, self.h - 1))
            row = bytes(color) * self.w
            self.px[y * stride : (y + 1) * stride] = row

    def rect(self, x0: float, y0: float, x1: float, y1: float, color, alpha: float = 1.0) -> None:
        left = max(0, int(round(min(x0, x1))))
        right = min(self.w, int(round(max(x0, x1))))
        top = max(0, int(round(min(y0, y1))))
        bottom = min(self.h, int(round(max(y0, y1))))
        for y in range(top, bottom):
            for x in range(left, right):
                self.blend(x, y, color, alpha)

    def disc(self, cx: float, cy: float, radius: float, color, alpha: float = 1.0) -> None:
        left = max(0, int(math.floor(cx - radius)) - 1)
        right = min(self.w, int(math.ceil(cx + radius)) + 1)
        top = max(0, int(math.floor(cy - radius)) - 1)
        bottom = min(self.h, int(math.ceil(cy + radius)) + 1)
        inner = (radius - 1.0) ** 2
        outer = (radius + 1.0) ** 2
        for y in range(top, bottom):
            dy = y + 0.5 - cy
            for x in range(left, right):
                dx = x + 0.5 - cx
                distance = dx * dx + dy * dy
                if distance > outer:
                    continue
                if distance <= inner:
                    self.blend(x, y, color, alpha)
                else:
                    self.blend(x, y, color, alpha * (1.0 - (math.sqrt(distance) - (radius - 1.0)) / 2.0))

    def ellipse(self, cx: float, cy: float, rx: float, ry: float, color, alpha: float = 1.0) -> None:
        left = max(0, int(math.floor(cx - rx)) - 1)
        right = min(self.w, int(math.ceil(cx + rx)) + 1)
        top = max(0, int(math.floor(cy - ry)) - 1)
        bottom = min(self.h, int(math.ceil(cy + ry)) + 1)
        if rx <= 0 or ry <= 0:
            return
        for y in range(top, bottom):
            dy = (y + 0.5 - cy) / ry
            for x in range(left, right):
                dx = (x + 0.5 - cx) / rx
                distance = dx * dx + dy * dy
                if distance > 1.0:
                    continue
                edge = 1.0 - max(0.0, distance - 0.94) / 0.06
                self.blend(x, y, color, alpha * min(1.0, edge))

    def ring(self, cx: float, cy: float, radius: float, width: float, color, alpha: float = 1.0) -> None:
        outer = (radius + width / 2.0) ** 2
        inner = max(0.0, radius - width / 2.0) ** 2
        left = max(0, int(math.floor(cx - radius - width)) - 1)
        right = min(self.w, int(math.ceil(cx + radius + width)) + 1)
        top = max(0, int(math.floor(cy - radius - width)) - 1)
        bottom = min(self.h, int(math.ceil(cy + radius + width)) + 1)
        for y in range(top, bottom):
            dy = y + 0.5 - cy
            for x in range(left, right):
                dx = x + 0.5 - cx
                distance = dx * dx + dy * dy
                if inner <= distance <= outer:
                    self.blend(x, y, color, alpha)

    def diagonal_band(self, offset: float, thickness: float, slope: float, color, alpha: float = 1.0) -> None:
        # Bands satisfy y - slope * x == offset (mod period is caller's job).
        for y in range(self.h):
            for x in range(self.w):
                value = y - slope * x - offset
                if -thickness / 2 <= value <= thickness / 2:
                    self.blend(x, y, color, alpha)

    def vignette(self, strength: float = 0.35) -> None:
        cx, cy = self.w / 2.0, self.h / 2.0
        max_distance = math.hypot(cx, cy)
        for y in range(self.h):
            for x in range(self.w):
                distance = math.hypot(x - cx, y - cy) / max_distance
                factor = max(0.0, (distance - 0.45) / 0.55)
                if factor > 0:
                    index = (y * self.w + x) * 3
                    shade = 1.0 - min(0.85, strength * factor)
                    self.px[index] = round(self.px[index] * shade)
                    self.px[index + 1] = round(self.px[index + 1] * shade)
                    self.px[index + 2] = round(self.px[index + 2] * shade)

    # -- output ------------------------------------------------------------
    def png(self) -> bytes:
        stride = self.w * 3
        raw = bytearray(self.h * (stride + 1))
        for y in range(self.h):
            start = y * (stride + 1)
            raw[start] = 0  # filter: none
            raw[start + 1 : start + 1 + stride] = self.px[y * stride : (y + 1) * stride]
        return encode_png(self.w, self.h, bytes(raw))


def encode_png(width: int, height: int, filtered: bytes) -> bytes:
    def chunk(tag: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(filtered, 6))
        + chunk(b"IEND", b"")
    )


# ---------------------------------------------------------------------------
# Synthetic artwork
# ---------------------------------------------------------------------------


def _rng(seed: str):
    state = zlib.crc32(seed.encode("utf-8")) or 0x9E3779B9

    def nxt() -> float:
        nonlocal state
        state = (1103515245 * state + 12345) & 0x7FFFFFFF
        return state / 0x7FFFFFFF

    return nxt


def draw_cover(spec: dict, width: int = 600, height: int = 900) -> bytes:
    """Render one deterministic gradient + geometric-art cover."""
    top, bottom = spec["gradient"]
    accent = spec["accent"]
    second = spec.get("second", (245, 245, 240))
    motif = spec.get("motif", "orb")
    rng = _rng(spec["title"])
    canvas = Canvas(width, height, bottom)
    canvas.vertical_gradient(top, bottom)

    if motif == "lanterns":
        canvas.rect(0, height * 0.62, width, height, mix(bottom, (0, 0, 0), 0.35), 0.55)
        for i in range(7):
            cx = width * (0.14 + 0.72 * rng())
            cy = height * (0.16 + 0.52 * rng())
            radius = width * (0.03 + 0.08 * rng())
            canvas.disc(cx, cy, radius * 2.4, accent, 0.10)
            canvas.disc(cx, cy, radius, mix(accent, second, 0.2), 0.92)
            canvas.ring(cx, cy, radius * 1.25, 2.0, second, 0.35)
        canvas.rect(0, height * 0.80, width, height * 0.805, second, 0.25)
    elif motif == "sun-sky":
        for i in range(6):
            band_y = height * (0.30 + i * 0.085)
            canvas.rect(width * (0.05 + 0.08 * rng()), band_y, width, band_y + 8 + 6 * rng(), mix(second, accent, rng() * 0.4), 0.22)
        canvas.disc(width * 0.68, height * 0.30, width * 0.20, accent, 0.16)
        canvas.disc(width * 0.68, height * 0.30, width * 0.13, mix(accent, second, 0.5), 0.9)
    elif motif == "market":
        for i in range(5):
            x = width * (0.06 + i * 0.21)
            canvas.rect(x, height * 0.10, x + width * 0.09, height * 0.52, mix(top, second, 0.18), 0.5)
        for i in range(16):
            cx = width * (0.05 + 0.9 * rng())
            cy = height * (0.08 + 0.35 * rng())
            canvas.disc(cx, cy, width * 0.018, accent, 0.95)
            canvas.disc(cx, cy, width * 0.045, accent, 0.10)
        canvas.rect(0, height * 0.58, width, height, mix(bottom, (0, 0, 0), 0.3), 0.5)
    elif motif == "petals":
        for i in range(14):
            cx = width * (0.10 + 0.8 * rng())
            cy = height * (0.10 + 0.75 * rng())
            rx = width * (0.04 + 0.09 * rng())
            ry = rx * (1.4 + rng())
            canvas.ellipse(cx, cy, rx, ry, mix(accent, second, rng() * 0.55), 0.45)
        canvas.ring(width * 0.5, height * 0.46, width * 0.31, 2.5, second, 0.4)
    elif motif == "gears":
        for i in range(9):
            cx = width * (0.08 + 0.84 * rng())
            cy = height * (0.08 + 0.66 * rng())
            radius = width * (0.03 + 0.07 * rng())
            canvas.ring(cx, cy, radius, 3.5 + 2 * rng(), mix(accent, second, rng() * 0.5), 0.65)
            canvas.disc(cx, cy, radius * 0.28, mix(accent, second, 0.4), 0.8)
        canvas.rect(0, height * 0.72, width, height * 0.725, second, 0.2)
    elif motif == "moon":
        canvas.disc(width * 0.5, height * 0.42, width * 0.30, mix(top, second, 0.10), 0.95)
        canvas.disc(width * 0.64, height * 0.34, width * 0.27, top, 0.96)
        for i in range(5):
            x = width * (0.10 + i * 0.2)
            canvas.rect(x, height * 0.70, x + width * 0.02, height, mix(second, bottom, 0.5), 0.25)
    elif motif == "salt":
        period = 120.0
        for k in range(-2, 9):
            canvas.diagonal_band(k * period, 46.0, 0.55, second, 0.16)
            canvas.diagonal_band(k * period + 26.0, 10.0, 0.55, accent, 0.25)
        canvas.disc(width * 0.5, height * 0.48, width * 0.22, accent, 0.10)
        canvas.ring(width * 0.5, height * 0.48, width * 0.22, 2.0, accent, 0.5)
    elif motif == "moss":
        for i in range(18):
            x = width * (0.05 + 0.9 * rng())
            canvas.rect(x, height * 0.20, x + 2 + 3 * rng(), height, mix(accent, bottom, rng()), 0.35)
        for i in range(9):
            cx = width * (0.05 + 0.9 * rng())
            cy = height * (0.15 + 0.6 * rng())
            canvas.disc(cx, cy, width * (0.025 + 0.06 * rng()), mix(accent, second, 0.35), 0.35)
    elif motif == "clouds":
        for i in range(10):
            cx = width * (0.1 + 0.8 * rng())
            cy = height * (0.16 + 0.62 * rng())
            rx = width * (0.10 + 0.16 * rng())
            ry = rx * (0.28 + 0.18 * rng())
            canvas.ellipse(cx, cy, rx, ry, second, 0.30)
        canvas.rect(0, height * 0.82, width, height, mix(bottom, (0, 0, 0), 0.2), 0.4)
    elif motif == "coast":
        for i in range(5):
            y = height * (0.50 + i * 0.10)
            canvas.rect(0, y, width, y + height * 0.055, mix(bottom, accent, i / 5.0), 0.45)
        canvas.disc(width * 0.28, height * 0.24, width * 0.11, second, 0.75)
    elif motif == "map":
        for i in range(9):
            x = width * i / 8.0
            canvas.rect(x, 0, x + 1.5, height, second, 0.14)
        for i in range(13):
            y = height * i / 12.0
            canvas.rect(0, y, width, y + 1.5, second, 0.14)
        for i in range(4):
            canvas.ring(width * (0.3 + i * 0.13), height * (0.35 + i * 0.08), width * (0.06 + i * 0.05), 2.0, accent, 0.35)
        canvas.ellipse(width * 0.62, height * 0.62, width * 0.16, height * 0.10, accent, 0.20)
    elif motif == "tigers":
        period = 150.0
        for k in range(-2, 8):
            canvas.diagonal_band(k * period, 44.0, 0.28, mix(bottom, (0, 0, 0), 0.6), 0.28)
            canvas.diagonal_band(k * period + 22.0, 12.0, 0.28, second, 0.20)
        canvas.disc(width * 0.5, height * 0.44, width * 0.26, accent, 0.14)
    else:  # orb
        canvas.disc(width * 0.5, height * 0.44, width * 0.30, accent, 0.18)
        canvas.ring(width * 0.5, height * 0.44, width * 0.24, 3.0, second, 0.45)
        canvas.disc(width * 0.5, height * 0.44, width * 0.10, mix(accent, second, 0.5), 0.85)

    # Shared editorial furniture: title plinth + safe-area rules.
    canvas.rect(0, height * 0.86, width, height, mix(bottom, (0, 0, 0), 0.55), 0.55)
    canvas.rect(width * 0.08, height * 0.885, width * 0.30, height * 0.892, accent, 0.85)
    canvas.rect(width * 0.08, height * 0.905, width * 0.62, height * 0.910, second, 0.55)
    canvas.rect(width * 0.08, height * 0.923, width * 0.48, height * 0.928, second, 0.35)
    canvas.vignette(0.28)
    return canvas.png()


def draw_comic_page(spec: dict, page_index: int, width: int = 640, height: int = 960) -> bytes:
    """Cover for page 0, simple multi-panel artwork for later pages."""
    if page_index == 0:
        return draw_cover(spec, width=width, height=height)

    top, bottom = spec["gradient"]
    accent = spec["accent"]
    second = spec.get("second", (245, 245, 240))
    rng = _rng(f"{spec['title']}#{page_index}")
    canvas = Canvas(width, height, mix(bottom, (8, 8, 10), 0.55))
    margin = width * 0.045
    gutter = width * 0.022
    panel_w = (width - margin * 2 - gutter) / 2.0
    panel_h = (height - margin * 2 - gutter) / 2.0
    panels = [(0, 0), (1, 0), (0, 1), (1, 1)]
    for index, (column, row) in enumerate(panels):
        x0 = margin + column * (panel_w + gutter)
        y0 = margin + row * (panel_h + gutter)
        canvas.rect(x0, y0, x0 + panel_w, y0 + panel_h, mix(top, bottom, 0.3 + index * 0.1), 0.95)
        if index % 4 == 0:
            canvas.disc(x0 + panel_w * 0.5, y0 + panel_h * 0.5, min(panel_w, panel_h) * 0.26, accent, 0.85)
            canvas.ring(x0 + panel_w * 0.5, y0 + panel_h * 0.5, min(panel_w, panel_h) * 0.34, 2.5, second, 0.55)
        elif index % 4 == 1:
            canvas.rect(x0 + panel_w * 0.12, y0 + panel_h * 0.18, x0 + panel_w * 0.82, y0 + panel_h * 0.40, second, 0.30)
            canvas.rect(x0 + panel_w * 0.12, y0 + panel_h * 0.50, x0 + panel_w * 0.64, y0 + panel_h * 0.70, accent, 0.55)
            canvas.rect(x0 + panel_w * 0.12, y0 + panel_h * 0.78, x0 + panel_w * 0.55, y0 + panel_h * 0.86, second, 0.20)
        elif index % 4 == 2:
            canvas.ellipse(x0 + panel_w * 0.55, y0 + panel_h * 0.48, panel_w * 0.30, panel_h * 0.34, accent, 0.55)
            canvas.rect(x0, y0 + panel_h * 0.66, x0 + panel_w, y0 + panel_h, mix(bottom, (0, 0, 0), 0.35), 0.55)
        else:
            for stripe in range(5):
                sx = x0 + panel_w * (0.08 + stripe * 0.18)
                canvas.rect(sx, y0 + panel_h * 0.10, sx + panel_w * 0.05, y0 + panel_h * 0.88, mix(accent, second, 0.3), 0.55)
        canvas.rect(x0, y0, x0 + panel_w, y0 + panel_h, (12, 12, 14), 0.0)
    # Outer frame + page gutter shadow.
    canvas.rect(0, 0, width, margin * 0.6, (10, 10, 12), 0.9)
    canvas.rect(margin * 0.55, margin * 0.55, width - margin * 0.55, margin * 0.75, second, 0.12)
    return canvas.png()


# ---------------------------------------------------------------------------
# Catalog definitions (13 works, 4 series, 3 libraries).
# ---------------------------------------------------------------------------

MANGA_WORKS = [
    {
        "title": "The Lantern Sea Vol. 1",
        "file": "The Lantern Sea Vol. 1.cbz",
        "author": "M. Arden",
        "series": "The Lantern Sea",
        "series_index": 1.0,
        "summary": "A lighthouse keeper charts a sea of drifting lanterns.",
        "gradient": ((10, 38, 58), (66, 148, 152)),
        "accent": (255, 196, 112),
        "second": (226, 240, 238),
        "motif": "lanterns",
        "pages": 4,
    },
    {
        "title": "The Lantern Sea Vol. 2",
        "file": "The Lantern Sea Vol. 2.cbz",
        "author": "M. Arden",
        "series": "The Lantern Sea",
        "series_index": 2.0,
        "summary": "The lantern fleet returns with a map of the deep current.",
        "gradient": ((16, 54, 74), (94, 170, 160)),
        "accent": (255, 214, 140),
        "second": (234, 246, 242),
        "motif": "sun-sky",
        "pages": 4,
    },
    {
        "title": "Skybound Vol. 1",
        "file": "Skybound Vol. 1.cbz",
        "author": "R. Kestrel",
        "series": "Skybound",
        "series_index": 1.0,
        "summary": "Two couriers race the dawn between floating islands.",
        "gradient": ((26, 34, 84), (232, 138, 84)),
        "accent": (255, 236, 188),
        "second": (255, 248, 232),
        "motif": "sun-sky",
        "pages": 5,
    },
    {
        "title": "Skybound Vol. 2",
        "file": "Skybound Vol. 2.cbz",
        "author": "R. Kestrel",
        "series": "Skybound",
        "series_index": 2.0,
        "summary": "The islands drift apart as the couriers deliver the last letter.",
        "gradient": ((20, 26, 68), (208, 106, 92)),
        "accent": (255, 226, 168),
        "second": (252, 240, 232),
        "motif": "clouds",
        "pages": 5,
    },
    {
        "title": "Night Market Vol. 1",
        "file": "Night Market Vol. 1.cbz",
        "author": "M. Ferreira",
        "series": "Night Market",
        "series_index": 1.0,
        "summary": "The market opens at dusk and closes when the last lantern burns out.",
        "gradient": ((28, 14, 46), (86, 40, 96)),
        "accent": (255, 168, 92),
        "second": (246, 226, 210),
        "motif": "market",
        "pages": 3,
    },
]

NOVEL_WORKS = [
    {
        "title": "Ash and Petal",
        "file": "Ash and Petal.epub",
        "author": "R. Ayama",
        "series": "Harbour Archive",
        "series_index": 1.0,
        "summary": "A cosy re-read of the harbour archive, one folio at a time.",
        "gradient": ((76, 24, 58), (196, 108, 116)),
        "accent": (255, 208, 196),
        "second": (250, 236, 230),
        "motif": "petals",
        "chapters": ["Dawn", "Rain", "The Letter"],
    },
    {
        "title": "Quiet Machines",
        "file": "Quiet Machines.epub",
        "author": "K. Ostrander",
        "series": "Harbour Archive",
        "series_index": 2.0,
        "summary": "Small engines, long winters, and the people who keep them turning.",
        "gradient": ((24, 40, 30), (96, 150, 92)),
        "accent": (222, 232, 180),
        "second": (240, 244, 226),
        "motif": "gears",
        "chapters": ["Gears", "Spring", "Tide"],
    },
    {
        "title": "Bone Lantern",
        "file": "Bone Lantern.epub",
        "author": "S. Okafor",
        "series": None,
        "series_index": None,
        "summary": "A lantern carved from whalebone burns with a cold, steady light.",
        "gradient": ((18, 18, 22), (72, 68, 60)),
        "accent": (214, 226, 212),
        "second": (240, 236, 220),
        "motif": "moon",
        "chapters": ["The Carving", "Cold Light", "The Return"],
    },
    {
        "title": "A Field Guide to Clouds",
        "file": "A Field Guide to Clouds.epub",
        "author": "T. Halvorsen",
        "series": None,
        "series_index": None,
        "summary": "Notes on the eleven clouds that visit the estuary.",
        "gradient": ((40, 96, 172), (196, 220, 236)),
        "accent": (255, 255, 255),
        "second": (248, 250, 252),
        "motif": "clouds",
        "chapters": ["Cumulus", "Stratus", "Cirrus"],
    },
]

TEXT_WORKS = [
    {
        "title": "Salt and Static",
        "file": "Salt and Static.txt",
        "author": "J. Voss",
        "summary": "A radio operator on the last signal coast.",
        "chapters": ["Prologue", "Chapter 1", "Chapter 2", "Chapter 3", "Epilogue"],
        "lines": [
            "The receiver hissed like rain on a tin roof.",
            "Every night the same numbers, warm and meaningless, crossed the dial.",
            "She wrote them down because writing made the silence smaller.",
        ],
    },
    {
        "title": "Moss and Iron",
        "file": "Moss and Iron.txt",
        "author": "E. Ruiz",
        "summary": "The garden grows over the foundry, one season at a time.",
        "chapters": ["Chapter 1", "Chapter 2", "Chapter 3", "Chapter 4"],
        "lines": [
            "The forge had been cold for eleven years when the first fern arrived.",
            "Rust moved slower than the ivy and lost.",
            "By June the railings were green from the inside out.",
        ],
    },
]

PDF_WORKS = [
    {
        "title": "Field Notes - Estuary",
        "file": "Field Notes - Estuary.pdf",
        "author": "Coastal Survey Group",
        "summary": "Colour plates and observations from the estuary survey.",
        "gradient": ((18, 52, 60), (120, 172, 150)),
        "accent": (250, 222, 164),
        "second": (240, 244, 236),
        "motif": "coast",
        "pages": 4,
    },
    {
        "title": "Forms of the Coast",
        "file": "Forms of the Coast.pdf",
        "author": "Coastal Survey Group",
        "summary": "A visual index of shoreline forms, drawn from the survey archive.",
        "gradient": ((58, 44, 30), (196, 156, 108)),
        "accent": (246, 236, 208),
        "second": (252, 248, 236),
        "motif": "map",
        "pages": 3,
    },
]

AUDITOR_PASSWORD = "luthesca-audit"
# The five read-only audit agents (U2 color, U3 type/shape, U4 components,
# layout + motion) each get their own reader account: the server keeps a single
# session per account, so a shared login would make them log each other out.
AUDITOR_ACCOUNTS = [
    ("auditor", "Reading Auditor"),
    ("auditor-color", "Color Auditor"),
    ("auditor-type", "Typography Auditor"),
    ("auditor-components", "Components Auditor"),
    ("auditor-layout", "Layout Auditor"),
    ("auditor-motion", "Motion Auditor"),
]
AUDITOR_USERNAME = AUDITOR_ACCOUNTS[0][0]

EPUB_CHAPTER_TEXT = [
    "The archive room smelled of paper, salt and warm dust.",
    "Outside, the harbour bell counted a slow afternoon.",
    "Every folio was a small country with its own weather.",
    "She turned the page and the light moved with her.",
    "The catalogue was a map of everything the town had chosen to remember.",
    "By evening the kettle had gone cold twice, and the reading was still good.",
]


# ---------------------------------------------------------------------------
# File writers
# ---------------------------------------------------------------------------


def write_cbz(path: Path, spec: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    comic_info = (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<ComicInfo>\n"
        f"  <Title>{esc(spec['title'])}</Title>\n"
        + (f"  <Series>{esc(spec['series'])}</Series>\n" if spec.get("series") else "")
        + (f"  <Number>{int(spec['series_index'])}</Number>\n" if spec.get("series_index") else "")
        + f"  <Writer>{esc(spec['author'])}</Writer>\n"
        f"  <Summary>{esc(spec['summary'])}</Summary>\n"
        f"  <LanguageISO>en</LanguageISO>\n"
        "  <PageCount>{pages}</PageCount>\n"
        "</ComicInfo>\n"
    ).format(pages=len(range(int(spec.get("pages", 4)))))
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for index in range(int(spec.get("pages", 4))):
            archive.writestr(f"{index + 1:03d}.png", draw_comic_page(spec, index))
        archive.writestr("ComicInfo.xml", comic_info)


def write_epub(path: Path, spec: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    title = spec["title"]
    author = spec["author"]
    summary = spec["summary"]
    chapters = spec.get("chapters") or ["Chapter 1", "Chapter 2"]
    uid = "urn:uuid:luthesca-audit-" + "".join(ch.lower() if ch.isalnum() else "-" for ch in title)

    manifest: list[str] = []
    spine: list[str] = []
    nav_items: list[str] = []
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        stored = zipfile.ZIP_STORED
        archive.writestr("mimetype", "application/epub+zip", compress_type=stored)
        archive.writestr(
            "META-INF/container.xml",
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">\n'
            '  <rootfiles><rootfile full-path="OEBPS/content.opf" '
            'media-type="application/oebps-package+xml"/></rootfiles>\n'
            "</container>\n",
        )
        for index, chapter_title in enumerate(chapters, start=1):
            href = f"chapter{index}.xhtml"
            manifest.append(f'    <item id="ch{index}" href="{href}" media-type="application/xhtml+xml"/>')
            spine.append(f'    <itemref idref="ch{index}"/>')
            nav_items.append(f'      <li><a href="{href}">{esc(chapter_title)}</a></li>')
            paragraphs = "".join(
                f"<p>{esc(EPUB_CHAPTER_TEXT[(index * 3 + offset) % len(EPUB_CHAPTER_TEXT)])}</p>\n"
                for offset in range(3)
            )
            archive.writestr(
                f"OEBPS/{href}",
                '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE html>\n'
                '<html xmlns="http://www.w3.org/1999/xhtml"><head>'
                f"<title>{esc(chapter_title)}</title></head><body>"
                f"<h2>{esc(chapter_title)}</h2>\n{paragraphs}</body></html>\n",
            )
        archive.writestr(
            "OEBPS/nav.xhtml",
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">'
            "<head><title>Contents</title></head><body><nav epub:type=\"toc\"><ol>\n"
            + "".join(nav_items)
            + "\n    </ol></nav></body></html>\n",
        )
        series_meta = ""
        if spec.get("series"):
            series_meta = (
                f'    <meta name="calibre:series" content="{esc(spec["series"])}"/>\n'
                f'    <meta name="calibre:series_index" content="{int(spec["series_index"] or 1)}"/>\n'
            )
        opf = (
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">\n'
            '  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">\n'
            f'    <dc:identifier id="uid">{esc(uid)}</dc:identifier>\n'
            f"    <dc:title>{esc(title)}</dc:title>\n"
            f"    <dc:creator>{esc(author)}</dc:creator>\n"
            "    <dc:language>en</dc:language>\n"
            f"    <dc:description>{esc(summary)}</dc:description>\n"
            + series_meta
            + '    <meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>\n'
            "  </metadata>\n"
            "  <manifest>\n"
            '    <item id="cover-img" href="cover.png" media-type="image/png" properties="cover-image"/>\n'
            '    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>\n'
            + "\n".join(manifest)
            + "\n  </manifest>\n  <spine>\n"
            + "\n".join(spine)
            + "\n  </spine>\n</package>\n"
        )
        archive.writestr("OEBPS/content.opf", opf)
        archive.writestr("OEBPS/cover.png", draw_cover(spec))
    # The container points at OEBPS/content.opf; keep the order deterministic.


def write_txt(path: Path, spec: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    lines = [
        f"Title: {spec['title']}",
        f"Author: {spec['author']}",
        "",
        spec["summary"],
        "",
    ]
    for chapter_title in spec["chapters"]:
        lines.append(chapter_title)
        lines.append("")
        for paragraph in spec["lines"]:
            lines.append(paragraph)
            lines.append("")
        lines.append("")
    path.write_text("\n".join(lines), encoding="utf-8")


def write_pdf(path: Path, spec: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    width, height = 360, 540
    pages: list[bytes] = []
    top, bottom = spec["gradient"]
    accent = spec["accent"]
    for index in range(int(spec.get("pages", 3))):
        commands: list[str] = []
        for band in range(18):
            t = band / 17.0
            color = mix(top, bottom, t)
            y0 = height - band * (height / 18.0)
            commands.append(f"{color[0] / 255:.3f} {color[1] / 255:.3f} {color[2] / 255:.3f} rg")
            commands.append(f"0 {y0 - height / 18.0:.2f} {width} {height / 18.0 + 0.4:.2f} re f")
        commands.append(f"{accent[0] / 255:.3f} {accent[1] / 255:.3f} {accent[2] / 255:.3f} rg")
        cx = 90 + index * 55
        commands.append(f"{cx} 330 70 70 re f")
        commands.append(f"0.08 0.10 0.12 rg")
        for line in range(4):
            commands.append(f"24 {70 + line * 22} m {width - 24} {70 + line * 22} l S")
        commands.append("BT /F1 20 Tf 24 470 Td (Luthesca Field Notes) Tj ET")
        commands.append(f"BT /F1 12 Tf 24 440 Td (Plate {index + 1}: {pdf_escape(spec['title'])}) Tj ET")
        commands.append(f"BT /F1 10 Tf 24 48 Td (Synthetic demo plate - no copyrighted art) Tj ET")
        stream = "\n".join(commands).encode("ascii")
        pages.append(stream)

    objects: list[bytes] = []
    page_object_base = 5
    content_object_base = page_object_base + len(pages)
    kids = " ".join(f"{page_object_base + i} 0 R" for i in range(len(pages)))
    objects.append(b"<< /Type /Catalog /Pages 2 0 R >>")
    objects.append(f"<< /Type /Pages /Kids [{kids}] /Count {len(pages)} >>".encode())
    objects.append(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
    objects.append(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>")
    for index, _ in enumerate(pages):
        objects.append(
            (
                f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] "
                f"/Contents {content_object_base + index} 0 R "
                "/Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>"
            ).encode()
        )
    for stream in pages:
        objects.append(b"<< /Length " + str(len(stream)).encode() + b" >>\nstream\n" + stream + b"\nendstream")

    pdf = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets: list[int] = []
    for index, body in enumerate(objects, start=1):
        offsets.append(len(pdf))
        pdf += f"{index} 0 obj\n".encode() + body + b"\nendobj\n"
    xref = len(pdf)
    pdf += f"xref\n0 {len(objects) + 1}\n".encode()
    pdf += b"0000000000 65535 f \n"
    for offset in offsets:
        pdf += f"{offset:010d} 00000 n \n".encode()
    pdf += (
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    ).encode()
    path.write_bytes(bytes(pdf))


def esc(value: object) -> str:
    return (
        str(value)
        .replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
        .replace("'", "&apos;")
    )


def pdf_escape(value: str) -> str:
    return value.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")


def generate_catalog(library_root: Path) -> dict:
    manga = library_root / "manga"
    novels = library_root / "novels"
    books = library_root / "books"
    for directory in (manga, novels, books):
        directory.mkdir(parents=True, exist_ok=True)

    for spec in MANGA_WORKS:
        destination = manga / spec["file"]
        if not destination.exists():
            write_cbz(destination, spec)
    for spec in NOVEL_WORKS:
        destination = novels / spec["file"]
        if not destination.exists():
            write_epub(destination, spec)
    for spec in TEXT_WORKS:
        destination = novels / spec["file"]
        if not destination.exists():
            write_txt(destination, spec)
    for spec in PDF_WORKS:
        destination = books / spec["file"]
        if not destination.exists():
            write_pdf(destination, spec)

    marker = library_root / ".catalog-v1"
    marker.write_text(
        json.dumps(
            {
                "works": len(MANGA_WORKS) + len(NOVEL_WORKS) + len(TEXT_WORKS) + len(PDF_WORKS),
                "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
            }
        ),
        encoding="utf-8",
    )
    return {
        "manga": len(MANGA_WORKS),
        "novels": len(NOVEL_WORKS) + len(TEXT_WORKS),
        "books": len(PDF_WORKS),
        "total": len(MANGA_WORKS) + len(NOVEL_WORKS) + len(TEXT_WORKS) + len(PDF_WORKS),
    }


# ---------------------------------------------------------------------------
# env.yaml
# ---------------------------------------------------------------------------


def write_config(state_dir: Path, port: int, fd_bin: str) -> Path:
    library = state_dir / "library"
    data = state_dir / "data"
    cache = state_dir / "cache"
    covers = cache / "covers"
    for directory in (library, data, cache, covers):
        directory.mkdir(parents=True, exist_ok=True)
    config = state_dir / "env.yaml"
    text = f"""# Luthesca UI deep-dive demo configuration (generated by demo_lib.py).
# Everything lives under the gitignored .nix-state/ui-audit tree.
server:
  bind: "127.0.0.1"
  port: {port}
  base_url: "http://127.0.0.1:{port}"
  trust_proxy: false
  cookie_secure: "false"
  max_upload_mib: 64
  shutdown_drain_secs: 5

storage:
  data_dir: "{data}"
  cache_dir: "{cache}"
  key_file: "{data / 'key'}"
  covers_dir: "{covers}"
  unpacked_archive_cache_mib: 512
  pdf_tile_cache_mib: 256
  thumbnail_max_edge: 320
  cover_max_edge: 4096

database:
  library_db: "{data / 'library.db'}"
  media_db: "{data / 'media.db'}"
  read_pool_max: 4
  media_pool_max: 2
  cache_size_kib: 2048
  mmap_size_mib: 256
  journal_size_limit_mib: 16
  busy_timeout_ms: 5000

write_batch:
  enabled: true
  fsync_interval_secs: 20
  max_wal_mib: 16
  checkpoint_on_shutdown: true
  idle_skip_checkpoint: true

scanner:
  fd_bin: "{fd_bin}"
  parallel_workers: 4
  follow_symlinks: false
  min_scan_interval_secs: 0
  empty_root_abort_guard: true
  libraries:
    - id: "manga-main"
      name: "Manga Library"
      media_type: "manga"
      paths:
        - "{library / 'manga'}"
    - id: "novels-main"
      name: "Novels & Web Fiction"
      media_type: "novel"
      paths:
        - "{library / 'novels'}"
    - id: "books-main"
      name: "Books & Field Guides"
      media_type: "book"
      paths:
        - "{library / 'books'}"

search:
  engine: "hybrid"
  nucleo_budget_mib: 64

security:
  scrypt_log_n: 14
  scrypt_r: 8
  scrypt_p: 1
  max_concurrent_kdf: 4
  session_ttl_days: 30
  login_rate_limit_per_min: 10
  # Demo-only: exercise the opt-in self-service registration UI/API. The
  # product default stays false (env.yaml.example) and every account created
  # here still gets role "user" with no library access until an admin grants it.
  allow_registration: true

ui:
  default_theme: "dark"
  color_spec: "dms"
  color_variant: "smart"
  color_contrast: 0.4
  dynamic_cover_color: true
  client_text_cache_mib: 50
"""
    tmp = config.with_suffix(".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.chmod(tmp, 0o600)
    tmp.replace(config)
    os.chmod(config, 0o600)
    return config


# ---------------------------------------------------------------------------
# Loopback HTTP client for the demo API (stdlib only).
# ---------------------------------------------------------------------------


class ApiError(RuntimeError):
    def __init__(self, label: str, status: int, body: bytes) -> None:
        super().__init__(f"{label}: HTTP {status}: {body[:500]!r}")
        self.status = status
        self.body = body


class DemoClient:
    def __init__(self, base_url: str) -> None:
        self.base_url = base_url.rstrip("/")
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))
        self.csrf = ""

    def request(
        self,
        method: str,
        path: str,
        body: object | None = None,
        *,
        accept: tuple[int, ...] = (200, 201, 202, 204),
        csrf: bool = False,
    ) -> tuple[int, dict, bytes]:
        url = self.base_url + path
        data = None
        headers = {"Accept": "application/json"}
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        if method not in ("GET", "HEAD"):
            headers["Origin"] = self.base_url
            headers["Sec-Fetch-Site"] = "same-origin"
        if csrf:
            headers["X-Luthesca-CSRF"] = self.csrf
        request = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with self.opener.open(request, timeout=30) as response:
                payload = response.read()
                status = response.status
                response_headers = dict(response.headers.items())
        except urllib.error.HTTPError as error:
            payload = error.read()
            if error.code not in accept:
                raise ApiError(f"{method} {path}", error.code, payload) from None
            status = error.code
            response_headers = dict(error.headers.items())
        try:
            parsed = json.loads(payload) if payload else {}
        except json.JSONDecodeError:
            parsed = {}
        return status, parsed, payload

    def login(self, username: str, password: str) -> dict:
        _, parsed, _ = self.request("POST", "/api/v1/auth/login", {"username": username, "password": password})
        self.csrf = str(parsed.get("csrf_token") or "")
        if not self.csrf:
            raise RuntimeError("login did not return a CSRF token")
        return parsed


# ---------------------------------------------------------------------------
# Seeding
# ---------------------------------------------------------------------------


def collections_plan(work_by_title: dict[str, dict], library_by_id: dict[str, dict]) -> list[dict]:
    def ids(*titles: str) -> list[str]:
        return [work_by_title[title]["id"] for title in titles if title in work_by_title]

    return [
        {
            "name": "Rainy Day Reads",
            "description": "Cosy archives and slow harbour afternoons.",
            "items": ids("Ash and Petal", "Quiet Machines", "Bone Lantern", "Salt and Static"),
        },
        {
            "name": "Harbour Archive",
            "description": "The complete Harbour Archive in reading order.",
            "items": ids("Ash and Petal", "Quiet Machines"),
        },
        {
            "name": "Covers I Love",
            "description": "Demo covers with the strongest palette seeds.",
            "items": ids("The Lantern Sea Vol. 1", "Skybound Vol. 1", "Night Market Vol. 1", "A Field Guide to Clouds"),
        },
        {
            "name": "Night Shift",
            "description": "Lanterns, markets and quiet signal stations.",
            "items": ids("Night Market Vol. 1", "The Lantern Sea Vol. 2", "Salt and Static", "Bone Lantern"),
        },
    ]


def progress_plan(work_by_title: dict[str, dict]) -> list[dict]:
    entries = [
        ("The Lantern Sea Vol. 1", {"chapter_idx": 1, "page_idx": 2, "pct": 0.55}),
        ("Skybound Vol. 1", {"chapter_idx": 1, "page_idx": 1, "pct": 0.28}),
        ("Night Market Vol. 1", {"chapter_idx": 1, "page_idx": 1, "pct": 0.70}),
        ("Ash and Petal", {"chapter_idx": 2, "block_idx": 3, "pct": 0.42}),
        ("Salt and Static", {"chapter_idx": 3, "block_idx": 6, "pct": 0.61}),
        ("Bone Lantern", {"chapter_idx": 1, "block_idx": 1, "pct": 0.12}),
    ]
    plan = []
    for title, fields in entries:
        work = work_by_title.get(title)
        if work:
            plan.append({"work_id": work["id"], **fields})
    return plan


def ensure_auditor_accounts(client: DemoClient, library_items: list[dict]) -> dict:
    """Create/repair one reader account per audit agent (single-session safe).

    Capture runs use the admin account; the read-only audit agents each log in
    with their own `auditor-*` reader account so the server's one-session-per-
    account rotation never invalidates a colleague's probes (or the capture
    admin session).
    """
    grants = [
        {"library_id": str(item.get("id")), "can_read": True}
        for item in library_items
        if item.get("id")
    ]
    _, payload, _ = client.request("GET", "/api/v1/admin/accounts")
    accounts = payload.get("accounts") or payload.get("items") or []
    by_name = {str(item.get("username")): item for item in accounts}
    recorded = {}
    for username, display_name in AUDITOR_ACCOUNTS:
        existing = by_name.get(username)
        if existing is None:
            status, _created, _ = client.request(
                "POST",
                "/api/v1/admin/accounts",
                {
                    "username": username,
                    "display_name": display_name,
                    "password": AUDITOR_PASSWORD,
                    "role": "user",
                    "libraries": grants,
                },
                accept=(201, 409),
                csrf=True,
            )
            if status == 201:
                print(f"[seed] created reader account @{username} with {len(grants)} grant(s)", file=sys.stderr)
            _, payload, _ = client.request("GET", "/api/v1/admin/accounts")
            accounts = payload.get("accounts") or payload.get("items") or []
            by_name = {str(item.get("username")): item for item in accounts}
            existing = by_name.get(username)
        if existing is None:
            raise RuntimeError(f"could not create the auditor account @{username}")
        client.request(
            "PATCH",
            f"/api/v1/admin/accounts/{existing.get('id')}",
            {"libraries": grants, "role": "user", "password": AUDITOR_PASSWORD},
            csrf=True,
        )
        recorded[username] = {
            "username": username,
            "password": AUDITOR_PASSWORD,
            "display_name": display_name,
            "role": "user",
            "libraries": [grant["library_id"] for grant in grants],
        }
    return recorded


def seed_auditor_state(base_url: str, work_by_title: dict[str, dict]) -> dict:
    """Give the auditor its own progress + one collection for realistic views."""
    client = DemoClient(base_url)
    client.login(AUDITOR_USERNAME, AUDITOR_PASSWORD)
    progress = [
        ("The Lantern Sea Vol. 1", {"chapter_idx": 1, "page_idx": 1, "pct": 0.34}),
        ("Ash and Petal", {"chapter_idx": 2, "block_idx": 2, "pct": 0.51}),
        ("Bone Lantern", {"chapter_idx": 1, "block_idx": 1, "pct": 0.18}),
    ]
    for title, fields in progress:
        work = work_by_title.get(title)
        if work:
            client.request(
                "PUT",
                f"/api/v1/progress/{urllib.parse.quote(str(work['id']), safe='')}",
                fields,
                csrf=True,
            )
    titles = ["The Lantern Sea Vol. 1", "Skybound Vol. 1", "Ash and Petal", "Bone Lantern"]
    items = [work_by_title[title]["id"] for title in titles if title in work_by_title]
    _, payload, _ = client.request("GET", "/api/v1/collections")
    collections = payload.get("collections") or payload.get("items") or []
    existing = next((item for item in collections if item.get("name") == "Audit Shortlist"), None)
    if existing is None:
        _, created, _ = client.request(
            "POST",
            "/api/v1/collections",
            {"name": "Audit Shortlist", "description": "Works used by the U2-U4 UI audits."},
            csrf=True,
        )
        collection_id = str((created.get("collection") or created).get("id") or created.get("id"))
    else:
        collection_id = str(existing.get("id"))
    client.request(
        "PATCH",
        f"/api/v1/collections/{urllib.parse.quote(collection_id, safe='')}",
        {"items": items},
        csrf=True,
    )
    return {"username": AUDITOR_USERNAME, "collection_id": collection_id, "progress": len(progress)}


def refresh_state_from_api(base_url: str, username: str, password: str, state_file: Path) -> dict:
    """Re-read the live catalog and rewrite state.json's catalog/pick section.

    Ids are authoritative only in the live database: a re-scan (or a fresh demo
    deployment) can re-create rows, so capture/audit consumers must never trust
    stale ids written by an older seed. This logs in as admin (rotating only
    the admin session), pages the real `/api/v1/works` endpoint, fetches
    collections, rebuilds the pick block by *title* and atomically rewrites
    `state.json` with a `refreshed_at` timestamp.
    """
    client = DemoClient(base_url)
    client.login(username, password)
    works: list[dict] = []
    cursor = None
    for _ in range(20):
        query = "/api/v1/works?limit=200"
        if cursor:
            query += "&cursor=" + urllib.parse.quote(str(cursor), safe="")
        _, payload, _ = client.request("GET", query)
        items = payload.get("works") or payload.get("items") or []
        works.extend(items)
        cursor = payload.get("next_cursor") or payload.get("nextCursor")
        if not cursor or not items:
            break
    if len(works) < 10:
        raise RuntimeError(f"live catalog too small ({len(works)} works); is the demo seeded?")
    works.sort(key=lambda item: str(item.get("title")))
    work_by_title = {str(item.get("title")): item for item in works}

    _, collection_payload, _ = client.request("GET", "/api/v1/collections")
    live_collections = collection_payload.get("collections") or collection_payload.get("items") or []

    def pick(*titles: str, predicate=None) -> dict | None:
        for title in titles:
            candidate = work_by_title.get(title)
            if candidate is not None:
                return candidate
        if predicate is not None:
            return next((item for item in works if predicate(item)), None)
        return None

    pages_work = pick(
        "The Lantern Sea Vol. 1",
        predicate=lambda item: item.get("render_pipeline") == "pages" and int(item.get("page_count") or 0) >= 3,
    )
    text_work = pick("Ash and Petal", predicate=lambda item: item.get("render_pipeline") == "text")
    series_candidates = [item for item in works if item.get("series_id")]
    series_work = pick("The Lantern Sea Vol. 2", predicate=None) or (series_candidates[0] if series_candidates else None)
    detail_work = pick("Skybound Vol. 1") or (series_candidates[0] if series_candidates else works[0])
    if pages_work is None or text_work is None:
        raise RuntimeError("live catalog is missing a pages or text work")
    if series_work is None:
        series_work = pages_work
    if detail_work is None:
        detail_work = pages_work

    series: dict[str, dict] = {}
    for item in works:
        series_id = item.get("series_id")
        if series_id and series_id not in series:
            series[series_id] = {
                "id": series_id,
                "title": item.get("series_title"),
                "work_ids": [candidate.get("id") for candidate in works if candidate.get("series_id") == series_id],
            }

    refreshed_at = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    catalog = {
        "seeded_at": None,
        "refreshed_at": refreshed_at,
        "works_count": len(works),
        "works": [
            {
                "id": item.get("id"),
                "title": item.get("title"),
                "format": item.get("format"),
                "media_type": item.get("media_type"),
                "render_pipeline": item.get("render_pipeline"),
                "series_id": item.get("series_id"),
                "series_title": item.get("series_title"),
                "page_count": item.get("page_count"),
                "chapter_count": item.get("chapter_count"),
            }
            for item in works
        ],
        "series": list(series.values()),
        "collections": [
            {"id": item.get("id"), "name": item.get("name"), "items": int(item.get("item_count") or 0)}
            for item in live_collections
        ],
        "pick": {
            "pages_work_id": pages_work.get("id"),
            "pages_work_title": pages_work.get("title"),
            "text_work_id": text_work.get("id"),
            "text_work_title": text_work.get("title"),
            "series_work_id": series_work.get("id"),
            "series_work_title": series_work.get("title"),
            "detail_work_id": detail_work.get("id"),
            "detail_work_title": detail_work.get("title"),
            "search_query": "lantern",
        },
    }

    state = {}
    if state_file.exists():
        try:
            state = json.loads(state_file.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            state = {}
    previous = state.get("catalog") or {}
    if previous.get("seeded_at"):
        catalog["seeded_at"] = previous["seeded_at"]
    if previous.get("auditor"):
        catalog["auditor"] = previous["auditor"]
    if state.get("auditor_accounts"):
        catalog["auditor_accounts"] = state["auditor_accounts"]
    state["schema"] = 1
    state["base_url"] = base_url
    state["catalog"] = catalog
    state["catalog_refreshed_at"] = refreshed_at
    tmp = state_file.with_suffix(".tmp")
    tmp.write_text(json.dumps(state, indent=2) + "\n", encoding="utf-8")
    tmp.replace(state_file)
    return catalog


def seed(base_url: str, username: str, password: str, state_dir: Path, state_file: Path) -> dict:
    client = DemoClient(base_url)

    # 1. One-time admin bootstrap (idempotent: locked setup is not an error).
    setup_locked = False
    try:
        status, setup, _ = client.request("GET", "/api/v1/setup", accept=(200, 404, 410))
        if status == 200 and setup.get("needs_setup", True):
            client.request(
                "POST",
                "/api/v1/setup",
                {"username": username, "display_name": "Library Admin", "password": password},
                accept=(201, 409, 410),
            )
            print("[seed] created the first administrator account", file=sys.stderr)
        else:
            setup_locked = True
    except ApiError as error:
        if error.status in (404, 410):
            setup_locked = True
        else:
            raise
    if setup_locked:
        print("[seed] setup already locked; reusing the existing admin", file=sys.stderr)

    # 2. Login (also refreshes the CSRF token for mutating calls).
    login = client.login(username, password)
    account = login.get("account") or {}
    print(f"[seed] logged in as @{account.get('username', username)} ({account.get('role', '?')})", file=sys.stderr)

    # 3. Trigger the real scan and poll diagnostics until it finishes.
    libraries = client.request("GET", "/api/v1/libraries")[1]
    library_items = libraries.get("libraries") or libraries.get("items") or []
    if not library_items:
        raise RuntimeError("no library roots configured; check env.yaml")
    print(
        "[seed] libraries: " + ", ".join(f"{item.get('id')} ({item.get('media_type')})" for item in library_items),
        file=sys.stderr,
    )
    auditor_accounts = ensure_auditor_accounts(client, library_items)
    status, accepted, _ = client.request("POST", "/api/v1/admin/scan", {}, accept=(202, 409), csrf=True)
    if status == 409:
        print("[seed] a scan is already running; waiting for it", file=sys.stderr)
    else:
        print(f"[seed] scan accepted: {accepted}", file=sys.stderr)

    deadline = time.time() + 180
    last = {}
    while time.time() < deadline:
        _, diagnostics, _ = client.request("GET", "/api/v1/admin/diagnostics")
        scan = diagnostics.get("scan") or {}
        last = scan.get("last") or {}
        running = bool(scan.get("running"))
        if not running and last.get("finished_at"):
            if last.get("error"):
                raise RuntimeError(f"scan failed: {last.get('error')}")
            break
        time.sleep(0.25)
    else:
        raise RuntimeError("scan did not finish within 180s")
    print(
        "[seed] scan finished: discovered={} changed={} updated={} errors={} in {}ms".format(
            last.get("discovered"), last.get("changed"), last.get("updated"), last.get("errors"), last.get("duration_ms")
        ),
        file=sys.stderr,
    )

    # 4. Load the catalog and index it by title.
    works: list[dict] = []
    cursor = None
    for _ in range(20):
        query = "/api/v1/works?limit=200"
        if cursor:
            query += "&cursor=" + urllib.parse.quote(str(cursor), safe="")
        _, payload, _ = client.request("GET", query)
        items = payload.get("works") or payload.get("items") or []
        works.extend(items)
        cursor = payload.get("next_cursor") or payload.get("nextCursor")
        if not cursor or not items:
            break
    if len(works) < 12:
        raise RuntimeError(f"catalog too small after scan ({len(works)} works); inspect the server log")
    works.sort(key=lambda item: str(item.get("title")))
    work_by_title = {str(item.get("title")): item for item in works}
    print(f"[seed] catalog: {len(works)} works, {len(library_items)} libraries", file=sys.stderr)

    # 5. Collections (create missing, then replace the ordered item list).
    _, collection_payload, _ = client.request("GET", "/api/v1/collections")
    existing = collection_payload.get("collections") or collection_payload.get("items") or []
    existing_by_name = {str(item.get("name")): item for item in existing}
    collection_state = []
    for plan in collections_plan(work_by_title, {item.get("id"): item for item in library_items}):
        if not plan["items"]:
            continue
        current = existing_by_name.get(plan["name"])
        if current is None:
            _, created, _ = client.request(
                "POST",
                "/api/v1/collections",
                {"name": plan["name"], "description": plan["description"]},
                csrf=True,
            )
            collection_id = str((created.get("collection") or created).get("id") or created.get("id"))
        else:
            collection_id = str(current.get("id"))
        client.request(
            "PATCH",
            f"/api/v1/collections/{urllib.parse.quote(collection_id, safe='')}",
            {"items": plan["items"]},
            csrf=True,
        )
        collection_state.append({"id": collection_id, "name": plan["name"], "items": len(plan["items"])})

    # 6. Reading progress (fills Home "Continue reading", History and both readers).
    for entry in progress_plan(work_by_title):
        work_id = urllib.parse.quote(entry.pop("work_id"), safe="")
        client.request("PUT", f"/api/v1/progress/{work_id}", entry, csrf=True)

    # 6b. Dedicated auditor reader account: own progress + collection so the
    # read-only audit agents never rotate the admin session used by capture.sh.
    auditor_state = seed_auditor_state(base_url, work_by_title)

    # 7. Pick the catalog slices the screenshot matrix needs.
    def pick(title: str) -> dict | None:
        return work_by_title.get(title)

    pages_work = pick("The Lantern Sea Vol. 1") or next(
        (item for item in works if item.get("render_pipeline") == "pages" and int(item.get("page_count") or 0) >= 3), None
    )
    text_work = pick("Ash and Petal") or next(
        (item for item in works if item.get("render_pipeline") == "text"), None
    )
    series_candidates = [item for item in works if item.get("series_id")]
    series_work = pick("The Lantern Sea Vol. 2") or (series_candidates[0] if series_candidates else None)
    detail_work = pick("Skybound Vol. 1") or series_candidates[0] if series_candidates else pick("Night Market Vol. 1")
    if pages_work is None or text_work is None:
        raise RuntimeError("demo catalog is missing a pages or text work; check the scan output")

    catalog_works = [
        {
            "id": item.get("id"),
            "title": item.get("title"),
            "format": item.get("format"),
            "media_type": item.get("media_type"),
            "render_pipeline": item.get("render_pipeline"),
            "series_id": item.get("series_id"),
            "series_title": item.get("series_title"),
            "page_count": item.get("page_count"),
            "chapter_count": item.get("chapter_count"),
        }
        for item in works
    ]
    series = {}
    for item in works:
        series_id = item.get("series_id")
        if series_id and series_id not in series:
            series[series_id] = {
                "id": series_id,
                "title": item.get("series_title"),
                "work_ids": [
                    candidate.get("id")
                    for candidate in works
                    if candidate.get("series_id") == series_id
                ],
            }

    summary = {
        "seeded_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "refreshed_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "account": account,
        "works_count": len(works),
        "libraries": library_items,
        "series": list(series.values()),
        "collections": collection_state,
        "auditor": auditor_state,
        "auditor_accounts": auditor_accounts,
        "works": catalog_works,
        "pick": {
            "pages_work_id": pages_work.get("id"),
            "pages_work_title": pages_work.get("title"),
            "text_work_id": text_work.get("id"),
            "text_work_title": text_work.get("title"),
            "series_work_id": (series_work or pages_work).get("id"),
            "series_work_title": (series_work or pages_work).get("title"),
            "detail_work_id": (detail_work or pages_work).get("id"),
            "detail_work_title": (detail_work or pages_work).get("title"),
            "search_query": "lantern",
        },
    }

    state = {}
    if state_file.exists():
        try:
            state = json.loads(state_file.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            state = {}
    state.update(
        {
            "schema": 1,
            "base_url": base_url,
            "auditor_user": AUDITOR_USERNAME,
            "auditor_password": AUDITOR_PASSWORD,
            "auditor_accounts": auditor_accounts,
            "catalog_seeded": True,
            "catalog": summary,
        }
    )
    state_file.parent.mkdir(parents=True, exist_ok=True)
    tmp = state_file.with_suffix(".tmp")
    tmp.write_text(json.dumps(state, indent=2, sort_keys=False) + "\n", encoding="utf-8")
    tmp.replace(state_file)
    return summary


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def cmd_gen_catalog(args: argparse.Namespace) -> int:
    root = Path(args.library_root)
    summary = generate_catalog(root)
    print(json.dumps(summary))
    return 0


def cmd_write_config(args: argparse.Namespace) -> int:
    fd_bin = args.fd_bin or shutil.which("fd") or "fd"
    config = write_config(Path(args.state_dir), int(args.port), fd_bin)
    print(config)
    return 0


def cmd_seed(args: argparse.Namespace) -> int:
    summary = seed(
        args.base_url,
        args.admin_user,
        args.admin_password,
        Path(args.state_dir),
        Path(args.state_file),
    )
    print(
        json.dumps(
            {
                "works_count": summary["works_count"],
                "pick": summary["pick"],
                "auditor": summary.get("auditor"),
                "auditor_accounts": summary.get("auditor_accounts"),
            }
        )
    )
    return 0


def cmd_health(args: argparse.Namespace) -> int:
    try:
        with urllib.request.urlopen(args.base_url.rstrip("/") + "/health", timeout=5) as response:
            payload = response.read().decode("utf-8", "replace")
            print(payload)
            return 0 if response.status == 200 else 1
    except (urllib.error.URLError, OSError) as error:
        print(f"health check failed: {error}", file=sys.stderr)
        return 1


def cmd_emit_shell(args: argparse.Namespace) -> int:
    state_file = Path(args.state_file)
    if not state_file.exists():
        print(f"state file not found: {state_file}", file=sys.stderr)
        return 1
    state = json.loads(state_file.read_text(encoding="utf-8"))
    catalog = state.get("catalog") or {}
    pick = catalog.get("pick") or {}
    values = {
        "BASE_URL": state.get("base_url", ""),
        "PORT": state.get("port", ""),
        "ADMIN_USER": state.get("admin_user", ""),
        "ADMIN_PASSWORD": state.get("admin_password", ""),
        "AUDITOR_USER": state.get("auditor_user", ""),
        "AUDITOR_PASSWORD": state.get("auditor_password", ""),
        "PAGES_WORK_ID": pick.get("pages_work_id", ""),
        "PAGES_WORK_TITLE": pick.get("pages_work_title", ""),
        "TEXT_WORK_ID": pick.get("text_work_id", ""),
        "TEXT_WORK_TITLE": pick.get("text_work_title", ""),
        "SERIES_WORK_ID": pick.get("series_work_id", ""),
        "SERIES_WORK_TITLE": pick.get("series_work_title", ""),
        "DETAIL_WORK_ID": pick.get("detail_work_id", ""),
        "DETAIL_WORK_TITLE": pick.get("detail_work_title", ""),
        "SEARCH_QUERY": pick.get("search_query", "lantern"),
        "WORKS_COUNT": catalog.get("works_count", 0),
        "COLLECTION_ID": (catalog.get("collections") or [{}])[0].get("id", ""),
        "STATE_FILE": str(state_file),
        "STATE_DIR": str(state_file.parent),
    }
    for key, value in values.items():
        print(f"export {key}={shlex.quote(str(value))}")
    return 0


def cmd_refresh_state(args: argparse.Namespace) -> int:
    catalog = refresh_state_from_api(
        args.base_url, args.admin_user, args.admin_password, Path(args.state_file)
    )
    print(json.dumps({"works_count": catalog["works_count"], "pick": catalog["pick"], "refreshed_at": catalog["refreshed_at"]}))
    return 0


def cmd_summary(args: argparse.Namespace) -> int:
    state_file = Path(args.state_file)
    if not state_file.exists():
        print("{}")
        return 1
    state = json.loads(state_file.read_text(encoding="utf-8"))
    catalog = state.get("catalog") or {}
    summary = {
        "base_url": state.get("base_url"),
        "port": state.get("port"),
        "pid": state.get("pid"),
        "server_bin": state.get("server_bin"),
        "catalog_seeded": state.get("catalog_seeded", False),
        "works_count": catalog.get("works_count"),
        "seeded_at": catalog.get("seeded_at"),
        "pick": catalog.get("pick"),
        "collections": catalog.get("collections"),
        "works": [
            {
                "id": item.get("id"),
                "title": item.get("title"),
                "format": item.get("format"),
                "series_title": item.get("series_title"),
            }
            for item in (catalog.get("works") or [])
        ],
    }
    print(json.dumps(summary, indent=2))
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Luthesca UI deep-dive demo helpers")
    parser.add_argument("--state-dir", default=str(DEFAULT_STATE_DIR))
    sub = parser.add_subparsers(dest="command", required=True)

    gen = sub.add_parser("gen-catalog", help="write the synthetic demo library")
    gen.add_argument("--library-root", default=str(DEFAULT_STATE_DIR / "library"))
    gen.set_defaults(func=cmd_gen_catalog)

    config = sub.add_parser("write-config", help="write the private env.yaml")
    config.add_argument("--port", type=int, required=True)
    config.add_argument("--fd-bin", default="")
    config.set_defaults(func=cmd_write_config)

    seed_parser = sub.add_parser("seed", help="bootstrap + scan + collections + progress")
    seed_parser.add_argument("--base-url", required=True)
    seed_parser.add_argument("--admin-user", required=True)
    seed_parser.add_argument("--admin-password", required=True)
    seed_parser.add_argument("--state-file", default=str(DEFAULT_STATE_DIR / "state.json"))
    seed_parser.set_defaults(func=cmd_seed)

    health = sub.add_parser("health", help="probe GET /health")
    health.add_argument("--base-url", required=True)
    health.set_defaults(func=cmd_health)

    emit = sub.add_parser("emit-shell", help="print shell variable assignments for bash")
    emit.add_argument("--state-file", default=str(DEFAULT_STATE_DIR / "state.json"))
    emit.set_defaults(func=cmd_emit_shell)

    refresh = sub.add_parser("refresh-state", help="re-read live catalog ids into state.json")
    refresh.add_argument("--base-url", required=True)
    refresh.add_argument("--admin-user", required=True)
    refresh.add_argument("--admin-password", required=True)
    refresh.add_argument("--state-file", default=str(DEFAULT_STATE_DIR / "state.json"))
    refresh.set_defaults(func=cmd_refresh_state)

    summary = sub.add_parser("summary", help="print a compact state.json summary")
    summary.add_argument("--state-file", default=str(DEFAULT_STATE_DIR / "state.json"))
    summary.set_defaults(func=cmd_summary)

    args = parser.parse_args(argv)
    return int(args.func(args))


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except (ApiError, RuntimeError) as error:
        print(f"error: {error}", file=sys.stderr)
        sys.exit(1)
