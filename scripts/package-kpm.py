#!/usr/bin/env python3
"""Package a prebuilt production ARM Aidoku application for KPM on the Linux worker.

Delegates deterministic `.kpkg` creation, ELF verification, and release-profile
guards to `third_party/kindle-dev-kit/tools/package_kpm.py`.
"""

from __future__ import annotations

import argparse
import os
from pathlib import Path
import platform
import sys

REPOSITORY = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPOSITORY / "third_party/kindle-dev-kit/tools"))
import package_kpm  # noqa: E402


def production_inputs(root: Path, application: Path) -> dict[str, Path]:
    """Use the production notice layout without importing KUAL or runtime state."""
    inputs = {
        "aidoku/app/aidoku": application,
        "aidoku/launch.sh": root / "packaging/kindle/launch.sh",
        "aidoku/install-catalog-entry.sh": root / "packaging/kindle/install-catalog-entry.sh",
        "documents/Aidoku.sh": root / "packaging/kpm/document-launcher.sh",
        "aidoku/assets/aidoku-cover.png": root / "assets/launcher/aidoku-cover.png",
        "aidoku/assets/aidoku-cover-v2.png": root / "assets/launcher/aidoku-cover-v2.png",
        "aidoku/licenses/launcher/README.md": root / "assets/launcher/README.md",
        "aidoku/licenses/launcher/AIDOKU-LOGO-LICENSE.txt": root / "assets/launcher/AIDOKU-LOGO-LICENSE.txt",
        "aidoku/licenses/launcher/official-logo-provenance.json": root / "assets/launcher/official-logo-provenance.json",
        "aidoku/README.md": root / "packaging/kpm/README.md",
        "aidoku/LICENSE": root / "LICENSE",
        "aidoku/THIRD_PARTY_NOTICES.md": root / "THIRD_PARTY_NOTICES.md",
    }
    groups = {
        "backend": ("third_party/kindle-dev-kit/crates/slint-backend-kindle", ("LICENSE-MIT", "LICENSE-APACHE", "UPSTREAM_REVISION", "PATCHES.md")),
        "image-triangle": ("third_party/kindle-dev-kit/vendor/image-triangle-reference-0.25.10", ("README.md", "LICENSE-MIT", "LICENSE-APACHE")),
        "pinyin": ("assets/pinyin", ("README.md",)),
        "sources": ("src/sources", ("aidoku-rs.LICENSE", "README.md")),
        "icons": ("assets/icons", ("README.md",)),
        "demo": ("assets/demo", ("README.md", "manifest.json")),
    }
    for category, (directory, names) in groups.items():
        for name in names:
            inputs[f"aidoku/licenses/{category}/{name}"] = root / directory / name
    inputs["aidoku/licenses/pinyin/LICENSE-AOSP.txt"] = (
        root / "third_party/kindle-dev-kit/assets/pinyin/LICENSE-AOSP.txt"
    )
    for category in ("fonts", "startup"):
        directory = root / "assets" / category
        if not directory.is_dir() or directory.is_symlink():
            if category == "fonts":
                raise ValueError("The production font notice directory is missing or unsafe")
            continue
        for path in sorted(directory.iterdir()):
            if path.suffix in (".txt", ".json", ".md"):
                inputs[f"aidoku/licenses/{category}/{path.name}"] = path
    for name in ("NotoSansCJK-LICENSE.txt", "NotoSerifCJK-LICENSE.txt"):
        inputs[f"aidoku/licenses/fonts/{name}"] = (
            root / "third_party/kindle-dev-kit/assets/fonts" / name
        )
    return inputs


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--application", type=Path, required=True, help="Use an already built production ARM ELF; never run Cargo")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--source-root", type=Path, default=REPOSITORY)
    parser.add_argument("--version", help="Override CARGO_PKG_VERSION or the package version in Cargo.toml")
    parser.add_argument("--sample-cbz", type=Path, help="Optionally include a public, redistributable sample archive")
    parser.add_argument("--native-query-helper", type=Path, help="Include the prebuilt optional firmware-ABI query helper")
    parser.add_argument("--startup-portrait-helper", type=Path, help="Include the optional bounded startup portrait supervisor")
    parser.add_argument("--native-catalog-dir", type=Path, help="Include a prebuilt qualified catalog runtime")
    arguments = parser.parse_args()
    if os.name == "nt" or platform.system() != "Linux":
        parser.error("Run KPM packaging on the designated Linux worker through ssh test-env")
    root = arguments.source_root.resolve(strict=True)

    try:
        package_kpm.assert_release_binary_path(arguments.application)
        version = package_kpm.parse_version(root, arguments.version)
        inputs = production_inputs(root, arguments.application)
        elf_checks: dict[str, bool] = {"aidoku/app/aidoku": False}
        executables = {
            "aidoku/app/aidoku",
            "aidoku/app/aidoku-native-query",
            "aidoku/app/aidoku-startup-portrait",
            "aidoku/native-catalog/aidoku-library-dispatch",
            "aidoku/native-catalog/aidoku-catalog-client",
        }
        if arguments.native_query_helper is not None:
            inputs["aidoku/app/aidoku-native-query"] = arguments.native_query_helper
            elf_checks["aidoku/app/aidoku-native-query"] = True
        if arguments.startup_portrait_helper is not None:
            inputs["aidoku/app/aidoku-startup-portrait"] = arguments.startup_portrait_helper
            elf_checks["aidoku/app/aidoku-startup-portrait"] = True
        if arguments.native_catalog_dir is not None:
            for name in ("aidoku-library-dispatch", "aidoku-entry-hooks.so", "aidoku-catalog-client", "SHA256SUMS"):
                inputs["aidoku/native-catalog/" + name] = arguments.native_catalog_dir / name
            for name in ("aidoku-library-dispatch", "aidoku-entry-hooks.so", "aidoku-catalog-client"):
                elf_checks["aidoku/native-catalog/" + name] = True
        if arguments.sample_cbz is not None:
            inputs["aidoku/samples/Aidoku-Sample.cbz"] = arguments.sample_cbz

        manifest = {
            "manifest_version": 2,
            "id": "aidoku",
            "name": "Aidoku",
            "author": "aidoku-kindle contributors",
            "description": "Native Aidoku manga reader for Kindle",
            "version": version,
            "dependencies": [],
            "supported_platforms": ["kindlehf"],
        }
        package_kpm.build_kpm_package(
            output=arguments.output,
            manifest=manifest,
            inputs=inputs,
            hooks_dir=root / "packaging/kpm",
            allowed_prefixes=("aidoku/",),
            allowed_exact=("documents/Aidoku.sh",),
            executable_paths=executables,
            elf_checks=elf_checks,
            application_payload_path="aidoku/app/aidoku",
        )
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(arguments.output.resolve())


if __name__ == "__main__":
    main()
