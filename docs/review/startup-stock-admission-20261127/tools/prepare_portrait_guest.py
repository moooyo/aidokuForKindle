#!/usr/bin/env python3
"""Adapt the previously qualified single-visit QA driver in a private emulator lab."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
reversible = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))['reversible']

DRIVER = (
    ('    def require_owned_startup_app(self) -> None:\n', '    def require_owned_startup_app(self) -> int:\n'),
    ('        self.guest(\n            "set -eu; lock=/tmp/aidoku-launcher.lock; "',
     '        reply = self.guest(\n            "set -eu; lock=/tmp/aidoku-launcher.lock; "'),
    ('''            'case "$(cat "$lock/generation")" in 1:*) ;; *) exit 1 ;; esac'
        )

    def wait_dock''', '''            'case "$(cat "$lock/generation")" in 1:*) ;; *) exit 1 ;; esac; '
            'printf "%s\\n" "$owner"'
        )
        return int(reply)

    def wait_dock'''),
    ('''            command = ("unset AIDOKU_LOCK_DIR AIDOKU_FRAMEBUFFER AIDOKU_CATALOG_NOTIFY_HELPER AIDOKU_CATALOG_NOTIFY_SHA256 "
                       "AIDOKU_LAUNCHER_DIAGNOSTICS AIDOKU_MANAGED_LIBRARY; "
                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")''',
     '''            command = ("unset AIDOKU_LOCK_DIR AIDOKU_FRAMEBUFFER AIDOKU_CATALOG_NOTIFY_HELPER AIDOKU_CATALOG_NOTIFY_SHA256 "
                       "AIDOKU_MANAGED_LIBRARY AIDOKU_STARTUP_PORTRAIT; "
                       "export AIDOKU_LAUNCHER_DIAGNOSTICS=portrait-phases-v1; "
                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")'''),
    ('            device_log = f"{self.guest_root}/data/logs/launcher.log"\n',
     '            boot = self.guest("cat /proc/sys/kernel/random/boot_id")\n'
     '            device_log = f"{self.guest_root}/data/logs/launcher.log"\n'),
    ('                self.require_owned_startup_app()\n                self.wait_dock(frame, 0, process)',
     '                worker = self.require_owned_startup_app()\n                self.wait_dock(frame, 0, process)'),
    ('                    self.require_owned_startup_app()\n                    self.touch("library_nav"',
     '                    require(self.require_owned_startup_app() == worker, "The Library worker changed during the visit")\n'
     '                    self.touch("library_nav"'),
    ('            result.checks["only_launcher_trace_opt_in"] = True\n', '''            require(self.guest("cat /proc/sys/kernel/random/boot_id") == boot, "The guest rebooted during the visit")
            import runpy
            analyzer = runpy.run_path(str(self.repository.parent / "portrait_phase_report.py"))
            result.checks["portrait_phases"] = analyzer["summarize"](log_path.read_bytes(), worker)
'''),
    ('            attempted_bind = True\n            self.guest(f"{mount_script} bind',
     '''            if self.arguments.profile == "pw6":
                supervisor = self.repository.parent / "bin/aidoku-startup-portrait"
                destination = f"{self.guest_root}/app/aidoku-startup-portrait"
                self.put(supervisor, destination, "755")
                self.guest(f"cmp -s - {shlex.quote(destination)}", payload=supervisor.read_bytes())
            attempted_bind = True
            self.guest(f"{mount_script} bind'''),
    ('            cover_root = self.guest_root + "/data"\n',
     '''            if self.arguments.profile == "pw6":
                self.guest(f"printf 'portrait=native\\n' > {root}/data/startup-options")
            cover_root = self.guest_root + "/data"
'''),
    ('Actual release ELF and Library waiter in full-system QEMU; no stock card tap or physical timing.',
     'Instrumented ARM ELF and normal Library waiter in full-system QEMU; no stock card tap or physical timing.'),
)

RUNNER = (
    ('pending-notifications.aidoku-generation-$suffix', 'pending-notifications.aidoku-portrait-$suffix'),
    # touchScreenSaverTimeout is an activity command, not a restorable value.
    # Use only the existing readable and restored idle-inhibition setting.
    ('lipc-set-prop -i com.lab126.powerd touchScreenSaverTimeout 1 && lipc-set-prop -i com.lab126.powerd preventScreenSaver 1',
     'lipc-set-prop -i com.lab126.powerd preventScreenSaver 1'),
)


def write(path, content):
    with path.open('x', encoding='utf-8', newline='\n') as stream:
        stream.write(content)


def prepare(work, *, preread=False):
    if work.parent != Path('/root') or not work.name.startswith('aidoku-portrait-phases-') or work.stat().st_mode & 0o077:
        raise ValueError('Use a new private /root/aidoku-portrait-phases-* lab on test-env')
    driver = reversible((work / 'guest-driver.py').read_text(), DRIVER)
    if preread:
        driver = reversible(driver, (
            ('self.repository.parent / "portrait_phase_report.py"',
             'self.repository.parent / "portrait_preread_report.py"'),
            # Keep both pre-read visits on the default shell path. The full
            # probe with the optional C supervisor did not qualify on PW6.
            ('''            if self.arguments.profile == "pw6":
                supervisor = self.repository.parent / "bin/aidoku-startup-portrait"
                destination = f"{self.guest_root}/app/aidoku-startup-portrait"
                self.put(supervisor, destination, "755")
                self.guest(f"cmp -s - {shlex.quote(destination)}", payload=supervisor.read_bytes())
            attempted_bind = True
''', '            attempted_bind = True\n'),
            ('''            if self.arguments.profile == "pw6":
                self.guest(f"printf 'portrait=native\\n' > {root}/data/startup-options")
            cover_root = self.guest_root + "/data"
''', '            cover_root = self.guest_root + "/data"\n'),
        ))
    runner = reversible((work / 'verify-firmware.sh').read_text(), RUNNER)
    compile(driver, '<generated guest driver>', 'exec')
    write(work / 'source/scripts/verify-launcher-only-qa.py', driver)
    write(work / 'verify-portrait-firmware.sh', runner)
    for name in ('portrait_phase_report.py', 'portrait_preread_report.py') if preread else ('portrait_phase_report.py',):
        with (work / name).open('xb') as stream:
            stream.write((HERE / name).read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('--preread', action='store_true', help='Require the opt-in wrapper and AQ2 pre-read timing streams')
    args = parser.parse_args()
    prepare(args.work.resolve(strict=True), preread=args.preread)
