#!/usr/bin/env node
/**
 * Front-end Playwright screenshot + HTML capture for PHP SCF (8095) vs wprs (8094).
 *
 * Usage:
 *   NODE_PATH=<path-to-node_modules> node frontend_diff.mjs [out_dir]
 */
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';

const require = createRequire(import.meta.url);
const { chromium } = require('playwright-core');

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const PHP_BASE = process.env.SCF_E2E_PHP || 'http://127.0.0.1:8095';
const RUST_BASE = process.env.SCF_E2E_RUST || 'http://127.0.0.1:8094';
const OUT_DIR = path.resolve(process.argv[2] || 'wp-content/plugins/wprs-cf/parity/e2e/shots');
fs.mkdirSync(OUT_DIR, { recursive: true });

const PAGES = [
  { id: 'front_home', path: '/' },
  { id: 'front_e2e_post', path: '/e2e-post/' },
  { id: 'front_e2e_page', path: '/e2e-page/' },
  { id: 'front_category', path: '/category/uncategorized/' },
  { id: 'front_author', path: '/author/admin/' },
];

async function capture(browser, side, base) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await ctx.newPage();
  const results = {};

  for (const p of PAGES) {
    const consoleErrors = [];
    const failedReqs = [];
    const onConsole = (m) => { if (m.type() === 'error') consoleErrors.push(m.text()); };
    const onPageErr = (e) => consoleErrors.push(`pageerror: ${e.message}`);
    const onResp = (r) => {
      if (r.status() >= 400 && !r.url().includes('favicon.ico')) {
        failedReqs.push(`${r.status()} ${r.url()}`);
      }
    };
    page.on('console', onConsole);
    page.on('pageerror', onPageErr);
    page.on('response', onResp);

    const resp = await page.goto(base + p.path, { waitUntil: 'networkidle', timeout: 20000 });
    await page.waitForTimeout(300);
    const status = resp ? resp.status() : 0;
    const html = await page.content();
    fs.writeFileSync(path.join(OUT_DIR, `${p.id}_${side}.html`), html);
    await page.screenshot({
      path: path.join(OUT_DIR, `${p.id}_${side}.png`),
      fullPage: true,
    });

    page.off('console', onConsole);
    page.off('pageerror', onPageErr);
    page.off('response', onResp);

    results[p.id] = {
      path: p.path,
      status,
      bytes: Buffer.byteLength(html, 'utf8'),
      title: await page.title(),
      consoleErrors,
      failedReqs,
    };
  }
  await ctx.close();
  return results;
}

const browser = await chromium.launch({ executablePath: CHROME, headless: true });
try {
  const php = await capture(browser, 'php', PHP_BASE);
  const rust = await capture(browser, 'rust', RUST_BASE);
  const summary = { php, rust };
  fs.writeFileSync(path.join(OUT_DIR, 'frontend_report.json'), JSON.stringify(summary, null, 2) + '\n');
  console.log(JSON.stringify(summary, null, 2));
} finally {
  await browser.close();
}
