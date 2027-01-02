import { expect, test } from '@playwright/test';
import { dropMemoryZip, expectShot, mock, mountLauncher, openCardMenu } from './app.js';
import { LARGE_MEMORY_ZIP_BASE64, SAMPLE_MEMORY_ZIP_BASE64 } from './fixtures.js';

test.describe('Receive memories assistant', () => {
  test('source picker, warning, step 1 with Open Claude, zip checklist and step 2', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
    await expect(page.locator('#menu .menu-title')).toHaveText('Receive memories from');
    await expect(page.locator('#menu button', { hasText: 'Personal' })).toHaveCount(0);
    await expectShot(page, '17-mem-sources');

    await page.locator('#menu button').first().click();
    await expect(page.locator('#dialog')).toHaveAttribute('open', '');
    await expect(page.locator('#dialog-confirm')).toBeFocused();
    await expect(page.locator('#dialog-confirm')).toHaveText('Proceed');
    await expect(page.locator('#dialog-cancel')).toHaveClass(/danger/);
    await expectShot(page, '17-mem-warning');

    await page.locator('#dialog-confirm').click();
    await expect(page.locator('#memories')).toHaveAttribute('open', '');
    await expect(page.locator('#memories-open')).toBeVisible();
    await expect(page.locator('#memories-open')).toHaveText('Open Claude');
    await expect(page.locator('#memories-open')).toBeFocused();
    await expectShot(page, '18-mem-step1');

    // Step 1: Open Claude shows progress while pending, restores tip on success, and reports errors cleanly.
    await mock.setHoldMemoriesOpenClaude(page, true);
    await page.locator('#memories-open').click();
    await expect(page.locator('#memories-open')).toBeDisabled();
    await expect(page.locator('#memories-tip')).toHaveText('Opening Claude…');
    await mock.resolveMemoriesOpenClaude(page, null);
    await expect(page.locator('#memories-open')).toBeEnabled();
    await expect(page.locator('#memories-tip')).toContainText('Tip:');
    expect((await mock.getCalls(page)).memoriesOpenClaude).toBe(1);

    await mock.setHoldMemoriesOpenClaude(page, false);
    await mock.nextError(page, 'memoriesOpenClaude', 'launchFailed');
    await page.locator('#memories-open').click();
    await expect(page.locator('#memories-error')).toHaveText('Could not open Claude');
    await expectShot(page, '18-mem-step1-open-error');

    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-error')).toHaveText('Paste the memories first, or drop the exported .zip.');
    await expectShot(page, '18-mem-step1-empty-error');

    await dropMemoryZip(page, SAMPLE_MEMORY_ZIP_BASE64);
    await expect(page.locator('#memories-files')).toBeVisible();
    await expect(page.locator('#memories-total')).toContainText('4 of 5 files');
    await expectShot(page, '18-mem-step1-zip');

    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-title')).toHaveText('Step 2 of 2 · Import into “Work”');
    await expect(page.locator('#memories-open')).toBeFocused();
    await expect(page.locator('#memories-split')).toBeVisible();
    await expectShot(page, '19-mem-step2');

    // Step 2: Open Claude opens target account without leaving step 2.
    await page.locator('#memories-open').click();
    await expect(page.locator('#memories-error')).toHaveText('');
    expect((await mock.getCalls(page)).memoriesOpenClaude).toBe(3);

    await page.locator('#memories-copy').click();
    await expect(page.locator('#memories-tip')).toHaveText('The memories are on the clipboard again.');
    await expectShot(page, '19-mem-step2-copied');
  });

  test('the exported .zip comes in by itself from Downloads, and never over something in the box', async ({ page }) => {
    await mountLauncher(page);
    await page.evaluate((base64) => {
      const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0)).buffer;
      const looks = { n: 0 };
      const late: { arrive?: () => void } = {};
      Object.assign(window, { looks, late });
      window.launcher.memories.exported = () => new Promise((done) => {
        looks.n += 1;
        if (looks.n === 2) done(bytes);
        else if (looks.n === 4) late.arrive = () => done(bytes); // a slow drive
        else done(new ArrayBuffer(0));
      });
    }, SAMPLE_MEMORY_ZIP_BASE64);
    const looks = () => page.evaluate(() => (window as unknown as { looks: { n: number } }).looks.n);
    const arrive = () => page.evaluate(() => (window as unknown as { late: { arrive: () => void } }).late.arrive());
    const begin = async (): Promise<void> => {
      await openCardMenu(page, 1);
      await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
      await page.locator('#menu button').first().click();
      await page.locator('#dialog-confirm').click();
    };
    await begin();
    await page.locator('#memories-text').fill('pasted');
    await page.waitForTimeout(3_500);
    expect(await looks(), 'only the first look, that learns what is already there').toBe(1);
    await page.locator('#memories-text').fill('');
    await expect(page.locator('#memories-total')).toContainText('4 of 5 files');
    await page.waitForTimeout(3_500);
    expect(await looks(), 'nothing else is read once the list is there').toBe(2);
    await page.locator('#memories-cancel').click();
    await page.waitForTimeout(2_000);
    expect(await looks()).toBe(2);
    // An answer that was on its way when the copy was cancelled is not for the next one.
    await begin();
    await expect.poll(looks).toBe(4);
    await page.locator('#memories-cancel').click();
    await begin();
    await arrive();
    await page.waitForTimeout(300);
    await expect(page.locator('#memories-text')).toHaveValue('');
    await expect(page.locator('#memories-files')).toBeHidden();
  });

  test('instructions: pasted text, the same two steps, and nothing about a .zip', async ({ page }) => {
    await mountLauncher(page);
    const looks = await page.evaluateHandle(() => {
      const count = { n: 0 };
      window.launcher.memories.exported = () => { count.n += 1; return Promise.resolve(new ArrayBuffer(0)); };
      return count;
    });
    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
    await expectShot(page, 'instructions-menu');
    await page.locator('#menu button', { hasText: 'Instructions instead…' }).click();
    await expect(page.locator('#menu .menu-title')).toHaveText('Receive instructions from');
    await expect(page.locator('#menu button').first()).toBeFocused();
    await page.locator('#menu button').first().click();
    await expect(page.locator('#dialog-title')).toHaveText('Receive instructions?');
    await expectShot(page, 'instructions-warning');
    await page.locator('#dialog-confirm').click();
    await expect(page.locator('#memories-file')).toBeHidden();
    await expectShot(page, 'instructions-step1');
    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-error')).toHaveText('Paste the instructions first.');
    await page.locator('#memories-text').fill('Answer in short sentences.');
    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-title')).toContainText('Step 2 of 2 · Paste into');
    await expect(page.locator('#memories-split')).toBeHidden();
    await expectShot(page, 'instructions-step2');
    await page.locator('#memories-copy').click();
    await expect(page.locator('#memories-tip')).toHaveText('The instructions are on the clipboard again.');
    expect((await mock.getCalls(page)).memoriesUseParts).toEqual([['Answer in short sentences.']]);
    expect(await looks.evaluate((count) => count.n), 'Downloads is not read').toBe(0);
    await page.locator('#memories-next').click();
    await expect(page.locator('#memories')).toBeHidden();
  });

  test('multi-part zip import and Split into smaller parts', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
    await page.locator('#menu button').first().click();
    await page.locator('#dialog-confirm').click();
    await expect(page.locator('#memories')).toHaveAttribute('open', '');

    await dropMemoryZip(page, LARGE_MEMORY_ZIP_BASE64);
    await expect(page.locator('#memories-total')).toContainText('over 40,000: imported in 2 parts');

    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-part')).toHaveText('Part 1 of 2 is on the clipboard.');
    await expect(page.locator('#memories-copy')).toHaveText('Copy part');
    await expect(page.locator('#memories-next')).toHaveText('Next part');
    await expect(page.locator('#memories-split')).toBeVisible();
    await expectShot(page, '19-mem-step2-multiparts');

    await page.locator('#memories-split').click();
    await expect(page.locator('#memories-part')).toHaveText('Part 1 of 4 is on the clipboard.');
    await expect(page.locator('#memories-tip')).toHaveText(
      'Split into 4 smaller parts (under 20,000 characters each). Part 1 is on the clipboard.',
    );
    const afterSplit = await mock.getCalls(page);
    expect(afterSplit.memoriesReplaceParts).toHaveLength(1);
    expect(afterSplit.memoriesReplaceParts[0]).toHaveLength(4);
    await expectShot(page, '19-mem-step2-split-smaller');

    // Splitting again halves to 10,000, which is smaller than a single file: must report an error without cutting.
    await page.locator('#memories-split').click();
    await expect(page.locator('#memories-error')).toContainText('over the 10,000-character limit, and a file is never cut.');
    expect((await mock.getCalls(page)).memoriesReplaceParts).toHaveLength(1);
  });

  test('pasted plain text hides Split into smaller parts in step 2', async ({ page }) => {
    await mountLauncher(page);

    await openCardMenu(page, 1);
    await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
    await page.locator('#menu button').first().click();
    await page.locator('#dialog-confirm').click();

    await page.locator('#memories-text').fill('John Doe prefers short plain answers.');
    await page.locator('#memories-next').click();
    await expect(page.locator('#memories-title')).toHaveText('Step 2 of 2 · Import into “Work”');
    await expect(page.locator('#memories-split')).toBeHidden();
    await expect(page.locator('#memories-open')).toBeVisible();
  });
});
