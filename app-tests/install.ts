// Installs, updates and uninstalls for real. CI runner only: it writes to the real user folders and the registry.
// Usage: node app-tests/install.ts <folder with the published 1.0.x setup> <feed of the next version> <feed of the one after>
// (feeds made by scripts/update-feeds.ts; the app is built to look for them at http://127.0.0.1:8123)
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { copyFileSync, createReadStream, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import path from 'node:path';
import { chromium, type Browser, type Page } from '@playwright/test';

if (process.env.CI !== 'true') throw new Error('CI runner only');
const [oldDir, nextDir, laterDir] = process.argv.slice(2).map((d) => path.resolve(d));
if (!oldDir || !nextDir || !laterDir) throw new Error('Usage: install.ts <old> <next> <later>');
const env = (name: string): string => process.env[name] ?? assert.fail(`No ${name}`);

const APP = 'Multi-Account Launcher for AI';
const OLD = 'Multi-Account Launcher for Claude';
const folder = path.join(env('LOCALAPPDATA'), APP);
const exe = path.join(folder, 'multi-account-launcher.exe');
const programsMenu = path.join(env('APPDATA'), 'Microsoft', 'Windows', 'Start Menu', 'Programs');
const desktop = path.join(env('USERPROFILE'), 'Desktop');
const uninstallKeys = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall';
const runKey = 'HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run';
const out = path.resolve('install-out');
mkdirSync(out, { recursive: true });

const sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms));
async function until<T>(what: string, read: () => T | Promise<T>, ms = 120_000): Promise<NonNullable<T>> {
  const end = Date.now() + ms;
  for (;;) {
    const value = await read();
    if (value) return value as NonNullable<T>;
    if (Date.now() > end) throw new Error(`Timed out: ${what}`);
    await sleep(500);
  }
}
const ps = (command: string): string =>
  execFileSync('powershell', ['-NoProfile', '-NonInteractive', '-Command', command], { encoding: 'utf8', timeout: 60_000 }).trim();
const quote = (p: string): string => `'${p.replaceAll("'", "''")}'`;
const versionOfFile = (file: string): string => {
  try { return ps(`(Get-Item -LiteralPath ${quote(file)} -ErrorAction Stop).VersionInfo.ProductVersion`); } catch { return ''; }
};
/** Command lines of the launcher running from exactly that file, without Chromium's own child processes. */
const running = (file: string): string[] =>
  ps(`Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq ${quote(file)} -and $_.CommandLine -notmatch '--type=' } | ForEach-Object { $_.CommandLine }`)
    .split(/\r?\n/).filter(Boolean);
async function stop(file: string): Promise<void> {
  ps(`Get-Process | Where-Object { $_.Path -eq ${quote(file)} } | Stop-Process -Force -ErrorAction SilentlyContinue; exit 0`);
  await until(`${path.basename(file)} to stop`, () => running(file).length === 0, 20_000);
}
const registry = (key: string, name: string): string | null => {
  try {
    const text = execFileSync('reg', ['query', key, '/v', name], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
    return /REG_\w+\s+(.*)/.exec(text)?.[1]?.trim() ?? null;
  } catch { return null; }
};
const setupIn = (dir: string): string => path.join(dir, readdirSync(dir).find((f) => /^Claude-Launcher-Setup-[\d.]+\.exe$/.test(f)) ?? assert.fail(`No setup in ${dir}`));
const versionIn = (dir: string): string => /Setup-([\d.]+)\.exe$/.exec(setupIn(dir))![1]!;
const install = (dir: string): void => { execFileSync(setupIn(dir), ['/S'], { timeout: 180_000 }); };
const shortcuts = (name: string): string[] => [programsMenu, desktop].map((d) => path.join(d, `${name}.lnk`)).filter(existsSync);

// Both updaters ask this server. A request for another feed is a 404, as on a release without that file.
let feed = '';
const server = createServer((req, res) => {
  const file = path.join(feed, path.basename(decodeURIComponent(new URL(req.url ?? '/', 'http://x').pathname)));
  if (!feed || !existsSync(file) || !statSync(file).isFile()) { res.writeHead(404).end(); return; }
  res.writeHead(200, { 'content-length': statSync(file).size });
  createReadStream(file).pipe(res);
});
await new Promise<void>((r) => { server.listen(8123, '127.0.0.1', r); });

// The same two cards for both programs, and a profile folder that must still be there at the end.
const profile = path.join(env('USERPROFILE'), 'install-test-profile');
mkdirSync(profile, { recursive: true });
writeFileSync(path.join(profile, 'keep.txt'), 'keep');
const config = JSON.stringify({
  version: 1, greetingName: 'John', lastSeenVersion: versionIn(oldDir),
  accounts: [{ id: 'main', label: null, profileDir: null }, { id: 'work', label: 'Work', email: 'johndoe@email.com', profileDir: profile }],
});
const configs = ['claude-launcher', 'claude-launcher-tauri-dev'].map((d) => path.join(env('APPDATA'), d, 'config.json'));
for (const file of configs) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, config);
}
function assertDataKept(): void {
  for (const file of configs) {
    const now = JSON.parse(readFileSync(file, 'utf8')) as { greetingName: string; accounts: { id: string; profileDir: string | null }[] };
    assert.equal(now.greetingName, 'John', file);
    assert.deepEqual(now.accounts.map((a) => [a.id, a.profileDir]), [['main', null], ['work', profile]], file);
  }
  assert.equal(readFileSync(path.join(profile, 'keep.txt'), 'utf8'), 'keep');
}

