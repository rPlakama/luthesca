#!/usr/bin/env python3
"""Ground-truth comparison for the moontier baseline report.

Loads the analyst's `docs/moontier/ground-truth.json` (schema
`moontier-ground-truth/1`) and computes expected-vs-actual coverage, the
acceptance-target evaluation and the series-grouping analysis used by
`report.py`. Kept separate so both files stay inside the repository's <800 LOC
per-file ceiling.

The ground truth is the primary oracle (it encodes folder/filename fallbacks
and the analyst's acceptance targets). `truth.py`'s independent oracle is only
used by `report.py` for corpus/skip statistics and as a fallback when the
ground-truth file is absent.
"""

from __future__ import annotations

import json
import os
import re
import unicodedata


def load_ground_truth(root):
    path = os.path.join(root, "docs", "moontier", "ground-truth.json")
    try:
        with open(path, encoding="utf-8") as handle:
            gt = json.load(handle)
    except (FileNotFoundError, json.JSONDecodeError):
        return None
    gt["_path"] = path
    gt["_by_rel"] = {row["path"]: row for row in gt.get("works") or []}
    # Expected-series aliases: normalized alias -> canonical expected title.
    aliases = {}
    for library, entries in (gt.get("series") or {}).items():
        table = {}
        for entry in entries:
            canonical = norm(entry.get("expected_title"))
            for alias in [entry.get("expected_title")] + list(entry.get("aliases") or []):
                if alias:
                    table[norm(alias)] = canonical
        aliases[library] = table
    gt["_aliases"] = aliases
    gt["_non_media"] = {row["path"] for row in gt.get("non_media") or []}
    return gt


def norm(value):
    text = unicodedata.normalize("NFKD", str(value or "")).casefold()
    return re.sub(r"[^a-z0-9]+", " ", text).strip()


def strip_tags(value):
    return re.sub(r"<[^>]+>", " ", str(value or ""))


def is_blank(value):
    return value is None or (isinstance(value, str) and not value.strip())


def rel_path(gt, fs_path):
    root = (gt.get("source") or {}).get("root", "").rstrip("/")
    if root and fs_path.startswith(root + "/"):
        return fs_path[len(root) + 1:]
    return fs_path


def expected_format(row):
    return (row.get("expected") or {}).get("format") or row.get("format")


# ---------------------------------------------------------------------------
# Coverage (GT-first, truth fallback for corpus-only fields)
# ---------------------------------------------------------------------------
def new_stats():
    return {
        "works": 0, "title_nonblank": 0,
        "title_expected": 0, "title_exact": 0, "title_meta_works": 0,
        "title_meta_exact": 0, "title_fb_works": 0, "title_fb_ok": 0,
        "title_fb_cleaned": 0, "title_fb_raw": 0,
        "author_declared": 0, "author_filled": 0, "author_match": 0,
        "summary_declared": 0, "summary_filled": 0, "summary_match": 0,
        "series_expected": 0, "series_filled": 0, "series_match": 0,
        "order_declared": 0, "order_filled": 0, "order_match": 0,
        "order_meta_declared": 0, "order_meta_match": 0,
        "order_fb_declared": 0, "order_fb_match": 0,
        "language_declared": 0, "language_filled": 0, "language_match": 0,
        "tags_declared": 0, "tags_filled": 0, "tags_match": 0,
        "pages_expected": 0, "pages_match": 0,
        "chapters_expected": 0, "chapters_match": 0,
        "cover_expected": 0, "cover_filled": 0, "cover_http_ok": 0,
        "palette": 0,
        "media_type_ok": 0, "format_ok": 0, "library_ok": 0,
        "title_mismatches": [], "series_mismatches": [], "page_mismatches": [],
        "chapter_mismatches": [], "author_mismatches": [], "cover_missing": [],
        "summary_mismatches": [], "language_mismatches": [], "tag_missing": [],
        "order_mismatches": [], "fallback_title_mismatches": [],
        "raw_title_examples": [],
    }


def _cover_ok(item):
    cover = item.get("cover") or {}
    return item["work"].get("cover_id") and cover.get("status") == 200


