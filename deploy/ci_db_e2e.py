#!/usr/bin/env python3
"""Live WPRS end-to-end smoke test for SQLite, PostgreSQL and MySQL backends."""

import argparse
import http.client
from http.cookies import SimpleCookie
import json
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode, urlsplit


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def http_req(port, path, method='GET', body=b'', cookie='', headers=None):
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=30)
    hdrs = {'Host': f'127.0.0.1:{port}', 'Connection': 'close'}
    if cookie:
        hdrs['Cookie'] = cookie
    if headers:
        hdrs.update(headers)
    conn.request(method, path, body=body if body else None, headers=hdrs)
    resp = conn.getresponse()
    data = resp.read()
    raw_hdrs = resp.getheaders()
    conn.close()
    return resp.status, raw_hdrs, data


def run_suite(root: Path, binary: Path, driver: str, postgres_url: str = '', mysql_url: str = ''):
    td = Path(tempfile.mkdtemp(prefix=f'wprs-{driver}-e2e-'))
    try:
        port = free_port()
        url = f'http://127.0.0.1:{port}'
        cfg = td / 'wprs.toml'
        if driver == 'sqlite':
            db_block = '[database]\ndriver = "sqlite"\npath = "site.sqlite"\nprefix = "wp_"\n'
            title = 'SQLite WPRS'
        elif driver == 'postgres':
            db_block = f'[database]\ndriver = "postgres"\nurl = "{postgres_url}"\nprefix = "wp_"\n'
            title = 'Postgres WPRS'
        elif driver == 'mysql':
            db_block = f'[database]\ndriver = "mysql"\nurl = "{mysql_url}"\nprefix = "wp_"\n'
            title = 'MySQL WPRS'
        else:
            raise ValueError(f'Unsupported driver: {driver}')

        cfg.write_text(f"""{db_block}
[cache]
shared = true
page_cache = true

[server]
compression = true

[mail]
transport = "log"
log_path = "mail.jsonl"

[wordpress]
AUTH_KEY = "{'a'*64}"
SECURE_AUTH_KEY = "{'b'*64}"
LOGGED_IN_KEY = "{'c'*64}"
NONCE_KEY = "{'d'*64}"
AUTH_SALT = "{'e'*64}"
SECURE_AUTH_SALT = "{'f'*64}"
LOGGED_IN_SALT = "{'1'*64}"
NONCE_SALT = "{'2'*64}"
""")

        print(f'[{driver}] 1. Installing WPRS...', flush=True)
        res = subprocess.run(
            [
                str(binary), 'install',
                '--config', str(cfg),
                '--url', url,
                '--title', title,
                '--admin-user', 'admin',
                '--admin-password-stdin',
                '--admin-email', 'admin@example.test',
            ],
            input='TestPass123!\n',
            cwd=root,
            capture_output=True,
            text=True,
            timeout=60,
        )
        assert res.returncode == 0, f'[{driver}] install failed:\n{res.stdout}\n{res.stderr}'

        print(f'[{driver}] 2. Checking WP-CLI and enabling pretty permalinks...', flush=True)
        cli = subprocess.run(
            [str(binary), 'wp', '--config', str(cfg), 'option', 'get', 'blogname'],
            cwd=root, capture_output=True, text=True, timeout=30,
        )
        assert cli.returncode == 0 and title in cli.stdout, f'[{driver}] CLI failed: {cli.stdout} {cli.stderr}'
        subprocess.run(
            [str(binary), 'wp', '--config', str(cfg), 'option', 'update', 'permalink_structure', '/%postname%/'],
            cwd=root, check=True, capture_output=True, text=True, timeout=30,
        )
        subprocess.run(
            [str(binary), 'wp', '--config', str(cfg), 'rewrite', 'flush'],
            cwd=root, check=True, capture_output=True, text=True, timeout=30,
        )
        # One post per feed page, so the posts feed has a page 2 once a second
        # post exists.
        subprocess.run(
            [str(binary), 'wp', '--config', str(cfg), 'option', 'update', 'posts_per_rss', '1'],
            cwd=root, check=True, capture_output=True, text=True, timeout=30,
        )

        print(f'[{driver}] 3. Serving WPRS on {url}...', flush=True)
        site_root = td / 'site'
        content = site_root / 'wp-content'
        content.mkdir(parents=True)
        for folder in ('themes', 'plugins'):
            (content / folder).symlink_to(root / 'wp-content' / folder, target_is_directory=True)
        (site_root / 'assets').symlink_to(root / 'assets', target_is_directory=True)
        log = (td / 'serve.log').open('w')
        proc = subprocess.Popen(
            [str(binary), 'serve', '--config', str(cfg), '--root', str(site_root), '--listen', f'127.0.0.1:{port}', '--workers', '4'],
            cwd=root,
            stdout=log,
            stderr=log,
        )
        try:
            t0 = time.time()
            while True:
                if proc.poll() is not None or time.time() - t0 > 25:
                    raise RuntimeError(f'[{driver}] serve failed:\n{(td / "serve.log").read_text()}')
                try:
                    st, _, _ = http_req(port, '/__wprs/health')
                    if st == 200:
                        break
                except OSError:
                    time.sleep(0.05)

            for path, expected, needle in [
                ('/', 200, title.encode()),
                ('/hello-world/', 200, b'Hello world'),
                ('/category/uncategorized/', 200, b'Hello world'),
                ('/?s=Hello', 200, b'Hello world'),
                ('/feed/', 200, b'<rss'),
                ('/wp-sitemap.xml', 200, b'<sitemapindex'),
                ('/wp-json/wp/v2/posts', 200, b'Hello world'),
                ('/wp-json/wp/v2/categories', 200, b'Uncategorized'),
                ('/nonexistent-page-xyz/', 404, b''),
            ]:
                st, _, data = http_req(port, path)
                assert st == expected, f'[{driver}] {path}: got {st}, expected {expected}\n{data[:300]}'
                if needle:
                    assert needle in data, f'[{driver}] {path}: missing {needle!r}'

            st, hdrs, _ = http_req(port, '/wp-login.php')
            assert st == 200
            cookies = SimpleCookie()
            for k, v in hdrs:
                if k.lower() == 'set-cookie':
                    cookies.load(v)
            form = urlencode({
                'log': 'admin',
                'pwd': 'TestPass123!',
                'redirect_to': f'{url}/wp-admin/',
                'testcookie': '1',
            }).encode()
            st, hdrs, body = http_req(
                port, '/wp-login.php', method='POST', body=form,
                cookie='; '.join(f'{k}={v.value}' for k, v in cookies.items()),
                headers={'Content-Type': 'application/x-www-form-urlencoded'},
            )
            assert st == 302, f'[{driver}] login failed: {st} {body[:300]}'
            for k, v in hdrs:
                if k.lower() == 'set-cookie':
                    cookies.load(v)
            auth_cookie = '; '.join(f'{k}={v.value}' for k, v in cookies.items() if v.value)

            for path in [
                '/wp-admin/',
                '/wp-admin/edit.php',
                '/wp-admin/post.php?post=1&action=edit',
                '/wp-admin/post-new.php',
                '/wp-admin/upload.php',
                '/wp-admin/upload.php?mode=list',
                '/wp-admin/edit-comments.php',
                '/wp-admin/users.php',
                '/wp-admin/options-general.php',
                '/wp-admin/themes.php',
                '/wp-admin/plugins.php',
                '/wp-admin/site-health.php',
            ]:
                st, _, data = http_req(port, path, cookie=auth_cookie)
                assert st == 200, f'[{driver}] admin {path}: got {st}\n{data[:300]}'

            # post.php with no action redirects to edit.php; Screen Options POST verifies nonce.
            st, hdrs, _ = http_req(port, '/wp-admin/post.php', cookie=auth_cookie)
            assert st == 302 and {k.lower(): v for k, v in hdrs}.get('location', '').endswith('/wp-admin/edit.php'), (
                f'[{driver}] bare post.php expected 302 to edit.php, got {st}'
            )
            st, _, edit_screen_html = http_req(port, '/wp-admin/edit.php', cookie=auth_cookie)
            assert st == 200
            screen_nonce_m = re.search(rb'name="screenoptionnonce" value="([0-9a-f]+)"', edit_screen_html)
            assert screen_nonce_m, f'[{driver}] missing screenoptionnonce on edit.php'
            st, _, _ = http_req(
                port, '/wp-admin/edit.php', method='POST',
                body=urlencode({
                    'wp_screen_options[option]': 'edit_post_per_page',
                    'wp_screen_options[value]': '25',
                    'screenoptionnonce': 'badnonce',
                    'screen-options-apply': 'Apply',
                }).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/x-www-form-urlencoded'},
            )
            assert st == 403, f'[{driver}] bad screenoptionnonce expected 403, got {st}'
            st, _, _ = http_req(
                port, '/wp-admin/edit.php', method='POST',
                body=urlencode({
                    'wp_screen_options[option]': 'edit_post_per_page',
                    'wp_screen_options[value]': '25',
                    'screenoptionnonce': screen_nonce_m.group(1).decode(),
                    'screen-options-apply': 'Apply',
                }).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/x-www-form-urlencoded'},
            )
            assert st == 302, f'[{driver}] valid screen options POST expected 302, got {st}'
            st, _, edit_after_opts = http_req(port, '/wp-admin/edit.php', cookie=auth_cookie)
            assert st == 200 and b'value="25"' in edit_after_opts, f'[{driver}] saved per_page=25 not reflected on edit.php'

            _, _, post_html = http_req(port, '/wp-admin/post.php?post=1&action=edit', cookie=auth_cookie)
            api_pos = post_html.find(b'wpApiSettings')
            assert api_pos != -1
            pos = post_html.find(b'"nonce":"', api_pos)
            assert pos != -1
            end = post_html.find(b'"', pos + 9)
            nonce = post_html[pos + 9:end].decode()

            st, headers, _ = http_req(port, '/favicon.ico')
            assert st == 302
            assert {k.lower(): v for k, v in headers}['location'].endswith(
                '/wp-includes/images/w-logo-gray-white-bg.png'
            )
            st, _, media = http_req(
                port, '/wp-json/wp/v2/media', method='POST',
                body=(root / 'wp-content/themes/twentytwentythree/screenshot.png').read_bytes(),
                cookie=auth_cookie,
                headers={
                    'Content-Type': 'image/png',
                    'Content-Disposition': 'attachment; filename="site-icon.png"',
                    'X-WP-Nonce': nonce,
                },
            )
            assert st == 201, f'[{driver}] upload site icon failed: {st} {media[:300]}'
            icon_id = json.loads(media)['id']
            st, _, settings = http_req(
                port, '/wp-json/wp/v2/settings', method='POST',
                body=json.dumps({'site_icon': icon_id}).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/json', 'X-WP-Nonce': nonce},
            )
            assert st == 200 and json.loads(settings)['site_icon'] == icon_id, settings[:300]
            st, headers, _ = http_req(port, '/favicon.ico')
            assert st == 302
            icon_url = {k.lower(): v for k, v in headers}['location']
            assert '/wp-content/uploads/' in icon_url and 'site-icon' in icon_url, icon_url
            st, _, icon = http_req(port, icon_url.removeprefix(url))
            assert st == 200 and icon.startswith(b'\x89PNG\r\n\x1a\n')
            st, _, home = http_req(port, '/')
            assert st == 200
            assert f'<link rel="icon" href="{icon_url}" sizes="32x32" />'.encode() in home
            assert b'sizes="192x192"' in home
            assert b'<link rel="apple-touch-icon"' in home
            assert b'<meta name="msapplication-TileImage"' in home

            st, _, created = http_req(
                port, '/wp-json/wp/v2/posts', method='POST',
                body=json.dumps({'title': f'Created on {driver}', 'content': 'Live E2E post', 'status': 'publish'}).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/json', 'X-WP-Nonce': nonce},
            )
            assert st == 201, f'[{driver}] REST create failed: {st} {created[:300]}'
            new_id = json.loads(created)['id']

            st, _, home_after = http_req(port, '/')
            assert st == 200 and f'Created on {driver}'.encode() in home_after

            st, _, updated = http_req(
                port, f'/wp-json/wp/v2/posts/{new_id}', method='POST',
                body=json.dumps({'title': f'Updated on {driver}'}).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/json', 'X-WP-Nonce': nonce},
            )
            assert st == 200 and f'Updated on {driver}'.encode() in updated

            # Page 2 of the posts feed (two posts, posts_per_rss = 1). RDF,
            # because RSS2 and Atom don't render site icons yet and this site
            # has one.
            st, headers, feed_page2 = http_req(port, '/?feed=rdf&paged=2')
            if st == 301:
                location = urlsplit({k.lower(): v for k, v in headers}['location'])
                st, _, feed_page2 = http_req(port, location.path + (f'?{location.query}' if location.query else ''))
            assert st == 200, f'[{driver}] paged feed: got {st}\n{feed_page2[:300]}'
            assert f'<title>Page 2 &#8211; {title}</title>'.encode() in feed_page2, feed_page2[:400]

            # REST trash -> already-trashed 410 -> REST restore -> REST force delete + error cases.
            st, _, _ = http_req(port, f'/wp-json/wp/v2/posts/{new_id}', method='DELETE')
            assert st == 401, f'[{driver}] unauthenticated DELETE expected 401, got {st}'
            st, _, _ = http_req(
                port, '/wp-json/wp/v2/posts/999999', method='DELETE',
                cookie=auth_cookie,
                headers={'X-WP-Nonce': nonce},
            )
            assert st == 404, f'[{driver}] missing post DELETE expected 404, got {st}'

            st, _, trashed_body = http_req(
                port, f'/wp-json/wp/v2/posts/{new_id}', method='DELETE',
                cookie=auth_cookie,
                headers={'X-WP-Nonce': nonce},
            )
            assert st == 200 and json.loads(trashed_body)['status'] == 'trash', (
                f'[{driver}] REST trash failed: {st} {trashed_body[:300]}'
            )
            st, _, again_body = http_req(
                port, f'/wp-json/wp/v2/posts/{new_id}', method='DELETE',
                cookie=auth_cookie,
                headers={'X-WP-Nonce': nonce},
            )
            assert st == 410, f'[{driver}] double REST trash expected 410, got {st} {again_body[:200]}'

            st, _, restored_body = http_req(
                port, f'/wp-json/wp/v2/posts/{new_id}', method='POST',
                body=json.dumps({'status': 'draft'}).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/json', 'X-WP-Nonce': nonce},
            )
            assert st == 200 and json.loads(restored_body)['status'] == 'draft', (
                f'[{driver}] REST restore failed: {st} {restored_body[:300]}'
            )

            # Admin post.php trash -> untrash -> trash -> permanent delete (+ bad nonce / missing post).
            st, _, edit_html = http_req(port, '/wp-admin/edit.php', cookie=auth_cookie)
            assert st == 200, f'[{driver}] edit.php failed: {st}'
            trash_m = re.search(
                rf'post\.php\?post={new_id}&amp;action=trash&amp;_wpnonce=([0-9a-f]+)'.encode(),
                edit_html,
            )
            assert trash_m, f'[{driver}] missing trash link on edit.php for post {new_id}'
            trash_nonce = trash_m.group(1).decode()

            st, _, _ = http_req(
                port, f'/wp-admin/post.php?post={new_id}&action=trash&_wpnonce=badnonce',
                cookie=auth_cookie,
            )
            assert st == 403, f'[{driver}] bad nonce post.php?action=trash expected 403, got {st}'

            st, hdrs, _ = http_req(
                port, f'/wp-admin/post.php?post={new_id}&action=trash&_wpnonce={trash_nonce}',
                cookie=auth_cookie,
            )
            loc = {k.lower(): v for k, v in hdrs}.get('location', '')
            assert st == 302 and 'trashed=1' in loc, f'[{driver}] admin trash failed: {st} {loc}'

            st, _, trash_html = http_req(port, '/wp-admin/edit.php?post_status=trash', cookie=auth_cookie)
            assert st == 200
            untrash_m = re.search(
                rf'post\.php\?post={new_id}&amp;action=untrash&amp;_wpnonce=([0-9a-f]+)'.encode(),
                trash_html,
            )
            assert untrash_m, f'[{driver}] missing untrash link in Trash for post {new_id}'
            untrash_nonce = untrash_m.group(1).decode()
            st, hdrs, _ = http_req(
                port, f'/wp-admin/post.php?post={new_id}&action=untrash&_wpnonce={untrash_nonce}',
                cookie=auth_cookie,
            )
            loc = {k.lower(): v for k, v in hdrs}.get('location', '')
            assert st == 302 and 'untrashed=1' in loc, f'[{driver}] admin untrash failed: {st} {loc}'

            # Bulk trash via edit.php, then permanent delete via post.php?action=delete.
            bulk_m = re.search(rb'name="_wpnonce" value="([0-9a-f]+)"', edit_html)
            assert bulk_m, f'[{driver}] missing bulk-posts nonce on edit.php'
            bulk_nonce = bulk_m.group(1).decode()
            st, hdrs, _ = http_req(
                port, f'/wp-admin/edit.php?action=trash&post[]={new_id}&_wpnonce={bulk_nonce}',
                cookie=auth_cookie,
            )
            loc = {k.lower(): v for k, v in hdrs}.get('location', '')
            assert st == 302 and 'trashed=1' in loc, f'[{driver}] bulk trash failed: {st} {loc}'

            st, _, trash_html = http_req(port, '/wp-admin/edit.php?post_status=trash', cookie=auth_cookie)
            assert st == 200
            del_m = re.search(
                rf'post\.php\?post={new_id}&amp;action=delete&amp;_wpnonce=([0-9a-f]+)'.encode(),
                trash_html,
            )
            assert del_m, f'[{driver}] missing delete link in Trash for post {new_id}'
            del_nonce = del_m.group(1).decode()
            st, hdrs, _ = http_req(
                port, f'/wp-admin/post.php?post={new_id}&action=delete&_wpnonce={del_nonce}',
                cookie=auth_cookie,
            )
            loc = {k.lower(): v for k, v in hdrs}.get('location', '')
            assert st == 302 and 'deleted=1' in loc, f'[{driver}] admin delete failed: {st} {loc}'

            st, _, _ = http_req(
                port, f'/wp-json/wp/v2/posts/{new_id}',
                cookie=auth_cookie,
                headers={'X-WP-Nonce': nonce},
            )
            assert st == 404, f'[{driver}] deleted post still reachable: {st}'

            # An RSS block for another host shows its error inside the block;
            # the rest of the post still renders.
            st, _, created = http_req(
                port, '/wp-json/wp/v2/posts', method='POST',
                body=json.dumps({
                    'title': f'RSS on {driver}',
                    'content': '<!-- wp:rss {"feedURL":"https://wordpress.org/news/feed/"} /-->',
                    'status': 'publish',
                }).encode(),
                cookie=auth_cookie,
                headers={'Content-Type': 'application/json', 'X-WP-Nonce': nonce},
            )
            assert st == 201, f'[{driver}] REST create RSS post failed: {st} {created[:300]}'
            rss_post = json.loads(created)
            rss_id = rss_post['id']
            rss_path = urlsplit(rss_post['link'])
            st, _, rss_page = http_req(port, rss_path.path + (f'?{rss_path.query}' if rss_path.query else ''))
            assert st == 200, f'[{driver}] RSS block post: got {st}\n{rss_page[:300]}'
            assert b'<strong>RSS Error:</strong>' in rss_page and f'RSS on {driver}'.encode() in rss_page
            st, _, _ = http_req(
                port, f'/wp-json/wp/v2/posts/{rss_id}?force=true', method='DELETE',
                cookie=auth_cookie,
                headers={'X-WP-Nonce': nonce},
            )
            assert st == 200

            st, _, media = http_req(
                port, '/wp-json/wp/v2/media', method='POST',
                body=(root / 'wp-content/themes/twentytwentythree/screenshot.png').read_bytes(),
                cookie=auth_cookie,
                headers={
                    'Content-Type': 'image/png',
                    'Content-Disposition': 'attachment; filename="site-icon.png"',
                    'X-WP-Nonce': nonce,
                },
            )
            assert st == 201, f'[{driver}] upload site icon failed: {st} {media[:300]}'
            icon = json.loads(media)
            settings_path = '/wp-admin/options-general.php'
            for value in (icon['id'], 'false'):
                st, _, settings = http_req(port, settings_path, cookie=auth_cookie)
                assert st == 200, settings[:300]
                settings_nonce = re.search(rb'name="_wpnonce" value="([^"]+)"', settings)
                assert settings_nonce
                st, _, response = http_req(
                    port, '/wp-admin/options.php', method='POST',
                    body=urlencode({
                        'action': 'update', 'option_page': 'general',
                        '_wpnonce': settings_nonce[1].decode(),
                        '_wp_http_referer': settings_path,
                        'blogname': title, 'home': url, 'siteurl': url,
                        'admin_email': 'admin@example.test',
                        'site_icon': value,
                    }).encode(),
                    cookie=auth_cookie,
                    headers={'Content-Type': 'application/x-www-form-urlencoded'},
                )
                assert st == 302, f'[{driver}] save site icon failed: {st} {response[:300]}'
                st, _, settings = http_req(port, settings_path, cookie=auth_cookie)
                assert st == 200, settings[:300]
                if value == icon['id']:
                    assert b'site-icon-preview settings has-site-icon' in settings
                    for preview in ('app', 'browser'):
                        assert f'id="{preview}-icon-preview" src="{icon["source_url"]}"'.encode() in settings
                    assert b'data-state="1"' in settings
                    assert b'remove-site-icon hidden' not in settings
                else:
                    assert b'site-icon-preview settings hidden' in settings
                    assert b'id="app-icon-preview" src=""' in settings
                    assert b'remove-site-icon hidden' in settings
            print(f'[{driver}] ALL LIVE WPRS E2E CHECKS PASSED!', flush=True)
        finally:
            proc.terminate()
            proc.wait(timeout=5)
            log.close()
    finally:
        shutil.rmtree(td, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', required=True)
    parser.add_argument('--driver', choices=['sqlite', 'postgres', 'mysql'], required=True)
    parser.add_argument('--postgres-url', default='')
    parser.add_argument('--mysql-url', default='')
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    run_suite(root, Path(args.binary).resolve(), args.driver, args.postgres_url, args.mysql_url)


if __name__ == '__main__':
    main()