// WebView2 takes this port however the launcher was started, also by the installer.
const PORT = 9333;
execFileSync('reg', ['add', 'HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments', '/v', path.basename(exe),
  '/t', 'REG_SZ', '/d', `--remote-debugging-port=${PORT}`, '/f', '/reg:64'], { stdio: 'ignore' });

async function connect(port: number): Promise<{ browser: Browser; page: Page }> {
  const browser = await until('the launcher window', () => chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 2_000 }).catch(() => null), 60_000);
  const page = await until('its page', () => browser.contexts()[0]?.pages()[0], 20_000);
  await page.locator('.card').first().waitFor({ timeout: 30_000 });
  return { browser, page };
}
const start = (file: string, args: string[] = []): void => { spawn(file, args, { detached: true, stdio: 'ignore' }).unref(); };
const shot = (page: Page, name: string): Promise<unknown> => page.screenshot({ path: path.join(out, `${name}.png`) }).catch(() => undefined);

async function acceptUpdate(page: Page, version: string, name: string): Promise<void> {
  try {
    await page.locator('#update-install').waitFor({ timeout: 60_000 });
    assert.ok((await page.locator('#update-title').textContent())?.includes(version));
    await shot(page, `${name}-offer`);
    await page.click('#update-install');
  } catch (error) {
    await shot(page, `${name}-stuck`);
    throw error;
  }
}

/** The new version is on disk, opened by itself, once, and shows the same cards. */
async function assertUpdatedTo(version: string, name: string, since: number): Promise<void> {
  await until(`${version} on disk`, () => versionOfFile(exe).startsWith(version), 180_000);
  await until(`${version} to open by itself`, () => running(exe).length > 0, 60_000);
  console.log(`  ${version} open by itself ${((Date.now() - since) / 1000).toFixed(0)} s after Install`);
  const { browser, page } = await connect(PORT);
  await until('the version label', async () => (await page.locator('#version').textContent())?.includes(version), 20_000);
  assert.equal(await page.locator('.card').count(), 2);
  await shot(page, name);
  await browser.close().catch(() => undefined);
  await sleep(3_000);
  const lines = running(exe);
  assert.equal(lines.length, 1, lines.join('\n'));
  assert.match(lines[0]!, /--updated/);
  assert.equal(registry(`${uninstallKeys}\\${APP}`, 'DisplayVersion'), version);
}

async function uninstall(): Promise<void> {
  execFileSync(path.join(folder, 'uninstall.exe'), ['/S'], { timeout: 60_000 });
  await until('the uninstaller to finish', () => !existsSync(exe) && registry(`${uninstallKeys}\\${APP}`, 'DisplayVersion') === null, 60_000);
  await sleep(2_000);
  assert.ok(!existsSync(folder), 'the program folder is gone');
  assert.equal(registry(runKey, APP), null, 'no longer opens when Windows starts');
  assert.deepEqual(shortcuts(APP), []);
  assert.ok(!existsSync(path.join(env('LOCALAPPDATA'), 'com.histuan.multi-account-launcher')), 'no WebView2 cache left');
  assertDataKept();
}

const [oldVersion, next, later] = [oldDir, nextDir, laterDir].map(versionIn) as [string, string, string];

console.log(`1. New install of ${next}, then uninstall`);
install(nextDir);
assert.ok(versionOfFile(exe).startsWith(next));
assert.equal(registry(`${uninstallKeys}\\${APP}`, 'DisplayVersion'), next);
assert.deepEqual(shortcuts(APP).map(path.dirname), [programsMenu], 'in the Start menu only');
start(exe);
await (await connect(PORT)).browser.close();
await stop(exe);
execFileSync('reg', ['add', runKey, '/v', APP, '/t', 'REG_SZ', '/d', `"${exe}"`, '/f'], { stdio: 'ignore' });
await uninstall();