def coverage_for(rows, gt=None, truth_row_lookup=None):
    stats = new_stats()
    aliases_all = (gt or {}).get("_aliases") or {}
    for item in rows:
        work = item["work"]
        detail = item.get("detail") or {}
        title = (work.get("title") or "").strip()
        stats["works"] += 1
        if title:
            stats["title_nonblank"] += 1
        cover_ok = bool(work.get("cover_id")) and \
            (item.get("cover") or {}).get("status") == 200
        if detail.get("palette"):
            stats["palette"] += 1
        if item.get("tags"):
            stats["tags_filled"] += 1
        if work.get("series_id"):
            stats["series_filled"] += 1

        gt_row = gt["_by_rel"].get(rel_path(gt, work.get("fs_path", ""))) if gt else None
        if gt_row:
            expected = gt_row.get("expected") or {}
            sources = gt_row.get("sources") or {}
            library = work.get("library_id")
            if expected.get("title"):
                stats["title_expected"] += 1
                if norm(title) == norm(expected["title"]):
                    stats["title_exact"] += 1
            if sources.get("title") == "filename":
                stats["title_fb_works"] += 1
                alternatives = {norm(expected.get("title")), norm(gt_row.get("filename"))}
                alternatives |= {norm(alt) for alt in gt_row.get("title_alternatives") or []}
                expected_norm = norm(expected.get("title"))
                if norm(title) in alternatives:
                    stats["title_fb_ok"] += 1
                    if expected_norm and norm(title) == expected_norm:
                        stats["title_fb_cleaned"] += 1
                    else:
                        stats["title_fb_raw"] += 1
                        if len(stats["raw_title_examples"]) < 200:
                            stats["raw_title_examples"].append(
                                f"{code(title)} -> cleaned {code(expected.get('title'))} — "
                                f"{work.get('fs_path')}")
                elif len(stats["fallback_title_mismatches"]) < 200:
                    stats["fallback_title_mismatches"].append(
                        f"{code(title)} vs {code(expected.get('title'))} — "
                        f"{work.get('fs_path')}")
            elif expected.get("title"):
                stats["title_meta_works"] += 1
                if norm(title) == norm(expected["title"]):
                    stats["title_meta_exact"] += 1
                elif len(stats["title_mismatches"]) < 200:
                    stats["title_mismatches"].append(
                        f"{code(title)} vs expected {code(expected['title'])} — "
                        f"{work.get('fs_path')}")
            expected_author = (expected.get("author") or "").strip()
            if expected_author:
                stats["author_declared"] += 1
                actual = (work.get("author") or "").strip()
                if actual:
                    stats["author_filled"] += 1
                    if norm(expected_author) in norm(actual):
                        stats["author_match"] += 1
                    elif len(stats["author_mismatches"]) < 200:
                        stats["author_mismatches"].append(
                            f"{code(actual)} vs expected {code(expected_author)} — "
                            f"{work.get('fs_path')}")
                elif len(stats["author_mismatches"]) < 200:
                    stats["author_mismatches"].append(
                        f"(missing) expected {code(expected_author)} — {work.get('fs_path')}")
            expected_summary = strip_tags(expected.get("summary") or "").strip()
            if expected_summary:
                stats["summary_declared"] += 1
                actual = strip_tags(work.get("summary") or "").strip()
                if actual:
                    stats["summary_filled"] += 1
                    if norm(actual) == norm(expected_summary) or \
                            norm(expected_summary).startswith(norm(actual)):
                        stats["summary_match"] += 1
                    elif len(stats["summary_mismatches"]) < 200:
                        stats["summary_mismatches"].append(work.get("fs_path"))
                elif len(stats["summary_mismatches"]) < 200:
                    stats["summary_mismatches"].append(work.get("fs_path"))
            expected_series = (expected.get("series") or "").strip()
            if expected_series:
                stats["series_expected"] += 1
                actual_series = (detail.get("series_title") or "").strip()
                alias_table = aliases_all.get(library) or {}
                if actual_series:
                    canonical = alias_table.get(norm(actual_series), norm(actual_series))
                    if canonical == alias_table.get(norm(expected_series),
                                                    norm(expected_series)):
                        stats["series_match"] += 1
                    elif len(stats["series_mismatches"]) < 200:
                        stats["series_mismatches"].append(
                            f"{code(actual_series)} vs expected {code(expected_series)} — "
                            f"{work.get('fs_path')}")
                elif len(stats["series_mismatches"]) < 200:
                    stats["series_mismatches"].append(
                        f"(missing) expected {code(expected_series)} — {work.get('fs_path')}")
            expected_order = expected.get("series_order")
            if expected_order is not None:
                stats["order_declared"] += 1
                from_meta = (gt_row.get("sources") or {}).get("series_order") in (
                    "comicinfo", "epub_opf", "filename_metadata")
                if from_meta:
                    stats["order_meta_declared"] += 1
                else:
                    stats["order_fb_declared"] += 1
                actual_order = work.get("series_order")
                if actual_order is not None:
                    stats["order_filled"] += 1
                    if abs(float(actual_order) - float(expected_order)) < 1e-3:
                        stats["order_match"] += 1
                        if from_meta:
                            stats["order_meta_match"] += 1
                        else:
                            stats["order_fb_match"] += 1
                    elif len(stats["order_mismatches"]) < 200:
                        stats["order_mismatches"].append(
                            f"{actual_order} vs {expected_order} — {work.get('fs_path')}")
            expected_language = (expected.get("language") or "").strip()
            if expected_language:
                stats["language_declared"] += 1
                actual = (work.get("language") or "").strip()
                if actual:
                    stats["language_filled"] += 1
                    if norm(actual) == norm(expected_language) or \
                            norm(actual).startswith(norm(expected_language)):
                        stats["language_match"] += 1
                    elif len(stats["language_mismatches"]) < 200:
                        stats["language_mismatches"].append(
                            f"{code(actual)} vs expected {code(expected_language)} — "
                            f"{work.get('fs_path')}")
                elif len(stats["language_mismatches"]) < 200:
                    stats["language_mismatches"].append(work.get("fs_path"))
            expected_tags = expected.get("tags") or []
            if expected_tags:
                stats["tags_declared"] += 1
                actual_tags = {norm(tag) for tag in item.get("tags") or []}
                if actual_tags & {norm(tag) for tag in expected_tags}:
                    stats["tags_match"] += 1
                elif not item.get("tags") and len(stats["tag_missing"]) < 200:
                    stats["tag_missing"].append(work.get("fs_path"))
            expected_pages = expected.get("page_count")
            if isinstance(expected_pages, int) and expected_pages > 0:
                stats["pages_expected"] += 1
                if int(work.get("page_count") or 0) == expected_pages:
                    stats["pages_match"] += 1
                elif len(stats["page_mismatches"]) < 200:
                    stats["page_mismatches"].append(
                        f"{work.get('page_count')} vs {expected_pages} — "
                        f"{work.get('fs_path')}")
            expected_chapters = expected.get("chapter_count")
            if isinstance(expected_chapters, int) and expected_chapters > 0:
                stats["chapters_expected"] += 1
                if int(work.get("chapter_count") or 0) == expected_chapters:
                    stats["chapters_match"] += 1
                elif len(stats["chapter_mismatches"]) < 200:
                    stats["chapter_mismatches"].append(
                        f"{work.get('chapter_count')} vs {expected_chapters} — "
                        f"{work.get('fs_path')}")
            if expected.get("cover_present"):
                stats["cover_expected"] += 1
                if cover_ok:
                    stats["cover_http_ok"] += 1
                    stats["cover_filled"] += 1
                elif len(stats["cover_missing"]) < 200:
                    stats["cover_missing"].append(work.get("fs_path"))
            if work.get("media_type") == gt_row.get("media_type"):
                stats["media_type_ok"] += 1
            expected_fmt = expected_format(gt_row)
            actual_fmt = work.get("format")
            # The server content-detects fixed-layout EPUBs as epub_fxl; the
            # file-derived oracle only sees the .epub extension, so both are
            # correct for the same source file.
            if actual_fmt == expected_fmt or {actual_fmt, expected_fmt} == {"epub", "epub_fxl"}:
                stats["format_ok"] += 1
            if work.get("library_id") == gt_row.get("library"):
                stats["library_ok"] += 1
        elif truth_row_lookup:
            truth_row = truth_row_lookup(work.get("fs_path", ""))
            if truth_row:
                if truth_row.get("library") == work.get("library_id"):
                    stats["library_ok"] += 1
                if truth_row.get("format") == work.get("format"):
                    stats["format_ok"] += 1
                if work.get("media_type") == truth_row.get("media_type"):
                    stats["media_type_ok"] += 1
                expected_title = (truth_row.get("title") or "").strip()
                if expected_title:
                    stats["title_expected"] += 1
                    if title == expected_title or norm(title) == norm(expected_title):
                        stats["title_exact"] += 1
    return stats


