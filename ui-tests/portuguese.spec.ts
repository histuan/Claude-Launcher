import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import { dropMemoryZip, expectShot, mock, mountLauncher, openCardMenu, type MountOptions } from './app.js';
import { SAMPLE_MEMORY_ZIP_BASE64 } from './fixtures.js';

const SMALL = { width: 720, height: 480 };
const portuguese = (options: MountOptions = {}): MountOptions => ({
  ...options, language: 'pt', state: { settings: { ...DEFAULT_SETTINGS, language: 'pt' }, ...options.state },
});
/** Portuguese words are longer: nothing may run out of its box. */
const cutOff = (page: Page): Promise<string[]> => page.evaluate(() => [...document.querySelectorAll<HTMLElement>('button, label, h1, h2, p, select')]
  .filter((el) => el.checkVisibility() && el.scrollWidth > el.clientWidth + 1 && getComputedStyle(el).display !== 'inline')
  .map((el) => el.id || el.textContent!.trim()));

test.describe('Portuguese', () => {
  test('the main screen, the menu and the page language', async ({ page }) => {
    await mountLauncher(page, portuguese({ viewport: SMALL }));
    await expect(page.locator('html')).toHaveAttribute('lang', 'pt-BR');
    await expect(page.locator('.card').first()).toContainText('Principal');
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-main-720x480');
    await openCardMenu(page, 1);
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-menu-720x480');
  });

  test('the settings', async ({ page }) => {
    await mountLauncher(page, portuguese({ viewport: { width: 720, height: 1100 } }));
    await page.click('#settings-open');
    await expect(page.getByLabel('Idioma')).toHaveValue('pt');
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-settings');
    const { violations } = await new AxeBuilder({ page }).analyze();
    expect(violations.map((v) => v.id)).toEqual([]);
  });

  test('the sign-in and memory dialogs fit the smallest window', async ({ page }) => {
    await mountLauncher(page, portuguese({ viewport: SMALL }));
    await page.click('#add-account');
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-add-720x480');
    await page.keyboard.press('Escape');
    await page.locator('.card[data-id="personal"] .card-open').click();
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-signed-out-720x480');
    await page.keyboard.press('Escape');
    await openCardMenu(page, 0);
    await page.getByRole('menuitem', { name: 'Receber memórias de…' }).click();
    await page.locator('#menu [role=menuitem]').last().click();
    await page.click('#dialog-confirm');
    await dropMemoryZip(page, SAMPLE_MEMORY_ZIP_BASE64);
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-memories-720x480');
  });

  for (const width of [720, 900]) {
    test(`the tour offer and the links of the corner stay apart at ${width}`, async ({ page }) => {
      await mountLauncher(page, { ...portuguese({ viewport: { width, height: 480 } }), offerTour: true });
      await expect(page.locator('#tour-offer')).toBeVisible();
      await mock.update(page, { phase: 'available', version: '1.12.10' });
      await page.click('#update-later');
      const [offer, links] = await page.evaluate(() => ['#tour-offer', '#update-link'].map((s) => document.querySelector(s)!.getBoundingClientRect().toJSON() as DOMRect));
      expect(offer!.right).toBeLessThan(links!.left);
    });
  }

  test('another language is drawn at once, back in the settings', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await page.click('#settings-open');
    await page.getByLabel('Language').selectOption('pt');
    await expect(page.locator('#settings-title')).toHaveText('Configurações');
    await expect(page.locator('main')).toBeHidden();
    await expect(page.locator('#setting-language')).toBeFocused();
    expect(new URL(page.url()).search).toBe('?lang=pt&settings');
    await page.keyboard.press('Escape');
    await expect(page.locator('#add-account')).toContainText('Adicionar conta');
  });

  test('the same language under another name keeps the page', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await page.click('#settings-open');
    await page.evaluate(() => { document.body.dataset.same = 'yes'; });
    await page.getByLabel('Language').selectOption('en');
    await expect.poll(async () => (await mock.getCalls(page)).settings).toEqual([{ language: 'en' }]);
    await expect(page.locator('body')).toHaveAttribute('data-same', 'yes');
  });
});
