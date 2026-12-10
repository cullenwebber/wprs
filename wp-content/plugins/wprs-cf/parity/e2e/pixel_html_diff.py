#!/usr/bin/env python3
"""Diff front-end HTML and PNG screenshots captured by frontend_diff.mjs.

Usage:
    python3 pixel_html_diff.py <shots_dir>
"""
import difflib
import json
import pathlib
import re
import sys
from PIL import Image, ImageChops

NONCE = re.compile(r'(nonce["\']?\s*[:=]\s*["\']?|_wpnonce=|"nonce":")[0-9a-f]{10}')


def norm_html(text: str, base: str) -> str:
    text = text.replace(base, '{{SITE}}').replace(base.replace('/', '\\/'), '{{SITE}}')
    text = NONCE.sub(lambda m: m.group(1) + '{{NONCE}}', text)
    return text


def pixel_diff(php_png: pathlib.Path, rust_png: pathlib.Path, diff_png: pathlib.Path) -> dict:
    a = Image.open(php_png).convert('RGB')
    b = Image.open(rust_png).convert('RGB')
    same_size = a.size == b.size
    w, h = max(a.width, b.width), max(a.height, b.height)
    ca = Image.new('RGB', (w, h), (255, 255, 255))
    cb = Image.new('RGB', (w, h), (255, 255, 255))
    ca.paste(a, (0, 0))
    cb.paste(b, (0, 0))
    diff = ImageChops.difference(ca, cb)
    # Count pixels where any channel differs.
    bbox = diff.getbbox()
    if bbox is None:
        diff_pixels = 0
    else:
        data = diff.getdata()
        diff_pixels = sum(1 for r, g, bl in data if r or g or bl)
    total = w * h
    if diff_pixels > 0:
        # Highlight differences clearly in red/magenta on faded composite.
        diff.save(diff_png)
    return {
        'php_size': list(a.size),
        'rust_size': list(b.size),
        'same_size': same_size,
        'diff_pixels': diff_pixels,
        'total_pixels': total,
        'diff_pct': round((diff_pixels / total) * 100.0, 3) if total else 0.0,
    }


def main():
    shots = pathlib.Path(sys.argv[1])
    report = json.loads((shots / 'frontend_report.json').read_text())
    out = {}
    for page_id in report['php']:
        p_html = norm_html((shots / f'{page_id}_php.html').read_text(), 'http://127.0.0.1:8095')
        r_html = norm_html((shots / f'{page_id}_rust.html').read_text(), 'http://127.0.0.1:8094')
        hdiff = list(difflib.unified_diff(p_html.splitlines(), r_html.splitlines(), 'php', 'rust', lineterm=''))
        (shots / f'{page_id}_html.diff').write_text('\n'.join(hdiff) + ('\n' if hdiff else ''))
        pdiff = pixel_diff(
            shots / f'{page_id}_php.png',
            shots / f'{page_id}_rust.png',
            shots / f'{page_id}_diff.png',
        )
        out[page_id] = {
            'path': report['php'][page_id]['path'],
            'status_php': report['php'][page_id]['status'],
            'status_rust': report['rust'][page_id]['status'],
            'html_identical': len(hdiff) == 0,
            'html_diff_lines': len(hdiff),
            'pixel': pdiff,
            'console_errors_php': report['php'][page_id]['consoleErrors'],
            'console_errors_rust': report['rust'][page_id]['consoleErrors'],
            'failed_reqs_php': report['php'][page_id]['failedReqs'],
            'failed_reqs_rust': report['rust'][page_id]['failedReqs'],
        }
    (shots / 'frontend_diff_summary.json').write_text(json.dumps(out, indent=2) + '\n')
    print(json.dumps(out, indent=2))


if __name__ == '__main__':
    main()