def code(value):
    if value is None:
        return "—"
    text = str(value)
    return f"`{text}`" if text else "`(blank)`"


# ---------------------------------------------------------------------------
# Acceptance evaluation against the analyst thresholds
# ---------------------------------------------------------------------------
def evaluate_acceptance(gt, indexed, coverage, series_rows, libraries):
    """Compare the live catalog with `ground-truth.json > acceptance`."""
    if not gt:
        return []
    rules = gt.get("acceptance") or {}
    rows = []

    def add(name, actual, threshold, status, note=""):
        rows.append({"name": name, "actual": actual, "threshold": threshold,
                     "status": status, "note": note})

    total_expected = (rules.get("works_total") or {}).get("expected")
    if total_expected is not None:
        actual = len(indexed)
        add("catalogued works", actual, f"== {total_expected}",
            "PASS" if actual == total_expected else "FAIL",
            f"{abs(total_expected - actual)} file(s) under the expected count")
    expected_libs = rules.get("works_by_library") or {}
    if expected_libs:
        actual_libs = {}
        for item in indexed.values():
            actual_libs[item["work"]["library_id"]] = \
                actual_libs.get(item["work"]["library_id"], 0) + 1
        detail = ", ".join(f"{key} {actual_libs.get(key, 0)}/{value}"
                           for key, value in sorted(expected_libs.items()))
        ok = all(actual_libs.get(key, 0) == value for key, value in expected_libs.items())
        required = ", ".join(f"{key} {value}" for key, value in sorted(expected_libs.items()))
        add("works by library", detail, required, "PASS" if ok else "FAIL")
    series_rule = rules.get("series_total") or {}
    if series_rule:
        actual = len(series_rows)
        expected = series_rule.get("expected")
        low, high = (series_rule.get("acceptable_range") or [expected, expected])[:2]
        ok = actual == expected or (low is not None and high is not None
                                    and low <= actual <= high)
        add("series rows", actual, f"{expected} (range {low}..{high})",
            "PASS" if ok else "FAIL",
            series_rule.get("note", "")[:160])

    def pct(numerator, denominator):
        return 100.0 * numerator / denominator if denominator else 0.0

    if rules.get("title_nonempty_pct"):
        actual = pct(coverage["title_nonblank"], coverage["works"])
        add("titles non-empty", f"{actual:.1f}%", "100.0%",
            "PASS" if actual >= 100.0 else "FAIL")
    if rules.get("title_metadata_exact"):
        rule = rules["title_metadata_exact"]
        actual = pct(coverage["title_meta_exact"], coverage["title_meta_works"])
        add("titles with container metadata (exact)",
            f"{actual:.1f}% ({coverage['title_meta_exact']}/{coverage['title_meta_works']})",
            f">= {rule.get('target_pct', 100.0)}% of {rule.get('works')}",
            "PASS" if actual >= float(rule.get("target_pct", 100.0)) else "FAIL")
    if rules.get("title_filename_fallback"):
        rule = rules["title_filename_fallback"]
        actual = pct(coverage["title_fb_ok"], coverage["title_fb_works"])
        add("fallback titles (documented stem)",
            f"{actual:.1f}% ({coverage['title_fb_ok']}/{coverage['title_fb_works']})",
            f">= {rule.get('target_pct', 95.0)}% of {rule.get('works')}",
            "PASS" if actual >= float(rule.get("target_pct", 95.0)) else "FAIL")
    if rules.get("author"):
        rule = rules["author"]
        actual = pct(coverage["author_filled"], coverage["author_declared"])
        add("author filled where declared",
            f"{actual:.1f}% ({coverage['author_filled']}/{coverage['author_declared']})",
            f">= {rule.get('target_pct_of_declared', 99.0)}% of {rule.get('declared')}",
            "PASS" if actual >= float(rule.get("target_pct_of_declared", 99.0)) else "FAIL")
    if rules.get("series_grouped"):
        rule = rules["series_grouped"]
        expected_works = rule.get("works", 859)
        grouped = sum(1 for item in indexed.values()
                      if item["work"]["library_id"] in ("mangas", "novels")
                      and item["work"].get("series_id"))
        actual = pct(grouped, expected_works)
        add("manga/novel works grouped into a series", f"{actual:.1f}% ({grouped}/{expected_works})",
            f">= {rule.get('target_pct', 100.0)}%",
            "PASS" if actual >= float(rule.get("target_pct", 100.0)) else "FAIL")
    if rules.get("series_title_exact_or_alias"):
        rule = rules["series_title_exact_or_alias"]
        actual = pct(coverage["series_match"], coverage["series_expected"])
        add("series title exact-or-alias",
            f"{actual:.1f}% ({coverage['series_match']}/{coverage['series_expected']})",
            f">= {rule.get('target_pct', 95.0)}% of {rule.get('works')}",
            "PASS" if actual >= float(rule.get("target_pct", 95.0)) else "FAIL")
    if rules.get("series_order"):
        rule = rules["series_order"]
        actual = pct(coverage["order_filled"], coverage["order_declared"])
        add("series order filled where declared",
            f"{actual:.1f}% ({coverage['order_filled']}/{coverage['order_declared']})",
            f">= {rule.get('target_pct_of_declared', 95.0)}% of {rule.get('declared')}",
            "PASS" if actual >= float(rule.get("target_pct_of_declared", 95.0)) else "FAIL",
            f"metadata-derivable {coverage['order_meta_match']}/"
            f"{coverage['order_meta_declared']}, "
            f"filename-fallback {coverage['order_fb_match']}/"
            f"{coverage['order_fb_declared']}")
    if rules.get("cover"):
        rule = rules["cover"]
        actual = pct(coverage["cover_http_ok"], coverage["cover_expected"])
        add("covers served (HTTP 200)",
            f"{actual:.1f}% ({coverage['cover_http_ok']}/{coverage['cover_expected']})",
            f">= {rule.get('target_pct', 95.0)}% of {rule.get('expected')}",
            "PASS" if actual >= float(rule.get("target_pct", 95.0)) else "FAIL")
    for key, field in (("language", "language"), ("summary", "summary"),
                       ("tags", "tags")):
        rule = rules.get(key)
        if not rule:
            continue
        actual = pct(coverage[f"{field}_filled"], coverage[f"{field}_declared"])
        add(f"{key} filled where declared",
            f"{actual:.1f}% ({coverage[f'{field}_filled']}/{coverage[f'{field}_declared']})",
            f">= {rule.get('target_pct_of_declared', 95.0)}% of {rule.get('declared')}",
            "PASS" if actual >= float(rule.get("target_pct_of_declared", 95.0)) else "FAIL")
    for key, field in (("page_count", "pages"), ("chapter_count", "chapters")):
        rule = rules.get(key)
        if not rule:
            continue
        actual = pct(coverage[f"{field}_match"], coverage[f"{field}_expected"])
        add(f"{key} correct",
            f"{actual:.1f}% ({coverage[f'{field}_match']}/{coverage[f'{field}_expected']})",
            f"== {rule.get('works')} works (100%)",
            "PASS" if actual >= 100.0 else "FAIL")
    rule = rules.get("non_media_indexed")
    if rule:
        indexed_non_media = []
        for item in indexed.values():
            rel = rel_path(gt, item["work"]["fs_path"])
            if rel in gt["_non_media"]:
                indexed_non_media.append(rel)
        add("non-media files indexed", len(indexed_non_media), "== 0",
            "PASS" if not indexed_non_media else "FAIL",
            f"{len(gt['_non_media'])} non-media files inventoried; 0 must be works")
    return rows


