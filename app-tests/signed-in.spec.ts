// End-to-end tests for Step 5B (#83): card signed-in states (signed in, signed out, expired, locked),
// "Checking..." after closing an account, saved state on reopen, Main profile guard inside %LOCALAPPDATA%,
// and self-check running once per Claude version with one-time notice for new failures.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import {
  assertNothingChangedOutside, captureOutsideSnapshots, closeNativeDialog, createIsolatedEnv,
  findNativeDialogs, isFakeClaudeMain, killFakeProcesses, launchTauriApp, listProcessesInDir,
  lockFileExclusively, seedFakeCookies, waitForFakeProcessesGone, waitForNativeDialog,
  writeFakeClaudeConfig, type IsolatedEnv,
} from './launcher.js';

function trackPageErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  return errors;
}

async function waitUntil(
  predicate: () => boolean,
  description: string,
  timeoutMs = 15_000,
  pollMs = 150,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((r) => setTimeout(r, pollMs));
  }
  throw new Error(`Timed out waiting for: ${description}`);
}

function spawnFakeProfile(env: IsolatedEnv, profileDir: string): number {
  const child = spawn(env.fakeClaudeExe, [`--user-data-dir=${profileDir}`], {
    env: {
      ...process.env,
      APPDATA: env.appdata,
      LOCALAPPDATA: env.localAppData,
      USERPROFILE: env.userProfile,
    },
    stdio: 'ignore',
    detached: true,
  });
  if (!child.pid) throw new Error('Failed to spawn fake Claude');
  child.unref();
  return child.pid;
}

interface StoredConfig {
  defaultProfile: string | null;
  claudeCheck: { version: string | null; failed: string[] } | null;
  accounts: { id: string; signedIn: boolean | null }[];
}

function readStoredConfig(file: string): StoredConfig {
  return JSON.parse(readFileSync(file, 'utf8')) as StoredConfig;
}

