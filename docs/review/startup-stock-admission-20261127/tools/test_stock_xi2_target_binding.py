#!/usr/bin/env python3
"""Exercise live-card target receipts and XI2 binding in an isolated Xvfb fixture."""

from contextlib import ExitStack
import ctypes as C
import json
from pathlib import Path
import re
import runpy
import statistics
import subprocess
import unittest


HERE = Path(__file__).resolve().parent
XI2 = runpy.run_path(str(HERE/'test_stock_xi2_release_witness.py'))
FIXTURE = XI2['FIXTURE']
CLOCK = runpy.run_path(str(HERE/'release_event_clock.py'))
require, check_raw_pair, bound_pair = (XI2[key] for key in ('require','check_raw_pair','bound_pair'))
P,I,U,L = (FIXTURE[key] for key in ('P','I','U','L'))
Button, TimedButton = (FIXTURE[key] for key in ('Button','TimedButton'))
RawButton, Pointer = (XI2[key] for key in ('RawButton','Pointer'))
PRESS,RELEASE,BUTTON1 = (FIXTURE[key] for key in ('PRESS','RELEASE','BUTTON1'))
SLOT = '0123456789abcdef'
TARGET_ROW = re.compile(rb'\AXI2_TARGET_V1 ([a-f0-9]{16}) (\d{1,4}) (\d{1,4}) (\d{1,16}) (\d{1,16}) (\d{1,10}) (\d{1,10})\n\Z')


def change(source,old,new):
    require(source.count(old)==1, 'unexpected retained helper source')
    return source.replace(old,new,1)


def generate(source):
    """Only a fixture variant: keep the original input calls and safety checks."""
    source = ('''#ifndef AIDOKU_TEST_FRAME
#error Target-receipt variant is for the isolated framebuffer fixture only
#endif
'''+source)
    source = change(source, 'static int pointer(Display *display, struct point *position, unsigned buttons) {',
                    '''static int pointer_window(Display *display, struct point *position, unsigned buttons,
                          unsigned long *seen_root, unsigned long *seen_child) {''')
    source = change(source, '''    return XQueryPointer(display,XDefaultRootWindow(display),&root,&child,&position->column,&position->row,
                         &local_column,&local_row,&mask) && !(mask & 0xff) && (mask & 0x1f00)==buttons;
}

static int at(Display *display, struct point target, unsigned buttons) {
    struct point position;
    return pointer(display,&position,buttons) && position.column==target.column && position.row==target.row;
}''', '''    if (!XQueryPointer(display,XDefaultRootWindow(display),&root,&child,&position->column,&position->row,
                       &local_column,&local_row,&mask) || (mask & 0xff) || (mask & 0x1f00)!=buttons)
        return 0;
    if (seen_root) *seen_root=root;
    if (seen_child) *seen_child=child;
    return 1;
}

static int pointer(Display *display, struct point *position, unsigned buttons) {
    return pointer_window(display,position,buttons,NULL,NULL);
}

static int at_window(Display *display, struct point target, unsigned buttons,
                     unsigned long *root, unsigned long *child) {
    struct point position;
    return pointer_window(display,&position,buttons,root,child) &&
        position.column==target.column && position.row==target.row;
}''')
    source = change(source, '''    if (argc!=3 || (strcmp(argv[1],"match") && strcmp(argv[1],"tap"))) fail("unexpected_tap_mode");''',
                    '''    if ((argc==3 && strcmp(argv[1],"match")) || (argc==4 && strcmp(argv[1],"tap")) ||
        (argc!=3 && argc!=4)) fail("unexpected_tap_mode");
    if (argc==4 && (strlen(argv[3])!=16 || strspn(argv[3],"0123456789abcdef")!=16)) fail("fixture_slot_invalid");''')
    source = change(source, '''    if (check.column!=target.column || check.row!=target.row || !at(display,target,0)) fail("changed_click_target");''',
                    '''    unsigned long before_root=0, before_child=0, after_root=0, after_child=0;
    if (check.column!=target.column || check.row!=target.row ||
        !at_window(display,target,0,&before_root,&before_child)) fail("changed_click_target");''')
    source = change(source, '''    int clear=at(display,target,0);''',
                    '''    int clear=at_window(display,target,0,&after_root,&after_child);''')
    return change(source, '''    printf("%"PRIu64" %"PRIu64"\\n",pair_before,pair_after);''',
                  '''    if (!before_root || !before_child || before_root!=after_root || before_child!=after_child)
        fail("fixture_target_window_changed");
    printf("XI2_TARGET_V1 %s %d %d %"PRIu64" %"PRIu64" %lu %lu\\n",argv[3],target.column,target.row,
           pair_before,pair_after,before_root,before_child);''')


