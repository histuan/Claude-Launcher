// Helper to launch the real compiled Tauri binary in isolated temp folders and attach Playwright over CDP.
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { chromium, type Browser, type Page } from '@playwright/test';

export const DEV_DATA_DIR_NAME = 'claude-launcher-tauri-dev';
export const FAKE_CLAUDE_PACKAGE = 'Claude_9.9.9.0_x64__teste';
export const FAKE_CLAUDE_FAMILY = 'Claude_teste';

export interface IsolatedEnv {
  root: string;
  appdata: string;
  localAppData: string;
  userProfile: string;
  webviewData: string;
  dataDir: string;
  configFile: string;
  photosDir: string;
  profilesDir: string;
  fakeClaudeExe: string;
  cleanup(): void;
}

export interface RunningApp {
  pid: number;
  port: number;
  browser: Browser;
  page: Page;
  stdout: () => string;
  stderr: () => string;
  isAlive: () => boolean;
  waitForExit: (timeoutMs?: number) => Promise<number | null>;
  close(): Promise<void>;
}

export interface FakeProcessInfo {
  pid: number;
  exe: string;
  commandLine: string;
  hasWindow: boolean;
}

interface PathStamp {
  exists: boolean;
  mtimeMs: number;
  entries: string[];
}

export interface OutsideSnapshot {
  paths: Map<string, PathStamp>;
  realClaudePids: number[];
}

function systemPowerShellExe(): string {
  const root = process.env.SystemRoot || process.env.WINDIR || 'C:\\Windows';
  return path.join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe');
}

function runPowerShellSync(script: string, timeoutMs = 15_000): string {
  return execFileSync(
    systemPowerShellExe(),
    ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', script],
    { encoding: 'utf8', windowsHide: true, timeout: timeoutMs },
  );
}

function canonicalPath(p: string): string {
  try {
    return realpathSync.native(p);
  } catch {
    return path.resolve(p);
  }
}

/**
 * Lists PIDs of real Claude Desktop main processes (path in WindowsApps\Claude_*\app\Claude.exe outside temp).
 * Returns ONLY PIDs: never prints or logs command lines or profile paths.
 */
