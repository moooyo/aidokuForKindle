#!/usr/bin/env python3
"""Derive a single app bind from v4's single launcher bind. No new input verbs."""

from pathlib import Path
import runpy
import subprocess


HERE = Path(__file__).resolve().parent
PARSER = runpy.run_path(str(HERE / 'gui_phase_report.py'))
reversible = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))['reversible']
DIAGNOSTIC = 'gui-phases-v1'
OPERATOR = 'stock-admission-gui-v2'
WORKSPACE = 'aidoku-stock-gui-'
SELECTED = 'trace-program.elf'
RESTORED = 'STOCK_GUI_PROGRAM_RESTORED'
TARGET_REASONS = ('target_native_owner', 'target_stock_library', 'target_artwork_or_receipt', 'target_readback_unverified')
TARGET_GUARD = r'''target_before_program() (
    no_overlay || fail target_readback_unverified
    if answer=$(sh "$stage/input/dispatch.sh" target "$label" "$name" 2>&1); then
        [ "$answer" = unique_library_artwork ] || fail target_readback_unverified
    else
        case "${answer##*
}" in
            'refused tile_native_owner') fail target_native_owner;;
            'refused selected_library') fail target_stock_library;;
            'refused verify_tile') fail target_artwork_or_receipt;;
            *) fail target_readback_unverified;;
        esac
    fi
    line "$out/unique-tile" "$name" || fail target_readback_unverified
)

'''


def order_before_mount(text):
    return reversible(text, (
        ('run_slot() {\n', TARGET_GUARD + 'run_slot() {\n'),
        ('    sh "$stage/input/dispatch.sh" target "$label" "$name" >/dev/null || fail unique_stock_card\n',
         '    target_before_program\n    bind_program || fail program_bind\n'),
        ('bind_program || fail program_bind\nrun_slot control-01\n', 'run_slot control-01\n'),
    ))


def export_awk():
    fields = ' '.join(PARSER['PHASE_FIELDS'])
    return r'''
BEGIN { count=split("@FIELDS@", keys, " ") }
/^aidoku: startup_library_submitted( |$)/ { submit=NR }
/^aidoku: gui-phase/ {
    if (++seen!=1 || NR!=submit+1 || $3!="v1" || NF!=count+3 || length($0)>2048) { bad=1; exit 1 }
    for (i=1;i<=count;i++) {
        prefix=keys[i] "="; cell=$(i+3);
        if (index(cell,prefix)!=1) { bad=1; exit 1 }
        v=substr(cell,length(prefix)+1);
        if (i==1 && v!=gui) { bad=1; exit 1 }
        if (keys[i]=="mode") {
            if (v!="fixed" && v!="automatic") { bad=1; exit 1 }
        } else if (v !~ /^[1-9][0-9]*$/ || length(v)>15) { bad=1; exit 1 }
        line=line " " cell;
    }
}
END { if (bad || seen!=1) exit 1; print "STOCK_GUI_PHASE v1" line }
'''.replace('@FIELDS@', fields)


def adapt_v4(data, kind):
    text = data.decode('ascii')
    header = f'# AIDOKU_GENERATION_STOCK {kind}: '
    if header + OPERATOR + ';' not in text.splitlines()[1]:
        raise ValueError('Unexpected base operator')
    if kind == 'locator':
        return data
    a = text.index('launcher_mount_id() (\n')
    b = text.index('register_snapshot() (\n', a)
    old = text[a:b]
    new = old.replace('$home/launch.sh', '$app').replace('trace-launch.sh', SELECTED)
    new = new.replace('$stage/reference/aidoku/launch.sh', '$stage/reference/program.elf')
    new = reversible(new, (
        ('        stamp=$(identity "$app") && line "$state/launcher-original" "$stamp" &&\n'
         '        cmp -s "$app" "$stage/reference/program.elf" || exit 1\n',
         '        stamp=$(identity "$app") && line "$state/launcher-original" "$stamp" &&\n'
         '        installed_program_matches || exit 1\n'),
        ('    stock_original || exit 1\n', '    stock_original && inspect_owned_tap || exit 1\n'),
    ))
    start = text.index('    phase_rows=$(printf', text.index('run_slot() {\n'))
    end = text.index('    emit_file trace ', start)
    text = reversible(text, (
        (old, new),
        ('    worker=$3 gui_birth=$2 worker_birth=$4\n', '    gui=$1 worker=$3 gui_birth=$2 worker_birth=$4\n'),
        ('        require_traced_launcher "/proc/$waiter/mountinfo" || exit 1\n',
         '        require_traced_launcher "/proc/$waiter/mountinfo" &&\n'
         '        cmp -s "/proc/$waiter/root$home/launch.sh" "$stage/reference/aidoku/launch.sh" || exit 1\n'),
        (text[start:end], f'''    phase_row=$(printf '%s\\n' "$delta" | awk -v gui="$gui" '{export_awk()}') || fail gui_phase_export
    printf 'STOCK_GUI_BIND %s %s\\n' "$name" "$gui"
    printf '%s\\n' "$phase_row"
'''),
        ('regular "$stage/trace-launch.sh" && chmod 755 "$stage/trace-launch.sh" || fail launcher_stage',
         f'regular "$stage/{SELECTED}" && chmod 755 "$stage/{SELECTED}" || fail program_stage'),
        ("printf 'STOCK_PROGRAM_IDENTICAL\\n'", f"printf '{RESTORED}\\n'"),
    ))
    # Use distinct typed records everywhere, including interrupted recovery.
    for a, b in (
        ('launcher_mount_id', 'program_mount_id'), ('launcher_mount_only', 'program_mount_only'),
        ('read_launcher_mount', 'read_program_mount'), ('bind_launcher', 'bind_program'),
        ('require_traced_launcher', 'require_traced_program'), ('restore_launcher', 'restore_program'),
        ('launcher-bind-intent', 'program-bind-intent'), ('launcher-mount-id', 'program-mount-id'),
        ('launcher-source', 'program-source'), ('launcher-original', 'program-original'),
        ('fail launcher_bind', 'fail program_bind'), ('fail launcher_restore', 'fail program_restore'),
        ('restored launcher and original installation', 'restored program and original installation'),
    ):
        text = text.replace(a, b)
    text = order_before_mount(text)
    encoded = text.encode('ascii')
    if not (len(encoded) < 65536 and encoded.count(b'mount -o bind ') == 1
            and encoded.count(b'&& umount ') == 1 and encoded.count(b'input/dispatch.sh" tap ') == 1
            and f'mount -o bind "$stage/{SELECTED}" "$app"' in text
            and '&& umount "$app"' in text and 'trace-launch.sh' not in text):
        raise ValueError('The app diagnostic has more than the approved mutation surface')
    subprocess.run(['sh', '-n'], input=encoded, check=True)
    return encoded
