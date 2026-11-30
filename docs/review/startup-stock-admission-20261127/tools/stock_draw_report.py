#!/usr/bin/env python3
"""Join a returned stock Scribe visit to one accepted Library frame's costs."""

import argparse
import json
from pathlib import Path
import re
import runpy


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE/'first_library_draw_report.py'))
GUI = runpy.run_path(str(HERE/'stock_gui_report.py'))
require = P['require']
DIAGNOSTIC = 'first-library-draw-v1'
OPERATOR = 'stock-admission-draw-v1'
RESTORED = 'STOCK_DRAW_PROGRAM_RESTORED'
BIND = re.compile(rb'STOCK_DRAW_BIND control-01 ([1-9][0-9]{0,9}) ([1-9][0-9]{0,9})')
LOG = b'STOCK_DRAW_LOG '


def export_awk():
    """Export only the canonical bounded draw records, not the launcher log."""
    return r'''
function typed(keys, allowed, n, k, i, pre, val, line) {
    n=split(keys,k," "); line=$1 " " $2
    if (NF!=2+n) return 0
    for(i=1;i<=n;i++) {
        pre=k[i] "="
        if(index($(i+2),pre)!=1) return 0
        val=substr($(i+2),length(pre)+1)
        if (k[i]=="format") { if (val!~/^(gray8|rgb8)$/) return 0 }
        else if (!(val=="none" && index(" " allowed " "," " k[i] " ")) &&
                 (val!~/^(0|[1-9][0-9]*)$/ || length(val)>15)) return 0
        line=line " " pre val
    }
    return line==$0
}
function keep(slot, ok) {
    if (!ok || ++n!=slot || length($0)>1024) { bad=1; exit 1 }
    rows[n]=$0
}
/^aidoku: Launcher worker started/ { keep(1,$0=="aidoku: Launcher worker started (pid=" worker ").") }
/^aidoku: startup_library_submitted/ {
    keep(2,$0=="aidoku: startup_library_submitted boottime_us=" stamp " sequence=" sequence " marker=" marker " layout=large library=" shelf " grid=" grid)
}
/^aidoku: startup_stage_diag/ { keep(3,typed("main_us initial_us submitted_us","")) }
/^aidoku: startup_transition/ { keep(4,typed("@TRANSITION@","")) }
/^aidoku: startup_draw_cpu/ { keep(5,typed("@DRAW@","thread_us minflt majflt nvcsw nivcsw") && $12=="width=1860" && $13=="height=2480") }
/^aidoku: Launcher worker exited/ { keep(6,$0=="aidoku: Launcher worker exited with status 0.") }
END { if (bad || n!=6) exit 1; for(i=1;i<=n;i++) print "STOCK_DRAW_LOG " rows[i] }
'''.replace('@TRANSITION@', ' '.join((*P['FRAME'], *P['STAMPS'], *P['COSTS']))).replace(
        '@DRAW@', ' '.join((*P['FRAME'], 'wall_us', 'thread_us', *P['COUNTERS'], 'width', 'height', 'format')))


