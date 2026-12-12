"""Run with WPRS_PHP_WASM set and a SQLite-enabled wprs binary as argument."""

import argparse
import html
import json
import math
import re
import secrets
import socket
import sqlite3
import subprocess
import tempfile
import time
import zipfile
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
from http.cookiejar import CookieJar
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import urlencode, urljoin
from urllib.request import HTTPCookieProcessor, build_opener


ROOT = Path(__file__).resolve().parents[2]


def stress(address, mode, count, workers):
    def fetch(index):
        connection = HTTPConnection(address, timeout=60)
        started = time.perf_counter()
        try:
            path = f'/?rest_route=/hello/v1/greet&name=client-{index}' if mode == 'rest' else '/?p=1'
            connection.request('GET', path)
            response = connection.getresponse()
            body = response.read()
            elapsed = (time.perf_counter() - started) * 1000
            if mode == 'rest':
                if response.status != 200 or json.loads(body) != {'greeting': f'Hello, client-{index}'}:
                    raise AssertionError((mode, index, response.status, body[:150]))
                return elapsed
            if response.status != 200 or b'first post' not in body:
                raise AssertionError((mode, index, response.status, body[:150]))
            if (b'[SFX#1]' in body) != ('plugin' in mode):
                raise AssertionError((mode, index, 'unexpected title filter'))
            if (b'data-label="via-args"' in body) != ('theme' in mode):
                raise AssertionError((mode, index, 'unexpected theme output'))
            return elapsed
        finally:
            connection.close()

    with ThreadPoolExecutor(max_workers=workers) as pool:
        list(pool.map(fetch, range(count, count + workers)))
        started = time.perf_counter()
        samples = sorted(pool.map(fetch, range(count)))
        duration = time.perf_counter() - started
    print(json.dumps({'mode': mode, 'requests': count, 'workers': workers,
                      'rps': round(count / duration, 2),
                      **{f'p{rank}_ms': round(samples[math.ceil(count * rank / 100) - 1], 2)
                         for rank in (50, 95, 99)}}), flush=True)


