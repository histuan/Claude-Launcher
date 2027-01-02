// A whole sign-in in the compiled app (step 7 of #83), with a stand-in Claude. Only in CI: it closes the Claude that uses
// the Main profile, which on a personal PC is the real one.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { strings } from '../src/renderer/strings.js';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, clickNativeDialogButton, createIsolatedEnv, DEV_DATA_DIR_NAME,
  isFakeClaudeMain, killFakeProcesses, launchTauriApp, listProcessesInDir, seedFakeCookies, sendMainWindowAction,
  waitForFakeProcessesGone, waitForNativeDialog, writeFakeClaudeConfig, type IsolatedEnv, type RunningApp,
} from './launcher.js';

const CONTINUE_BUTTON = 7;

function folders(env: IsolatedEnv) {
  const launcherDir = path.join(env.localAppData, DEV_DATA_DIR_NAME);
  return {
    slot: path.join(env.localAppData, 'Claude-Data', 'claude_teste'),
    stash: path.join(launcherDir, 'main-profile', 'claude_teste'),
    marker: path.join(launcherDir, 'login-pending.json'),
    card: path.join(env.profilesDir, 'work'),
  };
}

/** A signed-in profile that says whose it is. */
function makeProfile(env: IsolatedEnv, dir: string, owner: string): void {
  seedFakeCookies(env, dir, 'signed_in', 'present');
  writeFileSync(path.join(dir, 'owner.txt'), owner);
}

function ownerOf(dir: string): string | null {
  const file = path.join(dir, 'owner.txt');
  return existsSync(file) ? readFileSync(file, 'utf8') : null;
}

const claudes = (env: IsolatedEnv) => listProcessesInDir(env.root).filter(isFakeClaudeMain);
/** Windows of the Claude that uses the Main profile: its process is the one that names no folder. */
const mainWindows = (env: IsolatedEnv): number => (
  claudes(env).filter((p) => p.hasWindow && !p.commandLine.includes('--user-data-dir')).length);
/** After a sign-in the new account opens by itself. */
const cardWindows = (env: IsolatedEnv): number => (
  claudes(env).filter((p) => p.hasWindow && p.commandLine.includes('ClaudeProfiles')).length);

const logText = (env: IsolatedEnv): string => {
  const file = path.join(env.dataDir, 'sign-in-timings.log');
  return existsSync(file) ? readFileSync(file, 'utf8') : '';
};

function savedCards(env: IsolatedEnv): { id: string; signedIn: boolean | null }[] {
  const config = JSON.parse(readFileSync(env.configFile, 'utf8')) as { accounts: { id: string; signedIn: boolean | null }[] };
  return config.accounts.map(({ id, signedIn }) => ({ id, signedIn }));
}

async function openMainClaude(env: IsolatedEnv): Promise<void> {
  spawn(env.fakeClaudeExe, [], {
    env: { ...process.env, APPDATA: env.appdata, LOCALAPPDATA: env.localAppData, USERPROFILE: env.userProfile },
    stdio: 'ignore',
    detached: true,
  }).unref();
  await expect.poll(() => mainWindows(env), { timeout: 15_000 }).toBe(1);
}

/** Waiting for the person, with the keys of the blank profile already known. */
async function waitForSignInWindow(page: Page, env: IsolatedEnv): Promise<void> {
  await expect(page.locator('#signin-title')).toHaveText(strings.signIn.waiting.title, { timeout: 40_000 });
  await expect.poll(() => logText(env), { timeout: 20_000 }).toContain('account keys when the window opened');
}

async function addWork(page: Page): Promise<void> {
  await expect(page.locator('#add-account')).toHaveAttribute('aria-disabled', 'false');
  await page.locator('#add-account').click();
  await page.locator('#details-name').fill('Work');
  await page.locator('#details-email').fill('johndoe@email.com');
  await page.locator('#details-confirm').click();
}

