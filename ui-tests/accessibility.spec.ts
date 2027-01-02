import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import { dropMemoryZip, mock, mountLauncher, openCardMenu } from './app.js';
import { LARGE_MEMORY_ZIP_BASE64, SAMPLE_CHANGELOG } from './fixtures.js';

interface KnownViolation {
  screens: readonly string[];
  rule: string;
  target: string;
  reason: string;
}

const MAIN_SCREENS = [
  'main-900x600',
  'main-720x480',
  'main-signin-off',
  'main-warm',
  'main-graphite',
  'main-light',
  'menu-running',
  'menu-settings',
  'menu-signed-out',
  'menu-sources',
  'notice',
  'apps-claude',
  'apps-antigravity',
  'tour-offer',
] as const;

const MENU_SCREENS = ['menu-running', 'menu-settings', 'menu-signed-out', 'menu-sources'] as const;

// Known pre-existing axe-core findings on the untouched Electron/Tauri UI (step 2 must not edit src/**).
// Any violation not listed here fails the suite immediately.
const KNOWN_VIOLATIONS: readonly KnownViolation[] = [
  {
    screens: MAIN_SCREENS,
    rule: 'label-content-name-mismatch',
    target: 'button[aria-label="Open Main"]',
    reason: 'Card button aria-label ("Open Main") omits visible email/account-name/initial spans inside .card-open.',
  },
  {
    screens: MAIN_SCREENS,
    rule: 'label-content-name-mismatch',
    target: 'button[aria-label="Open Work"]',
    reason: 'Card button aria-label ("Open Work") omits visible email/account-name/initial spans inside .card-open.',
  },
  {
    screens: MAIN_SCREENS,
    rule: 'label-content-name-mismatch',
    target: 'button[aria-label="Open Personal"]',
    reason: 'Card button aria-label ("Open Personal") omits visible email/initial spans inside .card-open.',
  },
  {
    screens: MAIN_SCREENS,
    rule: 'label-content-name-mismatch',
    target: 'button[aria-label="Open Client"]',
    reason: 'Card button aria-label ("Open Client") omits visible email/account-name spans inside .card-open.',
  },
  {
    screens: MAIN_SCREENS,
    rule: 'label-content-name-mismatch',
    target: 'button[aria-label="Open Studio projects 2026"]',
    reason: 'Card button aria-label omits the visible initial span ("S") rendered inside .card-open.',
  },
  {
    screens: ['apps-antigravity'],
    rule: 'label-content-name-mismatch',
    target: '.card-open', // the only card there
    reason: 'Same as above, on the other side of the switch.',
  },
  {
    screens: MENU_SCREENS,
    rule: 'region',
    target: '#menu',
    reason: 'Floating #menu container sits directly under <body> outside the <main> landmark.',
  },
];

function isKnown(screen: string, rule: string, target: string): boolean {
  return KNOWN_VIOLATIONS.some(
    (item) => item.rule === rule && item.target === target && item.screens.includes(screen),
  );
}

async function expectAccessible(page: Page, screen: string): Promise<void> {
  const results = await new AxeBuilder({ page }).analyze();
  const unexpected: string[] = [];

  for (const violation of results.violations) {
    for (const node of violation.nodes) {
      const target = node.target.join(' ');
      if (!isKnown(screen, violation.id, target)) {
        unexpected.push(
          `[${screen}] ${violation.id} (${violation.impact ?? 'unknown'}): ${violation.help} | target="${target}" | ${node.failureSummary ?? ''}`,
        );
      }
    }
  }

  expect(unexpected, `Unexpected axe-core violations on ${screen}:\n${unexpected.join('\n')}`).toEqual([]);
}

