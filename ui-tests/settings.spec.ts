import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS, type Settings } from '../src/core/settings.js';
import { activeElementSummary, expectShot, mock, mountLauncher, openCardMenu } from './app.js';

const withSettings = (change: Partial<Settings> = {}) => ({ state: { settings: { ...DEFAULT_SETTINGS, ...change } } });
const background = (page: Page) => page.evaluate(() => getComputedStyle(document.body).backgroundColor);

test.describe('Settings', () => {
  test('the gear is hidden in a shell without settings', async ({ page }) => {
    await mountLauncher(page);
    await expect(page.locator('#settings-open')).toBeHidden();
    await page.keyboard.press('Control+,');
    await expect(page.locator('.settings')).toHaveCount(0);
  });

  test('opens from the gear and Ctrl+comma, closes with Back and Esc, and gives the focus back', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await expect(page.locator('.settings')).toBeVisible();
    await expect(page.locator('main')).toBeHidden();
    await expect(page.locator('.corner')).toBeHidden();
    expect(await activeElementSummary(page)).toBe('back | Back (Esc)');
    await expectShot(page, 'settings-900x600');
    await page.click('.settings .back');
    await expect(page.locator('main')).toBeVisible();
    expect(await activeElementSummary(page)).toContain('settings-open');
    await page.keyboard.press('Control+,');
    await expect(page.locator('.settings')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.locator('.settings')).toBeHidden();
  });

  test('each theme repaints the page and the title bar, and is saved', async ({ page }) => {
    await mountLauncher(page, { ...withSettings(), viewport: { width: 720, height: 480 } });
    expect(await background(page)).toBe('rgb(38, 38, 36)');
    await page.click('#settings-open');
    await page.getByText('Graphite').click();
    expect(await background(page)).toBe('rgb(23, 23, 22)');
    await page.getByText('Light', { exact: true }).click();
    expect(await background(page)).toBe('rgb(250, 249, 245)');
    await expectShot(page, 'settings-light-720x480');
    const calls = await mock.getCalls(page);
    expect(calls.settings).toEqual([{ theme: 'graphite' }, { theme: 'light' }]);
    expect(calls.titleBar).toEqual([
      { dark: true, background: '#262624', foreground: '#f5f4ee' },
      { dark: true, background: '#171716', foreground: '#f4f4f1' },
      { dark: false, background: '#faf9f5', foreground: '#1f1e1d' },
    ]);
  });

  test('System follows Windows while the launcher is open', async ({ page }) => {
    await page.emulateMedia({ colorScheme: 'dark' });
    await mountLauncher(page, withSettings({ theme: 'system' }));
    expect(await background(page)).toBe('rgb(38, 38, 36)');
    await page.emulateMedia({ colorScheme: 'light' });
    await expect.poll(() => background(page)).toBe('rgb(250, 249, 245)');
  });

  test('main screen in the other palettes', async ({ page }) => {
    await mountLauncher(page, withSettings({ theme: 'light' }));
    await expectShot(page, 'main-light');
    await page.evaluate(() => { document.documentElement.dataset.theme = 'graphite'; });
    await expectShot(page, 'main-graphite');
  });

  test('privacy mode takes the e-mails and real names off the cards and the menus', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await page.getByLabel('Privacy mode').check();
    await page.keyboard.press('Escape');
    await expect(page.locator('#cards')).not.toContainText('john');
    await expect(page.locator('#cards')).not.toContainText('Doe');
    await expectShot(page, 'main-private');
    await openCardMenu(page, 0);
    await page.getByRole('menuitem', { name: 'Receive memories from…' }).click();
    await expect(page.locator('#menu')).toContainText('Work');
    await expect(page.locator('#menu')).not.toContainText('@');
  });

  test('the classic greeting replaces the varied one at once', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await page.getByLabel('Greeting').selectOption('classic');
    await page.getByLabel('After it opens').selectOption('stay');
    await page.keyboard.press('Escape');
    await expect(page.locator('.greeting')).toContainText('Good afternoon, John');
    expect((await mock.getCalls(page)).settings).toEqual([{ greeting: 'classic' }, { afterOpen: 'stay' }]);
  });

  test('a change that could not be saved goes back and says so', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await mock.nextError(page, 'settings', 'disk');
    await page.getByText('Light', { exact: true }).click();
    await expect(page.locator('.settings .error')).toHaveText('The setting could not be saved. Nothing was changed.');
    expect(await background(page)).toBe('rgb(38, 38, 36)');
    await expect(page.getByLabel('Warm dark')).toBeChecked();
  });

  test('Esc closes a dialog first, not the settings under it', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await mock.update(page, { phase: 'available', version: '9.9.9' });
    await expect(page.locator('#update')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(page.locator('#update')).toBeHidden();
    await expect(page.locator('.settings')).toBeVisible();
  });
});
