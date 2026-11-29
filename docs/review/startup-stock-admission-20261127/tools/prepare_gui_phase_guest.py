#!/usr/bin/env python3
"""Add phase receipt checks to the existing isolated managed Library smoke test."""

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
            'printf "%s\\n" "$app"'
        )
        return int(reply)

    def wait_dock'''),
    ('            device_log = f"{self.guest_root}/data/logs/launcher.log"\n',
     '            boot = self.guest("cat /proc/sys/kernel/random/boot_id")\n'
     '            device_log = f"{self.guest_root}/data/logs/launcher.log"\n'),
    ('''                       "AIDOKU_LAUNCHER_DIAGNOSTICS AIDOKU_MANAGED_LIBRARY; "
                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")''',
     '''                       "AIDOKU_MANAGED_LIBRARY AIDOKU_STARTUP_PORTRAIT; "
                       "export AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1; "
                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")'''),
    ('                self.require_owned_startup_app()\n                self.wait_dock(frame, 0, process)',
     '                gui_pid = self.require_owned_startup_app()\n                self.wait_dock(frame, 0, process)'),
    ('                    self.require_owned_startup_app()\n                    self.touch("library_nav"',
     '                    require(self.require_owned_startup_app() == gui_pid, "The owned application changed")\n'
     '                    self.touch("library_nav"'),
    # This is the outer QA SSH join, not a firmware or application deadline.
    ('                require(process.wait(timeout=self.arguments.duration_ms / 1000 + 15) == 0,\n',
     '                require(process.wait(timeout=self.arguments.duration_ms / 1000 + 60) == 0,\n'),
    ('            result.checks["only_launcher_trace_opt_in"] = True\n', '''            require(self.guest("cat /proc/sys/kernel/random/boot_id") == boot, "The guest rebooted during the visit")
            require(trace["process_id"] == gui_pid, "The screenshot and trace did not use the owned GUI")
            import runpy
            analyzer = runpy.run_path(str(self.repository.parent / "gui_phase_report.py"))
            first = result.checks["initial_frame"]
            result.checks["gui_phases"] = analyzer["summarize"](
                log_path.read_bytes(), gui_pid, self.arguments.profile,
                initial=(first["frame_sequence"], first["marker"]),
                expected_projection=("nonempty", "nonempty"),
            )
'''),
)
RUNNER = (
    ('pending-notifications.aidoku-generation-$suffix', 'pending-notifications.aidoku-gui-phases-$suffix'),
    # The first property is an action, not a restorable idle setting.
    ('lipc-set-prop -i com.lab126.powerd touchScreenSaverTimeout 1 && lipc-set-prop -i com.lab126.powerd preventScreenSaver 1',
     'lipc-set-prop -i com.lab126.powerd preventScreenSaver 1'),
)


def write(path, data):
    with path.open('xb') as stream:
        stream.write(data)


def direct_helper_wrapper(original):
    start = original.index('case " $* " in\n')
    end = original.index('if [ -f "$LOG_DIR/test-startup-library" ]; then', start)
    anchor = 'NATIVE=$AIDOKU_HOME/app/aidoku.native\n'
    first = original.index(anchor)
    settings = original[first + len(anchor):start]
    dispatch = original[start:end]
    return reversible(original, ((anchor + settings + dispatch, anchor + dispatch + settings),))


def prepare(work, direct_helper=False, *, window_detail=False):
    if work.parent != Path('/root') or not work.name.startswith('aidoku-gui-startup-') or work.stat().st_mode & 0o077:
        raise ValueError('Use a new private /root/aidoku-gui-startup-* lab on test-env')
    edits = DRIVER
    if direct_helper:
        edits += (('self.wrapper = self.repository / "packaging/tests/emulator-wrapper.sh"',
                   'self.wrapper = self.repository.parent / "gui-qa-wrapper.sh"'),)
        wrapper = direct_helper_wrapper((work / 'source/packaging/tests/emulator-wrapper.sh').read_text())
        write(work / 'gui-qa-wrapper.sh', wrapper.encode('utf-8'))
    driver = reversible((work / 'guest-driver.py').read_text(), edits)
    runner = reversible((work / 'verify-firmware.sh').read_text(), RUNNER)
    if window_detail:
        driver = reversible(driver, ((
            '                expected_projection=("nonempty", "nonempty"),\n',
            '                expected_projection=("nonempty", "nonempty"), window_detail=True,\n',
        ),))
        runner = reversible(runner, (('pending-notifications.aidoku-gui-phases-$suffix',
                                      'pending-notifications.aidoku-window-$suffix'),))
    compile(driver, '<generated guest driver>', 'exec')
    write(work / 'source/scripts/verify-launcher-only-qa.py', driver.encode('utf-8'))
    write(work / 'verify-gui-firmware.sh', runner.encode('utf-8'))
    write(work / 'gui_phase_report.py', (HERE / 'gui_phase_report.py').read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('--direct-helper', action='store_true', help='Bypass GUI-only fixture setup for guest helper invocations')
    parser.add_argument('--window-detail', action='store_true', help='Require the guest-only v2 window record')
    args = parser.parse_args()
    prepare(args.work.resolve(strict=True), args.direct_helper, window_detail=args.window_detail)
