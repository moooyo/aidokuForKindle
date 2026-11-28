#!/usr/bin/env python3
"""Verify XI2 raw buttons from the unchanged, guarded ARM click in isolated Xvfb."""

from contextlib import ExitStack
import ctypes as C
import json
from pathlib import Path
import re
import runpy
import subprocess
from typing import NamedTuple
import unittest


FIXTURE = runpy.run_path(str(Path(__file__).with_name('test_stock_release_witness.py')))
P, I, U, L, B = (FIXTURE[key] for key in ('P', 'I', 'U', 'L', 'B'))
Button, TimedButton, XEvent = (FIXTURE[key] for key in ('Button', 'TimedButton', 'XEvent'))
PRESS, RELEASE, BUTTON1 = (FIXTURE[key] for key in ('PRESS', 'RELEASE', 'BUTTON1'))
display, recipient_events = (FIXTURE[key] for key in ('display', 'recipient_events'))
RAW_PRESS, RAW_RELEASE, GENERIC_EVENT = 15, 16, 35
ALL_DEVICES, ALL_MASTER_DEVICES = 0, 1
MASTER_POINTER, SLAVE_POINTER = 1, 3
WIRE_MASK = (1 << 32)-1


class Cookie(C.Structure):
    _fields_ = [('kind', I), ('serial', L), ('sent', I), ('display', P), ('extension', I), ('event_kind', I),
                ('cookie', U), ('data', P)]


class RawEvent(C.Structure):
    _fields_ = [*Cookie._fields_[:6], ('time', L), ('device', I), ('source', I), ('detail', I), ('flags', I)]


class EventMask(C.Structure):
    _fields_ = [('device', I), ('length', I), ('mask', C.POINTER(B))]


class DeviceInfo(C.Structure):
    _fields_ = [('id', I), ('name', C.c_char_p), ('use', I), ('attachment', I), ('enabled', I), ('classes', I), ('data', P)]


class RawButton(NamedTuple):
    kind: int
    detail: int
    server_ms: int
    device: int
    source: int


class Pointer(NamedTuple):
    master: int
    source: int


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def check_raw_pair(raw, helper, pointer):
    """Check timing evidence and source identity, not where the pair was delivered."""
    require(isinstance(helper, tuple) and len(helper) == 2 and all(type(t) is int for t in helper)
            and 0 < helper[0] and 50_000 <= helper[1]-helper[0] <= 100_000, 'click_helper_receipt_missing')
    require(len(raw) == 2 and [(e.kind,e.detail) for e in raw] == [(RAW_PRESS,1),(RAW_RELEASE,1)],
            'not_one_raw_button_pair')
    require(pointer.master > 1 and pointer.source > 1 and pointer.master != pointer.source
            and all((e.device,e.source) == pointer for e in raw), 'raw_device_identity_changed')
    elapsed = (raw[1].server_ms-raw[0].server_ms) & WIRE_MASK
    require(all(0 <= e.server_ms <= WIRE_MASK for e in raw) and 0 < elapsed <= 100,
            'raw_event_timestamps_unverified')


def bound_pair(raw, core, target, helper, pointer):
    """Use independent target evidence; XI2 raw buttons cannot report coordinates."""
    check_raw_pair(raw,helper,pointer)
    require(len(core) == 2 and [e.button for e in core] == [Button(PRESS,1,*target,0), Button(RELEASE,1,*target,BUTTON1)],
            'core_target_or_button_state_not_verified')
    require([e.server_ms for e in raw] == [e.server_ms for e in core], 'raw_core_event_clocks_disagree')
    return raw[1].server_ms


def api():
    FIXTURE['require_fixture']()
    extensions = subprocess.check_output(['xdpyinfo','-queryExtensions'],timeout=5)
    require(re.search(rb'^\s+XTEST\s+\(',extensions,re.M), 'fixture must keep the original XTEST input path')
    x,xi = C.CDLL('libX11.so.6'), C.CDLL('libXi.so.6')
    for lib,name,result,args in (
            (x,'XOpenDisplay',P,[C.c_char_p]), (x,'XCloseDisplay',I,[P]), (x,'XDefaultRootWindow',L,[P]),
            (x,'XSync',I,[P,I]), (x,'XSelectInput',I,[P,L,L]), (x,'XPending',I,[P]),
            (x,'XNextEvent',I,[P,C.POINTER(XEvent)]),
            (x,'XCreateSimpleWindow',L,[P,L,I,I,U,U,U,L,L]), (x,'XMapWindow',I,[P,L]),
            (x,'XQueryExtension',I,[P,C.c_char_p,C.POINTER(I),C.POINTER(I),C.POINTER(I)]),
            (x,'XGetEventData',I,[P,C.POINTER(Cookie)]), (x,'XFreeEventData',None,[P,C.POINTER(Cookie)]),
            (xi,'XIQueryVersion',I,[P,C.POINTER(I),C.POINTER(I)]),
            (xi,'XISelectEvents',I,[P,L,C.POINTER(EventMask),I]),
            (xi,'XIQueryDevice',C.POINTER(DeviceInfo),[P,I,C.POINTER(I)]),
            (xi,'XIFreeDeviceInfo',None,[C.POINTER(DeviceInfo)])):
        fn = getattr(lib,name)
        fn.restype,fn.argtypes = result,args
    return x,xi


