// Tests for the Tauri window.launcher bridge (src/renderer/tauriBridge.ts) and its Rust command contract.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import type { LauncherApi, SignInStatus, UpdateStatus } from '../src/core/api.js';
import {
  createTauriBridge, installBrowserGuards, type ChangelogContext, type DiagnosticsContext, type TauriEvent, type TauriGlobal,
} from '../src/renderer/tauriBridge.js';

interface InvokeCall {
  cmd: string;
  args: Record<string, unknown> | undefined;
}

interface ListenEntry {
  event: string;
  handler: (event: TauriEvent<unknown>) => void;
  resolve: () => void;
}

function makeFakeTauri(opts: {
  invokeResult?: (cmd: string, args?: Record<string, unknown>) => unknown;
  deferListen?: boolean;
} = {}) {
  const calls: InvokeCall[] = [];
  const listeners: ListenEntry[] = [];

  const tauri: TauriGlobal = {
    core: {
      async invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
        calls.push({ cmd, args });
        return (opts.invokeResult ? opts.invokeResult(cmd, args) : undefined) as T;
      },
    },
    event: {
      listen<T>(event: string, handler: (event: TauriEvent<T>) => void): Promise<() => void> {
        if (opts.deferListen) {
          return new Promise<() => void>((resolve) => {
            listeners.push({
              event,
              handler: handler as (event: TauriEvent<unknown>) => void,
              resolve: () => resolve(() => {}),
            });
          });
        }
        listeners.push({
          event,
          handler: handler as (event: TauriEvent<unknown>) => void,
          resolve: () => {},
        });
        return Promise.resolve(() => {});
      },
    },
  };

  return { tauri, calls, listeners };
}

