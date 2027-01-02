// Claude and Antigravity in one launcher (2.0.0): the switch, the cards of each side and what their menus offer.
import { expect, test, type Page } from '@playwright/test';
import type { Account } from '../src/core/config.js';
import { DEFAULT_SETTINGS, type Settings } from '../src/core/settings.js';
import { expectShot, mock, mountLauncher, openCardMenu, waitFontsAndFrame, type MountOptions } from './app.js';

const google = (id: string, label: string | null, email: string | null, profileDir: string | null): Account => (
  { id, label, email, realName: null, photo: null, profileDir, signedIn: null });
const GOOGLE = [
  google('antigravity-main', null, 'john.doe@email.com', null),
  google('lab', 'Lab', 'john@lab.example', 'g1'),
  google('school', 'School', 'jdoe@school.example', 'g2'),
];
const both = (settings: Partial<Settings> = {}, options: MountOptions = {}): MountOptions => ({
  ...options, state: { antigravity: GOOGLE, settings: { ...DEFAULT_SETTINGS, ...settings } },
});
const side = (page: Page, name: string) => page.getByRole('radio', { name });
const labels = (page: Page) => page.locator('.card .label').allTextContents();
const theme = (page: Page) => page.evaluate(() => document.documentElement.dataset.theme);

test('the switch appears with the first imported Antigravity accounts', async ({ page }) => {
  await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
  await expect(page.locator('.app-switch')).toHaveCount(0);
  await page.evaluate((accounts) => {
    const { settings } = window.launcher;
    const importCards = settings!.importCards;
    settings!.importCards = async (text) => {
      const result = (await importCards(text))!;
      return { ...result, state: { ...result.state, antigravity: accounts } };
    };
  }, GOOGLE);
  await page.click('#settings-open');
  const chooser = page.waitForEvent('filechooser');
  await page.click('#setting-import');
  await (await chooser).setFiles({ name: 'a.json', mimeType: 'application/json', buffer: Buffer.from('{"launcherBackup":1}') });
  await expect(page.locator('#toast')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.app-switch')).toHaveClass(/ready/);
  await expect(page.locator('.app-switch .lit')).toHaveAttribute('style', /clip-path/);
  await side(page, 'Antigravity').click();
  expect(await labels(page)).toEqual(['Main', 'Lab', 'School']);
});

test('the switch shows the other accounts in their own look and remembers the side', async ({ page }) => {
  await mountLauncher(page, both());
  await expectShot(page, 'apps-claude');
  await side(page, 'Antigravity').click();
  expect(await labels(page)).toEqual(['Main', 'Lab', 'School']);
  await expect(page.locator('#add-account')).toHaveText('+ Add Google account');
  expect(await theme(page)).toBe('google');
  const calls = await mock.getCalls(page);
  expect(calls.settings).toEqual([{ provider: 'antigravity' }]);
  expect(calls.titleBar.at(-1)).toEqual({ dark: true, background: '#121316', foreground: '#e9eaee' });
  await expectShot(page, 'apps-antigravity');

  await side(page, 'Claude').click();
  expect(await theme(page)).toBe('warm');
  await expect(page.locator('.card')).toHaveCount(5);
});

test('the switch in the light theme', async ({ page }) => {
  await mountLauncher(page, both({ theme: 'light' }));
  await expectShot(page, 'apps-light');
});

test('the switch works with the keyboard and by dragging it', async ({ page }) => {
  await mountLauncher(page, both());
  await side(page, 'Claude').focus();
  await page.keyboard.press('ArrowRight');
  await expect(side(page, 'Antigravity')).toBeFocused();
  await expect(side(page, 'Antigravity')).toBeChecked();
  await page.keyboard.press('ArrowRight');
  await expect(side(page, 'Claude')).toBeChecked();

  const box = (await page.locator('.app-switch').boundingBox())!;
  const y = box.y + box.height / 2;
  await page.mouse.move(box.x + 20, y);
  await page.mouse.down();
  await page.mouse.move(box.x + 30, y);
  await page.mouse.move(box.x + 40, y);
  await page.mouse.up();
  await expect(side(page, 'Claude')).toBeChecked(); // a short drag goes back
  await page.mouse.move(box.x + 20, y);
  await page.mouse.down();
  await page.mouse.move(box.x + 100, y);
  await page.mouse.move(box.x + 160, y);
  await page.mouse.up();
  await expect(side(page, 'Antigravity')).toBeChecked();
  expect((await mock.getCalls(page)).settings).toEqual([
    { provider: 'antigravity' }, { provider: 'claude' }, { provider: 'antigravity' },
  ]);
});

test('an Antigravity card offers only what works there, and says its own name in the messages', async ({ page }) => {
  await mountLauncher(page, both({ provider: 'antigravity' }, { running: ['lab'] }));
  await openCardMenu(page, 1);
  await expect(page.locator('#menu [role=menuitem]')).toHaveText([
    'Rename', 'Edit details', 'Change photo', 'Create desktop shortcut', 'Close this account', 'Remove',
  ]);
  await expectShot(page, 'antigravity-menu');
  await page.getByRole('menuitem', { name: 'Remove' }).click();
  await expect(page.locator('#dialog-body')).toContainText('Antigravity is open with “Lab”');
  await expect(page.locator('#dialog')).not.toContainText('Claude');
  await page.keyboard.press('Escape');

  await mock.nextError(page, 'openAccount', 'notInstalled');
  await page.locator('.card-open').first().click();
  await expect(page.locator('#dialog-title')).toHaveText('Antigravity is not installed');
});

test('adding a Google account makes the card, copies its e-mail and opens it', async ({ page }) => {
  await mountLauncher(page, both({ provider: 'antigravity' }, { running: [] }));
  await page.locator('#add-account').click();
  await expectShot(page, 'antigravity-add');
  await page.locator('#details-name').fill('Studio');
  await page.locator('#details-email').fill('john@studio.example');
  await page.locator('#details-confirm').click();
  await expect(page.locator('.card')).toHaveCount(4);
  await expect.poll(async () => (await mock.getCalls(page)).openAccount).toEqual([['new-google']]);
  const calls = await mock.getCalls(page);
  expect(calls.addGoogle).toEqual([['Studio', 'john@studio.example', '']]);
  expect(calls.copyEmail).toEqual(['new-google']);

  await mock.nextError(page, 'addGoogle', 'disk');
  await page.locator('#add-account').click();
  await page.locator('#details-name').fill('Other');
  await page.locator('#details-email').fill('other@studio.example');
  await page.locator('#details-confirm').click();
  await expect(page.locator('#dialog-title')).toHaveText('Could not add the account');
  await expect(page.locator('.card')).toHaveCount(4);
});

test('the switch leaves with the last Antigravity account when the app is not installed', async ({ page }) => {
  await mountLauncher(page, both({ provider: 'antigravity' }, { running: [] }));
  await page.evaluate(() => {
    const remove = window.launcher.removeAccount.bind(window.launcher);
    window.launcher.removeAccount = async (id, closeFirst) => {
      const result = await remove(id, closeFirst);
      return { ...result, state: { ...result.state, antigravity: undefined } };
    };
  });
  await openCardMenu(page, 1);
  await page.getByRole('menuitem', { name: 'Remove' }).click();
  await page.locator('#dialog-confirm').click();
  await expect(page.locator('.card')).toHaveCount(5);
  await expect(page.locator('.app-switch')).toHaveCount(0);
  expect(await theme(page)).toBe('warm');
});

test('a state asked for before the last Antigravity account left does not bring its side back', async ({ page }) => {
  await mountLauncher(page, both({ provider: 'antigravity' }, { running: [] }));
  await page.evaluate(() => {
    const { launcher } = window;
    const remove = launcher.removeAccount.bind(launcher);
    launcher.removeAccount = async (id, closeFirst) => {
      const result = await remove(id, closeFirst);
      return { ...result, state: { ...result.state, antigravity: undefined } };
    };
  });
  await openCardMenu(page, 1);
  await page.getByRole('menuitem', { name: 'Remove' }).click();
  await page.locator('#dialog-confirm').click();
  await expect(page.locator('.app-switch')).toHaveCount(0);
  await openCardMenu(page, 1); // the answer of the mock to a rename still has the Antigravity accounts
  await page.getByRole('menuitem', { name: 'Rename' }).click();
  await page.locator('#dialog-input').fill('Job');
  await page.locator('#dialog-confirm').click();
  await expect(page.locator('.card .label').nth(1)).toHaveText('Job');
  await expect(page.locator('.card')).toHaveCount(5);
});

test('an error names the app of its account, also after the switch changed sides', async ({ page }) => {
  await mountLauncher(page, both({}, { running: [] }));
  await page.evaluate(() => {
    const open = window.launcher.openAccount.bind(window.launcher);
    window.launcher.openAccount = async (id, at) => {
      await new Promise((r) => { setTimeout(r, 400); });
      return open(id, at);
    };
  });
  await mock.nextError(page, 'openAccount', 'noWindow');
  await page.locator('.card-open').nth(1).click();
  await side(page, 'Antigravity').click();
  await expect(page.locator('#dialog-title')).toHaveText('Claude is starting in the background');
});

test('keys, moving and shortcuts follow the side on screen', async ({ page }) => {
  await mountLauncher(page, both({ provider: 'antigravity' }, { running: [] }));
  await page.keyboard.press('2');
  await expect.poll(async () => (await mock.getCalls(page)).openAccount).toEqual([['lab']]);
  await page.locator('.card-open').nth(1).focus();
  await page.keyboard.press('Alt+ArrowRight');
  await expect.poll(() => labels(page)).toEqual(['Main', 'School', 'Lab']);

  // A shortcut to a Claude account: the launcher goes to its side first.
  await mock.openRequest(page, { id: 'work', error: null });
  await expect(side(page, 'Claude')).toBeChecked();
  await expect.poll(async () => (await mock.getCalls(page)).openAccount.at(-1)).toEqual(['work']);
});

test('a side chosen while a setting is being saved stays on screen and is saved after it', async ({ page }) => {
  await mountLauncher(page, both());
  await page.evaluate(() => {
    const set = window.launcher.settings!.set.bind(window.launcher.settings);
    window.launcher.settings!.set = async (change) => {
      const answer = set(change); // what was saved before the click below
      await new Promise((r) => { setTimeout(r, change.provider ? 0 : 400); });
      return answer;
    };
  });
  await page.locator('#settings-open').click();
  await page.getByLabel('Privacy mode').check();
  await page.keyboard.press('Escape');
  await side(page, 'Antigravity').click();
  await expect.poll(async () => (await mock.getCalls(page)).settings).toEqual([{ privacy: true }, { provider: 'antigravity' }]);
  expect(await labels(page)).toEqual(['Main', 'Lab', 'School']);
  expect(await theme(page)).toBe('google');
});

test('a shortcut that changes sides while the settings are open leaves the pill right', async ({ page }) => {
  await mountLauncher(page, both({}, { running: [] }));
  await page.locator('#settings-open').click();
  await mock.openRequest(page, { id: 'lab', error: null });
  await expect.poll(async () => (await mock.getCalls(page)).openAccount).toEqual([['lab']]);
  await page.keyboard.press('Escape');
  await expect(side(page, 'Antigravity')).toBeChecked();
  const left = async (): Promise<number> => page.locator('.app-switch .lit').evaluate((el) => (
    parseFloat(getComputedStyle(el).clipPath.split(' ').at(3) ?? '0')));
  await expect.poll(left).toBeGreaterThan(30);
});

test('a shortcut to Antigravity after it was uninstalled says that', async ({ page }) => {
  await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS }, openRequest: { id: 'antigravity-main', error: 'notInstalled' } });
  await expect(page.locator('#dialog-title')).toHaveText('Antigravity is not installed');
});

