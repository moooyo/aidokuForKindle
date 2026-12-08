#!/usr/bin/env python3
"""Mechanically enforced repository invariants.

Replaces prose policy rules with executable checks covering:
- Canonical physical Kindle device lock delegation and no ad-hoc host locks
- Packaging & notice input completeness, release-fast guards, and Linux guards
- Cargo release / release-fast profile invariants
- Frozen UI/UX baseline manifest integrity
- Zero-Slint native `kindle-eink-ui` frontend invariants
- SQLite Kindle FUSE safety (no WAL journal_mode in production Rust code)
- Secret / credential / private Kindle DSN hygiene across tracked sources
- Typed firmware emulator guest presets
"""

from __future__ import annotations

import importlib.util
from pathlib import Path
import re
import subprocess
import sys
import unittest

try:
    import tomllib  # type: ignore[import-not-found]
except ModuleNotFoundError:
    tomllib = None


REPO_ROOT = Path(__file__).resolve().parents[2]


def load_module(path: Path, name: str):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None, f"Cannot load {path}"
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def git_tracked_files(*prefixes: str) -> list[Path]:
    if (REPO_ROOT / ".git").exists():
        cmd = ["git", "-C", str(REPO_ROOT), "ls-files", "--", *prefixes]
        out = subprocess.check_output(cmd, text=True)
        return [REPO_ROOT / line for line in out.splitlines() if line.strip()]
    results: list[Path] = []
    for prefix in prefixes:
        target = REPO_ROOT / prefix
        if target.is_file():
            results.append(target)
        elif target.is_dir():
            results.extend(
                p for p in sorted(target.rglob("*"))
                if p.is_file() and "__pycache__" not in p.parts and not p.name.startswith("._")
            )
    return results


def strip_cfg_test_sections(rust_source: str) -> str:
    """Return Rust source with `#[cfg(test)] mod ... { ... }` blocks removed."""
    out: list[str] = []
    lines = rust_source.splitlines()
    i = 0
    while i < len(lines):
        if re.match(r"^\s*#\[cfg\(test\)\]\s*$", lines[i]):
            j = i + 1
            while j < len(lines) and (
                not lines[j].strip()
                or lines[j].lstrip().startswith("#[")
                or lines[j].lstrip().startswith("//")
            ):
                j += 1
            if j < len(lines) and re.search(r"\bmod\s+\w+", lines[j]):
                depth = 0
                seen_brace = False
                k = j
                while k < len(lines):
                    for ch in lines[k]:
                        if ch == "{":
                            depth += 1
                            seen_brace = True
                        elif ch == "}":
                            depth -= 1
                    k += 1
                    if seen_brace and depth == 0:
                        break
                    if not seen_brace and lines[k - 1].rstrip().endswith(";"):
                        break
                i = k
                continue
        out.append(lines[i])
        i += 1
    return "\n".join(out)


