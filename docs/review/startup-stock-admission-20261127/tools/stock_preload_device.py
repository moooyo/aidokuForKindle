#!/usr/bin/env python3
"""Adapt the guarded one-card operator to the paired timing receipt."""

from pathlib import Path
import runpy
import subprocess


HERE = Path(__file__).resolve().parent
GUI = runpy.run_path(str(HERE / 'stock_gui_device.py'))
P = runpy.run_path(str(HERE / 'stock_preload_report.py'))
reversible, require = GUI['reversible'], P['require']
OPERATOR, DIAGNOSTIC, RESTORED = (P[k] for k in ('OPERATOR', 'DIAGNOSTIC', 'RESTORED'))
WORKSPACE = 'aidoku-stock-preload-'
SELECTED = 'trace-program.elf'


def export_awk():
    fields = ' '.join(P['GUI']['PHASE_FIELDS'])
    outer = ' '.join(P['P']['OUTER_ORDER'])
    return r'''
BEGIN { count=split("@FIELDS@", keys, " "); split("@OUTER@", outer, " ") }
function keep() { if (length($0)>2048 || ++n>22) { bad=1; exit 1 }; rows[n]=$0 }
function pos(v, limit) { return v ~ /^[1-9][0-9]*$/ && length(v)<=limit }
/^aidoku: launcher-diag/ {
    if (++marks>10 || $4!=outer[marks] || length($5)>17 ||
        $0 !~ /^aidoku: launcher-diag v1 [a-z_]+ [0-9]+\.[0-9][0-9]$/) { bad=1; exit 1 }
    keep()
}
/^aidoku: Launcher worker started/ {
    if (++starts!=1 || $0!="aidoku: Launcher worker started (pid=" worker ").") { bad=1; exit 1 }
    keep()
}
/^aidoku: Launcher worker exited/ {
    if (++ends!=1 || $0!="aidoku: Launcher worker exited with status 0.") { bad=1; exit 1 }
    keep()
}
/^aidoku: Startup portrait supervisor:/ {
    if (++modes!=1 || $0 !~ /^aidoku: Startup portrait supervisor: (shell|native)\.$/) { bad=1; exit 1 }
    keep()
}
/^aidoku: stock-preload-reader/ {
    if (++readers!=1 || NF!=6 || $3!="v1" || $4!=worker || $5!="1" || !pos($6,10) ||
        $0 !~ /^aidoku: stock-preload-reader v1 [1-9][0-9]* 1 [1-9][0-9]*$/) { bad=1; exit 1 }
    reader=$6
    keep()
}
/^aidoku: stock-preload-publisher/ {
    if (++pub>5 || NF!=9 || $3!="v1" || !pos($5,18) || $6!=worker || $7!="1" || $8!=reader || !pos($9,10) ||
        $4 !~ /^(rust_entry|session_aq2|session_aq1|session_legacy|sensor_present|sensor_fixed|calibration_checked|publisher_finishing)$/ ||
        $0 !~ /^aidoku: stock-preload-publisher v1 [a-z0-9_]+ [1-9][0-9]* [1-9][0-9]* 1 [1-9][0-9]* [1-9][0-9]*$/) { bad=1; exit 1 }
    keep()
}
/^aidoku: startup_library_submitted( |$)/ {
    if (submit || $0 !~ /^aidoku: startup_library_submitted boottime_us=[1-9][0-9]* sequence=[1-9][0-9]* marker=[1-9][0-9]* layout=large library=(empty|nonempty) grid=(empty|nonempty)$/) { bad=1; exit 1 }
    submit=NR
    keep()
}
/^aidoku: stock-preload-gui/ {
    if (++seen!=1 || NR!=submit+1 || $3!="v1" || NF!=count+3) { bad=1; exit 1 }
    checked="aidoku: stock-preload-gui v1"
    for (i=1;i<=count;i++) {
        prefix=keys[i] "="; cell=$(i+3);
        if (index(cell,prefix)!=1) { bad=1; exit 1 }
        v=substr(cell,length(prefix)+1);
        if (i==1 && v!=gui) { bad=1; exit 1 }
        if (keys[i]=="mode") {
            if (v!="fixed" && v!="automatic") { bad=1; exit 1 }
        } else if (!pos(v,15)) { bad=1; exit 1 }
        checked=checked " " cell
    }
    if ($0!=checked) { bad=1; exit 1 }
    keep()
}
/^aidoku: Catalog notification completed\.$/ { notify++;keep() }
END {
    if (bad || n!=22 || marks!=10 || starts!=1 || ends!=1 || modes!=1 || readers!=1 || pub!=5 ||
        !submit || seen!=1 || notify!=1) exit 1
    for(i=1;i<=n;i++) print "STOCK_PRELOAD_LOG " rows[i]
}
'''.replace('@FIELDS@', fields).replace('@OUTER@', outer)


