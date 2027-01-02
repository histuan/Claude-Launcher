import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import { expectShot, mock, mountLauncher, openCardMenu } from './app.js';

const withSettings = { state: { settings: DEFAULT_SETTINGS } };

test.describe('Shortcuts', () => {
  test('"Create desktop shortcut" says what happened', async ({ page }) => {
    await mountLauncher(page, { ...withSettings, viewport: { width: 720, height: 480 } });
    await openCardMenu(page, 3); // the longest menu: an extra account with a photo
    const box = (await page.locator('#menu').boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(8);
    expect(box.y + box.height).toBeLessThanOrEqual(472);
    await expectShot(page, 'menu-longest-720x480');
    await page.getByRole('menuitem', { name: 'Create desktop shortcut' }).click();
    await expect(page.getByRole('status')).toHaveText('On your desktop: “Client”');
    await expectShot(page, 'shortcut-created-720x480');
    expect((await mock.getCalls(page)).shortcuts).toEqual(['client']);

    await mock.nextError(page, 'shortcut', 'folder');
    await openCardMenu(page, 0);
    await page.getByRole('menuitem', { name: 'Create desktop shortcut' }).click();
    await expect(page.getByRole('status')).toHaveText('The shortcut could not be created');
    await expect(page.getByRole('status')).toHaveText('', { timeout: 5_000 });
  });

  test('an account asked for while the launcher is open opens like a click on its card', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await mock.openRequest(page, { id: 'studio', error: null });
    await expect.poll(async () => (await mock.getCalls(page)).openAccount).toEqual([['studio']]);
  });

  test('a shortcut used with the settings open goes back to the cards first', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await page.locator('#settings-open').click();
    await mock.nextError(page, 'openAccount', 'noWindow');
    await mock.openRequest(page, { id: 'studio', error: null });
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('.settings')).toBeHidden();
    await expect(page.locator('#cards')).toBeVisible();
  });

  test('two shortcuts in a row open one after the other', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await page.evaluate(() => {
      const open = window.launcher.openAccount.bind(window.launcher);
      let busy = false;
      window.launcher.openAccount = async (id, at) => {
        if (busy) throw new Error('two at once');
        busy = true;
        await new Promise((r) => { setTimeout(r, 200); });
        busy = false;
        return open(id, at);
      };
    });
    await page.locator('.card-open').nth(0).click();
    await mock.openRequest(page, { id: 'studio', error: null });
    await mock.openRequest(page, { id: 'work', error: null });
    await expect.poll(async () => (await mock.getCalls(page)).openAccount.map(([id]) => id)).toEqual(['main', 'studio', 'work']);
  });

  /** The shell opens one at a time: a second one is refused at once, without a message. */
  const oneAtATime = (page: Page): Promise<void> => page.evaluate(() => {
    const open = window.launcher.openAccount.bind(window.launcher);
    let busy = false;
    window.launcher.openAccount = async (id, at) => {
      if (busy) return { state: await window.launcher.getState(), error: null };
      busy = true;
      await new Promise((r) => { setTimeout(r, 300); });
      busy = false;
      return open(id, at);
    };
  });

  test('a shortcut waits for the account a finished sign-in opens', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await oneAtATime(page);
    await page.evaluate(() => {
      window.__mock!.signIn({ phase: 'done', account: { id: 'work', label: 'Work', email: '', realName: '', profileDir: '', isNew: true } });
    });
    await expect(page.locator('.card').first()).toBeVisible();
    await mock.openRequest(page, { id: 'studio', error: null });
    await expect.poll(async () => (await mock.getCalls(page)).openAccount.map(([id]) => id)).toEqual(['work', 'studio']);
  });

  test('a click on another card while one opens does not lose the next shortcut', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await oneAtATime(page);
    await page.evaluate(() => { // in one go: a slow PC would open the first before the second click
      for (const card of [...document.querySelectorAll<HTMLElement>('.card-open')].slice(0, 2)) card.click();
      window.__mock!.openRequest({ id: 'studio', error: null });
    });
    await expect.poll(async () => (await mock.getCalls(page)).openAccount.map(([id]) => id)).toEqual(['main', 'studio']);
  });

  test('a shortcut to a removed card, or that failed without a window, explains it', async ({ page }) => {
    await mountLauncher(page, { ...withSettings, openRequest: { id: 'removed', error: 'gone' } });
    await expect(page.locator('#dialog-title')).toHaveText('This card no longer exists');
    await page.keyboard.press('Enter');
    await mock.openRequest(page, { id: 'work', error: 'noWindow' });
    await expect(page.locator('#dialog')).toBeVisible();
    expect((await mock.getCalls(page)).openAccount, 'it is not tried again by itself').toEqual([]);
  });

  test('nothing opens over a dialog', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await page.click('#add-account');
    await mock.openRequest(page, { id: 'work', error: null });
    await page.waitForTimeout(100);
    expect((await mock.getCalls(page)).openAccount).toEqual([]);
  });
});
