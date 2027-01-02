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

// The cards both programs share, and a profile folder that must still be there at the end.
const profile = path.join(env('USERPROFILE'), 'install-test-profile');
mkdirSync(profile, { recursive: true });
writeFileSync(path.join(profile, 'keep.txt'), 'keep');
const config = JSON.stringify({
  version: 1, greetingName: 'John', lastSeenVersion: versionIn(oldDir),
  accounts: [{ id: 'main', label: null, profileDir: null }, { id: 'work', label: 'Work', email: 'johndoe@email.com', profileDir: profile }],
});
const configFile = path.join(env('APPDATA'), 'claude-launcher', 'config.json');
mkdirSync(path.dirname(configFile), { recursive: true });
writeFileSync(configFile, config);
function assertDataKept(): void {
  const now = JSON.parse(readFileSync(configFile, 'utf8')) as { greetingName: string; accounts: { id: string; profileDir: string | null }[] };
  assert.equal(now.greetingName, 'John');
  assert.deepEqual(now.accounts.map((a) => [a.id, a.profileDir]), [['main', null], ['work', profile]]);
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


// Only on the probe branch: the update of 1.0.x again and again, with what every process did.
import { appendFileSync } from 'node:fs';
const log = path.join(out, 'processes.log');
spawn('powershell', ['-NoProfile', '-Command', `
  Register-CimIndicationEvent -Query "SELECT * FROM __InstanceCreationEvent WITHIN 0.2 WHERE TargetInstance ISA 'Win32_Process'" -SourceIdentifier a
  Register-CimIndicationEvent -ClassName Win32_ProcessStopTrace -SourceIdentifier b
  while ($true) { $e = Wait-Event; Remove-Event -EventIdentifier $e.EventIdentifier; $n = $e.SourceEventArgs.NewEvent
    $line = if ($e.SourceIdentifier -eq 'a') { '+{0} {1}' -f $n.TargetInstance.ProcessId, $n.TargetInstance.Name } else { '-{0} {1} {2}' -f $n.ProcessID, $n.ProcessName, $n.ExitStatus }
    Add-Content -LiteralPath '${log}' ('{0:ss.fff} {1}' -f $e.TimeGenerated, $line) }`], { stdio: 'ignore' }).unref();
await sleep(5_000);
const oldKey = `${uninstallKeys}\\2a59b0c9-6058-5ac0-a55c-0e1b53437313`;
let failed = 0;
  const post = (description: string): void => {
    void fetch(`https://api.github.com/repos/${process.env.GITHUB_REPOSITORY}/statuses/${process.env.GITHUB_SHA}`, { method: 'POST',
      headers: { authorization: `Bearer ${process.env.GH_TOKEN}` }, body: JSON.stringify({ state: 'pending', context: process.env.WHO, description: description.slice(0, 139) }) }).catch(() => undefined);
  };
for (let n = 1; n <= 10; n++) {
  const mark = (t: string): void => {
    appendFileSync(path.join(out, 'marks.log'), `--- ${n} ${new Date().toISOString()} ${t}\n`);
    if (t !== 'click') return;
    let seen = readFileSync(log, 'utf8').length, sent = 0;
    const timer = setInterval(() => {
      const all = readFileSync(log, 'utf8');
      const short = all.slice(seen).replace(/C:\\Users\\runneradmin\\AppData\\Local/g, '%L').replace(/"|\r/g, '').split('\n')
        .filter((l) => /!RM .*type(3|4|1000)|FAILED/.test(l)).map((l) => l.slice(0, 120)).join(' | ');
      if (!short) return;
      seen = all.length;
      for (let i = 0; i < Math.min(short.length, 405); i += 135) post(`${n}.${sent++} ${short.slice(i, i + 130)}`);
    }, 200);
    setTimeout(() => clearInterval(timer), 15_000);
  };
  mark('start'); post(`${n} start, failed so far ${failed}`);
  feed = '';
  install(oldDir); mark('old installed');
  const oldFolder = registry(oldKey.replace('\\Microsoft\\Windows\\CurrentVersion\\Uninstall', ''), 'InstallLocation')!;
  const oldExe = path.join(oldFolder, `${OLD}.exe`);
  await until('the old launcher on disk', () => existsSync(oldExe));
  const yml = path.join(oldFolder, 'resources', 'app-update.yml');
  const cache = /^updaterCacheDirName:.*$/m.exec(readFileSync(yml, 'utf8'))![0];
  writeFileSync(yml, `provider: generic\nurl: http://127.0.0.1:8123\n${cache}\n`);
  feed = nextDir;
  const holders = spawn('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', path.resolve('app-tests/holders.ps1'), oldExe, log], { stdio: 'ignore' });
  start(oldExe, ['--remote-debugging-port=9444']);
  const { page } = await connect(9444); mark('connected');
  await page.locator('#update-install').waitFor({ timeout: 60_000 });
  mark('click');
  await page.click('#update-install');
  const ok = await until('new', () => existsSync(exe) && running(exe).length > 0, 60_000).then(() => true, () => false);
  mark(ok ? 'UPDATED' : 'FAILED'); holders.kill();
  console.log(n, ok ? 'updated' : 'FAILED');
  if (!ok) {
    failed += 1;
    console.log(ps("Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'launcher|setup|installer' } | ForEach-Object { $_.CommandLine }"));
    console.log('old on disk', existsSync(oldExe), 'new on disk', existsSync(exe));
    await stop(oldExe);
  }
  await sleep(3_000);
  mark('stop'); await stop(exe); mark('stopped');
  if (existsSync(path.join(folder, 'uninstall.exe'))) execFileSync(path.join(folder, 'uninstall.exe'), ['/S'], { timeout: 60_000, stdio: 'ignore' });
  mark('uninstalled');
  await sleep(4_000);
}
console.log('failed', failed); post(`END failed ${failed}`);
await sleep(3000);
console.log(readFileSync(log, 'utf8'));
process.exit(0);
