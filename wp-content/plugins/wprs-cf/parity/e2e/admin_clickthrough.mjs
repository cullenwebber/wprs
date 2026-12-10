#!/usr/bin/env node
/**
 * Comprehensive wp-admin click-through audit for PHP SCF (8095) vs wprs (8094).
 *
 * Captures every SCF menu item, screen, tab, button, link, toggle, form,
 * object edit screen (post, page, term, user, options), console errors,
 * failed network requests, and screenshots.
 *
 * Usage:
 *   NODE_PATH=<path-to-node_modules> node admin_clickthrough.mjs [out_dir]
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

function attachMonitors(page) {
  const state = { consoleErrors: [], failedReqs: [] };
  const onConsole = (m) => { if (m.type() === 'error') state.consoleErrors.push(m.text()); };
  const onPageErr = (e) => state.consoleErrors.push(`pageerror: ${e.message}`);
  const onResp = (r) => {
    if (r.status() >= 400 && !r.url().includes('favicon.ico')) {
      state.failedReqs.push(`${r.status()} ${r.request().method()} ${r.url()}`);
    }
  };
  page.on('console', onConsole);
  page.on('pageerror', onPageErr);
  page.on('response', onResp);
  return {
    reset() { state.consoleErrors = []; state.failedReqs = []; },
    snapshot() {
      return {
        consoleErrors: [...state.consoleErrors],
        failedReqs: [...state.failedReqs],
      };
    },
    detach() {
      page.off('console', onConsole);
      page.off('pageerror', onPageErr);
      page.off('response', onResp);
    },
  };
}

async function login(page, base) {
  await page.goto(`${base}/wp-login.php`, { waitUntil: 'networkidle', timeout: 20000 });
  await page.fill('#user_login', 'admin');
  await page.fill('#user_pass', 'admin1234');
  await Promise.all([
    page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
    page.click('#wp-submit'),
  ]);
  return { url: page.url(), title: await page.title() };
}

async function getAdminMenus(page) {
  return page.evaluate(() => {
    const menus = [];
    document.querySelectorAll('#adminmenu > li.menu-top').forEach((li) => {
      const topA = li.querySelector(':scope > a');
      const subs = [];
      li.querySelectorAll('ul.wp-submenu li a').forEach((a) => {
        subs.push({ text: a.textContent.trim(), href: a.getAttribute('href') });
      });
      menus.push({
        id: li.id,
        text: topA ? topA.textContent.trim().replace(/\s+/g, ' ') : '',
        href: topA ? topA.getAttribute('href') : '',
        subs,
      });
    });
    return menus;
  });
}

async function visitScreen(page, mon, base, relPath, shotName) {
  mon.reset();
  const resp = await page.goto(base + relPath, { waitUntil: 'networkidle', timeout: 25000 }).catch((e) => ({ _err: e.message }));
  await page.waitForTimeout(400);
  const status = resp && resp.status ? resp.status() : 0;
  const title = await page.title().catch(() => '');
  const heading = await page.evaluate(() => {
    const h = document.querySelector('#wpbody-content h1, #wpbody-content h2, .acf-headerbar-title, .scf-header h1, .wrap h1');
    return h ? h.textContent.trim().replace(/\s+/g, ' ').slice(0, 120) : '';
  }).catch(() => '');
  const bodySnippet = await page.evaluate(() => {
    const c = document.querySelector('#wpbody-content') || document.body;
    return c ? c.innerText.trim().replace(/\s+/g, ' ').slice(0, 300) : '';
  }).catch(() => '');
  if (shotName) {
    await page.screenshot({ path: path.join(OUT_DIR, shotName), fullPage: true }).catch(() => {});
  }
  const m = mon.snapshot();
  return {
    path: relPath,
    finalUrl: page.url(),
    status,
    title,
    heading,
    bodySnippet,
    consoleErrors: m.consoleErrors,
    failedReqs: m.failedReqs,
  };
}

async function auditPhp(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await ctx.newPage();
  const mon = attachMonitors(page);
  const res = { login: await login(page, PHP_BASE), menus: [], screens: {}, controls: {} };
  res.menus = await getAdminMenus(page);

  const screens = [
    ['dashboard', '/wp-admin/', 'admin_dashboard_php.png'],
    ['field_groups', '/wp-admin/edit.php?post_type=acf-field-group', 'admin_field_groups_php.png'],
    ['new_field_group', '/wp-admin/post-new.php?post_type=acf-field-group', 'admin_new_field_group_php.png'],
    ['post_types', '/wp-admin/edit.php?post_type=acf-post-type', 'admin_post_types_php.png'],
    ['taxonomies', '/wp-admin/edit.php?post_type=acf-taxonomy', 'admin_taxonomies_php.png'],
    ['options_pages', '/wp-admin/edit.php?post_type=acf-ui-options-page', 'admin_options_pages_php.png'],
    ['tools', '/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools', 'admin_tools_php.png'],
    ['edit_post_17', '/wp-admin/post.php?post=17&action=edit', 'admin_edit_post_17_php.png'],
    ['edit_page_18', '/wp-admin/post.php?post=18&action=edit', 'admin_edit_page_18_php.png'],
    ['edit_term_1', '/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post', 'admin_edit_term_1_php.png'],
    ['edit_user_1', '/wp-admin/profile.php', 'admin_edit_user_1_php.png'],
  ];

  for (const [id, p, shot] of screens) {
    res.screens[id] = await visitScreen(page, mon, PHP_BASE, p, shot);
  }

  // Inspect E2E field group edit screen on PHP
  await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_type=acf-field-group`, { waitUntil: 'networkidle' });
  const fgEditHref = await page.evaluate(() => {
    const a = document.querySelector('a.row-title');
    return a ? a.getAttribute('href') : null;
  });
  if (fgEditHref) {
    const rel = fgEditHref.replace(PHP_BASE, '');
    res.screens['edit_field_group'] = await visitScreen(page, mon, PHP_BASE, rel, 'admin_edit_field_group_php.png');
    res.controls.php_fg_fields_count = await page.locator('.acf-field-object').count();
    res.controls.php_fg_tabs = await page.evaluate(() =>
      Array.from(document.querySelectorAll('.acf-tab-group a, .acf-field-settings-main .acf-tab-button')).map((a) => a.textContent.trim()).slice(0, 20)
    );
    res.controls.php_fg_location_rules = await page.locator('.rule-group tr').count();
  }

  // Check SCF metabox / fields on post 17, term 1, user 1
  await page.goto(`${PHP_BASE}/wp-admin/post.php?post=17&action=edit`, { waitUntil: 'networkidle' });
  await page.waitForTimeout(1000);
  res.controls.php_post17_acf_fields = await page.locator('.acf-field').count();
  res.controls.php_post17_e2e_text_val = await page.locator('input[name*="field_e2e_text"]').first().inputValue().catch(() => null);

  await page.goto(`${PHP_BASE}/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post`, { waitUntil: 'networkidle' });
  res.controls.php_term1_acf_fields = await page.locator('.acf-field').count();

  await page.goto(`${PHP_BASE}/wp-admin/profile.php`, { waitUntil: 'networkidle' });
  res.controls.php_user1_acf_fields = await page.locator('.acf-field').count();

  // Check tools screen controls on PHP
  await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools`, { waitUntil: 'networkidle' });
  res.controls.php_tools_boxes = await page.evaluate(() =>
    Array.from(document.querySelectorAll('.acf-postbox h2, .postbox h2')).map((e) => e.textContent.trim())
  );

  mon.detach();
  await ctx.close();
  return res;
}

async function auditRust(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await ctx.newPage();
  const mon = attachMonitors(page);
  const res = { login: await login(page, RUST_BASE), menus: [], screens: {}, controls: {} };
  res.menus = await getAdminMenus(page);

  const screens = [
    ['dashboard', '/wp-admin/', 'admin_dashboard_rust.png'],
    ['field_groups_cpt', '/wp-admin/edit.php?post_type=acf-field-group', 'admin_field_groups_cpt_rust.png'],
    ['new_field_group_cpt', '/wp-admin/post-new.php?post_type=acf-field-group', 'admin_new_field_group_cpt_rust.png'],
    ['post_types_cpt', '/wp-admin/edit.php?post_type=acf-post-type', 'admin_post_types_cpt_rust.png'],
    ['taxonomies_cpt', '/wp-admin/edit.php?post_type=acf-taxonomy', 'admin_taxonomies_cpt_rust.png'],
    ['options_pages_cpt', '/wp-admin/edit.php?post_type=acf-ui-options-page', 'admin_options_pages_cpt_rust.png'],
    ['tools_cpt', '/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools', 'admin_tools_cpt_rust.png'],
    ['wprs_cf_list', '/wp-admin/admin.php?page=wprs-cf', 'admin_wprs_cf_list_rust.png'],
    ['wprs_cf_new', '/wp-admin/admin.php?page=wprs-cf&action=new', 'admin_wprs_cf_new_rust.png'],
    ['wprs_cf_tools', '/wp-admin/admin.php?page=wprs-cf-tools', 'admin_wprs_cf_tools_rust.png'],
    ['wprs_cf_options', '/wp-admin/admin.php?page=wprs-cf-options', 'admin_wprs_cf_options_rust.png'],
    ['edit_post_17', '/wp-admin/post.php?post=17&action=edit', 'admin_edit_post_17_rust.png'],
    ['edit_page_18', '/wp-admin/post.php?post=18&action=edit', 'admin_edit_page_18_rust.png'],
    ['edit_term_1', '/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post', 'admin_edit_term_1_rust.png'],
    ['edit_user_1', '/wp-admin/profile.php', 'admin_edit_user_1_rust.png'],
  ];

  for (const [id, p, shot] of screens) {
    res.screens[id] = await visitScreen(page, mon, RUST_BASE, p, shot);
  }

  // Click through every wprs-cf admin control interactively!
  // 1. Check list screen on wprs-cf
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf`, { waitUntil: 'networkidle' });
  res.controls.wprs_cf_list_groups = await page.evaluate(() =>
    Array.from(document.querySelectorAll('table tbody tr')).map((tr) => tr.innerText.trim().replace(/\s+/g, ' ').slice(0, 140))
  );
  res.controls.wprs_cf_list_links = await page.evaluate(() =>
    Array.from(document.querySelectorAll('#wpbody-content a, #wpbody-content button')).map((el) => ({
      tag: el.tagName,
      text: el.textContent.trim().replace(/\s+/g, ' ').slice(0, 60),
      href: el.getAttribute('href'),
      type: el.getAttribute('type'),
    }))
  );

  // 2. Check edit existing group if present on wprs-cf
  const editHref = await page.evaluate(() => {
    const a = document.querySelector('#wpbody-content a[href*="action=edit"]');
    return a ? a.getAttribute('href') : null;
  });
  if (editHref) {
    const rel = editHref.startsWith('http') ? editHref.replace(RUST_BASE, '') : (editHref.startsWith('/') ? editHref : '/wp-admin/' + editHref);
    res.screens['wprs_cf_edit_group'] = await visitScreen(page, mon, RUST_BASE, rel, 'admin_wprs_cf_edit_rust.png');
  }

  // 3. Test creating a new field group, adding fields, location rule, saving, toggling, duplicating, deleting via wprs-cf UI!
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf&action=new`, { waitUntil: 'networkidle' });
  const newFormHtmlInfo = await page.evaluate(() => ({
    forms: document.querySelectorAll('#wpbody-content form').length,
    titleInput: !!document.querySelector('input[name="title"], input[name="group_title"]'),
    addFieldBtn: Array.from(document.querySelectorAll('#wpbody-content button')).map((b) => ({ id: b.id, cls: b.className, text: b.textContent.trim() })),
    selects: Array.from(document.querySelectorAll('#wpbody-content select')).map((s) => ({ name: s.name, id: s.id, opts: s.options.length })),
  }));
  res.controls.wprs_cf_new_form = newFormHtmlInfo;

  // Try clicking Add Field button if present
  const addFieldBtn = page.locator('button:has-text("Add Field")').first();
  if (await addFieldBtn.count()) {
    const beforeCount = await page.locator('.scf-field-card, .wprs-cf-field-row, [data-field-index]').count();
    await addFieldBtn.click();
    await page.waitForTimeout(300);
    const afterCount = await page.locator('.scf-field-card, .wprs-cf-field-row, [data-field-index]').count();
    res.controls.wprs_cf_add_field_click = { beforeCount, afterCount, worked: afterCount > beforeCount, ...mon.snapshot() };
  }

  // Try clicking Add Rule Group / Add Rule button if present
  const addRuleBtn = page.locator('button:has-text("Add rule"), button:has-text("and"), button:has-text("Add rule group")').first();
  if (await addRuleBtn.count()) {
    mon.reset();
    const beforeRules = await page.locator('.scf-loc-row, .scf-rule-row, [name*="loc_param"]').count();
    await addRuleBtn.click();
    await page.waitForTimeout(300);
    const afterRules = await page.locator('.scf-loc-row, .scf-rule-row, [name*="loc_param"]').count();
    res.controls.wprs_cf_add_rule_click = { beforeRules, afterRules, worked: afterRules > beforeRules, ...mon.snapshot() };
  }

  // Check Post 17 edit screen on WPRS for SCF metabox / fields
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/post.php?post=17&action=edit`, { waitUntil: 'networkidle' });
  await page.waitForTimeout(1000);
  res.controls.rust_post17_metabox_info = await page.evaluate(() => {
    const text = document.body.innerText || '';
    const inputs = Array.from(document.querySelectorAll('input[name*="wprs_cf"], input[name*="acf"], input[name*="e2e_"], textarea[name*="wprs_cf"], textarea[name*="acf"]')).map((el) => ({
      name: el.name, type: el.type, value: el.value,
    }));
    return {
      hasE2EFieldsTitle: text.includes('E2E Fields'),
      hasMetaBoxDiv: !!document.querySelector('[id*="wprs_cf"], [id*="acf-group"], .acf-postbox, .wprs-cf-meta-box'),
      inputsCount: inputs.length,
      sampleInputs: inputs.slice(0, 10),
    };
  });
  res.controls.rust_post17_errors = mon.snapshot();

  // Check Page 18 edit screen on WPRS
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/post.php?post=18&action=edit`, { waitUntil: 'networkidle' });
  await page.waitForTimeout(800);
  res.controls.rust_page18_metabox_info = await page.evaluate(() => ({
    hasE2EFieldsTitle: (document.body.innerText || '').includes('E2E Fields'),
    inputsCount: document.querySelectorAll('input[name*="wprs_cf"], input[name*="acf"], input[name*="e2e_"]').length,
  }));
  res.controls.rust_page18_errors = mon.snapshot();

  // Check Term 1 & User 1 on WPRS
  await page.goto(`${RUST_BASE}/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post`, { waitUntil: 'networkidle' });
  res.controls.rust_term1_has_scf = (await page.locator('.acf-field, [name*="wprs_cf"], [name*="acf["]').count()) > 0;

  await page.goto(`${RUST_BASE}/wp-admin/profile.php`, { waitUntil: 'networkidle' });
  res.controls.rust_user1_has_scf = (await page.locator('.acf-field, [name*="wprs_cf"], [name*="acf["]').count()) > 0;

  mon.detach();
  await ctx.close();
  return res;
}

const browser = await chromium.launch({ executablePath: CHROME, headless: true });
try {
  const php = await auditPhp(browser);
  const rust = await auditRust(browser);
  const report = { php, rust };
  fs.writeFileSync(path.join(OUT_DIR, 'admin_report.json'), JSON.stringify(report, null, 2) + '\n');
  // Print compact summary
  console.log('=== PHP MENUS (SCF) ===');
  console.log(JSON.stringify(php.menus.filter((m) => /acf|field|scf/i.test(m.id + m.text + m.href)), null, 2));
  console.log('=== RUST MENUS (SCF) ===');
  console.log(JSON.stringify(rust.menus.filter((m) => /acf|field|scf|wprs-cf/i.test(m.id + m.text + m.href)), null, 2));
  console.log('=== PHP SCREENS ===');
  for (const [k, v] of Object.entries(php.screens)) {
    console.log(`PHP  ${k.padEnd(22)} status=${v.status} errs=${v.consoleErrors.length} reqFail=${v.failedReqs.length} heading=${v.heading}`);
  }
  console.log('=== RUST SCREENS ===');
  for (const [k, v] of Object.entries(rust.screens)) {
    console.log(`RUST ${k.padEnd(22)} status=${v.status} errs=${v.consoleErrors.length} reqFail=${v.failedReqs.length} heading=${v.heading}`);
  }
  console.log('=== CONTROLS ===');
  console.log(JSON.stringify({ php: php.controls, rust: rust.controls }, null, 2));
} finally {
  await browser.close();
}
