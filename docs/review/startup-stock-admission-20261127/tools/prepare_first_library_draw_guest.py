#!/usr/bin/env python3
"""Prepare one isolated Scribe Library draw check. No physical operator is generated."""

import argparse
from pathlib import Path
import runpy
import stat
import subprocess
import zipfile


HERE = Path(__file__).resolve().parent
GUI = runpy.run_path(str(HERE/'prepare_gui_phase_guest.py'))
COARSE = runpy.run_path(str(HERE/'prepare_launcher_coarse_guest.py'))
reversible, write = GUI['reversible'], GUI['write']


def driver(source):
    start = source.index('            if self.mode == "seed":\n                seed =', source.index('            result.checks = startup_evidence'))
    stop = source.index('            result.checks["trial"]', start)
    prepare = source.index('        attempted_bind = False\n', source.index('    def run_startup_library('))
    verify = source.index('                self.guest(f"test ! -e /tmp/aidoku-launcher.lock && rm -rf', prepare)
    literal_identity = repr(COARSE['IDENTITY'])
    return reversible(source, (
        ('        self.trace_launcher = self.repository.parent / "diagnostic-launch.sh"\n'
         '        self.launcher_mount_script = self.repository.parent / "guest-mount.sh"\n',
         '        self.draw_lab = self.repository.parent\n'),
        ('        self.wrapper = self.repository / "packaging/tests/emulator-wrapper.sh"',
         '        self.wrapper = self.draw_lab / "draw-qa-wrapper.sh"'),
        ('    def require_owned_startup_app(self) -> None:\n', f'''    def draw_identity(self, boot: str):
        import runpy
        analyzer = runpy.run_path(str(self.draw_lab / "launcher_coarse_report.py"))
        reply = self.guest(f"root={{shlex.quote(self.guest_root)}}; boot={{shlex.quote(boot)}};\\n" + {literal_identity})
        return analyzer["read_identity"](reply)

    def require_owned_startup_app(self) -> None:
'''),
        ('            device_log = f"{self.guest_root}/data/logs/launcher.log"\n',
         '            boot = self.guest("cat /proc/sys/kernel/random/boot_id").decode("ascii").strip()\n'
         '            device_log = f"{self.guest_root}/data/logs/launcher.log"\n'),
        ('library=nonempty grid=nonempty$"\n', 'library=empty grid=empty$"\n'),
        ('"AIDOKU_LAUNCHER_DIAGNOSTICS AIDOKU_MANAGED_LIBRARY; "\n',
         '"AIDOKU_MANAGED_LIBRARY AIDOKU_STARTUP_PORTRAIT; "\n'
         '                       "export AIDOKU_LAUNCHER_DIAGNOSTICS=launcher-v1; "\n'),
        ('                self.require_owned_startup_app()\n                self.wait_dock(frame, 0, process)',
         '                self.require_owned_startup_app()\n                owned = self.draw_identity(boot)\n'
         '                require(owned["elf_stat"] == self.draw_elf, "The verified ELF identity changed")\n'
         '                self.wait_dock(frame, 0, process)'),
        ('                    self.require_owned_startup_app()\n                    self.touch("library_nav"',
         '                    require(self.draw_identity(boot) == owned, "The owned process chain changed")\n'
         '                    self.touch("library_nav"'),
        ('            self.retrieve(device_log, log_path)\n',
         '            require(self.guest("cat /proc/sys/kernel/random/boot_id").decode("ascii").strip() == boot, "Guest boot changed")\n'
         '            require(self.guest(f"stat -Lc \'%d:%i\' {shlex.quote(device_log)}").decode("ascii").strip() == owned["log_stat"], "Launcher log changed")\n'
         '            self.retrieve(device_log, log_path)\n'),
        ('            result.checks["only_launcher_trace_opt_in"] = True\n',
         '''            import runpy
            analyzer = runpy.run_path(str(self.draw_lab / "first_library_draw_report.py"))
            bound = analyzer["summarize"](log_path.read_bytes(), owned["worker"])
            result.checks["first_library_draw"] = analyzer["check_guest_frame"](bound, trace, owned["gui"])
            result.checks["private_draw_identity"] = owned
'''),
        (source[start:stop], '''            self.guest(f"set -eu; test ! -e /tmp/aidoku-launcher.lock; "
                       f"test ! -e {root}/data/library.sqlite3-journal; "
                       f"test -f {root}/data/cache/shared-v1/index.sqlite3")
            with closing(sqlite3.connect(":memory:")) as check:
                check.deserialize(self.guest(f"cat {root}/data/library.sqlite3"))
                require(check.execute("PRAGMA quick_check").fetchall() == [("ok",)]
                        and check.execute("PRAGMA user_version").fetchone() == (1,)
                        and check.execute("SELECT count(*) FROM books").fetchone() == (0,),
                        "The empty guest Library fixture was not initialized")
'''),
        (source[prepare:verify], '''        error = None
        original = None
        try:
            self.guest(f"mkdir {root}/app")
            require(self.arguments.native_query is not None, "The published query helper is required")
            files = [(self.binary, "app/aidoku.native"), (self.wrapper, "app/aidoku"), (self.launcher, "launch.sh"),
                     (self.arguments.native_query, "app/aidoku-native-query")]
            for source, target in files:
                destination = shlex.quote(f"{self.guest_root}/{target}")
                self.put(source, f"{self.guest_root}/{target}", "755")
                self.guest(f"cmp -s - {destination}", payload=source.read_bytes(), timeout=120)
            original = self.guest(f"stat -Lc '%d:%i:%s:%Y:%Z' {root}/launch.sh")
            self.draw_elf = self.guest(f"stat -Lc '%d:%i:%s:%Y:%Z' {root}/app/aidoku.native").decode("ascii").strip()
            self.fixture, self.mode, self.pass_type, self.study, self.locale = "empty", "seed", "input", "draw", "zh-CN"
            self.results.append(self.run_startup_case(True))
        except Exception as failure:
            error = str(failure)
        finally:
            try:
                if original is not None:
                    require(self.guest(f"stat -Lc '%d:%i:%s:%Y:%Z' {root}/launch.sh") == original,
                            "The unmounted launcher identity changed")
                    self.guest(f"cmp -s - {root}/launch.sh", payload=self.launcher.read_bytes())
                    restored = True
'''),
        ('"guest_launcher_restored": restored', '"guest_launcher_unchanged": restored'),
        ('and error is None and cleaned else 1', 'and error is None and cleaned and restored else 1'),
    ))


