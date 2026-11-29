#!/usr/bin/env python3
"""Add a bounded, same-ELF outer/detail cohort to the published guest harness."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'prepare_gui_phase_guest.py'))
reversible, write = (BASE[k] for k in ('reversible', 'write'))
ORDER = ('outer', 'detail', 'detail', 'outer')

DRIVER = (
    ('        name = f"{STARTUP_CASE}-with-helper" if helper else STARTUP_CASE\n',
     '        name = f"{STARTUP_CASE}-ctor-{self.ctor_slot:02}-{self.ctor_mode}"\n'),
    ('                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")',
     '                       f"export AIDOKU_HOME={root} AIDOKU_CTOR_TRACE={self.ctor_mode}; "\n'
     '                       f"exec sh {root}/launch.sh --library")'),
    ('            require(trace["process_id"] == gui_pid, "The screenshot and trace did not use the owned GUI")\n',
     '            require(trace["process_id"] == gui_pid and gui_pid not in self.ctor_pids, "The visit did not use a distinct owned GUI")\n'
     '            self.ctor_pids.add(gui_pid)\n'),
    ('            analyzer = runpy.run_path(str(self.repository.parent / "gui_phase_report.py"))\n',
     '            analyzer = runpy.run_path(str(self.repository.parent / "slint_constructor_report.py"))\n'),
    ('                expected_projection=("nonempty", "nonempty"), window_detail=True,\n',
     '                expected_projection=("nonempty", "nonempty"), mode=self.ctor_mode,\n'),
    # The unchanged source's seed-verification block creates a retained data
    # snapshot. Give it a new path in each visit instead of copying it back.
    ('''            if self.mode == "seed":
                seed = f"{root}/initialized-{self.fixture}-{self.locale}"
''', '''            if self.mode == "seed":
                seed = f"{root}/initialized-{self.ctor_slot}-{self.fixture}-{self.locale}"
'''),
    ('                        with (self.output / "portable-library.sqlite3").open("xb") as out:\n',
     '                        with (self.output / f"{name}.portable-library.sqlite3").open("xb") as out:\n'),
    ('            self.results.append(self.run_startup_case(True))\n', f'''            # Preserve the fixed slots even when a clean guest startup fails.
            # Never begin the next launch without independent desktop and data checks.
            self.ctor_pids = set()
            batch_boot = self.guest("cat /proc/sys/kernel/random/boot_id")
            for self.ctor_slot, self.ctor_mode in enumerate({ORDER!r}, 1):
                case = self.run_startup_case(True)
                self.results.append(case)
                require(case.checks.get("launcher_lock_removed") and case.checks.get("desktop_restored"),
                        "Cannot continue after unverified guest cleanup")
                self.guest(f"test ! -e {{root}}/data && test ! -e /tmp/aidoku-launcher.lock")
                require(self.guest("cat /proc/sys/kernel/random/boot_id") == batch_boot, "Guest boot changed mid-cohort")
'''),
    ('        required = 1\n        report = {"environment": self.environment, "binary": str(self.binary), "profile": self.arguments.profile,',
     '        required = 4\n        report = {"environment": self.environment, "binary": str(self.binary), "profile": self.arguments.profile,'),
)


def prepare(work):
    BASE['prepare'](work, True, window_detail=True)
    path = work / 'source/scripts/verify-launcher-only-qa.py'
    driver = reversible(path.read_text(encoding='utf-8'), DRIVER)
    compile(driver, '<generated constructor driver>', 'exec')
    path.write_text(driver, encoding='utf-8')
    for name in ('slint_constructor_report.py',):
        write(work / name, (HERE / name).read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    prepare(parser.parse_args().work.resolve(strict=True))