class RepoInvariantsTest(unittest.TestCase):
    def test_canonical_physical_kindle_lock_delegation(self) -> None:
        lock_wrapper = REPO_ROOT / "scripts/kindle_device_lock.py"
        self.assertTrue(lock_wrapper.is_file(), "scripts/kindle_device_lock.py must exist")
        text = lock_wrapper.read_text(encoding="utf-8")
        self.assertIn("third_party/kindle-dev-kit/tools", text)
        self.assertIn("from device_lock import", text)

        mod = load_module(lock_wrapper, "aidoku_kindle_device_lock")
        self.assertEqual(str(mod.DEFAULT_LOCK_PATH), "/var/lib/kindle-physical/device.lock")

        forbidden_host_lock_patterns = (
            re.compile(r"/usr/local/lib/kindle-physical/device_lock\.py"),
            re.compile(r"/tmp/[^\s\"']*kindle[^\s\"']*lock"),
        )
        for path in git_tracked_files("scripts", "packaging", "src"):
            if path == Path(__file__).resolve() or not path.is_file():
                continue
            if path.suffix not in (".py", ".sh", ".ps1", ".rs", ".c", ".h"):
                continue
            body = path.read_text(encoding="utf-8", errors="replace")
            for pattern in forbidden_host_lock_patterns:
                self.assertIsNone(
                    pattern.search(body),
                    f"Forbidden host lock reference {pattern.pattern!r} in {path.relative_to(REPO_ROOT)}",
                )

    def test_packaging_inputs_exist_and_guard_release_fast(self) -> None:
        verify_pkg = load_module(REPO_ROOT / "scripts/verify-kindle-package.py", "aidoku_verify_kindle_pkg")
        for archive_member, source_path in verify_pkg.expected_inputs(REPO_ROOT).items():
            self.assertTrue(
                source_path.is_file(),
                f"verify-kindle-package input missing for {archive_member}: {source_path}",
            )

        pkg_kpm = load_module(REPO_ROOT / "scripts/package-kpm.py", "aidoku_package_kpm")
        dummy_app = REPO_ROOT / "Cargo.toml"
        for archive_member, source_path in pkg_kpm.production_inputs(REPO_ROOT, dummy_app).items():
            if archive_member == "aidoku/app/aidoku":
                continue
            self.assertTrue(
                source_path.is_file(),
                f"package-kpm input missing for {archive_member}: {source_path}",
            )

        for rel in ("scripts/build-kindle.sh", "scripts/package-kindle.py"):
            content = (REPO_ROOT / rel).read_text(encoding="utf-8")
            self.assertIn("release-fast", content, f"{rel} must explicitly guard against release-fast")

        kpm_content = (REPO_ROOT / "scripts/package-kpm.py").read_text(encoding="utf-8")
        self.assertTrue(
            "release-fast" in kpm_content or "assert_release_binary_path" in kpm_content,
            "scripts/package-kpm.py must guard against release-fast (directly or via package_kpm.assert_release_binary_path)",
        )
        shared_kpm = (REPO_ROOT / "third_party/kindle-dev-kit/tools/package_kpm.py").read_text(encoding="utf-8")
        self.assertIn("release-fast", shared_kpm, "shared package_kpm.py must explicitly guard against release-fast")

        for rel in ("scripts/verify-kindle-package.py", "scripts/package-kpm.py"):
            content = (REPO_ROOT / rel).read_text(encoding="utf-8")
            self.assertIn('platform.system() != "Linux"', content, f"{rel} must enforce Linux execution")

    def test_cargo_profiles_and_no_removed_vendor_backend_refs(self) -> None:
        cargo_text = (REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
        if tomllib is not None:
            cargo = tomllib.loads(cargo_text)
            release = cargo["profile"]["release"]
            self.assertEqual(release.get("opt-level"), "z")
            self.assertEqual(release.get("lto"), "fat")
            self.assertEqual(release.get("codegen-units"), 1)
            self.assertIs(release.get("strip"), True)
            self.assertEqual(release.get("panic"), "abort")

            release_fast = cargo["profile"]["release-fast"]
            self.assertEqual(release_fast.get("inherits"), "release")
            self.assertEqual(release_fast.get("lto"), "thin")
            self.assertEqual(release_fast.get("codegen-units"), 1)
        else:
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release\].*?opt-level\s*=\s*"z"')
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release\].*?lto\s*=\s*"fat"')
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release\].*?codegen-units\s*=\s*1')
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release\].*?strip\s*=\s*true')
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release\].*?panic\s*=\s*"abort"')
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release-fast\].*?inherits\s*=\s*"release"')
            self.assertRegex(cargo_text, r'(?ms)\[profile\.release-fast\].*?lto\s*=\s*"thin"')

        for path in git_tracked_files("scripts", "packaging", "Cargo.toml", "build.rs"):
            if path == Path(__file__).resolve() or not path.is_file():
                continue
            if path.name == "prepare-reader-e2e-fixtures.py":
                continue
            if path.suffix not in (".py", ".sh", ".ps1", ".rs", ".toml"):
                continue
            body = path.read_text(encoding="utf-8", errors="replace")
            self.assertNotIn(
                "vendor/slint-backend-kindle",
                body,
                f"Removed backend path referenced in {path.relative_to(REPO_ROOT)}",
            )

    def test_frozen_uiux_baselines_manifests_intact(self) -> None:
        baselines_root = REPO_ROOT / "docs/uiux-baselines"
        self.assertTrue(baselines_root.is_dir())
        manifests = sorted(baselines_root.glob("*/SHA256SUMS"))
        self.assertGreater(len(manifests), 0, "Expected frozen baseline SHA256SUMS manifests")
        for manifest in manifests:
            baseline_dir = manifest.parent
            lines = [line.strip() for line in manifest.read_text(encoding="utf-8").splitlines() if line.strip()]
            self.assertGreater(len(lines), 0, f"Empty manifest: {manifest}")
            for line in lines:
                parts = line.split(None, 1)
                self.assertEqual(len(parts), 2, f"Malformed SHA256SUMS line in {manifest}: {line}")
                digest, rel_file = parts
                self.assertRegex(digest, r"^[0-9a-f]{64}$", f"Invalid digest in {manifest}: {digest}")
                target = baseline_dir / rel_file.lstrip("*")
                self.assertTrue(target.is_file(), f"Missing frozen baseline file: {target}")
                self.assertGreater(target.stat().st_size, 0, f"Empty frozen baseline file: {target}")

    def test_zero_slint_native_eink_ui_invariants(self) -> None:
        self.assertFalse(
            (REPO_ROOT / "ui").exists(),
            "Legacy Slint ui/ directory must not exist after zero-Slint cutover",
        )
        cargo_text = (REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
        self.assertIn("kindle-eink-ui", cargo_text)
        for forbidden in ("slint", "aidoku-ui", "kindle-ui-harness", "resvg"):
            self.assertNotIn(
                forbidden,
                cargo_text.lower(),
                f"Forbidden Slint/legacy dependency {forbidden!r} found in Cargo.toml",
            )
        lock_text = (REPO_ROOT / "Cargo.lock").read_text(encoding="utf-8")
        self.assertNotIn(
            "slint",
            lock_text.lower(),
            "Cargo.lock must contain zero Slint crates",
        )
        for rel in (
            "src/eink_ui/mod.rs",
            "src/eink_ui/state.rs",
            "src/eink_ui/views.rs",
            "src/eink_ui/fonts.rs",
            "src/eink_ui/imaging_bridge.rs",
            "src/eink_ui/bench.rs",
            "src/eink_ui/tests.rs",
        ):
            self.assertTrue((REPO_ROOT / rel).is_file(), f"Missing native E-ink frontend file: {rel}")

    def test_no_sqlite_wal_mode_in_production_rust(self) -> None:
        wal_pattern = re.compile(
            r'(pragma_update\s*\([^;]*journal_mode[^;]*"WAL"|PRAGMA\s+journal_mode\s*=\s*WAL)',
            re.IGNORECASE,
        )
        for path in git_tracked_files("src"):
            if path.suffix != ".rs" or not path.is_file():
                continue
            if path.name.endswith("_tests.rs") or path.name == "tests.rs":
                continue
            prod_code = strip_cfg_test_sections(path.read_text(encoding="utf-8"))
            self.assertIsNone(
                wal_pattern.search(prod_code),
                f"Production Rust code must not enable SQLite WAL on Kindle FUSE: {path.relative_to(REPO_ROOT)}",
            )

    def test_no_leaked_secrets_or_private_device_identifiers(self) -> None:
        private_key_re = re.compile(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")
        # Kindle 16-char DSN prefixes (e.g. G090..., G092..., B00..., B09...) in non-test code
        dsn_re = re.compile(r"\b(?:G09[0-9A-Z]|G8S[0-9A-Z]|B0[0-9A-Z]{2})[0-9A-Z]{12}\b")
        for path in git_tracked_files("src", "scripts", "packaging", "tests"):
            if path == Path(__file__).resolve() or not path.is_file():
                continue
            if path.suffix not in (".rs", ".slint", ".py", ".sh", ".ps1", ".c", ".h", ".toml", ".json"):
                continue
            body = path.read_text(encoding="utf-8", errors="replace")
            self.assertIsNone(
                private_key_re.search(body),
                f"Private key material found in {path.relative_to(REPO_ROOT)}",
            )
            if "test" not in path.name.lower():
                self.assertIsNone(
                    dsn_re.search(body),
                    f"Potential real Kindle DSN found in {path.relative_to(REPO_ROOT)}",
                )

    def test_firmware_emulator_presets_are_typed_in_code(self) -> None:
        # Ensure verify-firmware-emulator.py imports cleanly even without Pillow
        saved_pil = sys.modules.get("PIL")
        sys.modules["PIL"] = None  # type: ignore[assignment]
        try:
            emu = load_module(REPO_ROOT / "scripts/verify-firmware-emulator.py", "aidoku_verify_emu_nopil")
        finally:
            if saved_pil is None:
                sys.modules.pop("PIL", None)
            else:
                sys.modules["PIL"] = saved_pil
        presets = emu.EMULATOR_GUEST_PRESETS
        self.assertEqual(presets["scribe"].machine, "aidoku-scribe1-5201")
        self.assertEqual(presets["scribe"].guest_ssh, Path("/root/aidoku-emulator/guest-ssh-scribe1"))
        self.assertEqual(presets["scribe"].visible_frame, (1860, 2480))
        self.assertEqual(presets["pw6"].machine, "aidoku-pw6-5201")
        self.assertEqual(presets["pw6"].guest_ssh, Path("/root/aidoku-emulator/guest-ssh"))
        self.assertEqual(presets["pw6"].visible_frame, (1272, 1696))

    def test_root_agent_instructions_stay_minimal_and_non_stale(self) -> None:
        agents = (REPO_ROOT / "AGENTS.md").read_text(encoding="utf-8")
        self.assertLessEqual(
            len(agents.encode("utf-8")),
            1024,
            "AGENTS.md must remain concise (<= 1024 bytes); encode new rules as tests or lints",
        )
        for stale in (
            "/usr/local/lib/kindle-physical",
            "vendor/slint-backend-kindle",
            "Windows workstation",
            "concurrency at six",
        ):
            self.assertNotIn(stale, agents, f"Stale instruction found in AGENTS.md: {stale}")


    def test_kindle_dev_kit_repo_lint_passes(self) -> None:
        kdk_root = REPO_ROOT / "third_party/kindle-dev-kit"
        repo_lint_path = kdk_root / "tools/repo_lint.py"
        self.assertTrue(repo_lint_path.is_file(), "third_party/kindle-dev-kit/tools/repo_lint.py must exist")
        repo_lint = load_module(repo_lint_path, "kdk_repo_lint")
        self.assertEqual(repo_lint.run_all_checks(kdk_root), [])


if __name__ == "__main__":
    unittest.main()