class Observer:
    def __init__(self,x,xi,handle,root,*,all_devices=False):
        self.x,self.xi,self.handle = x,xi,handle
        extension,event,error = I(),I(),I()
        require(x.XQueryExtension(handle,b'XInputExtension',C.byref(extension),C.byref(event),C.byref(error)),
                'XI extension absent')
        # XI 2.1 is needed for reliable raw events across an implicit grab.
        self.opcode = extension.value
        major,minor = I(2),I(1)
        require(xi.XIQueryVersion(handle,C.byref(major),C.byref(minor)) == 0 and (major.value,minor.value) >= (2,1),
                'XI 2.1 not available')
        self.version = (major.value,minor.value)
        self.pointer = self.device_roster()
        mask = (B*3)()
        for kind in (RAW_PRESS,RAW_RELEASE):
            mask[kind//8] |= 1 << (kind%8)
        # XIAllDevices delivers both the slave and master copy of each event.
        # Observe all masters to detect another source, without duplicates.
        selected = EventMask(ALL_DEVICES if all_devices else ALL_MASTER_DEVICES,len(mask),mask)
        require(xi.XISelectEvents(handle,root,C.byref(selected),1) == 0, 'raw button subscription failed')
        x.XSync(handle,0)
        require(not self.events(), 'unrelated raw input before the fixture click')

    def device_roster(self):
        count = I()
        devices = self.xi.XIQueryDevice(self.handle,ALL_DEVICES,C.byref(count))
        require(bool(devices), 'XI device roster unavailable')
        try:
            require(0 < count.value <= 256, 'invalid XI device roster')
            # Name and attachment are test-display facts, not Scribe IDs.
            roster = devices[:count.value]
            candidates = [Pointer(d.attachment,d.id) for d in roster if d.enabled and d.use==SLAVE_POINTER
                          and d.attachment>1 and d.name==b'Virtual core XTEST pointer']
            require(len(candidates)==1, 'fixture XTEST pointer not unique')
            pointer = candidates[0]
            require(pointer.master != pointer.source and any(d.id==pointer.master and d.use==MASTER_POINTER and d.enabled
                                                            for d in roster), 'fixture master pointer unavailable')
            return pointer
        finally:
            self.xi.XIFreeDeviceInfo(devices)

    def events(self):
        result = []
        while self.x.XPending(self.handle):
            event = XEvent()
            self.x.XNextEvent(self.handle,C.byref(event))
            data = C.cast(C.byref(event),C.POINTER(Cookie))
            cookie = data.contents
            require(cookie.kind==GENERIC_EVENT and not cookie.sent and cookie.extension==self.opcode
                    and cookie.event_kind in (RAW_PRESS,RAW_RELEASE) and len(result)<16, 'unexpected XI packet')
            require(self.x.XGetEventData(self.handle,data), 'XI event data unavailable')
            try:
                require(bool(cookie.data), 'empty XI event data')
                raw = C.cast(cookie.data,C.POINTER(RawEvent)).contents
                require((raw.kind,raw.sent,raw.extension,raw.event_kind)==(GENERIC_EVENT,0,self.opcode,cookie.event_kind)
                        and raw.device>1 and raw.source>1 and raw.detail>0, 'invalid XI raw button data')
                result.append(RawButton(raw.event_kind,raw.detail,raw.time & WIRE_MASK,raw.device,raw.source))
            finally:
                self.x.XFreeEventData(self.handle,data)
        return result

    def finish(self):
        self.x.XSync(self.handle,0)
        result = self.events()
        require(self.device_roster()==self.pointer, 'fixture XTEST device changed')
        return result


class Xi2ReleaseWitness(FIXTURE['GuardedClickFixture']):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.x,cls.xi = api()

    def replay(self,*,observe=True,change_view=False,iterations=1,extra_button=False,all_devices=False):
        self.write_model(change_view)
        x = self.x
        with ExitStack() as stack:
            recipient = stack.enter_context(display(x))
            root = x.XDefaultRootWindow(recipient)
            # Model the normal child recipient and its core implicit grab.
            # The observer selects nothing on this window and takes no grab.
            col,row = self.target
            child = x.XCreateSimpleWindow(recipient,root,col-160,row-160,320,320,0,0,0)
            require(bool(child),'fixture recipient window unavailable')
            x.XSelectInput(recipient,child,(1<<2)|(1<<3))
            x.XMapWindow(recipient,child)
            x.XSync(recipient,0)
            observer = None
            if observe:
                handle = stack.enter_context(display(x))
                observer = Observer(x,self.xi,handle,root,all_devices=all_devices)
            receipt = None
            for _ in range(iterations):
                # No observer X requests, pointer polls or clock queries between
                # selecting the raw mask and completion of the original click.
                click = subprocess.run(self.click,cwd=self.work,capture_output=True,timeout=8)
                receipt = self.helper_receipt((click.returncode,click.stdout,click.stderr),change_view)
            if extra_button:
                subprocess.run(['xdotool','click','3'],check=True,timeout=2)
            raw = observer.finish() if observer else None
            core = recipient_events(x,recipient,root,child)
            return raw,core,receipt,observer.pointer if observer else None

    def test_fixed_alternating_control_and_passive_observer(self):
        arms = {name:{'trials':0,'helper_refusals':0} for name in ('control','raw_observer')}
        bound = 0
        for pair in range(24):
            for observe in ((False,True) if pair%2==0 else (True,False)):
                raw,core,receipt,device = self.replay(observe=observe)
                arm = arms['raw_observer' if observe else 'control']
                arm['trials'] += 1
                self.assertEqual([e.button for e in core],[Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)])
                if receipt is None:
                    arm['helper_refusals'] += 1
                    if observe:
                        with self.assertRaisesRegex(ValueError,'click_helper_receipt_missing'):
                            bound_pair(raw,core,self.target,receipt,device)
                elif observe:
                    self.assertEqual(bound_pair(raw,core,self.target,receipt,device),core[1].server_ms)
                    bound += 1
        self.assertGreater(bound,0)
        print(json.dumps({'arms':arms,'exact_pairs_bound':bound}),flush=True)

    def test_all_device_mask_duplicates_master_and_source(self):
        raw,core,_,pointer = self.replay(all_devices=True)
        self.assertEqual(len(core),2)
        for kind, delivered in zip((RAW_PRESS,RAW_RELEASE),core):
            reports = [(e.device,e.source,e.detail,e.server_ms) for e in raw if e.kind==kind]
            self.assertCountEqual(reports,[(pointer.master,pointer.source,1,delivered.server_ms),
                                           (pointer.source,pointer.source,1,delivered.server_ms)])
        with self.assertRaisesRegex(ValueError,'not_one_raw_button_pair'):
            bound_pair(raw,core,self.target,(1,55_001),pointer)

    def test_guard_refusal_emits_no_raw_or_delivered_buttons(self):
        raw,core,receipt,_ = self.replay(change_view=True)
        self.assertEqual((raw,core,receipt),([],[],None))

    def test_extra_pair_and_unrelated_button_are_rejected(self):
        for options,buttons in (({'iterations':2},[1,1,1,1]),({'extra_button':True},[1,1,3,3])):
            with self.subTest(options=options):
                raw,core,receipt,device = self.replay(**options)
                self.assertEqual([e.detail for e in raw],buttons)
                self.assertEqual([e.button.button for e in core],buttons)
                with self.assertRaisesRegex(ValueError,'not_one_raw_button_pair'):
                    bound_pair(raw,core,self.target,(1,55_001),device)

    def test_wrong_device_missing_evidence_and_unbound_target_are_refused(self):
        core = [TimedButton(Button(PRESS,1,*self.target,0),WIRE_MASK-25),
                TimedButton(Button(RELEASE,1,*self.target,BUTTON1),25)]
        pointer = Pointer(2,4)
        raw = [RawButton(RAW_PRESS,1,core[0].server_ms,*pointer), RawButton(RAW_RELEASE,1,25,*pointer)]
        self.assertEqual(bound_pair(raw,core,self.target,(1,55_001),pointer),25)
        cases = ((raw,core,None,'click_helper_receipt_missing'),
                 (raw[:1],core,(1,55_001),'not_one_raw_button_pair'),
                 (raw+[raw[-1]],core,(1,55_001),'not_one_raw_button_pair'),
                 ([raw[0],raw[1]._replace(source=6)],core,(1,55_001),'raw_device_identity_changed'),
                 (raw,[],(1,55_001),'core_target_or_button_state_not_verified'),
                 (raw,[core[0],core[1]._replace(button=core[1].button._replace(x=self.target[0]+1))],(1,55_001),
                  'core_target_or_button_state_not_verified'),
                 ([raw[0],raw[1]._replace(server_ms=26)],core,(1,55_001),'raw_core_event_clocks_disagree'))
        for events,delivered,receipt,reason in cases:
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(ValueError,reason):
                    bound_pair(events,delivered,self.target,receipt,pointer)


if __name__ == '__main__':
    unittest.main(verbosity=2)
