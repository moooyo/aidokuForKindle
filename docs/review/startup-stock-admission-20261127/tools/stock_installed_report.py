#!/usr/bin/env python3
"""Read one restored installed-card visit; separate sampled pixels from SEND."""

import argparse
import base64
import gzip
import io
import json
from pathlib import Path
import re
import runpy


HERE = Path(__file__).resolve().parent
OBS = runpy.run_path(str(HERE/'observer.py'))
RECEIPT = re.compile(rb'STOCK_INSTALLED control-01 ((?:[1-9][0-9]{0,14} ){5}[1-9][0-9]{0,14})')
SUBMISSION = re.compile(rb'STOCK_INSTALLED_SUBMIT control-01 ([1-9][0-9]{0,14}) ([1-9][0-9]{0,14}) '
                        rb'([1-9][0-9]{0,9}) (empty|nonempty) (empty|nonempty)')
CAP = {'stock': 4_613_000, 'library': 4_613_000, 'trace': 800_000}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def read_file(lines, kind, slot):
    prefix = f'STOCK_FILE {kind} {slot} '.encode('ascii')
    require(next(lines, None) == prefix + b'BEGIN', 'missing_observation_begin')
    parts = []
    for line in lines:
        if line == prefix + b'END':
            break
        require(re.fullmatch(rb'[A-Za-z0-9+/=]{1,128}', line), 'invalid_observation_encoding')
        parts.append(line)
    else:
        raise ValueError('missing_observation_end')
    packed = base64.b64decode(b''.join(parts), validate=True)
    require(0 < len(packed) <= 1_500_000, 'compressed_observation_size')
    try:
        with gzip.GzipFile(fileobj=io.BytesIO(packed)) as stream:
            data = stream.read(CAP[kind] + 1)
    except (EOFError, OSError) as exc:
        raise ValueError('invalid_observation_gzip') from exc
    require(0 < len(data) <= CAP[kind], 'uncompressed_observation_size')
    info, body = OBS['header'](data, b'AFW2' if kind == 'trace' else b'AFR2', 8 if kind == 'trace' else 6)
    OBS['geometry'](*info[:3])
    if kind != 'trace':
        require(info[3] in range(0, info[2], OBS['HEIGHT']) and 0 < info[4] <= info[5]
                and len(body) == OBS['FRAME_BYTES'], 'invalid_full_frame')
    return data


def decode(raw, kind):
    require(raw.endswith(b'\n') and len(raw) <= 7*1024**2, 'invalid_installed_evidence_size')
    lines = iter(raw.split(b'\n')[:-1])
    rows = []
    if kind == 'locator':
        fields = {('stock', 'locator'): read_file(lines, 'stock', 'locator')}
    else:
        require(kind == 'measure', 'wrong_installed_evidence_mode')
        match = RECEIPT.fullmatch(next(lines, b''))
        require(match is not None, 'missing_installed_visit')
        low, high, rate, waiter, worker, gui = map(int, match[1].split())
        require(50_000 <= high - low <= 100_000 and 1 <= rate <= 1_000_000 and waiter <= worker <= gui
                and ticks(worker, rate)[1] > low, 'invalid_installed_visit_clock')
        row = dict(release_before_us=low, release_after_us=high, clock_ticks_per_second=rate,
                   waiter_birth_tick=waiter, worker_birth_tick=worker, gui_birth_tick=gui, submission=None)
        line = next(lines, b'')
        if line != b'STOCK_INSTALLED_SUBMIT control-01 not_logged':
            submit = SUBMISSION.fullmatch(line)
            require(submit is not None, 'invalid_installed_submission')
            stamp, seq, marker = map(int, submit.groups()[:3])
            library, grid = (token.decode('ascii') for token in submit.groups()[3:])
            require(high <= stamp <= low + 30_000_000 and stamp >= ticks(gui, rate)[0] and marker <= 4294967295
                    and not (library == 'empty' and grid != 'empty'), 'invalid_installed_submission_clock_or_projection')
            row['submission'] = dict(boottime_us=stamp, sequence=seq, marker=marker, library=library, grid=grid)
        rows.append(row)
        fields = {(leaf, 'control-01'): read_file(lines, leaf, 'control-01') for leaf in ('trace', 'library')}
        require(next(lines, None) == b'STOCK_PROGRAM_IDENTICAL', 'missing_published_bytes_proof')
    require(re.fullmatch(rb'AB_RESTORED '+kind.encode('ascii')+rb' [0-9a-f]{16}', next(lines, b''))
            and next(lines, None) is None, 'invalid_installed_evidence_tail')
    return rows, fields


def ticks(value, rate):
    return value * 1_000_000 // rate, ((value + 1) * 1_000_000 + rate - 1) // rate


