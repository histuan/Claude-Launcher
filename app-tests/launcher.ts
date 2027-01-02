// Helper to launch the real compiled Tauri binary in isolated temp folders and attach Playwright over CDP.
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { chromium, type Browser, type Page } from '@playwright/test';
import { strings } from '../src/renderer/strings.js';

const DEBUG_DIR_NAME = 'claude-launcher-tauri-dev';
/** A debug build has folders of its own; a release build uses the real ones (`store.rs`, `marker.rs`). */
export const isDebugBuild = (): boolean => /[\\/]debug[\\/]/i.test(resolveAppExe());
export const dataDirName = (): string => (isDebugBuild() ? DEBUG_DIR_NAME : 'claude-launcher');
export const localDirName = (): string => (isDebugBuild() ? DEBUG_DIR_NAME : 'ClaudeLauncher');
export const FAKE_CLAUDE_PACKAGE = 'Claude_9.9.9.0_x64__teste';
export const FAKE_CLAUDE_FAMILY = 'Claude_teste';
/** Version the compiled app reports (`tauri.conf.json` reads it from package.json), so a release bump needs no test change. */
export const APP_VERSION = (JSON.parse(readFileSync(path.resolve('package.json'), 'utf8')) as { version: string }).version;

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

export interface RawApp {
  pid: number;
  stdout: () => string;
  stderr: () => string;
  isAlive: () => boolean;
  waitForExit: (timeoutMs?: number) => Promise<number | null>;
  close(): Promise<void>;
}

export interface MainWindowInfo {
  hwnd: string;
  visible: boolean;
  minimized: boolean;
  foreground: boolean;
  title: string;
}

export interface NativeDialogInfo {
  hwnd: string;
  title: string;
  body: string;
}

