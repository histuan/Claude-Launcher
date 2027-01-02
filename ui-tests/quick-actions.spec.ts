import { expect, test } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import { activeElementSummary, expectShot, mock, mountLauncher, openCardMenu } from './app.js';

const withSettings = { state: { settings: DEFAULT_SETTINGS } };

test.describe('Quick actions', () => {
  test('"Open at…" opens the account on the chosen screen of Claude', async ({ page }) => {
    await mountLauncher(page, { ...withSettings, viewport: { width: 720, height: 480 } });
    await openCardMenu(page, 1);
    await expectShot(page, 'menu-open-at-720x480');
    await page.keyboard.press('Enter'); // the first item has the focus
    await expect(page.locator('#menu .menu-title')).toHaveText('Open at');
    await expect(page.locator('#menu [role=menuitem]')).toHaveText(['New chat', 'New Code session', 'New Cowork task', 'Usage']);
    expect(await activeElementSummary(page)).toBe('BUTTON | New chat');
    await expectShot(page, 'menu-open-at-places');
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('Enter');
    await expect(page.locator('#menu')).toBeHidden();
    expect((await mock.getCalls(page)).openAccount).toEqual([['work', 'usage']]);
  });

  test('the longest menu fits the smallest window', async ({ page }) => {
    await mountLauncher(page, { ...withSettings, viewport: { width: 720, height: 480 } });
    await openCardMenu(page, 3); // has a photo, so one more item
    await expect(page.locator('#menu [role=menuitem]')).toHaveCount(10);
    const box = (await page.locator('#menu').boundingBox())!;
    expect(box.y + box.height).toBeLessThanOrEqual(472);
  });

  test('a signed-out account and a shell without settings do not offer it', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await openCardMenu(page, 2);
    await expect(page.locator('#menu')).not.toContainText('Open at');
    await mountLauncher(page);
    await openCardMenu(page, 1);
    await expect(page.locator('#menu')).not.toContainText('Open at');
    await page.keyboard.press('Escape');
    await page.keyboard.press('1');
    expect((await mock.getCalls(page)).openAccount).toEqual([]);
  });

  test('keys 1 to 9 open the cards, but not while typing, in a menu, in a dialog or in Settings', async ({ page }) => {
    await mountLauncher(page, withSettings);
    const opened = async () => (await mock.getCalls(page)).openAccount;
    await expect(page.locator('.card-open').nth(1)).toHaveAttribute('title', 'Press 2 to open\nDrag, or Alt + arrows, to move');

    await page.click('#name-wrap .name');
    await page.keyboard.type('R2');
    await page.keyboard.press('Escape');
    await openCardMenu(page, 0);
    await page.keyboard.press('2');
    await page.keyboard.press('Escape');
    await page.click('#whatsnew-link');
    await expect(page.locator('#whatsnew')).toBeVisible();
    await page.keyboard.press('2');
    await page.keyboard.press('Escape');
    await page.click('#settings-open');
    await page.keyboard.press('2');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Control+2');
    await page.keyboard.press('9'); // no such card
    expect(await opened()).toEqual([]);

    await page.keyboard.press('2');
    await expect.poll(opened).toEqual([['work']]);
  });
});
