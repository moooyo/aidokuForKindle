"""Generate compact, pixel-identical first-screen CJK startup font subsets.

Delegates font subsetting, CFF desubroutinization, frequency-ordered glyph
reordering, and Unicode coverage range extraction to the shared
`third_party/kindle-dev-kit/tools/prepare_startup_subsets.py` module while
preserving Aidoku's Frame #1 UI character set, Noto CJK SC / Literata sources,
and `startup-subsets-manifest.json` format.
"""

from __future__ import annotations

import json
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[2]
FONTS_DIR = ROOT / "assets/fonts"
PINYIN_DICTIONARY = ROOT / "third_party/kindle-dev-kit/assets/pinyin/dictionary.tsv"
sys.path.insert(0, str(ROOT / "third_party/kindle-dev-kit/tools"))

from prepare_startup_subsets import (  # noqa: E402
    collect_base_punctuation,
    collect_codepoints_from_files,
    collect_kana,
    collect_pinyin_frequency_ranks,
    subset_face,
)

# Characters rendered on Library Frame #1 (tabs, category pills, continuation
# chrome, empty-state labels, and ASCII/digits). Placing these at the lowest
# glyph IDs packs every initial UI glyph into the first few 4 KiB pages.
FRAME1_UI_CHARS = (
    "0123456789/%·-—…:,.!?()[] ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"
    "书架浏览搜索历史设置全部正在阅读在读计划阅读想看已读已看完未分类继续阅读最近阅读第话章节页空去漫画源清除筛选"
    "書架瀏覽搜尋歷史設定正在閱讀計劃閱讀已讀已看完未分類繼續閱讀最近閱讀第話章節頁空去漫畫源清除篩選"
    "本棚閲覧検索履歴設定すべて読書中読みたい読了未分類続きを読む最近読んだ話章ページ"
)


def collect_ui_codepoints() -> set[int]:
    return collect_base_punctuation() | collect_codepoints_from_files(
        ROOT, ("assets/i18n/*.json", "ui/*.slint", "src/**/*.rs")
    )


def main() -> None:
    ui = collect_ui_codepoints()
    freq_ranks = collect_pinyin_frequency_ranks(PINYIN_DICTIONARY)
    kana = collect_kana()
    numbers = set(range(0x20, 0x7F)) | {0x00B7, 0x2013, 0x2014, 0x2026}
    entries = [
        subset_face(
            source_path=FONTS_DIR / "NotoSansSC-Regular.otf.gz",
            output_path=FONTS_DIR / "StartupSansSC-Regular.otf.gz",
            family="Aidoku Startup Sans",
            style="Regular",
            postscript="AidokuStartupSans-Regular",
            weight=400,
            target_points=None,
            frame1_chars=FRAME1_UI_CHARS,
            ui_codepoints=ui,
            freq_ranks=freq_ranks,
            kana_codepoints=kana,
            horizontal_desubr_freq_order=True,
            license_name="OFL-1.1",
            license_file="NotoSansCJK-LICENSE.txt",
        ),
        subset_face(
            source_path=FONTS_DIR / "NotoSansSC-Bold.otf.gz",
            output_path=FONTS_DIR / "StartupSansSC-Bold.otf.gz",
            family="Aidoku Startup Sans",
            style="Bold",
            postscript="AidokuStartupSans-Bold",
            weight=700,
            target_points=ui,
            frame1_chars=FRAME1_UI_CHARS,
            ui_codepoints=ui,
            freq_ranks=freq_ranks,
            kana_codepoints=kana,
            horizontal_desubr_freq_order=True,
            license_name="OFL-1.1",
            license_file="NotoSansCJK-LICENSE.txt",
        ),
        subset_face(
            source_path=FONTS_DIR / "NotoSerifSC-Bold.otf.gz",
            output_path=FONTS_DIR / "StartupSerifSC-Bold.otf.gz",
            family="Aidoku Startup Serif",
            style="Bold",
            postscript="AidokuStartupSerif-Bold",
            weight=700,
            target_points=None,
            frame1_chars=FRAME1_UI_CHARS,
            ui_codepoints=ui,
            freq_ranks=freq_ranks,
            kana_codepoints=kana,
            horizontal_desubr_freq_order=True,
            license_name="OFL-1.1",
            license_file="NotoSerifCJK-LICENSE.txt",
        ),
        subset_face(
            source_path=FONTS_DIR / "Literata-Regular.ttf.gz",
            output_path=FONTS_DIR / "StartupLiterata-Regular.ttf.gz",
            family="Aidoku Startup Numbers",
            style="Regular",
            postscript="AidokuStartupNumbers-Regular",
            weight=400,
            target_points=numbers,
            horizontal_desubr_freq_order=False,
            license_name="OFL-1.1",
            license_file="Literata-OFL.txt",
        ),
        subset_face(
            source_path=FONTS_DIR / "Literata-SemiBold.ttf.gz",
            output_path=FONTS_DIR / "StartupLiterata-SemiBold.ttf.gz",
            family="Aidoku Startup Numbers",
            style="SemiBold",
            postscript="AidokuStartupNumbers-SemiBold",
            weight=600,
            target_points=numbers,
            horizontal_desubr_freq_order=False,
            license_name="OFL-1.1",
            license_file="Literata-OFL.txt",
        ),
        subset_face(
            source_path=FONTS_DIR / "Literata-Bold.ttf.gz",
            output_path=FONTS_DIR / "StartupLiterata-Bold.ttf.gz",
            family="Aidoku Startup Numbers",
            style="Bold",
            postscript="AidokuStartupNumbers-Bold",
            weight=700,
            target_points=numbers,
            horizontal_desubr_freq_order=False,
            license_name="OFL-1.1",
            license_file="Literata-OFL.txt",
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
