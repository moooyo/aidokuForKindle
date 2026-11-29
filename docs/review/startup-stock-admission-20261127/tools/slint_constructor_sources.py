#!/usr/bin/env python3
"""Instrument only Slint 1.17.1's generated root constructor in a scratch build."""

import argparse
from pathlib import Path
import re
import runpy
import tomllib


HERE = Path(__file__).resolve().parent
BASE = runpy.run_path(str(HERE / 'gui_phase_sources.py'))
HELPERS = BASE['BASE']
reversible, after, before = (HELPERS[k] for k in ('reversible', 'after', 'before'))
TRACE = BASE['TRACE']
CONSTRUCTOR = TRACE.removesuffix('.rs') + '/constructor.rs'
STAGES = {
    'Begin': 'begin', 'BackendEnsured': 'backend_ensured', 'RootAllocated': 'root_allocated',
    'GlobalsAllocated': 'globals_allocated', 'GlobalsInitialized': 'globals_initialized',
    'ItemsRegistered': 'items_registered', 'RootBindingsInitialized': 'root_bindings_initialized',
    'InnerReturned': 'inner_returned', 'AdapterAcquired': 'adapter_acquired',
    'UserInitialized': 'user_initialized', 'AdapterReacquired': 'adapter_reacquired',
    'TreeInstantiated': 'tree_instantiated', 'AdapterBegin': 'adapter_begin', 'AdapterEnd': 'adapter_end',
}

PUBLIC = (
    ('slint :: private_unstable_api :: ensure_backend () ? ;', 'Begin', 'BackendEnsured'),
    ('let inner = InnerAppWindow :: new () ? ;', None, 'InnerReturned'),
    ('inner . globals . get () . unwrap () . window_adapter_ref () ? ;', None, 'AdapterAcquired'),
    ('InnerAppWindow :: user_init (sp :: VRc :: map (inner . clone () , | x | x)) ;', None, 'UserInitialized'),
    ('let window = inner . globals . get () . unwrap () . window_adapter_ref () ? ;', None, 'AdapterReacquired'),
    ('sp :: WindowInner :: from_pub (window . window ()) . ensure_tree_instantiated () ;', None, 'TreeInstantiated'),
)
INNER = (
    ('let self_dyn_rc = sp :: VRc :: into_dyn (self_rc . clone ()) ;', None, 'RootAllocated'),
    ('let globals = SharedGlobals :: new (sp :: VRc :: downgrade (& self_dyn_rc)) ;', None, 'GlobalsAllocated'),
    ('globals . init_globals () ;', None, 'GlobalsInitialized'),
    ('sp :: register_item_tree (& self_dyn_rc , globals . maybe_window_adapter_impl ()) ;', None, 'ItemsRegistered'),
    ('Self :: init (sp :: VRc :: map (self_rc . clone () , | x | x) , globals , 0 , 1) ;', None, 'RootBindingsInitialized'),
)
ADAPTER = (
    ('let adapter = slint :: private_unstable_api :: create_window_adapter () ? ;', 'AdapterBegin', None),
    (':: core :: result :: Result :: Ok (adapter) }', 'AdapterEnd', None),
)


def one(pattern, text, label):
    matches = list(re.finditer(pattern, text, re.M))
    if len(matches) != 1:
        raise ValueError(f'Expected exactly one generated {label}; found {len(matches)}')
    return matches[0]