console.log(`2. ${oldVersion} updates itself to ${next}`);
install(oldDir);
const oldKey = `${uninstallKeys}\\2a59b0c9-6058-5ac0-a55c-0e1b53437313`;
const oldFolder = registry(oldKey.replace('\\Microsoft\\Windows\\CurrentVersion\\Uninstall', ''), 'InstallLocation') ?? assert.fail('1.0.x did not write its folder');
const oldExe = path.join(oldFolder, `${OLD}.exe`);
await until('the old launcher on disk', () => versionOfFile(oldExe).startsWith(oldVersion));
// Its feed comes from a file beside it: the same updater, pointed at this server.
const yml = path.join(oldFolder, 'resources', 'app-update.yml');
const cache = /^updaterCacheDirName:.*$/m.exec(readFileSync(yml, 'utf8'))![0];
writeFileSync(yml, `provider: generic\nurl: http://127.0.0.1:8123\n${cache}\n`);
feed = nextDir;
start(oldExe, ['--remote-debugging-port=9444']);
{
  const { page } = await connect(9444);
  const since = Date.now();
  await acceptUpdate(page, next, 'from-1.0.x');
  feed = nextDir;
  await assertUpdatedTo(next, 'after-1.0.x', since);
}
assert.ok(!existsSync(oldFolder), '1.0.x is gone');
assert.equal(registry(oldKey, 'DisplayName'), null, '1.0.x is out of the installed apps list');
const cacheFolder = path.join(env('LOCALAPPDATA'), cache.replace(/^updaterCacheDirName:\s*/, '').trim());
assert.ok(!existsSync(path.join(cacheFolder, 'installer.exe')), 'the installers 1.0.x kept are gone');
assert.deepEqual(shortcuts(OLD), []);
assert.deepEqual(shortcuts(APP).map(path.dirname), [programsMenu], 'Start menu only, as 1.0.x');
assertDataKept();
execFileSync('reg', ['add', runKey, '/v', APP, '/t', 'REG_SZ', '/d', `"${exe}"`, '/f'], { stdio: 'ignore' });
await stop(exe);

/** An update that has to be refused, with the launcher left as it was. */
async function assertRefused(from: string, name: string): Promise<{ browser: Browser; page: Page }> {
  feed = from;
  start(exe);
  const app = await connect(PORT);
  await acceptUpdate(app.page, later, name);
  await until('the failure message', async () => await app.page.locator('#update-releases').isVisible(), 60_000);
  await shot(app.page, `${name}-refused`);
  assert.ok(versionOfFile(exe).startsWith(next));
  return app;
}

console.log(`3. ${next} refuses an old installer with its own signature, sold as ${later}`);
const replayed = path.join(out, 'replayed');
mkdirSync(replayed, { recursive: true });
interface Feed { version: string }
writeFileSync(path.join(replayed, 'latest.json'), JSON.stringify({
  ...JSON.parse(readFileSync(path.join(nextDir, 'latest.json'), 'utf8')) as Feed, version: later,
}));
copyFileSync(setupIn(nextDir), path.join(replayed, path.basename(setupIn(nextDir))));
await (await assertRefused(replayed, 'replayed')).browser.close();
await stop(exe);
rmSync(replayed, { recursive: true });

console.log(`   and a ${later} that is not the signed one, then takes the real one`);
const forged = path.join(out, 'forged');
mkdirSync(forged, { recursive: true });
copyFileSync(path.join(laterDir, 'latest.json'), path.join(forged, 'latest.json'));
copyFileSync(setupIn(nextDir), path.join(forged, path.basename(setupIn(laterDir))));
{
  const { browser, page } = await assertRefused(forged, 'forged');
  feed = laterDir;
  const since = Date.now();
  await page.click('#update-install'); // Try again
  await browser.close().catch(() => undefined);
  await assertUpdatedTo(later, 'after-tauri', since);
}
rmSync(forged, { recursive: true });
assert.deepEqual(shortcuts(APP).map(path.dirname), [programsMenu]);
assert.equal(registry(runKey, APP), `"${exe}"`, 'still opens when Windows starts');
assertDataKept();

console.log(`4. Back to ${oldVersion}`);
await stop(exe);
await uninstall();
feed = '';
install(oldDir);
await until('the old launcher on disk', () => versionOfFile(oldExe).startsWith(oldVersion));
start(oldExe, ['--remote-debugging-port=9444']);
{
  const { browser, page } = await connect(9444);
  assert.equal(await page.locator('.card').count(), 2);
  await shot(page, 'back');
  await browser.close().catch(() => undefined);
}
await stop(oldExe);
assertDataKept();
console.log('PASSED');
process.exit(0);
