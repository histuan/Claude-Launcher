// `--open <card id>` in the compiled app: what the desktop shortcuts and the taskbar list run.
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test } from '@playwright/test';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, closeNativeDialog, createIsolatedEnv, FAKE_CLAUDE_FAMILY,
  getMainWindowInfo, isFakeClaudeMain, killFakeProcesses, launchTauriApp, listProcessesInDir, spawnRawTauriApp,
  spawnSecondInstance, waitForFakeProcessesGone, waitForNativeDialog,
} from './launcher.js';

test.describe('Tauri app: shortcuts', () => {
  test('--open opens the account with no launcher window, in the open launcher, or explains why not', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-');
    mkdirSync(env.dataDir, { recursive: true });
    writeFileSync(env.configFile, JSON.stringify({
      version: 1,
      lastSeenVersion: '99.0.0',
      claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
      settings: { afterOpen: 'stay' },
      accounts: [
        { id: 'main', label: null, profileDir: null },
        { id: 'work', label: 'Work', profileDir: path.join(env.profilesDir, 'work') },
        { id: 'home', label: 'Home', profileDir: path.join(env.profilesDir, 'home') },
      ],
    }));
    const claudes = (): number => listProcessesInDir(env.root).filter(isFakeClaudeMain).length;
    try {
      // The launcher is closed: it opens the account and quits, even with "Keep the launcher open".
      const quiet = spawnRawTauriApp(env, { args: ['--open', 'work'] });
      expect(await quiet.waitForExit(20_000)).toBe(0);
      expect(claudes()).toBe(1);

      // Two in a row: the second one reaches the first launcher while it has no window, and opens too.
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      const busy = spawnRawTauriApp(env, { args: ['--open', 'work'] });
      await expect.poll(claudes, { intervals: [50] }).toBe(1);
      await spawnSecondInstance(env, ['--open', 'home']);
      expect(await busy.waitForExit(20_000)).toBe(0);
      expect(claudes()).toBe(2);
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      expect(await spawnRawTauriApp(env, { args: ['--open', 'work'] }).waitForExit(20_000)).toBe(0);

      // The card does not exist: the window opens to say so.
      const app = await launchTauriApp(env, { args: ['--open', 'removed'] });
      try {
        await expect(app.page.locator('#dialog-title')).toHaveText('This card no longer exists');
        await app.page.keyboard.press('Enter');
        expect(claudes()).toBe(1);

        // The launcher is open: it opens the account there.
        const second = await spawnSecondInstance(env, ['--open', 'home']);
        expect(second.exitCode).toBe(0);
        await expect.poll(claudes).toBe(2);
        expect(app.isAlive()).toBe(true);
      } finally {
        await app.close();
      }
    } finally {
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('after an account that could not open, a shortcut still opens its own and the launcher closes', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-');
    mkdirSync(env.dataDir, { recursive: true });
    mkdirSync(env.profilesDir, { recursive: true });
    const blocked = path.join(env.profilesDir, 'blocked');
    writeFileSync(blocked, 'a file where the folder should be');
    writeFileSync(env.configFile, JSON.stringify({
      version: 1,
      lastSeenVersion: '99.0.0',
      claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
      accounts: [
        { id: 'main', label: null, profileDir: null },
        { id: 'blocked', label: 'Blocked', profileDir: blocked },
        { id: 'work', label: 'Work', profileDir: path.join(env.profilesDir, 'work') },
      ],
    }));
    const app = await launchTauriApp(env);
    try {
      await app.page.locator('.card .card-open').nth(1).click();
      await expect(app.page.locator('#dialog')).toBeVisible();
      await app.page.keyboard.press('Enter');
      await spawnSecondInstance(env, ['--open', 'work']);
      await expect.poll(() => listProcessesInDir(env.root).filter(isFakeClaudeMain).length).toBe(1);
      await expect.poll(() => app.isAlive(), { timeout: 20_000 }).toBe(false);
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('--open waits for a startup message, and a launcher started meanwhile gets one window', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-');
    mkdirSync(env.dataDir, { recursive: true });
    writeFileSync(env.configFile, '{ damaged');
    try {
      const app = spawnRawTauriApp(env, { args: ['--open', 'work'], allowConfigOnlyWithoutFakeClaude: true });
      const notice = await waitForNativeDialog(app.pid);
      await spawnSecondInstance(env);
      expect(getMainWindowInfo(app.pid), 'nothing opens under the message').toBeNull();
      closeNativeDialog(notice.hwnd);
      await expect.poll(() => getMainWindowInfo(app.pid)?.visible, { timeout: 20_000 }).toBe(true);
      await app.close();
    } finally {
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
