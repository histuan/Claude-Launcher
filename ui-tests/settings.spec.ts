import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS, type Settings } from '../src/core/settings.js';
import { activeElementSummary, expectShot, mock, mountLauncher, openCardMenu } from './app.js';

const withSettings = (change: Partial<Settings> = {}) => ({ state: { settings: { ...DEFAULT_SETTINGS, ...change } } });
const background = (page: Page) => page.evaluate(() => getComputedStyle(document.body).backgroundColor);

test.describe('Settings', () => {
  test('a file refused after a shortcut closed the settings still says so', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await page.click('#settings-open');
    const chooser = page.waitForEvent('filechooser');
    await page.click('#setting-import');
    const picker = await chooser;
    await mock.openRequest(page, { id: 'studio', error: null });
    await expect(page.locator('.settings')).toBeHidden();
    await picker.setFiles({ name: 'a.json', mimeType: 'application/json', buffer: Buffer.from('{}') });
    await expect(page.locator('#toast')).toHaveText('This file did not come from Export accounts.');
  });

  const slowSet = (page: Page, fails: boolean): Promise<void> => page.evaluate((refuse) => {
    const set = window.launcher.settings!.set.bind(window.launcher.settings);
    window.launcher.settings!.set = async (change) => {
      await new Promise((r) => { setTimeout(r, 500); });
      if (refuse) throw new Error('disk full');
      return set(change);
    };
  }, fails);

  test('a change that fails while the person leaves is still said', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await slowSet(page, true);
    await page.click('#settings-open');
    await page.getByLabel('Privacy mode').check();
    await page.keyboard.press('Escape');
    await expect(page.locator('.settings')).toBeHidden();
    await expect(page.locator('#toast')).toHaveText('The setting could not be saved. Nothing was changed.');
  });

  test('the tour asked for while the page is already closing starts once it is closed', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await slowSet(page, false);
    await page.click('#settings-open');
    await page.getByLabel('Privacy mode').check();
    await page.keyboard.press('Escape');
    await page.click('#setting-tour');
    await expect(page.locator('#tour')).toBeVisible();
  });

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
    expect((await mock.getCalls(page)).titleBar.at(-1)).toEqual({ dark: false, background: '#faf9f5', foreground: '#1f1e1d' });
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
    await expect(page.locator('#cards img')).toHaveCount(0);
    await expect(page.locator('.greeting')).not.toContainText('John');
    await expect(page.locator('#version')).toHaveAttribute('title', '');
    await expectShot(page, 'main-private');
    await openCardMenu(page, 0);
    await page.getByRole('menuitem', { name: 'Receive memories from…' }).click();
    await expect(page.locator('#menu')).toContainText('Work');
    await expect(page.locator('#menu')).not.toContainText('@');
  });

  test('the classic greeting replaces the varied one at once', async ({ page }) => {
    await mountLauncher(page, { ...withSettings(), randomValue: 0.9 });
    await expect(page.locator('.greeting')).not.toContainText('Good afternoon');
    await page.click('#settings-open');
    await page.getByLabel('Greeting').selectOption('classic');
    await page.getByLabel('After it opens').selectOption('stay');
    await page.keyboard.press('Escape');
    await expect(page.locator('.greeting')).toContainText('Good afternoon, John');
    expect((await mock.getCalls(page)).settings).toEqual([{ greeting: 'classic' }, { afterOpen: 'stay' }]);
  });

  test('opens with Windows: Windows keeps it, and a failure puts the switch back', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    const atLogin = page.getByLabel('Open when Windows starts');
    await expect(atLogin).not.toBeChecked();
    await atLogin.check();
    expect((await mock.getCalls(page)).atLogin).toEqual([true]);
    await page.keyboard.press('Escape');
    await page.click('#settings-open');
    await expect(atLogin).toBeChecked();
    await mock.nextError(page, 'settings', 'disk');
    await atLogin.click();
    await expect(page.locator('.settings .error')).toBeInViewport();
    await expect(atLogin).toBeChecked();
  });

  test('the real "Open when Windows starts" shows even when something else is changed at once', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.evaluate(() => {
      window.launcher.settings!.atLogin = () => new Promise((r) => { setTimeout(() => r(true), 300); });
    });
    await page.click('#settings-open');
    await page.getByLabel('Copy the e-mail').uncheck();
    await expect(page.getByLabel('Open when Windows starts')).toBeChecked();
  });

  test('a problem report opens the form with the diagnostics copied, and says when they are not', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.evaluate(() => {
      window.launcher.copyDiagnostics = () => { document.body.dataset.copied = 'yes'; return Promise.resolve(true); };
    });
    await page.click('#settings-open');
    await page.click('#setting-report');
    await expect.poll(async () => (await mock.getCalls(page)).openBugForm).toBe(1);
    await expect(page.locator('body')).toHaveAttribute('data-copied', 'yes');
    await expect(page.locator('.settings .error')).toBeEmpty();
    await page.evaluate(() => { window.launcher.copyDiagnostics = () => Promise.reject(new Error('busy')); });
    await page.click('#setting-report');
    await expect.poll(async () => (await mock.getCalls(page)).openBugForm).toBe(2);
    await expect(page.locator('.settings .error')).toContainText('do not paste in the form');
    await page.evaluate(() => { window.launcher.settings!.openBugForm = () => Promise.reject(new Error('no browser')); });
    await page.click('#setting-report');
    await expect(page.locator('.settings .error')).toHaveText('The browser could not be opened.');
  });

  test('accounts go to a file and come back from one', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await page.click('#setting-export');
    await expect(page.locator('#toast')).toHaveText('In Downloads: launcher-accounts-2027-01-02.json');
    const choose = async (name: string, text: string): Promise<void> => {
      const chooser = page.waitForEvent('filechooser');
      await page.click('#setting-import');
      await (await chooser).setFiles({ name, mimeType: 'application/json', buffer: Buffer.from(text) });
    };
    await choose('other.json', '{}');
    await expect(page.locator('.settings .error')).toHaveText('This file did not come from Export accounts.');
    await choose('accounts.json', '{"launcherBackup":1}');
    await expect(page.locator('#toast')).toHaveText('Settings and 1 account imported');
    await expect(page.locator('.settings .error')).toBeEmpty();
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
    await expect(page.locator('#setting-import')).toBeFocused();
    await expectShot(page, 'settings-imported');
    await page.keyboard.press('Escape');
    await expect(page.locator('.card .label').last()).toHaveText('Imported');
  });

  test('the bottom of the page at the smallest window', async ({ page }) => {
    await mountLauncher(page, { ...withSettings(), viewport: { width: 720, height: 480 } });
    await page.click('#settings-open');
    await page.getByRole('button', { name: 'Open folder' }).click();
    expect((await mock.getCalls(page)).openLogFolder).toBe(1);
    await page.evaluate(() => { window.launcher.settings!.openLogFolder = () => Promise.reject(new Error('gone')); });
    await page.getByRole('button', { name: 'Open folder' }).click();
    await expect(page.locator('.settings .error')).toHaveText('The folder could not be opened.');
    await expect(page.locator('.settings .error')).toBeInViewport();
    await page.locator('.settings').evaluate((el) => { el.scrollTop = el.scrollHeight; });
    await expectShot(page, 'settings-bottom-720x480');
  });

  test('Reset asks first, on Cancel, and puts every setting back', async ({ page }) => {
    await mountLauncher(page, withSettings({ theme: 'light', privacy: true, copyEmail: false }));
    await page.click('#settings-open');
    await page.getByLabel('Open when Windows starts').check();
    await page.getByRole('button', { name: 'Reset…' }).click();
    expect(await activeElementSummary(page)).toContain('Cancel');
    await page.keyboard.press('Enter');
    expect((await mock.getCalls(page)).settings).toEqual([]);
    await page.getByRole('button', { name: 'Reset…' }).click();
    await page.locator('#dialog-confirm').click();
    await expect(page.getByLabel('Privacy mode')).not.toBeChecked();
    await expect(page.getByLabel('Warm dark')).toBeChecked();
    await expect(page.getByLabel('Open when Windows starts')).not.toBeChecked();
    const calls = await mock.getCalls(page);
    // Not settings to put back: whose accounts are on screen, and that the tour was already offered.
    const { provider: _side, tourOffered: _tour, ...defaults } = DEFAULT_SETTINGS;
    expect(calls.settings).toEqual([defaults]);
    expect(calls.atLogin).toEqual([true, false]);
    expect(await background(page)).toBe('rgb(38, 38, 36)');
  });

  for (const on of [true, false]) {
    test(`signing in from a card ${on ? 'copies its e-mail and says so' : 'leaves the clipboard alone when that is off'}`, async ({ page }) => {
      await mountLauncher(page, withSettings({ copyEmail: on }));
      await openCardMenu(page, 1);
      await page.getByRole('menuitem', { name: 'Sign in again' }).click();
      await page.locator('#dialog-confirm').click();
      await mock.signIn(page, { phase: 'waiting' });
      await expect(page.locator('#signin-title')).toHaveText('Use the new Claude window to sign in');
      await expect(page.locator('#signin-body')).toContainText('The launcher notices it by itself.');
      await expect(page.locator('#signin-body')).toContainText(on ? 'e-mail is already copied' : /itself\.$/);
      expect((await mock.getCalls(page)).copyEmail).toEqual(on ? ['work'] : []);
    });
  }

  test('a change that could not be saved goes back and says so', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await mock.nextError(page, 'settings', 'disk');
    await page.getByText('Light', { exact: true }).click();
    await expect(page.locator('.settings .error')).toHaveText('The setting could not be saved. Nothing was changed.');
    expect(await background(page)).toBe('rgb(38, 38, 36)');
    await expect(page.getByLabel('Warm dark')).toBeChecked();
    await expect(page.getByLabel('Warm dark')).toBeFocused();
    await page.keyboard.press('Escape');
    await page.keyboard.press('Control+,');
    await expect(page.locator('.settings .error')).toBeEmpty();
  });

  test('a failed change followed by a good one: the page shows what was saved, and the message stays', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await mock.nextError(page, 'settings', 'disk');
    await page.evaluate(() => {
      document.querySelector<HTMLInputElement>('[name=theme][value=light]')!.click();
      document.querySelector<HTMLInputElement>('#setting-privacy')!.click();
    });
    await expect(page.locator('.settings .error')).toHaveText('The setting could not be saved. Nothing was changed.');
    await expect(page.getByLabel('Privacy mode')).toBeChecked();
    await expect(page.getByLabel('Warm dark')).toBeChecked();
    await page.keyboard.press('Escape');
    await expect(page.locator('#cards')).not.toContainText('john');
  });

  test('a Reset that could not be saved says so and leaves opening with Windows on', async ({ page }) => {
    await mountLauncher(page, withSettings({ privacy: true }));
    await page.click('#settings-open');
    await page.getByLabel('Open when Windows starts').check();
    await page.getByRole('button', { name: 'Reset…' }).click();
    await mock.nextError(page, 'settings', 'disk');
    await page.locator('#dialog-confirm').click();
    await expect(page.locator('.settings .error')).toBeInViewport();
    await expect(page.getByLabel('Open when Windows starts')).toBeChecked();
    await expect(page.getByLabel('Privacy mode')).toBeChecked();
    expect((await mock.getCalls(page)).atLogin).toEqual([true]);
  });

  test('a slow answer about a card does not turn privacy mode off', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.evaluate(() => {
      const rename = window.launcher.renameAccount.bind(window.launcher);
      window.launcher.renameAccount = async (id, label) => {
        const old = await rename(id, label);
        await new Promise<void>((done) => { (window as unknown as { answer: () => void }).answer = done; });
        return old;
      };
    });
    await openCardMenu(page, 1);
    await page.getByRole('menuitem', { name: 'Rename' }).click();
    await page.keyboard.type('Office');
    await page.keyboard.press('Enter');
    await page.keyboard.press('Control+,');
    await page.getByLabel('Privacy mode').check();
    await page.evaluate(() => (window as unknown as { answer: () => void }).answer());
    await page.keyboard.press('Escape');
    await expect(page.locator('.card').nth(1)).toContainText('Office');
    await expect(page.locator('#cards')).not.toContainText('john');
  });

  test('privacy mode does not open the name for editing', async ({ page }) => {
    await mountLauncher(page, withSettings({ privacy: true }));
    await page.locator('.greeting .name').click();
    await expect(page.locator('.greeting input')).toHaveCount(0);
    await expect(page.locator('.greeting')).not.toContainText('John');
  });

  test('two quick changes are saved in order, and a refresh of the cards in between keeps them', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.click('#settings-open');
    await page.evaluate(() => {
      const api = window.launcher.settings!;
      const set = api.set.bind(api);
      let wait = 300;
      api.set = async (change) => {
        const delay = wait;
        wait = 0; // the first answer is the slow one
        await new Promise((r) => { setTimeout(r, delay); });
        return set(change);
      };
      document.querySelector<HTMLInputElement>('[name=theme][value=light]')!.click();
      document.querySelector<HTMLInputElement>('#setting-privacy')!.click();
    });
    await expect.poll(async () => (await mock.getCalls(page)).settings).toEqual([{ theme: 'light' }, { privacy: true }]);
    await page.keyboard.press('Escape');
    await expect(page.locator('#cards')).not.toContainText('john');
    await expect.poll(() => background(page)).toBe('rgb(250, 249, 245)');
  });

  test('a card refresh that read the state before a change does not bring the e-mails back', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.evaluate(async () => {
      const old = await window.launcher.getState();
      window.launcher.getState = async () => ({ ...old, signedOut: ['work'] });
    });
    await page.click('#settings-open');
    await page.getByLabel('Privacy mode').check();
    await page.keyboard.press('Escape');
    await mock.setState(page, {}); // the cards are refreshed
    await expect(page.locator('.card').nth(1)).toContainText('Not signed in');
    await expect(page.locator('#cards')).not.toContainText('john');
  });

  test('a long greeting stays clear of the gear at the smallest window', async ({ page }) => {
    await mountLauncher(page, {
      state: { settings: DEFAULT_SETTINGS, greetingName: 'Johnathan Maximilian Alexander Doe Smith', signInAvailable: false },
      viewport: { width: 720, height: 480 },
    });
    await page.locator('.name').hover();
    const box = async (selector: string) => (await page.locator(selector).boundingBox())!;
    const [pencil, gear] = [await box('.pencil'), await box('#settings-open')];
    expect(pencil.x + pencil.width).toBeLessThanOrEqual(gear.x);
  });

  test('Ctrl+comma from a card gives the focus back to that card', async ({ page }) => {
    await mountLauncher(page, withSettings());
    await page.locator('.card-open').nth(1).focus();
    await page.keyboard.press('Control+,');
    await page.keyboard.press('Escape');
    await expect(page.locator('.card-open').nth(1)).toBeFocused();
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