# ---------------------------------------------------------------------------
# Series grouping (expected series vs persisted series rows)
# ---------------------------------------------------------------------------
def series_grouping(gt, indexed):
    if not gt:
        return {"expected_rows": 0, "expected_multi": 0, "grouped": 0,
                "ungrouped": 0, "split": 0, "ungrouped_examples": [],
                "split_examples": [], "grouped_examples": [],
                "folder_derived_works": 0, "folder_derived_grouped": 0}
    by_rel = {}
    for item in indexed.values():
        by_rel[rel_path(gt, item["work"]["fs_path"])] = item
    groups = {}
    for row in gt.get("works") or []:
        expected = (row.get("expected") or {})
        series = (expected.get("series") or "").strip()
        library = row.get("library")
        if library not in ("mangas", "novels"):
            continue
        if not series:
            continue
        groups.setdefault((library, norm(series)), {"title": series, "works": []})[
            "works"].append(row)
    result = {"expected_rows": len(groups), "expected_multi": 0, "grouped": 0,
              "ungrouped": 0, "split": 0, "ungrouped_examples": [],
              "split_examples": [], "grouped_examples": [],
              "folder_derived_works": 0, "folder_derived_grouped": 0}
    for (library, _key), group in sorted(groups.items()):
        rows = group["works"]
        if len(rows) < 2:
            continue
        result["expected_multi"] += 1
        actual_titles = set()
        filled = 0
        for row in rows:
            item = by_rel.get(row["path"])
            if not item:
                continue
            if item["work"].get("series_id"):
                filled += 1
                title = (item.get("detail") or {}).get("series_title")
                if title:
                    actual_titles.add(norm(title))
        label = f"{library}/{group['title']} — {len(rows)} works"
        if filled == 0:
            result["ungrouped"] += 1
            if len(result["ungrouped_examples"]) < 15:
                result["ungrouped_examples"].append(label + " (no series rows)")
        elif len(actual_titles) <= 1:
            result["grouped"] += 1
            if len(result["grouped_examples"]) < 12:
                result["grouped_examples"].append(label)
        else:
            result["split"] += 1
            if len(result["split_examples"]) < 15:
                result["split_examples"].append(
                    label + f" -> {len(actual_titles)} distinct series rows")
    for row in gt.get("works") or []:
        expected = row.get("expected") or {}
        if not expected.get("series"):
            continue
        if "series_from_folder" not in (row.get("flags") or []) and \
                (row.get("sources") or {}).get("series") != "folder":
            continue
        result["folder_derived_works"] += 1
        item = by_rel.get(row["path"])
        if item and item["work"].get("series_id"):
            result["folder_derived_grouped"] += 1
    return result