def interval(a, b):
    # Do not silently clamp overlapping clocks or infer dispatch attribution.
    return [b[0] - a[1], b[1] - a[0]]


def checked_pixels(rows, pixels, regions, turn, low, high):
    require(turn in (0, 180) and len(regions) >= 2, 'independent_library_regions_required')
    masks = [OBS['indexes'](region, turn == 180) for region in regions]
    require(sum(len(mask) for mask in masks) == len(set().union(*masks)), 'overlapping_library_regions')
    target = OBS['sample'](pixels)
    before = [scan for scan in rows if scan[1] < low]
    require(len(before) >= 2 and rows[-1][0] > high, 'observer_does_not_cover_release')
    for mask in masks:
        for stock in (before[0][2], before[-1][2]):
            OBS['require_contrast'](bytes(target[i] for i in mask), bytes(stock[i] for i in mask))
    hits = [all(pixels[i] == target[i] for mask in masks for i in mask) for _, _, pixels in rows]
    left, right = OBS['edge'](rows, hits, low, high)
    return [max(0, round(left * 1000)-1), round(right * 1000)+1]


def analyze(attempt, *, turn, regions, grid):
    prepare = runpy.run_path(str(HERE/'prepare_stock_generation.py'))
    require(attempt.parent == HERE and prepare['LABEL'].fullmatch(attempt.name), 'foreign_installed_attempt')
    read = lambda name: json.loads(prepare['plain'](attempt/name, 65536))
    report, release = read('result.json'), read('released.json')
    require(report['source'] == prepare['SOURCE'] and report['operator'] == prepare['OPERATOR']
            and report['diagnostic'] == prepare['DIAGNOSTIC'] and report['mode'] == 'measure' and report['run_status'] == 0
            and report['complete'] is True and report['sample_count'] == 1 and report['published_program_identical'] is True
            and report['temporary_mount_permitted'] is False and report['installation_write_requested'] is False
            and report['closeout'] == 'restored' and report['recovery_required'] is False and report['release'] == release
            and release['state'] == 'released' and all(release[k] is True for k in prepare['RELEASE_PROOFS']),
            'installed_visit_not_independently_released')
    row, = read('clock-records.json')
    full, pixels = OBS['frame'](attempt/'control-01.frame')
    low, high = (row[k] for k in ('release_before_us', 'release_after_us'))
    submission = row['submission']
    waiter, worker, gui = (ticks(row[f'{name}_birth_tick'], row['clock_ticks_per_second'])
                           for name in ('waiter', 'worker', 'gui'))
    require(grid in ('empty', 'nonempty') and full[4] >= max(high, gui[0]) and full[5] - low <= 45_000_000,
            'final_picture_not_bound_to_visit')
    capture_upper = full[5] - low + 1
    output = {'source': report['source'], 'entry': 'Scribe native Library ordinary card',
              'same_visit_library_confirmed_after_release': True, 'reviewed_grid': grid,
              'release_bracket_width_us': high - low + 1,
              'framebuffer_match_from_release_us': None, 'full_frame_library_upper_bound_us': capture_upper,
              'release_to_library_send_us': None, 'process_birth_from_release_us': {name: interval((low, high), birth)
              for name, birth in (('waiter', waiter), ('worker', worker), ('gui', gui))},
              'worker_to_gui_birth_us': [max(0, gui[0] - worker[1]), gui[1] - worker[0]],
              'physical_first_screen_measured': False, 'visible_loading_duration_measured': False}
    if submission is not None:
        require(submission['grid'] == grid and submission['boottime_us'] <= full[4], 'submission_disagrees_with_reviewed_frame')
        stamp = submission['boottime_us']
        output['release_to_library_send_us'] = [max(0, stamp - high - 1), stamp - low + 1]
    try:
        samples, diagnostics = OBS['trace'](attempt/'control-01.trace', full)
        output['observer'] = diagnostics
        require(samples[-1][1] <= full[4], 'reference_precedes_last_sample')
        output['framebuffer_match_from_release_us'] = checked_pixels(samples, pixels, regions, turn, low, high)
    except ValueError as exc:
        output['sampled_framebuffer_refusal'] = str(exc)
    return output


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('attempt', type=Path)
    parser.add_argument('--reviewed-grid', required=True, choices=('empty', 'nonempty'),
                        help='Confirm the full frame shows Aidoku Library and its navigation after release')
    parser.add_argument('--half-turn', type=int, required=True, choices=(0, 180))
    parser.add_argument('--region', type=int, nargs=4, action='append', required=True,
                        metavar=('LEFT', 'TOP', 'WIDTH', 'HEIGHT'))
    args = parser.parse_args()
    print(json.dumps(analyze(args.attempt.resolve(strict=True), turn=args.half_turn,
                             regions=args.region, grid=args.reviewed_grid), indent=2))
