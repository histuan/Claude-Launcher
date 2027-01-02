import AxeBuilder from '@axe-core/playwright';
import { expect, test, type Page } from '@playwright/test';
import { DEFAULT_SETTINGS } from '../src/core/settings.js';
import { dropMemoryZip, expectShot, mock, mountLauncher, openCardMenu, type MountOptions } from './app.js';
import { createSampleState, SAMPLE_MEMORY_ZIP_BASE64 } from './fixtures.js';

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
    await page.locator('#menu [role=menuitem]').first().click();
    await page.click('#dialog-confirm');
    await dropMemoryZip(page, SAMPLE_MEMORY_ZIP_BASE64);
    expect(await cutOff(page)).toEqual([]);
    await expect(page.locator('#memories-files')).toBeVisible();
    await expect(page.locator('#memories-next'), 'no scrolling to go on').toBeInViewport({ ratio: 1 });
    await expectShot(page, 'pt-memories-720x480');
    await page.locator('#memories-file-input, #memories input[type=file]').first().setInputFiles({ name: 'big.txt', mimeType: 'text/plain', buffer: Buffer.alloc(400_000, 'a') });
    await expect(page.locator('#memories-error')).toContainText(/^Este texto tem mais de [\d.]+ caracteres/);
    await page.click('#memories-cancel');
    await page.evaluate(() => { window.launcher.memories.exported = () => Promise.resolve(new ArrayBuffer(0)); });
    await openCardMenu(page, 0);
    await page.getByRole('menuitem', { name: 'Receber memórias de…' }).click();
    await page.getByRole('menuitem', { name: 'Instruções em vez disso…' }).click();
    await page.locator('#menu [role=menuitem]').first().click();
    await page.click('#dialog-confirm');
    expect(await cutOff(page)).toEqual([]);
    await expectShot(page, 'pt-instructions-720x480');
  });

  test('without a name the greeting stands alone, and it can still be written', async ({ page }) => {
    await mountLauncher(page, portuguese({ state: { settings: { ...DEFAULT_SETTINGS, language: 'pt', greeting: 'classic', privacy: true } } }));
    await expect(page.locator('.greeting')).toHaveText('Boa tarde');
    await mountLauncher(page, portuguese({ state: { settings: { ...DEFAULT_SETTINGS, language: 'pt', greeting: 'classic' }, defaultName: '' } }));
    await expect(page.locator('.greeting')).toHaveText('Boa tarde');
    await expectShot(page, 'pt-no-name');
    await page.getByRole('button', { name: 'Editar nome' }).click();
    await page.locator('.name-input').fill('Ana');
    await page.keyboard.press('Enter');
    await expect(page.locator('.greeting')).toHaveText('Boa tarde, Ana');
  });

  test('the tour stands clear of the card menu at every width', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mountLauncher(page, portuguese({ viewport: SMALL }));
    await page.click('#settings-open');
    await page.click('#setting-tour');
    for (let i = 0; i < 2; i += 1) await page.keyboard.press('ArrowRight');
    await expect(page.locator('#tour-title')).toHaveText('Menu do cartão');
    expect(createSampleState().accounts.length).toBe(5);
    for (let width = 720; width <= 1000; width += 4) {
      await page.setViewportSize({ width, height: 480 });
      await expect.poll(() => page.evaluate(() => innerWidth)).toBe(width);
      await expect.poll(() => page.evaluate(() => {
        const [lit, card] = ['#tour-lit', '#tour-card'].map((s) => document.querySelector(s)!.getBoundingClientRect());
        return card!.left >= lit!.right || card!.right <= lit!.left || card!.top >= lit!.bottom || card!.bottom <= lit!.top;
      }), `at ${width}`).toBe(true);
    }
  });

  for (const width of [720, 900]) {
    test(`the tour offer and the links of the corner stay apart at ${width}`, async ({ page }) => {
      await mountLauncher(page, { ...portuguese({ viewport: { width, height: 480 } }), offerTour: true });
      await expect(page.locator('#tour-offer')).toBeVisible();
      await mock.update(page, { phase: 'available', version: '1.12.10' });
      await page.click('#update-later');
      await expect(page.locator('#update-link')).toBeVisible();
      const [offer, links] = await page.evaluate(() => ['#tour-offer', '#update-link'].map((s) => document.querySelector(s)!.getBoundingClientRect().toJSON() as DOMRect));
      expect(offer!.right).toBeLessThan(links!.left);
    });
  }

  test('leaving the settings waits for what is being saved, another language included', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await page.evaluate(() => {
      const set = window.launcher.settings!.set.bind(window.launcher.settings);
      window.launcher.settings!.set = async (change) => {
        await new Promise((r) => { setTimeout(r, 400); });
        return set(change);
      };
    });
    await page.click('#settings-open');
    await page.getByLabel('Language').selectOption('pt');
    await page.keyboard.press('Escape');
    await expect(page.locator('#settings-title')).toBeVisible();
    await expect(page.locator('#add-account')).toBeVisible();
    await expect(page.locator('#add-account')).toContainText('Adicionar conta');
    await expect(page.locator('.settings')).toBeHidden();
  });

  test('another language waits for a dialog that is open', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await page.click('#settings-open');
    await mock.update(page, { phase: 'available', version: '1.2.0' });
    await expect(page.locator('#update')).toHaveAttribute('open', '');
    // Under the dialog, like a file picked before it: a person cannot reach the list now.
    await page.locator('#setting-language').evaluate((list: HTMLSelectElement) => {
      list.value = 'pt';
      list.dispatchEvent(new Event('change'));
    });
    await page.waitForTimeout(800);
    await expect(page.locator('#update')).toHaveAttribute('open', '');
    await expect(page.locator('#settings-title')).toHaveText('Settings');
    await page.click('#update-later');
    await expect(page.locator('#settings-title')).toHaveText('Configurações');
  });

  test('another language is drawn at once, back in the settings', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    const before = await page.evaluate(() => history.length);
    await page.click('#settings-open');
    await page.getByLabel('Language').selectOption('pt');
    await expect(page.locator('#settings-title')).toHaveText('Configurações');
    await expect(page.locator('main')).toBeHidden();
    await expect(page.locator('#setting-language')).toBeFocused();
    expect(new URL(page.url()).search).toBe('?lang=pt&settings');
    await page.keyboard.press('Escape');
    await expect(page.locator('#add-account')).toContainText('Adicionar conta');
    // The mouse's Back button must not bring the old page back, and a version already put off stays in the corner.
    expect(await page.evaluate(() => history.length)).toBe(before);
    await mock.update(page, { phase: 'available', version: '1.2.0', deferred: true });
    await expect(page.locator('#update-link')).toBeVisible();
    await expect(page.locator('#update')).toBeHidden();
  });

  test('a version found while the page was drawn again is still offered', async ({ page }) => {
    await mountLauncher(page, { state: { settings: DEFAULT_SETTINGS } });
    await page.click('#settings-open');
    await page.getByLabel('Language').selectOption('pt');
    await expect(page.locator('#settings-title')).toHaveText('Configurações');
    await mock.update(page, { phase: 'available', version: '1.2.0', deferred: false });
    await expect(page.locator('#update')).toBeVisible();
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
