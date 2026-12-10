#!/usr/bin/env python3
"""Compare the SCF rows of the PHP e2e site and the wprs e2e site.

    python3 db_diff.py <php-rows.json> <wprs.sqlite>

php-rows.json comes from dump-php-rows.php (values maybe_unserialize()d).
wprs values are read with the SPEC 5.3 reader (decision 4: structured
values compare by decoded value; scalars compare as stored text).
Exit status 1 on any difference.
"""
import json, sqlite3, subprocess, sys

def dec(v):
    if isinstance(v, str) and v[:1] in '{["':
        try:
            return json.loads(v)
        except ValueError:
            return v
    return v

def scalar_text(x):
    if isinstance(x, bool):
        return '1' if x else ''
    if isinstance(x, (int, float)):
        return str(x)
    if isinstance(x, list):
        return [scalar_text(i) for i in x]
    if isinstance(x, dict):
        return {k: scalar_text(v) for k, v in x.items()}
    return x

php_rows, db_path = sys.argv[1], sys.argv[2]
php = {(a, str(b), c): scalar_text(d) for a, b, c, d in json.load(open(php_rows))
       if not c.startswith('e2e_capabilities') and c != 'e2e_user_level'}
db = sqlite3.connect(db_path)
rust = {}
for t, o, q in [('postmeta', 'post_id', 'meta_id'), ('termmeta', 'term_id', 'meta_id'), ('usermeta', 'user_id', 'umeta_id')]:
    for r in db.execute(f"select {o}, meta_key, meta_value from wp_{t} where meta_key like '%e2e%' order by {q}"):
        rust[(t, str(r[0]), r[1])] = scalar_text(dec(r[2]))
for r in db.execute("select option_name, option_value from wp_options where option_name like '%options_e2e%'"):
    rust[('options', '0', r[0])] = scalar_text(dec(r[1]))
code = 'echo json_encode(($u=@unserialize($s=stream_get_contents(STDIN)))===false?$s:$u);'
for r in db.execute("select ID, post_name, post_content from wp_posts where post_type like 'acf-%' order by ID"):
    out = subprocess.run(['php', '-r', code], input=r[2], capture_output=True, text=True).stdout
    rust[('acfpost', str(r[0]), r[1])] = scalar_text(json.loads(out))
diffs = 0
for k in sorted(set(php) | set(rust)):
    if php.get(k) != rust.get(k):
        diffs += 1
        print('DIFF', k, 'php=', json.dumps(php.get(k), ensure_ascii=False)[:200],
              '| wprs=', json.dumps(rust.get(k), ensure_ascii=False)[:200])
print(f'{len(php)} php rows, {len(rust)} wprs rows, {diffs} differences')
sys.exit(1 if diffs else 0)