def scribe_runner(template, label):
    runner = reversible(template, GUI['RUNNER'])
    runner = reversible(runner, (
        ('''profile=${1:?Pass scribe or pw6}
suffix=${2:-initial}
case "$profile" in
    scribe) machine=aidoku-scribe1-5201; guest=guest-ssh-scribe1 ;;
    pw6) machine=aidoku-pw6-5201; guest=guest-ssh ;;
    *) exit 2 ;;
esac
''', '''profile=${1:?Pass scribe}
suffix=${2:-initial}
[ "$profile" = scribe ] || exit 2
machine=aidoku-scribe1-5201; guest=guest-ssh-scribe1
'''),
        ('aidoku-gui-phases-$suffix', label+'-$suffix'),
    ))
    subprocess.run(['sh', '-n'], input=runner.encode('utf-8'), check=True)
    return runner


def prepare(work, bundle):
    if (work.parent != Path('/root') or not work.name.startswith('aidoku-first-library-draw.')
            or work.stat().st_mode & 0o077):
        raise ValueError('Use a new private Scribe draw lab on test-env')
    source = work/'source'
    with zipfile.ZipFile(bundle) as published:
        if (source/'packaging/kindle/launch.sh').read_bytes() != published.read(COARSE['LAUNCHER']):
            raise ValueError('The unmodified launcher differs from the release')
        query = published.read(COARSE['QUERY'])
    text = driver((work/'support/guest-driver.py').read_text(encoding='utf-8'))
    compile(text, '<generated isolated first Library draw driver>', 'exec')
    runner = scribe_runner((work/'support/verify-firmware.sh').read_text(encoding='utf-8'), 'aidoku-first-library-draw')
    wrapper = GUI['direct_helper_wrapper']((source/'packaging/tests/emulator-wrapper.sh').read_text())
    write(source/'scripts/verify-launcher-only-qa.py', text.encode('utf-8'))
    write(work/'verify-draw-firmware.sh', runner.encode('utf-8'))
    write(work/'draw-qa-wrapper.sh', wrapper.encode('utf-8'))
    write(work/'bin/aidoku-native-query', query)
    (work/'bin/aidoku-native-query').chmod(stat.S_IRWXU)
    for leaf in ('first_library_draw_report.py', 'launcher_coarse_report.py', 'portrait_phase_report.py'):
        write(work/leaf, (HERE/leaf).read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('release', type=Path)
    args = parser.parse_args()
    prepare(*(getattr(args, key).resolve(strict=True) for key in ('work', 'release')))