test('the settings say that the themes are for the other side, and a reset keeps the side', async ({ page }) => {
  await mountLauncher(page, both({ provider: 'antigravity', privacy: true }, { running: [] }));
  await page.locator('#settings-open').click();
  await expect(page.locator('.app-switch')).toBeHidden();
  await expect(page.locator('.settings .hint')).toBeVisible();
  await expectShot(page, 'antigravity-settings');
  await page.locator('#setting-reset').click();
  await page.locator('#dialog-confirm').click();
  await expect.poll(async () => (await mock.getCalls(page)).settings.at(-1)).toMatchObject({ privacy: false });
  expect((await mock.getCalls(page)).settings.at(-1)).not.toHaveProperty('provider');
  await page.keyboard.press('Escape');
  expect(await theme(page)).toBe('google');
});

test('nothing of it shows without Antigravity', async ({ page }) => {
  await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
  await expect(page.locator('.app-switch')).toHaveCount(0);
});

for (const provider of ['claude', 'antigravity'] as const) {
  test(`the smallest window keeps the switch off the greeting: ${provider}`, async ({ page }) => {
    await mountLauncher(page, {
      viewport: { width: 720, height: 480 }, running: [],
      state: {
        antigravity: GOOGLE, settings: { ...DEFAULT_SETTINGS, provider },
        greetingName: 'Johnathan Maximilian Alexander Doe Smith',
      },
    });
    await waitFontsAndFrame(page);
    const pill = (await page.locator('.app-switch').boundingBox())!;
    const greeting = (await page.locator('.greeting').boundingBox())!;
    expect(greeting.y).toBeGreaterThanOrEqual(pill.y + pill.height);
    await expectShot(page, `apps-small-${provider}`);
  });
}