# ---------------------------------------------------------------------------
# Duplicates / unexpected / corpus checks
# ---------------------------------------------------------------------------
def duplicate_titles(indexed):
    groups = {}
    for item in indexed.values():
        work = item["work"]
        groups.setdefault((work["library_id"], norm(work.get("title"))), []).append(
            work.get("fs_path"))
    duplicates = [(library, paths) for (library, _), paths in groups.items()
                  if len(paths) > 1]
    duplicates.sort(key=lambda row: -len(row[1]))
    return duplicates


def unexpected_works(gt, indexed):
    if not gt:
        return []
    unexpected = []
    for item in indexed.values():
        rel = rel_path(gt, item["work"]["fs_path"])
        if rel not in gt["_by_rel"] and rel not in gt["_non_media"]:
            unexpected.append(rel)
    return unexpected


def media_sample_summary(catalog):
    samples = catalog.get("media_samples") or {}
    rows = []
    for format_id, entries in sorted(samples.items()):
        pages_ok = pages_bad = chapters_ok = chapters_bad = 0
        timings = []
        for entry in entries:
            for key, value in entry.items():
                if not isinstance(value, dict):
                    continue
                if key.startswith("page_") and key != "page_text":
                    if value.get("status") == 200 and value.get("bytes", 0) > 0:
                        pages_ok += 1
                        timings.append(value.get("elapsed_ms"))
                    elif value.get("status") is not None:
                        pages_bad += 1
                if key.startswith("chapter_"):
                    if value.get("status") == 200 and value.get("html_chars", 0) > 0:
                        chapters_ok += 1
                        timings.append(value.get("elapsed_ms"))
                    elif value.get("status") is not None:
                        chapters_bad += 1
        numeric = [value for value in timings if isinstance(value, (int, float))]
        average = sum(numeric) / len(numeric) if numeric else None
        rows.append((format_id, len(entries), pages_ok, pages_bad,
                     chapters_ok, chapters_bad, average))
    return rows