/** As Claude does it: the account shows in config.json first, and the cookies reach the disk a moment later. */
async function signInLikeAPerson(page: Page, env: IsolatedEnv): Promise<void> {
  const { slot } = folders(env);
  seedFakeCookies(env, slot, 'signed_out', 'present');
  await expect(page.locator('#signin-title')).toHaveText(strings.signIn.saving.title, { timeout: 20_000 });
  writeFileSync(path.join(slot, 'owner.txt'), 'NEW');
  seedFakeCookies(env, slot, 'signed_in', 'present');
}

test.describe('Real Tauri app: sign-in (Step 7)', () => {
  test.describe.configure({ timeout: 150_000 });
  test.beforeEach(() => {
    test.skip(process.env.CI !== 'true', 'A sign-in closes the Main Claude: only in CI, where no real one exists');
  });

  interface World { env: IsolatedEnv; f: ReturnType<typeof folders>; start: (onSpawn?: (pid: number) => void, args?: string[]) => Promise<RunningApp> }

  /** One isolated PC with a Main profile; everything it opens is closed at the end. */
  async function inWorld(run: (world: World) => Promise<void>, accounts: string[] = []): Promise<void> {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-sign-in-');
    const f = folders(env);
    const apps: RunningApp[] = [];
    makeProfile(env, f.slot, 'MAIN');
    writeFakeClaudeConfig(env, {
      // The launcher stays open after the new account opens, so its window can be checked.
      settings: { afterOpen: 'stay' },
      accounts: [
        { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null },
        ...accounts.map((id) => ({
          id, label: 'Work', email: null, realName: null, photo: null, profileDir: path.join(env.profilesDir, id), signedIn: false,
        })),
      ],
    });
    try {
      await run({
        env, f,
        start: async (onSpawn, args) => {
          const app = await launchTauriApp(env, { onSpawn, args });
          apps.push(app);
          return app;
        },
      });
    } catch (error) {
      // Where the sign-in stopped: its log, what runs and which folders are where.
      console.log([
        logText(env),
        ...claudes(env).map((p) => `running: ${p.pid} window=${p.hasWindow} ${p.commandLine}`),
        ...[f.slot, f.stash, f.card].map((dir) => `${dir}: ${existsSync(dir) ? ownerOf(dir) ?? 'no owner' : 'missing'}`),
      ].join('\n'));
      throw error;
    } finally {
      for (const app of apps) await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  }

  /** The Main profile is back and nothing of the sign-in is left. */
  function expectMainBack({ f }: World): void {
    expect(ownerOf(f.slot)).toBe('MAIN');
    expect(existsSync(f.stash)).toBe(false);
    expect(existsSync(f.marker)).toBe(false);
  }

  test('CI-only: Add account: the card is there, signed in, and the main Claude is open again', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      await openMainClaude(env);
      const { page } = await start();
      await addWork(page);
      await waitForSignInWindow(page, env);
      expect(ownerOf(f.stash), 'the main profile waits outside Claude-Data').toBe('MAIN');
      expect(ownerOf(f.slot), 'Claude starts on a blank profile').toBeNull();

      await signInLikeAPerson(page, env);
      await expect(page.locator('.card')).toHaveCount(2, { timeout: 40_000 });
      await expect(page.locator('#signin')).not.toHaveAttribute('open', '');
      expectMainBack(world);
      expect(ownerOf(f.card)).toBe('NEW');
      expect(savedCards(env)[1]).toEqual({ id: 'work', signedIn: true });
      await expect.poll(() => mainWindows(env), { timeout: 15_000 }).toBe(1);
      await expect.poll(() => cardWindows(env), { timeout: 15_000 }).toBe(1);
      expect(logText(env), 'the log has no values').not.toContain('johndoe@email.com');
    });
  });

  test('CI-only: Sign in again keeps the old session until the new one is saved', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      makeProfile(env, f.card, 'OLD');
      const { page } = await start();
      await page.locator('.card-menu').nth(1).click();
      await page.locator('#menu button', { hasText: strings.menu.signIn }).click();
      await page.locator('#dialog-confirm').click();
      await waitForSignInWindow(page, env);
      expect(ownerOf(f.card)).toBe('OLD');

      await signInLikeAPerson(page, env);
      await expect(page.locator('#signin')).not.toHaveAttribute('open', '', { timeout: 40_000 });
      expectMainBack(world);
      expect(ownerOf(f.card)).toBe('NEW');
      expect(savedCards(env)).toHaveLength(2);
      await expect.poll(() => cardWindows(env), { timeout: 15_000 }).toBe(1);
      expect(mainWindows(env), 'the main Claude was closed before, and stays closed').toBe(0);
    }, ['work']);
  });

  test('CI-only: Cancel puts the main profile back and leaves no card', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      await openMainClaude(env);
      const { page } = await start();
      await addWork(page);
      await waitForSignInWindow(page, env);
      await page.locator('#signin-cancel').click();
      await expect(page.locator('#signin')).not.toHaveAttribute('open', '', { timeout: 30_000 });
      expectMainBack(world);
      expect(existsSync(f.card)).toBe(false);
      expect(savedCards(env)).toHaveLength(1);
      await expect.poll(() => mainWindows(env), { timeout: 15_000 }).toBe(1);
    });
  });

  test('CI-only: closing the launcher in the middle cancels first and only then quits', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      const app = await start();
      await addWork(app.page);
      await waitForSignInWindow(app.page, env);
      expect(sendMainWindowAction(app.pid, 'close')).toBe(true);
      expect(await app.waitForExit(40_000)).toBe(0);
      expectMainBack(world);
      expect(existsSync(f.card)).toBe(false);
      expect(claudes(env)).toHaveLength(0);
    });
  });

  test('CI-only: closing the launcher while the session is being saved finishes it first', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      const app = await start();
      await addWork(app.page);
      await waitForSignInWindow(app.page, env);
      seedFakeCookies(env, f.slot, 'signed_out', 'present');
      await expect(app.page.locator('#signin-title')).toHaveText(strings.signIn.saving.title, { timeout: 20_000 });
      expect(sendMainWindowAction(app.pid, 'close')).toBe(true);
      writeFileSync(path.join(f.slot, 'owner.txt'), 'NEW');
      seedFakeCookies(env, f.slot, 'signed_in', 'present');
      expect(await app.waitForExit(60_000)).toBe(0);
      expectMainBack(world);
      expect(ownerOf(f.card)).toBe('NEW');
      expect(savedCards(env)[1]).toEqual({ id: 'work', signedIn: true });
    });
  });

  test('CI-only: a Claude that shows no window is opened once more', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      mkdirSync(path.dirname(f.slot), { recursive: true });
      writeFileSync(path.join(path.dirname(f.slot), 'fake-claude.behavior'), 'mode=second_launch\n');
      const { page } = await start();
      await addWork(page);
      await waitForSignInWindow(page, env);
      expect(mainWindows(env)).toBe(1);
      expect(logText(env)).toContain('no sign-in window yet: Claude opened again');
      await page.locator('#signin-cancel').click();
      await expect(page.locator('#signin')).not.toHaveAttribute('open', '', { timeout: 30_000 });
      expectMainBack(world);
    });
  });

  test('CI-only: a launcher that stopped in the middle offers to continue, and the sign-in finishes', async () => {
    await inWorld(async (world) => {
      const { env, f, start } = world;
      const first = await start();
      await addWork(first.page);
      await waitForSignInWindow(first.page, env);
      await first.close(); // ended on the spot, like a crash
      expect(ownerOf(f.stash)).toBe('MAIN');

      let pid = 0;
      // From a shortcut, which alone opens no window: the sign-in that goes on needs one.
      const starting = start((spawned) => { pid = spawned; }, ['--open', 'main']);
      await expect.poll(() => pid).toBeGreaterThan(0);
      const question = await waitForNativeDialog(pid, 20_000);
      expect(question.title).toBe('A sign-in was interrupted');
      clickNativeDialogButton(question.hwnd, CONTINUE_BUTTON);
      const { page } = await starting;
      await expect(page.locator('#signin-title')).toHaveText(strings.signIn.waiting.title, { timeout: 40_000 });

      await signInLikeAPerson(page, env);
      await expect(page.locator('.card')).toHaveCount(2, { timeout: 40_000 });
      expectMainBack(world);
      expect(ownerOf(f.card)).toBe('NEW');
    });
  });
});
