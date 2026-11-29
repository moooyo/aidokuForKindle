#!/usr/bin/env python3
"""Build a reversible, standalone diagnostic from the real portrait discovery sources."""

import argparse
from pathlib import Path
import runpy
import tomllib


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'portrait_phase_sources.py'))
before, after = BASE['before'], BASE['after']
LAYER = Path('vendor/slint-backend-kindle/src')

DISCOVERY = (
    ('        let file = match open_path(&self.path) {\n',
     '        let file = match crate::measure(crate::Step::CandidateOpen, || open_path(&self.path)) {\n'),
    ('        let observed = DeviceIdentity::from_metadata(&file.metadata()?)?;\n'
     '        Ok((observed == self.identity).then_some(file))\n',
     '        let file = crate::EventFd::new(file, crate::Step::CandidateDrop);\n'
     '        let observed = crate::measure(crate::Step::CandidateIdentity, || {\n'
     '            DeviceIdentity::from_metadata(&file.metadata()?)\n        })?;\n'
     '        Ok((observed == self.identity).then_some(file).map(crate::EventFd::into_file))\n'),
)

POSE = (
    after('const NAME_BYTES: usize = 128;\n', '''
#[cfg(test)]
use crate::sensor_fixture::fixture_ioctl as sensor_ioctl;
#[cfg(not(test))]
#[inline]
unsafe fn sensor_ioctl(fd: libc::c_int, request: libc::c_ulong, output: *mut libc::c_void) -> libc::c_int {
    unsafe { libc::ioctl(fd, request as _, output) }
}
'''),
    ('libc::ioctl(file.as_raw_fd(), request as _, bits.as_mut_ptr())',
     'sensor_ioctl(file.as_raw_fd(), request, bits.as_mut_ptr().cast())'),
    ('''        libc::ioctl(
            file.as_raw_fd(),
            read_request(0x06, NAME_BYTES) as _,
            name.as_mut_ptr(),
        )''', '''        sensor_ioctl(
            file.as_raw_fd(),
            read_request(0x06, NAME_BYTES),
            name.as_mut_ptr().cast(),
        )'''),
    ('''        libc::ioctl(
            fd,
            read_request(0x40 + ABS_PRESSURE as u8, size_of::<[i32; 6]>()) as _,
            information.as_mut_ptr(),
        )''', '''        sensor_ioctl(
            fd,
            read_request(0x40 + ABS_PRESSURE as u8, size_of::<[i32; 6]>()),
            information.as_mut_ptr().cast(),
        )'''),
    ('    if let Some(snapshot) = EventSnapshot::capture(MetadataKind::Name, MAX_EVENT_INDEX) {\n',
     '''    let snapshot = crate::measure(crate::Step::Metadata, || {
        EventSnapshot::capture(MetadataKind::Name, MAX_EVENT_INDEX)
    });
    crate::route(if snapshot.is_some() { "fallback_no_candidate" } else { "fallback_metadata" });
    if let Some(snapshot) = snapshot {
'''),
    ('            let file = match candidate.open_checked() {\n'
     '                Ok(Some(file)) => file,\n                _ => {\n',
     '            #[cfg(test)]\n'
     '            crate::sensor_fixture::reopen::before_candidate_open();\n'
     '            let file = match candidate.open_checked() {\n'
     '                Ok(Some(file)) => crate::EventFd::new(file, crate::Step::CandidateDrop),\n'
     '                _ => {\n                    crate::route("fallback_open_check");\n'),
    ('            let name = match inspect_sensor(&file) {\n                Ok(Some(name)) => name,\n'
     '                _ => {\n                    current = false;\n                    break;\n                }\n            };\n',
     '            let name = match crate::measure(crate::Step::CandidateInspect, || inspect_sensor(&file)) {\n'
     '                Ok(Some(name)) => name,\n                _ => {\n                    crate::route("fallback_inspect");\n'
     '                    current = false;\n                    break;\n                }\n            };\n'),
    after('            if candidate.name() != Some(&name[..end]) {\n', '                crate::route("fallback_name_changed");\n'),
    ('            record_unique_sensor(&mut found, (file, name))?;\n        }\n        if current && found.is_some() && snapshot.is_current() {\n            return Ok(found);\n        }\n',
     '''            if found.is_some() { crate::route("ambiguous_metadata"); }
            record_unique_sensor(&mut found, (file, name))?;
        }
        if current && found.is_some() {
            if crate::measure(crate::Step::MetadataRecheck, || snapshot.is_current()) {
                crate::route("metadata_selected");
                return Ok(found.map(|(file, name)| (file.into_file(), name)));
            }
            crate::route("fallback_roster_changed");
        }
'''),
    before('    let mut found = None;\n    for index in 0..=MAX_EVENT_INDEX {\n',
           '    #[cfg(test)]\n    crate::sensor_fixture::reopen::before_fallback();\n'
           '    let _scan = crate::Scan::start();\n'),
    ('        let file = match open_event(index) {\n            Ok(file) => file,\n',
     '        let file = match crate::fallback_open(|| open_event(index)) {\n'
     '            Ok(file) => crate::EventFd::new(file, crate::Step::FallbackDrop),\n'),
    ('        if let Some(name) = inspect_sensor(&file).map_err(|error| {\n',
     '        if let Some(name) = crate::measure(crate::Step::FallbackInspect, || inspect_sensor(&file)).map_err(|error| {\n'),
    ('    Ok(found)\n}\n\n/// Query a recognized pressure-only sensor',
     '    Ok(found.map(|(file, name)| (file.into_file(), name)))\n}\n\n/// Query a recognized pressure-only sensor'),
    ('    observe_validated_sensor(&name, || query_native_portrait_value(file.as_raw_fd()))\n',
     '''    let file = crate::EventFd::new(file, crate::Step::SelectedDrop);
    observe_validated_sensor(&name, || crate::measure(crate::Step::ReadPose, || {
        query_native_portrait_value(file.as_raw_fd())
    }))
'''),
)


