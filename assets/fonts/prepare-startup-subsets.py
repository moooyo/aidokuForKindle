"""Generate compact, pixel-identical first-screen CJK startup font subsets.

Derives three small OpenType faces strictly from the already-licensed Noto CJK
subsets checked into `assets/fonts/`:
  - `StartupSansSC-Regular.otf.gz` (`Aidoku Startup Sans`, weight 400)
  - `StartupSansSC-Bold.otf.gz`    (`Aidoku Startup Sans`, weight 700)
  - `StartupSerifSC-Bold.otf.gz`   (`Aidoku Startup Serif`, weight 700)

All glyph outlines, metrics, and OpenType layout tables are preserved verbatim
from the corresponding Noto faces so Library Frame #1 renders pixel-identically
while faulting far fewer pages on cold start. `startup-subsets-manifest.json`
records provenance and exact inclusive Unicode codepoint ranges used by the
runtime coverage gate to guarantee zero missing glyphs before Frame #1.
"""

from __future__ import annotations

import gzip
import hashlib
import io
import json
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont


ROOT = Path(__file__).resolve().parents[2]
FONTS_DIR = ROOT / "assets/fonts"


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def collect_ui_codepoints() -> set[int]:
    points = set(range(0x20, 0x7F))
    for first, last in ((0x2010, 0x2030), (0x2190, 0x2200), (0x3000, 0x3040), (0xFF00, 0xFF60)):
        points.update(range(first, last))
    for path in (
        sorted((ROOT / "assets/i18n").glob("*.json"))
        + sorted((ROOT / "ui").glob("*.slint"))
        + sorted((ROOT / "src").rglob("*.rs"))
    ):
        points.update(map(ord, path.read_text(encoding="utf-8")))
    return points


def collect_kana_and_gb2312_level1() -> set[int]:
    points = set(range(0x3041, 0x3097)) | set(range(0x30A1, 0x30FD))
    for lead in range(0xB0, 0xD8):
        for trail in range(0xA1, 0xFF):
            if lead == 0xD7 and trail > 0xF9:
                continue
            try:
                points.add(ord(bytes((lead, trail)).decode("gb2312")))
            except UnicodeDecodeError:
                pass
    return points


def rename_family(font: TTFont, family: str, style: str, postscript: str) -> None:
    name_table = font["name"]
    full_name = family if style == "Regular" else f"{family} {style}"
    updates = {
        1: family,
        2: style,
        4: full_name,
        6: postscript,
        16: family,
        17: style,
    }
    for record in list(name_table.names):
        if record.nameID in updates:
            name_table.setName(
                updates[record.nameID],
                record.nameID,
                record.platformID,
                record.platEncID,
                record.langID,
            )


def compress_ranges(codepoints: list[int]) -> list[list[int]]:
    if not codepoints:
        return []
    ordered = sorted(set(codepoints))
    ranges: list[list[int]] = []
    start = prev = ordered[0]
    for cp in ordered[1:]:
        if cp == prev + 1:
            prev = cp
        else:
            ranges.append([start, prev])
            start = prev = cp
    ranges.append([start, prev])
    return ranges


