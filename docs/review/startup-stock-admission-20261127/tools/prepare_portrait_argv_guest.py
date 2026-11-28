#!/usr/bin/env python3
"""Prepare paired default-shell visits using the existing disposable firmware runner."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
ADAPTER = runpy.run_path(str(HERE / 'prepare_portrait_guest.py'))
BASE = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
AB = runpy.run_path(str(HERE / 'portrait_argv_report.py'))

DRIVER = (
    ('    def run_startup_case(self, helper: bool) -> Result:\n'
     '        name = f"{STARTUP_CASE}-with-helper" if helper else STARTUP_CASE\n',
     '    def run_startup_case(self, helper: bool, slot: int, arm: str) -> Result:\n'
     '        name = f"{STARTUP_CASE}-{slot:02d}-{arm}"\n'),
    ('"export AIDOKU_LAUNCHER_DIAGNOSTICS=portrait-phases-v1; "\n',
     '"export AIDOKU_LAUNCHER_DIAGNOSTICS=portrait-phases-v1; "\n'
     '                       f"export AIDOKU_PORTRAIT_ARGV={\'fast\' if arm == \'b\' else \'full\'}; "\n'),
    ('            analyzer = runpy.run_path(str(self.repository.parent / "portrait_phase_report.py"))\n'
     '            result.checks["portrait_phases"] = analyzer["summarize"](log_path.read_bytes(), worker)\n',
     '            analyzer = runpy.run_path(str(self.repository.parent / "portrait_argv_report.py"))\n'
     '            result.checks["portrait_argv"] = analyzer["sample"](log_path.read_bytes(), worker, arm)\n'),
    ('''            if self.arguments.profile == "pw6":
                self.guest(f"printf 'portrait=native\\n' > {root}/data/startup-options")
            cover_root = self.guest_root + "/data"
''', '            cover_root = self.guest_root + "/data"\n'),
    ('''            if self.arguments.profile == "pw6":
                supervisor = self.repository.parent / "bin/aidoku-startup-portrait"
                destination = f"{self.guest_root}/app/aidoku-startup-portrait"
                self.put(supervisor, destination, "755")
                self.guest(f"cmp -s - {shlex.quote(destination)}", payload=supervisor.read_bytes())
            attempted_bind = True
''', '            attempted_bind = True\n'),
    ('''            self.results.append(self.run_startup_case(True))
''', '''            for slot, arm in enumerate(__SCHEDULE__, 1):
                self.results.append(self.run_startup_case(True, slot, arm))
                checks = self.results[-1].checks
                require(checks.get("launcher_lock_removed") and checks.get("desktop_restored"),
                        "Do not start a later arm without independently checked closeout")
'''.replace('__SCHEDULE__', repr(AB['SCHEDULE']))),
    ('            if self.mode == "seed":\n                seed = f"{root}/initialized-{self.fixture}-{self.locale}"\n',
     '            if self.mode == "seed" and slot == 1:\n                seed = f"{root}/initialized-{self.fixture}-{self.locale}"\n'),
    ('        required = 1\n        report =', f'        required = {len(AB["SCHEDULE"])}\n        report ='),
    ('and error is None and cleaned else 1', 'and error is None and cleaned and restored else 1'),
)


def prepare(work):
    require = AB['require']
    require(work.parent == Path('/root') and work.name.startswith('aidoku-portrait-phases-argv.')
            and not work.stat().st_mode & 0o077, 'Use a new private argv experiment lab on test-env')
    driver = BASE['reversible']((work / 'guest-driver.py').read_text(), ADAPTER['DRIVER'])
    driver = BASE['reversible'](driver, DRIVER)
    runner = BASE['reversible']((work / 'verify-firmware.sh').read_text(), ADAPTER['RUNNER'])
    runner = BASE['reversible'](runner, (('aidoku-portrait-$suffix', 'aidoku-portrait-argv-$suffix'),))
    compile(driver, '<generated paired guest driver>', 'exec')
    ADAPTER['write'](work / 'source/scripts/verify-launcher-only-qa.py', driver)
    ADAPTER['write'](work / 'verify-portrait-argv.sh', runner)
    for name in ('portrait_phase_report.py', 'portrait_argv_report.py'):
        with (work / name).open('xb') as output:
            output.write((HERE / name).read_bytes())


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('work', type=Path)
    prepare(ap.parse_args().work.resolve(strict=True))
