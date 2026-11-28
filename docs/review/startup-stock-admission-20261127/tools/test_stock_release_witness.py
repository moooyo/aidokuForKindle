#!/usr/bin/env python3
"""Bench-only release witness for the guarded ARM click on a fresh Xvfb."""

from contextlib import ExitStack, contextmanager
import ctypes as C
import json
import os
from pathlib import Path
import re
import runpy
import select
import statistics
import struct
import subprocess
import sys
import tempfile
import time
from typing import NamedTuple
import unittest


ROOT = Path('/work')
KIT = ROOT/'tooling'
PRESS, RELEASE, BUTTON1 = 4, 5, 0x100
INPUT_STATE = 0x1fff
SOFTWARE_BUDGET_US = 4_000  # Leave part of the 8 ms optical budget for the rig.
P, I, U, L, B, H = C.c_void_p, C.c_int, C.c_uint, C.c_ulong, C.c_ubyte, C.c_ushort
MONOTONIC_COARSE = 6  # Linux clock ID; no claim about the target firmware.
BENCH_STAMP_SPAN_NS = 2_000_000
BENCH_RATE_ERROR_PPM = 100


def boot_ns():
    return time.clock_gettime_ns(time.CLOCK_BOOTTIME)


class Button(NamedTuple):
    kind: int
    button: int
    x: int
    y: int
    state: int


class TimedButton(NamedTuple):
    button: Button
    server_ms: int


class Reading(NamedTuple):
    before_ns: int
    after_ns: int
    x: int
    y: int
    state: int


def bracket(events, readings, target, old):
    """Use causal pointer replies, not the delay or the recorder's receipt time."""
    if list(events) != [Button(PRESS,1,*target,0), Button(RELEASE,1,*target,BUTTON1)]:
        raise ValueError('not_one_matching_button_pair')
    if old is None:
        raise ValueError('click_helper_receipt_missing')
    low, high = old[0]*1000, (old[1]+1)*1000  # Old helper truncates CLOCK_BOOTTIME to us.
    if not (0 < old[0] and 50_000 <= old[1]-old[0] <= 100_000 and len(readings) >= 3
            and readings[0].before_ns <= low and high <= readings[-1].after_ns
            and all(a.before_ns <= a.after_ns for a in readings)
            and all(a.after_ns <= b.before_ns for a,b in zip(readings,readings[1:]))):
        raise ValueError('pointer_envelope_unverified')
    if any(row.state not in (0,BUTTON1) for row in readings):
        raise ValueError('unexpected_pointer_state')
    down = [i for i,row in enumerate(readings) if row.state == BUTTON1]
    if not down or down[0] == 0 or down[-1]+1 == len(readings) or down != list(range(down[0],down[-1]+1)):
        raise ValueError('press_and_following_clear_not_observed')
    pressed, clear = readings[down[-1]:down[-1]+2]
    if any(readings[i][2:4] != target for i in (*down,down[-1]+1)):
        raise ValueError('pointer_target_changed')
    if max(low,pressed.before_ns) > min(high,clear.after_ns):
        raise ValueError('pointer_bracket_disagrees_with_helper')
    # The server saw the button still down after the last pressed query was
    # sent, and clear before its next reply arrived. Keep that entire bound.
    return pressed.before_ns//1000, (clear.after_ns+999)//1000


# The public libXtst RECORD client ABI. Only core button device events are
# selected. We do not subscribe to keystrokes, motion, or client requests.
class Range8(C.Structure):
    _fields_ = [('first',B),('last',B)]


class Range16(C.Structure):
    _fields_ = [('first',H),('last',H)]


class ExtRange(C.Structure):
    _fields_ = [('major',Range8),('minor',Range16)]


class RecordRange(C.Structure):
    _fields_ = [('core_requests',Range8),('core_replies',Range8),('ext_requests',ExtRange),('ext_replies',ExtRange),
                ('delivered_events',Range8),('device_events',Range8),('errors',Range8),('client_started',I),('client_died',I)]


class RecordData(C.Structure):
    _fields_ = [('id_base',L),('server_time',L),('client_sequence',L),('category',I),('client_swapped',I),
                ('data',P),('word_count',L)]


# The independent fixture recipient uses the public Xlib event ABI.
class XButton(C.Structure):
    _fields_ = [('kind',I),('serial',L),('sent',I),('display',P),('window',L),('root',L),('child',L),('time',L),
                ('x',I),('y',I),('root_x',I),('root_y',I),('state',U),('button',U),('same_screen',I)]