def target_receipt(code, raw, stderr, slot, target, root, child):
    if code != 0:
        require(not raw and re.fullmatch(rb'refused [a-z_]+\n',stderr), 'unexpected helper result')
        raise ValueError(stderr.decode('ascii').strip().removeprefix('refused '))
    match = TARGET_ROW.fullmatch(raw)
    require(match is not None and not stderr, 'malformed_target_receipt')
    require(match[1] == slot.encode('ascii'), 'target_receipt_wrong_slot')
    x,y,start,end,seen_root,seen_child = map(int,match.groups()[1:])
    require((x,y) == target and (seen_root,seen_child) == (root,child) and 0 < child <= 0xffffffff
            and 0 < root <= 0xffffffff and root != child, 'target_receipt_wrong_card_or_window')
    return start,end


def candidate_release_bounds(raw, pointer, helper, before, after):
    check_raw_pair(raw,helper,pointer)
    model = {'stamp_span_ns':FIXTURE['BENCH_STAMP_SPAN_NS'], 'rate_error_ppm':FIXTURE['BENCH_RATE_ERROR_PPM']}
    press,release = [CLOCK['event_bounds'](e.server_ms,before,after,**model) for e in raw]
    start,end = helper[0]*1000,(helper[1]+1)*1000
    require(before[-1].received_ns <= start and end <= after[0].sent_ns and
            all(a <= end and start <= b for a,b in (press,release)), 'raw_events_outside_owned_click')
    # The independent test recipient may validate this offline, but it does
    # not participate in target/slot parsing or in the clock bound.
    return release


