// `--open <card id>` in the compiled app: what the desktop shortcuts and the taskbar list run.
import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test } from '@playwright/test';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, createIsolatedEnv, FAKE_CLAUDE_FAMILY, isFakeClaudeMain,
  killFakeProcesses, launchTauriApp, listProcessesInDir, spawnRawTauriApp, spawnSecondInstance, waitForFakeProcessesGone,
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
});
