#!/usr/bin/env python3
"""Build a reversible scratch probe for the ordinary-card pre-loading chain."""

import argparse
from pathlib import Path
import runpy


HERE = Path(__file__).resolve().parent
P = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
G = runpy.run_path(str(HERE / 'gui_phase_sources.py'))
reversible, after, before = (P[k] for k in ('reversible', 'after', 'before'))
OPT_IN = 'stock-preload-v1'
PUBLISHER = b'aidoku: stock-preload-publisher v1 '
GUI = b'aidoku: stock-preload-gui v1'

LAUNCH = (
    after('ROOT_PID=$$\n', 'unset AIDOKU_PORTRAIT_PHASES\n'),
    before('LAUNCHER_DIAG_ENABLED=0\n', 'PRELOAD_DIAG_ENABLED=0\n'),
    after('    if [ "${AIDOKU_LAUNCHER_DIAGNOSTICS:-}" = launcher-v1 ]; then LAUNCHER_DIAG_ENABLED=1; fi\n',
          f'''    if [ "${{AIDOKU_LAUNCHER_DIAGNOSTICS:-}}" = {OPT_IN} ] &&
       [ "${{AIDOKU_MANAGED_LIBRARY:-}}" = 1 ] && [ -f "/proc/$ROOT_PID/fd/2" ]; then
        LAUNCHER_DIAG_ENABLED=1; PRELOAD_DIAG_ENABLED=1
    fi
'''),
    ('    if [ "${1:-}" = --library ]; then AIDOKU_MANAGED_LIBRARY=1; export AIDOKU_MANAGED_LIBRARY; fi\n',
     f'''    if [ "${{1:-}}" = --library ]; then
        AIDOKU_MANAGED_LIBRARY=1; export AIDOKU_MANAGED_LIBRARY
        AIDOKU_LAUNCHER_DIAGNOSTICS={OPT_IN}; export AIDOKU_LAUNCHER_DIAGNOSTICS
    fi
'''),
    after('    NATIVE_READ_PID=$!\n', '''    if [ "${AIDOKU_PORTRAIT_PHASES:-}" = portrait-phases-v1 ] && [ -n "$native_portrait_mode" ]; then
        printf 'aidoku: stock-preload-reader v1 %s %s %s\n' "$ROOT_PID" "$NATIVE_READ_SEQUENCE" "$NATIVE_READ_PID" >&2 || :
    fi
'''),
    (P['CALL'], '''    if [ "$PRELOAD_DIAG_ENABLED" -eq 1 ] && [ "$APP_GENERATION" -eq 1 ]; then
        export AIDOKU_PORTRAIT_PHASES=portrait-phases-v1
''' + '    ' + P['CALL'].replace(' || fail', ' 5>&2 || fail') + '''        unset AIDOKU_PORTRAIT_PHASES
    else
''' + '    ' + P['CALL'] + '    fi\n'),
)


def launcher(source):
    return reversible(source.decode('utf-8'), LAUNCH).encode('utf-8')


def render(source):
    if (source / G['TRACE']).exists() or (source / P['TRACE']).exists():
        raise ValueError('Use a clean production export')
    changes = {name: patches for name, patches in G['CHANGES'].items()}
    for name in ('src/lib.rs', 'src/main.rs'):
        changes[name] += P['OVERLAYS'][name]
    # Do not instrument the C supervisor or inner queries. The same publisher
    # brackets work through both supported supervisors and every query fallback.
    wanted = ('::bind(', 'session_aq2', 'sensor_present', 'calibration_checked')
    patches = tuple(patch for patch in P['WRITER'] if any(s in patch[1] for s in wanted))
    if len(patches) != len(wanted):
        raise ValueError('Portrait trace sources changed')
    changes['src/native_presentation/portrait_writer.rs'] = patches
    records = {name: reversible((source / name).read_bytes().decode('utf-8'), edits).encode('utf-8')
               for name, edits in changes.items()}
    records[P['LAUNCHER']] = launcher((source / P['LAUNCHER']).read_bytes())
    for name, filename, old, new in (
        (P['TRACE'], 'portrait_phase_trace.rs', b'aidoku: portrait-phase v1 publisher ', PUBLISHER),
        (G['TRACE'], 'gui_phase_trace.rs', b'aidoku: gui-phase v1', GUI),
    ):
        trace = (HERE / filename).read_bytes()
        if trace.count(old) != 1:
            raise ValueError('Timing wire anchor changed')
        records[name] = trace.replace(old, new, 1)
    return records


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    root = args.source.resolve(strict=True)
    P['write_overlay'](root, args.output.resolve(), render(root))
