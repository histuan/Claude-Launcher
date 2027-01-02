// Receive memories (step 8 of #83) in the compiled app: real clipboard, stand-in Claude, and the text gone afterwards.
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { strings } from '../src/renderer/strings.js';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, clipboardFormats, createIsolatedEnv, isFakeClaudeMain, killFakeProcesses,
  launchTauriApp, listProcessesInDir, readClipboardText, restoreClipboard, seedFakeCookies, sendMainWindowAction,
  snapshotClipboard, waitForFakeProcessesGone, writeFakeClaudeConfig, type IsolatedEnv,
} from './launcher.js';

const TEXT = 'I like tea. My cat is called Pixel.';

/** Work and Home signed in; neither test opens or reads the Main card. */
function twoAccounts(): IsolatedEnv {
  const env = createIsolatedEnv('app-memories-');
  const account = (id: string, label: string) => {
    const profileDir = path.join(env.profilesDir, id);
    seedFakeCookies(env, profileDir, 'signed_in', 'present');
    return { id, label, email: null, realName: null, photo: null, profileDir, signedIn: true };
  };
  writeFakeClaudeConfig(env, {
    accounts: [
      { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: true },
      account('work', 'Work'), account('home', 'Home'),
    ],
  });
  return env;
}

/** Receive into Work from Home, up to the step that waits for the text. */
async function receiveFromHome(page: Page): Promise<void> {
  await page.locator('.card-menu').nth(1).click();
  await page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
  await page.locator('#menu button', { hasText: 'Home' }).click();
  await page.locator('#dialog-confirm').click();
  await expect(page.locator('#memories')).toHaveAttribute('open', '');
}

test.describe('Tauri app: Receive memories', () => {
  test('opens each account in its step without closing the launcher, and Done takes the text off the clipboard', async () => {
    const outside = captureOutsideSnapshots();
    const clipboard = snapshotClipboard();
    const env = twoAccounts();
    const opened = (id: string): boolean => listProcessesInDir(env.root)
      .some((p) => isFakeClaudeMain(p) && p.commandLine?.includes(path.join(env.profilesDir, id)));
    const app = await launchTauriApp(env);
    try {
      const page = app.page;
      await receiveFromHome(page);
      await page.locator('#memories-open').click();
      await expect(page.locator('#memories-open')).toBeEnabled({ timeout: 15_000 });
      await expect(page.locator('#memories-error')).toBeEmpty();
      expect(opened('home')).toBe(true);
      expect(opened('work')).toBe(false);

      await page.locator('#memories-text').fill(`  ${TEXT}\n`);
      await page.locator('#memories-next').click();
      await expect(page.locator('#memories-title')).toContainText('Step 2 of 2');
      expect(readClipboardText()).toBe(TEXT);
      expect(clipboardFormats(), 'kept out of Win+V and of other devices').toEqual(expect.arrayContaining([
        'ExcludeClipboardContentFromMonitorProcessing', 'CanIncludeInClipboardHistory', 'CanUploadToCloudClipboard',
      ]));

      // The first open must not leave the launcher locked.
      await page.locator('#memories-open').click();
      await expect.poll(() => opened('work'), { timeout: 15_000 }).toBe(true);
      await expect(page.locator('#memories-open')).toBeEnabled({ timeout: 15_000 });
      expect(app.isAlive(), 'the launcher stays open').toBe(true);

      await page.getByRole('button', { name: strings.memories.import.done }).click();
      await expect(page.locator('#memories')).not.toHaveAttribute('open', '');
      await expect.poll(readClipboardText).toBe('');
      const log = readFileSync(path.join(env.dataDir, 'sign-in-timings.log'), 'utf8');
      expect(log).toContain('memories: done');
      expect(log).not.toContain('Pixel');
    } finally {
      await app.close();
      restoreClipboard(clipboard);
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('closing the launcher in the middle takes the text off the clipboard', async () => {
    const outside = captureOutsideSnapshots();
    const clipboard = snapshotClipboard();
    const env = twoAccounts();
    const app = await launchTauriApp(env);
    try {
      await receiveFromHome(app.page);
      await app.page.locator('#memories-text').fill(TEXT);
      await app.page.locator('#memories-next').click();
      await expect.poll(readClipboardText).toBe(TEXT);
      await app.browser.close();
      expect(sendMainWindowAction(app.pid, 'close')).toBe(true);
      expect(await app.waitForExit(15_000)).toBe(0);
      expect(readClipboardText()).toBe('');
    } finally {
      await app.close();
      restoreClipboard(clipboard);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