def instrument_method(text, impl, method, edits, *, first=False):
    """Use scoped sibling declarations from the reviewed CodeFormatter output."""
    bodies = []
    for opener in re.finditer(rf'^( +)impl {impl} \{{ *\n', text, re.M):
        depth = len(opener[1])
        content = text[opener.end():]
        # A previous implementation can close on its final statement; never
        # let the search cross another top-level declaration to find a method.
        limit = re.search(rf'^ {{{depth}}}\S', content, re.M)
        if limit is None:
            raise ValueError(f'Missing generated {impl} implementation boundary')
        scoped = content[:limit.start()]
        pattern = rf'^ {{{depth + 4}}}{method}[^\n]*\n'
        if first:
            head = re.match(pattern, scoped)
            methods = () if head is None else (head,)
        else:
            methods = re.finditer(pattern, scoped, re.M)
        for head in methods:
            rest = scoped[head.end():]
            sibling = re.search(rf'^ {{{depth + 4}}}(?:# \[|(?:pub )?fn |const |type )', rest, re.M)
            if sibling is None:
                raise ValueError(f'Missing generated {impl} method boundary')
            bodies.append(scoped[head.start():head.end() + sibling.start()])
    if len(bodies) != 1:
        raise ValueError(f'Expected exactly one generated {impl} method; found {len(bodies)}')
    body, = bodies
    patches = []
    stop = 0
    for statement, earlier, later in edits:
        row = one(rf'^( +){re.escape(statement)} *\n', body, statement)
        if row.start() < stop:
            raise ValueError(f'Generated {impl} marker order changed')
        stop = row.end()
        indent = row[1]
        mark = lambda stage: f'{indent}crate::gui_phase_trace::constructor::stamp(crate::gui_phase_trace::constructor::Stage::{stage});\n'
        patches.append((row[0], (mark(earlier) if earlier else '') + row[0] + (mark(later) if later else '')))
    return body, reversible(body, tuple(patches))


def instrument_generated(text):
    if 'crate::gui_phase_trace::constructor::stamp(' in text:
        raise ValueError('Expected uninstrumented generated Rust')
    patches = (
        instrument_method(text, 'r#AppWindow', r'pub fn new \(\) -> ', PUBLIC, first=True),
        instrument_method(text, 'InnerAppWindow', r'fn new \(\) -> ', INNER, first=True),
        instrument_method(text, 'SharedGlobals', r'fn window_adapter_ref \(& self\) -> ', ADAPTER),
    )
    return reversible(text, patches)


BUILD_HOOK = '''    .expect("Compile the application interface");
    // Scratch diagnostics only: instrument Cargo's just-generated Slint output.
    let probe = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tooling/slint_constructor_sources.py");
    println!("cargo:rerun-if-changed={}", probe.display());
    let generated = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory")).join("app.rs");
    let status = std::process::Command::new("python3").arg("-IB").arg(probe)
        .arg("--generated").arg(generated).status().expect("Run constructor probe generator");
    assert!(status.success(), "Generated Slint constructor did not match the reviewed anchors");
'''


def generate(source, output):
    lock = tomllib.loads((source / 'Cargo.lock').read_text(encoding='utf-8'))
    versions = {p['name']: p['version'] for p in lock['package'] if p['name'] in ('slint', 'i-slint-compiler')}
    if versions != {'slint': '1.17.1', 'i-slint-compiler': '1.17.1'} or (source / TRACE).exists():
        raise ValueError('Use the unmodified Slint 1.17.1 production inputs')
    changes = BASE['CHANGES'] | {'src/main.rs': BASE['CHANGES']['src/main.rs'] + BASE['WINDOW_MARKS']}
    read = lambda p: (source / p).read_bytes().decode('utf-8')
    records = {name: reversible(read(name), patches).encode('utf-8') for name, patches in changes.items()}
    records['build.rs'] = reversible(read('build.rs'), (('    .expect("Compile the application interface");\n', BUILD_HOOK),)).encode('utf-8')
    trace = BASE['make_window_trace']((HERE / 'gui_phase_trace.rs').read_text(encoding='utf-8'))
    records[TRACE] = reversible(trace, (
        before('use std::{\n', 'pub mod constructor;\n\n'),
        before('        mark(Stage::GuiAdmission);\n', '        constructor::configure();\n'),
        after("    line.push(b'\\n');\n", '    constructor::append(&mut line, submitted, sequence, marker)?;\n'),
    )).encode('utf-8')
    records[CONSTRUCTOR] = (HERE / 'slint_constructor_trace.rs').read_bytes()
    HELPERS['write_overlay'](source, output, records)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('paths', type=Path, nargs='*')
    parser.add_argument('--generated', type=Path)
    args = parser.parse_args()
    if args.generated and not args.paths:
        path = args.generated
        if path.name != 'app.rs' or path.parent.name != 'out' or not path.is_file() or path.is_symlink():
            parser.error('Expected Cargo generated out/app.rs')
        path.write_bytes(instrument_generated(path.read_bytes().decode('utf-8')).encode('utf-8'))
    elif not args.generated and len(args.paths) == 2:
        generate(args.paths[0].resolve(strict=True), args.paths[1].resolve())
    else:
        parser.error('Provide SOURCE OUTPUT or --generated OUT/app.rs')
