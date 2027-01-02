import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS, type Settings } from '../src/core/settings.js';
import { expectShot, mock, mountLauncher } from './app.js';
import { createSampleState, SAMPLE_CHANGELOG } from './fixtures.js';

const withSettings = (change: Partial<Settings> = {}) => ({ settings: { ...DEFAULT_SETTINGS, ...change } });
const offerTour = true;
const title = (page: Page) => page.locator('#tour-title');
const offered = async (page: Page) => (await mock.getCalls(page)).settings.filter((c) => 'tourOffered' in c);

/** The card covers nothing of what is lit, and both are inside the window. */
async function expectClear(page: Page): Promise<void> {
  const [lit, card] = await page.evaluate(() => ['#tour-lit', '#tour-card'].map((s) => document.querySelector(s)!.getBoundingClientRect().toJSON() as DOMRect));
  const apart = card!.left >= lit!.right || card!.right <= lit!.left || card!.top >= lit!.bottom || card!.bottom <= lit!.top;
  const size = page.viewportSize()!;
  const inside = card!.left >= 0 && card!.top >= 0 && card!.right <= size.width && card!.bottom <= size.height;
  expect({ apart, inside }, `${await title(page).textContent()} at ${size.width}`).toEqual({ apart: true, inside: true });
}

test.describe('First-run tour', () => {
  test('a new install is offered the tour once, in the corner', async ({ page }) => {
    await mountLauncher(page, { offerTour, state: withSettings(), viewport: { width: 720, height: 480 } });
    await expect(page.locator('#tour-offer')).toContainText('First time here?');
    await expectShot(page, 'tour-offer-720x480');
    await page.click('#tour-refuse');
    await expect(page.locator('#tour-offer')).toBeHidden();
    await expect(page.locator('#toast')).toHaveText('The tour is in Settings → Help');
    expect(await offered(page)).toEqual([{ tourOffered: true }]);
  });

  test('it is not offered again, nor in a shell without settings', async ({ page }) => {
    await mountLauncher(page, { state: withSettings({ tourOffered: true }) });
    await page.waitForTimeout(300);
    await expect(page.locator('#tour-offer')).toBeHidden();
    await mountLauncher(page);
    await page.waitForTimeout(300);
    await expect(page.locator('#tour-offer')).toBeHidden();
  });

  test('after an update it waits for the list of changes to be closed', async ({ page }) => {
    await mountLauncher(page, { offerTour, state: withSettings(), whatsNew: SAMPLE_CHANGELOG.slice(0, 1) });
    await expect(page.locator('#whatsnew')).toBeVisible();
    await page.waitForTimeout(700);
    await expect(page.locator('#tour-offer')).toBeHidden();
    await page.click('#whatsnew-close');
    await expect(page.locator('#tour-offer')).toContainText('New: a one-minute tour');
  });

  for (const size of [{ width: 720, height: 480 }, { width: 1100, height: 700 }]) {
    test(`every step lights its part and covers nothing of it at ${size.width}`, async ({ page }) => {
      await page.emulateMedia({ reducedMotion: 'reduce' });
      await mountLauncher(page, { offerTour, state: { ...withSettings(), antigravity: [] }, viewport: size });
      await page.click('#tour-start');
      const seen: string[] = [];
      for (;;) {
        seen.push((await title(page).textContent())!);
        await expectClear(page);
        await expectShot(page, `tour-${seen.length}-${size.width}`);
        if (await page.locator('#tour .primary').textContent() === 'Done') break;
        await page.click('#tour .primary');
      }
      expect(seen).toEqual(['Your greeting', 'Your accounts', 'Claude or Antigravity', 'Card menu', 'Another account', 'Settings', 'What’s new']);
      await page.click('#tour .primary');
      await expect(page.locator('#tour')).toBeHidden();
      await expect(page.locator('#toast')).toBeEmpty();
      await expect(page.locator('#settings-open')).toBeFocused();
      expect(await offered(page)).toEqual([{ tourOffered: true }]);
    });
  }

  test('keyboard only: arrows, Enter and Esc; nothing behind it answers', async ({ page }) => {
    await mountLauncher(page, { offerTour, state: withSettings() });
    await page.locator('#tour-start').press('Enter');
    await expect(title(page)).toHaveText('Your greeting');
    await page.keyboard.press('ArrowLeft');
    await expect(title(page)).toHaveText('Your greeting');
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('Enter');
    await expect(title(page)).toHaveText('Card menu');
    await expect(page.locator('#menu')).toBeVisible();
    await page.keyboard.press('2'); // opens the second account when the tour is not there
    await page.mouse.click(5, 300);
    await expect(page.locator('#menu')).toBeVisible();
    for (let i = 0; i < 8; i += 1) await page.keyboard.press('Tab');
    expect(await page.evaluate(() => document.activeElement === document.body || document.querySelector('#tour')!.contains(document.activeElement))).toBe(true);
    await page.keyboard.press('Escape');
    await expect(page.locator('#tour')).toBeHidden();
    await expect(page.locator('#menu')).toBeHidden();
    await expect(page.locator('#toast')).toHaveText('The tour is in Settings → Help');
    expect((await mock.getCalls(page)).openAccount).toEqual([]);
  });

  test('the cards drawn again or the window resized: the lit part follows', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mountLauncher(page, { state: withSettings({ tourOffered: true }) });
    await page.click('#settings-open');
    await page.click('#setting-tour');
    for (let i = 0; i < 2; i += 1) await page.keyboard.press('ArrowRight');
    await expect(page.locator('#menu')).toBeVisible();
    await mock.setRunning(page, []);
    await page.waitForTimeout(3_300);
    await expect(page.locator('#menu')).toBeVisible();
    await page.setViewportSize({ width: 800, height: 520 });
    await expect(page.locator('#menu')).toBeVisible();
    await expectClear(page);
  });

  test('one account only, and the Antigravity side with its own words', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    const google = { ...createSampleState().accounts[0]!, id: 'antigravity-main' };
    await mountLauncher(page, {
      state: { ...withSettings({ provider: 'antigravity', tourOffered: true }), antigravity: [google] }, running: [], viewport: { width: 720, height: 480 },
    });
    await page.click('#settings-open');
    await page.click('#setting-tour');
    const words: string[] = [];
    for (let i = 0; i < 8; i += 1) {
      words.push(`${await title(page).textContent()} ${await page.locator('#tour-text').textContent()}`);
      await expectClear(page);
      await page.keyboard.press('ArrowRight');
    }
    expect(words.join('\n')).toContain('opens an Antigravity window of its own');
    expect(words.join('\n')).not.toContain('main Claude');
  });
});
