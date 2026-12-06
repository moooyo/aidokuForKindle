#!/usr/bin/env python3
"""Package a prebuilt production ARM application for KPM on the Linux worker."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import tarfile
import tomllib


REPOSITORY = Path(__file__).resolve().parents[1]


def sha256(content: bytes) -> str:
    return hashlib.sha256(content).hexdigest()


def read_file(path: Path) -> bytes:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"A package input must be a regular file: {path}")
    return path.read_bytes()


def shell_file(path: Path) -> bytes:
    content = read_file(path).replace(b"\r\n", b"\n")
    if not content.startswith(b"#!/bin/sh\n") or b"\r" in content:
        raise ValueError(f"A shell input must have a portable shebang and LF lines: {path}")
    return content


def package_version(root: Path, explicit: str | None) -> list[int]:
    value = explicit or os.environ.get("CARGO_PKG_VERSION")
    if value is None:
        value = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8-sig"))["package"]["version"]
    if not isinstance(value, str) or re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", value) is None:
        raise ValueError("KPM requires an explicit three-part numeric version")
    return [int(part) for part in value.split(".")]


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
        "backend": ("third_party/kindle-dev-kit/crates/slint-backend-kindle", ("LICENSE-MIT", "LICENSE-APACHE", "UPSTREAM_REVISION", "PATCHES.md", "AIDOKU_PROVENANCE.md")),
        "image-triangle": ("vendor/image-triangle-reference-0.25.10", ("README.md", "LICENSE-MIT", "LICENSE-APACHE")),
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


def checked_relative(name: str) -> None:
    path = PurePosixPath(name)
    if (path.is_absolute() or not name or "\\" in name
            or any(part in ("", ".", "..", "data") for part in name.split("/"))
            or re.fullmatch(r"[A-Za-z0-9_./-]+", name) is None
            or not (name.startswith("aidoku/") or name == "documents/Aidoku.sh")):
        raise ValueError(f"A payload path is outside the production allowlist: {name}")


def write_archive(output: Path, members: dict[str, tuple[bytes, int]]) -> None:
    directories = set()
    for name in members:
        directories.update(str(parent) for parent in PurePosixPath(name).parents if str(parent) != ".")
    with output.open("xb") as destination:
        with gzip.GzipFile(filename="", mode="wb", fileobj=destination, mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode="w", format=tarfile.GNU_FORMAT) as archive:
                for name in sorted(directories):
                    entry = tarfile.TarInfo(name + "/")
                    entry.type = tarfile.DIRTYPE
                    entry.mode = 0o755
                    entry.mtime = 0
                    archive.addfile(entry)
                for name, (content, mode) in sorted(members.items()):
                    entry = tarfile.TarInfo(name)
                    entry.mode = mode
                    entry.size = len(content)
                    entry.mtime = 0
                    archive.addfile(entry, io.BytesIO(content))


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
    output = arguments.output.resolve()
    report_path = output.with_name(output.name + ".manifest.json")
    if output.exists() or report_path.exists():
        parser.error("Use a fresh output path to preserve earlier package evidence")

    try:
        if os.environ.get("KINDLE_CARGO_PROFILE", "release") != "release":
            raise ValueError("KPM packaging requires Cargo profile 'release', not 'release-fast'")
        app_resolved = arguments.application.resolve(strict=True)
        if any(part in ("release-fast", "kindle-fast") for part in app_resolved.parts):
            raise ValueError(f"Refusing to package non-release binary into KPM: {app_resolved}")
        for parent in app_resolved.parents[:4]:
            marker = parent / ".kindle-build-profile"
            if marker.exists():
                marked = marker.read_text(encoding="utf-8", errors="replace").strip()
                if marked != "release":
                    raise ValueError(f"Refusing to package binary from non-release profile '{marked}'")
        version = package_version(root, arguments.version)
        inputs = production_inputs(root, arguments.application)
        if arguments.native_query_helper is not None:
            inputs["aidoku/app/aidoku-native-query"] = arguments.native_query_helper
        if arguments.startup_portrait_helper is not None:
            inputs["aidoku/app/aidoku-startup-portrait"] = arguments.startup_portrait_helper
        if arguments.native_catalog_dir is not None:
            for name in ("aidoku-library-dispatch", "aidoku-entry-hooks.so", "aidoku-catalog-client", "SHA256SUMS"):
                inputs["aidoku/native-catalog/" + name] = arguments.native_catalog_dir / name
        if arguments.sample_cbz is not None:
            inputs["aidoku/samples/Aidoku-Sample.cbz"] = arguments.sample_cbz
        payload: dict[str, tuple[bytes, int]] = {}
        payload_hashes: dict[str, str] = {}
        records = []
        for name, path in sorted(inputs.items()):
            checked_relative(name)
            executable = name.endswith(".sh") or name in ("aidoku/app/aidoku", "aidoku/app/aidoku-native-query", "aidoku/app/aidoku-startup-portrait", "aidoku/native-catalog/aidoku-library-dispatch", "aidoku/native-catalog/aidoku-catalog-client")
            content = shell_file(path) if name.endswith(".sh") else read_file(path)
            mode = 0o755 if executable else 0o644
            digest = sha256(content)
            payload[name] = (content, mode)
            payload_hashes[name] = digest
            records.append({"path": name, "bytes": len(content), "mode": f"{mode:o}", "sha256": digest})
        application = payload["aidoku/app/aidoku"][0]
        if len(application) < 52 or application[:7] != b"\x7fELF\x01\x01\x01" or int.from_bytes(application[18:20], "little") != 40:
            raise ValueError("The application must be a prebuilt ELF32 little-endian ARM executable")
        if arguments.native_query_helper is not None:
            query = payload["aidoku/app/aidoku-native-query"][0]
            if (len(query) < 52 or query[:7] != b"\x7fELF\x01\x01\x01"
                    or int.from_bytes(query[18:20], "little") != 40
                    or int.from_bytes(query[36:40], "little") & 0x600 != 0x400):
                raise ValueError("The query helper must be a prebuilt ELF32 ARM hard-float executable")
        if arguments.startup_portrait_helper is not None:
            helper = payload["aidoku/app/aidoku-startup-portrait"][0]
            if (len(helper) < 52 or helper[:7] != b"\x7fELF\x01\x01\x01"
                    or int.from_bytes(helper[16:18], "little") not in (2, 3)
                    or int.from_bytes(helper[18:20], "little") != 40
                    or int.from_bytes(helper[36:40], "little") & 0x600 != 0x400):
                raise ValueError("The portrait supervisor must be a prebuilt ELF32 ARM hard-float executable")
        if arguments.native_catalog_dir is not None:
            for name in ("aidoku-library-dispatch", "aidoku-entry-hooks.so", "aidoku-catalog-client"):
                content = payload["aidoku/native-catalog/" + name][0]
                if (len(content) < 52 or content[:7] != b"\x7fELF\x01\x01\x01"
                        or int.from_bytes(content[18:20], "little") != 40
                        or int.from_bytes(content[36:40], "little") & 0x600 != 0x400):
                    raise ValueError("The catalog runtime must use ELF32 ARM hard-float objects")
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
        payload_manifest = "".join(f"{item['sha256']}|{item['bytes']}|{item['mode']}|{item['path']}\n" for item in records).encode("ascii")
        payload_manifest_sha256 = sha256(payload_manifest)
        members = {f"payload/{name}": value for name, value in payload.items()}
        member_hashes = {f"payload/{name}": digest for name, digest in payload_hashes.items()}
        manifest_bytes = (json.dumps(manifest, indent=2) + "\n").encode("utf-8")
        members["manifest.json"] = (manifest_bytes, 0o644)
        member_hashes["manifest.json"] = sha256(manifest_bytes)
        members["payload.tsv"] = (payload_manifest, 0o644)
        member_hashes["payload.tsv"] = payload_manifest_sha256
        for name in ("install.sh", "launch.sh", "uninstall.sh"):
            hook_bytes = shell_file(root / "packaging/kpm" / name)
            members[name] = (hook_bytes, 0o755)
            member_hashes[name] = sha256(hook_bytes)
        output.parent.mkdir(parents=True, exist_ok=True)
        write_archive(output, members)
        with output.open("rb") as handle:
            archive_sha256 = hashlib.file_digest(handle, "sha256").hexdigest()
        report_path.write_text(json.dumps({
            "artifact": output.name,
            "sha256": archive_sha256,
            "application_sha256": payload_hashes["aidoku/app/aidoku"],
            "payload_manifest_sha256": payload_manifest_sha256,
            "manifest": manifest,
            "payload": records,
            "files": [
                {"path": name, "bytes": len(content), "mode": f"{mode:o}", "sha256": member_hashes[name]}
                for name, (content, mode) in sorted(members.items())
            ],
            "evidence": "Static KPM packaging of prebuilt inputs; device acceptance is recorded separately.",
        }, indent=2) + "\n", encoding="utf-8")
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(output)


if __name__ == "__main__":
    main()