class XEvent(C.Union):
    _fields_ = [('pad',L*24),('button',XButton)]


Callback = C.CFUNCTYPE(None,P,C.POINTER(RecordData))


def libraries():
    x,record = C.CDLL('libX11.so.6'), C.CDLL('libXtst.so.6')
    for lib,name,result,args in (
            (x,'XOpenDisplay',P,[C.c_char_p]), (x,'XCloseDisplay',I,[P]), (x,'XDefaultRootWindow',L,[P]),
            (x,'XSync',I,[P,I]), (x,'XSelectInput',I,[P,L,L]), (x,'XPending',I,[P]), (x,'XNextEvent',I,[P,C.POINTER(XEvent)]),
            (x,'XQueryPointer',I,[P,L,C.POINTER(L),C.POINTER(L),*(C.POINTER(I),)*4,C.POINTER(U)]),
            (record,'XRecordQueryVersion',I,[P,C.POINTER(I),C.POINTER(I)]),
            (record,'XRecordCreateContext',L,[P,I,C.POINTER(L),I,C.POINTER(C.POINTER(RecordRange)),I]),
            (record,'XRecordEnableContext',I,[P,L,Callback,P]),
            (record,'XRecordDisableContext',I,[P,L]), (record,'XRecordFreeContext',I,[P,L]),
            (record,'XRecordFreeData',None,[C.POINTER(RecordData)])):
        fn = getattr(lib,name)
        fn.restype,fn.argtypes = result,args
    return x,record


@contextmanager
def display(x):
    handle = x.XOpenDisplay(None)
    if not handle:
        raise ValueError('fixture X display unavailable')
    try:
        yield handle
    finally:
        x.XCloseDisplay(handle)


def require_fixture():
    if Path.cwd() != ROOT or os.environ.get('AIDOKU_XVFB_FIXTURE') != '1' or not re.fullmatch(r':[0-9]+',os.environ.get('DISPLAY','')):
        raise ValueError('Use only the fresh isolated Xvfb fixture on test-env')


def record_stream(context):
    require_fixture()
    x,record = libraries()
    events,state,bad = [],0,False

    @Callback
    def receive(_,ptr):
        nonlocal state,bad
        try:
            data = ptr.contents
            if data.category == 4 and state == 0 and not data.word_count:
                state = 1
                print('START',flush=True)
                return
            if data.category == 5 and state == 1 and not data.word_count:
                state = 2
                return
            if (state != 1 or data.category != 0 or data.id_base or data.client_swapped
                    or not data.data or not 0 < data.word_count <= 64 or data.word_count % 8):
                bad = True
                return
            raw = C.string_at(data.data,4*data.word_count)
            for i in range(0,len(raw),32):
                kind,button = struct.unpack_from('=BB',raw,i)
                col,row = struct.unpack_from('=hh',raw,i+20)
                mask, = struct.unpack_from('=H',raw,i+28)
                if kind not in (PRESS,RELEASE) or len(events) >= 16:
                    bad = True
                    return
                stamp, = struct.unpack_from('=I',raw,i+4)
                events.append(TimedButton(Button(kind,button,col,row,mask & INPUT_STATE),stamp))
        finally:
            record.XRecordFreeData(ptr)

    with display(x) as wire:
        if not record.XRecordEnableContext(wire,context,receive,None) or bad or state != 2:
            raise ValueError('RECORD stream incomplete or malformed')
    print(json.dumps(events),flush=True)