export function listRealClaudePids(): number[] {
  const tempNorm = canonicalPath(os.tmpdir()).toLowerCase();
  const escapedTemp = tempNorm.replace(/'/g, "''");
  const script = [
    `$t = '${escapedTemp}';`,
    "Get-CimInstance Win32_Process -Filter \"Name='claude.exe'\" | Where-Object {",
    "  $p = $_.ExecutablePath; $c = $_.CommandLine;",
    "  $p -and ($p -match '\\\\WindowsApps\\\\Claude_[^\\\\]+\\\\app\\\\Claude\\.exe$') -and",
    "  (-not $p.ToLowerInvariant().StartsWith($t)) -and",
    "  (-not ($c -and $c -match '(^|\\s)\"?--type='))",
    '} | Select-Object -ExpandProperty ProcessId',
  ].join(' ');
  const out = runPowerShellSync(script);
  return out
    .split(/\r?\n/)
    .map((line) => Number.parseInt(line.trim(), 10))
    .filter((n) => Number.isInteger(n) && n > 0)
    .sort((a, b) => a - b);
}

function snapshotPath(target: string): PathStamp | null {
  try {
    if (!existsSync(target)) {
      return { exists: false, mtimeMs: 0, entries: [] };
    }
    const st = statSync(target);
    const entries = st.isDirectory() ? readdirSync(target).sort() : [];
    return { exists: true, mtimeMs: st.mtimeMs, entries };
  } catch {
    // Path may be outside sandbox or inaccessible; skip only unreadable real paths.
    return null;
  }
}

export function captureOutsideSnapshots(): OutsideSnapshot {
  const watched: string[] = [process.cwd()];
  if (process.env.APPDATA) {
    watched.push(path.join(process.env.APPDATA, DEV_DATA_DIR_NAME));
    watched.push(path.join(process.env.APPDATA, 'claude-launcher'));
    watched.push(path.join(process.env.APPDATA, 'claude-launcher', 'config.json'));
  }
  if (process.env.LOCALAPPDATA) {
    watched.push(path.join(process.env.LOCALAPPDATA, 'ClaudeLauncher'));
  }
  if (process.env.USERPROFILE) {
    watched.push(path.join(process.env.USERPROFILE, 'ClaudeProfiles'));
  }
  const paths = new Map<string, PathStamp>();
  for (const target of watched) {
    const snap = snapshotPath(target);
    if (snap) paths.set(target, snap);
  }
  return {
    paths,
    realClaudePids: listRealClaudePids(),
  };
}

export function assertNothingChangedOutside(before: OutsideSnapshot, env?: IsolatedEnv): void {
  if (env) {
    // Development builds must never write to the production folder name even inside the temp APPDATA.
    const prodDirInTemp = path.join(env.appdata, 'claude-launcher');
    if (existsSync(prodDirInTemp)) {
      throw new Error(`Tauri dev build created production folder name inside temp APPDATA: ${prodDirInTemp}`);
    }
  }
  for (const [target, prev] of before.paths) {
    const after = snapshotPath(target);
    if (!after) continue;
    if (
      after.exists !== prev.exists
      || after.mtimeMs !== prev.mtimeMs
      || JSON.stringify(after.entries) !== JSON.stringify(prev.entries)
    ) {
      throw new Error(
        `Tauri app touched a path outside isolated temp folders: ${target} `
        + `(before=${JSON.stringify(prev)}, after=${JSON.stringify(after)})`,
      );
    }
  }
  const afterPids = listRealClaudePids();
  if (JSON.stringify(afterPids) !== JSON.stringify(before.realClaudePids)) {
    throw new Error(
      `Real Claude Desktop PIDs changed during test (before=[${before.realClaudePids.join(', ')}], `
      + `after=[${afterPids.join(', ')}])`,
    );
  }
}

export function resolveAppExe(): string {
  const fromEnv = process.env.TAURI_APP_EXE?.trim();
  if (fromEnv) {
    if (!existsSync(fromEnv)) throw new Error(`TAURI_APP_EXE does not exist: ${fromEnv}`);
    return path.resolve(fromEnv);
  }
  const candidates = [
    path.resolve('src-tauri/target/debug/multi-account-launcher.exe'),
    path.resolve('src-tauri/target/release/multi-account-launcher.exe'),
  ];
  const found = candidates.find((p) => existsSync(p));
  if (!found) {
    throw new Error(
      `Compiled Tauri binary not found. Checked:\n${candidates.join('\n')}\n`
      + 'Build with `cargo build --manifest-path src-tauri/Cargo.toml` first.',
    );
  }
  return found;
}

export function resolveFakeClaudeSourceExe(): string {
  const fromEnv = process.env.FAKE_CLAUDE_EXE?.trim();
  if (fromEnv) {
    if (!existsSync(fromEnv)) throw new Error(`FAKE_CLAUDE_EXE does not exist: ${fromEnv}`);
    return path.resolve(fromEnv);
  }
  const candidates = [
    path.resolve('tools/fake-claude/target/debug/Claude.exe'),
    path.resolve('tools/fake-claude/target/release/Claude.exe'),
  ];
  const found = candidates.find((p) => existsSync(p));
  if (!found) {
    throw new Error(
      `Compiled fake Claude binary not found. Checked:\n${candidates.join('\n')}\n`
      + 'Build with `cargo build --manifest-path tools/fake-claude/Cargo.toml` first.',
    );
  }
  return found;
}

export function writeFakeClaudeConfig(
  env: IsolatedEnv,
  overrides: Record<string, unknown> = {},
): void {
  mkdirSync(env.dataDir, { recursive: true });
  const base = {
    version: 1,
    greetingName: null,
    accounts: [
      { id: 'main', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null },
    ],
    claudeApp: { exe: env.fakeClaudeExe, family: FAKE_CLAUDE_FAMILY },
    windowsName: 'JohnDoe',
    defaultProfile: null,
    knownUpdate: null,
    claudeCheck: null,
    lastSeenVersion: '1.0.5',
    ...overrides,
  };
  writeFileSync(env.configFile, `${JSON.stringify(base, null, 2)}\n`, 'utf8');
}

export function createIsolatedEnv(prefix = 'launcher-app-'): IsolatedEnv {
  const root = canonicalPath(mkdtempSync(path.join(os.tmpdir(), prefix)));
  // Edge/WebView2 136+ resolves %USERPROFILE%\AppData\Local when validating that --user-data-dir is non-default
  // before opening --remote-debugging-port; keeping AppData inside the temp USERPROFILE satisfies that check.
  const userProfile = path.join(root, 'UserProfile');
  const appdata = path.join(userProfile, 'AppData', 'Roaming');
  const localAppData = path.join(userProfile, 'AppData', 'Local');
  const webviewData = path.join(root, 'WebView2');
  const profilesDir = path.join(userProfile, 'ClaudeProfiles');
  const fakeAppDir = path.join(root, 'WindowsApps', FAKE_CLAUDE_PACKAGE, 'app');
  for (const dir of [userProfile, appdata, localAppData, webviewData, fakeAppDir]) {
    mkdirSync(dir, { recursive: true });
  }
  const fakeClaudeExe = path.join(fakeAppDir, 'Claude.exe');
  copyFileSync(resolveFakeClaudeSourceExe(), fakeClaudeExe);

  const dataDir = path.join(appdata, DEV_DATA_DIR_NAME);
  return {
    root,
    appdata,
    localAppData,
    userProfile,
    webviewData,
    dataDir,
    configFile: path.join(dataDir, 'config.json'),
    photosDir: path.join(dataDir, 'photos'),
    profilesDir,
    fakeClaudeExe,
    cleanup() {
      // Safety net: ensure no fake process from inside this test's temp root was left behind.
      const leftover = listProcessesInDir(root);
      killFakeProcesses(root);
      for (let attempt = 0; attempt < 20; attempt++) {
        try {
          rmSync(root, { recursive: true, force: true });
          break;
        } catch {
          Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 150);
        }
      }
      if (existsSync(root)) {
        rmSync(root, { recursive: true, force: true });
      }
      if (leftover.length > 0) {
        throw new Error(
          `Fake Claude process(es) leaked after test cleanup: PIDs [${leftover.map((p) => p.pid).join(', ')}]`,
        );
      }
    },
  };
}

