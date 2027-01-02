// Antigravity accounts (#61) in the compiled app. The stand-in Claude plays Antigravity too, under its name and in its
// place: the launcher matches that exact file, so a real Antigravity that is open is never touched.
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test } from '@playwright/test';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, createIsolatedEnv, killFakeProcesses, launchTauriApp,
  listProcessesInDir, resolveFakeClaudeSourceExe, waitForFakeProcessesGone, writeFakeClaudeConfig,
} from './launcher.js';

test('Antigravity: a folder made by hand gets a card, and accounts open, are added, closed and removed', async () => {
  const outside = captureOutsideSnapshots();
  const env = createIsolatedEnv('app-antigravity-');
  const exe = path.join(env.localAppData, 'Programs', 'antigravity', 'Antigravity.exe');
  mkdirSync(path.dirname(exe), { recursive: true });
  copyFileSync(resolveFakeClaudeSourceExe(), exe);
  const profiles = path.join(env.userProfile, 'AntigravityProfiles');
  const folder = (name: string): string => path.join(profiles, name);
  for (const part of ['data', 'home']) mkdirSync(path.join(folder('lab'), part), { recursive: true });
  writeFakeClaudeConfig(env, { lastSeenVersion: '99.0.0', settings: { afterOpen: 'stay', provider: 'antigravity' } });
  const open = (): string[] => listProcessesInDir(env.root)
    .filter((p) => p.exe.toLowerCase() === exe.toLowerCase() && !p.commandLine.includes('--type='))
    .map((p) => p.commandLine);
  try {
    const app = await launchTauriApp(env);
    const { page } = app;
    const card = (name: string) => page.locator('.card', { has: page.locator('.label', { hasText: new RegExp(`^${name}$`) }) });
    const menu = async (name: string, item: string): Promise<void> => {
      await card(name).locator('.card-menu').click();
      await page.getByRole('menuitem', { name: item }).click();
    };
    try {
      await expect(page.getByRole('radio', { name: 'Antigravity' })).toBeChecked();
      await expect(page.locator('.card .label')).toHaveText(['Main', 'lab']);

      await card('lab').locator('.card-open').click();
      await expect.poll(open, { timeout: 20_000 }).toHaveLength(1);
      expect(open()[0]).toContain(`--user-data-dir=${path.join(folder('lab'), 'data')}`);
      await expect(card('lab').locator('.running')).toHaveText('Running', { timeout: 15_000 });
      await expect(card('Main').locator('.running')).toBeHidden();

      await page.locator('#add-account').click();
      await page.locator('#details-name').fill('School');
      await page.locator('#details-email').fill('johndoe@email.com');
      await page.keyboard.press('Enter');
      await expect(card('School')).toBeVisible();
      await expect.poll(open, { timeout: 20_000 }).toHaveLength(2);
      expect(existsSync(path.join(folder('school'), 'home'))).toBe(true);
      const saved = JSON.parse(readFileSync(env.configFile, 'utf8')) as { accounts: unknown[]; antigravity: { label: string | null }[] };
      expect(saved.antigravity.map((a) => a.label)).toEqual([null, 'lab', 'School']);
      expect(saved.accounts, 'the Claude side does not change').toHaveLength(1);

      await expect(card('lab').locator('.running')).toHaveText('Running', { timeout: 15_000 });
      await menu('lab', 'Close this account');
      await expect.poll(() => open().filter((c) => c.includes('lab')), { timeout: 20_000 }).toHaveLength(0);
      expect(open(), 'the other one stays open').toHaveLength(1);

      writeFileSync(path.join(folder('school'), 'home', 'kept-until-removed.txt'), '');
      await expect(card('School').locator('.running')).toHaveText('Running', { timeout: 15_000 });
      await menu('School', 'Remove');
      await page.locator('#dialog-confirm').click();
      await expect(card('School')).toHaveCount(0, { timeout: 20_000 });
      expect(existsSync(folder('school'))).toBe(false);
      expect(existsSync(folder('lab'))).toBe(true);

      await page.getByRole('radio', { name: 'Claude' }).click();
      await expect(page.locator('#add-account')).toHaveText('+ Add account');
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