test('every LauncherApi method invokes the expected Tauri command with camelCase arguments', async () => {
  const { tauri, calls } = makeFakeTauri({
    invokeResult: (cmd) => {
      if (cmd === 'get_changelog_context') {
        return { text: '', version: '1.0.5', lastSeenVersion: null, updated: false, simulated: false } satisfies ChangelogContext;
      }
      if (cmd === 'get_diagnostics_context') {
        return {
          launcherVersion: '1.0.5',
          foundClaudeExe: null,
          windowsVersion: 'Windows 11 Pro 10.0.26100',
          accounts: [{ label: null, state: 'unknown', running: false }],
          paths: { claudeExe: null, mainProfile: null, extraProfiles: 'C:\\Users\\johnd\\ClaudeProfiles', log: 'sign-in-timings.log' },
          log: '',
          env: {},
          personal: [],
          claudeCheck: null,
          detectionUnsure: false,
          simulated: false,
        } satisfies DiagnosticsContext;
      }
      if (cmd === 'write_diagnostics_clipboard') {
        return true;
      }
      return undefined;
    },
  });
  const api: LauncherApi = createTauriBridge(tauri);

  await api.getState();
  await api.setGreetingName('John');
  await api.setGreetingName(null);
  await api.renameAccount('work', 'Personal');
  await api.setDetails('work', 'johndoe@email.com', 'John Doe');
  await api.setPhoto('work', 'data:image/png;base64,abc');
  await api.setPhoto('work', null);
  await api.settings!.set({ theme: 'light' });
  await api.settings!.titleBar({ dark: false, background: '#faf9f5', foreground: '#1f1e1d' });
  await api.settings!.atLogin();
  await api.settings!.setAtLogin(true);
  await api.settings!.copyEmail('work');
  await api.settings!.openLogFolder();
  await api.shortcuts!.takeRequest();
  await api.shortcuts!.create('work');
  await api.cards!.setColor('work', 'blue');
  await api.cards!.setColor('work', null);
  await api.cards!.move('work', 2);
  await api.antigravity!.add('Work', 'johndoe@email.com', 'John Doe');
  await api.openAccount('main');
  await api.openAccount('work', 'usage');
  await api.closeAccount('work');
  await api.startSignIn({ label: 'Work', email: 'johndoe@email.com', realName: 'John Doe' });
  await api.startSignIn({ accountId: 'work' });
  await api.confirmSignIn();
  await api.cancelSignIn();
  await api.finishSignIn();
  await api.waitLongerSignIn();
  await api.removeAccount('work');
  await api.removeAccount('work', true);
  await api.runningAccounts();
  await api.cardsShown();
  await api.openVersionNotes();
  await api.history();
  await api.whatsNew();
  await api.whatsNewSeen();
  await api.openRepo();
  await api.copyDiagnostics();
  await api.updates.later();
  await api.updates.show();
  await api.updates.install();
  await api.updates.openNotes();
  await api.updates.openReleases();
  await api.memories.begin('main', 'work');
  await api.memories.proceed();
  await api.memories.openClaude();
  await api.memories.useParts(['part-1', 'part-2']);
  await api.memories.replaceParts(['smaller-1']);
  await api.memories.copyPart(1);
  await api.memories.finish();
  await api.memories.cancel();

  assert.deepEqual(calls, [
    { cmd: 'get_state', args: undefined },
    { cmd: 'set_greeting_name', args: { name: 'John' } },
    { cmd: 'set_greeting_name', args: { name: null } },
    { cmd: 'rename_account', args: { id: 'work', label: 'Personal' } },
    { cmd: 'set_details', args: { id: 'work', email: 'johndoe@email.com', realName: 'John Doe' } },
    { cmd: 'set_photo', args: { id: 'work', dataUrl: 'data:image/png;base64,abc' } },
    { cmd: 'set_photo', args: { id: 'work', dataUrl: null } },
    { cmd: 'set_settings', args: { change: { theme: 'light' } } },
    { cmd: 'set_title_bar', args: { colours: { dark: false, background: '#faf9f5', foreground: '#1f1e1d' } } },
    { cmd: 'get_at_login', args: undefined },
    { cmd: 'set_at_login', args: { on: true } },
    { cmd: 'copy_email', args: { id: 'work' } },
    { cmd: 'open_log_folder', args: undefined },
    { cmd: 'take_open_request', args: undefined },
    { cmd: 'create_shortcut', args: { id: 'work' } },
    { cmd: 'set_card_color', args: { id: 'work', color: 'blue' } },
    { cmd: 'set_card_color', args: { id: 'work', color: null } },
    { cmd: 'move_card', args: { id: 'work', to: 2 } },
    { cmd: 'add_antigravity_account', args: { label: 'Work', email: 'johndoe@email.com', realName: 'John Doe' } },
    { cmd: 'open_account', args: { id: 'main', at: null } },
    { cmd: 'open_account', args: { id: 'work', at: 'usage' } },
    { cmd: 'close_account', args: { id: 'work' } },
    { cmd: 'start_sign_in', args: { target: { label: 'Work', email: 'johndoe@email.com', realName: 'John Doe' } } },
    { cmd: 'start_sign_in', args: { target: { accountId: 'work' } } },
    { cmd: 'confirm_sign_in', args: undefined },
    { cmd: 'cancel_sign_in', args: undefined },
    { cmd: 'finish_sign_in', args: undefined },
    { cmd: 'wait_longer_sign_in', args: undefined },
    { cmd: 'remove_account', args: { id: 'work', closeFirst: false } },
    { cmd: 'remove_account', args: { id: 'work', closeFirst: true } },
    { cmd: 'running_accounts', args: undefined },
    { cmd: 'cards_shown', args: undefined },
    { cmd: 'open_version_notes', args: undefined },
    { cmd: 'get_changelog_context', args: undefined },
    { cmd: 'get_changelog_context', args: undefined },
    { cmd: 'whats_new_seen', args: undefined },
    { cmd: 'open_repo', args: undefined },
    { cmd: 'get_diagnostics_context', args: undefined },
    { cmd: 'write_diagnostics_clipboard', args: calls.find((c) => c.cmd === 'write_diagnostics_clipboard')!.args },
    { cmd: 'update_later', args: undefined },
    { cmd: 'update_show', args: undefined },
    { cmd: 'update_install', args: undefined },
    { cmd: 'update_open_notes', args: undefined },
    { cmd: 'update_open_releases', args: undefined },
    { cmd: 'memories_begin', args: { sourceId: 'main', targetId: 'work' } },
    { cmd: 'memories_proceed', args: undefined },
    { cmd: 'memories_open_claude', args: undefined },
    { cmd: 'memories_use_parts', args: { parts: ['part-1', 'part-2'] } },
    { cmd: 'memories_replace_parts', args: { parts: ['smaller-1'] } },
    { cmd: 'memories_copy_part', args: { index: 1 } },
    { cmd: 'memories_finish', args: undefined },
    { cmd: 'memories_cancel', args: undefined },
  ]);

  // Every argument key sent over Tauri IPC must be camelCase (no snake_case keys).
  for (const call of calls) {
    if (!call.args) continue;
    for (const key of Object.keys(call.args)) {
      assert.doesNotMatch(key, /_/, `${call.cmd} argument key "${key}" must be camelCase`);
    }
  }
});

