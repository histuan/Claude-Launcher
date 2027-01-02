// End-to-end tests for step 6 (#83): what the launcher does at startup with an interrupted sign-in. All of them run only
// in CI: recovery closes the Claude that uses the Main profile, which on a personal PC is the real one.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test } from '@playwright/test';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, closeNativeDialog, createIsolatedEnv, isDebugBuild, localDirName,
  getMainWindowInfo, isFakeClaudeMain, killFakeProcesses, launchTauriApp, listProcessesInDir, seedFakeCookies,
  spawnRawTauriApp, waitForFakeProcessesGone, waitForNativeDialog, writeFakeClaudeConfig, type IsolatedEnv,
} from './launcher.js';

type State = 'signing-in' | 'moving' | 'adopted';

async function waitUntil(predicate: () => boolean, description: string, timeoutMs = 15_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for: ${description}`);
}

function folders(env: IsolatedEnv) {
  const slot = path.join(env.localAppData, 'Claude-Data', 'claude_teste');
  const launcherDir = path.join(env.localAppData, localDirName());
  return {
    slot,
    stash: path.join(launcherDir, 'main-profile', 'claude_teste'),
    stash10x: `${slot}.launcher-stash`,
    card: path.join(env.profilesDir, 'work'),
    marker: path.join(launcherDir, 'login-pending.json'),
    marker10x: path.join(env.localAppData, 'ClaudeLauncher', 'login-pending.json'),
  };
}

function makeProfile(env: IsolatedEnv, dir: string, owner: string): void {
  seedFakeCookies(env, dir, 'signed_in', 'present');
  writeFileSync(path.join(dir, 'owner.txt'), owner);
}

function ownerOf(dir: string): string | null {
  const file = path.join(dir, 'owner.txt');
  return existsSync(file) ? readFileSync(file, 'utf8') : null;
}

function markerText(env: IsolatedEnv, version: 1 | 2, state: State): string {
  const f = folders(env);
  return JSON.stringify({
    version,
    state,
    slot: f.slot,
    stash: version === 1 ? f.stash10x : f.stash,
    stashed: true,
    mainWasRunning: false,
    account: { id: 'work', label: 'Work', profileDir: f.card, isNew: true, email: null, realName: null },
    startedAt: 1_798_300_000_000,
  });
}

function write(file: string, text: string): void {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, text);
}

function setAside(from: string, to: string): void {
  mkdirSync(path.dirname(to), { recursive: true });
  renameSync(from, to);
}

function savedCards(env: IsolatedEnv): { id: string; signedIn: boolean | null }[] {
  const config = JSON.parse(readFileSync(env.configFile, 'utf8')) as {
    accounts: { id: string; signedIn: boolean | null }[];
  };
  return config.accounts.map(({ id, signedIn }) => ({ id, signedIn }));
}

test.describe('Real Tauri app: recovery of an interrupted sign-in (Step 6)', () => {
  test.beforeEach(() => {
    test.skip(process.env.CI !== 'true', 'Recovery closes the Main Claude: only in CI, where no real one exists');
  });

  test('CI-only: interrupted while signing in: asks first, closes that Claude and puts the main profile back', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-recover-ask-');
    const f = folders(env);
    writeFakeClaudeConfig(env);
    makeProfile(env, f.slot, 'MAIN');
    setAside(f.slot, f.stash);
    makeProfile(env, f.slot, 'NEW');
    write(f.marker, markerText(env, 2, 'signing-in'));
    // Where the installed launcher keeps its marker. A debug build must not even look at it.
    if (isDebugBuild()) write(f.marker10x, markerText(env, 1, 'signing-in'));

    const claude = spawn(env.fakeClaudeExe, [], {
      env: { ...process.env, APPDATA: env.appdata, LOCALAPPDATA: env.localAppData, USERPROFILE: env.userProfile },
      stdio: 'ignore',
      detached: true,
    });
    claude.unref();
    await waitUntil(() => listProcessesInDir(env.root).some((p) => isFakeClaudeMain(p) && p.hasWindow), 'fake Claude');

    const app = spawnRawTauriApp(env);
    try {
      const question = await waitForNativeDialog(app.pid, 20_000);
      expect(question.title).toBe('A sign-in was interrupted');
      expect(question.body).toContain('Work');
      expect(ownerOf(f.stash), 'nothing moves before the answer').toBe('MAIN');
      expect(getMainWindowInfo(app.pid)?.visible ?? false, 'no launcher window yet').toBe(false);

      closeNativeDialog(question.hwnd);
      await waitUntil(() => !existsSync(f.marker), 'recovery finished', 40_000);
      expect(ownerOf(f.slot)).toBe('MAIN');
      expect(existsSync(path.dirname(f.stash))).toBe(false);
      expect(existsSync(f.card)).toBe(false);
      expect(listProcessesInDir(env.root).filter(isFakeClaudeMain)).toHaveLength(0);
      await waitUntil(() => getMainWindowInfo(app.pid)?.visible === true, 'launcher window');
      expect(savedCards(env).map((c) => c.id)).toEqual(['main']);
      if (isDebugBuild()) expect(readFileSync(f.marker10x, 'utf8')).toBe(markerText(env, 1, 'signing-in'));
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  for (const { name, version, state } of [
    { name: 'while the session was moving', version: 2, state: 'moving' },
    { name: 'after the session moved', version: 2, state: 'adopted' },
    { name: 'after the session moved, by 1.0.x', version: 1, state: 'adopted' },
  ] as const) {
    test(`CI-only: interrupted ${name}: finishes without asking and the card is there, signed in`, async () => {
      const outside = captureOutsideSnapshots();
      const env = createIsolatedEnv('app-recover-finish-');
      const f = folders(env);
      const stash = version === 1 ? f.stash10x : f.stash;
      writeFakeClaudeConfig(env);
      makeProfile(env, f.slot, 'MAIN');
      setAside(f.slot, stash);
      makeProfile(env, state === 'moving' ? f.slot : f.card, 'NEW');
      write(f.marker, markerText(env, version, state));

      const app = await launchTauriApp(env);
      try {
        await expect(app.page.locator('.card')).toHaveCount(2);
        expect(ownerOf(f.slot)).toBe('MAIN');
        expect(ownerOf(f.card)).toBe('NEW');
        expect(existsSync(stash)).toBe(false);
        expect(existsSync(f.marker)).toBe(false);
        expect(savedCards(env)[1]).toEqual({ id: 'work', signedIn: true });
      } finally {
        await app.close();
        killFakeProcesses(env.root);
        await waitForFakeProcessesGone(env.root);
        assertNothingChangedOutside(outside, env);
        env.cleanup();
      }
    });
  }

  for (const marker of ['', null]) {
    const name = marker === null ? 'no marker' : 'a damaged marker';
    test(`CI-only: a main profile set aside with ${name}: shows where it is and changes nothing`, async () => {
      const outside = captureOutsideSnapshots();
      const env = createIsolatedEnv('app-recover-unknown-');
      const f = folders(env);
      writeFakeClaudeConfig(env);
      makeProfile(env, f.slot, 'MAIN');
      setAside(f.slot, f.stash);
      makeProfile(env, f.slot, 'BLANK');
      if (marker !== null) write(f.marker, marker);

      const app = await launchTauriApp(env);
      try {
        const notice = await waitForNativeDialog(app.pid);
        expect(notice.body).toContain(f.stash);
        if (marker !== null) expect(notice.body).toContain(f.marker);
        closeNativeDialog(notice.hwnd);

        await app.page.locator('.card .card-open').nth(0).click();
        await expect(app.page.locator('#dialog')).toHaveAttribute('open', '');
        await expect(app.page.locator('#dialog-title')).toHaveText('A previous sign-in is not finished');
        expect(app.isAlive()).toBe(true);
        expect(listProcessesInDir(env.root).filter(isFakeClaudeMain)).toHaveLength(0);
        if (marker !== null) expect(readFileSync(f.marker, 'utf8')).toBe(marker);
        expect(ownerOf(f.stash)).toBe('MAIN');
        expect(ownerOf(f.slot)).toBe('BLANK');
      } finally {
        await app.close();
        killFakeProcesses(env.root);
        await waitForFakeProcessesGone(env.root);
        assertNothingChangedOutside(outside, env);
        env.cleanup();
      }
    });
  }
});