/** Lists processes whose ExecutablePath lives strictly inside `rootDir` (never touches anything outside). */
export function listProcessesInDir(rootDir: string): FakeProcessInfo[] {
  const prefix = `${canonicalPath(rootDir).toLowerCase()}${path.sep}`;
  const escaped = prefix.replace(/'/g, "''");
  const script = [
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8;',
    `$root = '${escaped}';`,
    '$w = @{}; Get-Process -ErrorAction SilentlyContinue | ForEach-Object { $w[[int]$_.Id] = [int64]$_.MainWindowHandle };',
    'ConvertTo-Json -Compress -InputObject @(Get-CimInstance Win32_Process | Where-Object {',
    '  $_.ExecutablePath -and $_.ExecutablePath.ToLowerInvariant().StartsWith($root)',
    "} | Select-Object ProcessId, ExecutablePath, CommandLine, @{n='MainWindowHandle';e={$w[[int]$_.ProcessId]}})",
  ].join(' ');
  const out = runPowerShellSync(script).trim();
  if (!out) return [];
  const parsed: unknown = JSON.parse(out);
  const items = Array.isArray(parsed) ? parsed : [parsed];
  const result: FakeProcessInfo[] = [];
  for (const item of items) {
    if (typeof item !== 'object' || item === null) continue;
    const rec = item as Record<string, unknown>;
    if (typeof rec.ProcessId !== 'number' || typeof rec.ExecutablePath !== 'string') continue;
    result.push({
      pid: rec.ProcessId,
      exe: rec.ExecutablePath,
      commandLine: typeof rec.CommandLine === 'string' ? rec.CommandLine : '',
      hasWindow: typeof rec.MainWindowHandle === 'number' && rec.MainWindowHandle !== 0,
    });
  }
  return result;
}

/**
 * Ends the processes running from inside `rootDir` (all of them, or only `onlyPid`). A PID remembered from earlier is
 * never trusted alone: Windows reuses PIDs, so it could belong to another program (even the real Claude) by now. Never use `taskkill /T`:
 * it follows parent PIDs, and the real Claude's parent (a launcher that already closed) has a PID that can be reused.
 */
export function killFakeProcesses(rootDir: string, onlyPid?: number): void {
  const pids = listProcessesInDir(rootDir).map((p) => p.pid).filter((pid) => onlyPid === undefined || pid === onlyPid);
  if (pids.length === 0) return;
  try {
    execFileSync('taskkill', ['/F', ...pids.flatMap((pid) => ['/PID', String(pid)])], { stdio: 'ignore', windowsHide: true });
  } catch {
    // Some may have exited on their own; waitForFakeProcessesGone checks the result.
  }
}

export async function waitForFakeProcessesGone(rootDir: string, timeoutMs = 8_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (listProcessesInDir(rootDir).length === 0) return;
    await new Promise((r) => setTimeout(r, 150));
  }
  const still = listProcessesInDir(rootDir);
  if (still.length > 0) {
    throw new Error(`Fake process(es) still running in temp dir: PIDs [${still.map((p) => p.pid).join(', ')}]`);
  }
}