test('cardsShown waits for all registered Tauri event listeners before invoking cards_shown', async () => {
  const { tauri, calls, listeners } = makeFakeTauri({ deferListen: true });
  const api = createTauriBridge(tauri);

  const signInEvents: SignInStatus[] = [];
  let cardsChangedCount = 0;
  const updateEvents: UpdateStatus[] = [];

  api.onSignIn((s) => signInEvents.push(s));
  api.onCardsChanged(() => { cardsChangedCount += 1; });
  api.updates.onStatus((s) => updateEvents.push(s));

  assert.deepEqual(listeners.map((l) => l.event), [
    'launcher:sign-in',
    'launcher:cards-changed',
    'launcher:update',
  ]);

  let cardsShownDone = false;
  const pending = api.cardsShown().then(() => { cardsShownDone = true; });

  await Promise.resolve();
  await Promise.resolve();
  assert.equal(calls.length, 0, 'cards_shown must not run while listen() is still pending');
  assert.equal(cardsShownDone, false);

  listeners[0]!.resolve();
  listeners[1]!.resolve();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(calls.length, 0, 'cards_shown must wait for every listener');

  listeners[2]!.resolve();
  await pending;
  assert.equal(cardsShownDone, true);
  assert.deepEqual(calls, [{ cmd: 'cards_shown', args: undefined }]);

  // Payloads are forwarded cleanly to listeners.
  listeners[0]!.handler({ payload: { phase: 'waiting' } });
  listeners[1]!.handler({ payload: null });
  listeners[2]!.handler({ payload: { phase: 'available', version: '1.1.0' } });

  assert.deepEqual(signInEvents, [{ phase: 'waiting' }]);
  assert.equal(cardsChangedCount, 1);
  assert.deepEqual(updateEvents, [{ phase: 'available', version: '1.1.0' }]);
});

test('history and whatsNew parse the changelog returned by get_changelog_context', async () => {
  const sampleChangelog = [
    '# Changelog',
    '',
    '## [1.0.5] - 2026-12-21',
    '### Highlights',
    '- Smaller memory splits',
    '',
    '## [1.0.4] - 2026-12-10',
    '### Highlights',
    '- Added What\'s new link',
  ].join('\n');

  let ctx: ChangelogContext = {
    text: sampleChangelog,
    version: '1.0.5',
    lastSeenVersion: '1.0.4',
    updated: false,
    simulated: false,
  };
  const { tauri } = makeFakeTauri({ invokeResult: () => ctx });
  const api = createTauriBridge(tauri);

  const hist = await api.history();
  assert.deepEqual(hist.map((e) => [e.version, e.current]), [['1.0.5', true], ['1.0.4', false]]);
  assert.deepEqual(hist[0]!.highlights, ['Smaller memory splits']);

  const fresh = await api.whatsNew();
  assert.deepEqual(fresh.map((e) => e.version), ['1.0.5']);

  ctx = { ...ctx, lastSeenVersion: '1.0.5' };
  assert.deepEqual(await api.whatsNew(), []);

  ctx = { ...ctx, lastSeenVersion: null, updated: false };
  assert.deepEqual(await api.whatsNew(), []);

  ctx = { ...ctx, lastSeenVersion: null, updated: true };
  assert.deepEqual((await api.whatsNew()).map((e) => e.version), ['1.0.5']);

  ctx = { ...ctx, lastSeenVersion: '1.0.4', updated: true, simulated: true };
  assert.deepEqual(await api.whatsNew(), []);
});