# Keep the blocking RECORD reader in a separate fixture process. The parent
# waits on its bounded stdout protocol, not the Xlib event loop.
class Witness:
    def __init__(self,x,record,control):
        self.x,self.record,self.control = x,record,control
        a,b = I(),I()
        if not record.XRecordQueryVersion(control,C.byref(a),C.byref(b)):
            raise ValueError('RECORD unavailable')
        filt = RecordRange()
        filt.device_events = Range8(PRESS,RELEASE)
        # XRecordAllClients, device events only. No selection in the recipient.
        self.context = record.XRecordCreateContext(control,0,(L*1)(3),1,(C.POINTER(RecordRange)*1)(C.pointer(filt)),1)
        if not self.context:
            raise ValueError('RECORD context unavailable')
        x.XSync(control,0)

    @contextmanager
    def run(self):
        argv = [sys.executable,'-IB',str(Path(__file__).resolve()),'--record-fixture',str(self.context)]
        with subprocess.Popen(argv,stdout=subprocess.PIPE,stderr=subprocess.PIPE,bufsize=0) as reader:
            self.reader = reader
            try:
                if not select.select([reader.stdout],[],[],2)[0] or reader.stdout.read(6) != b'START\n':
                    raise ValueError('RECORD start not observed')
                yield self
            finally:
                if reader.poll() is None:
                    reader.kill()
                    reader.communicate(timeout=2)
                self.record.XRecordFreeContext(self.control,self.context)

    def finish(self):
        if not self.record.XRecordDisableContext(self.control,self.context):
            raise ValueError('RECORD stop failed')
        self.x.XSync(self.control,0)
        raw,error = self.reader.communicate(timeout=2)
        if self.reader.returncode or not 0 < len(raw) <= 1024:
            raise ValueError(f'RECORD result not observed: {error[:240]!r}')
        return [TimedButton(Button(*button),stamp) for button,stamp in json.loads(raw)]


class SyncValue(C.Structure):
    _fields_ = [('hi',I),('lo',U)]

    def value(self):
        return (self.hi << 32) | self.lo


class SyncCounter(C.Structure):
    _fields_ = [('name',C.c_char_p),('counter',L),('resolution',SyncValue)]


class ServerClock:
    """XSync SERVERTIME over a fixture connection; no queries during input."""

    def __init__(self,make_probe):
        self.make_probe = make_probe
        self.sync = C.CDLL('libXext.so.6')
        for name, result, args in (
                ('XSyncInitialize',I,[P,C.POINTER(I),C.POINTER(I)]),
                ('XSyncListSystemCounters',C.POINTER(SyncCounter),[P,C.POINTER(I)]),
                ('XSyncFreeSystemCounterList',None,[C.POINTER(SyncCounter)]),
                ('XSyncQueryCounter',I,[P,L,C.POINTER(SyncValue)])):
            fn = getattr(self.sync,name)
            fn.restype,fn.argtypes = result,args
        if time.clock_getres(MONOTONIC_COARSE) > .001:
            raise ValueError('bench_kernel_clock_too_coarse')

    def bind(self,control):
        a,b,count = I(),I(),I()
        if not self.sync.XSyncInitialize(control,C.byref(a),C.byref(b)):
            raise ValueError('bench_sync_extension_unavailable')
        counters = self.sync.XSyncListSystemCounters(control,C.byref(count))
        if not counters:
            raise ValueError('bench_server_counter_unavailable')
        try:
            if not 0 < count.value <= 256:
                raise ValueError('bench_system_counter_count_invalid')
            server, = [(item.counter,item.resolution.value()) for item in counters[:count.value]
                       if item.name == b'SERVERTIME']
        finally:
            self.sync.XSyncFreeSystemCounterList(counters)
        counter,self.resolution_ms = server
        if not counter or not 1 <= self.resolution_ms <= 10:
            raise ValueError('bench_server_counter_unverified')

        self.offsets,self.ages = [],[]
        self.coarse_agrees = True

        def probe_set():
            results = []
            for i in range(4):
                if i:
                    time.sleep(.0014)
                value = SyncValue()
                coarse_before = time.clock_gettime_ns(MONOTONIC_COARSE)
                mono_before = time.monotonic_ns()
                sent = boot_ns()
                mono_at_send = time.monotonic_ns()
                ok = self.sync.XSyncQueryCounter(control,counter,C.byref(value))
                mono_at_reply = time.monotonic_ns()
                received = boot_ns()
                mono_after = time.monotonic_ns()
                coarse_after = time.clock_gettime_ns(MONOTONIC_COARSE)
                if not ok:
                    raise ValueError('bench_server_counter_query_failed')
                stamp = value.value()
                # Independently check the model at each anchor against the
                # local kernel timekeeper. This is not a bound for unprobed
                # firmware clocks, and consistency alone cannot qualify one.
                self.coarse_agrees &= coarse_before//1_000_000 <= stamp <= coarse_after//1_000_000
                self.ages.append(mono_after-stamp*1_000_000)
                self.offsets.extend(((sent-mono_at_send,sent-mono_before),
                                     (received-mono_after,received-mono_at_reply)))
                results.append(self.make_probe(stamp,sent,received))
            return results
        return probe_set

    def check_model(self):
        if not self.coarse_agrees or not all(0 <= age <= BENCH_STAMP_SPAN_NS for age in self.ages):
            raise ValueError('bench_stamp_span_not_verified_at_anchors')
        if max(lo for lo,_ in self.offsets) > min(hi for _,hi in self.offsets):
            raise ValueError('bench_boottime_monotonic_offset_changed')


