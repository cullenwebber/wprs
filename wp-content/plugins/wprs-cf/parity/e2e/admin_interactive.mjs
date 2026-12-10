#!/usr/bin/env node
/**
 * Deep interactive wp-admin button/control click-through audit on PHP (8095) and wprs (8094).
 *
 * Usage:
 *   NODE_PATH=<path-to-node_modules> node admin_interactive.mjs [out_dir]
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

function monitor(page) {
  const errs = [];
  const fails = [];
  const onC = (m) => { if (m.type() === 'error') errs.push(m.text()); };
  const onP = (e) => errs.push(`pageerror: ${e.message}`);
  const onR = (r) => {
    if (r.status() >= 400 && !r.url().includes('favicon.ico')) {
      fails.push(`${r.status()} ${r.request().method()} ${r.url()}`);
    }
  };
  page.on('console', onC);
  page.on('pageerror', onP);
  page.on('response', onR);
  return {
    reset() { errs.length = 0; fails.length = 0; },
    snap() { return { consoleErrors: [...errs], failedReqs: [...fails] }; },
    off() { page.off('console', onC); page.off('pageerror', onP); page.off('response', onR); },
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
}

async function runPhpInteractive(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await ctx.newPage();
  page.on('dialog', (d) => d.accept().catch(() => {}));
  const mon = monitor(page);
  await login(page, PHP_BASE);
  const out = {};

  // 1. Field group list & row actions
  mon.reset();
  await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_type=acf-field-group`, { waitUntil: 'networkidle' });
  const listRowActions = await page.evaluate(() =>
    Array.from(document.querySelectorAll('table.wp-list-table tbody tr:first-child .row-actions a')).map((a) => ({
      text: a.textContent.trim(),
      href: a.getAttribute('href'),
    }))
  );
  out.fg_list = { rows: await page.locator('table.wp-list-table tbody tr').count(), rowActions: listRowActions, ...mon.snap() };

  // 2. Edit field group screen: expand first field, check field settings tabs & type options, check location & group tabs
  const editLink = listRowActions.find((a) => a.text === 'Edit');
  if (editLink) {
    mon.reset();
    await page.goto(editLink.href.startsWith('http') ? editLink.href : `${PHP_BASE}/wp-admin/${editLink.href}`, { waitUntil: 'networkidle' });
    // Expand first field
    await page.locator('.acf-field-object .edit-field').first().click({ timeout: 5000 }).catch(() => {});
    await page.waitForTimeout(300);
    const fieldTabs = await page.evaluate(() =>
      Array.from(document.querySelectorAll('.acf-field-object.open .acf-tab-button, .acf-field-object.open .acf-tab-group a')).map((a) => a.textContent.trim())
    );
    const fieldTypes = await page.evaluate(() =>
      Array.from(document.querySelectorAll('.acf-field-object.open select.field-type option')).map((o) => o.value)
    );
    // Click each field tab
    const tabClicks = [];
    for (const t of fieldTabs) {
      const el = page.locator('.acf-field-object.open .acf-tab-button, .acf-field-object.open .acf-tab-group a').filter({ hasText: t }).first();
      if (await el.count()) {
        await el.click({ timeout: 3000 }).catch(() => {});
        await page.waitForTimeout(100);
        tabClicks.push(t);
      }
    }
    // Check group settings tabs
    const groupTabEls = page.locator('#acf-field-group-options .acf-tab-group a');
    const groupTabs = [];
    const gCount = await groupTabEls.count();
    for (let i = 0; i < gCount; i++) {
      const txt = (await groupTabEls.nth(i).textContent()).trim();
      await groupTabEls.nth(i).click({ timeout: 3000 }).catch(() => {});
      await page.waitForTimeout(100);
      groupTabs.push(txt);
    }
    // Click Add Field (without saving)
    const beforeFields = await page.locator('.acf-field-object').count();
    await page.locator('a.add-field').first().click({ timeout: 5000 }).catch(() => {});
    await page.waitForTimeout(300);
    const afterFields = await page.locator('.acf-field-object').count();
    out.fg_edit = {
      fieldTabs,
      tabClicks,
      fieldTypesCount: fieldTypes.length,
      groupTabs,
      addFieldBefore: beforeFields,
      addFieldAfter: afterFields,
      addFieldWorked: afterFields > beforeFields,
      ...mon.snap(),
    };
  }

  // 3. Duplicate -> Trash -> Restore -> Delete permanently on PHP
  mon.reset();
  await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_type=acf-field-group`, { waitUntil: 'networkidle' });
  const dupHref = await page.evaluate(() => {
    const a = document.querySelector('table.wp-list-table tbody tr:first-child .row-actions .acf-duplicate-field-group a, table.wp-list-table tbody tr:first-child .row-actions a[href*="acfduplicate"]');
    return a ? a.getAttribute('href') : null;
  });
  if (dupHref) {
    await page.goto(dupHref.startsWith('http') ? dupHref : `${PHP_BASE}/wp-admin/${dupHref}`, { waitUntil: 'networkidle' });
    const afterDupRows = await page.locator('table.wp-list-table tbody tr').count();
    // Find copy row and trash it
    const trashHref = await page.evaluate(() => {
      for (const tr of document.querySelectorAll('table.wp-list-table tbody tr')) {
        if (tr.innerText.includes('(copy)')) {
          const a = tr.querySelector('.row-actions .trash a, a.submitdelete');
          if (a) return a.getAttribute('href');
        }
      }
      return null;
    });
    let trashed = false, restored = false, deleted = false;
    if (trashHref) {
      await page.goto(trashHref.startsWith('http') ? trashHref : `${PHP_BASE}/wp-admin/${trashHref}`, { waitUntil: 'networkidle' });
      trashed = true;
      await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_status=trash&post_type=acf-field-group`, { waitUntil: 'networkidle' });
      const restoreHref = await page.evaluate(() => {
        const a = document.querySelector('table.wp-list-table tbody tr .row-actions .untrash a');
        return a ? a.getAttribute('href') : null;
      });
      if (restoreHref) {
        await page.goto(restoreHref.startsWith('http') ? restoreHref : `${PHP_BASE}/wp-admin/${restoreHref}`, { waitUntil: 'networkidle' });
        restored = true;
        // Now trash again and delete permanently so DB stays clean
        await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_type=acf-field-group`, { waitUntil: 'networkidle' });
        const trashAgain = await page.evaluate(() => {
          for (const tr of document.querySelectorAll('table.wp-list-table tbody tr')) {
            if (tr.innerText.includes('(copy)')) {
              const a = tr.querySelector('.row-actions .trash a, a.submitdelete');
              if (a) return a.getAttribute('href');
            }
          }
          return null;
        });
        if (trashAgain) {
          await page.goto(trashAgain.startsWith('http') ? trashAgain : `${PHP_BASE}/wp-admin/${trashAgain}`, { waitUntil: 'networkidle' });
          await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_status=trash&post_type=acf-field-group`, { waitUntil: 'networkidle' });
          const delHref = await page.evaluate(() => {
            const a = document.querySelector('table.wp-list-table tbody tr .row-actions .delete a');
            return a ? a.getAttribute('href') : null;
          });
          if (delHref) {
            await page.goto(delHref.startsWith('http') ? delHref : `${PHP_BASE}/wp-admin/${delHref}`, { waitUntil: 'networkidle' });
            deleted = true;
          }
        }
      }
    }
    out.fg_lifecycle = { afterDupRows, trashed, restored, deleted, ...mon.snap() };
  }

  // 4. Term 1 edit screen save + reload roundtrip on PHP
  mon.reset();
  await page.goto(`${PHP_BASE}/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post`, { waitUntil: 'networkidle' });
  const termInput = page.locator('input[name="acf[field_e2e_text]"]').first();
  if (await termInput.count()) {
    const orig = await termInput.inputValue();
    await termInput.fill('Term Roundtrip Test');
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
      page.locator('input[type="submit"][value="Update"]').click(),
    ]);
    await page.goto(`${PHP_BASE}/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post`, { waitUntil: 'networkidle' });
    const afterSave = await page.locator('input[name="acf[field_e2e_text]"]').first().inputValue();
    // Restore original value
    await page.locator('input[name="acf[field_e2e_text]"]').first().fill(orig);
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
      page.locator('input[type="submit"][value="Update"]').click(),
    ]);
    out.term1_roundtrip = { orig, afterSave, persisted: afterSave === 'Term Roundtrip Test', ...mon.snap() };
  }

  // 5. User 1 (profile.php) edit screen save + reload roundtrip on PHP
  mon.reset();
  await page.goto(`${PHP_BASE}/wp-admin/profile.php`, { waitUntil: 'networkidle' });
  const userInput = page.locator('input[name="acf[field_e2e_text]"]').first();
  if (await userInput.count()) {
    const orig = await userInput.inputValue();
    await userInput.fill('User Roundtrip Test');
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
      page.locator('#submit').click(),
    ]);
    await page.goto(`${PHP_BASE}/wp-admin/profile.php`, { waitUntil: 'networkidle' });
    const afterSave = await page.locator('input[name="acf[field_e2e_text]"]').first().inputValue();
    await page.locator('input[name="acf[field_e2e_text]"]').first().fill(orig);
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
      page.locator('#submit').click(),
    ]);
    out.user1_roundtrip = { orig, afterSave, persisted: afterSave === 'User Roundtrip Test', ...mon.snap() };
  }

  // 6. Tools screen on PHP (Generate PHP)
  mon.reset();
  await page.goto(`${PHP_BASE}/wp-admin/edit.php?post_type=acf-field-group&page=acf-tools`, { waitUntil: 'networkidle' });
  const chk = page.locator('input[name="keys[]"]').first();
  if (await chk.count()) {
    await chk.check();
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
      page.locator('button[name="action"][value="generate"]').click(),
    ]);
    const phpCode = await page.locator('#acf-export-textarea').inputValue().catch(() => '');
    out.tools_generate_php = { worked: phpCode.includes('acf_add_local_field_group'), length: phpCode.length, ...mon.snap() };
  }

  mon.off();
  await ctx.close();
  return out;
}

async function runRustInteractive(browser) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await ctx.newPage();
  page.on('dialog', (d) => d.accept().catch(() => {}));
  const mon = monitor(page);
  await login(page, RUST_BASE);
  const out = {};

  // 1. Legacy Tools screen (admin.php?page=wprs-cf&action=tools)
  mon.reset();
  const toolsResp = await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf&action=tools`, { waitUntil: 'networkidle' });
  await page.screenshot({ path: path.join(OUT_DIR, 'admin_wprs_cf_tools_real_rust.png'), fullPage: true });
  out.wprs_cf_tools_page = {
    status: toolsResp.status(),
    heading: await page.locator('#wpbody-content h1, #wpbody-content h2').first().textContent().catch(() => ''),
    buttons: await page.evaluate(() => Array.from(document.querySelectorAll('#wpbody-content button, #wpbody-content a.scf-btn')).map((b) => b.textContent.trim())),
    ...mon.snap(),
  };

  // 2. Legacy Add New Field Group screen: test every button, tab, field type, location rule, save!
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf&action=new`, { waitUntil: 'networkidle' });
  const beforeCards = await page.locator('.wprs-cf-field-card').count();
  await page.locator('#wprs-cf-add-field-top').click();
  await page.waitForTimeout(200);
  const afterTopAdd = await page.locator('.wprs-cf-field-card').count();
  await page.locator('#wprs-cf-add-field').click();
  await page.waitForTimeout(200);
  const afterBottomAdd = await page.locator('.wprs-cf-field-card').count();

  // Check field type options on first card
  const typeSelect = page.locator('.wprs-cf-field-card').first().locator('select[name*="[type]"]');
  const typeValues = await typeSelect.evaluate((s) => Array.from(s.options).map((o) => o.value));

  // Cycle through the 12 ported field types on card 0 and make sure no JS errors occur
  const portedTypes = ['text', 'textarea', 'number', 'range', 'email', 'url', 'password', 'select', 'checkbox', 'radio', 'button_group', 'true_false'];
  const typeSwitchResults = {};
  for (const t of portedTypes) {
    if (typeValues.includes(t)) {
      await typeSelect.selectOption(t);
      await page.waitForTimeout(50);
      typeSwitchResults[t] = 'supported';
    } else {
      typeSwitchResults[t] = 'missing_in_ui';
    }
  }
  await typeSelect.selectOption('text');

  // Click field inner tabs on card 0
  const fieldTabBtns = page.locator('.wprs-cf-field-card').first().locator('.scf-field-tabs button');
  const fieldTabsClicked = [];
  for (let i = 0; i < (await fieldTabBtns.count()); i++) {
    const txt = (await fieldTabBtns.nth(i).textContent()).trim();
    await fieldTabBtns.nth(i).click();
    await page.waitForTimeout(50);
    fieldTabsClicked.push(txt);
  }
  // Click back to General tab
  await fieldTabBtns.first().click();

  // Click group settings tabs (Location Rules, Presentation, Group Settings)
  const groupTabBtns = page.locator('.scf-tabs button.scf-tab');
  const groupTabsClicked = [];
  for (let i = 0; i < (await groupTabBtns.count()); i++) {
    const txt = (await groupTabBtns.nth(i).textContent()).trim();
    await groupTabBtns.nth(i).click();
    await page.waitForTimeout(50);
    const activePanel = await page.locator('.scf-tab-panel.is-active').getAttribute('data-settings-panel');
    groupTabsClicked.push({ tab: txt, activePanel });
  }
  await groupTabBtns.first().click();

  // Test location rules: click 'and', click '+ Add rule group', remove extra
  const locBefore = await page.locator('.scf-loc-row').count();
  await page.locator('.scf-loc-add-and').first().click();
  await page.waitForTimeout(100);
  const locAfterAnd = await page.locator('.scf-loc-row').count();
  await page.locator('#scf-add-loc-group').click();
  await page.waitForTimeout(100);
  const locGroupsAfterAdd = await page.locator('.scf-loc-group').count();

  // Remove second field card and extra location rules, fill a real group and SAVE!
  const removeFieldBtn = page.locator('.wprs-cf-field-card').nth(1).locator('button:has-text("Delete"), button:has-text("Remove"), .scf-remove-field').first();
  if (await removeFieldBtn.count()) {
    await removeFieldBtn.click();
    await page.waitForTimeout(100);
  }
  await page.locator('input[name="group_title"]').fill('UI Clickthrough Test Group');
  await page.locator('.wprs-cf-field-card').first().locator('input[name*="[label]"]').fill('Click Test Field');
  await page.locator('.wprs-cf-field-card').first().locator('input[name*="[name]"]').fill('click_test_field');
  await page.screenshot({ path: path.join(OUT_DIR, 'admin_wprs_cf_filled_rust.png'), fullPage: true });

  await Promise.all([
    page.waitForNavigation({ waitUntil: 'networkidle', timeout: 20000 }).catch(() => {}),
    page.locator('#wprs-cf-group-form button[type="submit"]').first().click(),
  ]);
  const afterSaveUrl = page.url();
  const listAfterSave = await page.evaluate(() =>
    Array.from(document.querySelectorAll('table tbody tr')).map((tr) => tr.innerText.trim().replace(/\s+/g, ' ').slice(0, 140))
  );
  await page.screenshot({ path: path.join(OUT_DIR, 'admin_wprs_cf_after_save_rust.png'), fullPage: true });

  out.wprs_cf_new_and_save = {
    beforeCards,
    afterTopAdd,
    afterBottomAdd,
    typeValues,
    typeSwitchResults,
    fieldTabsClicked,
    groupTabsClicked,
    locBefore,
    locAfterAnd,
    locGroupsAfterAdd,
    afterSaveUrl,
    listAfterSave,
    savedVisibleInList: listAfterSave.some((r) => r.includes('UI Clickthrough Test Group')),
    ...mon.snap(),
  };

  // 3. Test Post 17 edit screen WHILE our legacy group exists (to verify if legacy meta box renders on post.php!)
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/post.php?post=17&action=edit`, { waitUntil: 'networkidle' });
  await page.waitForTimeout(1000);
  await page.screenshot({ path: path.join(OUT_DIR, 'admin_edit_post_17_with_legacy_group_rust.png'), fullPage: true });
  out.post17_with_legacy_group = {
    hasGroupTitle: await page.evaluate(() => (document.body.innerText || '').includes('UI Clickthrough Test Group')),
    hasFieldInput: (await page.locator('input[name*="click_test_field"]').count()) > 0,
    ...mon.snap(),
  };

  // 4. Test Toggle, Duplicate, Export, Delete on legacy list screen
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf`, { waitUntil: 'networkidle' });
  // Edit link
  const editHref = await page.locator('table tbody tr:first-child a[href*="action=edit"]').first().getAttribute('href').catch(() => null);
  let editReloadWorked = false;
  if (editHref) {
    await page.goto(`${RUST_BASE}/wp-admin/${editHref}`, { waitUntil: 'networkidle' });
    editReloadWorked = (await page.locator('input[name="group_title"]').inputValue().catch(() => '')) === 'UI Clickthrough Test Group';
  }
  // Toggle active/inactive
  await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf`, { waitUntil: 'networkidle' });
  const toggleBtn = page.locator('table tbody tr:first-child button:has-text("Deactivate"), table tbody tr:first-child button:has-text("Activate")').first();
  let toggledUrl = null;
  if (await toggleBtn.count()) {
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 15000 }).catch(() => {}),
      toggleBtn.click(),
    ]);
    toggledUrl = page.url();
  }
  // Duplicate
  const dupBtn = page.locator('table tbody tr:first-child button:has-text("Duplicate")').first();
  let dupUrl = null, rowsAfterDup = 0;
  if (await dupBtn.count()) {
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 15000 }).catch(() => {}),
      dupBtn.click(),
    ]);
    dupUrl = page.url();
    rowsAfterDup = await page.locator('table tbody tr').count();
  }
  // Export JSON
  const expHref = await page.locator('table tbody tr:first-child a[href*="action=export"]').first().getAttribute('href').catch(() => null);
  let exportJsonValid = false;
  if (expHref) {
    const expResp = await page.request.get(`${RUST_BASE}/wp-admin/${expHref}`);
    const expText = await expResp.text();
    try {
      const parsed = JSON.parse(expText);
      exportJsonValid = Array.isArray(parsed) || (parsed && typeof parsed === 'object');
    } catch {
      exportJsonValid = false;
    }
  }
  // Delete all temporary UI Clickthrough groups (clean up!)
  let deletedCount = 0;
  while (await page.locator('table tbody tr button:has-text("Delete")').count() > 0) {
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 15000 }).catch(() => {}),
      page.locator('table tbody tr button:has-text("Delete")').first().click(),
    ]);
    deletedCount++;
    if (deletedCount > 5) break;
  }
  out.wprs_cf_list_actions = {
    editReloadWorked,
    toggledUrl,
    dupUrl,
    rowsAfterDup,
    exportJsonValid,
    deletedCount,
    ...mon.snap(),
  };

  // 5. Test Tools Import JSON on WPRS (import -> verify -> clean up)
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/admin.php?page=wprs-cf&action=tools`, { waitUntil: 'networkidle' });
  const importTa = page.locator('textarea[name="import_json"]').first();
  let importWorked = false;
  if (await importTa.count()) {
    await importTa.fill(JSON.stringify([{
      key: 'group_e2e_import_tmp',
      title: 'Imported Temp Group',
      fields: [{ key: 'field_imp_1', label: 'Imp Text', name: 'imp_text', type: 'text' }],
      location: [[{ param: 'post_type', operator: '==', value: 'post' }]],
      active: true,
    }]));
    await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 15000 }).catch(() => {}),
      page.locator('button:has-text("Import")').first().click(),
    ]);
    importWorked = page.url().includes('notice=imported') && await page.evaluate(() => document.body.innerText.includes('Imported Temp Group'));
    // Clean up imported group
    let impDel = 0;
    while (await page.locator('table tbody tr button:has-text("Delete")').count() > 0 && impDel < 5) {
      await Promise.all([
        page.waitForNavigation({ waitUntil: 'networkidle', timeout: 10000 }).catch(() => {}),
        page.locator('table tbody tr button:has-text("Delete")').first().click({ timeout: 5000 }),
      ]);
      impDel++;
    }
  }
  out.wprs_cf_tools_import = { importWorked, ...mon.snap() };

  // 6. Test standard Post 17 REST save/update via block editor on WPRS? Check term 1 & profile.php save with SCF active!
  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/term.php?taxonomy=category&tag_ID=1&post_type=post`, { waitUntil: 'networkidle' });
  const termUpdateBtn = page.locator('input[type="submit"][value="Update"]').first();
  let termSaveStatus = 0;
  if (await termUpdateBtn.count()) {
    const [resp] = await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 15000 }).catch(() => null),
      termUpdateBtn.click(),
    ]);
    termSaveStatus = resp ? resp.status() : 0;
  }
  out.rust_term1_save = { status: termSaveStatus, url: page.url(), ...mon.snap() };

  mon.reset();
  await page.goto(`${RUST_BASE}/wp-admin/profile.php`, { waitUntil: 'networkidle' });
  const profBtn = page.locator('#submit').first();
  let profSaveStatus = 0;
  if (await profBtn.count()) {
    const [resp] = await Promise.all([
      page.waitForNavigation({ waitUntil: 'networkidle', timeout: 15000 }).catch(() => null),
      profBtn.click(),
    ]);
    profSaveStatus = resp ? resp.status() : 0;
  }
  out.rust_user1_save = { status: profSaveStatus, url: page.url(), ...mon.snap() };

  mon.off();
  await ctx.close();
  return out;
}

const browser = await chromium.launch({ executablePath: CHROME, headless: true });
try {
  const php = await runPhpInteractive(browser);
  const rust = await runRustInteractive(browser);
  const res = { php, rust };
  fs.writeFileSync(path.join(OUT_DIR, 'admin_interactive_report.json'), JSON.stringify(res, null, 2) + '\n');
  console.log(JSON.stringify(res, null, 2));
} finally {
  await browser.close();
}
