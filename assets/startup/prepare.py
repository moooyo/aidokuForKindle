"""Rasterize startup labels on the designated remote worker.

Run with `python3 -I assets/startup/prepare.py` through `ssh test-env`.
The application uses these bounded grayscale payloads before font decompression;
no image decoder, font parser, or PNG decode runs in the startup display worker.
"""

from __future__ import annotations

import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "third_party/kindle-dev-kit/tools"))
from prepare_startup_splash import SplashItemSpec, build_startup_splash_assets  # noqa: E402

DESTINATION = ROOT / "assets" / "startup"
LOCALES = ("zh-CN", "zh-TW", "en", "ja")
LABELS = ("startup_loading", "startup_fonts", "startup_data", "startup_interface", "exit", "error")


def build_specs() -> list[SplashItemSpec]:
    items = [SplashItemSpec(name="title", text="Aidoku", font_size=64, padding=4)]
    for locale in LOCALES:
        catalog = json.loads((ROOT / "assets" / "i18n" / f"{locale}.json").read_text("utf-8-sig"))
        for label in LABELS:
            items.append(
                SplashItemSpec(
                    name=f"{locale}-{label}",
                    text=catalog[label],
                    font_size=40 if label == "startup_loading" else 32,
                    padding=4,
                )
            )
    return items


def main() -> None:
    font_path = ROOT / "assets" / "fonts" / "NotoSansSC-Regular.otf.gz"
    build_startup_splash_assets(font_path, build_specs(), DESTINATION)


if __name__ == "__main__":
    main()
