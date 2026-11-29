#!/usr/bin/env python3
"""Prepare two same-file managed starts per isolated firmware profile."""

import argparse
from pathlib import Path
import runpy
import zipfile


HERE = Path(__file__).resolve().parent
GUI = runpy.run_path(str(HERE / 'prepare_gui_phase_guest.py'))
PORTRAIT = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
reversible, write = GUI['reversible'], GUI['write']
ORDER = ('first', 'reopen')
APP = 'aidoku/app/aidoku'
QUERY = 'aidoku/app/aidoku-native-query'
LAUNCHER = 'aidoku/launch.sh'
TICK_RATE = r'''
set -efu
rate=$(getconf CLK_TCK 2>/dev/null) || rate=
if [ -z "$rate" ]; then
    case "$(uname -m)" in arm|armv[4-8]*) ;; *) exit 1 ;; esac
    rate=$(od -An -v -t u4 /proc/self/auxv | awk '{for(i=1;i<=NF;i++){if(++n%2)t=$i;else if(t==17 && $i>0){print $i;exit}}}')
fi
[ "$rate" = 100 ]
printf '%s\n' "$rate"
'''

# This query runs after the accepted Library frame. It adds no polling to
# the loading path and does not use a names-only search for an application.
IDENTITY = r'''
row() (
    IFS= read -r s <"/proc/$1/stat" || exit 1
    case "$s" in "$1 ("*) ;; *) exit 1 ;; esac
    set -- ${s##*) }
    [ "$#" -ge 20 ] && [ "$1" != Z ] && [ "$1" != X ] || exit 1
    parent=$2; group=$3; session=$4; shift 19
    printf '%s %s %s %s\n' "$parent" "$group" "$session" "$1"
)
set -efu
lock=/tmp/aidoku-launcher.lock
[ "$(cat /proc/sys/kernel/random/boot_id)" = "$boot" ]
[ "$(cat "$lock/phase")" = active ]
case "$(cat "$lock/generation")" in 1:*) ;; *) exit 1 ;; esac
worker=$(cat "$lock/pid"); app=$(cat "$lock/application-pid")
case "$worker:$app" in :*|*:|*[!0-9:]*) exit 1 ;; esac
a=$(row "$app"); set -- $a; runner=$1; app_tick=$4
r=$(row "$runner"); set -- $r; [ "$1" = "$worker" ]
w=$(row "$worker"); set -- $w; waiter=$1; worker_tick=$4
[ "$2:$3" = "$worker:$worker" ]
l=$(row "$waiter"); set -- $l; waiter_tick=$4
tr '\000' '\n' </proc/"$worker"/cmdline | grep -Fx -- --foreground >/dev/null
tr '\000' '\n' </proc/"$worker"/cmdline | grep -Fx -- "$root/launch.sh" >/dev/null
tr '\000' '\n' </proc/"$waiter"/cmdline | grep -Fx -- --library >/dev/null
tr '\000' '\n' </proc/"$waiter"/cmdline | grep -Fx -- "$root/launch.sh" >/dev/null
exe="$root/app/aidoku.native"
[ "$(readlink "/proc/$app/exe")" = "$exe" ]
identity=$(stat -Lc '%d:%i:%s:%Y:%Z' "$exe")
[ "$(stat -Lc '%d:%i:%s:%Y:%Z' "/proc/$app/exe")" = "$identity" ]
log=$(stat -Lc '%d:%i' "$root/data/logs/launcher.log")
[ "$(stat -Lc '%d:%i' "/proc/$app/fd/2")" = "$log" ]
[ "$(stat -Lc '%d:%i' "/proc/$worker/fd/2")" = "$log" ]
[ "$(row "$app")" = "$a" ] && [ "$(row "$runner")" = "$r" ]
[ "$(row "$worker")" = "$w" ] && [ "$(row "$waiter")" = "$l" ]
[ "$(cat "$lock/pid")" = "$worker" ] && [ "$(cat "$lock/application-pid")" = "$app" ]
[ "$(cat /proc/sys/kernel/random/boot_id)" = "$boot" ]
printf '%s %s %s %s %s %s %s %s %s\n' "$waiter" "$waiter_tick" "$worker" "$worker_tick" "$runner" "$app" "$app_tick" "$identity" "$log"
'''