def generate(source, output):
    names = ('input_discovery', 'portrait_pose')
    originals = {name: (source / LAYER / (name + '.rs')).read_bytes().decode('utf-8') for name in names}
    modules = {name: BASE['reversible'](originals[name], changes)
               for name, changes in zip(names, (DISCOVERY, POSE), strict=True)}
    portrait = (source / LAYER / 'portrait.rs').read_text()
    enum = '#[derive(Clone, Copy, Debug, Eq, PartialEq)]\npub enum NativePortraitOrientation {\n    Up,\n    Down,\n}\n'
    if portrait.count(enum) != 1 or output.is_relative_to(source):
        raise ValueError('Unexpected orientation type or scratch output path')
    main = (HERE / 'portrait_sensor_probe.rs').read_text()
    main = BASE['reversible'](main, (('/* ORIENTATION */\n', enum),))
    fixture = (HERE / 'portrait_sensor_fixture.rs').read_text()
    lock = (source / 'Cargo.lock').read_text()
    libc, = (p['version'] for p in tomllib.loads(lock)['package'] if p['name'] == 'libc')
    output.mkdir(mode=0o700)
    code = output / 'src'
    code.mkdir()
    template = '[package]\nname = "portrait-sensor-%s"\nversion = "0.0.0"\nedition = "2024"\n\n[dependencies]\nlibc = "=%s"\n'
    for name in names:
        (code / (name + '.rs')).write_text(modules[name])
    (code / 'main.rs').write_text(main)
    (code / 'sensor_fixture.rs').write_text(fixture)
    (code / 'sensor_fixture').mkdir()
    (code / 'sensor_fixture/reopen.rs').write_bytes((HERE / 'portrait_sensor_reopen.rs').read_bytes())
    fallback_open = '        let file = match crate::fallback_open(|| open_event(index)) {\n'
    negative_control = BASE['reversible'](modules['portrait_pose'], (
        before(fallback_open, '        if crate::sensor_fixture::reopen::skip_fixture_slot(index) { continue; }\n'),
    ))
    no_tests = BASE['reversible'](negative_control, (('#[cfg(test)]\nmod tests {', '#[cfg(any())]\nmod tests {'),))
    (code / 'sensor_fixture/portrait_pose_skip.rs').write_text(
        '//! Deliberately incorrect counterfactual, included by the private unit fixture only.\n'
        '#![allow(dead_code)]\n'
        + no_tests
    )
    (output / 'Cargo.toml').write_text(template % ('probe', libc))
    control = output / 'control'
    control.mkdir()
    (control / 'src').mkdir()
    for name in names:
        (control / 'src' / (name + '.rs')).write_text(originals[name])
    # The control has the same output envelope and whole-call clocks, with no
    # internal instrumentation and byte-identical discovery modules.
    start = main.index('#[derive(Clone, Copy)]\npub(crate) enum Step')
    end = main.index('fn cpu_ns()')
    plain = main[:start] + main[end:]
    plain = plain.replace('#[cfg(test)]\nmod sensor_fixture;\n', '')
    plain = plain.replace('cell::RefCell, fs::File, io, mem::MaybeUninit, ops::Deref,', 'mem::MaybeUninit,')
    plain = plain.replace('Some("timed" | "plain")', 'Some("plain")').replace('    begin(mode == "timed");\n', '')
    plain = plain.replace('    let trace = finish();\n    let route = trace.as_ref().map_or("none", |trace| trace.route);\n',
                          '    let route = "none";\n')
    start = plain.index('    if let Some(trace) = trace {\n')
    plain = plain[:start] + '    std::process::ExitCode::SUCCESS\n}\n'
    (control / 'src/main.rs').write_text(plain)
    (control / 'Cargo.toml').write_text(template % ('control', libc))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    generate(args.source.resolve(strict=True), args.output.resolve())
