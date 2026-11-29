#!/usr/bin/env python3
"""One read-only observation under the outstanding GUI attempt's original owner."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import runpy
import stat
import subprocess
import sys


HERE = Path(__file__).resolve().parent
STOCK = runpy.run_path(str(HERE / 'stock_gui_device.py'))
RECEIPT = re.compile(rb'GUI_READBACK_OBS v1 (absent|owned|unknown) (exact|changed|unreadable) '
                     rb'(exact|changed|unreadable|unchecked) (exact|unverified|unchecked) '
                     rb'(exact|unverified|unchecked) (exact|unverified|unchecked) (recorded|unrecorded|unverified)\n')
FIELDS = ('mount', 'native', 'navigation', 'lights', 'catalog', 'original_application', 'target')
OBSERVER_OPERATOR = 'stock-admission-gui-v1'
DETACH_MARKER = 'preinput-detach-sent.json'
EXPECTED_OWNED = dict(zip(FIELDS, ('owned', 'exact', 'exact', 'exact', 'exact', 'unchecked', 'unrecorded'), strict=True))


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def source_for_observation(source, *, detach=False):
    anchor = b'\nclose_owned() (\n'
    require(source.count(anchor) == 1 and source.splitlines()[1].startswith(
        f'# AIDOKU_GENERATION_STOCK measure: {OBSERVER_OPERATOR};'.encode('ascii')), 'wrong_gui_observation_source')
    readonly = (HERE / 'stock_gui_observe.sh').read_bytes()
    if detach:
        start = b"printf 'GUI_READBACK_OBS v1 "
        require(readonly.count(start) == 1, 'wrong_gui_readback_source')
        readonly = readonly.split(start)[0] + (HERE / 'stock_gui_detach.sh').read_bytes()
    return source.split(anchor)[0] + b'\n' + readonly


def observe(root, attempt, credential, *, detach=False):
    require(root.parent == Path('/root') and root.name.startswith(STOCK['WORKSPACE'])
            and root.resolve(strict=True) == root and root.stat().st_uid == os.geteuid()
            and not root.stat().st_mode & 0o077 and attempt.parent == root and attempt.resolve(strict=True) == attempt,
            'invalid_gui_observation_workspace')
    host = runpy.run_path(str(root / 'run_stock_generation.py'))
    require(host['OPERATOR'] == OBSERVER_OPERATOR and host['DIAGNOSTIC'] == STOCK['DIAGNOSTIC'], 'wrong_gui_operator')
    label = host['ATTEMPT'].fullmatch(attempt.name)
    require(label is not None, 'invalid_gui_observation_attempt')
    label = label[1]
    load = host['load']
    lock_path = attempt / 'operator.lock'
    fd = os.open(lock_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
    try:
        info = os.fstat(fd)
        named = lock_path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_uid == os.geteuid()
                and stat.S_IMODE(info.st_mode) == 0o600 and (info.st_dev, info.st_ino) == (named.st_dev, named.st_ino),
                'invalid_original_operator_lock')
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        match = lock_path.lstat()
        require((info.st_dev, info.st_ino) == (match.st_dev, match.st_ino), 'original_operator_lock_replaced')
        report = load(attempt / 'result.json')
        boot = load(attempt / 'admitted-boot.json')['boot_id']
        operations = report['operations']
        require(report['operator'] == host['OPERATOR'] and report['source'] == host['SOURCE']
                and report['mode'] == 'measure' and report['run_status'] == 1 and report['recovery_required'] is True
                and report['sample_count'] == 0 and operations[2]['action'] == 'run'
                and operations[2]['refusals'] == ['unique_stock_card', 'closeout']
                and operations[-1]['action'] == 'readback' and operations[-1]['readback_state'] == 'pending'
                and not (attempt / 'released.json').exists() and not (attempt / 'positive-device-closeout.json').exists()
                and host['BOOT'].fullmatch(boot.encode('ascii')) is not None
                and host['journal_matches'](root, attempt, 'measure')
                and load(attempt / 'repair-sent.json') == {'mode': 'measure', 'label': label, 'boot_id': boot,
                                                           'input_may_have_been_requested': True},
                'observation_requires_this_preinput_unresolved_visit')
        original = host['script_at'](attempt / 'device.sh', 'measure')
        require(original == host['script_at'](root / 'measure-template.sh', 'measure'), 'frozen_device_source_changed')
        if detach:
            require(load(root / 'preinput-observation-after-link.json') == {
                'observed': True, 'status': 0, 'release': 'not_attempted', **EXPECTED_OWNED,
            } and not os.path.lexists(attempt / DETACH_MARKER), 'one_exact_owned_observation_required')
        source = source_for_observation(original, detach=detach)
        subprocess.run(['sh', '-n'], input=source, check=True)
        base = runpy.run_path(str(host['private_path']('base_runner')))
        argv = host['pin'](base)
        lease = base['load_lease']()
        lock = host['load_operation_lock']()['operation_lock']
        owner = f'aidoku-stock-generation-{label}'
        request = lease.LeaseRequest(base['LEASE'], attempt / 'owner.token', owner, owner)
        env = dict(os.environ, AIDOKU_TEST_PASSWORD=credential, SSH_ASKPASS=str(host['private_path']('askpass')),
                   SSH_ASKPASS_REQUIRE='force')
        detail = []
        exchange = host['ssh_transport'](lease, request, argv, source, 'measure', label, env, detail)
        with lock():
            require(lease.status(request)['ownership_verified'] is True, 'same_owner_observation_not_verified')
            if detach:
                host['save'](attempt / DETACH_MARKER, {'label': label, 'boot_id': boot, 'only_preinput_program_detach': True})
            status, reply = exchange('readback', 82 if detach else 55, boot=boot)
        if detach:
            exact = status == 0 and reply == f'GUI_PREINPUT_DETACHED v1 {label} {boot}\n'.encode('ascii')
            return {'detached_and_original_verified': exact, 'status': status, 'operations': detail, 'release': 'not_attempted'}
        match = RECEIPT.fullmatch(reply) if status == 0 else None
        if match is None:
            return {'observed': False, 'status': status, 'operations': detail, 'release': 'not_attempted'}
        return {'observed': True, 'status': status, **dict(zip(FIELDS, map(bytes.decode, match.groups()), strict=True)),
                'release': 'not_attempted'}
    finally:
        os.close(fd)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('workspace', type=Path)
    parser.add_argument('attempt', type=Path)
    parser.add_argument('--detach-owned-app-only', action='store_true',
                        help='One-shot pre-input cleanup, after an exact live ownership observation')
    args = parser.parse_args()
    wire = sys.stdin.buffer.readline(128)
    value = wire.rstrip(b'\r\n')
    require(wire.endswith(b'\n') and not sys.stdin.buffer.read(1) and 0 < len(value) < 65
            and all(32 <= c < 127 for c in value), 'invalid_private_credential_frame')
    data = observe(args.workspace, args.attempt, value.decode('ascii'), detach=args.detach_owned_app_only)
    print(json.dumps(data))
    accepted = data['detached_and_original_verified'] if args.detach_owned_app_only else data['observed']
    raise SystemExit(0 if accepted else 1)