def sample_pointer(x,control,expected_root):
    root,child,rx,ry,wx,wy,state = L(),L(),I(),I(),I(),I(),U()
    start = boot_ns()
    ok = x.XQueryPointer(control,expected_root,*map(C.byref,(root,child,rx,ry,wx,wy,state)))
    end = boot_ns()
    if not ok or root.value != expected_root:
        raise ValueError('pointer reply not on the single fixture root')
    return Reading(start,end,rx.value,ry.value,state.value & INPUT_STATE)


def recipient_events(x,recipient,root,window=None):
    x.XSync(recipient,0)
    result = []
    while x.XPending(recipient):
        item = XEvent()
        x.XNextEvent(recipient,C.byref(item))
        e = item.button
        if (e.kind not in (PRESS,RELEASE) or e.sent or not e.same_screen or e.root != root
                or (window is not None and e.window != window) or len(result) >= 16):
            raise ValueError('invalid fixture recipient event')
        result.append(TimedButton(Button(e.kind,e.button,e.root_x,e.root_y,e.state & 0xffffffff),e.time & 0xffffffff))
    return result


class GuardedClickFixture(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        require_fixture()
        from PIL import Image, ImageDraw, ImageFont
        art = runpy.run_path(str(KIT/'artwork.py'))
        cls.official = official = Image.open(KIT/'aidoku-cover-v2.png').convert('L')
        tile = official.resize((240,320),Image.Resampling.LANCZOS)
        cls.frame = frame = Image.new('L',(1860,2480),255)
        draw = ImageDraw.Draw(frame)
        font = ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf',33)
        draw.text((186,2398),'Home',fill=0,font=font)
        draw.text((572,2398),'Library',fill=0,font=font)
        draw.rectangle((572,2440,679,2442),fill=0)
        frame.paste(tile,(270,445))
        hit, = art['artwork'](frame,official)
        workspace = tempfile.TemporaryDirectory(prefix='release-witness-xvfb-')
        cls.addClassCleanup(workspace.cleanup)
        cls.work = work = Path(workspace.name)
        cls.guard,cls.model = work/'artwork.guard',work/'test.frame'
        art['write_guard'](frame,hit[1],cls.guard)
        _,x,y,w,h,_,_ = struct.unpack_from('<8s6I',cls.guard.read_bytes())
        cls.target = (x+w//2,y+h//2)
        libs = KIT/'host-ocr/lib'
        cls.click = ['qemu-arm','-cpu','cortex-a9',libs/'ld-linux-armhf.so.3','--inhibit-cache',
                     '--library-path',libs,KIT/'fixture-input','tap',cls.guard]

    def write_model(self,change_view):
        model = self.frame.copy()
        if change_view:
            model.putpixel((610,2442),255)
        self.model.write_bytes(model.tobytes())

    def helper_receipt(self,result,change_view):
        code,raw,error = result
        if change_view:
            self.assertEqual((code,raw,error),(2,b'',b'refused library_footer_changed\n'))
        elif (code,raw,error)!=(2,b'',b'refused unconfirmed_click_pair\n'):
            self.assertEqual(code,0,error)
            self.assertRegex(raw,rb'\A[0-9]{1,16} [0-9]{1,16}\n\Z')
            return tuple(map(int,raw.split()))
        return None  # The existing helper said this slot cannot be measured.


class ReleaseWitness(GuardedClickFixture):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.x,cls.record = libraries()

    def replay(self,*,iterations=1,change_view=False,unrelated=False,skip_poll=False,observe=True,poll=True,clock_probe=None):
        if clock_probe and (not observe or poll or iterations != 1 or change_view or unrelated or skip_poll):
            raise ValueError('clock replay requires one passive guarded pair with no query during input')
        self.write_model(change_view)
        x = self.x
        with ExitStack() as stack:
            recipient = stack.enter_context(display(x))
            root = x.XDefaultRootWindow(recipient)
            x.XSelectInput(recipient,root,(1<<2)|(1<<3))  # The test app, not the observer.
            x.XSync(recipient,0)
            control = stack.enter_context(display(x)) if observe or poll or clock_probe else None
            witness = stack.enter_context(Witness(x,self.record,control).run()) if observe else None
            probe = clock_probe(control) if clock_probe else None
            before = probe() if probe else None
            readings,old = [sample_pointer(x,control,root)] if poll else [],None
            for _ in range(iterations):
                with subprocess.Popen(self.click,cwd=self.work,stdout=subprocess.PIPE,stderr=subprocess.PIPE) as click:
                    deadline,paused = time.monotonic()+5,False
                    try:
                        while click.poll() is None:
                            if time.monotonic() >= deadline:
                                self.fail('ARM tap fixture did not finish in time')
                            if poll:
                                readings.append(sample_pointer(x,control,root))
                            if skip_poll and not paused and readings[-1].state == BUTTON1:
                                paused = True
                                time.sleep(.080)  # Lose the narrow bracket; never assume the nominal press delay.
                            else:
                                time.sleep(.001)
                        raw,error = click.communicate(timeout=2)
                    finally:
                        if click.poll() is None:
                            click.kill()
                            click.communicate(timeout=2)
                if poll:
                    readings.append(sample_pointer(x,control,root))
                old = self.helper_receipt((click.returncode,raw,error),change_view)
                if skip_poll:
                    self.assertTrue(paused,'pause did not cover a press')
            after = probe() if probe else None
            if unrelated:
                subprocess.run(['xdotool','click','3'],check=True,timeout=2)
            if witness:
                # Callback delivery is not used as a clock.
                seen = witness.finish()
                self.assertEqual(recipient_events(x,recipient,root),seen)
            else:
                seen = recipient_events(x,recipient,root)
            if probe:
                return seen,old,before,after
            return [event.button for event in seen],readings if witness else [],old

    def observed(self, replay):
        events,readings,old = replay
        low,high = bracket(events,readings,self.target,old)
        return high-low

    def test_clock_probed_outside_the_paired_click(self):
        clock = runpy.run_path(str(ROOT/'release_event_clock.py'))
        server = ServerClock(clock['Probe'])
        counts = {name:{'trials':0,'helper_refusals':0} for name in ('control','record_clock')}
        clock_refusals, widths, ages, round_trips = {}, [], [], []
        for block in range(24):
            for use_clock in ((False,True) if block%2==0 else (True,False)):
                arm = counts['record_clock' if use_clock else 'control']
                arm['trials'] += 1
                if not use_clock:
                    events,_,old = self.replay(observe=False,poll=False)
                    self.assertEqual(events,[Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)])
                    arm['helper_refusals'] += old is None
                    continue
                events,old,before,after = self.replay(poll=False,clock_probe=server.bind)
                self.assertEqual([e.button for e in events],
                                 [Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)])
                ages.extend(server.ages)
                round_trips.extend(p.received_ns-p.sent_ns for p in (*before,*after))
                if old is None:
                    arm['helper_refusals'] += 1
                    continue  # Keep the refused slot; the observer cannot replace the original receipt.
                try:
                    server.check_model()
                    low,high = clock['witnessed_pair'](events,self.target,old,before,after,
                        stamp_span_ns=BENCH_STAMP_SPAN_NS,rate_error_ppm=BENCH_RATE_ERROR_PPM)
                except ValueError as exc:
                    reason = str(exc)
                    clock_refusals[reason] = clock_refusals.get(reason,0)+1
                    continue
                widths.append((high-low+999)//1000)
        self.assertTrue(widths,'no accepted server-clock bound')
        print(json.dumps({'clock_arms':counts,'clock_refusals':clock_refusals,'server_resolution_field_ms':server.resolution_ms,
                          'bench_stamp_span_ns':BENCH_STAMP_SPAN_NS,'bench_rate_error_ppm':BENCH_RATE_ERROR_PPM,
                          'anchor_stamp_age_upper_ns':[min(ages),max(ages)],'anchor_round_trip_ns':[min(round_trips),max(round_trips)],
                          'server_release_width_us':{'min':min(widths),'median':statistics.median(widths),'max':max(widths)},
                          'bounds_computed':len(widths),'bounds_within_software_budget':sum(w<=SOFTWARE_BUDGET_US for w in widths)}),
              flush=True)

    def test_paired_arm_click_widths(self):
        modes = {'control':(False,False),'record_only':(True,False),'poll_only':(False,True),'record_and_poll':(True,True)}
        counts = {name:{'trials':0,'click_helper_refusals':0} for name in modes}
        widths,outer = [],[]
        names = tuple(modes)
        for block in range(24):
            for name in names[block%4:]+names[:block%4]:
                observe,poll = modes[name]
                replay = self.replay(observe=observe,poll=poll)
                self.assertEqual(replay[0],[Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)])
                old = replay[2]
                counts[name]['trials'] += 1
                if old is None:
                    counts[name]['click_helper_refusals'] += 1
                    if name=='record_and_poll':
                        with self.assertRaisesRegex(ValueError,'click_helper_receipt_missing'):
                            self.observed(replay)
                elif name=='record_and_poll':
                    widths.append(self.observed(replay))
                    outer.append(old[1]-old[0])
        self.assertTrue(widths,'no original helper receipt was accepted')
        # These are descriptive statistics for a fixed bench sequence. Keep
        # refused slots and scheduling outliers; never rerun them as replacements.
        print(json.dumps({'arms':counts,
                          'witness_width_us':{'min':min(widths),'median':statistics.median(widths),'max':max(widths)},
                          'original_width_us':[min(outer),max(outer)],'software_budget_us':SOFTWARE_BUDGET_US,
                          'trials_within_software_budget':sum(w<=SOFTWARE_BUDGET_US for w in widths)}),flush=True)

    def test_ambiguous_second_pair_is_not_timing_evidence(self):
        replay = self.replay(iterations=2)
        self.assertEqual(len(replay[0]),4)
        with self.assertRaisesRegex(ValueError,'not_one_matching_button_pair'):
            self.observed(replay)

    def test_unrelated_button_is_not_timing_evidence(self):
        replay = self.replay(unrelated=True)
        self.assertEqual([event.button for event in replay[0]],[1,1,3,3])
        with self.assertRaisesRegex(ValueError,'not_one_matching_button_pair'):
            self.observed(replay)

    def test_observer_preserves_the_delivered_pair(self):
        without = self.replay(observe=False,poll=False)
        with_witness = self.replay()
        self.assertEqual(without[0],with_witness[0])
        self.assertEqual(without[0],[Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)])

    def test_existing_guard_refusal_emits_no_buttons(self):
        events,readings,old = self.replay(change_view=True)
        self.assertEqual((events,old),([],None))
        self.assertTrue(all(row.state == 0 for row in readings))

    def test_delayed_polling_does_not_invent_a_narrow_release(self):
        observed,_,_ = self.replay(skip_poll=True)
        self.assertEqual(observed,[Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)])
        events,readings,old = self.bracket_fixture()
        delayed = [readings[0],readings[1],readings[-1]]
        low,high = bracket(events,delayed,self.target,old)
        self.assertEqual((low,high),(1_001_000,1_084_000))
        self.assertGreater(high-low,SOFTWARE_BUDGET_US)

    def bracket_fixture(self):
        x,y = self.target
        events = [Button(PRESS,1,x,y,0),Button(RELEASE,1,x,y,BUTTON1)]
        readings = [Reading(a*1000,b*1000,x,y,state) for a,b,state in (
            (999_000,999_100,0),(1_001_000,1_001_100,BUTTON1),(1_054_000,1_054_050,BUTTON1),
            (1_055_000,1_055_180,0),(1_083_000,1_084_000,0))]
        return events,readings,(1_000_000,1_055_200)

    def test_missing_evidence_and_unexpected_location_refuse(self):
        events,readings,old = self.bracket_fixture()
        self.assertEqual(bracket(events,readings,self.target,old),(1_054_000,1_055_180))
        with self.assertRaisesRegex(ValueError,'click_helper_receipt_missing'):
            bracket(events,readings,self.target,None)
        for changed in (events[:1],events[1:],events+[events[-1]],events[:1]+[events[-1]._replace(x=events[-1].x+1)]):
            with self.assertRaisesRegex(ValueError,'not_one_matching_button_pair'):
                bracket(changed,readings,self.target,old)
        only_clear = [r for r in readings if r.state == 0]
        with self.assertRaisesRegex(ValueError,'press_and_following_clear_not_observed'):
            bracket(events,only_clear,self.target,old)
        with self.assertRaisesRegex(ValueError,'pointer_envelope_unverified'):
            bracket(events,readings[:1],self.target,old)
        shifted = [r._replace(x=r.x+1) if r.state else r for r in readings]
        with self.assertRaisesRegex(ValueError,'pointer_target_changed'):
            bracket(events,shifted,self.target,old)


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--record-fixture':
        record_stream(int(sys.argv[2]))
    else:
        unittest.main(verbosity=2)
