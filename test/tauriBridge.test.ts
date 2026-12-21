// Tests for the Tauri window.launcher bridge (src/renderer/tauriBridge.ts) and its Rust command contract.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import type { LauncherApi, SignInStatus, UpdateStatus } from '../src/core/api.js';
import { createTauriBridge, type ChangelogContext, type TauriEvent, type TauriGlobal } from '../src/renderer/tauriBridge.js';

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
  await api.openAccount('main');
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
    { cmd: 'open_account', args: { id: 'main' } },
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
    { cmd: 'copy_diagnostics', args: undefined },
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