test.describe('Real Tauri app: signed-in states, Main profile guard and self-check (Step 5B)', () => {
  test('card states (signed in, signed out, expired, locked), Checking after close, Main profile in temp LOCALAPPDATA and persisted state on reopen', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-signed-in-');

    const mainSlot = path.join(env.localAppData, 'Claude-Data', 'claude_teste');
    const signedInDir = path.join(env.profilesDir, 'signedin');
    const signedOutDir = path.join(env.profilesDir, 'signedout');
    const expiredDir = path.join(env.profilesDir, 'expired');
    const lockedDir = path.join(env.profilesDir, 'locked');
    const closingDir = path.join(env.profilesDir, 'closing');

    seedFakeCookies(env, mainSlot, 'signed_in', 'present');
    seedFakeCookies(env, signedInDir, 'signed_in', 'present');
    seedFakeCookies(env, signedOutDir, 'signed_out', 'none');
    seedFakeCookies(env, expiredDir, 'expired', 'none');
    seedFakeCookies(env, lockedDir, 'signed_in', 'present');
    seedFakeCookies(env, closingDir, 'signed_out', 'none');

    writeFakeClaudeConfig(env, {
      defaultProfile: null,
      accounts: [
        { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null },
        { id: 'closing', label: 'Closing', email: null, realName: null, photo: null, profileDir: closingDir, signedIn: true },
        { id: 'signedin', label: 'SignedIn', email: null, realName: null, photo: null, profileDir: signedInDir, signedIn: null },
        { id: 'signedout', label: 'SignedOut', email: null, realName: null, photo: null, profileDir: signedOutDir, signedIn: null },
        { id: 'expired', label: 'Expired', email: null, realName: null, photo: null, profileDir: expiredDir, signedIn: null },
        { id: 'locked', label: 'Locked', email: null, realName: null, photo: null, profileDir: lockedDir, signedIn: true },
      ],
    });

    // Lock `locked`'s cookie DB before launch (simulates brief lock) and start `closing` running.
    const lockedHandle = await lockFileExclusively(path.join(lockedDir, 'Network', 'Cookies'));
    let closingLock: { release: () => Promise<void> } | null = null;
    spawnFakeProfile(env, closingDir);
    await waitUntil(
      () => listProcessesInDir(env.root).some((p) => isFakeClaudeMain(p) && p.hasWindow),
      'fake Claude for closing account started with window',
    );

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(6);
      const cardStatus = (index: number) => app.page.locator('.card').nth(index).locator('.running');

      // 1. Verify the four closed states and running account on the same opening.
      await expect(cardStatus(1)).toHaveText('Running', { timeout: 10_000 }); // Closing: running, not read yet
      await expect(cardStatus(2)).toBeHidden({ timeout: 10_000 }); // SignedIn: no label
      await expect(cardStatus(3)).toHaveText('Not signed in', { timeout: 10_000 }); // SignedOut
      await expect(cardStatus(4)).toHaveText('Not signed in', { timeout: 10_000 }); // Expired
      await expect(cardStatus(5)).toHaveText('Checking…', { timeout: 10_000 }); // Locked (keeps signedIn, never Not signed in)

      // Unlock `locked` -> resolves to signed in (label disappears).
      await lockedHandle.release();
      await expect(cardStatus(5)).toBeHidden({ timeout: 10_000 });

      // 2. Main profile found strictly inside temp LOCALAPPDATA (even with real Claude open on PC).
      const signInLog = path.join(env.dataDir, 'sign-in-check.log');
      await waitUntil(() => existsSync(signInLog), 'sign-in-check.log written');
      const checkLogText = readFileSync(signInLog, 'utf8');
      expect(checkLogText).toContain(`Result: ${mainSlot}`);
      // Every accepted candidate line (`[source] <path>  cookies: ...`) must live inside temp LOCALAPPDATA.
      const tempLocalLower = env.localAppData.toLowerCase();
      for (const line of checkLogText.split(/\r?\n/)) {
        const match = /^\s+\[(?:process|package|scan|msix)\]\s+(.+?)\s{2}cookies:/.exec(line);
        if (match) {
          expect(
            match[1]!.toLowerCase().startsWith(`${tempLocalLower}\\`),
            `candidate read outside temp LOCALAPPDATA: ${line}`,
          ).toBe(true);
        }
      }
      await expect(app.page.locator('#add-account')).toHaveAttribute('aria-disabled', 'false', { timeout: 10_000 });

      // 3. Close `closing` while its cookie DB stays locked briefly -> "Checking…", then "Not signed in".
      closingLock = await lockFileExclusively(path.join(closingDir, 'Network', 'Cookies'));
      await app.page.locator('.card').nth(1).locator('.card-menu').click({ timeout: 10_000 });
      await app.page.locator('#menu button[role="menuitem"]', { hasText: 'Close this account' }).click({ timeout: 10_000 });

      await waitForFakeProcessesGone(env.root, 15_000);
      await expect(cardStatus(1)).toHaveText('Checking…', { timeout: 10_000 });

      await closingLock.release();
      closingLock = null;
      await expect(cardStatus(1)).toHaveText('Not signed in', { timeout: 10_000 });

      // Wait for persisted config to reflect final states and Main profile.
      await waitUntil(() => {
        const cfg = readStoredConfig(env.configFile);
        const byId = new Map(cfg.accounts.map((a) => [a.id, a.signedIn]));
        return cfg.defaultProfile === mainSlot
          && byId.get('signedin') === true
          && byId.get('signedout') === false
          && byId.get('expired') === false
          && byId.get('locked') === true
          && byId.get('closing') === false;
      }, 'final signed-in states and defaultProfile saved to config');

      expect(errors).toEqual([]);
    } finally {
      await lockedHandle.release().catch(() => undefined);
      if (closingLock) await closingLock.release().catch(() => undefined);
      await app.close();
      killFakeProcesses(env.root);
      await waitForFakeProcessesGone(env.root);
    }

    // 4. Reopen with signedOut's DB locked: saved "Not signed in" state shows immediately before any read finishes.
    const reopenLock = await lockFileExclusively(path.join(signedOutDir, 'Network', 'Cookies'));
    const second = await launchTauriApp(env);
    const secondErrors = trackPageErrors(second.page);
    try {
      await expect(second.page.locator('.card')).toHaveCount(6);
      const signedOutStatus = second.page.locator('.card').nth(3).locator('.running');
      // Immediately shows "Not signed in" from saved config (and switches to Checking… while locked, never losing state).
      await expect(signedOutStatus).toHaveText(/Not signed in|Checking…/, { timeout: 5_000 });
      const initialState = await second.page.evaluate(async () => {
        const w = window as unknown as { launcher: { getState: () => Promise<{ signedOut: string[]; signInAvailable: boolean }> } };
        return w.launcher.getState();
      });
      expect(initialState.signedOut).toContain('signedout');
      expect(initialState.signedOut).toContain('expired');
      expect(initialState.signedOut).toContain('closing');
      expect(initialState.signInAvailable).toBe(true);
      expect(secondErrors).toEqual([]);
    } finally {
      await reopenLock.release().catch(() => undefined);
      await second.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('new Claude version runs self-check once, refuses stale outside defaultProfile, and shows failure notice only once', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-self-check-');

    // Seed an invalid defaultProfile outside temp LOCALAPPDATA and an older Claude version in claudeCheck.
    const outsideFakeMain = path.join(env.root, 'OutsideLocal', 'Claude-Data', 'claude_stale');
    mkdirSync(path.join(outsideFakeMain, 'Network'), { recursive: true });
    writeFileSync(path.join(outsideFakeMain, 'Network', 'Cookies'), 'not-in-localappdata');

    writeFakeClaudeConfig(env, {
      defaultProfile: outsideFakeMain,
      claudeCheck: { version: '8.0.0.0', failed: [] },
    });

    const logPath = path.join(env.dataDir, 'sign-in-timings.log');

    // Opening 1: outside defaultProfile refused -> mainProfile fails -> notice shown once without freezing window.
    const first = await launchTauriApp(env);
    const firstErrors = trackPageErrors(first.page);
    try {
      const notice = await waitForNativeDialog(first.pid, 15_000);
      expect(notice.title).toBe('Multi-Account Launcher for AI');
      expect(notice.body).toContain('A Claude update changed something');
      expect(notice.body).toContain('Opening accounts still works.');

      // Window stays interactive while the native dialog is open.
      await first.page.locator('#whatsnew-link').click();
      await expect(first.page.locator('#whatsnew')).toHaveAttribute('open', '');
      await first.page.locator('#whatsnew-close').click();
      await expect(first.page.locator('#whatsnew')).not.toHaveAttribute('open', '');

      closeNativeDialog(notice.hwnd);
      await waitUntil(() => findNativeDialogs(first.pid).length === 0, 'self-check notice closed');

      await waitUntil(() => {
        const cfg = readStoredConfig(env.configFile);
        return cfg.claudeCheck?.version === '9.9.9.0'
          && cfg.claudeCheck.failed.includes('mainProfile')
          && cfg.defaultProfile === null;
      }, 'failed self-check persisted and stale outside defaultProfile cleared');

      // Add account is disabled because no valid Main profile lives in temp LOCALAPPDATA.
      await expect(first.page.locator('#add-account')).toHaveAttribute('aria-disabled', 'true', { timeout: 10_000 });
      await expect(first.page.locator('#signin-note')).toHaveText(
        'Adding accounts is turned off: the main Claude profile was not found.',
      );

      const log1 = readFileSync(logPath, 'utf8');
      expect(log1).toContain('self-check after Claude 9.9.9.0: failed: mainProfile:');
      expect(firstErrors).toEqual([]);
    } finally {
      for (const dlg of findNativeDialogs(first.pid)) closeNativeDialog(dlg.hwnd);
      await first.close();
    }

    // Opening 2: same failure repeats -> self-check re-runs to see if fixed, but notice MUST NOT appear again.
    const linesBefore2 = readFileSync(logPath, 'utf8').split(/\r?\n/).filter((l) => l.includes('self-check after Claude 9.9.9.0:')).length;
    const second = await launchTauriApp(env);
    const secondErrors = trackPageErrors(second.page);
    try {
      await waitUntil(() => {
        const count = readFileSync(logPath, 'utf8')
          .split(/\r?\n/)
          .filter((l) => l.includes('self-check after Claude 9.9.9.0:')).length;
        return count > linesBefore2;
      }, 'second self-check logged');
      // Give any accidental dialog a brief window to appear, then assert zero dialogs.
      await new Promise((r) => setTimeout(r, 400));
      expect(findNativeDialogs(second.pid)).toHaveLength(0);
      expect(secondErrors).toEqual([]);
    } finally {
      for (const dlg of findNativeDialogs(second.pid)) closeNativeDialog(dlg.hwnd);
      await second.close();
    }

    // Opening 3: valid Main profile now exists -> self-check passes (failed: []), and Opening 4 does NOT run it again.
    const mainSlot = path.join(env.localAppData, 'Claude-Data', 'claude_teste');
    seedFakeCookies(env, mainSlot, 'signed_in', 'present');
    const third = await launchTauriApp(env);
    try {
      await waitUntil(() => {
        const cfg = readStoredConfig(env.configFile);
        return cfg.claudeCheck?.version === '9.9.9.0'
          && cfg.claudeCheck.failed.length === 0
          && cfg.defaultProfile === mainSlot;
      }, 'self-check passed and cleared previous failure');
      expect(findNativeDialogs(third.pid)).toHaveLength(0);
    } finally {
      await third.close();
    }

    // Opening 4: same version 9.9.9.0 and clean claudeCheck -> self-check does NOT run again.
    const countBefore4 = readFileSync(logPath, 'utf8')
      .split(/\r?\n/)
      .filter((l) => l.includes('self-check after Claude 9.9.9.0:')).length;
    const fourth = await launchTauriApp(env);
    try {
      await waitUntil(() => {
        // Written right before the self-check decision, and only when the Main profile was already saved.
        return readFileSync(logPath, 'utf8').includes('startup: background refresh of the cached main profile:');
      }, 'fourth startup reached the self-check decision');
      await new Promise((r) => setTimeout(r, 500));
      const countAfter4 = readFileSync(logPath, 'utf8')
        .split(/\r?\n/)
        .filter((l) => l.includes('self-check after Claude 9.9.9.0:')).length;
      expect(countAfter4).toBe(countBefore4);
      expect(findNativeDialogs(fourth.pid)).toHaveLength(0);
    } finally {
      await fourth.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
