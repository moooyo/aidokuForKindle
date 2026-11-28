#!/usr/bin/env python3
"""Run and summarize real read-only sensor discovery in the two disposable guests."""

import argparse
import json
from pathlib import Path
import re
import runpy
from secrets import token_hex
import shlex
import statistics
import subprocess


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
PROFILES = {'scribe': ('aidoku-scribe1-5201', 'guest-ssh-scribe1'), 'pw6': ('aidoku-pw6-5201', 'guest-ssh')}
EMULATOR = Path('/root/aidoku-emulator')
PAIRS = ('ab', 'ba', 'ba', 'ab', 'ab', 'ba', 'ba', 'ab')
ARMS = tuple('ab' + ''.join(PAIRS))  # one excluded warmup per arm
DIRECTORY_ID = re.compile(rb'([0-9]+:[0-9]+:0:700)\n')
STEPS = ('metadata', 'metadata_recheck', 'candidate_open', 'candidate_identity', 'candidate_inspect', 'candidate_drop',
         'fallback_scan', 'fallback_open', 'fallback_missing', 'fallback_open_error', 'fallback_inspect', 'fallback_drop',
         'read_pose', 'selected_drop')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def parse_trial(lines, arm):
    mode, outcome, route, total, cpu = lines[0].removeprefix('sensor-probe-v1 ').split()
    require(lines[0].startswith('sensor-probe-v1 ') and mode == {'a': 'plain', 'b': 'timed'}[arm]
            and outcome in ('absent', 'up', 'down', 'non_pose') and total.isdecimal() and cpu.isdecimal(), 'Bad sensor probe result')
    result = {'outcome': outcome, 'route': route, 'wall_ns': int(total), 'thread_cpu_ns': int(cpu)}
    require(0 < int(total) <= 5_000_000_000 and 0 <= int(cpu) <= int(total) + 1_000_000, 'Invalid whole-call clocks')
    if arm == 'a':
        require(route == 'none' and len(lines) == 1, 'Uninstrumented control unexpectedly has stages')
        return result
    require(len(lines) == len(STEPS) + 1, 'Incomplete discovery phases')
    spans = {}
    for key, line in zip(STEPS, lines[1:], strict=True):
        m = re.fullmatch(r'sensor-span-v1 ([a-z_]+) ([0-9]+) ([0-9]+) ([0-9]+)', line)
        require(m is not None and m[1] == key, 'Reordered or malformed discovery phase')
        count, total_ns, max_ns = map(int, m.groups()[1:])
        require((count == 0 and total_ns == max_ns == 0)
                or (0 < count <= 32 and 0 <= max_ns <= total_ns <= result['wall_ns'] and total_ns <= max_ns * count),
                'Out-of-range discovery span')
        spans[key] = (count, total_ns, max_ns)
    count = lambda key: spans[key][0]
    selected = 0 if outcome == 'absent' else 1
    require(count('metadata') == 1 and count('read_pose') == count('selected_drop') == selected,
            'Incomplete metadata or selected descriptor lifetime')
    if route == 'metadata_selected':
        require(selected == 1 and count('metadata_recheck') == count('candidate_open')
                == count('candidate_identity') == count('candidate_inspect') == 1
                and count('candidate_drop') == 0 and not any(count(k) for k in STEPS if k.startswith('fallback_')),
                'Unexpected descriptor operations on the shortlist route')
    else:
        require(route in {'fallback_metadata', 'fallback_no_candidate', 'fallback_open_check', 'fallback_inspect',
                          'fallback_name_changed', 'fallback_roster_changed'} and count('fallback_scan') == 1
                and count('fallback_open_error') == 0 and count('fallback_open') + count('fallback_missing') == 32
                and count('fallback_open') == count('fallback_inspect') == count('fallback_drop') + selected,
                'Incomplete authoritative fallback or leaked descriptor')
        require(count('metadata_recheck') == int(route == 'fallback_roster_changed'), 'Unexpected metadata recheck')
        require(sum(spans[k][1] for k in ('fallback_open', 'fallback_missing', 'fallback_inspect', 'fallback_drop'))
                <= spans['fallback_scan'][1], 'Fallback intervals cannot overlap')
    result['spans'] = spans
    return result


