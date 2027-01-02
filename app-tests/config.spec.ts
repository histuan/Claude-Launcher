// End-to-end tests against the real compiled Tauri binary on isolated temp folders (Step 3a of #83).
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { deflateSync } from 'node:zlib';
import { expect, test, type Page } from '@playwright/test';
import { parseConfig, type LauncherConfig } from '../src/core/config.js';
import {
  APP_VERSION, assertNothingChangedOutside, captureOutsideSnapshots, closeNativeDialog, createIsolatedEnv, FAKE_CLAUDE_FAMILY,
  findNativeDialogs, launchTauriApp, seedFakeCookies, spawnSecondInstance, waitForNativeDialog, writeFakeClaudeConfig,
} from './launcher.js';

function crc32(buf: Buffer): number {
  let crc = 0xffffffff;
  for (const byte of buf) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Buffer): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const head = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([head, data])), 0);
  return Buffer.concat([len, head, data, crcBuf]);
}

/** Builds a real decodable RGBA PNG image (so createImageBitmap + canvas + Rust PNG header checks all pass). */
function makeSolidPng(size: number, rgba: readonly [number, number, number, number]): Buffer {
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const rowSize = 1 + size * 4;
  const raw = Buffer.alloc(rowSize * size);
  for (let y = 0; y < size; y++) {
    const rowStart = y * rowSize;
    raw[rowStart] = 0; // filter: none
    for (let x = 0; x < size; x++) {
      const px = rowStart + 1 + x * 4;
      raw[px] = rgba[0];
      raw[px + 1] = rgba[1];
      raw[px + 2] = rgba[2];
      raw[px + 3] = rgba[3];
    }
  }
  return Buffer.concat([
    sig,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function readAndVerifyConfigRoundTrip(configFile: string): LauncherConfig {
  const rawText = readFileSync(configFile, 'utf8');
  expect(rawText.endsWith('\n'), 'config.json should end with a trailing newline').toBe(true);
  const json = JSON.parse(rawText) as LauncherConfig;
  // Round-trip guarantee: a config written by Rust parses identically in TypeScript (1.0.x rollback safety).
  expect(parseConfig(json)).toEqual(json);
  return json;
}

function trackPageErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('pageerror', (err) => errors.push(err.message));
  return errors;
}

async function openCardMenu(page: Page, index: number): Promise<void> {
  await page.locator('.card-menu').nth(index).click();
  await expect(page.locator('#menu')).toBeVisible();
}

async function waitForConfig(
  configFile: string,
  predicate: (cfg: LauncherConfig) => boolean,
  timeoutMs = 5_000,
): Promise<LauncherConfig> {
  const deadline = Date.now() + timeoutMs;
  let last: LauncherConfig | null = null;
  while (Date.now() < deadline) {
    if (existsSync(configFile)) {
      try {
        const parsed = JSON.parse(readFileSync(configFile, 'utf8')) as LauncherConfig;
        last = parsed;
        if (predicate(parsed)) return parsed;
      } catch {
        // File might be mid-rename on a very fast retry; poll briefly.
      }
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`Timed out waiting for config condition. Last value: ${JSON.stringify(last)}`);
}

test.describe('Real Tauri app: config, photos, What\'s new and single instance', () => {
  test('first run creates default config, records version without What\'s new, and round-trips through TS parseConfig', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-first-');
    const app = await launchTauriApp(env, { username: 'JohnDoe', allowConfigOnlyWithoutFakeClaude: true });
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(1);
      await expect(app.page.locator('.card .label').first()).toHaveText('Main');
      await expect(app.page.locator('.name')).toHaveText('JohnDoe');
      await expect(app.page.locator('#version')).toHaveText(`v${APP_VERSION}`);
      await expect(app.page.locator('#whatsnew')).not.toHaveAttribute('open', '');

      const cfg = await waitForConfig(
        env.configFile,
        (c) => c.lastSeenVersion === APP_VERSION && c.windowsName === 'JohnDoe',
      );
      const verified = readAndVerifyConfigRoundTrip(env.configFile);
      // The background lookup and self-check may save these between the two reads.
      const { claudeApp, claudeCheck, defaultProfile } = verified;
      expect(verified).toEqual({ ...cfg, claudeApp, claudeCheck, defaultProfile });
      expect(verified.accounts).toHaveLength(1);
      expect(verified.accounts[0]?.id).toBe('main');
      expect(verified.accounts[0]?.profileDir).toBeNull();
      expect(errors).toEqual([]);
    } finally {
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('rename, edit details, greeting name and photo persist across restart', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-persist-');
    const avatarPng = makeSolidPng(32, [91, 141, 239, 255]);
    writeFakeClaudeConfig(env);

    const first = await launchTauriApp(env, { username: 'JohnDoe' });
    const firstErrors = trackPageErrors(first.page);
    try {
      // Edit greeting name inline
      await first.page.locator('.name').click();
      await expect(first.page.locator('.name-input')).toBeFocused();
      await first.page.locator('.name-input').fill('Jane');
      await first.page.keyboard.press('Enter');
      await expect(first.page.locator('.name')).toHaveText('Jane');

      // Rename Main card
      await openCardMenu(first.page, 0);
      await first.page.locator('#menu button', { hasText: 'Rename' }).click();
      await expect(first.page.locator('#dialog')).toHaveAttribute('open', '');
      await first.page.locator('#dialog-input').fill('Home');
      await first.page.locator('#dialog-confirm').click();
      await expect(first.page.locator('#dialog')).not.toHaveAttribute('open', '');
      await expect(first.page.locator('.card .label').first()).toHaveText('Home');

      // Edit details (email + real name)
      await openCardMenu(first.page, 0);
      await first.page.locator('#menu button', { hasText: 'Edit details' }).click();
      await expect(first.page.locator('#details')).toHaveAttribute('open', '');
      await first.page.locator('#details-email').fill('jane.doe@example.com');
      await first.page.locator('#details-real-name').fill('Jane Doe');
      await first.page.locator('#details-confirm').click();
      await expect(first.page.locator('#details')).not.toHaveAttribute('open', '');
      await expect(first.page.locator('.card .email').first()).toHaveText('jane.doe@example.com');
      await expect(first.page.locator('.card .real-name').first()).toHaveText('Jane Doe');

      // Set photo via real file chooser -> canvas 256x256 PNG -> Rust validation + disk write
      await openCardMenu(first.page, 0);
      const [chooser] = await Promise.all([
        first.page.waitForEvent('filechooser'),
        first.page.locator('#menu button', { hasText: 'Change photo' }).click(),
      ]);
      await chooser.setFiles({ name: 'avatar.png', mimeType: 'image/png', buffer: avatarPng });
      await expect(first.page.locator('.card img.avatar').first()).toBeVisible();

      const saved = await waitForConfig(env.configFile, (c) => c.accounts[0]?.photo === 'main.png');
      const verified = readAndVerifyConfigRoundTrip(env.configFile);
      expect(verified).toEqual(saved);
      expect(verified.greetingName).toBe('Jane');
      expect(verified.accounts[0]).toMatchObject({
        id: 'main',
        label: 'Home',
        email: 'jane.doe@example.com',
        realName: 'Jane Doe',
        photo: 'main.png',
        profileDir: null,
      });
      expect(existsSync(path.join(env.photosDir, 'main.png'))).toBe(true);
      expect(firstErrors).toEqual([]);
    } finally {
      await first.close();
    }

    // Reopen on the same isolated folder and verify every change survived restart.
    const second = await launchTauriApp(env, { username: 'JohnDoe' });
    const secondErrors = trackPageErrors(second.page);
    try {
      await expect(second.page.locator('.name')).toHaveText('Jane');
      await expect(second.page.locator('.card .label').first()).toHaveText('Home');
      await expect(second.page.locator('.card .email').first()).toHaveText('jane.doe@example.com');
      await expect(second.page.locator('.card .real-name').first()).toHaveText('Jane Doe');
      const img = second.page.locator('.card img.avatar').first();
      await expect(img).toBeVisible();
      const src = await img.getAttribute('src');
      expect(src).toMatch(/^data:image\/png;base64,/);

      // Remove photo ("Back to the initial") and verify disk cleanup.
      await openCardMenu(second.page, 0);
      await second.page.locator('#menu button', { hasText: 'Back to the initial' }).click();
      await expect(second.page.locator('.card img.avatar')).toHaveCount(0);
      await waitForConfig(env.configFile, (c) => c.accounts[0]?.photo === null);
      expect(existsSync(path.join(env.photosDir, 'main.png'))).toBe(false);
      readAndVerifyConfigRoundTrip(env.configFile);
      expect(secondErrors).toEqual([]);
    } finally {
      await second.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('1.0.5 config opens with every account and future-stage field preserved on save', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-105-');
    const fixture = JSON.parse(
      readFileSync(path.resolve('test/fixtures/config/01-full-1.0.5.json'), 'utf8'),
    ) as { expected: LauncherConfig };

    const mainSlot = path.join(env.localAppData, 'Claude-Data', 'claude_teste');
    seedFakeCookies(env, mainSlot, 'signed_in', 'present');
    const isolatedCfg: LauncherConfig = {
      ...fixture.expected,
      claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
      defaultProfile: mainSlot,
      claudeCheck: { version: '9.9.9.0', failed: [] },
      // Already seen, so What's new stays closed whatever version is being tested.
      lastSeenVersion: APP_VERSION,
    };

    mkdirSync(env.photosDir, { recursive: true });
    writeFileSync(env.configFile, `${JSON.stringify(isolatedCfg, null, 2)}\n`, 'utf8');
    writeFileSync(path.join(env.photosDir, 'main.png'), makeSolidPng(64, [80, 120, 220, 255]));
    writeFileSync(path.join(env.photosDir, 'work.png'), makeSolidPng(64, [150, 90, 220, 255]));

    const app = await launchTauriApp(env, { username: 'John' });
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(3);
      await expect(app.page.locator('.card .label').nth(0)).toHaveText('Main');
      await expect(app.page.locator('.card .label').nth(1)).toHaveText('Work');
      await expect(app.page.locator('.card .label').nth(2)).toHaveText('Personal');
      await expect(app.page.locator('.card img.avatar')).toHaveCount(2);
      await expect(app.page.locator('#whatsnew')).not.toHaveAttribute('open', '');

      // Perform an edit to force a config write and verify untouched 1.0.5 fields remain intact.
      await openCardMenu(app.page, 2);
      await app.page.locator('#menu button', { hasText: 'Rename' }).click();
      await app.page.locator('#dialog-input').fill('Side Project');
      await app.page.locator('#dialog-confirm').click();
      await expect(app.page.locator('.card .label').nth(2)).toHaveText('Side Project');

      const saved = await waitForConfig(env.configFile, (c) => c.accounts[2]?.label === 'Side Project');
      const verified = readAndVerifyConfigRoundTrip(env.configFile);
      expect(verified).toEqual(saved);
      expect(verified.claudeApp).toEqual(isolatedCfg.claudeApp);
      expect(verified.defaultProfile).toBe(mainSlot);
      expect(verified.knownUpdate).toBe(fixture.expected.knownUpdate);
      expect(verified.claudeCheck).toEqual(isolatedCfg.claudeCheck);
      expect(verified.lastSeenVersion).toBe(APP_VERSION);
      expect(verified.accounts[1]?.signedIn).toBe(true);
      expect(verified.accounts[2]?.signedIn).toBe(false);
      expect(errors).toEqual([]);
    } finally {
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('corrupt config is moved to .corrupt-* and app recovers with default config', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-corrupt-');
    mkdirSync(env.dataDir, { recursive: true });
    writeFileSync(env.configFile, '{ not valid json', 'utf8');

    const app = await launchTauriApp(env, { username: 'JohnDoe', allowConfigOnlyWithoutFakeClaude: true });
    const errors = trackPageErrors(app.page);
    try {
      await expect(app.page.locator('.card')).toHaveCount(1);
      await expect(app.page.locator('.card .label').first()).toHaveText('Main');

      const files = readdirSync(env.dataDir);
      const backups = files.filter((f) => f.startsWith('config.json.corrupt-'));
      expect(backups).toHaveLength(1);
      const backupPath = path.join(env.dataDir, backups[0]!);
      expect(readFileSync(backupPath, 'utf8')).toBe('{ not valid json');

      const notice = await waitForNativeDialog(app.pid, 10_000, 'Your cards could not be read');
      expect(notice.title).toBe('Your cards could not be read');
      expect(notice.body).toContain('The file that lists your cards was damaged');
      expect(notice.body).toContain('Your accounts are safe: each one is still in its own folder.');
      expect(notice.body).toContain(backupPath);
      closeNativeDialog(notice.hwnd);

      const verified = readAndVerifyConfigRoundTrip(env.configFile);
      expect(verified.accounts).toHaveLength(1);
      expect(verified.accounts[0]?.id).toBe('main');
      expect(errors).toEqual([]);
    } finally {
      for (const dlg of findNativeDialogs(app.pid)) closeNativeDialog(dlg.hwnd);
      await app.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('What\'s new appears once after a version change and does not return on the next start', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-whatsnew-');
    mkdirSync(env.dataDir, { recursive: true });
    // The version just before the running one, so exactly one entry is new.
    const previousVersion = [...readFileSync('CHANGELOG.md', 'utf8').matchAll(/^## \[(\d[^\]]*)\]/gm)][1]?.[1];
    expect(previousVersion).toBeTruthy();
    writeFileSync(env.configFile, `${JSON.stringify({
      version: 1,
      greetingName: null,
      accounts: [{ id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null }],
      claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
      windowsName: 'JohnDoe',
      defaultProfile: null,
      knownUpdate: null,
      claudeCheck: { version: '9.9.9.0', failed: [] },
      lastSeenVersion: previousVersion,
    }, null, 2)}\n`, 'utf8');

    const first = await launchTauriApp(env, { username: 'JohnDoe' });
    const firstErrors = trackPageErrors(first.page);
    try {
      await expect(first.page.locator('#whatsnew')).toHaveAttribute('open', '');
      await expect(first.page.locator('#whatsnew-title')).toHaveText(`What's new in ${APP_VERSION}`);
      await expect(first.page.locator('#whatsnew .tag', { hasText: 'New' })).toHaveCount(1);
      await first.page.locator('#whatsnew-close').click();
      await expect(first.page.locator('#whatsnew')).not.toHaveAttribute('open', '');

      await waitForConfig(env.configFile, (c) => c.lastSeenVersion === APP_VERSION);
      readAndVerifyConfigRoundTrip(env.configFile);
      expect(firstErrors).toEqual([]);
    } finally {
      await first.close();
    }

    // Reopen: lastSeenVersion is now the running version, so What's new must not open automatically.
    const second = await launchTauriApp(env, { username: 'JohnDoe' });
    const secondErrors = trackPageErrors(second.page);
    try {
      await expect(second.page.locator('.card')).toHaveCount(1);
      // Confirm via Version history button that the dialog works on demand, and did not auto-open.
      await expect(second.page.locator('#whatsnew')).not.toHaveAttribute('open', '');
      await second.page.locator('#whatsnew-link').click();
      await expect(second.page.locator('#whatsnew')).toHaveAttribute('open', '');
      await expect(second.page.locator('#whatsnew-title')).toHaveText('Version history');
      await expect(second.page.locator('#whatsnew .tag', { hasText: 'New' })).toHaveCount(0);
      expect(secondErrors).toEqual([]);
    } finally {
      await second.close();
    }

    // --updated flag with null lastSeenVersion (e.g. upgrade from 1.0.2) also shows What's new once.
    writeFileSync(env.configFile, `${JSON.stringify({
      version: 1,
      greetingName: null,
      accounts: [{ id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null }],
      claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
      windowsName: 'JohnDoe',
      defaultProfile: null,
      knownUpdate: null,
      claudeCheck: { version: '9.9.9.0', failed: [] },
      lastSeenVersion: null,
    }, null, 2)}\n`, 'utf8');

    const third = await launchTauriApp(env, { args: ['--updated'], username: 'JohnDoe' });
    const thirdErrors = trackPageErrors(third.page);
    try {
      await expect(third.page.locator('#whatsnew')).toHaveAttribute('open', '');
      await expect(third.page.locator('#whatsnew-title')).toHaveText(`What's new in ${APP_VERSION}`);
      await waitForConfig(env.configFile, (c) => c.lastSeenVersion === APP_VERSION);
      expect(thirdErrors).toEqual([]);
    } finally {
      await third.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });

  test('launching a second instance exits without creating a second window', async () => {
    const outside = captureOutsideSnapshots();
    const env = createIsolatedEnv('app-single-');
    writeFakeClaudeConfig(env);
    const first = await launchTauriApp(env, { username: 'JohnDoe' });
    const errors = trackPageErrors(first.page);
    try {
      await expect(first.page.locator('.card')).toHaveCount(1);
      const pagesBefore = first.browser.contexts().reduce((sum, ctx) => sum + ctx.pages().length, 0);
      expect(pagesBefore).toBe(1);

      const second = await spawnSecondInstance(env, [], 'JohnDoe');
      expect(second.exitCode).toBe(0);

      // First instance stays responsive with still only one window/page.
      const pagesAfter = first.browser.contexts().reduce((sum, ctx) => sum + ctx.pages().length, 0);
      expect(pagesAfter).toBe(1);
      await expect(first.page.locator('.card .label').first()).toHaveText('Main');
      expect(errors).toEqual([]);
    } finally {
      await first.close();
      assertNothingChangedOutside(outside, env);
      env.cleanup();
    }
  });
});
