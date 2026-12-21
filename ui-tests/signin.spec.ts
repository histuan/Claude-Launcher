import { expect, test } from '@playwright/test';
import { expectShot, mock, mountLauncher, openCardMenu } from './app.js';

test.describe('Sign-in flow', () => {
  test('add account validation and every sign-in dialog phase', async ({ page }) => {
    await mountLauncher(page);

    await page.locator('#add-account').click();
    await expect(page.locator('#details')).toHaveAttribute('open', '');
    await expect(page.locator('#details-name')).toBeFocused();
    await expectShot(page, '08-add');

    await page.locator('#details-confirm').click();
    await expect(page.locator('#details-error')).toHaveText('Type a name for the card.');
    await expectShot(page, '08-add-error-name');

    await page.locator('#details-name').fill('Side project');
    await page.locator('#details-email').fill('john@side.example');
    await page.locator('#details-confirm').click();

    await expect(page.locator('#signin')).toHaveAttribute('open', '');
    await expect(page.locator('#signin-steps li')).toHaveCount(3);
    await expect(page.locator('#signin-steps li').nth(0)).toHaveClass('current');
    await expect(page.locator('#signin-steps li').nth(1)).toHaveClass('next');
    await expect(page.locator('#signin-steps li').nth(2)).toHaveClass('next');
    await expect(page.locator('#signin-cancel')).toBeDisabled();
    await expect(page.locator('#signin-confirm')).toBeHidden();

    await mock.signIn(page, { phase: 'starting', step: 'preparing' });
    await expect(page.locator('#signin-steps li').nth(0)).toHaveClass('done');
    await expect(page.locator('#signin-steps li').nth(1)).toHaveClass('current');
    await expect(page.locator('#signin-steps li').nth(2)).toHaveClass('next');
    await expectShot(page, '09-signin-starting-preparing');

    await mock.signIn(page, { phase: 'starting', step: 'opening' });
    await expect(page.locator('#signin-steps li').nth(0)).toHaveClass('done');
    await expect(page.locator('#signin-steps li').nth(1)).toHaveClass('done');
    await expect(page.locator('#signin-steps li').nth(2)).toHaveClass('current');

    await mock.signIn(page, { phase: 'waiting' });
    await mock.resolveStart(page, null);
    await expect(page.locator('#signin-confirm')).toBeVisible();
    await expect(page.locator('#signin-confirm')).toBeEnabled();
    await expect(page.locator('#signin-cancel')).toBeEnabled();
    await expectShot(page, '10-signin-waiting');

    // Escape must not close the waiting sign-in dialog.
    await page.keyboard.press('Escape');
    await expect(page.locator('#signin')).toHaveAttribute('open', '');

    await mock.signIn(page, { phase: 'checking', secondsLeft: 12 });
    await expect(page.locator('#signin-body')).toHaveText('Checking… (12 s)');
    await expect(page.locator('#signin-confirm')).toBeDisabled();
    await expect(page.locator('#signin-cancel')).toBeEnabled();
    await expectShot(page, '11-signin-checking');

    await mock.signIn(page, { phase: 'notFound' });
    await expect(page.locator('#signin-confirm')).toHaveText("I'm signed in");
    await expect(page.locator('#signin-confirm')).toBeEnabled();
    await expectShot(page, '12-signin-notfound');

    await mock.signIn(page, { phase: 'saving' });
    await expect(page.locator('#signin-confirm')).toBeDisabled();
    await expect(page.locator('#signin-cancel')).toBeDisabled();
    await expectShot(page, '13-signin-saving');

    await mock.signIn(page, { phase: 'notSaved' });
    await expect(page.locator('#signin-confirm')).toHaveText('Wait longer');
    await expect(page.locator('#signin-confirm')).toBeEnabled();
    await expect(page.locator('#signin-cancel')).toBeEnabled();
    await expectShot(page, '14-signin-notsaved');

    await mock.signIn(page, {
      phase: 'failed',
      stashPath: 'C:\\Users\\JohnDoe\\AppData\\Roaming\\Claude.launcher-stash-20261111',
    });
    await expect(page.locator('#signin')).not.toHaveAttribute('open', '');
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-body')).toContainText('Claude.launcher-stash-20261111');
    await expectShot(page, '15-signin-failed-stash');
    await page.locator('#dialog-confirm').click();

    await mock.signIn(page, { phase: 'failed', stashPath: null });
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-body')).toContainText('back in place');
    await expectShot(page, '15-signin-failed');
  });

  test('sign in again confirmation dialog', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 2);
    await page.locator('#menu button', { hasText: 'Sign in again' }).click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-title')).toHaveText('Sign in to “Personal”');
    await expect(page.locator('#dialog-confirm')).toBeFocused();
    await expectShot(page, '16-signin-again');
  });
});
