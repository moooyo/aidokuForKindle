#!/usr/bin/env python3
"""Exercise the native C launcher (aidoku-launcher) on the designated Linux worker.

Compiles src/native_launcher/{launcher.c,launcher_sys.c} with test path hooks
and verifies behavioral parity against launcher_test.LauncherTests as well as
native-specific dispatch and shell fallback behavior.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest


REPOSITORY = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import launcher_test  # noqa: E402


# Tests in launcher_test.py that either rewrite launch.sh shell source directly
# or wrap external /bin/sleep calls (native launcher uses nanosleep(2)).
SHELL_ONLY_TESTS = frozenset({
    "test_active_power_query_has_no_unconditional_backoff",
    "test_native_startup_waits_for_owned_observer_command",
    "test_observer_failure_before_publication_prevents_takeover",
    "test_partial_or_multiline_observer_identity_cannot_authorize_native_reads",
    "test_takeover_restores_only_the_window_manager_it_stopped",
})

PARITY_TESTS = [
    "test_launcher_diag_does_not_repeat_after_sleep_fallback_restart",
    "test_launcher_diag_is_silent_when_opt_in_is_missing_or_unknown",
    "test_launcher_diag_library_waiter_forwards_opt_in_only_to_worker",
    "test_launcher_diag_stops_after_portrait_begin_on_startup_failure",
    "test_ack_timeout_restarts_only_after_valid_wake",
    "test_an_earlier_cover_sequence_cannot_authorize_the_next_sleep",
    "test_binary_sleep_cover_ready_cannot_retain_display",
    "test_cached_cover_capability_survives_a_blocked_transition_getter",
    "test_catalog_notification_failure_uses_bounded_standard_scan",
    "test_catalog_notification_follows_native_restoration_once",
    "test_catalog_notification_keeps_nonzero_application_status",
    "test_catalog_notification_overflow_is_not_accepted",
    "test_catalog_notification_rejects_symlinked_helper",
    "test_catalog_notification_survives_library_waiter_retirement",
    "test_catalog_notification_timeout_preserves_exit_and_restoration",
    "test_dangling_native_passcode_marker_keeps_stock_sleep",
    "test_native_passcode_configuration_keeps_stock_sleep",
    "test_new_passcode_revokes_an_already_retained_cover_before_wake",
    "test_preexisting_stopped_resources_are_preserved_across_sleep_and_wake",
]


def compile_native_launcher(build_dir: Path) -> Path:
    binary = build_dir / "aidoku-launcher"
    compiler = shutil.which("cc") or shutil.which("gcc")
    if not compiler:
        raise RuntimeError("A host C compiler is required to test aidoku-launcher")
    subprocess.run(
        [
            compiler,
            "-std=c11",
            "-O2",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-DAIDOKU_NATIVE_LAUNCHER_TEST",
            str(REPOSITORY / "src/native_launcher/launcher.c"),
            str(REPOSITORY / "src/native_launcher/launcher_sys.c"),
            str(REPOSITORY / "third_party/kindle-dev-kit/c/dbus_lipc/kindle_dbus.c"),
            str(REPOSITORY / "third_party/kindle-dev-kit/c/hot_pages/kindle_hot_pages.c"),
            str(REPOSITORY / "third_party/kindle-dev-kit/c/launcher/kindle_launcher.c"),
            str(REPOSITORY / "third_party/kindle-dev-kit/c/launcher/kindle_display_ctl.c"),
            str(REPOSITORY / "third_party/kindle-dev-kit/c/launcher/kindle_cover_sleep.c"),
            str(REPOSITORY / "third_party/kindle-dev-kit/c/launcher/kindle_supervisor.c"),
            "-o",
            str(binary),
        ],
        check=True,
    )
    os.chmod(binary, 0o755)
    return binary


class NativeLauncherParityTests(launcher_test.LauncherTests):
    _build_dir: tempfile.TemporaryDirectory[str] | None = None
    _native_bin: Path | None = None

    @classmethod
    def setUpClass(cls) -> None:
        super().setUpClass()
        cls._build_dir = tempfile.TemporaryDirectory(prefix="aidoku-native-launcher-build-")
        cls._native_bin = compile_native_launcher(Path(cls._build_dir.name))

    @classmethod
    def tearDownClass(cls) -> None:
        if cls._build_dir is not None:
            cls._build_dir.cleanup()
            cls._build_dir = None
        super().tearDownClass()

    def setUp(self) -> None:
        super().setUp()
        assert self._native_bin is not None
        shutil.copy2(self._native_bin, self.home / "app/aidoku-launcher")
        os.chmod(self.home / "app/aidoku-launcher", 0o755)
        self.environment["AIDOKU_TEST_CATALOG_ROOT"] = str(self.root / "catalog")
        self.environment["AIDOKU_TEST_PASSWD_MARKER"] = str(self.root / "passcode")
        self.environment["AIDOKU_TEST_DOCUMENT_ENTRY"] = str(self.root / "documents/Aidoku.sh")

    def test_shell_mode_override_bypasses_native_launcher(self) -> None:
        self.environment["AIDOKU_LAUNCHER_MODE"] = "shell"
        self.environment["AIDOKU_LAUNCHER_DIAGNOSTICS"] = "launcher-v1"
        self.start_launcher()
        self.stop_launcher()
        log_text = (self.root / "launcher.log").read_text()
        self.assertIn("aidoku: launcher-diag v1 worker_enter", log_text)
        self.assertIn("aidoku: launcher-diag v1 app_spawn_returned", log_text)

    def test_direct_native_invocation_without_shell_wrapper(self) -> None:
        self.environment["AIDOKU_LAUNCHER_DIAGNOSTICS"] = "launcher-v1"
        self.log = (self.root / "launcher.log").open("wb")
        self.launcher = subprocess.Popen(
            [str(self.home / "app/aidoku-launcher"), "--foreground"],
            env=self.environment,
            stdout=self.log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        launcher_test.wait_for(
            lambda: bool(self.traces("started")) and self.phase() == "active",
            description="direct native launcher app start",
        )
        self.stop_launcher()
        self.assert_recovered()
        log_text = (self.root / "launcher.log").read_text()
        for phase in launcher_test.LAUNCHER_DIAG_PHASES:
            self.assertIn(f"aidoku: launcher-diag v1 {phase} ", log_text)

    def test_kual_menu_json_is_valid(self) -> None:
        menu = json.loads((REPOSITORY / "packaging/kual/menu.json").read_text(encoding="utf-8"))
        self.assertIn("items", menu)
        self.assertIn("aidoku-launcher", menu["items"][0]["action"])
        self.assertIn("/mnt/us/aidoku/launch.sh", menu["items"][0]["action"])

    def test_var_local_cache_sync_from_vfat_non_exec_and_reexec_upgrade(self) -> None:
        var_local = self.root / "var_local"
        var_local.mkdir()
        vfat_src = self.root / "vfat_app"
        vfat_src.mkdir()
        # Simulate Kindle /mnt/base-us VFAT (fmask=0111: regular files have 0644,
        # no POSIX execute bit) for both ELF binaries and shebang scripts.
        for item in (self.home / "app").iterdir():
            if item.is_file():
                dst = vfat_src / item.name
                shutil.copy2(item, dst)
                os.chmod(dst, 0o644)
        # Ensure aidoku-startup-portrait exists in the simulated VFAT app dir
        # so prepare_var_local_app_cache accepts the mirror source.
        portrait_stub = vfat_src / "aidoku-startup-portrait"
        if not portrait_stub.exists():
            portrait_stub.write_text("#!/bin/sh\nexit 1\n", encoding="utf-8")
            os.chmod(portrait_stub, 0o644)
        data_file = vfat_src / "readme.txt"
        data_file.write_text("non-executable metadata\n", encoding="utf-8")
        os.chmod(data_file, 0o644)

        self.environment["AIDOKU_TEST_VAR_LOCAL_ROOT"] = str(var_local)
        self.environment["AIDOKU_TEST_VAR_LOCAL_SRC_DIR"] = str(vfat_src)
        self.environment["AIDOKU_STARTUP_PORTRAIT"] = "shell"

        self.log = (self.root / "launcher.log").open("wb")
        self.launcher = subprocess.Popen(
            [str(self.home / "app/aidoku-launcher"), "--foreground"],
            env=self.environment,
            stdout=self.log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        launcher_test.wait_for(
            lambda: bool(self.traces("started")) and self.phase() == "active",
            description="vfat cache sync initial start",
        )
        self.stop_launcher()
        self.assert_recovered()

        cache_app = var_local / "aidoku-app-cache/app"
        self.assertEqual(os.stat(cache_app / "aidoku").st_mode & 0o777, 0o755)
        self.assertEqual(os.stat(cache_app / "aidoku-launcher").st_mode & 0o777, 0o755)
        self.assertEqual(os.stat(cache_app / "aidoku-startup-portrait").st_mode & 0o777, 0o755)
        self.assertEqual(os.stat(cache_app / "readme.txt").st_mode & 0o777, 0o644)

        # Now simulate an upgrade on VFAT while launching the previously cached
        # /var/local/aidoku-app-cache/app/aidoku-launcher, verifying that
        # re-exec succeeds and still executes aidoku from cache_app.
        aidoku_v2 = vfat_src / "aidoku"
        aidoku_v2.write_text(aidoku_v2.read_text(encoding="utf-8") + "\n# v2\n", encoding="utf-8")
        os.chmod(aidoku_v2, 0o644)
        before_starts = len(self.traces("started"))
        self.log = (self.root / "launcher-upgrade.log").open("wb")
        self.launcher = subprocess.Popen(
            [str(cache_app / "aidoku-launcher"), "--foreground"],
            env=self.environment,
            stdout=self.log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        launcher_test.wait_for(
            lambda: len(self.traces("started")) > before_starts and self.phase() == "active",
            description="vfat cache re-exec upgrade start",
        )
        app_pid = int((self.lock / "application-pid").read_text().strip())
        app_cmdline = Path(f"/proc/{app_pid}/cmdline").read_bytes().decode("utf-8", "replace")
        self.assertIn(str(cache_app / "aidoku"), app_cmdline)
        app_env = Path(f"/proc/{app_pid}/environ").read_bytes().decode("utf-8", "replace")
        self.assertIn(f"AIDOKU_HOT_PAGES_PATH={var_local / 'aidoku-app-cache/hot-pages.v1'}", app_env)
        self.stop_launcher()
        self.assert_recovered()

        # Write a matching KHOT0001 binary hot-pages profile with flags=0 and verify
        # warm launches (resident in tmpfs page cache) never export upgrade recording
        # env vars that could pollute hot-pages.v1 with deferred-font pages.
        st = (cache_app / "aidoku").stat()
        hot_file = var_local / "aidoku-app-cache/hot-pages.v1"
        hot_payload = (
            struct.pack(
                "<8sQqqBBBBI",
                b"KHOT0001",
                st.st_size,
                int(st.st_mtime_ns // 1_000_000_000),
                int(st.st_mtime_ns % 1_000_000_000),
                0, 0, 0, 0,
                1,
            )
            + struct.pack("<QI", 0, st.st_size)
        )
        hot_file.write_bytes(hot_payload)
        before_starts = len(self.traces("started"))
        self.log = (self.root / "launcher-prefetch.log").open("wb")
        self.launcher = subprocess.Popen(
            [str(cache_app / "aidoku-launcher"), "--foreground"],
            env=self.environment,
            stdout=self.log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        launcher_test.wait_for(
            lambda: len(self.traces("started")) > before_starts and self.phase() == "active",
            description="hot-pages warm launch skips upgrade recording",
        )
        app_pid = int((self.lock / "application-pid").read_text().strip())
        app_env = Path(f"/proc/{app_pid}/environ").read_bytes().decode("utf-8", "replace")
        self.assertNotIn("AIDOKU_HOT_PAGES_PATH=", app_env)
        self.assertNotIn("AIDOKU_HOT_PAGES_RECORDED_FLAGS=", app_env)
        self.stop_launcher()
        self.assert_recovered()


def load_tests(loader: unittest.TestLoader, tests: unittest.TestSuite, pattern: str | None) -> unittest.TestSuite:
    del loader, tests, pattern
    suite = unittest.TestSuite()
    for name in PARITY_TESTS:
        suite.addTest(NativeLauncherParityTests(name))
    suite.addTest(NativeLauncherParityTests("test_shell_mode_override_bypasses_native_launcher"))
    suite.addTest(NativeLauncherParityTests("test_direct_native_invocation_without_shell_wrapper"))
    suite.addTest(NativeLauncherParityTests("test_kual_menu_json_is_valid"))
    suite.addTest(NativeLauncherParityTests("test_var_local_cache_sync_from_vfat_non_exec_and_reexec_upgrade"))
    return suite


if __name__ == "__main__":
    if not sys.platform.startswith("linux"):
        raise SystemExit("Run native launcher tests on the designated remote Linux worker through ssh test-env")
    unittest.main(verbosity=2)
