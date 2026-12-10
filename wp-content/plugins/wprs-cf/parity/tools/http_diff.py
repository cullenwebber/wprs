#!/usr/bin/env python3
"""HTTP differential check: same requests against PHP SCF and wprs.

    python3 parity/tools/http_diff.py parity/http/<file>.json \
        [--php http://127.0.0.1:8093] [--rust http://127.0.0.1:8080]

A request file is a JSON list of {"id", "method", "path", "body"?, "login"?,
"compare": "json"|"html"|"status"}. Both sides log in as admin/admin1234 when
"login" is true. Output is normalised only for values that are proven to
differ by construction (host name, nonces, ids listed in "ignore_keys"); a
difference anywhere else is a parity failure. Exit status 1 on any diff.
"""
import argparse
import difflib
import http.cookiejar
import json
import re
import sys
import urllib.parse
import urllib.request

NONCE = re.compile(r'(nonce["\']?\s*[:=]\s*["\']?|_wpnonce=|"nonce":")[0-9a-f]{10}')


class Side:
    def __init__(self, base):
        self.base = base.rstrip('/')
        self.jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(self.jar))
        self.logged_in = False

    def login(self):
        if self.logged_in:
            return
        data = urllib.parse.urlencode({'log': 'admin', 'pwd': 'admin1234', 'rememberme': 'forever',
                                       'wp-submit': 'Log In', 'testcookie': '1'}).encode()
        self.jar.set_cookie(http.cookiejar.Cookie(0, 'wordpress_test_cookie', 'WP Cookie check', None, False,
                                                  urllib.parse.urlparse(self.base).hostname, False, False,
                                                  '/', True, False, None, True, None, None, {}))
        self.opener.open(self.base + '/wp-login.php', data)
        self.logged_in = True

    def request(self, req):
        if req.get('login'):
            self.login()
        body = req.get('body')
        data = urllib.parse.urlencode(body).encode() if isinstance(body, dict) else None
        r = urllib.request.Request(self.base + req['path'], data=data, method=req.get('method', 'GET'))
        try:
            with self.opener.open(r) as resp:
                return resp.status, resp.read().decode('utf-8', 'replace')
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode('utf-8', 'replace')


def normalise(text, side, req):
    text = text.replace(side.base, '{{SITE}}').replace(side.base.replace('/', '\\/'), '{{SITE}}')
    text = NONCE.sub(lambda m: m.group(1) + '{{NONCE}}', text)
    if req.get('compare') == 'json':
        try:
            value = json.loads(text)
        except ValueError:
            return text
        for key in req.get('ignore_keys', []):
            value = _drop(value, key)
        return json.dumps(value, indent=1, sort_keys=False, ensure_ascii=False)
    return text


def _drop(value, key):
    if isinstance(value, dict):
        return {k: _drop(v, key) for k, v in value.items() if k != key}
    if isinstance(value, list):
        return [_drop(v, key) for v in value]
    return value


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('file')
    ap.add_argument('--php', default='http://127.0.0.1:8093')
    ap.add_argument('--rust', default='http://127.0.0.1:8080')
    args = ap.parse_args()
    php, rust = Side(args.php), Side(args.rust)
    failed = 0
    for req in json.load(open(args.file)):
        ps, pb = php.request(req)
        rs, rb = rust.request(req)
        if req.get('compare') == 'status':
            pb = rb = ''
        pn, rn = normalise(pb, php, req), normalise(rb, rust, req)
        if ps != rs or pn != rn:
            failed += 1
            print(f'FAIL {req["id"]}: status php={ps} rust={rs}')
            for line in list(difflib.unified_diff(pn.splitlines(), rn.splitlines(), 'php', 'rust', lineterm=''))[:60]:
                print('  ' + line)
        else:
            print(f'ok   {req["id"]}')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