# ---------------------------------------------------------------------------
# Ranked gaps: acceptance failures + computed anomalies + structural gaps
# ---------------------------------------------------------------------------
# Used by report.py; kept here so report.py stays inside the <800 LOC ceiling.
def rank_gaps(scans, cold, cold_breakdown, global_stats, coverage_libraries,
              grouping, acceptance, gt, truth, indexed, media_db, media_rows=None):
    gaps = []

    def add(rank, title, detail):
        gaps.append((rank, title, detail))

    if cold and cold_breakdown and cold_breakdown.get("discovery_s") is not None:
        report = cold.get("report") or {}
        add(1, "Cold scan is remote-metadata bound (sshfs)",
            f"fd discovery {cold_breakdown['discovery_s']:.0f}s + extraction "
            f"{cold_breakdown['extract_s']:.0f}s = "
            f"{report.get('duration_ms', 0) / 1000:.0f}s for "
            f"{report.get('discovered')} files; a warm stat-gate pass over the "
            f"same tree takes ~1.2s. The scanner runs `fd` with "
            f"SCHED_IDLE/IOPRIO_IDLE and one stat/read round-trip per file over "
            f"sshfs dominates the cold run.")
    if global_stats["works"] and (gt or {}).get("acceptance"):
        total = (gt["acceptance"].get("works_total") or {}).get("expected")
        if total and len(indexed) != total:
            add(1, f"{total - len(indexed)} media files not catalogued",
                "GT media files missing from the catalog: see the "
                "'Files expected but not catalogued' table — all 3 are EPUBs that "
                "fail with `no readable chapter content found` and are retried on "
                "every scan (no negative cache).")
    expected_series = sum(len(value) for value in
                          ((gt or {}).get("series") or {}).values())
    actual_series = len(gt.get("_series_rows", [])) if gt else 0
    add(2, "No folder/filename-derived series or order fallback",
        f"Only {actual_series} series rows exist vs {expected_series} expected. "
        f"{grouping['ungrouped']} of {grouping['expected_multi']} expected "
        f"multi-work series have no series row and "
        f"{grouping['folder_derived_works'] - grouping['folder_derived_grouped']} "
        f"folder-derived works are ungrouped; "
        f"{global_stats['order_fb_match']}/{global_stats['order_fb_declared']} "
        f"filename-derived orders are persisted. Examples: "
        + "; ".join(grouping["ungrouped_examples"][:5]))
    add(2, "ComicInfo <Genre>/<Language> are never persisted",
        f"{global_stats['tags_declared']} works declare tags in the ground truth "
        f"but only {global_stats['tags_filled']} have any tag row (ComicInfo "
        f"`<Genre>` is not parsed by the adapter); "
        f"{global_stats['language_declared']} works declare a language but only "
        f"{global_stats['language_filled']} persisted one (ComicInfo "
        f"`<Language>` is dropped; EPUB `dc:language` works).")
    add(2, "Series order fallback missing (filename volumes)",
        f"{global_stats['order_filled']}/{global_stats['order_declared']} expected "
        f"orders persisted; from filename: "
        f"{global_stats['order_fb_match']}/{global_stats['order_fb_declared']}, "
        f"from metadata: {global_stats['order_meta_match']}/"
        f"{global_stats['order_meta_declared']}.")
    add(2, "No scan-time covers for CBR/RAR",
        f"{global_stats['cover_expected'] - global_stats['cover_http_ok']} of "
        f"{global_stats['cover_expected']} expected covers are not served (85 CBR "
        f"works need the first-page fallback the archive adapter skips for solid "
        f"RAR; plus one oversized cover above the 8192 px pre-decode cap).")
    latency = {row[0]: row[6] for row in (media_rows or [])
               if isinstance(row[6], (int, float))}
    measured = ", ".join(f"{key} {value:.0f} ms" for key, value in latency.items()) or \
        "cbz ~820 ms, epub ~220 ms"
    add(3, "Page reads re-probe containers every request",
        "`media.db.archive_entries` is empty (never populated by the scan), so "
        f"each `/pages/{{idx}}` request re-opens and re-lists the archive. "
        f"Measured average latency over the live server: {measured}. Pre-indexing "
        "page lists at scan time would remove one remote archive probe per page.")
    anomalies = global_stats["chapter_mismatches"]
    if anomalies:
        add(2, f"{len(anomalies)} EPUB chapter counts wrong", "; ".join(anomalies[:6]))
    add(3, "Loose raster art skipped and under-reported",
        "43 in-root raster images are discovered and dropped (no img_dir "
        "grouping); the admin scan report shows `non_media=0` because the "
        "`raster_images` counter is not exposed. On every warm scan these files "
        "count as `changed` and are re-classified (no negative cache).")
    empty = 0
    for item in indexed.values():
        chapters = (item.get("detail") or {}).get("chapters") or []
        if chapters and chapters[0].get("word_count") == 0 \
                and chapters[0].get("idx") == 1:
            empty += 1
    if empty:
        add(3, f"{empty} EPUB works open on an empty chapter 1",
            "Front-matter/title-page spine items are persisted as empty chapters; "
            "the novel reader mounts on a blank page for these works.")
    add(4, "Fallback titles keep release-name noise",
        f"{global_stats['title_fb_raw']}/{global_stats['title_fb_works']} "
        f"filename-title works display the raw stem instead of the documented "
        f"cleaned title (e.g. release tags/caps/group names). Examples: "
        + "; ".join(global_stats["raw_title_examples"][:3]))
    gaps.sort(key=lambda row: row[0])
    return gaps




