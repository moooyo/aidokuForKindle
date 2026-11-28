#!/usr/bin/env python3
"""Ask whether the existing stock visit proof can identify which click caused it."""

import os
from pathlib import Path
import re
import runpy
import shlex
import signal
import subprocess
import time
import unittest


HERE = Path(__file__).resolve().parent
TARGET = runpy.run_path(str(HERE/'test_stock_xi2_target_binding.py'))
FIXTURE = TARGET['FIXTURE']
XI2 = TARGET['XI2']
Button, PRESS, RELEASE, BUTTON1 = (TARGET[k] for k in ('Button','PRESS','RELEASE','BUTTON1'))
SLOT = TARGET['SLOT']
DOCUMENT = HERE/'source/packaging/kindle/document-launcher.sh'
BOOT = '11111111-2222-3333-4444-555555555555'
NONCE = 'b'*32
CASE = 'control-01'


def functions(source, names):
    parts = []
    for name in names.split():
        pattern = rf'^{name}\(\) (?:\{{[^\n]*\}}|\{{\n.*?^\}}|\(\n.*?^\))$'
        item, = re.findall(pattern, source, re.M | re.S)
        parts.append(item)
    return '\n'.join(parts)+'\n'


def assign(**paths):
    return '\n'.join(name+'='+shlex.quote(str(path)) for name,path in paths.items())+'\n'


# A bounded stand-in for the four long-lived processes. Ground truth stays
# in the test recipient/driver; nothing in this tree carries a click token.
CHAIN = r'''
case "$1" in
    --outside|--library)
        AIDOKU_MANAGED_LIBRARY=1; export AIDOKU_MANAGED_LIBRARY
        setsid sh "$launcher" --foreground >>"$worker_log" 2>&1 </dev/null &
        wait "$!" ;;
    --foreground)
        mkdir -m 700 "$lock"
        printf '%s\n' "$$" >"$lock/pid"
        printf '%s\n' "$nonce" >"$lock/nonce"
        printf '1:%s\n' "$nonce" >"$lock/generation"
        printf '0\n' >"$lock/epoch"
        printf 'aidoku: Launcher worker started (pid=%s).\n' "$$" >&2
        sh "$launcher" --runner &
        status=0; wait "$!" || status=$?
        printf 'aidoku: Launcher worker exited with status %s.\n' "$status" >&2
        exit "$status" ;;
    --runner)
        "$home/app/aidoku" --kindle --device scribe --data-dir "$home/data" &
        gui=$!
        printf '%s\n' "$gui" >"$lock/application-pid"
        printf '%s\n' "$gui" >"$lock/runner-command"
        printf 'active\n' >"$lock/phase"
        wait "$gui" ;;
    *) exit 2 ;;
esac
'''


