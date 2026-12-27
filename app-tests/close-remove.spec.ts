// End-to-end tests for Step 5a (#83): Close this account, Remove and Close and remove in the real Tauri app.
// Safety rule: never clicks or asserts Main on a developer PC (real Claude Desktop may be open); Main runs only in CI.
import { spawn } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import type { LauncherApi } from '../src/core/api.js';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, createIsolatedEnv, isFakeClaudeMain,
  killFakeProcesses, launchTauriApp, listProcessesInDir, lockFileExclusively,
  seedFakeCookies, waitForFakeProcessesGone, writeFakeClaudeConfig, type FakeProcessInfo, type IsolatedEnv,
} from './launcher.js';

// Valid 1x1 square PNG matching store.rs photo validation (width == height <= 1024).
const SQUARE_PNG_BASE64 = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';

interface ExtraAccount {
  id: string;
  label: string;
  profileDir: string;
  email?: string | null;
  photo?: string | null;
}

function setupAccountsConfig(env: IsolatedEnv, extras: ExtraAccount[]): void {
  writeFakeClaudeConfig(env, {
    accounts: [
      { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null },
      ...extras.map((a) => ({
        id: a.id,
        label: a.label,
        email: a.email ?? null,
        realName: null,
        photo: a.photo ?? null,
        profileDir: a.profileDir,
        signedIn: true,
      })),
    ],
  });
}

function seedCardPhoto(env: IsolatedEnv, id: string): string {
  mkdirSync(env.photosDir, { recursive: true });
  const file = path.join(env.photosDir, `${id}.png`);
  writeFileSync(file, Buffer.from(SQUARE_PNG_BASE64, 'base64'));
  return file;
}

function spawnFakeDirect(exe: string, args: string[], env: IsolatedEnv): number {
  const child = spawn(exe, args, {
    env: {
      ...process.env,
      APPDATA: env.appdata,
      LOCALAPPDATA: env.localAppData,
      USERPROFILE: env.userProfile,
    },
    stdio: 'ignore',
    detached: true,
  });
  if (!child.pid) throw new Error(`Failed to spawn ${exe}`);
  child.unref();
  return child.pid;
}

function isMcpGrandchild(proc: FakeProcessInfo): boolean {
  return path.basename(proc.exe).toLowerCase() === 'fake-mcp-server.exe';
}

function splitCmdArgs(commandLine: string): string[] {
  const args: string[] = [];
  let current = '';
  let quoted = false;
  let started = false;
  for (const ch of commandLine) {
    if (ch === '"') { quoted = !quoted; started = true; continue; }
    if (!quoted && /\s/.test(ch)) {
      if (started) {
        args.push(current);
        current = '';
        started = false;
      }
      continue;
    }
    current += ch;
    started = true;
  }
  if (started) args.push(current);
  return args;
}

function argMatchesPath(commandLine: string, prefix: string, expectedPath: string): boolean {
  const target = expectedPath.replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase();
  return splitCmdArgs(commandLine).some((arg) => {
    if (!arg.toLowerCase().startsWith(prefix)) return false;
    const value = arg.slice(prefix.length).replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase();
    return value === target;
  });
}

function procsForProfile(procs: FakeProcessInfo[], profileDir: string): {
  mains: FakeProcessInfo[];
  renderers: FakeProcessInfo[];
  mcps: FakeProcessInfo[];
} {
  const lockFile = path.join(profileDir, 'mcp-lock.dat');
  return {
    mains: procs.filter((p) => isFakeClaudeMain(p) && argMatchesPath(p.commandLine, '--user-data-dir=', profileDir)),
    renderers: procs.filter(
      (p) => p.commandLine.includes('--type=') && argMatchesPath(p.commandLine, '--user-data-dir=', profileDir),
    ),
    mcps: procs.filter((p) => isMcpGrandchild(p) && argMatchesPath(p.commandLine, '--lock-file=', lockFile)),
  };
}

function isMainProfileProcess(proc: FakeProcessInfo): boolean {
  return isFakeClaudeMain(proc) && !proc.commandLine.toLowerCase().includes('--user-data-dir=');
}