DRIVER = (
    ('    def require_owned_startup_app(self) -> None:\n', f'''    def coarse_identity(self):
        import runpy
        analyzer = runpy.run_path(str(self.repository.parent / "launcher_coarse_report.py"))
        reply = self.guest(f"root={{shlex.quote(self.guest_root)}}; boot={{shlex.quote(self.coarse_boot)}};\\n" + {IDENTITY!r})
        return analyzer["read_identity"](reply)

    def require_owned_startup_app(self) -> None:
'''),
    ('        name = f"{STARTUP_CASE}-with-helper" if helper else STARTUP_CASE\n',
     '        name = f"{STARTUP_CASE}-coarse-{self.coarse_mode}"\n'),
    ('            self.retrieve(device_log, log_path)\n', '''            require(self.guest(f"stat -Lc '%d:%i' {shlex.quote(device_log)}").decode("ascii").strip() == owned["log_stat"],
                    "The closed worker log differs from the live descriptor")
            self.retrieve(device_log, log_path)
'''),
    ('            if self.mode == "seed":\n                self.guest(f"cat > {root}/data/library.sqlite3", payload=startup_library_fixture(cover_root, self.fixture == "empty", self.locale))\n',
     '            if self.mode == "seed":\n                self.guest(f"cat > {root}/data/library.sqlite3", payload=self.coarse_fixture)\n'),
    ('''                       "AIDOKU_LAUNCHER_DIAGNOSTICS AIDOKU_MANAGED_LIBRARY; "
                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")''',
     '''                       "AIDOKU_MANAGED_LIBRARY AIDOKU_STARTUP_PORTRAIT; "
                       "export AIDOKU_LAUNCHER_DIAGNOSTICS=portrait-phases-v1; "
                       f"export AIDOKU_HOME={root}; exec sh {root}/launch.sh --library")'''),
    ('                self.require_owned_startup_app()\n                self.wait_dock(frame, 0, process)',
     '                self.require_owned_startup_app()\n                owned = self.coarse_identity()\n                self.wait_dock(frame, 0, process)'),
    ('                    self.require_owned_startup_app()\n                    self.touch("library_nav"',
     '                    self.require_owned_startup_app()\n                    require(self.coarse_identity() == owned, "The owned process chain changed")\n                    self.touch("library_nav"'),
    # This is the outer QA join, not an application or portrait deadline.
    ('                require(process.wait(timeout=self.arguments.duration_ms / 1000 + 15) == 0,\n',
     '                require(process.wait(timeout=self.arguments.duration_ms / 1000 + 60) == 0,\n'),
    ('            result.checks["only_launcher_trace_opt_in"] = True\n', '''            import runpy
            analyzer = runpy.run_path(str(self.repository.parent / "launcher_coarse_report.py"))
            require(owned["elf_stat"] == self.coarse_elf, "The guest ELF file changed after staging")
            require(not self.coarse_pids.intersection(owned[k] for k in ("waiter", "worker", "runner", "gui")),
                    "A previous visit's process identity was reused")
            self.coarse_pids.update(owned[k] for k in ("waiter", "worker", "runner", "gui"))
            result.checks["launcher_coarse"] = analyzer["summarize"](
                log_path.read_bytes(), owned, trace, result.checks, self.arguments.profile, self.coarse_tick_rate,
            )
            result.checks["same_staged_elf_and_fresh_processes"] = True
            result.checks["private_coarse_identity"] = owned
'''),
    # Verify the completed fixture in place without retaining a seed or
    # copying its modified database back for the next launch.
    ('''            if self.mode == "seed":
                seed = f"{root}/initialized-{self.fixture}-{self.locale}"
                self.guest(f"set -eu; test ! -e /tmp/aidoku-launcher.lock; "
                           f"test ! -e {root}/data/library.sqlite3-journal; "
                           f"mkdir {seed}; cp -a {root}/data/. {seed}/; rm -rf {seed}/logs; "
                           f"test -f {seed}/cache/shared-v1/index.sqlite3")
                data = self.guest(f"cat {seed}/library.sqlite3")
''', '''            if self.mode == "seed":
                self.guest(f"set -eu; test ! -e /tmp/aidoku-launcher.lock; "
                           f"test ! -e {root}/data/library.sqlite3-journal; "
                           f"test -f {root}/data/cache/shared-v1/index.sqlite3")
                data = self.guest(f"cat {root}/data/library.sqlite3")
'''),
    ('''                                "Physical fixture contains guest-specific cover paths")
                        with (self.output / "portable-library.sqlite3").open("xb") as out:
                            out.write(data)
''', '''                                "The synthetic Scribe fixture unexpectedly contains cover paths")
'''),
    ('            self.results.append(self.run_startup_case(True))\n', f'''            self.coarse_boot = self.guest("cat /proc/sys/kernel/random/boot_id").decode("ascii").strip()
            self.coarse_tick_rate = int(self.guest({TICK_RATE!r}))
            self.coarse_elf = self.guest(f"stat -Lc '%d:%i:%s:%Y:%Z' {{root}}/app/aidoku.native").decode("ascii").strip()
            self.coarse_fixture = startup_library_fixture(self.guest_root + "/data", False, self.locale)
            self.coarse_pids = set()
            for self.coarse_mode in {ORDER!r}:
                case = self.run_startup_case(True)
                self.results.append(case)
                require(case.checks.get("launcher_lock_removed") and case.checks.get("desktop_restored"),
                        "Do not reopen without checked closeout")
                self.guest(f"test ! -e {{root}}/data && test ! -e /tmp/aidoku-launcher.lock")
                require(self.guest("cat /proc/sys/kernel/random/boot_id").decode("ascii").strip() == self.coarse_boot,
                        "The guest boot changed during the pair")
                require(self.guest(f"stat -Lc '%d:%i:%s:%Y:%Z' {{root}}/app/aidoku.native").decode("ascii").strip() == self.coarse_elf,
                        "The guest ELF file changed during the pair")
'''),
    ('        required = 1\n        report =', f'        required = {len(ORDER)}\n        report ='),
    ('and error is None and cleaned else 1', 'and error is None and cleaned and restored else 1'),
    ('self.wrapper = self.repository / "packaging/tests/emulator-wrapper.sh"',
     'self.wrapper = self.repository.parent / "coarse-qa-wrapper.sh"'),
)


