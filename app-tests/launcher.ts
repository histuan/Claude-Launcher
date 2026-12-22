// Helper to launch the real compiled Tauri binary in isolated temp folders and attach Playwright over CDP.
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync } from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { chromium, type Browser, type Page } from '@playwright/test';

export const DEV_DATA_DIR_NAME = 'claude-launcher-tauri-dev';

export interface IsolatedEnv {
  root: string;
  appdata: string;
  localAppData: string;
  userProfile: string;
  webviewData: string;
  dataDir: string;
  configFile: string;
  photosDir: string;
  cleanup(): void;
}

export interface RunningApp {
  pid: number;
  port: number;
  browser: Browser;
  page: Page;
  stdout: () => string;
  stderr: () => string;
  close(): Promise<void>;
}

interface PathStamp {
  exists: boolean;
  mtimeMs: number;
  entries: string[];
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

export function captureOutsideSnapshots(): Map<string, PathStamp> {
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
  const map = new Map<string, PathStamp>();
  for (const target of watched) {
    const snap = snapshotPath(target);
    if (snap) map.set(target, snap);
  }
  return map;
}

export function assertNothingChangedOutside(before: Map<string, PathStamp>, env?: IsolatedEnv): void {
  if (env) {
    // Development builds must never write to the production folder name even inside the temp APPDATA.
    const prodDirInTemp = path.join(env.appdata, 'claude-launcher');
    if (existsSync(prodDirInTemp)) {
      throw new Error(`Tauri dev build created production folder name inside temp APPDATA: ${prodDirInTemp}`);
    }
  }
  for (const [target, prev] of before) {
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

export function createIsolatedEnv(prefix = 'launcher-app-'): IsolatedEnv {
  const root = mkdtempSync(path.join(os.tmpdir(), prefix));
  // Edge/WebView2 136+ resolves %USERPROFILE%\AppData\Local when validating that --user-data-dir is non-default
  // before opening --remote-debugging-port; keeping AppData inside the temp USERPROFILE satisfies that check.
  const userProfile = path.join(root, 'UserProfile');
  const appdata = path.join(userProfile, 'AppData', 'Roaming');
  const localAppData = path.join(userProfile, 'AppData', 'Local');
  const webviewData = path.join(root, 'WebView2');
  for (const dir of [userProfile, appdata, localAppData, webviewData]) {
    mkdirSync(dir, { recursive: true });
  }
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
    cleanup() {
      for (let attempt = 0; attempt < 15; attempt++) {
        try {
          rmSync(root, { recursive: true, force: true });
          return;
        } catch {
          Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 150);
        }
      }
      rmSync(root, { recursive: true, force: true });
    },
  };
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

function killPidTree(pid: number): void {
  try {
    execFileSync('taskkill', ['/PID', String(pid), '/T', '/F'], {
      stdio: 'ignore',
      windowsHide: true,
    });
  } catch {
    try {
      process.kill(pid);
    } catch {
      // Process may have already exited.
    }
  }
}

function waitForExit(child: ChildProcess, timeoutMs = 10_000): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      child.off('exit', onExit);
      resolve();
    }, timeoutMs);
    const onExit = (): void => {
      clearTimeout(timer);
      resolve();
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
      async close() {
        if (closed) return;
        closed = true;
        try {
          await browser?.close();
        } catch {
          // Ignore CDP close errors when shutting down the host process.
        }
        killPidTree(pid);
        await waitForExit(child);
        clearPolicy();
      },
    };
  } catch (error) {
    try {
      await browser?.close();
    } catch {
      // Ignore cleanup errors.
    }
    killPidTree(pid);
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
      if (child.pid) killPidTree(child.pid);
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