def summarize(raw):
    require(0 < len(raw) <= 65536 and raw.endswith(b'\n'), 'Invalid sensor cohort envelope')
    rows = raw.decode('ascii').splitlines()
    starts = [i for i, row in enumerate(rows) if row.startswith('sensor-trial-v1 ')]
    require(len(starts) == len(ARMS) and starts[0] == 0, 'Missing or repeated sensor visit')
    bounds = [*starts, len(rows)]
    visits = []
    for slot, (arm, a, b) in enumerate(zip(ARMS, bounds[:-1], bounds[1:], strict=True), 1):
        require(rows[a] == f'sensor-trial-v1 {slot:02} {arm}' and b > a + 1, 'Wrong sensor visit order')
        visits.append(parse_trial(rows[a + 1:b], arm))
    require(len({visit['outcome'] for visit in visits}) == 1, 'The fixture sensor outcome changed')
    trials = visits[2:]
    detailed = [v for i, v in enumerate(trials) if ARMS[i + 2] == 'b']
    require(len({v['route'] for v in detailed}) == 1, 'The fixture discovery route changed')
    pairs = []
    for i, order in enumerate(PAIRS):
        first, second = trials[2 * i:2 * i + 2]
        plain, timed = (first, second) if order == 'ab' else (second, first)
        pairs.append({'order': order, 'plain_wall_ns': plain['wall_ns'], 'timed_wall_ns': timed['wall_ns'],
                      'timed_minus_plain_ns': timed['wall_ns'] - plain['wall_ns']})
    med = statistics.median
    return {
        'outcome': detailed[0]['outcome'], 'route': detailed[0]['route'],
        'excluded_warmups': 2, 'successful_pairs': len(pairs), 'pairs': pairs,
        'median_plain_wall_ns': med([p['plain_wall_ns'] for p in pairs]),
        'median_timed_wall_ns': med([v['wall_ns'] for v in detailed]),
        'median_timed_thread_cpu_ns': med([v['thread_cpu_ns'] for v in detailed]),
        'median_fallback_drop_share': med([v['spans']['fallback_drop'][1] / v['wall_ns'] for v in detailed]),
        'median_all_event_drops_ns': med([sum(v['spans'][k][1] for k in ('candidate_drop', 'fallback_drop', 'selected_drop'))
                                         for v in detailed]),
        'timed_wall_range_ns': [min(v['wall_ns'] for v in detailed), max(v['wall_ns'] for v in detailed)],
        'median_timed_minus_plain_ns': med([p['timed_minus_plain_ns'] for p in pairs]),
        'timed_minus_plain_range_ns': [min(p['timed_minus_plain_ns'] for p in pairs), max(p['timed_minus_plain_ns'] for p in pairs)],
        'phases': {k: {'count_range': [min(v['spans'][k][0] for v in detailed), max(v['spans'][k][0] for v in detailed)],
                       'median_per_visit_sum_ns': med([v['spans'][k][1] for v in detailed]),
                       'maximum_one_call_ns': max(v['spans'][k][2] for v in detailed)} for k in STEPS},
    }


def collect(work, profile, suffix):
    machine, guest = PROFILES[profile]
    path = work / 'target/armv7-unknown-linux-musleabihf/release'
    payload = {name: (path / f'portrait-sensor-{name}').read_bytes() for name in ('control', 'probe')}
    require(all(b[:6] == b'\x7fELF\x01\x01' and b[18:20] == b'\x28\x00' and 0 < len(b) < 4_000_000
                for b in payload.values()), 'Use the two reviewed ARM probe binaries')

    def run(stage, command, data=None, timeout=30):
        result = subprocess.run([str(EMULATOR / guest), command], input=data, capture_output=True, timeout=timeout)
        require(result.returncode == 0, f'Isolated {profile} {stage} failed ({result.returncode}): '
                f'{result.stderr[-512:]!r}; stdout_bytes={len(result.stdout)}')
        return result.stdout

    check = f'''test "$(cat /var/local/aidoku-emulator-id)" = {shlex.quote(machine)} || exit 21;
        grep -qE '(^| )5\\.20\\.1( |$)' /etc/prettyversion.txt || exit 22;
        test ! -e /tmp/aidoku-launcher.lock || exit 23;
        status statusbar | grep -q start/running || exit 24;
        pidof awesome >/dev/null || exit 25;
        test "$(lipc-get-prop -s com.lab126.powerd state)" = active || exit 26;
        awk '$2 == "/tmp" {{ noexec = ("," $4 ",") ~ /,noexec,/ }} END {{ exit noexec }}' /proc/mounts || exit 27;'''
    boot = run('admission', f'set -eu; {check} cat /proc/sys/kernel/random/boot_id')
    require(re.fullmatch(rb'[a-f0-9-]{36}\n', boot) is not None, 'Invalid isolated guest boot identifier')
    same_boot = f'test "$(cat /proc/sys/kernel/random/boot_id)" = {shlex.quote(boot.decode().strip())};'
    # The host chooses a private path. mkdir is exclusive and no cleanup is
    # attempted after a collision. Keep only a numeric same-boot inode receipt.
    d = shlex.quote('/tmp/aidoku-portrait-sensor.' + token_hex(8))
    receipt = run('private directory', f'''set -eu; umask 077; {check} {same_boot}
        mkdir -m 700 {d} || exit 31;
        id=$(stat -c %d:%i:%u:%a {d}) || {{ rmdir {d}; exit 32; }}
        case "$id" in *:0:700) ;; *) rmdir {d}; exit 33 ;; esac
        printf '%s\\n' "$id"''')
    match = DIRECTORY_ID.fullmatch(receipt)
    require(match is not None, 'Invalid numeric private directory receipt')
    identity = match[1].decode('ascii')
    owned = f'{same_boot} test -d {d}; test ! -L {d}; test "$(stat -c %d:%i:%u:%a {d})" = {identity};'
    output = work / f'sensors-{profile}-{suffix}.json'
    try:
        for name, data in payload.items():
            target = f'{d}/{name}'
            run(f'copy {name}', f'set -euC; umask 077; {owned} cat > {target}; chmod 700 {target}', data)
            run(f'compare {name}', f'set -eu; {owned} cmp -s - {target}', data)
        # Distinguish an unavailable timeout or non-executable mount before
        # allocating any trial slot. No real input events are sent.
        run('firmware timeout', f'set -eu; {owned} timeout -s KILL 2 /bin/true')
        trial = [f'set -eu; {check} {owned}']
        for i, arm in enumerate(ARMS, 1):
            name, mode = ('control', 'plain') if arm == 'a' else ('probe', 'timed')
            trial.append(f'printf "sensor-trial-v1 {i:02} {arm}\\n"; timeout -s KILL 5 {d}/{name} {mode};')
        trial.append(f'{check} {owned}')
        raw = run('read-only probes', '\n'.join(trial), timeout=125)
        with (work / 'logs' / f'sensor-{profile}-{suffix}.log').open('xb') as log:
            log.write(raw)
        report = summarize(raw)
    finally:
        run('owned cleanup', f'set -eu; {owned} rm -f {d}/control {d}/probe; rmdir {d}; test ! -e {d}')
    with output.open('x') as out:
        json.dump({'profile': profile, 'guest_firmware': '5.20.1', 'owned_directory_removed': True, **report}, out, indent=2)
        out.write('\n')
    print(f'PASS {profile}: {report["successful_pairs"]} read-only sensor control/probe pairs')


