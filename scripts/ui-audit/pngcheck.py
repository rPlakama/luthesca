#!/usr/bin/env python3
"""Luthesca UI deep-dive — PNG validation + window-content cropping (U0).

`niri msg action screenshot-window` captures the whole composited surface of a
floating window: the window content plus the niri drop shadow (transparent,
alpha < 255) around it. At scale 1.25 a 1440x900 logical window therefore
arrives as a slightly larger 1808x1130 RGBA PNG (probe: opaque content rect
1800x1125 at a variable offset inside the shadow margin).

This script:
  1. validates the PNG signature + IHDR;
  2. finds the opaque (alpha == 255) content rectangle;
  3. crops to that rectangle and re-encodes the PNG (default filter 0, zlib);
  4. asserts the cropped size equals round(viewport * scale) within 1 px;
  5. asserts the image is not blank/uniform (sampled unique colours + luma
     standard deviation);
  6. prints a JSON report (9999-style exit code 1 when a check fails).

Usage:
  pngcheck.py --input raw.png --output final.png --viewport 1440x900 [--scale 1.25] \
              [--min-unique 24] [--json report.json]
"""

from __future__ import annotations

import argparse
import json
import math
import struct
import sys
import zlib
from pathlib import Path

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def fail(message: str) -> int:
    print(json.dumps({"ok": False, "error": message}))
    return 1


def read_png(path: Path) -> tuple[int, int, bytes]:
    data = path.read_bytes()
    if not data.startswith(PNG_SIGNATURE):
        raise ValueError("not a PNG file (bad signature)")
    if len(data) < 33 or data[12:16] != b"IHDR":
        raise ValueError("missing IHDR chunk")
    width, height, bit_depth, color_type, compression, filter_method, interlace = struct.unpack(
        ">IIBBBBB", data[16:29]
    )
    if bit_depth != 8 or color_type not in (2, 6) or compression != 0 or filter_method != 0 or interlace != 0:
        raise ValueError(
            f"unsupported PNG (bit_depth={bit_depth} color_type={color_type} interlace={interlace}); "
            "expected 8-bit non-interlaced RGB/RGBA"
        )
    bpp = 4 if color_type == 6 else 3
    stride = width * bpp
    decompressor = zlib.decompressobj()
    raw = bytearray()
    offset = 8
    while offset < len(data):
        if offset + 8 > len(data):
            raise ValueError("truncated chunk header")
        length = struct.unpack(">I", data[offset : offset + 4])[0]
        kind = data[offset + 4 : offset + 8]
        payload = data[offset + 8 : offset + 8 + length]
        offset += 12 + length
        if kind == b"IDAT":
            raw += decompressor.decompress(payload)
        elif kind == b"IEND":
            break
    if len(raw) < height * (stride + 1):
        raise ValueError("truncated image data")
    pixels = bytearray(width * height * bpp)
    previous = bytearray(stride)
    position = 0
    for y in range(height):
        filter_type = raw[position]
        position += 1
        row = bytearray(raw[position : position + stride])
        position += stride
        if filter_type == 1:
            for index in range(bpp, stride):
                row[index] = (row[index] + row[index - bpp]) & 0xFF
        elif filter_type == 2:
            for index in range(stride):
                row[index] = (row[index] + previous[index]) & 0xFF
        elif filter_type == 3:
            for index in range(stride):
                left = row[index - bpp] if index >= bpp else 0
                row[index] = (row[index] + ((left + previous[index]) >> 1)) & 0xFF
        elif filter_type == 4:
            for index in range(stride):
                left = row[index - bpp] if index >= bpp else 0
                up = previous[index]
                up_left = previous[index - bpp] if index >= bpp else 0
                estimate = left + up - up_left
                pa, pb, pc = abs(estimate - left), abs(estimate - up), abs(estimate - up_left)
                predictor = left if (pa <= pb and pa <= pc) else (up if pb <= pc else up_left)
                row[index] = (row[index] + predictor) & 0xFF
        elif filter_type != 0:
            raise ValueError(f"unknown PNG filter type {filter_type} on row {y}")
        pixels[y * stride : (y + 1) * stride] = row
        previous = row
    return width, height, bytes(pixels)


def opaque_bbox(width: int, height: int, pixels: bytes) -> tuple[int, int, int, int] | None:
    min_x, min_y, max_x, max_y = width, height, -1, -1
    if len(pixels) == width * height * 4:
        for y in range(height):
            row_start = y * width * 4
            for x in range(width):
                if pixels[row_start + x * 4 + 3] == 255:
                    if x < min_x:
                        min_x = x
                    if x > max_x:
                        max_x = x
                    if y < min_y:
                        min_y = y
                    if y > max_y:
                        max_y = y
    else:
        min_x, min_y, max_x, max_y = 0, 0, width - 1, height - 1
    if max_x < min_x or max_y < min_y:
        return None
    return min_x, min_y, max_x, max_y