def prepare(work, bundle):
    if work.parent != Path('/root') or not work.name.startswith('aidoku-launcher-coarse-') or work.stat().st_mode & 0o077:
        raise ValueError('Use a new private /root/aidoku-launcher-coarse-* lab on test-env')
    source = work / 'source'
    with zipfile.ZipFile(bundle) as published:
        pristine = (source / PORTRAIT['LAUNCHER']).read_bytes()
        if pristine != published.read(LAUNCHER):
            raise ValueError('The source launcher differs from the published control')
        query = published.read(QUERY)
    driver = reversible((work / 'guest-driver.py').read_text(encoding='utf-8'), DRIVER)
    wrapper = GUI['direct_helper_wrapper']((source / 'packaging/tests/emulator-wrapper.sh').read_text(encoding='utf-8'))
    runner = reversible((work / 'verify-firmware.sh').read_text(encoding='utf-8'), GUI['RUNNER'])
    runner = reversible(runner, (('aidoku-gui-phases-$suffix', 'aidoku-launcher-coarse-$suffix'),))
    compile(driver, '<generated coarse cohort driver>', 'exec')
    overlay = work / 'overlay'
    PORTRAIT['generate'](source, overlay)
    write(work / 'diagnostic-launch.sh', (overlay / PORTRAIT['LAUNCHER']).read_bytes())
    write(work / 'coarse-qa-wrapper.sh', wrapper.encode('utf-8'))
    write(work / 'verify-launcher-coarse.sh', runner.encode('utf-8'))
    write(source / 'scripts/verify-launcher-only-qa.py', driver.encode('utf-8'))
    write(work / 'bin/aidoku-native-query', query)
    for name in ('portrait_phase_report.py', 'launcher_coarse_report.py'):
        write(work / name, (HERE / name).read_bytes())


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    parser.add_argument('bundle', type=Path)
    args = parser.parse_args()
    prepare(args.work.resolve(strict=True), args.bundle.resolve(strict=True))