test('copyDiagnostics formats and redacts diagnostics in TypeScript and sends only the report text to Rust', async () => {
  let writtenText = '';
  const diagCtx: DiagnosticsContext = {
    launcherVersion: '1.0.5',
    foundClaudeExe: 'C:\\Program Files\\WindowsApps\\Claude_9.9.9.0_x64__teste\\app\\Claude.exe',
    windowsVersion: 'Windows 11 Home Single Language 10.0.26300',
    accounts: [
      { label: null, state: 'unknown', running: false },
      { label: 'Work', state: 'signedIn', running: true },
      { label: 'johndoe@example.com', state: 'signedOut', running: false },
    ],
    paths: {
      claudeExe: 'C:\\Program Files\\WindowsApps\\Claude_9.9.9.0_x64__teste\\app\\Claude.exe',
      mainProfile: 'C:\\Users\\johnd\\AppData\\Local\\Claude-Data\\claude_abc',
      extraProfiles: 'C:\\Users\\johnd\\ClaudeProfiles',
      log: 'C:\\Users\\johnd\\AppData\\Roaming\\claude-launcher-tauri-dev\\sign-in-timings.log',
    },
    log: '2026-12-22T12:00:00.000Z  startup: cards shown: 200 ms for John Doe (johndoe@example.com) in C:\\Users\\johnd\\ClaudeProfiles\\work',
    env: {
      LOCALAPPDATA: 'C:\\Users\\johnd\\AppData\\Local',
      APPDATA: 'C:\\Users\\johnd\\AppData\\Roaming',
      USERPROFILE: 'C:\\Users\\johnd',
      USERNAME: 'johnd',
    },
    personal: ['Jo', 'Johnny Windows', 'johndoe@example.com', 'John Doe'],
    claudeCheck: null,
    detectionUnsure: false,
    simulated: false,
  };

  const { tauri } = makeFakeTauri({
    invokeResult: (cmd, args) => {
      if (cmd === 'get_diagnostics_context') return diagCtx;
      if (cmd === 'write_diagnostics_clipboard') {
        writtenText = String(args?.text ?? '');
        return true;
      }
      return undefined;
    },
  });
  const api = createTauriBridge(tauri, () => new Date('2026-12-22T12:05:00.000Z'));
  const ok = await api.copyDiagnostics();

  assert.equal(ok, true);
  assert.match(writtenText, /Created: 2026-12-22T12:05:00\.000Z/);
  assert.match(writtenText, /Launcher: 1\.0\.5/);
  assert.match(writtenText, /Claude: 9\.9\.9\.0/);
  assert.match(writtenText, /Windows: Windows 11 Home Single Language 10\.0\.26300/);
  assert.match(writtenText, /- Main: unknown\n- Work: signed in, running\n- <e-mail>: not signed in/);
  assert.match(writtenText, /Main profile: %LOCALAPPDATA%\\Claude-Data\\claude_abc/);
  assert.match(writtenText, /Other profiles: %USERPROFILE%\\ClaudeProfiles/);
  assert.match(writtenText, /Log: %APPDATA%\\claude-launcher-tauri-dev\\sign-in-timings\.log/);
  for (const secret of ['johndoe@example.com', 'John Doe', 'johnd']) {
    assert.ok(!writtenText.toLowerCase().includes(secret.toLowerCase()), `report leaked ${secret}`);
  }

  // Returns false when IPC fails.
  const failing = createTauriBridge(makeFakeTauri({
    invokeResult: () => { throw new Error('clipboard busy'); },
  }).tauri);
  assert.equal(await failing.copyDiagnostics(), false);
});

test('installBrowserGuards blocks browser menu, reload/find/print hotkeys and Ctrl+wheel while allowing editing keys', () => {
  type EventLike = { preventDefault(): void; key?: string; ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean };
  const listeners = new Map<string, (event: EventLike) => void>();
  installBrowserGuards({
    addEventListener(type, listener) {
      listeners.set(type, listener);
    },
  });

  const dispatch = (type: string, props: Omit<EventLike, 'preventDefault'> = {}): boolean => {
    const handler = listeners.get(type);
    assert.ok(handler, `expected ${type} listener`);
    let prevented = false;
    handler({ ...props, preventDefault() { prevented = true; } });
    return prevented;
  };

  assert.equal(dispatch('contextmenu'), true);
  assert.equal(dispatch('keydown', { key: 'F5' }), true);
  assert.equal(dispatch('keydown', { key: 'F3' }), true);
  assert.equal(dispatch('keydown', { key: 'r', ctrlKey: true }), true);
  assert.equal(dispatch('keydown', { key: 'R', ctrlKey: true }), true);
  assert.equal(dispatch('keydown', { key: 'p', ctrlKey: true }), true);
  assert.equal(dispatch('keydown', { key: 'f', ctrlKey: true }), true);
  assert.equal(dispatch('wheel', { ctrlKey: true }), true);

  // Standard editing shortcuts and plain scroll must remain untouched.
  for (const key of ['c', 'v', 'x', 'z', 'y', 'a']) {
    assert.equal(dispatch('keydown', { key, ctrlKey: true }), false, `Ctrl+${key} must not be blocked`);
  }
  assert.equal(dispatch('keydown', { key: 'r' }), false);
  assert.equal(dispatch('wheel', { ctrlKey: false }), false);
});