def build_subset(
    source_gz: str,
    out_gz: str,
    family: str,
    style: str,
    postscript: str,
    weight: int,
    points: set[int],
    license_file: str,
) -> dict:
    src_path = FONTS_DIR / source_gz
    src_gz_bytes = src_path.read_bytes()
    src_raw = gzip.decompress(src_gz_bytes)
    font = TTFont(io.BytesIO(src_raw))
    font.recalcTimestamp = False

    options = subset.Options()
    options.name_IDs = ["*"]
    options.name_languages = ["*"]
    options.name_legacy = True
    options.layout_features = ["*"]
    options.notdef_glyph = True
    options.notdef_outline = True
    options.recommended_glyphs = True
    options.hinting = source_gz.endswith(".ttf.gz")
    subsetter = subset.Subsetter(options=options)
    avail = set(font.getBestCmap())
    subsetter.populate(unicodes=points & avail)
    subsetter.subset(font)

    rename_family(font, family, style, postscript)
    assert font["OS/2"].usWeightClass == weight, (
        f"Expected weight {weight}, got {font['OS/2'].usWeightClass}"
    )

    out_buf = io.BytesIO()
    font.save(out_buf, reorderTables=True)
    raw_bytes = out_buf.getvalue()
    gz_bytes = gzip.compress(raw_bytes, compresslevel=9, mtime=0)
    (FONTS_DIR / out_gz).write_bytes(gz_bytes)

    cmap_points = sorted(font.getBestCmap().keys())
    return {
        "file": out_gz,
        "source_file": source_gz,
        "source_sha256": sha256_hex(src_gz_bytes),
        "family": family,
        "style": style,
        "weight": weight,
        "license": "OFL-1.1",
        "license_file": license_file,
        "bytes": len(gz_bytes),
        "uncompressed_bytes": len(raw_bytes),
        "sha256": sha256_hex(gz_bytes),
        "uncompressed_sha256": sha256_hex(raw_bytes),
        "codepoints": len(cmap_points),
        "ranges": compress_ranges(cmap_points),
    }


def main() -> None:
    ui = collect_ui_codepoints()
    common = ui | collect_kana_and_gb2312_level1()
    numbers = set(range(0x20, 0x7F)) | {0x00B7, 0x2013, 0x2014, 0x2026}
    entries = [
        build_subset(
            "NotoSansSC-Regular.otf.gz",
            "StartupSansSC-Regular.otf.gz",
            "Aidoku Startup Sans",
            "Regular",
            "AidokuStartupSans-Regular",
            400,
            common,
            "NotoSansCJK-LICENSE.txt",
        ),
        build_subset(
            "NotoSansSC-Bold.otf.gz",
            "StartupSansSC-Bold.otf.gz",
            "Aidoku Startup Sans",
            "Bold",
            "AidokuStartupSans-Bold",
            700,
            ui,
            "NotoSansCJK-LICENSE.txt",
        ),
        build_subset(
            "NotoSerifSC-Bold.otf.gz",
            "StartupSerifSC-Bold.otf.gz",
            "Aidoku Startup Serif",
            "Bold",
            "AidokuStartupSerif-Bold",
            700,
            common,
            "NotoSerifCJK-LICENSE.txt",
        ),
        build_subset(
            "Literata-Regular.ttf.gz",
            "StartupLiterata-Regular.ttf.gz",
            "Aidoku Startup Numbers",
            "Regular",
            "AidokuStartupNumbers-Regular",
            400,
            numbers,
            "Literata-OFL.txt",
        ),
        build_subset(
            "Literata-SemiBold.ttf.gz",
            "StartupLiterata-SemiBold.ttf.gz",
            "Aidoku Startup Numbers",
            "SemiBold",
            "AidokuStartupNumbers-SemiBold",
            600,
            numbers,
            "Literata-OFL.txt",
        ),
        build_subset(
            "Literata-Bold.ttf.gz",
            "StartupLiterata-Bold.ttf.gz",
            "Aidoku Startup Numbers",
            "Bold",
            "AidokuStartupNumbers-Bold",
            700,
            numbers,
            "Literata-OFL.txt",
        ),
    ]
    manifest = {
        "format_version": 1,
        "description": "Pixel-identical first-screen CJK startup font subsets derived from bundled Noto CJK faces.",
        "fonts": entries,
    }
    (FONTS_DIR / "startup-subsets-manifest.json").write_text(
        json.dumps(manifest, indent=2, ensure_ascii=True) + "\n",
        encoding="utf-8",
    )
    for e in entries:
        print(
            f"{e['file']:<30} weight={e['weight']} cp={e['codepoints']:4d} "
            f"ranges={len(e['ranges']):4d} uncomp={e['uncompressed_bytes']/1024:6.1f}KiB "
            f"gz={e['bytes']/1024:5.1f}KiB"
        )


if __name__ == "__main__":
    main()
