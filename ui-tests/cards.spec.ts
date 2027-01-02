import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import { createSampleState, FIXED_TIME } from './fixtures.js';
import { activeElementSummary, expectShot, mock, mountLauncher, openCardMenu } from './app.js';

const withSettings = { state: { settings: DEFAULT_SETTINGS } };
const names = (page: Page) => page.locator('.card .label').allTextContents();

test.describe('The card of a signed-out account', () => {
  const card = (page: Page) => page.locator('.card[data-id="personal"] .card-open');
  const opened = async (page: Page) => (await mock.getCalls(page)).openAccount.map(([id]) => id);

  test('a click offers to sign in again, and can still open it', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await card(page).click();
    await expect(page.locator('#dialog-title')).toHaveText('“Personal” is signed out');
    expect(await activeElementSummary(page)).toContain('dialog-confirm');
    await expectShot(page, 'card-signed-out');
    await page.keyboard.press('Escape');
    await expect(page.locator('#dialog')).toBeHidden();
    expect(await opened(page)).toEqual([]);
    await card(page).click();
    await page.getByRole('button', { name: 'Sign in again' }).click();
    await expect(page.locator('#signin')).toBeVisible();
    expect(await opened(page)).toEqual([]);
  });

  test('Open anyway opens it, and no other dialog has that button', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await card(page).click();
    await page.getByRole('button', { name: 'Open anyway' }).click();
    await expect.poll(() => opened(page)).toEqual(['personal']);
    await openCardMenu(page, 1);
    await page.getByRole('menuitem', { name: 'Rename' }).click();
    await expect(page.locator('#dialog-other')).toBeHidden();
    await page.locator('#dialog-input').fill('Job');
    await page.keyboard.press('Enter');
    await expect(page.locator('.card .label').nth(1)).toHaveText('Job');
  });

  test('it does not ask while another account opens, nor twice, and gives the keyboard back', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await page.evaluate(() => {
      const open = window.launcher.openAccount.bind(window.launcher);
      window.launcher.openAccount = async (id, at) => {
        await new Promise((r) => { setTimeout(r, 300); });
        return open(id, at);
      };
      for (const id of ['main', 'personal']) document.querySelector<HTMLElement>(`.card[data-id="${id}"] .card-open`)!.click();
    });
    await expect.poll(() => opened(page)).toEqual(['main']);
    await expect(page.locator('#dialog')).toBeHidden();
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.message));
    await card(page).focus();
    await card(page).evaluate((button: HTMLElement) => { button.click(); button.click(); });
    await expect(page.locator('#dialog')).toBeVisible();
    await mock.setRunning(page, ['work', 'main']); // the cards are drawn again under the question
    await expect(page.locator('.card[data-id="main"] .running')).toBeVisible({ timeout: 10_000 });
    await page.keyboard.press('Escape');
    await expect(card(page)).toBeFocused();
    expect(errors).toEqual([]);
  });

  test('one that is running, or with no way to sign in, just opens', async ({ page }) => {
    await mountLauncher(page, { ...withSettings, running: ['personal'] });
    await card(page).click();
    await expect.poll(() => opened(page)).toEqual(['personal']);
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS, signInAvailable: false } });
    await card(page).click();
    await expect.poll(() => opened(page)).toEqual(['personal']);
  });
});