def prepare(work):
    # Keep the existing emulator-only lock, PID/guest identity gates and bounded
    # QMP shutdown. Replace the old app/wake/idle-policy path entirely.
    source = (work / 'verify-firmware.sh').read_text()
    prefix, delimiter, _ = source.partition('ready=no\n')
    require(delimiter and prefix.count('finish_guest() {') == 1
            and prefix.count('flock -n 8 ||') == 1 and prefix.count('"$root/start-guest" "$profile"') == 1
            and prefix.count('cat /var/local/aidoku-emulator-id') == 1
            and prefix.count('"$machine" quit)') == 1 and prefix.count('! -e "$pidfile"') == 1,
            'Unexpected emulator-only lock, identity or shutdown guard')
    saved, start, tail = prefix.partition('    if [ -n "$previous" ]; then\n')
    _, end, finish = tail.partition('    (cd "$root/eink-emulator"')
    require(start and end, 'Unexpected isolated guest cleanup')
    prefix = saved + '''    timeout 15 "$root/$guest" 'test ! -e /tmp/aidoku-launcher.lock && sync' || return 1
''' + end + finish
    prefix = BASE['reversible'](prefix, (('cd "$w/source"\n', 'cd "$w"\n'),
                                          ('previous=\nfinish_guest() {', 'finish_guest() {')))
    tail = r'''ready=no
log_base=$w/logs/guest-$profile-$suffix
for n in $(seq 1 120); do
    if timeout 8 "$root/$guest" 'cat /var/local/aidoku-emulator-id; status statusbar; pidof awesome' >"$log_base-ready.log" 2>&1 &&
        grep -Fxq "$machine" "$log_base-ready.log" && grep -q 'start/running' "$log_base-ready.log"; then
        ready=yes
        break
    fi
    sleep 2
done
[ "$ready" = yes ] || { grep -E '.' "$log_base-ready.log" >&2 || :; exit 1; }
status=0
python3 -IB "$w/tooling/portrait_sensor_guests.py" "$w" "$profile" "$suffix" || status=1
finish_guest || exit 1
exit "$status"
'''
    with (work / 'verify-sensor-firmware.sh').open('x') as out:
        out.write(prefix + tail)


if __name__ == '__main__':
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('work', type=Path)
    ap.add_argument('profile', choices=('prepare', *PROFILES))
    ap.add_argument('suffix', nargs='?', default='initial')
    args = ap.parse_args()
    work = args.work.resolve(strict=True)
    try:
        require(work.parent == Path('/var/tmp') and work.name.startswith('aidoku-portrait-sensor.')
                and not work.stat().st_mode & 0o077 and re.fullmatch(r'[a-z0-9-]{1,48}', args.suffix), 'Not a private sensor lab on test-env')
        if args.profile == 'prepare':
            prepare(work)
        else:
            collect(work, args.profile, args.suffix)
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        ap.error(str(error))
