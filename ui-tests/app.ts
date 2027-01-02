// Shared helper that mounts out/web/ in Edge via page.route (no network, no local port) with fixed time & fake API.
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { expect, type Page } from '@playwright/test';
import type { ActionError, ChangelogEntry, LauncherState, OpenRequest, SignInStatus, UpdateStatus } from '../src/core/api.js';
import {
  installFakeLauncher, type FakeLauncherCallLog, type FakeLauncherConfig, type NextErrorKey,
} from './fakeLauncher.js';
import { createSampleState, FIXED_RANDOM, FIXED_TIME, SAMPLE_CHANGELOG } from './fixtures.js';

const WEB_ROOT = path.resolve('out/web');
const ORIGIN = 'http://launcher.local';

const MIME_TYPES: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.woff2': 'font/woff2',
  '.png': 'image/png',
};

export interface MountOptions {
  state?: Partial<LauncherState>;
  running?: string[];
  hidden?: string[];
  history?: ChangelogEntry[];
  whatsNew?: ChangelogEntry[];
  holdWhatsNew?: boolean;
  /** What Math.random answers: it picks the greeting. */
  randomValue?: number;
  /** An account a shortcut asked for before the page opened. */
  openRequest?: OpenRequest;
  viewport?: { width: number; height: number };
  language?: 'en' | 'pt';
  /** The tour was neither taken nor refused yet, so its offer is in the corner. */
  offerTour?: boolean;
}

export async function mountLauncher(page: Page, options: MountOptions = {}): Promise<void> {
  if (!existsSync(path.join(WEB_ROOT, 'renderer', 'index.html'))) {
    throw new Error('Missing out/web/renderer/index.html. Run `npm run build:web` before UI tests.');
  }

  const pageErrors: string[] = [];
  page.on('pageerror', (err) => pageErrors.push(err.message));

  if (options.viewport) {
    await page.setViewportSize(options.viewport);
  }

  await page.clock.setFixedTime(FIXED_TIME);

  const config: FakeLauncherConfig = {
    state: createSampleState(options.state),
    running: options.running ?? ['work'],
    hidden: options.hidden,
    history: options.history ?? SAMPLE_CHANGELOG,
    whatsNew: options.whatsNew ?? [],
    holdWhatsNew: options.holdWhatsNew ?? false,
    randomValue: options.randomValue ?? FIXED_RANDOM,
    openRequest: options.openRequest,
  };

  if (config.state.settings && !options.offerTour) config.state.settings = { ...config.state.settings, tourOffered: true };

  await page.addInitScript(installFakeLauncher, config);

  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== ORIGIN) {
      await route.abort();
      return;
    }
    const relPath = decodeURIComponent(url.pathname).replace(/^\/+/, '');
    const resolved = path.resolve(WEB_ROOT, relPath);
    if (!resolved.startsWith(`${WEB_ROOT}${path.sep}`) || !existsSync(resolved)) {
      await route.fulfill({ status: 404, body: `Not found: ${relPath}` });
      return;
    }
    const ext = path.extname(resolved).toLowerCase();
    await route.fulfill({
      status: 200,
      contentType: MIME_TYPES[ext] ?? 'application/octet-stream',
      body: readFileSync(resolved),
    });
  });

  await page.goto(`${ORIGIN}/renderer/index.html?lang=${options.language ?? 'en'}`, { waitUntil: 'domcontentloaded' });
  await page.locator('.card').first().waitFor({ state: 'visible' });
  if (config.running.length > 0) {
    await page.locator('.card .running:not([hidden])').first().waitFor({ state: 'visible' });
  }
  await page.evaluate(async () => {
    await document.fonts.ready;
  });

  expect(pageErrors, 'unexpected page errors on load').toEqual([]);
}

