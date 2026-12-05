#!/usr/bin/env python3
"""Capture T3-C @kindle-ui reader and settings scenes on KSC (scribe) and KPW6 (pw6)."""

from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import importlib.util
import json
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[4]
SPEC = importlib.util.spec_from_file_location(
    "aidoku_verify_ui", REPO_ROOT / "scripts" / "verify-ui.py"
)
UI = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(UI)
Replay = UI.Replay


def scenes_for(device: str) -> list[dict]:
    large = device == "scribe"
    width, height = UI.PROFILES[device]
    margin, touch, status, nav = (40, 56, 36, 74) if large else (28, 48, 28, 64)
    bottom = height - nav / 2

    def event_replay():
        return Replay(2400)

    def reader_replay():
        return Replay(3600).tap(width / 2, height / 2, wait=650)

    scenes = []

    def add(scene_id, screen, route=None, replay=None, expect=None, **kwargs):
        scenes.append({
            "id": scene_id,
            "screen": screen,
            "route": route or screen,
            "replay": replay,
            "expect": expect or {},
            **kwargs,
        })

    add(
        "reader-fullscreen",
        "library",
        "reader",
        event_replay().tap(width - margin - 72, status + touch + 8 + (68 if large else 56), wait=3000),
        {"reader_image_ready": True, "menu": False},
    )
    add(
        "reader-controls",
        "reader",
        replay=reader_replay(),
        expect={"reader_image_ready": True, "menu": True, "reader_panel": ""},
    )
    add(
        "reader-next-page",
        "reader",
        replay=Replay(3600).tap(width * 0.15, height * 0.5, wait=2000),
        expect={"reader_image_ready": True, "reader_page": 13, "menu": False},
    )
    for panel, fraction in [("mode", 0.375), ("picture", 0.625), ("brightness", 0.875)]:
        add(
            "reader-" + panel,
            "reader",
            replay=reader_replay().tap(width * fraction, bottom),
            expect={"reader_panel": panel, "reader_image_ready": True},
        )
    add(
        "reader-chapters",
        "reader",
        "detail",
        reader_replay().tap(width / 8, bottom),
        {"detail_filter": 0},
        current_chapter=True,
    )
    add(
        "detail-bookmarks",
        "reader",
        "detail",
        Replay(3600)
        .tap(width * 0.15, height * 0.5, wait=1800)
        .tap(width / 2, height / 2, wait=650)
        .tap(width - (20 if large else 10) - touch / 2, 36 if large else 30)
        .tap(width / 8, bottom)
        .intent("detail", "filter", "3"),
        {"detail_filter": 3},
        bookmarks=True,
    )

    if large:
        settings_taps = [
            ("default-direction", 160, 36 + 76 + 44 + 30),
            ("frontlight-warmth", 160, 36 + 76 + 44 + 60 + 30),
            ("screen-refresh", 160, 36 + 76 + 44 + 120 + 30),
        ]
    else:
        col_w = (width - margin * 2 - 16) / 2
        col0_x = margin + col_w / 2
        col1_x = margin + col_w + 16 + col_w / 2
        row0_y = status + 56 + 34 + 45
        row1_y = status + 56 + 34 + 90 + 45
        settings_taps = [
            ("default-direction", col0_x, row0_y),
            ("frontlight-warmth", col1_x, row0_y),
            ("screen-refresh", col0_x, row1_y),
        ]

    for section, tx, ty in settings_taps:
        add(
            "settings-" + section,
            "settings",
            replay=event_replay().tap(tx, ty),
            expect={"settings_section": section},
        )

    add(
        "reader-controls-night",
        "reader",
        replay=reader_replay().intent("settings", "set", "night-mode=true"),
        expect={"reader_image_ready": True, "menu": True},
        night=True,
    )
    add(
        "reader-landscape-controls",
        "reader",
        landscape=True,
        replay=Replay(3600).tap(height / 2, width / 2),
        expect={"reader_image_ready": True, "menu": True},
    )
    return scenes


def capture_profile(args, device: str) -> dict:
    suite = UI.Suite(
        argparse.Namespace(
            binary=args.binary,
            output_dir=args.output_dir / "raw" / device,
            timeout=45,
        )
    )
    for scene in scenes_for(device):
        if args.only and scene["id"] not in args.only:
            continue
        case = suite.run(
            scene["id"],
            scene["screen"],
            device=device,
            expected_route=scene["route"],
            replay=scene.get("replay"),
            landscape=scene.get("landscape", False),
            capture_delay=2200,
        )
        for key, expected in scene["expect"].items():
            suite.expect(case, key, expected)
        if scene.get("night"):
            suite.preference(case, "night_mode", True)
        if scene.get("current_chapter"):
            suite.check(
                case,
                "The saved chapter is visible in the chapter list",
                any(row.get("current") for row in case["state"].get("visible_chapters", [])),
            )
        if scene.get("bookmarks"):
            suite.check(
                case,
                "The added bookmark is present in the visible collection",
                len(case["state"].get("detail_bookmarks", [])) > 0,
            )
        UI.save_json(suite.output / (scene["id"] + ".checks.json"), case)
        UI.save_json(
            suite.output / "capture-report.json",
            {
                "device": device,
                "passed": all(row["passed"] for row in suite.cases),
                "cases": suite.cases,
            },
        )
    return {
        "device": device,
        "case_count": len(suite.cases),
        "check_count": sum(len(case["checks"]) for case in suite.cases),
        "passed": all(case["passed"] for case in suite.cases),
        "failures": [case["name"] for case in suite.cases if not case["passed"]],
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--only", nargs="*")
    args = parser.parse_args()
    with ThreadPoolExecutor(max_workers=2) as executor:
        reports = list(executor.map(lambda d: capture_profile(args, d), ["scribe", "pw6"]))
    summary = {
        "environment": "test-env",
        "physical_device_used": False,
        "profiles": reports,
    }
    UI.save_json(args.output_dir / "capture-summary.json", summary)
    print(json.dumps(summary, indent=2), flush=True)
    return 0 if all(report["passed"] for report in reports) else 1


if __name__ == "__main__":
    raise SystemExit(main())
