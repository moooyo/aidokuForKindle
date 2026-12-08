#!/usr/bin/env python3
"""Verify a frozen Kindle development archive on the designated Linux worker."""

from __future__ import annotations

import argparse
import datetime as dt
import gzip
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import stat
import struct
import sys
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "third_party/kindle-dev-kit/tools"))
import arm_elf_check  # noqa: E402


SOURCE_FILES = ("Cargo.toml", "Cargo.lock", "build.rs", "rust-toolchain.toml", ".cargo/config.toml",
                "scripts/build-native-query.sh",
                "scripts/build-native-catalog-entry.sh", "scripts/build-startup-portrait.sh",
                "scripts/build-native-launcher.sh")
SOURCE_DIRECTORIES = ("src", "ui", "assets", "examples", "third_party/kindle-dev-kit")
SOURCE_ALGORITHM = "sha256-of-canonical-sorted-relative-file-records-v1"


def sha256(content: bytes) -> str:
    return hashlib.sha256(content).hexdigest()


def _sfnt_table_checksum(data: bytes) -> int:
    pad = (-len(data)) & 3
    padded = data + (b"\x00" * pad)
    total = 0
    for (word,) in struct.iter_unpack(">I", padded):
        total = (total + word) & 0xFFFFFFFF
    return total


def repack_otf_for_fast_startup(raw: bytes) -> bytes:
    if len(raw) < 12 or raw[0:4] != b"OTTO":
        raise ValueError("Expected OTTO CFF OpenType payload")
    num_tables = struct.unpack_from(">H", raw, 4)[0]
    tables: list[tuple[bytes, bytes]] = []
    for index in range(num_tables):
        rec = 12 + index * 16
        tag = raw[rec:rec + 4]
        if tag in (b"vhea", b"vmtx", b"VORG"):
            continue
        offset, length = struct.unpack_from(">II", raw, rec + 8)
        tables.append((tag, raw[offset:offset + length]))
    ranks = {
        b"head": 0, b"hhea": 1, b"maxp": 2, b"OS/2": 3, b"name": 4, b"cmap": 5,
        b"post": 6, b"GDEF": 7, b"GPOS": 8, b"GSUB": 9, b"hmtx": 10, b"CFF ": 255,
    }
    tables.sort(key=lambda item: (ranks.get(item[0], 50), item[0]))
    kept = len(tables)
    header_len = 12 + kept * 16
    total_len = header_len + sum((len(data) + 3) & ~3 for _, data in tables)
    out = bytearray(total_len)
    highest_pow2_exp = kept.bit_length() - 1
    search_range = (1 << highest_pow2_exp) * 16
    range_shift = kept * 16 - search_range
    out[0:4] = b"OTTO"
    struct.pack_into(">HHHH", out, 4, kept, search_range, highest_pow2_exp, range_shift)
    dir_entries: list[tuple[bytes, int, int, int]] = []
    cursor = header_len
    head_offset: int | None = None
    for tag, data in tables:
        out[cursor:cursor + len(data)] = data
        if tag == b"head":
            out[cursor + 8:cursor + 12] = b"\x00\x00\x00\x00"
            head_offset = cursor
        checksum = _sfnt_table_checksum(bytes(out[cursor:cursor + len(data)]))
        dir_entries.append((tag, checksum, cursor, len(data)))
        cursor += (len(data) + 3) & ~3
    dir_entries.sort(key=lambda entry: entry[0])
    for index, (tag, checksum, offset, length) in enumerate(dir_entries):
        rec = 12 + index * 16
        out[rec:rec + 4] = tag
        struct.pack_into(">III", out, rec + 4, checksum, offset, length)
    if head_offset is None:
        raise ValueError("Missing head table in OTF payload")
    adjustment = (0xB1B0AFBA - _sfnt_table_checksum(bytes(out))) & 0xFFFFFFFF
    struct.pack_into(">I", out, head_offset + 8, adjustment)
    return bytes(out)