export const mock = {
  signIn: (page: Page, status: SignInStatus): Promise<void> =>
    page.evaluate((s) => window.__mock!.signIn(s), status),
  update: (page: Page, status: UpdateStatus): Promise<void> =>
    page.evaluate((s) => window.__mock!.update(s), status),
  setState: (page: Page, patch: Partial<LauncherState>): Promise<void> =>
    page.evaluate((p) => window.__mock!.setState(p), patch),
  setRunning: (page: Page, ids: string[]): Promise<void> =>
    page.evaluate((r) => window.__mock!.setRunning(r), ids),
  openRequest: (page: Page, request: OpenRequest): Promise<void> =>
    page.evaluate((r) => window.__mock!.openRequest(r), request),
  nextError: (page: Page, key: NextErrorKey, error: ActionError | null): Promise<void> =>
    page.evaluate(([k, e]) => window.__mock!.nextError(k, e), [key, error] as const),
  nextCopyDiagnostics: (page: Page, ok: boolean): Promise<void> =>
    page.evaluate((v) => window.__mock!.nextCopyDiagnostics(v), ok),
  resolveStart: (page: Page, error?: ActionError | null): Promise<void> =>
    page.evaluate((e) => window.__mock!.resolveStart(e), error ?? null),
  setHoldMemoriesOpenClaude: (page: Page, hold: boolean): Promise<void> =>
    page.evaluate((h) => window.__mock!.setHoldMemoriesOpenClaude(h), hold),
  resolveMemoriesOpenClaude: (page: Page, error?: ActionError | null): Promise<void> =>
    page.evaluate((e) => window.__mock!.resolveMemoriesOpenClaude(e), error ?? null),
  setHistory: (page: Page, entries: ChangelogEntry[]): Promise<void> =>
    page.evaluate((list) => window.__mock!.setHistory(list), entries),
  resolveWhatsNew: (page: Page, entries: ChangelogEntry[]): Promise<void> =>
    page.evaluate((list) => window.__mock!.resolveWhatsNew(list), entries),
  getCalls: (page: Page): Promise<FakeLauncherCallLog> =>
    page.evaluate(() => window.__mock!.getCalls()),
};

export async function waitFontsAndFrame(page: Page): Promise<void> {
  await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  });
}

export async function expectShot(page: Page, name: string): Promise<void> {
  await waitFontsAndFrame(page);
  await expect(page).toHaveScreenshot(`${name}.png`);
}

export async function openCardMenu(page: Page, cardIndex: number): Promise<void> {
  const button = page.locator('.card-menu').nth(cardIndex);
  await button.scrollIntoViewIfNeeded();
  await waitFontsAndFrame(page); // a menu closes when the cards scroll
  await button.click();
  await expect(page.locator('#menu')).toBeVisible();
}

export async function dropMemoryZip(page: Page, base64: string, fileName = 'claude-memory.zip'): Promise<void> {
  await page.locator('#memories').waitFor(); // a file for a dialog still opening is left out
  await page.evaluate(([b64, name]) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const dt = new DataTransfer();
    dt.items.add(new File([bytes], name));
    const target = document.getElementById('memories-text');
    if (!target) throw new Error('Missing #memories-text');
    target.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }));
  }, [base64, fileName] as const);
}

export async function activeElementSummary(page: Page): Promise<string> {
  return page.evaluate(() => {
    const el = document.activeElement;
    if (!el) return 'none';
    const key = el.id || el.className || el.tagName;
    const text = (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 40);
    return `${key} | ${text}`;
  });
}

export async function assertCornerButtonsFitOneRow(page: Page): Promise<void> {
  const layout = await page.evaluate(() => {
    const buttons = [...document.querySelectorAll<HTMLElement>('.corner button:not([hidden])')];
    return {
      innerWidth: window.innerWidth,
      innerHeight: window.innerHeight,
      items: buttons.map((el) => {
        const b = el.getBoundingClientRect();
        return { id: el.id, left: b.left, right: b.right, top: b.top, bottom: b.bottom };
      }),
    };
  });
  expect(layout.items.length).toBeGreaterThanOrEqual(3);
  const baseTop = layout.items[0]!.top;
  for (let i = 0; i < layout.items.length; i++) {
    const item = layout.items[i]!;
    expect(item.left, `${item.id} inside left edge`).toBeGreaterThanOrEqual(0);
    expect(item.right, `${item.id} inside right edge`).toBeLessThanOrEqual(layout.innerWidth);
    expect(item.bottom, `${item.id} inside bottom edge`).toBeLessThanOrEqual(layout.innerHeight);
    expect(Math.abs(item.top - baseTop), `${item.id} on same corner row`).toBeLessThanOrEqual(2);
    if (i > 0) {
      expect(item.left, `${item.id} does not overlap previous corner button`).toBeGreaterThan(layout.items[i - 1]!.right);
    }
  }
}
