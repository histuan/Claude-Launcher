// End-to-end tests of Claude launch, window waiting, process detection and profile guards using the fake Claude binary.
// Safety rule: never clicks or asserts Main on a developer PC (real Claude Desktop may be open); Main runs only in CI.
import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import type { LauncherApi } from '../src/core/api.js';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, createIsolatedEnv, killPidTree,
  launchTauriApp, listProcessesInDir, readRecordedFakePid, waitForFakeProcessesGone, writeFakeClaudeConfig,
  type IsolatedEnv,
} from './launcher.js';

interface ExtraAccount {
  id: string;
  label: string;
  profileDir: string;
}

function setupAccountsConfig(env: IsolatedEnv, extras: ExtraAccount[]): void {
  writeFakeClaudeConfig(env, {
    accounts: [
      { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null },
      ...extras.map((a) => ({
        id: a.id,
        label: a.label,
        email: null,
        realName: null,
        photo: null,
        profileDir: a.profileDir,
        signedIn: true,
      })),
    ],
  });
}

function writeBehavior(profileDir: string, content: string): void {
  mkdirSync(profileDir, { recursive: true });
  writeFileSync(path.join(profileDir, 'fake-claude.behavior'), content, 'utf8');
}

function readLaunchLog(profileDir: string): string[] {
  const file = path.join(profileDir, 'fake-claude-launches.log');
  if (!existsSync(file)) return [];
  return readFileSync(file, 'utf8')
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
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

async function waitUntil(predicate: () => boolean, description: string, timeoutMs = 10_000): Promise<void> {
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

function killTrackedAndProfilePids(pids: Set<number>, profileDirs: string[]): void {
  for (const dir of profileDirs) {
    const pid = readRecordedFakePid(dir);
    if (pid !== null) pids.add(pid);
  }
  for (const pid of pids) {
    killPidTree(pid);
  }
}

test.describe('Real Tauri app: Claude launch, window detection and running accounts (fake Claude)', () => {
  test('safety helper refuses to start without claudeApp pointing to fake Claude in temp', async () => {
    const env = createIsolatedEnv('app-guard-');
    try {
      // Missing config.json
      await expect(launchTauriApp(env)).rejects.toThrow(/Safety guard refused/);

      // Config pointing outside temp root
      mkdirSync(env.dataDir, { recursive: true });
      writeFileSync(
        env.configFile,
        JSON.stringify({
          version: 1,
          accounts: [{ id: 'main', label: null, profileDir: null }],
          claudeApp: { exe: 'C:\\Program Files\\WindowsApps\\Claude_5.1231.0.0_x64__pzs8sxrjxfjjc\\app\\Claude.exe', family: null },
        }),
        'utf8',
      );
      await expect(launchTauriApp(env)).rejects.toThrow(/Safety guard refused/);
    } finally {
      env.cleanup();
    }
  });

  test('opening an extra account launches fake Claude with its profile, visible window and launcher exits 0', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-normal-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);

    const openedPids = new Set<number>();
    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(2);
      await app.page.locator('.card .card-open').nth(1).click();

      const exitCode = await app.waitForExit(15_000);
      expect(exitCode).toBe(0);

      const procs = listProcessesInDir(env.root);
      const mains = procs.filter((p) => !p.commandLine.includes('--type='));
      const children = procs.filter((p) => p.commandLine.includes('--type='));
      expect(mains).toHaveLength(1);
      expect(mains[0]!.hasWindow).toBe(true);
      expect(mains[0]!.commandLine.toLowerCase()).toContain(`--user-data-dir=${workDir.toLowerCase()}`);
      expect(children.length).toBeGreaterThanOrEqual(1);
      openedPids.add(mains[0]!.pid);

      // Profile config.json created with the fixture key names.
      const profileCfg = JSON.parse(readFileSync(path.join(workDir, 'config.json'), 'utf8')) as Record<string, unknown>;
      for (const key of ['first_launch_at', 'locale', 'updaterLastSeenVersion', 'version_first_launch', 'windowSizeWasSignedIn']) {
        expect(key in profileCfg, `expected key ${key} in profile config.json`).toBe(true);
      }
      expect(errors).toEqual([]);
    } finally {
      await app.close();
      killTrackedAndProfilePids(openedPids, [workDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('slow window: waits for the window to appear before closing with code 0', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-slow-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);
    writeBehavior(workDir, 'mode=slow\ndelay_ms=1200\n');

    const openedPids = new Set<number>();
    const app = await launchTauriApp(env);
    try {
      const t0 = Date.now();
      await app.page.locator('.card .card-open').nth(1).click();
      const exitCode = await app.waitForExit(15_000);
      const elapsed = Date.now() - t0;

      expect(exitCode).toBe(0);
      expect(elapsed).toBeGreaterThanOrEqual(1_000);
      const mains = listProcessesInDir(env.root).filter((p) => !p.commandLine.includes('--type='));
      expect(mains).toHaveLength(1);
      expect(mains[0]!.hasWindow).toBe(true);
      openedPids.add(mains[0]!.pid);

      const log = readLaunchLog(workDir);
      expect(log.filter((l) => l.startsWith('start '))).toHaveLength(1);
      expect(log).toContain('shown slow');
      expect(log.filter((l) => l.startsWith('relaunch '))).toHaveLength(0);
    } finally {
      await app.close();
      killTrackedAndProfilePids(openedPids, [workDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('window only on second launch: relaunches at ~3 s, activates single instance and exits 0', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-second-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);
    writeBehavior(workDir, 'mode=second_launch\n');

    const openedPids = new Set<number>();
    const app = await launchTauriApp(env);
    try {
      const t0 = Date.now();
      await app.page.locator('.card .card-open').nth(1).click();
      const exitCode = await app.waitForExit(15_000);
      const elapsed = Date.now() - t0;

      expect(exitCode).toBe(0);
      expect(elapsed).toBeGreaterThanOrEqual(2_800);
      const mains = listProcessesInDir(env.root).filter((p) => !p.commandLine.includes('--type='));
      expect(mains).toHaveLength(1);
      expect(mains[0]!.hasWindow).toBe(true);
      openedPids.add(mains[0]!.pid);

      const log = readLaunchLog(workDir);
      expect(log.filter((l) => l.startsWith('start '))).toHaveLength(1);
      expect(log.filter((l) => l.startsWith('relaunch '))).toHaveLength(1);
      expect(log).toContain('activated');
      expect(log).toContain('shown activated');
    } finally {
      await app.close();
      killTrackedAndProfilePids(openedPids, [workDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('never opens a window: shows noWindow dialog and keeps launcher open', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-nowin-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);
    writeBehavior(workDir, 'mode=never_window\n');

    const openedPids = new Set<number>();
    const app = await launchTauriApp(env);
    try {
      await app.page.locator('.card .card-open').nth(1).click();
      await expect(app.page.locator('#dialog')).toHaveAttribute('open', '', { timeout: 15_000 });
      await expect(app.page.locator('#dialog-title')).toHaveText('Claude is starting in the background');
      expect(app.isAlive()).toBe(true);

      const log = readLaunchLog(workDir);
      expect(log.filter((l) => l.startsWith('start '))).toHaveLength(1);
      expect(log.filter((l) => l.startsWith('relaunch '))).toHaveLength(1);

      const mains = listProcessesInDir(env.root).filter((p) => !p.commandLine.includes('--type='));
      for (const m of mains) openedPids.add(m.pid);
    } finally {
      await app.close();
      killTrackedAndProfilePids(openedPids, [workDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('failing executables: invalid binary shows launchFailed; exit_error binary keeps launcher open cleanly', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-open-fail-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);
    // Case 1: fake Claude exits immediately with error code 1 -> noWindow, launcher stays open, no leftover processes.
    writeBehavior(workDir, 'mode=exit_error\n');

    const app1 = await launchTauriApp(env);
    try {
      await app1.page.locator('.card .card-open').nth(1).click();
      await expect(app1.page.locator('#dialog')).toHaveAttribute('open', '', { timeout: 15_000 });
      await expect(app1.page.locator('#dialog-title')).toHaveText('Claude is starting in the background');
      expect(app1.isAlive()).toBe(true);
      await app1.page.locator('#dialog-confirm').click();
      await expect(app1.page.locator('#dialog')).not.toHaveAttribute('open', '');

      const log = readLaunchLog(workDir);
      expect(log.filter((l) => l.startsWith('exit_error '))).toHaveLength(2);
      expect(listProcessesInDir(env.root)).toEqual([]);

      // Case 2: replace fake Claude with an invalid non-PE file -> spawn fails immediately with launchFailed.
      writeFileSync(env.fakeClaudeExe, 'not a valid PE executable', 'utf8');
      await app1.page.locator('.card .card-open').nth(1).click();
      await expect(app1.page.locator('#dialog')).toHaveAttribute('open', '', { timeout: 10_000 });
      await expect(app1.page.locator('#dialog-title')).toHaveText('Could not open Claude');
      expect(app1.isAlive()).toBe(true);
    } finally {
      await app1.close();
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('running indicator tracks two extra accounts (mixed case and space in path) and clears when closed', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-running-');
    const workDir = path.join(env.profilesDir, 'work');
    const spaceDir = path.join(env.profilesDir, 'my side');
    setupAccountsConfig(env, [
      { id: 'work', label: 'Work', profileDir: workDir },
      { id: 'my-side', label: 'My Side', profileDir: spaceDir },
    ]);

    const pids = new Set<number>();
    // Launch Work with uppercased path and trailing slash, and My Side with a space in the folder name.
    const workPid = spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${workDir.toUpperCase()}\\`], env);
    pids.add(workPid);
    const spacePid = spawnFakeDirect(env.fakeClaudeExe, [`--user-data-dir=${spaceDir}`], env);
    pids.add(spacePid);

    await waitUntil(() => {
      const mains = listProcessesInDir(env.root).filter((p) => !p.commandLine.includes('--type='));
      return mains.length === 2 && mains.every((p) => p.hasWindow);
    }, 'both fake Claude instances running with visible windows');

    const app = await launchTauriApp(env);
    try {
      const workStatus = app.page.locator('.card').nth(1).locator('.running');
      const spaceStatus = app.page.locator('.card').nth(2).locator('.running');

      await expect(workStatus).toBeVisible({ timeout: 10_000 });
      await expect(workStatus).toHaveText('Running');
      await expect(spaceStatus).toBeVisible({ timeout: 10_000 });
      await expect(spaceStatus).toHaveText('Running');

      // Close Work only: Work clears while My Side stays Running.
      killPidTree(workPid);
      pids.delete(workPid);
      await expect(workStatus).toBeHidden({ timeout: 10_000 });
      await expect(spaceStatus).toBeVisible();
      await expect(spaceStatus).toHaveText('Running');

      // Close My Side: My Side also clears.
      killPidTree(spacePid);
      pids.delete(spacePid);
      await expect(spaceStatus).toBeHidden({ timeout: 10_000 });
    } finally {
      await app.close();
      killTrackedAndProfilePids(pids, [workDir, spaceDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('ignores --type= children and another claude.exe outside WindowsApps', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-ignore-');
    const workDir = path.join(env.profilesDir, 'work');
    const otherDir = path.join(env.profilesDir, 'other');
    setupAccountsConfig(env, [
      { id: 'work', label: 'Work', profileDir: workDir },
      { id: 'other', label: 'Other', profileDir: otherDir },
    ]);

    const cliDir = path.join(env.root, 'claude-code', '2.1.0');
    mkdirSync(cliDir, { recursive: true });
    const cliExe = path.join(cliDir, 'claude.exe');
    copyFileSync(env.fakeClaudeExe, cliExe);

    const pids = new Set<number>();
    // Standalone --type=renderer child with workDir must NOT count as running.
    pids.add(spawnFakeDirect(env.fakeClaudeExe, ['--type=renderer', `--user-data-dir=${workDir}`], env));
    // A claude.exe outside WindowsApps (like Claude Code CLI) with otherDir must NOT count as running.
    pids.add(spawnFakeDirect(cliExe, [`--user-data-dir=${otherDir}`], env));

    await waitUntil(() => listProcessesInDir(env.root).length >= 2, 'ignored processes started');

    const app = await launchTauriApp(env);
    try {
      const runningIds = await app.page.evaluate(
        () => (window as unknown as { launcher: LauncherApi }).launcher.runningAccounts(),
      );
      expect(runningIds).not.toContain('work');
      expect(runningIds).not.toContain('other');
      await expect(app.page.locator('.card').nth(1).locator('.running')).toBeHidden();
      await expect(app.page.locator('.card').nth(2).locator('.running')).toBeHidden();
    } finally {
      await app.close();
      killTrackedAndProfilePids(pids, [workDir, otherDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('profile folder outside ClaudeProfiles is refused and nothing is created', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-outside-dir-');
    const forbiddenDir = path.join(env.root, 'OutsideProfiles', 'escape');
    setupAccountsConfig(env, [{ id: 'escape', label: 'Escape', profileDir: forbiddenDir }]);

    const app = await launchTauriApp(env);
    try {
      await app.page.locator('.card .card-open').nth(1).click();
      await expect(app.page.locator('#dialog')).toHaveAttribute('open', '', { timeout: 10_000 });
      await expect(app.page.locator('#dialog-title')).toHaveText('Could not open Claude');
      expect(app.isAlive()).toBe(true);
      expect(existsSync(forbiddenDir)).toBe(false);
      expect(existsSync(path.dirname(forbiddenDir))).toBe(false);
      expect(listProcessesInDir(env.root)).toEqual([]);
    } finally {
      await app.close();
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('back-to-back double launch calls open only once', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-double-click-');
    const workDir = path.join(env.profilesDir, 'work');
    setupAccountsConfig(env, [{ id: 'work', label: 'Work', profileDir: workDir }]);
    writeBehavior(workDir, 'mode=slow\ndelay_ms=800\n');

    const openedPids = new Set<number>();
    const app = await launchTauriApp(env);
    try {
      // Trigger two simultaneous openAccount invokes before the first completes.
      await app.page.evaluate(() => {
        const api = (window as unknown as { launcher: LauncherApi }).launcher;
        void api.openAccount('work');
        void api.openAccount('work');
      });

      const exitCode = await app.waitForExit(15_000);
      expect(exitCode).toBe(0);

      const mains = listProcessesInDir(env.root).filter((p) => !p.commandLine.includes('--type='));
      expect(mains).toHaveLength(1);
      openedPids.add(mains[0]!.pid);

      const log = readLaunchLog(workDir);
      expect(log.filter((l) => l.startsWith('start '))).toHaveLength(1);
      expect(log.filter((l) => l.startsWith('relaunch '))).toHaveLength(0);
    } finally {
      await app.close();
      killTrackedAndProfilePids(openedPids, [workDir]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('CI-only: Main account opens without --user-data-dir and shows Running', async () => {
    test.skip(process.env.CI !== 'true', 'Main account scenarios run only in CI where no real Claude exists');
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-ci-main-');
    writeFakeClaudeConfig(env);

    const pids = new Set<number>();
    const mainPid = spawnFakeDirect(env.fakeClaudeExe, [], env);
    pids.add(mainPid);

    await waitUntil(() => {
      const mains = listProcessesInDir(env.root).filter((p) => !p.commandLine.includes('--type='));
      return mains.length === 1 && mains[0]!.hasWindow;
    }, 'fake Main running with visible window');

    const app = await launchTauriApp(env);
    try {
      const mainStatus = app.page.locator('.card').nth(0).locator('.running');
      await expect(mainStatus).toBeVisible({ timeout: 10_000 });
      await expect(mainStatus).toHaveText('Running');

      await app.page.locator('.card .card-open').nth(0).click();
      expect(await app.waitForExit(15_000)).toBe(0);
    } finally {
      await app.close();
      killTrackedAndProfilePids(pids, [path.join(env.localAppData, 'Claude-Data', 'claude_teste')]);
      await waitForFakeProcessesGone(env.root);
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
