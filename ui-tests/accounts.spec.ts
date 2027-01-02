import { expect, test } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import {
  activeElementSummary, assertCornerButtonsFitOneRow, expectShot, mock, mountLauncher, openCardMenu,
} from './app.js';
import { FIXED_TIME } from './fixtures.js';

test.describe('Accounts and main screen', () => {
  test('main screen, hover states and keyboard Tab order', async ({ page }) => {
    await mountLauncher(page);

    await expect(page.locator('#greeting-text')).toHaveText('Good afternoon, ');
    await expect(page.locator('.name')).toHaveText('John');
    await expect(page.locator('#version')).toHaveText('v1.0.5');
    await expectShot(page, '01-main');

    await page.locator('.card-open').nth(1).hover();
    await expectShot(page, '02-card-hover');

    await page.mouse.move(5, 300);
    const order: string[] = [];
    for (let i = 0; i < 16; i++) {
      await page.keyboard.press('Tab');
      order.push(await activeElementSummary(page));
      if (i === 2) await expectShot(page, '03-focus-card');
      if (i === 12) await expectShot(page, '03-focus-add');
    }
    expect(order).toEqual([
      'name clip | John',
      'pencil | Edit name',
      'card-open | Open Main',
      'card-menu | Options for Main',
      'card-open | Open Work',
      'card-menu | Options for Work',
      'card-open | Open Personal',
      'card-menu | Options for Personal',
      'card-open | Open Client',
      'card-menu | Options for Client',
      'card-open | Open Studio projects 2026',
      'card-menu | Options for Studio projects 2026',
      'add-account | + Add account',
      'whatsnew-link | What\'s new',
      'diagnostics | Copy diagnostics',
      'version | v1.0.5',
    ]);
  });

  test('the greeting changes when the PC wakes up in the same part of another day', async ({ page }) => {
    await page.clock.install();
    await mountLauncher(page);
    const greeting = page.locator('#greeting-text');
    await expect(greeting).toHaveText('Good afternoon, ');
    await page.clock.setFixedTime(new Date(FIXED_TIME.getTime() + 24 * 60 * 60 * 1000));
    await page.clock.runFor(31_000);
    await expect(greeting).not.toHaveText('Good afternoon, '); // never the same line twice in a row
  });

  test('greeting name hover and inline edit', async ({ page }) => {
    await mountLauncher(page);

    await page.locator('.name').hover();
    await expect(page.locator('.pencil')).toHaveCSS('opacity', '1');
    await expectShot(page, '04-name-hover');

    await page.locator('.name').click();
    await expect(page.locator('.name-input')).toBeFocused();
    await expect(page.locator('.name-input')).toHaveValue('John');
    await expectShot(page, '04-name-edit');

    await page.keyboard.press('Escape');
    await expect(page.locator('.name')).toBeFocused();
    await expect(page.locator('.name')).toHaveText('John');
  });

  test('card menus, keyboard arrows, Escape focus restore and disabled tooltips', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await expectShot(page, '05-menu-running');

    await page.locator('#menu button').nth(4).hover();
    await expectShot(page, '05-menu-hover');

    await page.keyboard.press('End');
    await expect(page.locator('#menu [role=menuitem]').last()).toBeFocused();
    await page.keyboard.press('Home');
    await expect(page.locator('#menu [role=menuitem]').first()).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    expect(await activeElementSummary(page)).toBe('BUTTON | Edit details');

    await page.keyboard.press('Escape');
    await expect(page.locator('#menu')).toBeHidden();
    expect(await activeElementSummary(page)).toBe('card-menu | Options for Work');

    await openCardMenu(page, 0);
    await expect(page.locator('#menu button', { hasText: 'Sign in again' })).toHaveCount(0);
    await expect(page.locator('#menu button', { hasText: 'Remove' })).toHaveCount(0);
    await expectShot(page, '05-menu-main');
    await page.keyboard.press('Escape');

    await openCardMenu(page, 2);
    const disabledInfo = await page.locator('#menu [aria-disabled="true"]').evaluateAll((els) =>
      els.map((el) => ({ text: el.textContent?.trim(), title: el.getAttribute('title') })),
    );
    expect(disabledInfo).toEqual([
      { text: 'Receive memories from…', title: 'Sign in to this account first' },
      { text: 'Close this account', title: 'This account is not running' },
    ]);
    await expectShot(page, '05-menu-signed-out');
    await page.keyboard.press('Escape');

    await openCardMenu(page, 3);
    await expect(page.locator('#menu button', { hasText: 'Back to the initial' })).toBeVisible();
    await expectShot(page, '05-menu-photo');
  });

  test('rename and remove dialogs focus Cancel on destructive actions', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Rename' }).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-input')).toBeFocused();
    await expect(page.locator('#dialog-input')).toHaveValue('Work');
    await expectShot(page, '06-rename');
    await page.locator('#dialog-cancel').click();
    await expect(page.locator('#dialog')).not.toHaveAttribute('open', '');

    await openCardMenu(page, 2);
    await page.locator('#menu button', { hasText: 'Remove' }).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-cancel')).toBeFocused();
    await expect(page.locator('#dialog-confirm')).toHaveClass(/danger/);
    await expectShot(page, '06-remove');
    await page.locator('#dialog-cancel').click();

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Remove' }).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-cancel')).toBeFocused();
    await expect(page.locator('#dialog-confirm')).toHaveText('Close and remove');
    await expect(page.locator('#dialog-confirm')).toHaveClass(/danger/);
    await expectShot(page, '06-remove-running');
  });

  test('an error that arrives while Remove asks waits for its answer', async ({ page }) => {
    await mountLauncher(page);
    await page.evaluate(() => {
      const held = window as unknown as { fail: () => void; removed: string[] };
      held.removed = [];
      const open = window.launcher.openAccount.bind(window.launcher);
      window.launcher.openAccount = async (id) => {
        await new Promise<void>((done) => { held.fail = done; });
        return open(id);
      };
      const remove = window.launcher.removeAccount.bind(window.launcher);
      window.launcher.removeAccount = (id, closeFirst) => { held.removed.push(id); return remove(id, closeFirst); };
    });
    await mock.nextError(page, 'openAccount', 'noWindow');

    await page.locator('.card-open').nth(1).click(); // slow to open
    await openCardMenu(page, 2);
    await page.locator('#menu button', { hasText: 'Remove' }).click();
    const title = await page.locator('#dialog-title').innerText();
    await page.evaluate(async () => {
      (window as unknown as { fail: () => void }).fail();
      await new Promise((r) => setTimeout(r, 100));
    });
    await expect(page.locator('#dialog-title')).toHaveText(title);
    await expect(page.locator('#dialog-cancel')).toBeVisible();

    await page.locator('#dialog-cancel').click();
    await expect(page.locator('#dialog-title')).toHaveText('Claude is starting in the background');
    await page.locator('#dialog-confirm').click();
    await expect(page.locator('#dialog')).not.toHaveAttribute('open', '');
    expect(await page.evaluate(() => (window as unknown as { removed: string[] }).removed)).toEqual([]);
  });

  test('edit details dialog and email validation', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Edit details' }).click();
    await expect(page.locator('#details')).toHaveAttribute('open', '');
    await expect(page.locator('#details-email')).toBeFocused();
    await expectShot(page, '07-edit-details');

    await page.locator('#details-email').fill('not-an-email');
    await page.locator('#details-confirm').click();
    await expect(page.locator('#details-error')).toHaveText('This does not look like an email address.');
    await expect(page.locator('#details')).toHaveAttribute('open', '');
    await expectShot(page, '07-edit-details-error');
  });

  test('open account error dialog and sign-in unavailable state', async ({ page }) => {
    await mountLauncher(page);

    await mock.nextError(page, 'openAccount', 'noWindow');
    await page.locator('.card-open').nth(1).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-title')).toHaveText('Claude is starting in the background');
    await expectShot(page, '20-error-nowindow');
    await page.locator('#dialog-confirm').click();

    await mock.setState(page, { signInAvailable: false });
    await expect(page.locator('#add-account')).toHaveAttribute('aria-disabled', 'true');
    await expect(page.locator('#signin-note')).toBeVisible();
    await expectShot(page, '21-signin-off');

    // #add-account uses aria-disabled="true" so clicking it still opens the explanation dialog.
    await page.locator('#add-account').click({ force: true });
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-title')).toHaveText('Sign-in is turned off');
    await expectShot(page, '21-signin-off-dialog');
  });

  test('privacy mode leaves the log path out of the sign-in message', async ({ page }) => {
    for (const privacy of [false, true]) {
      await mountLauncher(page, { state: { signInAvailable: false, settings: { ...DEFAULT_SETTINGS, privacy } } });
      const { signInLog } = await page.evaluate(() => window.launcher.getState());
      await page.locator('#add-account').click({ force: true });
      await expect(page.locator('#dialog-title')).toHaveText('Sign-in is turned off');
      expect((await page.locator('#dialog-body').innerText()).includes(signInLog)).toBe(!privacy);
    }
  });

  test('diagnostics copy success and failure feedback', async ({ page }) => {
    await mountLauncher(page);

    await page.locator('#diagnostics').click();
    await expect(page.locator('#diagnostics')).toHaveText('Copied');
    await expectShot(page, '26-diag-copied');

    await mock.nextCopyDiagnostics(page, false);
    await page.locator('#diagnostics').click();
    await expect(page.locator('#diagnostics')).toHaveText('Could not copy');
    await expectShot(page, '26-diag-failed');
  });

  test('card statuses and 720x480 minimum window layout', async ({ page }) => {
    await mountLauncher(page, {
      running: ['work', 'personal'],
      state: { checking: ['studio'] },
    });

    await expect(page.locator('.card').nth(1).locator('.running')).toHaveText('Running');
    await expect(page.locator('.card').nth(2).locator('.running')).toHaveText('Running · Not signed in');
    await expect(page.locator('.card').nth(4).locator('.running')).toHaveText('Checking…');
    await expectShot(page, '27-statuses');

    await page.setViewportSize({ width: 720, height: 480 });
    await expect(page.locator('#add-account')).toBeVisible();

    // Verify key controls stay within 720x480 and wrapped status never overlaps the card menu button.
    const bounds = await page.evaluate(() => {
      const add = document.getElementById('add-account')!.getBoundingClientRect();
      const personalCard = document.querySelectorAll('.card')[2]!;
      const status = personalCard.querySelector('.running')!.getBoundingClientRect();
      const menuBtn = personalCard.querySelector('.card-menu')!.getBoundingClientRect();
      return {
        innerWidth: window.innerWidth,
        innerHeight: window.innerHeight,
        addBottom: add.bottom,
        addRight: add.right,
        statusRight: status.right,
        menuLeft: menuBtn.left,
      };
    });
    expect(bounds.addBottom).toBeLessThanOrEqual(bounds.innerHeight);
    expect(bounds.addRight).toBeLessThanOrEqual(bounds.innerWidth);
    expect(bounds.statusRight).toBeLessThanOrEqual(bounds.menuLeft + 1);
    await assertCornerButtonsFitOneRow(page);
    await expectShot(page, '28-min-window');

    await page.locator('#cards').evaluate((el) => { el.scrollLeft = 9999; });
    await expectShot(page, '28-min-window-scrolled');
  });
});
