#!/usr/bin/env python3
"""Decode an app-only software timing receipt, using the existing pixel/birth parser."""

import argparse
import ast
import json
from pathlib import Path
import re
import runpy


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE / 'gui_phase_report.py'))
V = runpy.run_path(str(HERE / 'stock_gui_device.py'))
PRIVATE = runpy.run_path(str(HERE / 'stock_private_inputs.py'))['private_path']
BIND = re.compile(rb'STOCK_GUI_BIND control-01 ([1-9][0-9]{0,9})')
PHASE = b'STOCK_GUI_PHASE '


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def stock_evidence(raw, kind):
    templates = PRIVATE('stock_templates')
    path = templates / 'run-device.py'
    namespace = runpy.run_path(str(path))['evidence'].__globals__
    if kind == 'locator':
        return namespace['evidence'](raw, kind)
    # Reuse the exact sample, geometry, bounded gzip and process-birth checks.
    # Replacing the obsolete launcher-trace join does not invent any marks.
    text = path.read_text()
    function, = (node for node in ast.parse(text).body if isinstance(node, ast.FunctionDef) and node.name == 'evidence')
    original = ast.get_source_segment(text, function)
    modified = V['reversible'](original, (('''    if run_kind == 'measure':
        phases = runpy.run_path(str(ROOT/'phase_records.py'))['attach_phases']
        rows = phases(raw, rows)
''', '    # App-only diagnostics are joined separately.\n'),))
    env = dict(namespace)
    exec(compile(modified, str(path), 'exec'), env)
    return env['evidence'](raw, kind)


def attach_gui(raw, rows, tick_bounds):
    require(raw.endswith(b'\n'), 'truncated_stock_gui_receipt')
    require(not any(line.startswith((b'LAUNCH_', b'GENERATION_', b'STOCK_OBSERVER_BIND', b'STOCK_PROGRAM_IDENTICAL'))
                    for line in raw.splitlines()), 'unexpected_launcher_only_receipt')
    relevant = [line for line in raw.split(b'\n')
                if line.startswith((b'STOCK_SAMPLE', b'STOCK_BIRTH', b'STOCK_GUI'))]
    if not rows:
        require(not relevant, 'unbound_gui_evidence')
        return rows
    require(len(rows) == 1 and len(relevant) == 5 and rows[0]['name'] == 'control-01'
            and relevant[0].startswith(b'STOCK_SAMPLE ') and relevant[1].startswith(b'STOCK_BIRTH ')
            and relevant[3].startswith(PHASE) and relevant[4] == V['RESTORED'].encode('ascii'),
            'missing_or_reordered_stock_gui_boundary')
    match = BIND.fullmatch(relevant[2])
    require(match is not None, 'bad_stock_gui_pid_binding')
    row = rows[0]
    receipt = ('aidoku: startup_library_submitted boottime_us={library_send_us} sequence={sequence}'
               ' marker={marker} layout=large library={library} grid={grid}\n').format(**row).encode('ascii')
    typed = receipt + P['PHASE'] + b' ' + relevant[3][len(PHASE):] + b'\n'
    row['gui_startup'] = P['summarize'](typed, int(match[1]), 'scribe',
        birth_bounds_us=tuple(tick_bounds(row['gui_birth_tick'], row['clock_ticks_per_second'])))
    return rows


def decode(raw, kind):
    rows, fields = stock_evidence(raw, kind)
    tick = runpy.run_path(str(PRIVATE('stock_templates') / 'stage_evidence.py'))['tick_bounds'] if rows else None
    return attach_gui(raw, rows, tick), fields


def closed_summary(attempt, *, gui_only=False):
    require(attempt.parent == HERE and re.fullmatch(r'attempt-[0-9a-f]{16}', attempt.name), 'foreign_stock_gui_attempt')
    report = json.loads((attempt / 'result.json').read_bytes())
    release = json.loads((attempt / 'released.json').read_bytes())
    require(report['source'] == 'f3e5070577e74a29552f772491edac660ec62a53'
            and report['operator'] == V['OPERATOR'] and report['diagnostic'] == V['DIAGNOSTIC']
            and report['complete'] is True and report['sample_count'] == 1 and report['mode'] == 'measure'
            and report['official_program_restored'] is True and report['run_status'] == 0
            and report['closeout'] == 'restored' and report['recovery_required'] is False
            and report['release'] == release and release['state'] == 'released'
            and all(release[k] is True for k in ('owner_and_token_checked', 'native_restored_and_connections_closed',
                                               'lease_directory_absent_after_release')), 'stock_gui_visit_not_released')
    row, = json.loads((attempt / 'clock-records.json').read_bytes())
    # Preserve the framewatch checks on this same visit. These are digital
    # observations, never a click attribution proof or visible loading duration.
    stages = runpy.run_path(str(PRIVATE('stock_templates') / 'stage_evidence.py'))
    old = runpy.run_path(str(stages['PREVIOUS'] / 'analyze-first-screen.py'))
    observer = runpy.run_path(str(old['OBSERVER']))
    shape, _ = observer['frame'](attempt / 'control-01.frame')
    samples, summary = observer['trace'](attempt / 'control-01.trace', shape)
    require(samples[1][1] < row['release_before_us'] <= row['release_after_us'] < row['library_send_us'] < samples[-1][0],
            'stock_framewatch_does_not_cover_visit')
    loading = old['loading_marks'](samples, row['release_before_us'], row['release_after_us'], row['library_send_us'],
        old['SOURCE'] / 'assets/startup', observer['XS'], observer['YS'])
    require(gui_only or loading is not None, 'no_unique_loading_framebuffer_match')
    measured = stages['attribute'](row, loading)
    return {
        'source': report['source'], 'operator': V['OPERATOR'], 'entry': 'Scribe stock Library ordinary card',
        'scope': 'Temporary GUI-only diagnostic bind; no visible-ink or dispatch-attribution measurement',
        'original_program_launcher_helper_restored': True, 'independent_absence_and_lease_release': True,
        'gui_startup': row['gui_startup'], 'observer': summary,
        'loading_framebuffer_qualification_error': None if loading is not None else 'no_unique_loading_framebuffer_match',
        'birth_to_loading_framebuffer_match_bounds_us': measured['stages_us'].get('gui_birth_to_loading_framebuffer_match'),
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('attempt', type=Path)
    parser.add_argument('--gui-only', action='store_true',
                        help='Report bound software spans even if the separate loading-pixel endpoint is unqualified')
    args = parser.parse_args()
    print(json.dumps(closed_summary(args.attempt.resolve(strict=True), gui_only=args.gui_only), indent=2))