/** Refuses to start the app unless config.json points claudeApp.exe to an existing fake Claude inside env.root. */
function assertConfigPointsToFakeClaude(env: IsolatedEnv): void {
  if (!existsSync(env.configFile)) {
    throw new Error(
      `Safety guard refused to launch Tauri app: ${env.configFile} does not exist. `
      + 'Pre-populate config.json with claudeApp pointing to env.fakeClaudeExe so the real Claude is never looked up.',
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(readFileSync(env.configFile, 'utf8'));
  } catch (err) {
    throw new Error(`Safety guard refused to launch Tauri app: invalid JSON in ${env.configFile}: ${String(err)}`);
  }
  const claudeApp = (parsed as { claudeApp?: { exe?: unknown } } | null)?.claudeApp;
  const exe = typeof claudeApp?.exe === 'string' ? claudeApp.exe : '';
  const rootPrefix = `${path.resolve(env.root).toLowerCase()}${path.sep}`;
  const resolvedExe = exe ? path.resolve(exe) : '';
  const insideTemp = resolvedExe.toLowerCase().startsWith(rootPrefix);
  const looksLikeFakeMsix = /\\windowsapps\\claude_[^\\]+\\app\\claude\.exe$/i.test(resolvedExe);
  if (!insideTemp || !looksLikeFakeMsix || !existsSync(resolvedExe)) {
    throw new Error(
      `Safety guard refused to launch Tauri app: claudeApp.exe must point to an existing fake Claude inside ${env.root} `
      + `(got ${JSON.stringify(exe)})`,
    );
  }
}

export async function getFreePort(): Promise<number> {
  return new Promise<number>((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      if (!addr || typeof addr === 'string') {
        server.close(() => reject(new Error('Could not obtain a free TCP port')));
        return;
      }
      const { port } = addr;
      server.close((err) => (err ? reject(err) : resolve(port)));
    });
  });
}

function waitForExit(child: ChildProcess, timeoutMs = 10_000): Promise<number | null> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve(child.exitCode);
  return new Promise<number | null>((resolve) => {
    const timer = setTimeout(() => {
      child.off('exit', onExit);
      resolve(child.exitCode);
    }, timeoutMs);
    const onExit = (code: number | null): void => {
      clearTimeout(timer);
      resolve(code);
    };
    child.once('exit', onExit);
  });
}

async function waitForCdpReady(
  port: number,
  child: ChildProcess,
  getStderr: () => string,
  timeoutMs = 20_000,
): Promise<string> {
  const endpoint = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`Tauri app exited early (code ${child.exitCode}) before CDP was ready.\nstderr:\n${getStderr()}`);
    }
    try {
      const res = await fetch(`${endpoint}/json/version`, { signal: AbortSignal.timeout(500) });
      if (res.ok) return endpoint;
    } catch {
      // CDP endpoint not listening yet; retry shortly.
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`Timed out waiting for WebView2 CDP on ${endpoint}.\nstderr:\n${getStderr()}`);
}

async function waitForPage(browser: Browser, timeoutMs = 15_000): Promise<Page> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    for (const ctx of browser.contexts()) {
      const pages = ctx.pages();
      if (pages.length > 0) return pages[0]!;
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error('Connected over CDP, but no WebView2 page was found');
}

export interface LaunchOptions {
  args?: string[];
  username?: string;
  /**
   * Explicit opt-out ONLY for config-only tests (missing/corrupt/legacy fixture) that never click any account card.
   * All other tests must point config.json `claudeApp` to `env.fakeClaudeExe`.
   */
  allowConfigOnlyWithoutFakeClaude?: boolean;
}

const HKLM_WV2_ARGS_KEY = 'HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\AdditionalBrowserArguments';
const HKLM_WV2_UDF_KEY = 'HKLM\\SOFTWARE\\Policies\\Microsoft\\Edge\\WebView2\\UserDataFolder';

function useHklmPolicyForElevatedCi(): boolean {
  return process.env.CI === 'true' && process.env.TAURI_APP_USE_HKLM_POLICY === '1';
}

