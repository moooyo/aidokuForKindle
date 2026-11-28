#!/usr/bin/env python3
"""Inventory the exact Scribe 5.19.5 X11 image without mounting or executing it."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile


BUILD = '058-juno_1905_barolo_bellatrix3-479432'
FILES = {
    'server': ('/usr/bin/Xorg', ('SyncExtensionInit', 'XTestExtensionInit', 'RecordExtensionInit',
                                'XInputExtensionInit', 'ProcXIQueryVersion', 'ProcXISelectEvents',
                                'DeliverRawEvent', 'EventToXI2', 'GetTimeInMillis', 'GetPointerEvents')),
    'xtst_client': ('/usr/lib/libXtst.so.6.1.0', ('XRecordQueryVersion', 'XRecordEnableContext', 'XTestFakeButtonEvent')),
    'sync_client': ('/usr/lib/libXext.so.6.4.0', ('XSyncListSystemCounters', 'XSyncQueryCounter')),
    'xi_client': ('/usr/lib/libXi.so.6.1.0', ('XIQueryVersion', 'XISelectEvents')),
}


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def inspect(image):
    image = image.resolve(strict=True)
    require(image.is_file(), 'expected an extracted root filesystem image')

    def read_image(command, *, directory=None):
        # Never pass -w. The command operands come only from this fixed roster.
        return subprocess.check_output(['debugfs', '-R', command, str(image)],
                                       cwd=directory, stderr=subprocess.PIPE, timeout=10)

    build = read_image('cat /etc/version.txt').decode('ascii').splitlines()
    pretty = read_image('cat /etc/prettyversion.txt').decode('ascii').splitlines()
    require(build and build[0] == 'System Software Version: '+BUILD
            and 'com.lab126.eink.barolo.os' in build
            and pretty and pretty[0].startswith('Kindle 5.19.5 '), 'not Scribe 5.19.5 build 479432')
    modules = read_image('ls -p /usr/lib/xorg/modules').decode('ascii').splitlines()
    module_names = sorted(row.split('/')[5] for row in modules if row.startswith('/') and len(row.split('/')) >= 7
                          and row.split('/')[5] not in ('.', '..'))
    require('drivers' in module_names and 'input' in module_names, 'Xorg module roster could not be read')

    evidence = {}
    with tempfile.TemporaryDirectory(prefix='scribe-x11-elf-') as name:
        directory = Path(name)
        for role,(source,names) in FILES.items():
            read_image(f'dump {source} {role}', directory=directory)
            path = directory/role
            require(path.is_file() and not path.is_symlink() and 52 <= path.stat().st_size <= 4*1024**2,
                    f'firmware ELF unavailable: {role}')
            raw = path.read_bytes()
            require(raw[:6] == b'\x7fELF\x01\x01' and raw[18:20] == b'\x28\x00', f'not an ARM ELF32 file: {role}')
            symbols = subprocess.check_output(['readelf', '-W', '--dyn-syms', str(path)], text=True, timeout=10)
            defined = set()
            for row in symbols.splitlines():
                fields = row.split()
                if len(fields) >= 8 and fields[0].rstrip(':').isdigit() and fields[6].isdigit():
                    defined.add(fields[7].split('@')[0])
            require(defined, f'no dynamic symbol table: {role}')
            evidence[role] = {'path':source, 'defined_dynamic_symbols':{symbol:symbol in defined for symbol in names}}
            if role == 'server':
                evidence[role]['name_strings_present'] = {
                    label:label.encode('ascii')+b'\0' in raw
                    for label in ('RECORD', 'SYNC', 'XTEST', 'SERVERTIME', 'XInputExtension')}
    return {'build':BUILD, 'scope':'Static image inventory only; not extension negotiation or a clock bound.',
            'elf':evidence, 'default_module_entries':module_names}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('image', type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(inspect(args.image), indent=2))
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        parser.error(str(exc))


if __name__ == '__main__':
    main()
