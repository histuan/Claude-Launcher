// probe.mjs <installed> <update> [<update> ...]: installs the first folder's setup, then updates through the launcher's own
// dialog to each following folder (dist/ folders with latest.yml). For a CI runner only: it writes to the real user folders.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createReadStream, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import path from 'node:path';
import { chromium } from '@playwright/test';

if (process.env.CI !== 'true') throw new Error('CI runner only');
const [first, ...rest] = process.argv.slice(2);
const out = path.resolve('probe-out');
mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (what, fn, ms = 120_000) => {
  const end = Date.now() + ms;
  for (;;) {
    const value = await fn();
    if (value) return value;
    if (Date.now() > end) throw new Error(`Timed out: ${what}`);
    await sleep(500);
  }
};
const ps = (command) => execFileSync('powershell', ['-NoProfile', '-Command', command], { encoding: 'utf8' }).trim();
const setup = (dir) => path.resolve(dir, readdirSync(dir).find((f) => /^Claude-Launcher-Setup-[\d.]+\.exe$/.test(f)));
const versionOf = (dir) => /Setup-([\d.]+)\.exe$/.exec(setup(dir))[1];

const programs = path.join(process.env.LOCALAPPDATA, 'Programs');
const findExe = () => {
  if (!existsSync(programs)) return null;
  for (const d of readdirSync(programs)) {
    const exe = path.join(programs, d, 'Multi-Account Launcher for Claude.exe');
    if (existsSync(exe)) return exe;
  }
  return null;
};
const fileVersion = (exe) => { try { return ps(`(Get-Item -LiteralPath '${exe}').VersionInfo.ProductVersion`); } catch { return ''; } };
const running = (exe) => ps(`@(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq '${exe}' -and $_.CommandLine -notmatch '--type=' }).ProcessId -join ','`);
const stop = (exe) => ps(`Get-Process | Where-Object { $_.Path -eq '${exe}' } | Stop-Process -Force -ErrorAction SilentlyContinue; exit 0`);

let feed = '';
const asked = [];
const server = createServer((req, res) => {
  const file = path.join(feed, decodeURIComponent(new URL(req.url, 'http://x').pathname));
  asked.push(`${req.method} ${path.basename(file)} ${req.headers.range ?? ''}`.trim());
  if (!existsSync(file)) { res.writeHead(404).end(); return; }
  res.writeHead(200, { 'content-length': statSync(file).size });
  createReadStream(file).pipe(res);
}).listen(0, '127.0.0.1');
await new Promise((r) => server.once('listening', r));
const url = `http://127.0.0.1:${server.address().port}`;

execFileSync(setup(first), ['/S'], { timeout: 180_000 });
const exe = await until('the installed launcher', findExe);
await until('the installer to finish', () => fileVersion(exe).startsWith(versionOf(first)));
console.log(`installed ${fileVersion(exe)} (${path.basename(path.dirname(exe))})`);

// An extra account with a folder that must still be there, untouched, after every update.
const profile = path.join(process.env.USERPROFILE, 'probe-profile');
mkdirSync(profile, { recursive: true });
writeFileSync(path.join(profile, 'keep.txt'), 'keep');
const configFile = path.join(process.env.APPDATA, 'claude-launcher', 'config.json');
mkdirSync(path.dirname(configFile), { recursive: true });
writeFileSync(configFile, JSON.stringify({
  version: 1, greetingName: 'John', lastSeenVersion: versionOf(first),
  accounts: [{ id: 'main', label: null, profileDir: null }, { id: 'probe', label: 'Probe', email: 'johndoe@email.com', profileDir: profile }],
}));

async function open() {
  const port = 20_000 + Math.floor(Math.random() * 20_000);
  spawn(exe, [`--remote-debugging-port=${port}`], { detached: true, stdio: 'ignore' }).unref();
  const browser = await until('the launcher window', () => chromium.connectOverCDP(`http://127.0.0.1:${port}`, { timeout: 2_000 }).catch(() => null), 60_000);
  const page = await until('its page', () => browser.contexts()[0]?.pages()[0], 20_000);
  await page.locator('.card').first().waitFor({ timeout: 30_000 });
  return { browser, page };
}

for (const dir of rest) {
  const from = fileVersion(exe);
  const to = versionOf(dir);
  feed = path.resolve(dir);
  const yml = path.join(path.dirname(exe), 'resources', 'app-update.yml');
  const cache = /^updaterCacheDirName:.*$/m.exec(readFileSync(yml, 'utf8'))[0];
  writeFileSync(yml, `provider: generic\nurl: ${url}\n${cache}\n`);
  const { browser, page } = await open();
  try {
    await page.locator('#update').waitFor({ timeout: 60_000 });
    await page.screenshot({ path: path.join(out, `${to}-offer.png`) });
    assert.match(await page.locator('#update-title').textContent(), new RegExp(to.replaceAll('.', '\\.')));
    await page.click('#update-install');
    await page.locator('#update-progress').waitFor({ timeout: 15_000 });
  } catch (err) {
    await page.screenshot({ path: path.join(out, `${to}-failed.png`) }).catch(() => {});
    throw err;
  }
  const t0 = Date.now();
  await until(`version ${to} on disk`, () => fileVersion(exe).startsWith(to), 240_000);
  await until('the new version to open by itself', () => running(exe), 120_000);
  console.log(`${from} -> ${fileVersion(exe)}: updated and reopened by itself in ${Math.round((Date.now() - t0) / 1000)} s`);
  await browser.close().catch(() => {});
  await sleep(8_000);
  assert.match(running(exe), /^\d+$/, 'exactly one launcher is running');
  stop(exe);
  await until('the launcher to stop', () => !running(exe), 20_000);

  const config = JSON.parse(readFileSync(configFile, 'utf8'));
  assert.deepEqual(config.accounts.map((a) => [a.id, a.label, a.profileDir]), [['main', null, null], ['probe', 'Probe', profile]]);
  assert.equal(config.greetingName, 'John');
  assert.equal(readFileSync(path.join(profile, 'keep.txt'), 'utf8'), 'keep');
  const again = await open();
  await sleep(3_000);
  await again.page.screenshot({ path: path.join(out, `${to}-after.png`) });
  assert.match(await again.page.locator('#version').textContent(), new RegExp(to.replaceAll('.', '\\.')));
  assert.equal(await again.page.locator('.card').count(), 2);
  await again.browser.close().catch(() => {});
  stop(exe);
  await until('the launcher to stop', () => !running(exe), 20_000);
  console.log(`  cards, name and profile folder kept; feed: ${[...new Set(asked.splice(0))].join(' | ')}`);
}
server.close();
console.log('PASSED');
process.exit(0);