function setElevatedCiWebView2Policy(exeName: string, port: number, webviewData: string): () => void {
  execFileSync('reg', ['add', HKLM_WV2_ARGS_KEY, '/v', exeName, '/t', 'REG_SZ', '/d', `--remote-debugging-port=${port}`, '/f', '/reg:64'], {
    stdio: 'ignore',
    windowsHide: true,
  });
  execFileSync('reg', ['add', HKLM_WV2_UDF_KEY, '/v', exeName, '/t', 'REG_SZ', '/d', webviewData, '/f', '/reg:64'], {
    stdio: 'ignore',
    windowsHide: true,
  });
  let cleaned = false;
  return () => {
    if (cleaned) return;
    cleaned = true;
    for (const key of [HKLM_WV2_ARGS_KEY, HKLM_WV2_UDF_KEY]) {
      try {
        execFileSync('reg', ['delete', key, '/v', exeName, '/f', '/reg:64'], {
          stdio: 'ignore',
          windowsHide: true,
        });
      } catch {
        // Key or value may already be absent.
      }
    }
  };
}

export async function launchTauriApp(env: IsolatedEnv, options: LaunchOptions = {}): Promise<RunningApp> {
  if (!options.allowConfigOnlyWithoutFakeClaude) {
    assertConfigPointsToFakeClaude(env);
  }

  const exe = resolveAppExe();
  const port = await getFreePort();
  const clearPolicy = useHklmPolicyForElevatedCi()
    ? setElevatedCiWebView2Policy(path.basename(exe), port, env.webviewData)
    : () => {};
  const childEnv: NodeJS.ProcessEnv = {
    ...process.env,
    APPDATA: env.appdata,
    LOCALAPPDATA: env.localAppData,
    USERPROFILE: env.userProfile,
    USERNAME: options.username ?? 'JohnDoe',
    WEBVIEW2_USER_DATA_FOLDER: env.webviewData,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
  };

  let out = '';
  let err = '';
  const child = spawn(exe, options.args ?? [], {
    env: childEnv,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  child.stdout?.on('data', (chunk: Buffer) => { out += chunk.toString('utf8'); });
  child.stderr?.on('data', (chunk: Buffer) => { err += chunk.toString('utf8'); });

  const pid = child.pid;
  if (!pid) {
    clearPolicy();
    throw new Error('Failed to spawn Tauri process (no PID)');
  }

  let browser: Browser | null = null;
  try {
    const endpoint = await waitForCdpReady(port, child, () => err);
    browser = await chromium.connectOverCDP(endpoint);
    const page = await waitForPage(browser);
    await page.locator('.card').first().waitFor({ state: 'visible', timeout: 15_000 });

    let closed = false;
    return {
      pid,
      port,
      browser,
      page,
      stdout: () => out,
      stderr: () => err,
      isAlive: () => child.exitCode === null && child.signalCode === null,
      waitForExit: (timeoutMs = 15_000) => waitForExit(child, timeoutMs),
      async close() {
        if (closed) return;
        closed = true;
        try {
          await browser?.close();
        } catch {
          // Ignore CDP close errors when shutting down the host process.
        }
        if (child.exitCode === null && child.signalCode === null) {
          child.kill();
          await waitForExit(child);
        }
        clearPolicy();
      },
    };
  } catch (error) {
    try {
      await browser?.close();
    } catch {
      // Ignore cleanup errors.
    }
    child.kill();
    await waitForExit(child);
    clearPolicy();
    throw error;
  }
}

export function spawnSecondInstance(
  env: IsolatedEnv,
  args: string[] = [],
  username = 'JohnDoe',
): Promise<{ exitCode: number | null; stdout: string; stderr: string }> {
  const exe = resolveAppExe();
  return new Promise((resolve, reject) => {
    let out = '';
    let err = '';
    const child = spawn(exe, args, {
      env: {
        ...process.env,
        APPDATA: env.appdata,
        LOCALAPPDATA: env.localAppData,
        USERPROFILE: env.userProfile,
        USERNAME: username,
        WEBVIEW2_USER_DATA_FOLDER: env.webviewData,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    child.stdout?.on('data', (chunk: Buffer) => { out += chunk.toString('utf8'); });
    child.stderr?.on('data', (chunk: Buffer) => { err += chunk.toString('utf8'); });

    const timer = setTimeout(() => {
      child.kill();
      reject(new Error(`Second instance did not exit within 10 s.\nstderr:\n${err}`));
    }, 10_000);

    child.on('error', (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on('exit', (code) => {
      clearTimeout(timer);
      resolve({ exitCode: code, stdout: out, stderr: err });
    });
  });
}