def adapt_v4(data, kind):
    text = data.decode('ascii')
    require(kind in ('locator', 'measure') and f'# AIDOKU_GENERATION_STOCK {kind}: {OPERATOR};' in text.splitlines()[1],
            'Unexpected combined stock operator')
    if kind == 'locator':
        return data
    a = text.index('# Include only in the private, owned single-file diagnostic transaction.')
    b = text.index('register_snapshot() (\n', a)
    old = text[a:b]
    mounts = (HERE / 'stock_preload_mounts.sh').read_text(encoding='ascii') + '\n'
    a = text.index('    phase_rows=$(printf', text.index('run_slot() {\n'))
    b = text.index('    emit_file trace ', a)
    script = export_awk()
    require("'" not in script, 'Unexpected AWK quoting')
    text = reversible(text, (
        (old, mounts),
        ('    worker=$3 gui_birth=$2 worker_birth=$4\n',
         '    gui=$1 worker=$3 gui_birth=$2 worker_birth=$4 waiter=$6 waiter_birth=$7\n'),
        ('require_traced_launcher "/proc/$waiter/mountinfo" || exit 1\n',
         'require_traced_launcher "/proc/$waiter/mountinfo" &&\n'
         '        require_traced_launcher "/proc/$worker/mountinfo" || exit 1\n'),
        (text[a:b], f'''    phase_rows=$(printf '%s\\n' "$delta" | awk -v worker="$worker" -v gui="$gui" '{script}') || fail preload_phase_export
    printf 'STOCK_PRELOAD_BIND %s %s %s %s %s\\n' "$name" "$waiter" "$waiter_birth" "$worker" "$gui"
    printf '%s\\n' "$phase_rows"
'''),
        ("printf 'STOCK_PROGRAM_IDENTICAL\\n'", f"printf '{RESTORED.decode('ascii')}\\n'"),
        ('run_slot() {\n', GUI['TARGET_GUARD'] + 'run_slot() {\n'),
        ('    sh "$stage/input/dispatch.sh" target "$label" "$name" >/dev/null || fail unique_stock_card\n',
         '    target_before_program\n    bind_preload || fail preload_bind\n'),
        ('bind_launcher || fail launcher_bind\nrun_slot control-01\n', 'run_slot control-01\n'),
        ('regular "$stage/trace-launch.sh" && chmod 755 "$stage/trace-launch.sh" || fail launcher_stage\n',
         'for diagnostic in trace-launch.sh trace-program.elf; do\n'
         '    regular "$stage/$diagnostic" && chmod 755 "$stage/$diagnostic" || fail preload_stage\n'
         'done\n'),
    ))
    encoded = text.encode('ascii')
    require(len(encoded) < 65536 and encoded.count(b'mount -o bind ') == 1 and encoded.count(b'&& umount ') == 1
            and encoded.count(b'input/dispatch.sh" tap ') == 1 and 'target_before_program\n    bind_preload' in text,
            'Unexpected diagnostic mutation surface')
    subprocess.run(['sh', '-n'], input=encoded, check=True)
    return encoded
