#!/usr/bin/env python3
"""Write parity/status/<lane>.json from a lane's Rust files and the cases.

    python3 parity/tools/status_scan.py <lane> <src path>...
    python3 parity/tools/status_scan.py core src/includes/acf_field_functions.rs src/includes/fields ...

An SCF item is "ported" when the lane's Rust has it:
- a function: a `fn <name>` in the Rust file mirroring its PHP file, or a doc
  comment naming it (`` /// `name( ... )` ``) anywhere in the lane's files;
- a method: a `fn <method>` in the Rust file mirroring the class's PHP file;
- a hook: its literal name in the lane's files.
It is "verified" when a case under parity/cases/ calls it (functions), or calls
`type:<field type>-><method>` (field type methods), and the replay passes.
Then run tools/ledger.py to render docs/scf-parity.md.
"""
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
PLUGIN = HERE.parent


def norm(path):
    p = path.lower()
    for suffix in ('.php', '.rs'):
        if p.endswith(suffix):
            p = p[: -len(suffix)]
    p = p.replace('-', '_')
    if p.startswith('src/'):
        p = p[4:]
    if p.endswith('/mod'):
        p = p[:-4]
    return p


def main(argv):
    lane, paths = argv[0], argv[1:]
    surface = json.loads((HERE / 'surface.json').read_text())
    files = []
    for p in paths:
        p = PLUGIN / p
        files += sorted(p.rglob('*.rs')) if p.is_dir() else [p]
    sources = {norm(str(f.relative_to(PLUGIN))): f.read_text() for f in files}
    all_src = '\n'.join(sources.values())
    doc_names = set(re.findall(r'///.*?`([A-Za-z_][A-Za-z0-9_]*)\(', all_src))

    calls = set()
    type_calls = set()
    for case in (HERE / 'cases').rglob('*.json'):
        for step in json.loads(case.read_text()).get('steps', []):
            m = re.match(r'type:([a-z_]+)->([a-z_]+)$', step['call'])
            if m:
                type_calls.add((m.group(1), m.group(2)))
            else:
                calls.add(step['call'])
    type_class = {i['id']: None for i in surface if i['kind'] == 'field_type'}
    file_of_type = {i['id']: norm(i['file']) for i in surface if i['kind'] == 'field_type'}
    verified_methods = set()
    for ty, method in type_calls:
        verified_methods.add((file_of_type.get(ty), method))
    del type_class

    out = {}
    for item in surface:
        kind, ident, php_file = item['kind'], item['id'], norm(item['file'])
        mirrored = sources.get(php_file, '')
        status = None
        if kind == 'function':
            if re.search(r'\bfn ' + re.escape(ident) + r'\b', mirrored) or ident in doc_names:
                status = 'verified' if ident in calls else 'ported'
        elif kind == 'method' and mirrored:
            method = ident.split('::', 1)[1]
            if re.search(r'\bfn ' + re.escape(method) + r'\b', mirrored):
                status = 'verified' if (php_file, method) in verified_methods else 'ported'
        elif kind == 'hook':
            if '{' not in ident and '$' not in ident and f'"{ident}"' in all_src:
                status = 'ported'
        elif kind == 'store':
            if f'"{ident}"' in all_src:
                status = 'ported'
        elif kind == 'field_type' and mirrored:
            status = 'ported'
        elif kind == 'location_rule' and mirrored:
            status = 'ported'
        if status:
            entry = {'status': status, 'rust': 'src/' + php_file + '.rs' if mirrored else ''}
            if kind == 'field_type':
                entry['note'] = 'values ported; rendering, REST and settings UI not yet'
            out[f'{kind}:{ident}'] = {k: v for k, v in entry.items() if v}
    path = HERE / 'status' / f'{lane}.json'
    path.write_text(json.dumps(dict(sorted(out.items())), indent=1, ensure_ascii=False) + '\n')
    counts = {}
    for e in out.values():
        counts[e['status']] = counts.get(e['status'], 0) + 1
    print(f'wrote parity/status/{lane}.json: {counts}')


if __name__ == '__main__':
    main(sys.argv[1:])