async function waitUntil(predicate: () => boolean, description: string, timeoutMs = 12_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for: ${description}`);
}

function trackPageErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  return errors;
}

function readTimingsLog(env: IsolatedEnv): string {
  const file = path.join(env.dataDir, 'sign-in-timings.log');
  return existsSync(file) ? readFileSync(file, 'utf8') : '';
}

test.describe('Real Tauri app: Close this account and Remove (Step 5a)', () => {
  test('closing work closes its main, renderer and MCP grandchild while work2 stays alive', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-close-work2-');
    const workDir = path.join(env.profilesDir, 'work');
    const work2Dir = path.join(env.profilesDir, 'work2');
    seedFakeCookies(env, workDir, 'signed_in', 'present');
    setupAccountsConfig(env, [
      { id: 'work', label: 'Secret Work Label', email: 'work.secret@example.com', profileDir: workDir },
      { id: 'work2', label: 'Work Two', profileDir: work2Dir },
    ]);

    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);
    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${work2Dir}`], env);

    await waitUntil(() => {
      const all = listProcessesInDir(env.root);
      const w1 = procsForProfile(all, workDir);
      const w2 = procsForProfile(all, work2Dir);
      return w1.mains.length === 1 && w1.renderers.length === 1 && w1.mcps.length === 1
        && w2.mains.length === 1 && w2.renderers.length === 1 && w2.mcps.length === 1
        && existsSync(path.join(workDir, 'mcp-lock.dat'))
        && existsSync(path.join(work2Dir, 'mcp-lock.dat'));
    }, 'work and work2 main + renderer + MCP grandchild processes running');

    const beforeWork2 = procsForProfile(listProcessesInDir(env.root), work2Dir);
    const work2PidsBefore = [
      beforeWork2.mains[0]!.pid,
      beforeWork2.renderers[0]!.pid,
      beforeWork2.mcps[0]!.pid,
    ];

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      const workStatus = app.page.locator('.card').nth(1).locator('.running');
      const work2Status = app.page.locator('.card').nth(2).locator('.running');
      await expect(workStatus).toHaveText('Running', { timeout: 10_000 });
      await expect(work2Status).toHaveText('Running', { timeout: 10_000 });

      // Open Work's ⋯ menu and click "Close this account".
      await app.page.locator('.card').nth(1).locator('.card-menu').click();
      await app.page.locator('#menu button[role="menuitem"]', { hasText: 'Close this account' }).click();

      await expect(workStatus).toBeHidden({ timeout: 12_000 });
      await expect(work2Status).toHaveText('Running');

      // Work's main, renderer AND MCP grandchild must all be gone.
      const after = listProcessesInDir(env.root);
      const afterWork = procsForProfile(after, workDir);
      expect(afterWork.mains).toHaveLength(0);
      expect(afterWork.renderers).toHaveLength(0);
      expect(afterWork.mcps).toHaveLength(0);

      // The file previously locked by work's MCP grandchild can now be deleted immediately.
      unlinkSync(path.join(workDir, 'mcp-lock.dat'));

      // Work2's entire tree (same PIDs!) must still be alive.
      const afterWork2 = procsForProfile(after, work2Dir);
      expect(afterWork2.mains.map((p) => p.pid)).toEqual([work2PidsBefore[0]]);
      expect(afterWork2.renderers.map((p) => p.pid)).toEqual([work2PidsBefore[1]]);
      expect(afterWork2.mcps.map((p) => p.pid)).toEqual([work2PidsBefore[2]]);

      // Timings log records card id, outcome and duration without paths, command lines or names.
      await waitUntil(() => readTimingsLog(env).includes('close account work: ok:'), 'close log line flushed');
      const log = readTimingsLog(env);
      expect(log).toMatch(/close account work: ok: \d+ ms/);
      for (const forbidden of ['Secret Work Label', 'work.secret@example.com', workDir, '--user-data-dir', 'fake-mcp-server']) {
        expect(log).not.toContain(forbidden);
      }
      expect(errors).toEqual([]);
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('closing an account leaves alone a program with its own window that was opened from Claude', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-close-browser-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);

    // A windowed program outside Claude's folder, started by the stand-in Claude itself (its child process).
    const browserExe = path.join(env.root, 'Browser', 'fake-browser.exe');
    mkdirSync(path.dirname(browserExe), { recursive: true });
    copyFileSync(env.fakeClaudeExe, browserExe);
    mkdirSync(workDir, { recursive: true });
    writeFileSync(path.join(workDir, 'fake-claude.behavior'), `mode=normal\nopen=${browserExe}\n`, 'utf8');
    const browserProcs = (): FakeProcessInfo[] => listProcessesInDir(env.root)
      .filter((p) => path.basename(p.exe).toLowerCase() === 'fake-browser.exe');

    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);
    await waitUntil(() => {
      const w = procsForProfile(listProcessesInDir(env.root), workDir);
      const b = browserProcs();
      return w.mains.length === 1 && w.mcps.length === 1 && b.length === 2 && b.some((p) => p.hasWindow);
    }, 'work, its MCP grandchild and the program it opened are running');
    const browserPids = browserProcs().map((p) => p.pid).sort();

    const app = await launchTauriApp(env);
    try {
      const res = await app.page.evaluate(
        () => (window as unknown as { launcher: LauncherApi }).launcher.closeAccount('work'),
      );
      expect(res.error).toBeNull();
      const after = procsForProfile(listProcessesInDir(env.root), workDir);
      expect(after.mains).toHaveLength(0);
      expect(after.renderers).toHaveLength(0);
      expect(after.mcps).toHaveLength(0);
      expect(browserProcs().map((p) => p.pid).sort()).toEqual(browserPids);
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('remove refuses a running account without closeFirst and destructive dialog focuses Cancel', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-remove-running-');
    const workDir = path.join(env.profilesDir, 'work');
    const photoFile = seedCardPhoto(env, 'work');
    setupAccountsConfig(env, [
      { id: 'work', label: 'Work', profileDir: workDir, photo: 'work.png' },
    ]);

    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);
    await waitUntil(() => {
      const w = procsForProfile(listProcessesInDir(env.root), workDir);
      return w.mains.length === 1 && w.mcps.length === 1;
    }, 'work running with grandchild');

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card').nth(1).locator('.running')).toHaveText('Running', { timeout: 10_000 });

      // Direct remove without closeFirst must refuse with 'running' and touch nothing.
      const res = await app.page.evaluate(
        () => (window as unknown as { launcher: LauncherApi }).launcher.removeAccount('work', false),
      );
      expect(res.error).toBe('running');
      expect(res.state.accounts.map((a) => a.id)).toEqual(['main', 'work']);
      expect(existsSync(workDir)).toBe(true);
      expect(existsSync(photoFile)).toBe(true);
      expect(procsForProfile(listProcessesInDir(env.root), workDir).mains).toHaveLength(1);

      // In the UI, Remove on a running card opens on Cancel so Enter does not delete it.
      await app.page.locator('.card').nth(1).locator('.card-menu').click();
      await app.page.locator('#menu button[role="menuitem"]', { hasText: 'Remove' }).click();
      await expect(app.page.locator('#dialog')).toHaveAttribute('open', '');
      await expect(app.page.locator('#dialog-confirm')).toHaveText('Close and remove');
      await expect(app.page.locator('#dialog-cancel')).toBeFocused();
      await app.page.keyboard.press('Enter');
      await expect(app.page.locator('#dialog')).not.toHaveAttribute('open', '');

      await expect(app.page.locator('.card')).toHaveCount(2);
      expect(existsSync(workDir)).toBe(true);
      expect(existsSync(photoFile)).toBe(true);

      await waitUntil(() => readTimingsLog(env).includes('remove account work: running:'), 'remove running log');
      expect(errors).toEqual([]);
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('Close and remove closes the account tree including grandchild, deletes folder, photo and card while keeping home alive', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-close-and-remove-');
    const workDir = path.join(env.profilesDir, 'work');
    const homeDir = path.join(env.profilesDir, 'home');
    const photoFile = seedCardPhoto(env, 'work');
    mkdirSync(workDir, { recursive: true });
    // Include a read-only file inside the profile to verify attribute clearing end-to-end.
    const roFile = path.join(workDir, 'readonly-state.txt');
    writeFileSync(roFile, 'readonly', 'utf8');
    chmodSync(roFile, 0o444);

    setupAccountsConfig(env, [
      { id: 'work', label: 'Secret Work', email: 'work.remove@example.com', profileDir: workDir, photo: 'work.png' },
      { id: 'home', label: 'Home', profileDir: homeDir },
    ]);

    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);
    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${homeDir}`], env);

    await waitUntil(() => {
      const all = listProcessesInDir(env.root);
      const w = procsForProfile(all, workDir);
      const h = procsForProfile(all, homeDir);
      return w.mains.length === 1 && w.renderers.length === 1 && w.mcps.length === 1
        && h.mains.length === 1 && h.renderers.length === 1 && h.mcps.length === 1
        && existsSync(path.join(workDir, 'mcp-lock.dat'));
    }, 'work and home trees running');

    const homeBefore = procsForProfile(listProcessesInDir(env.root), homeDir);
    const homePidsBefore = [homeBefore.mains[0]!.pid, homeBefore.renderers[0]!.pid, homeBefore.mcps[0]!.pid];

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(3);
      await expect(app.page.locator('.card').nth(1).locator('.running')).toHaveText('Running', { timeout: 10_000 });
      await expect(app.page.locator('.card').nth(2).locator('.running')).toHaveText('Running', { timeout: 10_000 });

      await app.page.locator('.card').nth(1).locator('.card-menu').click();
      await app.page.locator('#menu button[role="menuitem"]', { hasText: 'Remove' }).click();
      await expect(app.page.locator('#dialog')).toHaveAttribute('open', '');
      await expect(app.page.locator('#dialog-confirm')).toHaveText('Close and remove');
      await app.page.locator('#dialog-confirm').click();

      // Work card disappears, Home stays.
      await expect(app.page.locator('.card')).toHaveCount(2, { timeout: 12_000 });
      await expect(app.page.locator('.card').nth(1).locator('.label')).toHaveText('Home');
      await expect(app.page.locator('.card').nth(1).locator('.running')).toHaveText('Running');

      // Folder, photo and config entry for work are all gone.
      expect(existsSync(workDir)).toBe(false);
      expect(existsSync(photoFile)).toBe(false);
      const savedCfg = JSON.parse(readFileSync(env.configFile, 'utf8')) as { accounts: Array<{ id: string }> };
      expect(savedCfg.accounts.map((a) => a.id)).toEqual(['main', 'home']);

      // Work processes are gone; Home processes keep the exact same PIDs.
      const after = listProcessesInDir(env.root);
      const afterWork = procsForProfile(after, workDir);
      expect(afterWork.mains).toHaveLength(0);
      expect(afterWork.renderers).toHaveLength(0);
      expect(afterWork.mcps).toHaveLength(0);

      const afterHome = procsForProfile(after, homeDir);
      expect(afterHome.mains.map((p) => p.pid)).toEqual([homePidsBefore[0]]);
      expect(afterHome.renderers.map((p) => p.pid)).toEqual([homePidsBefore[1]]);
      expect(afterHome.mcps.map((p) => p.pid)).toEqual([homePidsBefore[2]]);

      await waitUntil(() => readTimingsLog(env).includes('remove account work: ok:'), 'remove ok log');
      const log = readTimingsLog(env);
      expect(log).toMatch(/remove account work: ok: \d+ ms/);
      for (const forbidden of ['Secret Work', 'work.remove@example.com', workDir, '--user-data-dir', 'fake-mcp-server']) {
        expect(log).not.toContain(forbidden);
      }
      expect(errors).toEqual([]);
    } finally {
      if (existsSync(roFile)) {
        try { chmodSync(roFile, 0o666); } catch { /* best effort */ }
      }
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('removing a folder with a file locked by another program shows folder error and keeps card and photo', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-remove-locked-');
    const workDir = path.join(env.profilesDir, 'work');
    const photoFile = seedCardPhoto(env, 'work');
    mkdirSync(workDir, { recursive: true });
    const lockedFile = path.join(workDir, 'held-by-other.dat');
    writeFileSync(lockedFile, 'locked', 'utf8');

    setupAccountsConfig(env, [
      { id: 'work', label: 'Work', profileDir: workDir, photo: 'work.png' },
    ]);

    const lock = await lockFileExclusively(lockedFile);
    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(2);
      await app.page.locator('.card').nth(1).locator('.card-menu').click();
      await app.page.locator('#menu button[role="menuitem"]', { hasText: 'Remove' }).click();
      await expect(app.page.locator('#dialog')).toHaveAttribute('open', '');
      await expect(app.page.locator('#dialog-confirm')).toHaveText('Remove');
      await app.page.locator('#dialog-confirm').click();

      // Folder error dialog appears; card and photo remain untouched.
      await expect(app.page.locator('#dialog-title')).toHaveText('Could not change the profile folder', { timeout: 10_000 });
      await app.page.locator('#dialog-confirm').click();
      await expect(app.page.locator('#dialog')).not.toHaveAttribute('open', '');

      await expect(app.page.locator('.card')).toHaveCount(2);
      expect(existsSync(workDir)).toBe(true);
      expect(existsSync(photoFile)).toBe(true);
      const savedCfg = JSON.parse(readFileSync(env.configFile, 'utf8')) as { accounts: Array<{ id: string }> };
      expect(savedCfg.accounts.map((a) => a.id)).toEqual(['main', 'work']);

      await waitUntil(() => readTimingsLog(env).includes('remove account work: folder:'), 'remove folder log');
      expect(errors).toEqual([]);
    } finally {
      await lock.release();
      await app.close();
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('window remains responsive while closing and while close-and-remove runs on a locked folder', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-close-responsive-');
    const workDir = path.join(env.profilesDir, 'work');
    mkdirSync(workDir, { recursive: true });
    const lockedFile = path.join(workDir, 'keep-busy.dat');
    writeFileSync(lockedFile, 'busy', 'utf8');

    setupAccountsConfig(env, [
      { id: 'work', label: 'Work', profileDir: workDir },
    ]);

    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);
    await waitUntil(() => {
      const w = procsForProfile(listProcessesInDir(env.root), workDir);
      return w.mains.length === 1 && w.mcps.length === 1;
    }, 'work running for standalone close responsiveness check');

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    let lock: { release(): Promise<void> } | null = null;
    try {
      // Part 1: standalone closeAccount runs asynchronously without blocking UI frames or getState.
      const closeProbe = await app.page.evaluate(async () => {
        const api = (window as unknown as { launcher: LauncherApi }).launcher;
        let frames = 0;
        let running = true;
        const tick = () => {
          frames += 1;
          if (running) requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
        const closePromise = api.closeAccount('work');
        const statePromise = api.getState();
        const [closeRes, st] = await Promise.all([closePromise, statePromise]);
        running = false;
        return { error: closeRes.error, accountsCount: st.accounts.length, frames };
      });
      expect(closeProbe.error).toBeNull();
      expect(closeProbe.accountsCount).toBe(2);
      expect(procsForProfile(listProcessesInDir(env.root), workDir).mains).toHaveLength(0);
      expect(procsForProfile(listProcessesInDir(env.root), workDir).mcps).toHaveLength(0);

      // Part 2: start work again + hold external file lock so Close and remove genuinely stays
      // in-flight for ~900 ms (close tree + 3 folder delete retries) while we interact with the UI.
      spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);
      await waitUntil(() => {
        const w = procsForProfile(listProcessesInDir(env.root), workDir);
        return w.mains.length === 1 && w.mcps.length === 1;
      }, 'work running for close-and-remove responsiveness check');

      lock = await lockFileExclusively(lockedFile);

      // Start close-and-remove in background inside page without awaiting it yet.
      await app.page.evaluate(() => {
        const w = window as unknown as {
          launcher: LauncherApi;
          __busyOp?: { settled: boolean; frames: number; error: string | null; promise: Promise<void> };
        };
        const state = { settled: false, frames: 0, error: null as string | null, promise: Promise.resolve() };
        const tick = () => {
          state.frames += 1;
          if (!state.settled) requestAnimationFrame(tick);
        };
        requestAnimationFrame(tick);
        state.promise = w.launcher.removeAccount('work', true).then((res) => {
          state.error = res.error;
          state.settled = true;
        });
        w.__busyOp = state;
      });

      // While removeAccount is still running on the background worker, the window must accept
      // IPC calls and real DOM editing (click greeting name -> type -> Escape).
      const responsiveWhileBusy = await app.page.evaluate(async () => {
        const w = window as unknown as {
          launcher: LauncherApi;
          __busyOp: { settled: boolean; frames: number; error: string | null };
        };
        const st = await w.launcher.getState();
        return { settledAfterGetState: w.__busyOp.settled, hasMain: st.accounts.some((a) => a.id === 'main') };
      });
      expect(responsiveWhileBusy.hasMain).toBe(true);
      expect(responsiveWhileBusy.settledAfterGetState).toBe(false);

      await app.page.locator('#name-wrap .name').click();
      const nameInput = app.page.locator('#name-wrap input.name-input');
      await expect(nameInput).toBeVisible();
      await nameInput.fill('Responsive');
      await nameInput.press('Escape');
      await expect(app.page.locator('#name-wrap .name')).toBeVisible();

      // Now await completion of the background removeAccount call.
      const finalProbe = await app.page.evaluate(async () => {
        const w = window as unknown as {
          __busyOp: { settled: boolean; frames: number; error: string | null; promise: Promise<void> };
        };
        await w.__busyOp.promise;
        return { error: w.__busyOp.error, frames: w.__busyOp.frames };
      });
      expect(finalProbe.error).toBe('folder');
      expect(finalProbe.frames).toBeGreaterThanOrEqual(3);

      // Work's fake Claude tree was still closed cleanly before the locked-folder delete failed.
      const after = procsForProfile(listProcessesInDir(env.root), workDir);
      expect(after.mains).toHaveLength(0);
      expect(after.mcps).toHaveLength(0);
      expect(errors).toEqual([]);
    } finally {
      if (lock) await lock.release();
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('CI-only: closing Main ends only Main and its grandchild while Work stays alive', async () => {
    test.skip(process.env.CI !== 'true', 'Main account scenarios run only in CI where no real Claude exists');
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-ci-close-main-');
    const workDir = path.join(env.profilesDir, 'work');
    const mainDefaultDir = path.join(env.localAppData, 'Claude-Data', 'claude_teste');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);

    spawnFakeDirect(env.fakeClaudeExe, [], env);
    spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir}`], env);

    await waitUntil(() => {
      const all = listProcessesInDir(env.root);
      const mainMains = all.filter(isMainProfileProcess);
      const mainMcps = all.filter((p) => isMcpGrandchild(p) && p.commandLine.toLowerCase().includes(mainDefaultDir.toLowerCase()));
      const work = procsForProfile(all, workDir);
      return mainMains.length === 1 && mainMcps.length === 1
        && work.mains.length === 1 && work.renderers.length === 1 && work.mcps.length === 1;
    }, 'CI Main and Work trees running');

    const workBefore = procsForProfile(listProcessesInDir(env.root), workDir);
    const workPidsBefore = [workBefore.mains[0]!.pid, workBefore.renderers[0]!.pid, workBefore.mcps[0]!.pid];

    const app = await launchTauriApp(env);
    try {
      const mainStatus = app.page.locator('.card').nth(0).locator('.running');
      const workStatus = app.page.locator('.card').nth(1).locator('.running');
      await expect(mainStatus).toHaveText('Running', { timeout: 10_000 });
      await expect(workStatus).toHaveText('Running', { timeout: 10_000 });

      await app.page.locator('.card').nth(0).locator('.card-menu').click();
      await app.page.locator('#menu button[role="menuitem"]', { hasText: 'Close this account' }).click();

      await expect(mainStatus).toBeHidden({ timeout: 12_000 });
      await expect(workStatus).toHaveText('Running');

      const after = listProcessesInDir(env.root);
      expect(after.filter(isMainProfileProcess)).toHaveLength(0);
      expect(after.filter((p) => isMcpGrandchild(p) && p.commandLine.toLowerCase().includes(mainDefaultDir.toLowerCase()))).toHaveLength(0);

      const workAfter = procsForProfile(after, workDir);
      expect(workAfter.mains.map((p) => p.pid)).toEqual([workPidsBefore[0]]);
      expect(workAfter.renderers.map((p) => p.pid)).toEqual([workPidsBefore[1]]);
      expect(workAfter.mcps.map((p) => p.pid)).toEqual([workPidsBefore[2]]);
    } finally {
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