test.describe('Card color and order', () => {
  test('a color from the menu paints the initial, and rings a photo', async ({ page }) => {
    await mountLauncher(page, withSettings);
    for (const [index, color] of [[1, 'Blue'], [2, 'Green'], [3, 'Yellow']] as const) {
      await openCardMenu(page, index);
      await page.getByRole('menuitemradio', { name: color }).click();
      await expect(page.locator('.card').nth(index)).toHaveAttribute('data-color', color.toLowerCase());
      expect(await activeElementSummary(page)).toContain('card-menu');
    }
    await page.locator('.card-menu').nth(3).blur();
    await expectShot(page, 'cards-colors');
    await openCardMenu(page, 1);
    await expect(page.getByRole('menuitemradio', { name: 'Blue' })).toHaveAttribute('aria-checked', 'true');
    await expectShot(page, 'cards-color-menu');
    // From Remove, up goes through the dots, which the arrows also cross sideways.
    await page.getByRole('menuitem', { name: 'Remove' }).focus();
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('ArrowUp');
    await page.keyboard.press('ArrowLeft');
    expect(await page.evaluate(() => document.activeElement?.getAttribute('aria-label'))).toBe('Purple');
    await page.getByRole('menuitemradio', { name: 'Clay' }).click();
    await expect(page.locator('.card').nth(1)).not.toHaveAttribute('data-color');
  });

  test('a closed card says how long ago it opened, and a Claude without a window says so', async ({ page }) => {
    const hour = 3_600_000;
    const accounts = createSampleState().accounts.map((a) => ({
      ...a, lastOpened: { main: FIXED_TIME.getTime() - 2 * hour, personal: 1, client: FIXED_TIME.getTime() - 30 * hour }[a.id],
    }));
    await mountLauncher(page, { ...withSettings, state: { ...withSettings.state, accounts }, running: ['work'], hidden: ['work'] });
    const status = (id: string) => page.locator(`.card[data-id="${id}"] .running`);
    await expect(status('main')).toHaveText('2 hours ago');
    await expect(status('client')).toHaveText('yesterday');
    await expect(status('personal')).toHaveText('Not signed in');
    await expect(status('studio')).toBeHidden();
    await expect(page.locator('.card[data-id="main"] .card-open')).toHaveAttribute('title', /Last opened: Nov 11, 2026/);
    // Not at once: a Claude that is starting has no window either.
    await expect(status('work')).toHaveText('Running');
    // An open menu is not taken away, and the focus stays on its card.
    await openCardMenu(page, 2);
    await page.waitForTimeout(10_000);
    await expect(page.locator('#menu')).toBeVisible();
    await expect(status('work')).toHaveText('Running');
    await page.keyboard.press('Escape');
    await expect(status('work')).toHaveText('Running (hidden)', { timeout: 20_000 });
    await expect(page.locator('.card').nth(2).locator('.card-menu')).toBeFocused();
    await page.evaluate(() => (document.activeElement as HTMLElement).blur());
    await page.mouse.move(0, 0);
    await expectShot(page, 'cards-opened-hidden');
    // A click while another account opens is ignored: that window did not come back.
    await page.evaluate(() => {
      const open = window.launcher.openAccount.bind(window.launcher);
      window.launcher.openAccount = async (id, at) => {
        if (id === 'main') await new Promise((r) => { setTimeout(r, 500); });
        return open(id, at);
      };
      for (const id of ['main', 'work']) document.querySelector<HTMLElement>(`.card[data-id="${id}"] .card-open`)!.click();
    });
    await expect.poll(async () => (await mock.getCalls(page)).openAccount.length).toBe(2);
    await expect(status('work')).toHaveText('Running (hidden)');
    // Alone, it brings the window back, and the card says so at once.
    await page.locator('.card[data-id="work"] .card-open').click();
    await expect(status('work')).toHaveText('Running');
  });

  test('the same e-mail on two cards is pointed out and still allowed', async ({ page }) => {
    await mountLauncher(page, withSettings);
    await page.click('#add-account');
    await expect(page.locator('#details-note')).toBeHidden();
    await page.fill('#details-name', 'Second');
    await page.fill('#details-email', 'John@Company.example');
    await expect(page.locator('#details-note')).toHaveText('“Work” already uses this email.');
    await expectShot(page, 'details-same-email');
    await page.fill('#details-email', 'other@company.example');
    await expect(page.locator('#details-note')).toBeHidden();
  });

  test('a card can be dragged to another place, never before Main', async ({ page }) => {
    await mountLauncher(page, withSettings);
    const before = await names(page);
    const cards = page.locator('.card');
    await cards.nth(3).dragTo(cards.nth(1), { targetPosition: { x: 20, y: 100 } });
    expect(await names(page)).toEqual([before[0], before[3], before[1], before[2], ...before.slice(4)]);
    await expect.poll(async () => (await mock.getCalls(page)).move).toEqual([['client', 1]]);

    await cards.nth(2).dragTo(cards.nth(0), { targetPosition: { x: 20, y: 100 } });
    expect((await names(page))[0]).toBe(before[0]);
    await expect(cards.nth(0)).not.toHaveAttribute('draggable', 'true');
    expect((await mock.getCalls(page)).openAccount, 'dragging does not open').toEqual([]);
  });

  test('a card dropped outside the cards goes back', async ({ page }) => {
    await mountLauncher(page, withSettings);
    const before = await names(page);
    const [from, over] = [(await page.locator('.card').nth(3).boundingBox())!, (await page.locator('.card').nth(1).boundingBox())!];
    await page.mouse.move(from.x + 40, from.y + 100);
    await page.mouse.down();
    await page.mouse.move(over.x + 20, over.y + 100, { steps: 8 });
    await page.mouse.move(over.x + 21, over.y + 100); // the moves before the drag really starts are lost
    await expect.poll(() => names(page)).not.toEqual(before);
    await page.mouse.move(over.x, 560, { steps: 4 });
    await page.mouse.up();
    await expect.poll(() => names(page)).toEqual(before);
    expect((await mock.getCalls(page)).move).toEqual([]);
  });

  test('Alt + arrows move the card with the focus and keep it', async ({ page }) => {
    await mountLauncher(page, withSettings);
    const before = await names(page);
    await page.locator('.card-open').nth(1).focus();
    await page.keyboard.press('Alt+ArrowLeft'); // Main stays first
    expect(await names(page)).toEqual(before);
    await page.keyboard.press('Alt+ArrowRight');
    await expect.poll(() => names(page)).toEqual([before[0], before[2], before[1], ...before.slice(3)]);
    expect(await activeElementSummary(page)).toBe('card-open | Open Work');
    await expect(page.getByRole('status')).toHaveText(`3 of ${before.length}: “Work”`);
  });

  test('a shell without settings has neither', async ({ page }) => {
    await mountLauncher(page);
    await expect(page.locator('.card[draggable="true"]')).toHaveCount(0);
    await openCardMenu(page, 1);
    await expect(page.locator('#menu .colors')).toHaveCount(0);
  });
});