def attach(raw, rows, kind):
    lines = raw.split(b'\n')
    require(raw.endswith(b'\n') and not any(l.startswith((b'LAUNCH_', b'GENERATION_', b'STOCK_GUI_', b'STOCK_PRELOAD_',
            b'STOCK_PROGRAM_IDENTICAL', b'STOCK_OBSERVER_BIND')) for l in lines), 'unexpected_stock_draw_wire')
    evidence = [l for l in lines if l.startswith((b'STOCK_SAMPLE', b'STOCK_BIRTH', b'STOCK_DRAW'))]
    if kind == 'locator':
        require(not rows and not evidence, 'locator_contains_draw_records')
        return rows
    require(kind == 'measure' and len(rows) == 1 and len(evidence) == 10
            and evidence[0].startswith(b'STOCK_SAMPLE control-01 ') and evidence[1].startswith(b'STOCK_BIRTH control-01 ')
            and all(line.startswith(LOG) for line in evidence[3:9]) and evidence[-1] == RESTORED.encode('ascii'),
            'missing_or_reordered_stock_draw_records')
    match = BIND.fullmatch(evidence[2])
    require(match is not None, 'invalid_stock_draw_binding')
    worker, gui = map(int, match.groups())
    require(1 < worker < 2**31 and 1 < gui < 2**31 and worker != gui, 'invalid_stock_draw_processes')
    row = rows[0]
    log = b'\n'.join(line[len(LOG):] for line in evidence[3:9]) + b'\n'
    sample = P['summarize'](log, worker, projection=(row['library'], row['grid']))
    end = row['library_send_us']
    main = end - sample['timing']['rust_main_to_library_send_us']
    require(sample['private_frame'] == (row['sequence'], row['marker'], end), 'mismatched_stock_library_receipt')
    rate = row['clock_ticks_per_second']
    birth_low = row['gui_birth_tick'] * 1_000_000 // rate
    birth_high = ((row['gui_birth_tick']+1)*1_000_000+rate-1)//rate
    require(birth_low <= main, 'draw_log_precedes_gui_birth')
    timing = sample['timing']
    timing['gui_birth_to_library_send_us'] = [max(0, end-birth_high-1), end-birth_low+1]
    timing['release_to_library_send_us'] = [max(0, end-row['release_after_us']-1), end-row['release_before_us']+1]
    row['first_library_draw'] = timing
    return rows


def decode(raw, kind):
    rows, fields = GUI['stock_evidence'](raw, kind)
    return attach(raw, rows, kind), fields


def closed_summary(attempt, *, grid):
    prep = runpy.run_path(str(HERE/'prepare_stock_generation.py'))
    require(attempt.parent == HERE and prep['LABEL'].fullmatch(attempt.name), 'foreign_stock_draw_attempt')
    read = lambda name: json.loads(prep['plain'](attempt/name, 65536))
    report, release = read('result.json'), read('released.json')
    require(report['source'] == prep['SOURCE'] and report['operator'] == OPERATOR and report['diagnostic'] == DIAGNOSTIC
            and report['mode'] == 'measure' and report['run_status'] == 0 and report['complete'] is True
            and report['sample_count'] == 1 and report['official_program_restored'] is True
            and report['temporary_program_mount_permitted'] is True and report['installation_write_requested'] is False
            and report['closeout'] == 'restored' and report['recovery_required'] is False and report['release'] == release
            and release['state'] == 'released' and all(release[k] is True for k in prep['RELEASE_PROOFS']),
            'stock_draw_visit_not_independently_released')
    row, = read('clock-records.json')
    observer = runpy.run_path(str(HERE/'observer.py'))
    full, _ = observer['frame'](attempt/'control-01.frame')
    scans, diagnostics = observer['trace'](attempt/'control-01.trace', full)
    require(grid in ('empty', 'nonempty') and row['grid'] == grid and
            scans[1][1] < row['release_before_us'] <= row['release_after_us'] <= row['library_send_us']
            < scans[-1][0] <= scans[-1][1] <= full[4], 'unbound_stock_draw_picture')
    return {'source': report['source'], 'operator': OPERATOR, 'diagnostic': DIAGNOSTIC, 'profile': 'scribe',
            'entry': 'Scribe native Library ordinary card', 'independently_released': True,
            'published_program_restored': True, 'reviewed_grid': grid, 'software_samples': 1,
            'release_bracket_width_us': row['release_after_us']-row['release_before_us']+1,
            'visible_ink_measured': False, 'paired_comparison': False, 'observer': diagnostics,
            'timing': row['first_library_draw']}


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('attempt', type=Path)
    cli.add_argument('--reviewed-grid', required=True, choices=('empty', 'nonempty'),
                     help='Confirm the checked full frame shows the Library content and selected Library tab')
    args = cli.parse_args()
    print(json.dumps(closed_summary(args.attempt.resolve(strict=True), grid=args.reviewed_grid), indent=2))