class TargetBinding(FIXTURE['GuardedClickFixture']):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.x,cls.xi = XI2['api']()
        for lib,name,result,args in (
                (cls.x,'XGrabPointer',I,[P,L,I,U,I,I,L,L,L]), (cls.x,'XUngrabPointer',I,[P,L])):
            fn = getattr(lib,name)
            fn.restype,fn.argtypes = result,args
        cls.instrumented = [*cls.click[:-3],FIXTURE['KIT']/'target-fixture-input','tap',cls.guard,SLOT]

    def replay_target(self, *, variant=True, moved=False, change_view=False, grab=False, cover=False,
                      record_clock=False, slot=SLOT, after_delivery=None):
        frame = self.frame.copy()
        target = self.target
        if moved:
            x,y = 623,989
            frame.paste(255,(270,445,510,765))
            frame.paste(self.frame.crop((270,445,510,765)),(x,y))
            target = (target[0]+x-270,target[1]+y-445)
        if change_view:
            frame.putpixel((610,2442),255)
        self.model.write_bytes(frame.tobytes())
        x = self.x
        with ExitStack() as stack:
            library = stack.enter_context(FIXTURE['display'](x))
            root = x.XDefaultRootWindow(library)
            col,row = target
            child = x.XCreateSimpleWindow(library,root,col-160,row-160,320,320,0,0,0)
            require(bool(child),'fixture recipient window unavailable')
            x.XSelectInput(library,child,(1<<2)|(1<<3))
            x.XMapWindow(library,child)
            x.XSync(library,0)
            if grab or cover:
                other = stack.enter_context(FIXTURE['display'](x))
                left,top = (col-160,row-160) if cover else (20,170)
                window = x.XCreateSimpleWindow(other,root,left,top,320,320,0,0,0)
                require(bool(window),'fixture foreign window unavailable')
                x.XSelectInput(other,window,(1<<2)|(1<<3))
                x.XMapWindow(other,window)
                x.XSync(other,0)
                # This is a fault injector on the disposable display, never
                # an observer action. owner_events=False sends the pair here.
                if grab:
                    require(x.XGrabPointer(other,window,0,(1<<2)|(1<<3),1,1,0,0,0)==0,'fixture grab failed')
                    stack.callback(x.XUngrabPointer,other,0)
            watch = stack.enter_context(FIXTURE['display'](x))
            observer = XI2['Observer'](x,self.xi,watch,root)
            if record_clock:
                clock = FIXTURE['ServerClock'](CLOCK['Probe'])
                read_clock = clock.bind(watch)
                before = read_clock()
            args = [*self.instrumented[:-1],slot] if variant else self.click
            run = subprocess.run(args,cwd=self.work,capture_output=True,timeout=8)
            if record_clock:
                after = read_clock()
            else:
                clock,before,after = None,None,None
            raw = observer.finish()
            delivered = FIXTURE['recipient_events'](x,library,root,child)
            diverted = FIXTURE['recipient_events'](x,other,root,window) if grab or cover else []
            if after_delivery is not None:
                after_delivery(delivered)
            return run,raw,observer.pointer,delivered,diverted,target,root,child,clock,before,after

    def test_receipt_candidate_preserves_guarded_pair(self):
        arms = {name:{'trials':0,'helper_refusals':0} for name in ('original','target_receipt')}
        verdicts, widths, verified_targets = {}, [], 0
        for pair in range(12):
            for variant in ((False,True) if pair%2==0 else (True,False)):
                run,raw,pointer,core,_,target,root,child,clock,before,after = self.replay_target(variant=variant,record_clock=variant)
                arm = arms['target_receipt' if variant else 'original']
                arm['trials'] += 1
                self.assertEqual([e.button for e in core],[Button(PRESS,1,*target,0),Button(RELEASE,1,*target,BUTTON1)])
                if (run.returncode,run.stdout,run.stderr)==(2,b'',b'refused unconfirmed_click_pair\n'):
                    arm['helper_refusals'] += 1
                    continue
                if not variant:
                    receipt = self.helper_receipt((run.returncode,run.stdout,run.stderr),False)
                    self.assertEqual(bound_pair(raw,core,target,receipt,pointer),core[1].server_ms)
                    continue
                receipt = target_receipt(run.returncode,run.stdout,run.stderr,SLOT,target,root,child)
                self.assertEqual(bound_pair(raw,core,target,receipt,pointer),core[1].server_ms)
                verified_targets += 1
                try:
                    clock.check_model()
                    low,high = candidate_release_bounds(raw,pointer,receipt,before,after)
                except ValueError as exc:
                    err = str(exc)
                    verdicts[err] = verdicts.get(err,0)+1
                    continue
                widths.append((high-low+999)//1000)
        self.assertTrue(widths,'no bound sample in the isolated clock model')
        print(json.dumps({'arms':arms,'verified_fixture_targets':verified_targets,
                          'target_receipt_timing_bound':len(widths),'clock_refusals':verdicts,
                          'fixture_release_width_us':[min(widths),statistics.median(widths),max(widths)]}),flush=True)

    def test_receipt_uses_live_relocated_card_not_locator_coordinates(self):
        run,raw,pointer,core,_,target,root,child,*_ = self.replay_target(moved=True)
        self.assertNotEqual(target,self.target)
        receipt = target_receipt(run.returncode,run.stdout,run.stderr,SLOT,target,root,child)
        self.assertEqual(bound_pair(raw,core,target,receipt,pointer),core[1].server_ms)
        with self.assertRaisesRegex(ValueError,'target_receipt_wrong_card_or_window'):
            target_receipt(run.returncode,run.stdout,run.stderr,SLOT,self.target,root,child)

    def test_footers_and_wrong_slots_do_not_dispatch(self):
        for opts,reason in (({'change_view':True},'library_footer_changed'),({'slot':'old-slot'},'fixture_slot_invalid')):
            run,raw,_,core,_,target,root,child,*_ = self.replay_target(**opts)
            self.assertEqual((raw,core,run.stdout),([],[],b''))
            with self.assertRaisesRegex(ValueError,reason):
                target_receipt(run.returncode,run.stdout,run.stderr,SLOT,target,root,child)

    def test_other_window_at_card_position_is_detected(self):
        run,raw,_,core,diverted,target,root,child,*_ = self.replay_target(cover=True)
        self.assertEqual((len(raw),len(core),len(diverted)),(2,0,2))
        with self.assertRaisesRegex(ValueError,'target_receipt_wrong_card_or_window'):
            target_receipt(run.returncode,run.stdout,run.stderr,SLOT,target,root,child)

    def test_existing_grab_can_divert_a_valid_raw_and_target_receipt(self):
        run,raw,pointer,core,diverted,target,root,child,clock,before,after = self.replay_target(grab=True,record_clock=True)
        receipt = target_receipt(run.returncode,run.stdout,run.stderr,SLOT,target,root,child)
        check_raw_pair(raw,receipt,pointer)
        self.assertEqual((len(core),len(diverted)),(0,2))
        self.assertEqual([e.server_ms for e in raw],[e.server_ms for e in diverted])
        # The clock check uses the same fixed Xvfb model as the companion
        # replay, not the timestamp of an observer callback. Whether or not
        # the clock model passes, the recipient mismatch is decisive.
        try:
            clock.check_model()
            candidate_release_bounds(raw,pointer,receipt,before,after)
        except ValueError as exc:
            if str(exc) != 'bench_stamp_span_not_verified_at_anchors':
                raise
        with self.assertRaisesRegex(ValueError,'core_target_or_button_state_not_verified'):
            bound_pair(raw,core,target,receipt,pointer)

    def test_slot_and_envelope_refuse_replayed_evidence(self):
        row = b'XI2_TARGET_V1 0123456789abcdef 390 605 1000000 1055000 200 300\n'
        self.assertEqual(target_receipt(0,row,b'',SLOT,(390,605),200,300),(1_000_000,1_055_000))
        for text,reason in ((row+row,'malformed_target_receipt'),(row[:-1],'malformed_target_receipt'),
                            (row.replace(SLOT.encode(),b'f'*16),'target_receipt_wrong_slot')):
            with self.subTest(reason=reason):
                with self.assertRaisesRegex(ValueError,reason):
                    target_receipt(0,text,b'',SLOT,(390,605),200,300)
        def at(ms,microseconds):
            n = microseconds*1000
            return CLOCK['Probe'](ms,n,n+1000)
        before = (at(990,990_000),at(995,995_000))
        after = (at(1090,1_090_000),at(1095,1_095_000))
        pointer = Pointer(2,4)
        stale = [RawButton(XI2['RAW_PRESS'],1,1020,*pointer),RawButton(XI2['RAW_RELEASE'],1,1070,*pointer)]
        with self.assertRaisesRegex(ValueError,'raw_events_outside_owned_click'):
            candidate_release_bounds(stale,pointer,(1_000_000,1_055_000),before,after)


if __name__ == '__main__':
    import sys
    if len(sys.argv)==2 and sys.argv[1]=='--generate-fixture':
        sys.stdout.write(generate(sys.stdin.read()))
    else:
        unittest.main(verbosity=2)
