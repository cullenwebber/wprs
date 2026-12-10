#!/usr/bin/env python3
"""Compare release WordPress Rust and the native PHP oracle on the scale fixture."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import http.client
from http.cookies import SimpleCookie
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import sys
import time
from urllib.parse import urlencode

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'harness'))
os.environ.setdefault('PHP_INI_SCAN_DIR', str(ROOT / 'harness/php-ini'))
os.environ.setdefault('WPRS_PHP_WORKERS', '8')
os.environ['WPRS_FAMILY'] = 'scale'

import families
import fixed_clock
import instance
import runner

HTTP = {
    'home': ('/', 200),
    'single': ('/scale-post-05001/', 200),
    'archive': ('/category/scale-category-0001/', 200),
    'search': ('/?s=alpha', 200),
    'feed': ('/feed/', 200),
    '404': ('/wprs-perf-missing-fixture-slug/', 404),
    'rest': ('/wp-json/wp/v2/posts', 200),
    'login': ('/wp-login.php', 200),
    'admin': ('/wp-admin/edit.php', 200),
    'ajax': ('/wp-admin/admin-ajax.php?action=logged-in', 200),
}
CLI = {
    'option': ['option', 'get', 'blogname'],
    'post-list': ['post', 'list', '--post_type=post', '--post_status=publish',
                  '--posts_per_page=20', '--fields=ID,post_title,post_status', '--format=json'],
}
AUTH = {'admin', 'ajax'}


def request(port, path, cookie=''):
    connection = http.client.HTTPConnection('127.0.0.1', port, timeout=60)
    headers = {'Host': instance.HOST, 'Connection': 'close',
               'User-Agent': 'wprs-differential/0.1'}
    if cookie:
        headers['Cookie'] = cookie
    try:
        connection.request('GET', path, headers=headers)
        response = connection.getresponse()
        return response.status, response.read(), response.getheader('X-WPRS-SQL-Count')
    finally:
        connection.close()


def authenticated_cookie():
    credentials = json.loads((instance.SHARED / 'credentials.json').read_text())
    base = instance.reference_base()
    response = runner.fetch(base, '/wp-login.php')
    cookies = SimpleCookie()
    for key, value in response['headers']:
        if key.lower() == 'set-cookie':
            cookies.load(value)
    form = urlencode(dict(log='wprs_admin', pwd=credentials['admin_password'],
                          redirect_to=instance.SITE_URL + '/wp-admin/edit.php',
                          testcookie='1')).encode()
    response = runner.fetch(base, '/wp-login.php', {
        'Content-Type': 'application/x-www-form-urlencoded',
        'Cookie': '; '.join(f'{key}={value.value}' for key, value in cookies.items()),
    }, method='POST', data=form)
    if response['status'] != 302:
        raise RuntimeError(f"PHP administrator login returned {response['status']}")
    for key, value in response['headers']:
        if key.lower() == 'set-cookie':
            cookies.load(value)
    if not any(key.startswith('wordpress_logged_in_') for key in cookies):
        raise RuntimeError('PHP login did not set the WordPress logged-in cookie')
    return '; '.join(f'{key}={value.value}' for key, value in cookies.items() if value.value)


def setup():
    families.prepare(runner)
    print(runner.native.wp('eval-file', str(ROOT / 'harness/php/variant.php'),
                           json.dumps(families.VARIANTS['scale'][0])), flush=True)
    cookie = authenticated_cookie()
    runner.transfer()
    state = dict(cookie=cookie, clock_ns=time.time_ns() // 10**9 * 10**9)
    runner.native.private_file(instance.DIR / 'perf-auth.json', json.dumps(state))


@contextmanager
def server(binary, sql_debug='off', first='/'):
    port = instance.ports()[1]
    runner.native.available(port)
    config = instance.DIR / 'wprs-perf.toml'
    runner.native.private_file(config, runner.target_config().read_text()
                               .replace('pool_max = 1', 'pool_max = 8', 1))
    command = [binary, 'serve', '--config', config, '--root', instance.SITE,
               '--listen', instance.wprs_listen(), '--workers', '8']
    env = {**os.environ, **fixed_clock.env(), 'WPRS_SQL_DEBUG': sql_debug}
    with (instance.DIR / 'perf-wprs.log').open('w') as log:
        start = time.perf_counter()
        process = subprocess.Popen(command, cwd=ROOT, stdout=log, stderr=log, env=env)
        try:
            while True:
                if process.poll() is not None or time.perf_counter() - start > 30:
                    raise RuntimeError(f'Rust startup failed; see {log.name}')
                try:
                    status, _, _ = request(port, first)
                except ConnectionRefusedError:
                    time.sleep(.002)
                else:
                    if status != 200:
                        raise RuntimeError(f'Cold {first} returned {status}')
                    break
            yield process, (time.perf_counter() - start) * 1000
        finally:
            process.terminate()
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def rss_mib(pid):
    return int(subprocess.check_output(['ps', '-o', 'rss=', '-p', str(pid)])) / 1024


def percentile(samples, fraction):
    return sorted(samples)[math.ceil(len(samples) * fraction) - 1]


def timed(call, expected_status, count, concurrency, rss=None):
    def one(_):
        start = time.perf_counter()
        status, body, _ = call()
        elapsed = 1000 * (time.perf_counter() - start)
        if status != expected_status:
            raise RuntimeError(f'Expected {expected_status}, got {status}')
        return elapsed, hashlib.sha256(body).hexdigest()

    with ThreadPoolExecutor(concurrency) as pool:
        start = time.perf_counter()
        futures = pool.map(one, range(count))
        memory = rss_mib(rss) if rss else None
        result = list(futures)
        rate = count / (time.perf_counter() - start)
    samples, hashes = zip(*result)
    return dict(rps=rate, p50=statistics.median(samples), p95=percentile(samples, .95),
                body_sha256=sorted(set(hashes)), rss_mib=memory)


def run_case(label, case, call, status, count, runs, pid=None):
    # Warm the PHP workers and Rust pool before taking measurements.
    timed(call, status, max(8, count // 4), 8)
    rows = {}
    for concurrency in (1, 8):
        rows[concurrency] = [timed(call, status, count, concurrency,
                                   pid if concurrency == 8 else None)
                             for _ in range(runs)]
    print(f'{label} {case}: ' + ', '.join(
        f'c={c} {statistics.median(row["rps"] for row in batch):.1f}/s'
        for c, batch in rows.items()), flush=True)
    return rows


def wp_command(binary):
    if binary is None:
        return [runner.native.PHP, '-d', 'opcache.enable_cli=1', '-d',
                f'opcache.file_cache={instance.DIR / "opcache"}', '-d',
                'opcache.file_cache_only=1', runner.native.WP, f'--path={instance.SITE}']
    return [binary, 'wp', f'--config={runner.target_config()}', f'--path={ROOT}']


def cli_call(command):
    result = subprocess.run(command, cwd=ROOT, capture_output=True, timeout=60)
    return result.returncode, result.stdout, None


def measure(label, binary, args, state):
    rows = {}
    if binary:
        with server(binary) as (process, _):
            idle = rss_mib(process.pid)
            measure_http(rows, label, instance.ports()[1], args, state, process.pid)
        cold = []
        for _ in range(5):
            with server(binary) as (process, ms):
                cold.append(dict(first_home_ms=ms, rss_mib=rss_mib(process.pid)))
        rows['memory'] = dict(after_first_home_mib=idle, cold=cold)
    else:
        measure_http(rows, label, instance.ports()[0], args, state)
    for name, command in CLI.items():
        if name in args.cases:
            full_command = wp_command(binary) + command
            rows[name] = run_case(label, name, lambda: cli_call(full_command), 0,
                                  args.commands, args.runs)
    return rows


def measure_http(rows, label, port, args, state, pid=None):
    for name, (path, status) in HTTP.items():
        if name in args.cases:
            cookie = state['cookie'] if name in AUTH else ''
            rows[name] = run_case(label, name, lambda: request(port, path, cookie),
                                  status, args.requests, args.runs, pid)


def profile(binary, args, state):
    counts = {}
    with server(binary, 'count') as (process, _):
        port = instance.ports()[1]
        for name, (path, status) in HTTP.items():
            if name not in args.cases:
                continue
            cookie = state['cookie'] if name in AUTH else ''
            results = [request(port, path, cookie) for _ in range(12)]
            if any(result[0] != status or result[2] is None for result in results):
                raise RuntimeError(f'Invalid SQL count profile for {name}')
            counts[name] = sorted({int(result[2]) for result in results[4:]})
            if name not in args.profile:
                continue

            def load():
                for _ in range(3):
                    request(port, path, cookie)
                while sampler.poll() is None:
                    request(port, path, cookie)

            with subprocess.Popen(['/usr/bin/sample', str(process.pid), '6', '1',
                                   '-file', str(args.output.with_name(f'sample-{name}.txt'))],
                                  stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as sampler:
                with ThreadPoolExecutor(8) as pool:
                    list(pool.map(lambda _: load(), range(8)))
                if sampler.returncode:
                    raise RuntimeError(sampler.stderr.read().decode())
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--setup', action='store_true', help='seed the fixture, log in and transfer')
    parser.add_argument('--setup-only', action='store_true')
    parser.add_argument('--rust-only', action='store_true')
    parser.add_argument('--binary', type=Path, default=ROOT / 'target/release/wprs')
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--compare-rust', type=Path, help='assert Rust output hashes match this report')
    parser.add_argument('--requests', type=int, default=64)
    parser.add_argument('--commands', type=int, default=24)
    parser.add_argument('--runs', type=int, default=3)
    parser.add_argument('--cases', nargs='+', choices=[*HTTP, *CLI], default=[*HTTP, *CLI])
    parser.add_argument('--profile', nargs='+', choices=list(HTTP))
    args = parser.parse_args()
    args.output = args.output.resolve()
    args.binary = args.binary.resolve()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    if args.setup or args.setup_only:
        setup()
    if args.setup_only:
        return
    state = json.loads((instance.DIR / 'perf-auth.json').read_text())
    if not fixed_clock.active():
        raise RuntimeError('Start this fixture on the harness fixed clock before measuring')
    fixed_clock._write(state['clock_ns'], time.time_ns(), 10**9)
    try:
        report = dict(requests=args.requests, commands=args.commands, runs=args.runs,
                      cases=args.cases, clock_ns=state['clock_ns'],
                      rust_binary_sha256=hashlib.sha256(args.binary.read_bytes()).hexdigest())
        if not args.rust_only:
            report['php'] = measure('php', None, args, state)
        report['rust'] = measure('rust', args.binary, args, state)
        if args.profile:
            report['warm_rust_sql_counts'] = profile(args.binary, args, state)
        args.output.write_text(json.dumps(report, indent=2) + '\n')
        if args.compare_rust:
            baseline = json.loads(args.compare_rust.read_text())
            if baseline['clock_ns'] != state['clock_ns']:
                raise RuntimeError('Rust output comparison requires the same fixture clock')
            for name in args.cases:
                def hashes(results):
                    return {digest for batch in results['rust'][name].values()
                            for row in batch for digest in row['body_sha256']}
                if hashes(baseline) != hashes(report):
                    raise RuntimeError(f'Rust output bytes differ for {name}')
            print(f'Rust output hashes match for all {len(args.cases)} cases', flush=True)
    finally:
        fixed_clock.release()


if __name__ == '__main__':
    main()
