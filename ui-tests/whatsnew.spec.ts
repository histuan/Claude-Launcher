import { expect, test } from '@playwright/test';
import { expectShot, mock, mountLauncher } from './app.js';
import { SAMPLE_CHANGELOG } from './fixtures.js';

test.describe("What's new and Version history", () => {
  test('waits for another open dialog before showing 1 new version at 1280x860', async ({ page }) => {
    await mountLauncher(page, {
      viewport: { width: 1280, height: 860 },
      holdWhatsNew: true,
    });

    await page.evaluate(() => {
      (document.getElementById('dialog') as HTMLDialogElement).showModal();
    });
    await mock.resolveWhatsNew(page, SAMPLE_CHANGELOG.slice(0, 1));

    // Must not open on top of another active dialog.
    await expect(page.locator('#whatsnew')).not.toHaveAttribute('open', '');
    expect((await mock.getCalls(page)).whatsNewSeen).toBe(0);

    await page.evaluate(() => {
      (document.getElementById('dialog') as HTMLDialogElement).close();
    });
    await expect(page.locator('#whatsnew')).toHaveAttribute('open', '');
    await expect(page.locator('#whatsnew-close')).toBeFocused();
    await expect(page.locator('#whatsnew-title')).toHaveText("What's new in 1.0.5");
    expect((await mock.getCalls(page)).whatsNewSeen).toBe(1);

    const listMetrics = await page.evaluate(() => ({
      scrollTop: document.getElementById('whatsnew-list')!.scrollTop,
      count: document.querySelectorAll('#whatsnew .release').length,
      firstHeading: document.querySelector('#whatsnew .release h3')!.textContent,
    }));
    expect(listMetrics.scrollTop).toBe(0);
    expect(listMetrics.count).toBe(SAMPLE_CHANGELOG.length);
    expect(listMetrics.firstHeading).toContain('1.0.5');
    expect(listMetrics.firstHeading).toContain('Current');
    expect(listMetrics.firstHeading).toContain('New');
    await expectShot(page, '29-whatsnew-update-large');

    await page.keyboard.press('Escape');
    await expect(page.locator('#whatsnew')).not.toHaveAttribute('open', '');
  });

  test('2 new versions at 720x480 with visible buttons and scroll to bottom', async ({ page }) => {
    await mountLauncher(page, {
      viewport: { width: 720, height: 480 },
      whatsNew: SAMPLE_CHANGELOG.slice(0, 2),
    });

    await expect(page.locator('#whatsnew')).toHaveAttribute('open', '');
    await expect(page.locator('#whatsnew-close')).toBeFocused();
    expect((await mock.getCalls(page)).whatsNewSeen).toBe(1);

    const metrics = await page.evaluate(() => {
      const closeRect = document.getElementById('whatsnew-close')!.getBoundingClientRect();
      const headings = [...document.querySelectorAll('#whatsnew .release h3')].map((h) => h.textContent ?? '');
      return {
        buttonsVisible: closeRect.bottom <= window.innerHeight,
        headings,
      };
    });
    expect(metrics.buttonsVisible).toBe(true);
    expect(metrics.headings[0]).toContain('Current');
    expect(metrics.headings[0]).toContain('New');
    expect(metrics.headings[1]).toContain('New');
    expect(metrics.headings[2]).not.toContain('New');
    await expectShot(page, '29-whatsnew-update-720');

    await page.locator('#whatsnew-list').evaluate((el) => { el.scrollTop = 99999; });
    await expect(page.locator('#whatsnew .release').last().locator('h3')).toContainText('0.1.0');
    await expect(page.locator('#whatsnew .release').last().locator('h3')).toContainText('Beta');
    await expectShot(page, '29-whatsnew-update-720-end');
  });

  test('Version history at 720x480, expanded details, 1280x860 and empty state', async ({ page }) => {
    await mountLauncher(page, {
      viewport: { width: 720, height: 480 },
    });

    await page.locator('#whatsnew-link').click();
    await expect(page.locator('#whatsnew')).toHaveAttribute('open', '');
    await expect(page.locator('#whatsnew-title')).toHaveText('Version history');
    await expect(page.locator('#whatsnew .tag', { hasText: 'New' })).toHaveCount(0);
    const closeBottom = await page.locator('#whatsnew-close').evaluate((el) => el.getBoundingClientRect().bottom);
    expect(closeBottom).toBeLessThanOrEqual(480);
    await expectShot(page, '30-history-720');

    const firstSummary = page.locator('#whatsnew summary').first();
    await expect(firstSummary).toHaveText('Show details');
    await firstSummary.click();
    await expect(firstSummary).toHaveText('Hide details');
    await expectShot(page, '30-history-details-720');

    await page.setViewportSize({ width: 1280, height: 860 });
    await expectShot(page, '30-history-large');

    await page.keyboard.press('Escape');
    await mock.setHistory(page, []);
    await page.locator('#whatsnew-link').click();
    await expect(page.locator('#whatsnew p.empty')).toBeVisible();
    await expectShot(page, '31-history-empty');
  });
});
