// End-to-end tests for Step 4 (#83): window lifecycle, browser guards, native notices, timings log and Copy diagnostics.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import {
  APP_VERSION, assertNothingChangedOutside, captureOutsideSnapshots, closeNativeDialog, createIsolatedEnv, dataDirName,
  findNativeDialogs, getMainWindowInfo, launchTauriApp, listWebView2ProcessesForDir, lockFileExclusively,
  postKeyToWebView, readClipboardText, restoreClipboard, seedFakeCookies, sendMainWindowAction,
  snapshotClipboard, spawnRawTauriApp, spawnSecondInstance, waitForNativeDialog, writeFakeClaudeConfig,
} from './launcher.js';
import { SAMPLE_MEMORY_ZIP_BASE64 } from '../ui-tests/fixtures.js';

function trackPageErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  return errors;
}

async function waitUntil(
  predicate: () => boolean,
  description: string,
  timeoutMs = 12_000,
  pollMs = 150,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (predicate()) return;
    await new Promise((r) => setTimeout(r, pollMs));
  }
  throw new Error(`Timed out waiting for: ${description}`);
}

test.describe('Real Tauri app: window behaviour, notices, log and Copy diagnostics (Step 4)', () => {
  test('window becomes visible automatically after ~5 s even when JavaScript is disabled', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-nojs-');
    writeFakeClaudeConfig(env);

    const startedAt = Date.now();
    const raw = spawnRawTauriApp(env, {
      extraBrowserArgs: ['--blink-settings=scriptEnabled=false'],
    });
    try {
      // Wait for the main window handle to exist, initially hidden (since JS never runs cards_shown).
      await waitUntil(() => getMainWindowInfo(raw.pid) !== null, 'main window created with JS off', 10_000);
      const early = getMainWindowInfo(raw.pid);
      expect(early?.visible).toBe(false);

      // The 5-second fallback must reveal the window automatically.
      await waitUntil(
        () => getMainWindowInfo(raw.pid)?.visible === true,
        'main window revealed by 5 s fallback',
        12_000,
      );
      const elapsed = Date.now() - startedAt;
      expect(elapsed).toBeGreaterThanOrEqual(4_200);
      expect(raw.isAlive()).toBe(true);
    } finally {
      await raw.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('second instance restores a minimized window and shows a hidden window', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-reveal-');
    writeFakeClaudeConfig(env);

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      await waitUntil(() => getMainWindowInfo(app.pid)?.visible === true, 'initial window visible');

      // Case 1: minimized -> second instance restores it.
      expect(sendMainWindowAction(app.pid, 'minimize')).toBe(true);
      await waitUntil(() => getMainWindowInfo(app.pid)?.minimized === true, 'window minimized');

      const secondFromMin = await spawnSecondInstance(env);
      expect(secondFromMin.exitCode).toBe(0);
      await waitUntil(() => {
        const info = getMainWindowInfo(app.pid);
        return info !== null && info.visible && !info.minimized;
      }, 'window restored from minimized by second instance');

      // Case 2: hidden -> second instance shows it.
      expect(sendMainWindowAction(app.pid, 'hide')).toBe(true);
      await waitUntil(() => getMainWindowInfo(app.pid)?.visible === false, 'window hidden');

      const secondFromHidden = await spawnSecondInstance(env);
      expect(secondFromHidden.exitCode).toBe(0);
      await waitUntil(() => {
        const info = getMainWindowInfo(app.pid);
        return info !== null && info.visible && !info.minimized;
      }, 'window shown from hidden by second instance');

      expect(errors).toEqual([]);
    } finally {
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('window blocks navigation, popups, browser shortcuts, context menu and stray drops while keeping text editing and memory zip drop', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-browser-guard-');
    const workDir = path.join(env.profilesDir, 'work');
    seedFakeCookies(env, workDir, 'signed_in', 'present');
    writeFakeClaudeConfig(env, {
      accounts: [
        { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: true },
        { id: 'work', label: 'Work', email: null, realName: null, photo: null, profileDir: workDir, signedIn: true },
      ],
    });

    const app = await launchTauriApp(env);
    const errors = trackPageErrors(app.page);
    try {
      const initialUrl = app.page.url();
      expect(initialUrl).toBe('http://tauri.localhost/renderer/index.html?lang=en');

      // Plant a sentinel on window so any reload or navigation is caught immediately.
      await app.page.evaluate(() => {
        (window as unknown as { __stayMarker?: string }).__stayMarker = 'intact';
      });

      // 1. External navigation and other-path navigation must be cancelled.
      await app.page.evaluate(() => {
        window.location.href = 'https://example.com/';
      });
      await new Promise((r) => setTimeout(r, 400));
      expect(app.page.url()).toBe(initialUrl);

      await app.page.evaluate(() => {
        window.location.href = 'http://tauri.localhost/renderer/other.html';
      });
      await new Promise((r) => setTimeout(r, 300));
      expect(app.page.url()).toBe(initialUrl);

      // 2. Popups (window.open) must be denied.
      const popupResult = await app.page.evaluate(() => window.open('https://example.com/', '_blank'));
      expect(popupResult).toBeNull();
      const totalPages = app.browser.contexts().reduce((sum, ctx) => sum + ctx.pages().length, 0);
      expect(totalPages).toBe(1);

      // 3. Right-click context menu must be prevented.
      const contextMenuPrevented = await app.page.evaluate(() => {
        const evt = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2 });
        document.body.dispatchEvent(evt);
        return evt.defaultPrevented;
      });
      expect(contextMenuPrevented).toBe(true);

      // 4. Browser shortcuts (F5, Ctrl+R, Ctrl+P, Ctrl+F) and Ctrl+wheel must not reload or zoom.
      // Send a real Win32 VK_F5 to WebView2's Chrome_RenderWidgetHostHWND so the native accelerator path is exercised.
      const dprBefore = await app.page.evaluate(() => window.devicePixelRatio);
      expect(postKeyToWebView(app.pid, 0x74, 0x3f)).toBe(true);
      await app.page.keyboard.press('F5');
      await app.page.keyboard.press('Control+r');
      await app.page.keyboard.press('Control+Shift+R');
      await app.page.keyboard.press('Control+p');
      await app.page.keyboard.press('Control+f');
      await app.page.keyboard.down('Control');
      await app.page.mouse.move(300, 300);
      await app.page.mouse.wheel(0, -240);
      await app.page.keyboard.up('Control');
      await new Promise((r) => setTimeout(r, 700));

      const afterKeys = await app.page.evaluate(() => ({
        marker: (window as unknown as { __stayMarker?: string }).__stayMarker,
        url: window.location.href,
        dpr: window.devicePixelRatio,
      }));
      expect(afterKeys.marker).toBe('intact');
      expect(afterKeys.url).toBe(initialUrl);
      expect(afterKeys.dpr).toBe(dprBefore);

      // 5. Standard text editing keys (Ctrl+A, Ctrl+Z, copy/cut/paste typing) keep working in inputs.
      await app.page.locator('.card-menu').nth(0).click();
      await app.page.locator('#menu button', { hasText: 'Rename' }).click();
      const input = app.page.locator('#dialog-input');
      await expect(input).toBeVisible();
      await input.click();
      await app.page.keyboard.press('Control+a');
      await app.page.keyboard.type('Alpha');
      await expect(input).toHaveValue('Alpha');
      await app.page.keyboard.press('Control+z');
      const afterUndo = await input.inputValue();
      expect(afterUndo).not.toBe('Alpha');
      await app.page.locator('#dialog-cancel').click();
      await expect(app.page.locator('#dialog')).not.toHaveAttribute('open', '');

      // 6. Dropping a file on the window body does not navigate away, while dropping a .zip in Receive memories still works.
      const bodyDropPrevented = await app.page.evaluate(() => {
        const dt = new DataTransfer();
        dt.items.add(new File(['hello'], 'notes.txt', { type: 'text/plain' }));
        const evt = new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt });
        document.body.dispatchEvent(evt);
        return evt.defaultPrevented;
      });
      expect(bodyDropPrevented).toBe(true);
      expect(app.page.url()).toBe(initialUrl);

      await app.page.locator('.card-menu').nth(1).click();
      await app.page.locator('#menu button', { hasText: 'Receive memories from…' }).click();
      await app.page.locator('#menu button').first().click();
      await app.page.locator('#dialog-confirm').click();
      await expect(app.page.locator('#memories')).toHaveAttribute('open', '');

      await app.page.evaluate((b64) => {
        const bin = atob(b64);
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
        const dt = new DataTransfer();
        dt.items.add(new File([bytes], 'claude-memory-export.zip', { type: 'application/zip' }));
        document.getElementById('memories-text')!.dispatchEvent(
          new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: dt }),
        );
      }, SAMPLE_MEMORY_ZIP_BASE64);
      await expect(app.page.locator('#memories-files')).toBeVisible();
      await expect(app.page.locator('#memories-total')).toContainText('4 of 5 files');
      await app.page.locator('#memories-cancel').click();

      expect(errors).toEqual([]);
    } finally {
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('closing with the window X button saves config and exits 0 with no leftover processes', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-close-x-');
    writeFakeClaudeConfig(env);

    const app = await launchTauriApp(env);
    try {
      await app.page.locator('.name').click();
      await app.page.locator('.name-input').fill('SavedBeforeX');
      await app.page.keyboard.press('Enter');
      await expect(app.page.locator('.name')).toHaveText('SavedBeforeX');

      // Disconnect CDP client cleanly before closing the real window with WM_CLOSE (X button).
      await app.browser.close();
      expect(sendMainWindowAction(app.pid, 'close')).toBe(true);

      const exitCode = await app.waitForExit(15_000);
      expect(exitCode).toBe(0);

      await waitUntil(
        () => listWebView2ProcessesForDir(env.webviewData).length === 0,
        'WebView2 processes for isolated folder exited',
        10_000,
      );

      const cfg = JSON.parse(readFileSync(env.configFile, 'utf8')) as { greetingName: string | null };
      expect(cfg.greetingName).toBe('SavedBeforeX');
    } finally {
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('corrupt config notice appears once after window without blocking the app window', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-corrupt-notice-');
    mkdirSync(env.dataDir, { recursive: true });
    writeFileSync(env.configFile, '{ broken json', 'utf8');

    const app = await launchTauriApp(env, { allowConfigOnlyWithoutFakeClaude: true });
    const errors = trackPageErrors(app.page);
    try {
      const backups = readdirSync(env.dataDir).filter((f) => f.startsWith('config.json.corrupt-'));
      expect(backups).toHaveLength(1);
      const backupPath = path.join(env.dataDir, backups[0]!);

      const notice = await waitForNativeDialog(app.pid, 10_000, 'Your cards could not be read');
      expect(notice.title).toBe('Your cards could not be read');
      expect(notice.body).toContain('The file that lists your cards was damaged');
      expect(notice.body).toContain('Your accounts are safe: each one is still in its own folder.');
      expect(notice.body).toContain(`A copy of the damaged file is at: ${backupPath}`);

      // While the native MessageBox is still open, the main window MUST remain interactive (never frozen).
      await app.page.locator('#whatsnew-link').click();
      await expect(app.page.locator('#whatsnew')).toHaveAttribute('open', '');
      await app.page.locator('#whatsnew-close').click();
      await expect(app.page.locator('#whatsnew')).not.toHaveAttribute('open', '');

      closeNativeDialog(notice.hwnd);
      await waitUntil(
        () => !findNativeDialogs(app.pid).some((d) => d.title === 'Your cards could not be read'),
        'corrupt notice closed',
      );
      expect(errors).toEqual([]);
    } finally {
      for (const dlg of findNativeDialogs(app.pid)) closeNativeDialog(dlg.hwnd);
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('startup failure (locked config or missing APPDATA) shows native error dialog, exits 1, and overwrites nothing', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-startup-fail-');
    writeFakeClaudeConfig(env, {
      greetingName: 'KeepIntact',
      accounts: [
        { id: 'main', label: 'KeepMain', email: null, realName: null, photo: null, profileDir: null, signedIn: true },
      ],
    });
    const originalConfig = readFileSync(env.configFile, 'utf8');

    // Case 1: config.json locked exclusively by another process.
    const lock = await lockFileExclusively(env.configFile);
    const lockedApp = spawnRawTauriApp(env, { allowConfigOnlyWithoutFakeClaude: true });
    try {
      const dialog = await waitForNativeDialog(lockedApp.pid, 10_000);
      expect(dialog.title).toBe('Multi-Account Launcher for AI');
      expect(dialog.body).toContain('Could not start the launcher.');
      expect(dialog.body.length).toBeGreaterThan('Could not start the launcher.'.length + 5);
      closeNativeDialog(dialog.hwnd);

      const exitCode = await lockedApp.waitForExit(10_000);
      expect(exitCode).toBe(1);
    } finally {
      await lockedApp.close();
      await lock.release();
    }
    expect(readFileSync(env.configFile, 'utf8')).toBe(originalConfig);
    expect(readdirSync(env.dataDir).filter((f) => f.startsWith('config.json.corrupt-'))).toHaveLength(0);

    // Case 2: missing APPDATA environment variable.
    const noAppDataApp = spawnRawTauriApp(env, {
      allowConfigOnlyWithoutFakeClaude: true,
      envOverrides: { APPDATA: '' },
    });
    try {
      const dialog = await waitForNativeDialog(noAppDataApp.pid, 10_000);
      expect(dialog.title).toBe('Multi-Account Launcher for AI');
      expect(dialog.body).toContain('Could not start the launcher.');
      expect(dialog.body).toContain('APPDATA');
      closeNativeDialog(dialog.hwnd);

      const exitCode = await noAppDataApp.waitForExit(10_000);
      expect(exitCode).toBe(1);
    } finally {
      await noAppDataApp.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('timings log records ordered startup and process query lines without secrets', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-log-');
    writeFakeClaudeConfig(env, {
      greetingName: 'Johnny',
      windowsName: 'John Windows',
      accounts: [
        {
          id: 'main',
          label: null,
          email: 'john.main@example.com',
          realName: 'John Main',
          photo: null,
          profileDir: null,
          signedIn: null,
        },
      ],
    });

    const app = await launchTauriApp(env, { username: 'johntestuser' });
    const errors = trackPageErrors(app.page);
    try {
      const logPath = path.join(env.dataDir, 'sign-in-timings.log');
      await waitUntil(() => {
        if (!existsSync(logPath)) return false;
        const txt = readFileSync(logPath, 'utf8');
        return txt.includes('startup: cards shown:') && txt.includes('startup: process query:');
      }, 'startup lines written to sign-in-timings.log');

      const logContent = readFileSync(logPath, 'utf8');
      for (const line of logContent.trim().split(/\r?\n/)) {
        expect(line).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z {2}\S/);
      }
      expect(logContent).not.toContain('john.main@example.com');
      expect(logContent).not.toContain('John Main');
      expect(logContent).not.toContain('--user-data-dir');
      expect(errors).toEqual([]);
    } finally {
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('Copy diagnostics puts a clean redacted report on the clipboard and input copy/paste works', async () => {
    const clipBefore = snapshotClipboard();
    if (clipBefore.kind === 'nonText') {
      test.skip(true, `Skipped on PC: clipboard contains non-text data (${clipBefore.formats.join(', ')})`);
    }

    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-diag-');
    const workDir = path.join(env.profilesDir, 'work');
    const sideDir = path.join(env.profilesDir, 'side');
    const fakeMainProfile = path.join(env.localAppData, 'Claude-Data', 'claude_fake123');
    seedFakeCookies(env, fakeMainProfile, 'signed_in', 'present');
    seedFakeCookies(env, workDir, 'signed_in', 'present');
    seedFakeCookies(env, sideDir, 'signed_out', 'none');
    writeFakeClaudeConfig(env, {
      greetingName: 'Johnny',
      windowsName: 'John Windows',
      defaultProfile: fakeMainProfile,
      accounts: [
        {
          id: 'main',
          label: null,
          email: 'john.main@example.com',
          realName: 'John Main',
          photo: null,
          profileDir: null,
          signedIn: null,
        },
        {
          id: 'work',
          label: 'Work',
          email: 'john.work@example.com',
          realName: 'John Work',
          photo: null,
          profileDir: workDir,
          signedIn: true,
        },
        {
          id: 'side',
          label: 'Side',
          email: 'john.side@example.com',
          realName: 'John Side',
          photo: null,
          profileDir: sideDir,
          signedIn: false,
        },
      ],
    });

    const app = await launchTauriApp(env, { username: 'johntestuser' });
    const errors = trackPageErrors(app.page);
    try {
      // Verify Ctrl+C / Ctrl+V still work inside text fields while clipboard is backed up.
      await app.page.locator('.card-menu').nth(0).click();
      await app.page.locator('#menu button', { hasText: 'Rename' }).click();
      const input = app.page.locator('#dialog-input');
      await expect(input).toBeVisible();
      await input.click();
      await app.page.keyboard.press('Control+a');
      await app.page.keyboard.type('CopyMe');
      await app.page.keyboard.press('Control+a');
      await app.page.keyboard.press('Control+c');
      await app.page.keyboard.press('Backspace');
      await expect(input).toHaveValue('');
      await app.page.keyboard.press('Control+v');
      await expect(input).toHaveValue('CopyMe');
      await app.page.locator('#dialog-cancel').click();
      await expect(app.page.locator('#dialog')).not.toHaveAttribute('open', '');

      const logPath = path.join(env.dataDir, 'sign-in-timings.log');
      await waitUntil(
        () => existsSync(logPath) && readFileSync(logPath, 'utf8').includes('startup: cards shown:'),
        'startup line written before diagnostics copy',
      );

      await app.page.locator('#diagnostics').click();
      await expect(app.page.locator('#diagnostics')).toHaveText('Copied');

      const report = readClipboardText();
      const expectedWindows = `${os.version()} ${os.release()}`;
      expect(report).toContain('Multi-Account Launcher for AI');
      expect(report).toContain(`Launcher: ${APP_VERSION}`);
      expect(report).toContain('Claude: 9.9.9.0');
      expect(report).toContain(`Windows: ${expectedWindows}`);
      expect(report).toContain('Accounts: 3 (1 signed in)');
      expect(report).toContain('- Main: unknown');
      expect(report).toContain('- Work: signed in');
      expect(report).toContain('- Side: not signed in');
      expect(report).toContain('Main profile: %LOCALAPPDATA%\\Claude-Data\\claude_fake123');
      expect(report).toContain('Other profiles: %USERPROFILE%\\ClaudeProfiles');
      expect(report).toContain(`Log: %APPDATA%\\${dataDirName()}\\sign-in-timings.log`);
      expect(report).toContain('startup: cards shown:');

      for (const secret of [
        'john.main@example.com',
        'john.work@example.com',
        'john.side@example.com',
        'John Main',
        'John Work',
        'John Side',
        'John Windows',
        'Johnny',
        'johntestuser',
        env.userProfile,
        env.appdata,
        env.localAppData,
      ]) {
        expect(report.toLowerCase(), `diagnostics report must not contain ${secret}`).not.toContain(secret.toLowerCase());
      }

      await waitUntil(
        () => readFileSync(logPath, 'utf8').includes('diagnostics: copied to the clipboard'),
        'diagnostics copy logged',
      );
      expect(errors).toEqual([]);
    } finally {
      restoreClipboard(clipBefore);
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