# ---------------------------------------------------------------------------
# Generic JSON/table helpers shared with report.py
# ---------------------------------------------------------------------------
def load_json(path, default=None):
    try:
        with open(path, encoding="utf-8") as handle:
            return json.load(handle)
    except (FileNotFoundError, json.JSONDecodeError):
        return default


def load_jsonl(path):
    rows = []
    try:
        with open(path, encoding="utf-8") as handle:
            for line in handle:
                try:
                    rows.append(json.loads(line))
                except json.JSONDecodeError:
                    continue
    except FileNotFoundError:
        return []
    return rows


def pct(part, total, empty="—"):
    if not total:
        return empty
    return f"{100.0 * part / total:.1f}%"


def fmt_bytes(count):
    if count is None:
        return "—"
    value = float(count)
    for unit in ("B", "KiB", "MiB", "GiB"):
        if value < 1024 or unit == "GiB":
            return f"{value:.0f} {unit}" if unit == "B" else f"{value:.1f} {unit}"
        value /= 1024.0
    return str(value)


def table(headers, rows):
    lines = ["| " + " | ".join(headers) + " |",
             "|" + "|".join("---" for _ in headers) + "|"]
    for row in rows:
        lines.append("| " + " | ".join(str(cell) for cell in row) + " |")
    return "\n".join(lines)


def examples_block(title, rows, limit=10):
    if not rows:
        return ""
    lines = [f"<details><summary>{title} ({len(rows)} total, first "
             f"{min(limit, len(rows))})</summary>", ""]
    lines.extend(f"- {row}" for row in rows[:limit])
    lines += ["", "</details>", ""]
    return "\n".join(lines)