class Attribution(FIXTURE['GuardedClickFixture']):
    @classmethod
    def setUpClass(cls):
        super().setUpClass()
        cls.x,cls.xi = XI2['api']()
        for name,result,args in (
                ('XGrabPointer',FIXTURE['I'],[FIXTURE['P'],FIXTURE['L'],FIXTURE['I'],FIXTURE['U'],FIXTURE['I'],FIXTURE['I'],
                                              FIXTURE['L'],FIXTURE['L'],FIXTURE['L']]),
                ('XUngrabPointer',FIXTURE['I'],[FIXTURE['P'],FIXTURE['L']])):
            fn = getattr(cls.x,name)
            fn.restype,fn.argtypes = result,args
        cls.instrumented = [*cls.click[:-3],FIXTURE['KIT']/'target-fixture-input','tap',cls.guard,SLOT]

    # Reuse the exact XI2 fixture's generated helper and redirecting delivery,
    # but not any of its tests. The callback below models the two launch causes.
    replay_target = TARGET['TargetBinding'].replay_target

    def setUp(self):
        base = self.work/self._testMethodName
        base.mkdir()
        self.home,self.state,self.lock = base/'aidoku',base/'state',base/'lock'
        self.stage = base/f'.aidoku-native-{SLOT}'
        self.log = self.home/'data/logs/launcher.log'
        self.out = self.state/'out'/CASE
        for path in (self.home/'app',self.log.parent,self.out,self.stage):
            path.mkdir(parents=True)
        self.state.chmod(0o700)
        self.boot = base/'boot'
        self.boot.write_text(BOOT+'\n')
        for name, data in (('owner',SLOT),('mode','stock'),('kind','measure'),('boot',BOOT),('current',CASE),
                           ('active-slot',CASE),('tap-intent',CASE),('launcher-bind-intent',SLOT),('armed',SLOT)):
            (self.state/name).write_text(data+'\n')
        for name in ('origin','dispatched'):
            (self.out/name).write_text('stock-tap\n')
        (self.stage/'owner').write_text(SLOT+'\n')
        self.launcher = self.home/'launch.sh'
        self.launcher.write_text('#!/bin/sh\nset -efu\n'+assign(launcher=self.launcher,home=self.home,lock=self.lock,nonce=NONCE)+CHAIN)
        self.document = base/'Aidoku.sh'
        document = DOCUMENT.read_text()
        self.assertEqual(document.count('/mnt/us/aidoku'),3,'unexpected document entry source')
        self.document.write_text(document.replace('/mnt/us/aidoku',shlex.quote(str(self.home))))
        self.app = self.home/'app/aidoku'
        # Only the owned launcher-shaped file is mounted, inside the disposable
        # toolchain mount namespace. No host files or real device paths change.
        fixture_launch = self.stage/'trace-launch.sh'
        fixture_launch.write_bytes(self.launcher.read_bytes())
        subprocess.run(['mount','--bind',str(fixture_launch),str(self.launcher)],check=True,timeout=3)
        self.addCleanup(subprocess.run,['umount',str(self.launcher)],check=True,timeout=3)
        self.mount_id, = [line.split()[0] for line in Path('/proc/self/mountinfo').read_text().splitlines()
                          if line.split()[4] == str(self.launcher)]
        (self.state/'launcher-mount-id').write_text(self.mount_id+'\n')
        stamp = subprocess.check_output(['stat','-c','%d:%i:%u:%g:%a:%s:%y:%z',str(fixture_launch)],timeout=3)
        (self.state/'launcher-source').write_bytes(stamp)
        self.log.write_text('aidoku: Launcher worker started (pid=12345).\naidoku: Launcher worker exited with status 0.\n')
        log = self.log.stat()
        (self.out/'log-before').write_text(f'{log.st_dev}:{log.st_ino} {log.st_size}\n')
        self.shell = base/'check.sh'
        self.install_app()
        self.process = None
        self.source = None
        self.rate = os.sysconf('SC_CLK_TCK')
        self.stage_evidence = runpy.run_path(str(HERE/'stage_evidence.py'))

    def install_app(self):
        # The real /proc exe and cmdline checks need an actual ELF, not a
        # shebang. This tiny app only models a native Library SEND and exit.
        source = self.app.with_suffix('.c')
        source.write_text(r'''
#define _POSIX_C_SOURCE 200809L
#define _GNU_SOURCE
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <time.h>

static volatile sig_atomic_t stopped;
static void done(int sig) { (void)sig; stopped=1; }
int main(void) {
    struct sigaction action = {0};
    action.sa_handler=done;
    if (sigaction(SIGTERM,&action,NULL)) return 3;
    struct timespec tick;
    if (clock_gettime(CLOCK_BOOTTIME,&tick)) return 4;
    fprintf(stderr,"aidoku: startup_library_submitted boottime_us=%lld sequence=1 marker=1 layout=large library=empty grid=empty\n",
            (long long)tick.tv_sec*1000000+tick.tv_nsec/1000);
    for (int i=0;i<800 && !stopped;i++) {
        struct timespec delay={0,10000000};
        if (nanosleep(&delay,NULL) && errno!=EINTR) return 5;
    }
    if (!stopped) return 6;
    fprintf(stderr,"aidoku: Catalog notification completed.\n");
    return 0;
}
''')
        subprocess.run(['cc','-std=c11','-Wall','-Wextra','-Werror',str(source),'-o',str(self.app)],check=True,timeout=8)

    def start_visit(self, cause, *, mode='--library', matching_log=True):
        self.assertIsNone(self.process)
        self.source = cause  # Independent fixture ground truth; not exposed to the predicates.
        worker_log = self.log if matching_log else self.log.with_name('other.log')
        entry = ['sh',str(self.document)] if mode=='--library' else ['sh',str(self.launcher),mode]
        env = dict(os.environ,worker_log=str(worker_log))
        self.process = subprocess.Popen(entry,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True)
        self.addCleanup(self.end_visit)
        until = time.monotonic()+3
        while time.monotonic() < until:
            # Wait for the ELF's handler and fixture submission, not just PID publication.
            if ((self.lock/'phase').is_file() and worker_log.is_file() and
                    b' startup_library_submitted ' in worker_log.read_bytes()):
                return
            if self.process.poll() is not None:
                self.fail('fixture process exited before starting')
            time.sleep(.005)
        self.fail('fixture never became active')

    def end_visit(self):
        if self.process.poll() is None:
            # The entire tree was spawned by this fixture into a private group.
            pid = self.lock/'application-pid'
            worker = self.lock/'pid'
            if pid.is_file() and worker.is_file():
                try:
                    app = int(pid.read_text())
                    if (Path(f'/proc/{app}/exe').resolve(strict=True)==self.app and
                            os.getpgid(app)==int(worker.read_text())):
                        os.kill(app,signal.SIGTERM)
                except (FileNotFoundError,ProcessLookupError):
                    pass
            try:
                return self.process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                if worker.is_file():
                    # Do not signal a different process group if the fixture
                    # worker exited or the private PID record became stale.
                    pid = int(worker.read_text())
                    try:
                        if (Path(f'/proc/{pid}/cmdline').read_bytes() ==
                                b'sh\0'+os.fsencode(self.launcher)+b'\0--foreground\0' and os.getpgid(pid)==pid):
                            os.killpg(pid,signal.SIGKILL)
                    except (FileNotFoundError,ProcessLookupError):
                        pass
                os.killpg(self.process.pid,signal.SIGKILL)
                self.process.wait(timeout=2)
                raise
        return self.process.returncode

    def gate(self, command):
        measure = (HERE/'measure-template.sh').read_text()
        selected = functions(measure, '''absent plain regular directory number pid identity inode line lock_line
            same_boot current_boot_is state_owned stage_owned proc_row argv_is no_reader launcher_mount_id
            launcher_mount_only read_launcher_mount require_traced_launcher case_path worker_log owned_app read_sample''')
        # Verify the exact generated check; model only the no-other-reader
        # observation because all clients here are disposable fixture processes.
        text = ('#!/bin/sh\nset -efu\n'+assign(home=self.home,state=self.state,stage=self.stage,lock=self.lock,
                 boot=self.boot,expected_boot=BOOT,label=SLOT,mode='stock',kind='measure',log=self.log,
                 app=self.app,data=self.home/'data')+selected
                + (HERE/'stock_lock_fence.sh').read_text() + (HERE/'stock_tap_recovery.sh').read_text()
                + '\nno_reader() { :; }\n'
                + 'put() { (set -C; printf \'%s\\n\' "$2" >"$1"); }\n')
        old = '''[ -d "$lock" ] && [ ! -L "$lock" ] && tmp=$(readlink -f /tmp) &&
        [ "$(readlink -f "$lock")" = "$tmp/aidoku-launcher.lock" ]'''
        new = '''directory "$lock" && [ "$(readlink -f "$lock")" = "$lock" ]'''
        text = TARGET['change'](text,old,new)
        text += '''exec 9<"$state"
flock -n 9 || exit 1
current_boot_is && stock_lock_is_current || exit 1
'''+command+'\n'
        self.shell.write_text(text)
        return subprocess.run(['sh',str(self.shell)],capture_output=True,timeout=4)

    def verify_visit(self, helper):
        live = self.gate('issued_owned_tap && tuple=$(owned_app) && remember_visit "$state/out/control-01" "$tuple" && printf \'%s\\n\' "$tuple"')
        self.assertEqual((live.returncode,live.stderr),(0,b''),live)
        gui,gb,worker,wb,nonce,waiter,lb = live.stdout.decode('ascii').split()
        self.assertEqual(int(waiter), self.process.pid)
        self.assertEqual(nonce,NONCE)
        self.assertLessEqual(int(lb),int(wb))
        self.assertLessEqual(int(wb),int(gb))
        self.assertEqual(self.end_visit(),0)
        closed = self.gate('issued_owned_tap && bound_worker_exited "$state/out/control-01" && worker_log "$state/out/control-01" | read_sample '+worker)
        self.assertEqual((closed.returncode,closed.stderr),(0,b''),closed)
        send,seq,marker,library,grid = closed.stdout.decode('ascii').split()
        before,after = helper
        row = dict(release_before_us=before, release_after_us=after, library_send_us=int(send),
                   clock_ticks_per_second=self.rate, worker_birth_tick=int(wb), gui_birth_tick=int(gb))
        # Use the existing post-run birth ordering without replacing the
        # original broad release bracket by a guessed exact release time.
        self.stage_evidence['attribute'](row,None)
        self.assertEqual((seq,marker,library,grid),('1','1','empty','empty'))
        # The witnessed pair preceded even the entire waiter's birth bucket.
        self.assertGreaterEqual(int(lb)*1_000_000//self.rate,after)

    def visit_with_input(self, case):
        expected = [Button(PRESS,1,*self.target,0),Button(RELEASE,1,*self.target,BUTTON1)]

        def dispatch(delivered):
            self.assertEqual([e.button for e in delivered],expected if case=='delivered' else [])
            if case in ('delivered','competing'):
                # Preserve disjoint clock buckets even with a 10 ms proc tick.
                time.sleep(.025)
                self.start_visit(case)

        run,raw,pointer,core,diverted,target,root,child,*_ = self.replay_target(
            grab=case!='delivered', after_delivery=dispatch)
        helper = TARGET['target_receipt'](run.returncode,run.stdout,run.stderr,SLOT,target,root,child)
        XI2['check_raw_pair'](raw,helper,pointer)
        if case=='delivered':
            self.assertFalse(diverted)
            events = core
        else:
            self.assertFalse(core)
            events = diverted
        self.assertEqual([e.button for e in events],expected)
        self.assertEqual([e.server_ms for e in raw],[e.server_ms for e in events])
        if self.process is None:
            self.assert_live_refusal()
            return False
        self.assertEqual(self.source,case)
        self.verify_visit(helper)
        return True

    def assert_live_refusal(self):
        result = self.gate('issued_owned_tap && owned_app')
        self.assertEqual((result.returncode,result.stdout,result.stderr),(1,b'',b''))
        self.assertFalse((self.out/'bound-log-inode').exists())

    def test_delivered_pair_accepts_the_closed_process_chain(self):
        self.assertTrue(self.visit_with_input('delivered'))

    def test_diverted_pair_without_dispatch_refuses_process_binding(self):
        self.assertFalse(self.visit_with_input('diverted'))

    def test_diverted_pair_with_competing_dispatch_is_indistinguishable(self):
        # The actual attested button missed the Library. An independent request
        # to run the same entry is sufficient for all downstream gates.
        self.assertTrue(self.visit_with_input('competing'))

    def test_no_dispatch_does_not_make_a_visit(self):
        self.assert_live_refusal()

    def test_wrong_waiter_refuses_process_binding(self):
        self.start_visit('outside',mode='--outside')
        self.assert_live_refusal()

    def test_disconnected_log_refuses_process_binding(self):
        self.start_visit('foreign_log',matching_log=False)
        # Even a plausible log with this worker's marker is not the log
        # file descriptor that the isolated worker and GUI have open.
        self.log.write_bytes(self.log.with_name('other.log').read_bytes())
        self.assert_live_refusal()

    def test_second_launch_marker_refuses_process_binding(self):
        self.start_visit('ambiguous')
        with self.log.open('ab') as log:
            log.write(b'aidoku: Launcher worker started (pid=12345).\n')
        self.assert_live_refusal()


if __name__ == '__main__':
    unittest.main(verbosity=2)