def encode_png(width: int, height: int, pixels_rgba: bytes) -> bytes:
    stride = width * 4
    filtered = bytearray(height * (stride + 1))
    for y in range(height):
        start = y * (stride + 1)
        filtered[start] = 0
        filtered[start + 1 : start + 1 + stride] = pixels_rgba[y * stride : (y + 1) * stride]

    def chunk(tag: bytes, payload: bytes) -> bytes:
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag + payload) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return PNG_SIGNATURE + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(filtered), 6)) + chunk(b"IEND", b"")


def rgb_at(pixels: bytes, width: int, x: int, y: int) -> tuple[int, int, int]:
    index = (y * width + x) * 4
    return pixels[index], pixels[index + 1], pixels[index + 2], pixels[index + 3]


def sampled_quality(width: int, height: int, pixels: bytes) -> dict:
    step = max(1, min(width, height) // 180)
    unique: set[tuple[int, int, int]] = set()
    luma_values: list[float] = []
    dark = light = 0
    total = 0
    for y in range(0, height, step):
        for x in range(0, width, step):
            red, green, blue, _alpha = rgb_at(pixels, width, x, y)
            unique.add((red >> 2, green >> 2, blue >> 2))
            luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue
            luma_values.append(luma)
            if luma < 20:
                dark += 1
            if luma > 235:
                light += 1
            total += 1
    mean = sum(luma_values) / max(1, len(luma_values))
    variance = sum((value - mean) ** 2 for value in luma_values) / max(1, len(luma_values))
    return {
        "sampled_pixels": total,
        "unique_colors": len(unique),
        "luma_mean": round(mean, 2),
        "luma_stddev": round(math.sqrt(variance), 2),
        "very_dark_ratio": round(dark / max(1, total), 3),
        "very_light_ratio": round(light / max(1, total), 3),
    }


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Validate and crop a niri window screenshot")
    parser.add_argument("--input", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--viewport", required=True, help="logical viewport, e.g. 1440x900")
    parser.add_argument("--scale", type=float, default=1.25)
    parser.add_argument("--min-unique", type=int, default=24)
    parser.add_argument("--min-stddev", type=float, default=6.0)
    parser.add_argument("--json", default="")
    args = parser.parse_args(argv)

    source = Path(args.input)
    destination = Path(args.output)
    try:
        viewport_width, viewport_height = (int(part) for part in args.viewport.lower().split("x"))
    except ValueError:
        return fail(f"bad --viewport {args.viewport!r} (expected WxH)")

    try:
        width, height, pixels = read_png(source)
    except (OSError, ValueError) as error:
        return fail(f"{source}: {error}")

    bbox = opaque_bbox(width, height, pixels)
    if bbox is None:
        return fail(f"{source}: no opaque window content found (blank/transparent capture)")
    min_x, min_y, max_x, max_y = bbox
    cropped_width = max_x - min_x + 1
    cropped_height = max_y - min_y + 1
    expected_width = max(1, round(viewport_width * args.scale))
    expected_height = max(1, round(viewport_height * args.scale))
    size_ok = abs(cropped_width - expected_width) <= 1 and abs(cropped_height - expected_height) <= 1

    stride = width * 4
    cropped = bytearray(cropped_width * cropped_height * 4)
    for row in range(cropped_height):
        start = (min_y + row) * stride + min_x * 4
        cropped[row * cropped_width * 4 : (row + 1) * cropped_width * 4] = pixels[start : start + cropped_width * 4]
    quality = sampled_quality(cropped_width, cropped_height, bytes(cropped))
    content_ok = quality["unique_colors"] >= args.min_unique and quality["luma_stddev"] >= args.min_stddev

    report = {
        "ok": bool(size_ok and content_ok),
        "input": str(source),
        "output": str(destination),
        "raw_size": [width, height],
        "content_rect": [min_x, min_y, cropped_width, cropped_height],
        "png_size": [cropped_width, cropped_height],
        "viewport": [viewport_width, viewport_height],
        "scale": args.scale,
        "expected_png_size": [expected_width, expected_height],
        "size_ok": size_ok,
        "content_ok": content_ok,
        "quality": quality,
    }

    if size_ok and content_ok:
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_bytes(encode_png(cropped_width, cropped_height, bytes(cropped)))
        report["bytes"] = destination.stat().st_size
        report["sha256"] = __import__("hashlib").sha256(destination.read_bytes()).hexdigest()
    if args.json:
        Path(args.json).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Exception as error:  # pragma: no cover - defensive CLI boundary
        sys.exit(fail(f"{type(error).__name__}: {error}"))
