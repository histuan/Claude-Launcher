// Settings (1.2.0) in the compiled app: saved by Rust, still there after a restart, and "Keep the launcher open".
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test } from '@playwright/test';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, createIsolatedEnv, FAKE_CLAUDE_FAMILY, isFakeClaudeMain,
  killFakeProcesses, launchTauriApp, listProcessesInDir, waitForFakeProcessesGone,
} from './launcher.js';

test.describe('Tauri app: settings', () => {
  test('theme, privacy and "Keep the launcher open" are saved, used and still there after a restart', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-settings-');
    const workDir = path.join(env.profilesDir, 'work');
    mkdirSync(env.dataDir, { recursive: true });
    writeFileSync(env.configFile, JSON.stringify({
      version: 1,
      lastSeenVersion: '99.0.0',
      claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
      accounts: [
        { id: 'main', label: null, profileDir: null },
        { id: 'work', label: 'Work', email: 'johndoe@email.com', profileDir: workDir },
        { id: 'home', label: 'Home', profileDir: path.join(env.profilesDir, 'home') },
      ],
    }));
    const saved = (): unknown => (JSON.parse(readFileSync(env.configFile, 'utf8')) as { settings?: unknown }).settings;
    const background = (): string => getComputedStyle(document.body).backgroundColor;

    let app = await launchTauriApp(env);
    try {
      await expect(app.page.locator('.card')).toHaveCount(3);
      expect(saved()).toBeUndefined();
      await app.page.locator('#settings-open').click();
      await app.page.getByText('Light', { exact: true }).click();
      await app.page.getByLabel('Privacy mode').check();
      await app.page.getByLabel('After it opens').selectOption('stay');
      await expect.poll(saved).toEqual({ theme: 'light', language: 'system', privacy: true, greeting: 'varied', afterOpen: 'stay', copyEmail: true, provider: 'claude', tourOffered: false });
      await app.page.keyboard.press('Escape');
      await expect(app.page.locator('#cards')).not.toContainText('johndoe');

      await app.page.locator('.card .card-open').nth(1).click();
      await expect.poll(() => listProcessesInDir(env.root).filter(isFakeClaudeMain).length).toBe(1);
      await expect(app.page.locator('.card').nth(1).locator('.running')).toHaveText('Running');
      expect(app.isAlive(), 'the launcher stays open').toBe(true);
      // The first open must not leave the launcher locked.
      await app.page.keyboard.press('3');
      await expect.poll(() => listProcessesInDir(env.root).filter(isFakeClaudeMain).length).toBe(2);

      // A link goes to the right account, open or not, and only once.
      const links = (dir: string): string[] => readFileSync(path.join(dir, 'fake-claude-launches.log'), 'utf8')
        .split(/\r?\n/).filter((line) => line.includes('link ')).map((line) => line.slice(line.indexOf('claude://')));
      expect(links(workDir)).toEqual([]);
      await expect(app.page.locator('.card .card-open').nth(2)).toBeEnabled();
      await app.page.locator('.card .card-menu').nth(1).click();
      await app.page.getByRole('menuitem', { name: 'Open at…' }).click();
      await app.page.getByRole('menuitem', { name: 'Usage' }).click();
      await expect.poll(() => links(workDir)).toEqual(['claude://claude.ai/settings/usage']);
      expect(listProcessesInDir(env.root).filter(isFakeClaudeMain).length).toBe(2);

      await app.close();
      app = await launchTauriApp(env);
      await expect(app.page.locator('.card')).toHaveCount(3);
      expect(await app.page.evaluate(background)).toBe('rgb(250, 249, 245)');
      await expect(app.page.locator('#cards')).not.toContainText('johndoe');

      // Another language: the page is drawn again in the settings, and the next start is in it from the first text.
      await app.page.locator('#settings-open').click();
      await app.page.getByLabel('Language').selectOption('pt');
      await expect(app.page.locator('#settings-title')).toHaveText('Configurações');
      await expect(app.page.getByLabel('Idioma')).toHaveValue('pt');
      await app.close();
      app = await launchTauriApp(env);
      expect(app.page.url()).toBe('http://tauri.localhost/renderer/index.html?lang=pt');
      await expect(app.page.locator('.card').first()).toContainText('Principal');
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