def source_manifest(root: Path) -> dict[str, object]:
    files = [root / name for name in SOURCE_FILES if (root / name).is_file()]
    for name in SOURCE_DIRECTORIES:
        directory = root / name
        if not directory.is_dir():
            raise ValueError(f"Missing production source directory: {name}")
        files.extend(
            path
            for path in directory.rglob("*")
            if path.is_file() and ".git" not in path.relative_to(root).parts and "__pycache__" not in path.relative_to(root).parts
        )
    records = [
        {"path": path.relative_to(root).as_posix(), "bytes": path.stat().st_size, "sha256": sha256(path.read_bytes())}
        for path in sorted(files, key=lambda path: path.relative_to(root).as_posix())
    ]
    canonical = json.dumps(records, ensure_ascii=True, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return {"file_count": len(records), "files": records, "sha256": sha256(canonical.encode("utf-8"))}


def expected_inputs(root: Path) -> dict[str, Path]:
    inputs = {
        "aidoku/launch.sh": root / "packaging/kindle/launch.sh",
        "aidoku/install-catalog-entry.sh": root / "packaging/kindle/install-catalog-entry.sh",
        "documents/Aidoku.sh": root / "packaging/kindle/document-launcher.sh",
        "aidoku/assets/aidoku-cover.png": root / "assets/launcher/aidoku-cover.png",
        "aidoku/assets/aidoku-cover-v2.png": root / "assets/launcher/aidoku-cover-v2.png",
        "aidoku/licenses/launcher/README.md": root / "assets/launcher/README.md",
        "aidoku/licenses/launcher/AIDOKU-LOGO-LICENSE.txt": root / "assets/launcher/AIDOKU-LOGO-LICENSE.txt",
        "aidoku/licenses/launcher/official-logo-provenance.json": root / "assets/launcher/official-logo-provenance.json",
        "aidoku/README.md": root / "packaging/kindle/README.md",
        "aidoku/LICENSE": root / "LICENSE",
        "aidoku/THIRD_PARTY_NOTICES.md": root / "THIRD_PARTY_NOTICES.md",
        "extensions/aidoku/menu.json": root / "packaging/kual/menu.json",
        "extensions/aidoku/config.xml": root / "packaging/kual/config.xml",
        "extensions/aidoku/set-profile.sh": root / "packaging/kual/set-profile.sh",
    }
    groups = {
        "backend": ("third_party/kindle-dev-kit/crates/slint-backend-kindle", ("LICENSE-MIT", "LICENSE-APACHE", "UPSTREAM_REVISION", "PATCHES.md")),
        "kindle-dev-kit": ("third_party/kindle-dev-kit", ("LICENSE", "THIRD_PARTY_NOTICES.md")),
        "image-triangle": ("third_party/kindle-dev-kit/vendor/image-triangle-reference-0.25.10", ("README.md", "LICENSE-MIT", "LICENSE-APACHE")),
        "libjpeg-turbo": ("third_party/kindle-dev-kit/vendor/libjpeg-turbo-3.1.0", ("LICENSE.md", "README.ijg")),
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
    for path in (root / "assets/fonts").iterdir():
        if path.is_file() and path.suffix in (".txt", ".json", ".md"):
            inputs[f"aidoku/licenses/fonts/{path.name}"] = path
    for name in ("NotoSansCJK-LICENSE.txt", "NotoSerifCJK-LICENSE.txt"):
        inputs[f"aidoku/licenses/fonts/{name}"] = (
            root / "third_party/kindle-dev-kit/assets/fonts" / name
        )
    return inputs


def elf_identity(content: bytes, *, static: bool = True) -> dict[str, object]:
    info = arm_elf_check.assert_arm32_le_elf_bytes(
        content,
        "packaged ARM executable",
        require_hard_float=not static,
        require_static=static,
        require_dynamic=not static,
    )
    assert info is not None
    if info.e_type not in ((2,) if static else (2, 3)):
        raise ValueError("The application has an unsupported ELF type")
    if not static and info.interpreter != "/lib/ld-linux-armhf.so.3":
        raise ValueError("The native query helper must use the firmware ARM hard-float ABI")
    program_count = int.from_bytes(content[44:46], "little")
    return {
        "class": "ELF32",
        "endianness": "little",
        "machine": "ARM",
        "type": "EXEC" if info.e_type == 2 else "PIE",
        "static": static,
        "program_header_count": program_count,
        **({} if static else {"interpreter": "/lib/ld-linux-armhf.so.3", "float_abi": "hard"}),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--source-manifest", type=Path, required=True)
    parser.add_argument("--expected-source-sha256", required=True)
    parser.add_argument("--expected-application-sha256", required=True)
    parser.add_argument("--expected-native-query-sha256", required=True)
    parser.add_argument("--expected-startup-portrait-sha256")
    parser.add_argument("--expected-native-launcher-sha256")
    parser.add_argument("--expected-catalog-dir", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    arguments = parser.parse_args()
    if os.name == "nt" or platform.system() != "Linux":
        parser.error("Run package verification only on the designated Linux worker through ssh test-env")
    if arguments.output.exists():
        parser.error("Use a fresh output file so previous verification evidence remains intact")
    report: dict[str, object] = {"kind": "kindle-development-package-verification", "passed": False,
                                "started_at": dt.datetime.now(dt.timezone.utc).isoformat(), "checks": []}
    checks: list[dict[str, object]] = []
    report["checks"] = checks

    def require(condition: bool, description: str, actual: object = None) -> None:
        checks.append({"description": description, "passed": bool(condition), "actual": actual})
        if not condition:
            raise ValueError(description)

    try:
        root = arguments.source_root.resolve(strict=True)
        before = source_manifest(root)
        stored_bytes = arguments.source_manifest.read_bytes()
        stored = json.loads(stored_bytes.decode("utf-8-sig"))
        require(stored.get("algorithm") == SOURCE_ALGORITHM
                and before["sha256"] == arguments.expected_source_sha256 == stored.get("sha256")
                and before["files"] == stored.get("files") and before["file_count"] == stored.get("file_count"),
                "The complete live production source matches the frozen source manifest", before["sha256"])
        package_bytes = arguments.archive.read_bytes()
        package_sha256 = sha256(package_bytes)
        manifest_bytes = arguments.manifest.read_bytes()
        manifest_sha256 = sha256(manifest_bytes)
        manifest = json.loads(manifest_bytes.decode("utf-8-sig"))
        require(manifest.get("artifact") == arguments.archive.name and manifest.get("sha256") == package_sha256,
                "The package manifest names and hashes the actual archive", package_sha256)
        require(manifest.get("source_sha256") == before["sha256"]
                and manifest.get("source_file_count") == before["file_count"]
                and manifest.get("source_manifest_sha256") == sha256(stored_bytes)
                and manifest.get("source_manifest_algorithm") == stored.get("algorithm"),
                "The package manifest binds the exact verified production source", manifest.get("source_sha256"))
        inputs = expected_inputs(root)
        expected_names = set(inputs) | {"aidoku/app/aidoku", "aidoku/app/aidoku-native-query"}
        if arguments.expected_startup_portrait_sha256 is not None:
            expected_names.add("aidoku/app/aidoku-startup-portrait")
        if arguments.expected_native_launcher_sha256 is not None:
            expected_names.add("aidoku/app/aidoku-launcher")
        catalog_names = ("aidoku-library-dispatch", "aidoku-entry-hooks.so", "aidoku-catalog-client", "SHA256SUMS")
        if arguments.expected_catalog_dir is not None:
            expected_names.update("aidoku/native-catalog/" + name for name in catalog_names)
        records = manifest.get("files")
        require(isinstance(records, list) and all(isinstance(item, dict) for item in records),
                "The package manifest contains explicit file records")
        record_names = [item.get("path") for item in records]
        require(len(record_names) == len(set(record_names)) and set(record_names) == expected_names,
                "The manifest has the exact allowlisted package members", sorted(record_names))
        record_map = {item["path"]: item for item in records}
        member_bytes: dict[str, bytes] = {}
        member_hashes: dict[str, str] = {}
        with zipfile.ZipFile(arguments.archive) as archive:
            members = archive.infolist()
            names = [item.filename for item in members]
            require(len(names) == len(set(names)) and set(names) == expected_names,
                    "The archive has no missing, duplicate, or unexpected members", names)
            for info in members:
                name = info.filename
                relative = PurePosixPath(name)
                require(not relative.is_absolute() and ".." not in relative.parts and "data" not in relative.parts
                        and "\\" not in name and not info.is_dir(),
                        f"The package member has a safe runtime-free path: {name}")
                mode = info.external_attr >> 16
                expected_mode = 0o755 if name.endswith(".sh") or name in ("aidoku/app/aidoku", "aidoku/app/aidoku-native-query", "aidoku/app/aidoku-startup-portrait", "aidoku/app/aidoku-launcher", "aidoku/native-catalog/aidoku-library-dispatch", "aidoku/native-catalog/aidoku-catalog-client") else 0o644
                require(info.create_system == 3 and stat.S_ISREG(mode) and stat.S_IMODE(mode) == expected_mode,
                        f"The member has correct Unix file permissions: {name}", oct(mode))
                # Reading the complete member validates its ZIP CRC in a single pass.
                content = archive.read(info)
                digest = sha256(content)
                member_bytes[name] = content
                member_hashes[name] = digest
                record = record_map[name]
                require(record.get("bytes") == len(content) and record.get("sha256") == digest,
                        f"The manifest size and hash match the actual member: {name}")
                if name in inputs:
                    require(content == inputs[name].read_bytes(), f"The packaged notice or launcher is current: {name}")
                if name.endswith(".sh"):
                    require(content.startswith(b"#!/bin/sh\n") and b"\r" not in content,
                            f"The launcher has a portable shebang and LF line endings: {name}")
        application = member_bytes["aidoku/app/aidoku"]
        application_sha256 = member_hashes["aidoku/app/aidoku"]
        require(application_sha256 == arguments.expected_application_sha256,
                "The archived application matches the frozen native executable", application_sha256)
        identity = elf_identity(application)
        query_helper = member_bytes["aidoku/app/aidoku-native-query"]
        query_sha256 = member_hashes["aidoku/app/aidoku-native-query"]
        require(query_sha256 == arguments.expected_native_query_sha256,
                "The native query helper matches the frozen executable", query_sha256)
        query_identity = elf_identity(query_helper, static=True)
        if arguments.expected_startup_portrait_sha256 is not None:
            portrait = member_bytes["aidoku/app/aidoku-startup-portrait"]
            portrait_sha256 = member_hashes["aidoku/app/aidoku-startup-portrait"]
            require(portrait_sha256 == arguments.expected_startup_portrait_sha256,
                    "The startup portrait supervisor matches the frozen executable", portrait_sha256)
            elf_identity(portrait, static=True)
            report["startup_portrait_sha256"] = portrait_sha256
        if arguments.expected_native_launcher_sha256 is not None:
            native_launcher = member_bytes["aidoku/app/aidoku-launcher"]
            native_launcher_sha256 = member_hashes["aidoku/app/aidoku-launcher"]
            require(native_launcher_sha256 == arguments.expected_native_launcher_sha256,
                    "The native launcher matches the frozen executable", native_launcher_sha256)
            elf_identity(native_launcher, static=True)
            report["native_launcher_sha256"] = native_launcher_sha256
        if arguments.expected_catalog_dir is not None:
            for name in catalog_names:
                payload = member_bytes["aidoku/native-catalog/" + name]
                require(payload == (arguments.expected_catalog_dir / name).read_bytes(),
                        f"The catalog runtime matches its qualified build: {name}")
                if name in ("aidoku-library-dispatch", "aidoku-catalog-client"):
                    elf_identity(payload, static=False)
                elif name.endswith(".so"):
                    require(payload[:7] == b"\x7fELF\x01\x01\x01"
                            and int.from_bytes(payload[16:18], "little") == 3
                            and int.from_bytes(payload[18:20], "little") == 40
                            and int.from_bytes(payload[36:40], "little") & 0x600 == 0x400,
                            "The catalog interposition library is ARM hard-float ELF32")
        license_payload = None
        license_asset = root / "assets/licenses/GPL-3.0-or-later.txt"
        if license_asset.is_file():
            license_bytes = license_asset.read_bytes()
            require(license_bytes == member_bytes["aidoku/LICENSE"],
                    "The license viewer asset matches the complete packaged GPL license")
            require(license_bytes in application,
                    "The complete license viewer text is embedded in the native executable")
            license_payload = {"asset": "assets/licenses/GPL-3.0-or-later.txt", "bytes": len(license_bytes),
                               "sha256": member_hashes["aidoku/LICENSE"], "embedded_in_elf": True}
        fonts = json.loads(member_bytes["aidoku/licenses/fonts/manifest.json"])
        font_results = []
        for font in fonts["fonts"]:
            payload = (root / "assets/fonts" / font["file"]).read_bytes()
            unpacked = gzip.decompress(payload)
            unpacked_sha256 = sha256(unpacked)
            embedded = (
                repack_otf_for_fast_startup(unpacked)
                if font["file"].endswith(".otf.gz")
                else unpacked
            )
            embedded_sha256 = sha256(embedded)
            license_name = f"aidoku/licenses/fonts/{font['license_file']}"
            require(font["bytes"] == len(payload) and font["sha256"] == sha256(payload)
                    and font["uncompressed_bytes"] == len(unpacked) and font["uncompressed_sha256"] == unpacked_sha256
                    and license_name in expected_names and bool(member_bytes[license_name].strip()),
                    f"The embedded font record and complete license are current: {font['file']}")
            require(embedded in application, f"The build-expanded font is embedded in the native executable: {font['file']}")
            font_results.append({"file": font["file"], "sha256": font["sha256"],
                                 "embedded_format": "raw", "embedded_sha256": embedded_sha256,
                                 "license": font["license_file"]})
        report.update({"passed": True, "archive": str(arguments.archive.resolve()), "archive_bytes": len(package_bytes),
                       "archive_sha256": package_sha256, "manifest": str(arguments.manifest.resolve()),
                       "manifest_sha256": manifest_sha256, "source_sha256": before["sha256"],
                       "source_file_count": before["file_count"], "application_sha256": application_sha256,
                       "member_count": len(expected_names), "elf": identity, "fonts": font_results,
                       "license_view_payload": license_payload,
                       "native_query_sha256": query_sha256, "native_query_elf": query_identity,
                       "scope": "Development package identity and archive checks; UI, native lifecycle and physical-device acceptance are separate."})
    except Exception as error:
        report["error"] = f"{type(error).__name__}: {error}"
    report["finished_at"] = dt.datetime.now(dt.timezone.utc).isoformat()
    arguments.output.parent.mkdir(parents=True, exist_ok=True)
    arguments.output.write_text(json.dumps(report, ensure_ascii=True, indent=2, allow_nan=False) + "\n", encoding="utf-8")
    print(json.dumps({"passed": report["passed"], "output": str(arguments.output), "checks": len(checks),
                      "error": report.get("error")}, ensure_ascii=True))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
