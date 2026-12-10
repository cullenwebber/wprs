#!/usr/bin/env python3
"""Record SCF parity goldens from the PHP reference site.

    python3 parity/tools/record.py                 # every case
    python3 parity/tools/record.py field-group     # cases whose id starts with this
    python3 parity/tools/record.py --base          # refresh fixtures/base.json

Each case file under parity/cases/ is run by parity/php/run-case.php inside the
reference WordPress (SCF_REF_SITE, default ~/developer/scf-ref/site) and the
output is written to parity/golden/<case path>. The Rust replay
(`cargo test -p wprs-plugin-cf parity`) compares against these files.
Goldens are recorded, never edited by hand.
"""
import json
import os
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
SITE = Path(os.environ.get('SCF_REF_SITE', Path.home() / 'developer/scf-ref/site'))
RUNNER = HERE / 'php/run-case.php'


def run_php(arg):
    proc = subprocess.run(['php', str(RUNNER), str(SITE), str(arg)], cwd=SITE,
                          capture_output=True, text=True)
    if proc.returncode != 0:
        raise SystemExit(f'php failed for {arg}:\n{proc.stderr[-2000:]}\n{proc.stdout[-2000:]}')
    return proc.stdout


def main(argv):
    if not (SITE / 'wp-load.php').exists():
        raise SystemExit(f'reference site not found at {SITE}; see docs/scf-plan.md')
    if argv and argv[0] == '--base':
        out = HERE / 'fixtures/base.json'
        out.write_text(run_php('--base'))
        print(f'wrote {out.relative_to(HERE)}')
        return
    prefix = argv[0] if argv else ''
    cases = sorted((HERE / 'cases').rglob('*.json'))
    count = 0
    for case_path in cases:
        case = json.loads(case_path.read_text())
        if not case['id'].startswith(prefix):
            continue
        golden = HERE / 'golden' / case_path.relative_to(HERE / 'cases')
        golden.parent.mkdir(parents=True, exist_ok=True)
        text = run_php(case_path)
        json.loads(text)  # must be valid JSON
        golden.write_text(text)
        count += 1
    print(f'recorded {count} case(s)')


if __name__ == '__main__':
    main(sys.argv[1:])