def smoke(site, binary, count=0, workers=4, page_cache=False):
    def cli(*args, data=None):
        subprocess.run([binary, *args], cwd=site, check=True, text=True, input=data,
                       stdout=subprocess.DEVNULL, timeout=120)

    with socket.socket() as listener:
        listener.bind(('127.0.0.1', 0))
        address = f'127.0.0.1:{listener.getsockname()[1]}'
    base = f'http://{address}'
    password = secrets.token_hex(24)
    config = (ROOT / 'deploy/wprs.toml.sqlite.example').read_text()
    config = re.sub('"replace-with-[^"]+"', lambda match: f'"{secrets.token_hex(32)}"', config)
    (site / 'wprs.toml').write_text(config.replace('page_cache = true', f'page_cache = {str(page_cache).lower()}'))
    (site / 'wp-content/database').mkdir(parents=True)
    cli('install', '--url', base, '--title', 'Smoke Site', '--admin-email', 'admin@example.com',
        '--admin-password-stdin', data=password + '\n')
    for kind, slug in [('plugin', 'hello-compat'), ('theme', 'hello-theme')]:
        fixture = ROOT / 'sdk/php/tests/fixtures' / f'hello-{kind}'
        source = site / f'{slug}.zip'
        with zipfile.ZipFile(source, 'w') as archive:
            for path in fixture.rglob('*'):
                if path.is_file():
                    content = path.read_bytes()
                    if path.name == 'hello-plugin.php':
                        content += b"""
register_deactivation_hook(__FILE__, function () {
    update_option('hello_compat_disabled', 'yes');
});
add_action('rest_api_init', function () {
    register_rest_route('hello/v1', '/reads', [
        'methods' => 'GET', 'permission_callback' => '__return_true',
        'callback' => function () {
            return [get_post(1)->post_title, get_posts(['fields' => 'ids', 'numberposts' => 1])];
        },
    ]);
});
"""
                    archive.writestr(str(path.relative_to(fixture.parent)), content)
        cli('create', kind, slug, '--wordpress', source)
        cli('package', f'wp-content/{kind}s/{slug}')
        installed = site / 'wp-content' / f'{kind}s' / slug
        installed.rename(site / slug)
        with zipfile.ZipFile(site / f'{slug}-wprs.zip') as package:
            package.extractall(installed.parent)

    client = build_opener(HTTPCookieProcessor(CookieJar()))

    def request(path, form=None):
        try:
            with client.open(urljoin(base, path), urlencode(form).encode() if form else None,
                             timeout=90) as response:
                return response.read().decode()
        except HTTPError as error:
            raise AssertionError((error.code, error.read()[:300])) from error

    server = subprocess.Popen([binary, 'serve', '--listen', address], cwd=site)
    try:
        for _ in range(100):
            try:
                request('/wp-login.php')
                break
            except URLError:
                if server.poll() is not None:
                    raise
                time.sleep(0.1)
        request('/wp-login.php', {'log': 'admin', 'pwd': password, 'wp-submit': 'Log In',
                                  'redirect_to': base + '/wp-admin/plugins.php'})
        def action(screen, slug, verb):
            page = html.unescape(request(f'/wp-admin/{screen}.php'))
            links = re.findall(r'''href=["']([^"']+)["']''', page)
            target = next((link for link in links if slug in link and f'action={verb}' in link), None)
            assert target, (screen, slug, verb)
            request(urljoin('/wp-admin/', target))

        def counters():
            page = request('/wp-admin/admin.php?page=wprs-wasm-performance')
            rows = re.findall(r'<th scope="row">(hello-compat|hello-theme)</th><td>\w+</td><td>(\d+)</td><td>(\d+)</td><td>([\d.]+)</td>', page)
            return {slug: (int(calls), int(errors), float(total)) for slug, calls, errors, total in rows}

        def measure(mode):
            before = counters()
            if not before:
                raise AssertionError((mode, 'missing extension counters'))
            stress(address, mode, count, workers)
            after = counters()
            for slug, (calls, errors, total) in after.items():
                prev_calls, prev_errors, prev_total = before[slug]
                if errors != prev_errors or calls < prev_calls:
                    raise AssertionError((mode, slug, 'dispatch failure or counter reset'))
                print(json.dumps({'mode': mode, 'extension': slug,
                                  'calls_per_request': round((calls - prev_calls) / (count + workers), 2),
                                  'dispatch_ms_per_request': round((total - prev_total) / (count + workers), 2)}),
                      flush=True)

        if count:
            stress(address, 'native', count, workers)
        action('plugins', 'hello-compat', 'activate')
        if count:
            measure('plugin')
        action('themes', 'hello-theme', 'activate')
        if count:
            measure('plugin+theme')
            measure('rest')
        assert json.loads(request('/?rest_route=/hello/v1/greet&name=Test')) == {'greeting': 'Hello, Test'}
        assert json.loads(request('/?rest_route=/hello/v1/reads')) == ['Hello world!', [1]]
        page = request('/?p=1')
        for marker in ['[SFX#1]', 'data-label="via-args"', 'data-global="1"',
                       '/wp-content/themes/hello-theme/style.css']:
            assert marker in page, page[:800]
        assert 'Theme Name: Hello Classic' in request('/wp-content/themes/hello-theme/style.css')
        tools = html.unescape(request('/wp-admin/tools.php'))
        link = re.search(r'''href=["']([^"']*\?page=wprs-wasm-performance)["']''', tools)
        assert link, 'Missing WASM Performance menu link'
        dashboard = request(urljoin('/wp-admin/', link[1]))
        for slug in ['hello-compat', 'hello-theme']:
            assert re.search(rf'>{slug}</th><td>\w+</td><td>[1-9]\d*</td><td>0</td>', dashboard), dashboard[:300]
        action('plugins', 'hello-compat', 'deactivate')
        if count:
            measure('theme')
        assert '<h1>Hello world!</h1>' in request('/?p=1')
        with sqlite3.connect(site / 'wp-content/database/site.sqlite') as database:
            assert database.execute("SELECT option_value FROM wp_options WHERE option_name='hello_compat_disabled'").fetchone() == ('yes',)
    finally:
        server.terminate()
        server.wait(timeout=15)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('--requests', type=int, default=0, help='Measured requests per configuration')
    parser.add_argument('--workers', type=int, default=4)
    parser.add_argument('--page-cache', action='store_true', help='Include normal page caching and invalidation')
    args = parser.parse_args()
    if args.requests < 0 or not 1 <= args.workers <= 32:
        parser.error('Use a nonnegative request count and 1–32 workers')
    with tempfile.TemporaryDirectory() as directory:
        smoke(Path(directory), args.binary.resolve(), args.requests, args.workers, args.page_cache)
    print('PHP-WASM site smoke test passed')