export type ClipboardSnapshot =
  | { kind: 'empty' }
  | { kind: 'text'; text: string }
  | { kind: 'nonText'; formats: string[] };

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
    watched.push(path.join(process.env.APPDATA, DEBUG_DIR_NAME));
    watched.push(path.join(process.env.APPDATA, 'claude-launcher'));
    watched.push(path.join(process.env.APPDATA, 'claude-launcher', 'config.json'));
  }
  if (process.env.LOCALAPPDATA) {
    watched.push(path.join(process.env.LOCALAPPDATA, 'ClaudeLauncher'));
    watched.push(path.join(process.env.LOCALAPPDATA, DEBUG_DIR_NAME));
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
  if (env && isDebugBuild()) {
    // Development builds must never write to the real launcher's folders, here inside the temporary profile.
    for (const dir of [path.join(env.appdata, 'claude-launcher'), path.join(env.localAppData, 'ClaudeLauncher')]) {
      if (existsSync(dir)) throw new Error(`A development build used the real launcher's folder name: ${dir}`);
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

export function resolveFakeMcpSourceExe(): string {
  const claudeExe = resolveFakeClaudeSourceExe();
  const sibling = path.join(path.dirname(claudeExe), 'fake-mcp-server.exe');
  if (!existsSync(sibling)) {
    throw new Error(
      `Compiled fake MCP grandchild binary not found at: ${sibling}\n`
      + 'Build with `cargo build --manifest-path tools/fake-claude/Cargo.toml` first.',
    );
  }
  return sibling;
}

export function isFakeClaudeMain(proc: FakeProcessInfo): boolean {
  return path.basename(proc.exe).toLowerCase() === 'claude.exe' && !proc.commandLine.includes('--type=');
}

export type FakeCookieMode = 'signed_in' | 'signed_out' | 'expired' | 'empty' | 'locked';

/** Uses the stand-in Claude binary to write a real SQLite Cookies DB with synthetic placeholder data. */
export function seedFakeCookies(
  env: IsolatedEnv,
  profileDir: string,
  mode: FakeCookieMode,
  accountKeys?: 'present' | 'none',
): void {
  const args = [`--seed-cookies=${mode}`, `--user-data-dir=${profileDir}`];
  if (accountKeys) args.push(`--account-keys=${accountKeys}`);
  execFileSync(env.fakeClaudeExe, args, { windowsHide: true, timeout: 15_000 });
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
    claudeCheck: { version: '9.9.9.0', failed: [] },
    lastSeenVersion: APP_VERSION,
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
  copyFileSync(resolveFakeMcpSourceExe(), path.join(fakeAppDir, 'fake-mcp-server.exe'));

  const dataDir = path.join(appdata, dataDirName());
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

/**
 * Waits, without attaching, until the launcher's own script has run. Attaching while the first navigation is still pending
 * can leave the page on about:blank until the test gives up (seen on slow CI machines).
 */
async function waitForCdpReady(
  port: number,
  child: ChildProcess,
  getStderr: () => string,
  timeoutMs = 40_000, // the first WebView2 of a CI runner took more than 20 s once
): Promise<string> {
  const endpoint = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + timeoutMs;
  let targets = 'none';
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`Tauri app exited early (code ${child.exitCode}) before CDP was ready.\nstderr:\n${getStderr()}`);
    }
    try {
      const res = await fetch(`${endpoint}/json/list`, { signal: AbortSignal.timeout(500) });
      targets = await res.text();
      if ((JSON.parse(targets) as { title: string }[]).some((target) => target.title === strings.appName)) return endpoint;
    } catch {
      // CDP endpoint not listening yet; retry shortly.
    }
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error(`Timed out waiting for the launcher page on ${endpoint}.\nTargets: ${targets}\nstderr:\n${getStderr()}`);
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

/** What the app and its page look like when the cards never appear: a slow machine, a stuck command and a lost page differ here. */
async function describeStuckStart(
  page: Page,
  endpoint: string,
  env: IsolatedEnv,
  getStderr: () => string,
): Promise<string> {
  const within = <T>(work: Promise<T>): Promise<T | string> =>
    Promise.race([
      work.catch((error: unknown) => `failed: ${String(error)}`),
      new Promise<string>((resolve) => setTimeout(() => resolve('no answer in 3 s'), 3_000)),
    ]);
  const log = path.join(env.dataDir, 'sign-in-timings.log');
  const facts = {
    playwrightUrl: page.url(),
    targets: await within(fetch(`${endpoint}/json/list`).then((res) => res.text())),
    page: await within(
      page.evaluate(() => ({
        url: location.href,
        readyState: document.readyState,
        sincePageStartMs: Math.round(performance.now()),
        scripts: performance.getEntriesByType('resource').map((r) => `${r.name} ${Math.round(r.duration)} ms`),
        body: document.body?.innerText.slice(0, 300),
      })),
    ),
    getState: await within(
      page.evaluate(async () => {
        const from = performance.now();
        await (window as unknown as { launcher: { getState(): Promise<unknown> } }).launcher.getState();
        return `answered in ${Math.round(performance.now() - from)} ms`;
      }),
    ),
    configSaved: existsSync(env.configFile),
    timingsLog: existsSync(log) ? readFileSync(log, 'utf8').slice(-1_500) : null,
    stderr: getStderr().slice(-1_500),
  };
  return `The cards never appeared. State of the app:\n${JSON.stringify(facts, null, 2)}`;
}

export interface LaunchOptions {
  /** Called before the window exists, for a start that asks something first. */
  onSpawn?: (pid: number) => void;
  args?: string[];
  username?: string;
  extraBrowserArgs?: string[];
  envOverrides?: Record<string, string | undefined>;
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

function setElevatedCiWebView2Policy(exeName: string, browserArgs: string | null, webviewData: string): () => void {
  if (browserArgs) {
    execFileSync('reg', ['add', HKLM_WV2_ARGS_KEY, '/v', exeName, '/t', 'REG_SZ', '/d', browserArgs, '/f', '/reg:64'], {
      stdio: 'ignore',
      windowsHide: true,
    });
  }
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

function buildChildEnv(
  env: IsolatedEnv,
  options: LaunchOptions,
  browserArgs: string | null,
): NodeJS.ProcessEnv {
  const childEnv: NodeJS.ProcessEnv = {
    ...process.env,
    APPDATA: env.appdata,
    LOCALAPPDATA: env.localAppData,
    USERPROFILE: env.userProfile,
    USERNAME: options.username ?? 'JohnDoe',
    WEBVIEW2_USER_DATA_FOLDER: env.webviewData,
  };
  if (browserArgs) {
    childEnv.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = browserArgs;
  } else {
    delete childEnv.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS;
  }
  if (options.envOverrides) {
    for (const [key, value] of Object.entries(options.envOverrides)) {
      if (value === undefined) {
        delete childEnv[key];
      } else {
        childEnv[key] = value;
      }
    }
  }
  return childEnv;
}

export async function launchTauriApp(env: IsolatedEnv, options: LaunchOptions = {}): Promise<RunningApp> {
  if (!options.allowConfigOnlyWithoutFakeClaude) {
    assertConfigPointsToFakeClaude(env);
  }

  const exe = resolveAppExe();
  const port = await getFreePort();
  const browserArgs = [`--remote-debugging-port=${port}`, ...(options.extraBrowserArgs ?? [])].join(' ');
  const clearPolicy = useHklmPolicyForElevatedCi()
    ? setElevatedCiWebView2Policy(path.basename(exe), browserArgs, env.webviewData)
    : () => {};
  const childEnv = buildChildEnv(env, options, browserArgs);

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
  options.onSpawn?.(pid);

  let browser: Browser | null = null;
  try {
    const endpoint = await waitForCdpReady(port, child, () => err);
    browser = await chromium.connectOverCDP(endpoint);
    const page = await waitForPage(browser);
    try {
      await page.locator('.card').first().waitFor({ state: 'visible', timeout: 15_000 });
    } catch (error) {
      const where = await describeStuckStart(page, endpoint, env, () => err);
      throw new Error(`${error instanceof Error ? error.message : String(error)}\n${where}`);
    }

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

/**
 * Spawns the Tauri binary directly without CDP attachment (for JS-disabled fallback and startup error tests).
 */
export function spawnRawTauriApp(env: IsolatedEnv, options: LaunchOptions = {}): RawApp {
  if (!options.allowConfigOnlyWithoutFakeClaude) {
    assertConfigPointsToFakeClaude(env);
  }

  const exe = resolveAppExe();
  const browserArgs = options.extraBrowserArgs?.length ? options.extraBrowserArgs.join(' ') : null;
  const clearPolicy = useHklmPolicyForElevatedCi()
    ? setElevatedCiWebView2Policy(path.basename(exe), browserArgs, env.webviewData)
    : () => {};
  const childEnv = buildChildEnv(env, options, browserArgs);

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

  let closed = false;
  return {
    pid,
    stdout: () => out,
    stderr: () => err,
    isAlive: () => child.exitCode === null && child.signalCode === null,
    waitForExit: (timeoutMs = 15_000) => waitForExit(child, timeoutMs),
    async close() {
      if (closed) return;
      closed = true;
      if (child.exitCode === null && child.signalCode === null) {
        child.kill();
        await waitForExit(child);
      }
      clearPolicy();
    },
  };
}

const WIN32_WINDOW_HELPER = `
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class LauncherWin32 {
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr hWndParent, EnumWindowsProc lpEnumFunc, IntPtr lParam);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr hWnd, uint uCmd);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);
  [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] public static extern IntPtr GetWindowLongPtrW(IntPtr hWnd, int nIndex);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

  public const uint GW_OWNER = 4;
  public const int GWL_EXSTYLE = -20;
  public const long WS_EX_TOOLWINDOW = 0x00000080L;
  public const uint WM_CLOSE = 0x0010;

  public static string GetText(IntPtr hWnd) {
    var sb = new StringBuilder(2048);
    int len = GetWindowTextW(hWnd, sb, sb.Capacity);
    return len > 0 ? sb.ToString(0, len) : "";
  }

  public static string GetClass(IntPtr hWnd) {
    var sb = new StringBuilder(256);
    int len = GetClassNameW(hWnd, sb, sb.Capacity);
    return len > 0 ? sb.ToString(0, len) : "";
  }

  public static List<IntPtr> FindTopLevel(uint targetPid) {
    var list = new List<IntPtr>();
    EnumWindows((hwnd, _) => {
      uint pid;
      GetWindowThreadProcessId(hwnd, out pid);
      if (pid == targetPid) list.Add(hwnd);
      return true;
    }, IntPtr.Zero);
    return list;
  }

  public static List<string> ChildStaticTexts(IntPtr parent) {
    var texts = new List<string>();
    EnumChildWindows(parent, (child, _) => {
      if (GetClass(child).Equals("Static", StringComparison.OrdinalIgnoreCase)) {
        string t = GetText(child);
        if (!string.IsNullOrEmpty(t)) texts.Add(t);
      }
      return true;
    }, IntPtr.Zero);
    return texts;
  }

  public static IntPtr FindChildByClass(IntPtr parent, string className) {
    IntPtr found = IntPtr.Zero;
    EnumChildWindows(parent, (child, _) => {
      if (GetClass(child).Equals(className, StringComparison.OrdinalIgnoreCase)) {
        found = child;
        return false;
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
`;

/** Inspects the launcher's own main top-level window (ignoring the single-instance WS_EX_TOOLWINDOW and #32770 dialogs). */
export function getMainWindowInfo(pid: number): MainWindowInfo | null {
  const script = [
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8;',
    WIN32_WINDOW_HELPER,
    `$fg = [LauncherWin32]::GetForegroundWindow();`,
    `$found = $null;`,
    `foreach ($h in [LauncherWin32]::FindTopLevel([uint32]${pid})) {`,
    `  if ([LauncherWin32]::GetWindow($h, [LauncherWin32]::GW_OWNER) -ne [IntPtr]::Zero) { continue }`,
    `  $ex = [LauncherWin32]::GetWindowLongPtrW($h, [LauncherWin32]::GWL_EXSTYLE).ToInt64();`,
    `  if (($ex -band [LauncherWin32]::WS_EX_TOOLWINDOW) -ne 0) { continue }`,
    `  $cls = [LauncherWin32]::GetClass($h);`,
    `  if ($cls -eq '#32770') { continue }`,
    `  $title = [LauncherWin32]::GetText($h);`,
    `  if ($title -notlike '*Multi-Account Launcher*') { continue }`,
    `  $found = [pscustomobject]@{`,
    `    hwnd = [string]$h.ToInt64();`,
    `    visible = [LauncherWin32]::IsWindowVisible($h);`,
    `    minimized = [LauncherWin32]::IsIconic($h);`,
    `    foreground = ($h -eq $fg);`,
    `    title = $title`,
    `  };`,
    `  break`,
    `}`,
    `if ($null -ne $found) { ConvertTo-Json -Compress -InputObject $found }`,
  ].join('\n');
  const out = runPowerShellSync(script).trim();
  if (!out) return null;
  return JSON.parse(out) as MainWindowInfo;
}

/** Sends a Win32 window state command strictly to the launcher's main window handle (found by PID). */
export function sendMainWindowAction(pid: number, action: 'minimize' | 'hide' | 'close'): boolean {
  const info = getMainWindowInfo(pid);
  if (!info) return false;
  const op = action === 'minimize'
    ? `[void][LauncherWin32]::ShowWindow($h, 6)`
    : action === 'hide'
      ? `[void][LauncherWin32]::ShowWindow($h, 0)`
      : `[void][LauncherWin32]::PostMessageW($h, [LauncherWin32]::WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero)`;
  const script = [
    WIN32_WINDOW_HELPER,
    `$h = [IntPtr][Int64]${info.hwnd};`,
    op,
  ].join('\n');
  runPowerShellSync(script);
  return true;
}

/**
 * Posts a real Win32 WM_KEYDOWN + WM_KEYUP strictly to the WebView2 Chrome_RenderWidgetHostHWND
 * child inside `pid`'s main window (so WebView2's native browser-accelerator hook processes it,
 * unlike CDP keyboard events which bypass Win32 accelerator handling).
 */
export function postKeyToWebView(pid: number, vkCode: number, scanCode: number): boolean {
  const info = getMainWindowInfo(pid);
  if (!info) return false;
  const downLParam = (1 | (scanCode << 16)) >>> 0;
  const upLParam = (1 | (scanCode << 16) | (1 << 30) | (1 << 31)) >>> 0;
  const script = [
    WIN32_WINDOW_HELPER,
    `$main = [IntPtr][Int64]${info.hwnd};`,
    `$target = [LauncherWin32]::FindChildByClass($main, 'Chrome_RenderWidgetHostHWND');`,
    `if ($target -eq [IntPtr]::Zero) { 'NO_TARGET'; exit 0 }`,
    `[void][LauncherWin32]::PostMessageW($target, 0x0100, [IntPtr]${vkCode}, [IntPtr][Int64]${downLParam});`,
    `[void][LauncherWin32]::PostMessageW($target, 0x0101, [IntPtr]${vkCode}, [IntPtr][Int64]${upLParam});`,
    `'SENT'`,
  ].join('\n');
  return runPowerShellSync(script).trim() === 'SENT';
}

/** Finds visible native Windows #32770 dialogs (MessageBoxW) owned strictly by `pid`. */
export function findNativeDialogs(pid: number): NativeDialogInfo[] {
  const script = [
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8;',
    WIN32_WINDOW_HELPER,
    `$dialogs = @();`,
    `foreach ($h in [LauncherWin32]::FindTopLevel([uint32]${pid})) {`,
    `  if (-not [LauncherWin32]::IsWindowVisible($h)) { continue }`,
    `  if ([LauncherWin32]::GetClass($h) -ne '#32770') { continue }`,
    `  $title = [LauncherWin32]::GetText($h);`,
    `  $body = ([LauncherWin32]::ChildStaticTexts($h)) -join "\`n";`,
    `  $dialogs += [pscustomobject]@{ hwnd = [string]$h.ToInt64(); title = $title; body = $body }`,
    `}`,
    `ConvertTo-Json -Compress -InputObject @($dialogs)`,
  ].join('\n');
  const out = runPowerShellSync(script).trim();
  if (!out) return [];
  const parsed: unknown = JSON.parse(out);
  const items = Array.isArray(parsed) ? parsed : [parsed];
  return items.filter((item): item is NativeDialogInfo =>
    typeof item === 'object' && item !== null && typeof (item as NativeDialogInfo).hwnd === 'string');
}

export function closeNativeDialog(hwnd: string): void {
  const script = [
    WIN32_WINDOW_HELPER,
    `$h = [IntPtr][Int64]${hwnd};`,
    `[void][LauncherWin32]::PostMessageW($h, [LauncherWin32]::WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero)`,
  ].join('\n');
  runPowerShellSync(script);
}

/** Presses a button of a native dialog by its id, like a click. */
export function clickNativeDialogButton(hwnd: string, id: number): void {
  const WM_COMMAND = 0x0111;
  runPowerShellSync([
    WIN32_WINDOW_HELPER,
    `[void][LauncherWin32]::PostMessageW([IntPtr][Int64]${hwnd}, ${WM_COMMAND}, [IntPtr]${id}, [IntPtr]::Zero)`,
  ].join('\n'));
}

export async function waitForNativeDialog(
  pid: number,
  timeoutMs = 10_000,
  title?: string,
): Promise<NativeDialogInfo> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const dialogs = findNativeDialogs(pid).filter((d) => title === undefined || d.title === title);
    if (dialogs.length > 0) return dialogs[0]!;
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for native #32770 dialog owned by PID ${pid}`);
}

/** Lists any msedgewebview2.exe processes whose command line references this test's isolated WebView2 folder. */
export function listWebView2ProcessesForDir(webviewDataDir: string): number[] {
  const target = canonicalPath(webviewDataDir).toLowerCase();
  const escaped = target.replace(/'/g, "''");
  const script = [
    `$dir = '${escaped}';`,
    "Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | Where-Object {",
    '  $_.CommandLine -and $_.CommandLine.ToLowerInvariant().Contains($dir)',
    '} | Select-Object -ExpandProperty ProcessId',
  ].join(' ');
  const out = runPowerShellSync(script);
  return out
    .split(/\r?\n/)
    .map((line) => Number.parseInt(line.trim(), 10))
    .filter((n) => Number.isInteger(n) && n > 0);
}

/** Holds an exclusive Windows file lock (share_mode = None) on `filePath` until `release()` is called. */
export async function lockFileExclusively(filePath: string): Promise<{ release(): Promise<void> }> {
  const escaped = path.resolve(filePath).replace(/'/g, "''");
  const script = [
    `$fs = [System.IO.File]::Open('${escaped}', [System.IO.FileMode]::Open, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None);`,
    'try { [Console]::Out.WriteLine("LOCKED"); [Console]::Out.Flush(); [void][Console]::In.ReadLine() } finally { $fs.Dispose() }',
  ].join(' ');
  const child = spawn(
    systemPowerShellExe(),
    ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-Command', script],
    { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true },
  );
  await new Promise<void>((resolve, reject) => {
    let out = '';
    let err = '';
    const timer = setTimeout(() => reject(new Error(`Timed out acquiring lock on ${filePath}: ${err}`)), 10_000);
    child.stdout?.on('data', (chunk: Buffer) => {
      out += chunk.toString('utf8');
      if (out.includes('LOCKED')) {
        clearTimeout(timer);
        resolve();
      }
    });
    child.stderr?.on('data', (chunk: Buffer) => { err += chunk.toString('utf8'); });
    child.once('exit', (code) => {
      clearTimeout(timer);
      if (!out.includes('LOCKED')) reject(new Error(`Lock helper exited early (${code}): ${err}`));
    });
  });
  return {
    async release() {
      if (child.exitCode === null && child.signalCode === null) {
        child.stdin?.end('\n');
        const exited = await waitForExit(child, 5_000);
        if (exited === null) {
          child.kill();
          await waitForExit(child, 3_000);
        }
      }
    },
  };
}

const WIN32_CLIPBOARD_HELPER = `
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class LauncherClip {
  [DllImport("user32.dll")] public static extern bool OpenClipboard(IntPtr hWndNewOwner);
  [DllImport("user32.dll")] public static extern bool CloseClipboard();
  [DllImport("user32.dll")] public static extern bool EmptyClipboard();
  [DllImport("user32.dll")] public static extern uint EnumClipboardFormats(uint format);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClipboardFormatNameW(uint format, StringBuilder lpszFormatName, int cchMaxCount);
  [DllImport("user32.dll")] public static extern IntPtr GetClipboardData(uint uFormat);
  [DllImport("user32.dll")] public static extern IntPtr SetClipboardData(uint uFormat, IntPtr hMem);
  [DllImport("kernel32.dll")] public static extern IntPtr GlobalAlloc(uint uFlags, UIntPtr dwBytes);
  [DllImport("kernel32.dll")] public static extern IntPtr GlobalLock(IntPtr hMem);
  [DllImport("kernel32.dll")] public static extern bool GlobalUnlock(IntPtr hMem);
  [DllImport("kernel32.dll")] public static extern IntPtr GlobalFree(IntPtr hMem);

  public const uint CF_TEXT = 1;
  public const uint CF_OEMTEXT = 7;
  public const uint CF_UNICODETEXT = 13;
  public const uint CF_LOCALE = 16;
  public const uint GMEM_MOVEABLE = 0x0002;

  public static bool OpenRetry() {
    for (int i = 0; i < 15; i++) {
      if (OpenClipboard(IntPtr.Zero)) return true;
      Thread.Sleep(20);
    }
    return false;
  }

  public static string FormatLabel(uint fmt) {
    if (fmt <= 17) return "CF_" + fmt;
    var sb = new StringBuilder(256);
    int len = GetClipboardFormatNameW(fmt, sb, sb.Capacity);
    return len > 0 ? sb.ToString(0, len) : "FMT_" + fmt;
  }

  public static bool IsSafePlainTextFormat(uint fmt, string label) {
    if (fmt == CF_TEXT || fmt == CF_OEMTEXT || fmt == CF_UNICODETEXT || fmt == CF_LOCALE) return true;
    return label == "ExcludeClipboardContentFromMonitorProcessing"
      || label == "CanIncludeInClipboardHistory"
      || label == "CanUploadToCloudClipboard"
      || label == "Chromium internal source RFH token"
      || label == "Chromium internal source URL";
  }

  public static string ReadUnicodeTextLocked() {
    IntPtr h = GetClipboardData(CF_UNICODETEXT);
    if (h == IntPtr.Zero) return null;
    IntPtr ptr = GlobalLock(h);
    if (ptr == IntPtr.Zero) return null;
    try {
      return Marshal.PtrToStringUni(ptr);
    } finally {
      GlobalUnlock(h);
    }
  }

  public static void WriteUnicodeTextLocked(string text) {
    EmptyClipboard();
    byte[] bytes = Encoding.Unicode.GetBytes(text + "\\0");
    IntPtr hMem = GlobalAlloc(GMEM_MOVEABLE, (UIntPtr)bytes.Length);
    if (hMem == IntPtr.Zero) throw new InvalidOperationException("GlobalAlloc failed");
    IntPtr ptr = GlobalLock(hMem);
    if (ptr == IntPtr.Zero) { GlobalFree(hMem); throw new InvalidOperationException("GlobalLock failed"); }
    try {
      Marshal.Copy(bytes, 0, ptr, bytes.Length);
    } finally {
      GlobalUnlock(hMem);
    }
    if (SetClipboardData(CF_UNICODETEXT, hMem) == IntPtr.Zero) {
      GlobalFree(hMem);
      throw new InvalidOperationException("SetClipboardData failed");
    }
  }
}
"@
`;

/** Snapshots the Windows clipboard safely: distinguishes empty, plain text, and non-text content. */
export function snapshotClipboard(): ClipboardSnapshot {
  const script = [
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8;',
    WIN32_CLIPBOARD_HELPER,
    'if (-not [LauncherClip]::OpenRetry()) { throw "Could not open clipboard" }',
    'try {',
    '  $fmts = @(); $labels = @(); $hasUni = $false; $plainOnly = $true;',
    '  $f = [LauncherClip]::EnumClipboardFormats(0);',
    '  while ($f -ne 0) {',
    '    $lbl = [LauncherClip]::FormatLabel($f);',
    '    $fmts += $f; $labels += $lbl;',
    '    if ($f -eq [LauncherClip]::CF_UNICODETEXT) { $hasUni = $true }',
    '    if (-not [LauncherClip]::IsSafePlainTextFormat($f, $lbl)) { $plainOnly = $false }',
    '    $f = [LauncherClip]::EnumClipboardFormats($f);',
    '  }',
    '  if ($fmts.Count -eq 0) {',
    '    ConvertTo-Json -Compress -InputObject ([pscustomobject]@{ kind = "empty" })',
    '  } elseif ($hasUni -and $plainOnly) {',
    '    $txt = [LauncherClip]::ReadUnicodeTextLocked();',
    '    $b64 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($txt));',
    '    ConvertTo-Json -Compress -InputObject ([pscustomobject]@{ kind = "text"; b64 = $b64 })',
    '  } else {',
    '    ConvertTo-Json -Compress -InputObject ([pscustomobject]@{ kind = "nonText"; formats = @($labels) })',
    '  }',
    '} finally { [void][LauncherClip]::CloseClipboard() }',
  ].join('\n');
  const parsed = JSON.parse(runPowerShellSync(script).trim()) as
    | { kind: 'empty' }
    | { kind: 'text'; b64: string }
    | { kind: 'nonText'; formats: string[] };
  if (parsed.kind === 'text') {
    return { kind: 'text', text: Buffer.from(parsed.b64, 'base64').toString('utf8') };
  }
  return parsed;
}

/** Names of the formats on the clipboard, without reading what they hold. */
export function clipboardFormats(): string[] {
  const script = [
    WIN32_CLIPBOARD_HELPER,
    'if (-not [LauncherClip]::OpenRetry()) { throw "Could not open clipboard" }',
    'try {',
    '  $f = [LauncherClip]::EnumClipboardFormats(0);',
    '  while ($f -ne 0) { [LauncherClip]::FormatLabel($f); $f = [LauncherClip]::EnumClipboardFormats($f) }',
    '} finally { [void][LauncherClip]::CloseClipboard() }',
  ].join('\n');
  return runPowerShellSync(script).trim().split(/\r?\n/).filter(Boolean);
}

export function readClipboardText(): string {
  const script = [
    '[Console]::OutputEncoding = [Text.Encoding]::UTF8;',
    WIN32_CLIPBOARD_HELPER,
    'if (-not [LauncherClip]::OpenRetry()) { throw "Could not open clipboard" }',
    'try {',
    '  $txt = [LauncherClip]::ReadUnicodeTextLocked();',
    '  if ($null -eq $txt) { "" } else { [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($txt)) }',
    '} finally { [void][LauncherClip]::CloseClipboard() }',
  ].join('\n');
  const b64 = runPowerShellSync(script).trim();
  return b64 ? Buffer.from(b64, 'base64').toString('utf8') : '';
}

export function restoreClipboard(snapshot: ClipboardSnapshot): void {
  if (snapshot.kind === 'nonText') return;
  const body = snapshot.kind === 'empty'
    ? '[void][LauncherClip]::EmptyClipboard()'
    : `$txt = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${Buffer.from(snapshot.text, 'utf8').toString('base64')}')); [LauncherClip]::WriteUnicodeTextLocked($txt)`;
  const script = [
    WIN32_CLIPBOARD_HELPER,
    'if (-not [LauncherClip]::OpenRetry()) { throw "Could not open clipboard" }',
    `try { ${body} } finally { [void][LauncherClip]::CloseClipboard() }`,
  ].join('\n');
  runPowerShellSync(script);
}