test('commands invoked by tauriBridge.ts match tauri::generate_handler! in src-tauri exactly', () => {
  const bridgeSrc = readFileSync('src/renderer/tauriBridge.ts', 'utf8');
  const bridgeCommands = new Set<string>();
  for (const m of bridgeSrc.matchAll(/\binvoke(?:<[^>]*>)?\(\s*'([a-z][a-z0-9_]*)'/g)) {
    bridgeCommands.add(m[1]!);
  }
  assert.ok(bridgeCommands.size > 0, 'expected invoke(...) calls in src/renderer/tauriBridge.ts');

  const rustMain = readFileSync('src-tauri/src/main.rs', 'utf8');
  const handlerMatch = /tauri::generate_handler!\s*\[([\s\S]*?)\]/.exec(rustMain);
  assert.ok(handlerMatch, 'expected tauri::generate_handler![...] in src-tauri/src/main.rs');

  const handlerBlock = handlerMatch[1]!.replace(/\/\/[^\n]*/g, '');
  const rustEntries = handlerBlock
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
    .map((entry) => entry.split('::').at(-1)!);

  const rustCommands = new Set(rustEntries);
  assert.equal(rustCommands.size, rustEntries.length, 'duplicate command in generate_handler!');

  const onlyInBridge = [...bridgeCommands].filter((c) => !rustCommands.has(c)).sort();
  const onlyInRust = [...rustCommands].filter((c) => !bridgeCommands.has(c)).sort();
  assert.deepEqual(
    { onlyInBridge, onlyInRust },
    { onlyInBridge: [], onlyInRust: [] },
    'bridge commands and Rust generate_handler! must match with zero extras on either side',
  );
});

test('onCardsChanged defers events arriving during runningAccounts/getState until after caller updates running', async () => {
  let resolveRunning!: (v: string[]) => void;
  const runningPromise = new Promise<string[]>((r) => { resolveRunning = r; });
  let cardsChangedHandler: ((event: TauriEvent<unknown>) => void) | null = null;
  const tauri: TauriGlobal = {
    core: {
      invoke: async <T>(cmd: string): Promise<T> => {
        if (cmd === 'running_accounts') return (await runningPromise) as unknown as T;
        return {} as T;
      },
    },
    event: {
      listen: async <T>(event: string, handler: (e: TauriEvent<T>) => void) => {
        if (event === 'launcher:cards-changed') {
          cardsChangedHandler = handler as (e: TauriEvent<unknown>) => void;
        }
        return () => undefined;
      },
    },
  };

  const api = createTauriBridge(tauri);
  const events: string[] = [];
  api.onCardsChanged(() => events.push('cards-changed'));

  const poll = api.runningAccounts().then((ids) => {
    events.push(`running:${ids.join(',')}`);
  });
  // Event arrives while runningAccounts() is still in flight: must wait, not fire prematurely.
  cardsChangedHandler!({ payload: null });
  assert.deepEqual(events, []);

  resolveRunning(['closing']);
  await poll;
  await new Promise((r) => setTimeout(r, 20));
  assert.deepEqual(events, ['running:closing', 'cards-changed']);
});

for (const [name, run] of [
  ['closeAccount', (api: LauncherApi) => api.closeAccount('work')],
  ['removeAccount', (api: LauncherApi) => api.removeAccount('work')],
] as const) {
  test(`onCardsChanged waits for the ${name} answer, so an older state cannot replace the newer one`, async () => {
    let answer!: () => void;
    let cardsChanged!: (event: TauriEvent<unknown>) => void;
    const tauri: TauriGlobal = {
      core: { invoke: <T>() => new Promise<T>((r) => { answer = () => r({} as T); }) },
      event: {
        listen: async <T>(_event: string, handler: (e: TauriEvent<T>) => void) => {
          cardsChanged = handler as (e: TauriEvent<unknown>) => void;
          return () => undefined;
        },
      },
    };
    const api = createTauriBridge(tauri);
    const events: string[] = [];
    api.onCardsChanged(() => events.push('cards-changed'));
    const action = run(api).then(() => events.push('answer'));
    cardsChanged({ payload: null });
    assert.deepEqual(events, []);
    answer();
    await action;
    await new Promise((r) => setTimeout(r, 20));
    assert.deepEqual(events, ['answer', 'cards-changed']);
  });
}