test.describe('Accessibility audit (axe-core)', () => {
  test('main screen at 900x600', async ({ page }) => {
    await mountLauncher(page);
    await expectAccessible(page, 'main-900x600');
  });

  test('card menus (running, signed-out and memory sources)', async ({ page }) => {
    await mountLauncher(page);
    await openCardMenu(page, 1);
    await expectAccessible(page, 'menu-running');

    await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
    await expect(page.locator('#menu .menu-title')).toBeVisible();
    await expectAccessible(page, 'menu-sources');
    await page.keyboard.press('Escape');

    await openCardMenu(page, 2);
    await expectAccessible(page, 'menu-signed-out');
  });

  test('card menu, notice and settings page of a shell with settings', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await openCardMenu(page, 1);
    await expectAccessible(page, 'menu-settings');
    await page.getByRole('menuitem', { name: 'Create desktop shortcut' }).click();
    await expect(page.getByRole('status')).not.toBeEmpty();
    await expectAccessible(page, 'notice');
    await page.keyboard.press('Control+,');
    await expectAccessible(page, 'settings');
  });

  test('the switch between apps, on both sides', async ({ page }) => {
    const first = { id: 'antigravity-main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null };
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS, antigravity: [first] } });
    await expectAccessible(page, 'apps-claude');
    await page.getByRole('radio', { name: 'Antigravity' }).click();
    await page.waitForFunction(() => !document.documentElement.classList.contains('fading'));
    await expectAccessible(page, 'apps-antigravity');
  });

  test('main screen with sign-in unavailable', async ({ page }) => {
    await mountLauncher(page, { state: { signInAvailable: false } });
    await expect(page.locator('#signin-note')).toBeVisible();
    await expectAccessible(page, 'main-signin-off');
  });

  test('720x480 minimum window with statuses', async ({ page }) => {
    await mountLauncher(page, {
      viewport: { width: 720, height: 480 },
      running: ['work', 'personal'],
      state: { checking: ['studio'] },
    });
    await expectAccessible(page, 'main-720x480');
  });

  test('account dialogs (rename, remove, edit details, add account)', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Rename' }).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expectAccessible(page, 'dialog-rename');
    await page.locator('#dialog-cancel').click();

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Remove' }).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expectAccessible(page, 'dialog-remove');
    await page.locator('#dialog-cancel').click();

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Edit details' }).click();
    await page.locator('#details-email').fill('not-an-email');
    await page.locator('#details-confirm').click();
    await expect(page.locator('#details-error')).toBeVisible();
    await expectAccessible(page, 'dialog-edit-details');
    await page.locator('#details-cancel').click();

    await page.locator('#add-account').click();
    await expect(page.locator('#details')).toHaveAttribute('open', '');
    await expectAccessible(page, 'dialog-add-account');
  });

  test('settings in every palette', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    for (const theme of ['warm', 'graphite', 'light']) {
      await page.evaluate((t) => { document.documentElement.dataset.theme = t; }, theme);
      await expectAccessible(page, `main-${theme}`);
    }
    await page.click('#settings-open');
    for (const theme of ['Light', 'Graphite', 'Warm dark']) {
      await page.getByText(theme, { exact: true }).click();
      await expectAccessible(page, `settings-${theme}`);
    }
  });

  test('sign-in dialog phases', async ({ page }) => {
    await mountLauncher(page);

    await page.locator('#add-account').click();
    await page.locator('#details-name').fill('Side project');
    await page.locator('#details-email').fill('john@side.example');
    await page.locator('#details-confirm').click();
    await mock.signIn(page, { phase: 'starting', step: 'preparing' });
    await expectAccessible(page, 'dialog-signin-starting');

    await mock.signIn(page, { phase: 'waiting' });
    await mock.resolveStart(page, null);
    await expectAccessible(page, 'dialog-signin-waiting');

    await mock.signIn(page, { phase: 'notSaved' });
    await expectAccessible(page, 'dialog-signin-notsaved');
  });

  test('receive memories dialogs (warning, step 1 with zip, step 2 multi-part)', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
    await page.locator('#menu button').first().click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expectAccessible(page, 'dialog-memories-warning');

    await page.locator('#dialog-confirm').click();
    await dropMemoryZip(page, LARGE_MEMORY_ZIP_BASE64);
    await expect(page.locator('#memories-files')).toBeVisible();
    await expectAccessible(page, 'dialog-memories-step1-zip');

    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-split')).toBeVisible();
    await expectAccessible(page, 'dialog-memories-step2-multiparts');
  });

  test('the tour, and its offer', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mountLauncher(page, { offerTour: true, state: { settings: { ...DEFAULT_SETTINGS } } });
    await expect(page.locator('#tour-offer')).toBeVisible();
    await expectAccessible(page, 'tour-offer');
    await page.click('#tour-start');
    await expectAccessible(page, 'tour-first-step');
    for (let i = 0; i < 2; i += 1) await page.keyboard.press('ArrowRight');
    await expectAccessible(page, 'tour-card-menu');
  });

  test('update and what\'s new dialogs', async ({ page }) => {
    await mountLauncher(page);

    await mock.update(page, { phase: 'available', version: '1.1.0' });
    await expect(page.locator('#update')).toHaveAttribute('open', '');
    await expectAccessible(page, 'dialog-update-available');

    await mock.update(page, { phase: 'downloading', version: '1.1.0', percent: 42 });
    await expectAccessible(page, 'dialog-update-downloading');

    await mock.update(page, { phase: 'failed', version: '1.1.0' });
    await expectAccessible(page, 'dialog-update-failed');
    await page.locator('#update-later').click();

    await mock.setHistory(page, SAMPLE_CHANGELOG);
    await page.locator('#whatsnew-link').click();
    await expect(page.locator('#whatsnew')).toHaveAttribute('open', '');
    await page.locator('#whatsnew summary').first().click();
    await expectAccessible(page, 'dialog-whatsnew');
  });
});
