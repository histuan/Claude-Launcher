import { expect, test } from '@playwright/test';
import { assertCornerButtonsFitOneRow, expectShot, mock, mountLauncher } from './app.js';

test.describe('Self-update dialog and corner link', () => {
  test('a version taken back while another dialog was open is not offered after it', async ({ page }) => {
    await mountLauncher(page);
    await page.locator('#whatsnew-link').click();
    await mock.update(page, { phase: 'available', version: '1.1.0' });
    await expect(page.locator('#update-link')).toBeVisible();
    await mock.update(page, { phase: 'none' });
    await page.keyboard.press('Escape');
    await page.waitForTimeout(1_200); // it looks again after 1 s
    await expect(page.locator('#update-link')).toBeHidden();
    await expect(page.locator('#update')).not.toHaveAttribute('open', '');
  });

  test('available, busy, downloading, installing, failed and deferred corner link', async ({ page }) => {
    await mountLauncher(page);

    await mock.update(page, { phase: 'available', version: '1.1.0' });
    await expect(page.locator('#update')).toHaveAttribute('open', '');
    await expect(page.locator('#update-install')).toBeFocused();
    await expectShot(page, '22-update-available');

    await mock.nextError(page, 'install', 'pending');
    await page.locator('#update-install').click();
    await expect(page.locator('#update-error')).toHaveText('Finish the sign-in or the memory import first, then choose Install again.');
    await expectShot(page, '22-update-busy');

    await mock.update(page, { phase: 'downloading', version: '1.1.0', percent: 42 });
    await expect(page.locator('#update-title')).toHaveText('Updating to 1.1.0');
    await expect(page.locator('#update-body')).toHaveText('Downloading… 42%');
    await expect(page.locator('#update-progress')).toBeVisible();
    await expectShot(page, '23-update-downloading');

    await mock.update(page, { phase: 'installing', version: '1.1.0' });
    await expect(page.locator('#update-title')).toHaveText('Updating to 1.1.0');
    await expectShot(page, '23-update-installing');

    await mock.update(page, { phase: 'failed', version: '1.1.0' });
    await expect(page.locator('#update-title')).toHaveText("Couldn't update to version 1.1.0");
    await expect(page.locator('#update-releases')).toBeVisible();
    await expect(page.locator('#update-later')).toHaveText('Close');
    await expect(page.locator('#update-install')).toHaveText('Try again');
    await expectShot(page, '24-update-failed');

    await page.locator('#update-later').click();
    await expect(page.locator('#update')).not.toHaveAttribute('open', '');
    await mock.update(page, { phase: 'available', version: '1.1.0' });
    await expect(page.locator('#update')).not.toHaveAttribute('open', '');
    await expect(page.locator('#update-link')).toBeVisible();
    await expect(page.locator('#update-link')).toHaveText('Update to 1.1.0');
    await expectShot(page, '25-corner-update-link');

    await page.setViewportSize({ width: 720, height: 480 });
    await assertCornerButtonsFitOneRow(page);
    await expectShot(page, '25-corner-update-720');
  });
});
