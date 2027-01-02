// Typed window.launcher bridge for Tauri 2 (matches LauncherApi in src/core/api.ts).
// Loaded before app.js in the Tauri web bundle; uses no Node.js built-ins.
import type {
  ActionError, ActionResult, ChangelogEntry, LauncherApi, LauncherState, OpenAt, OpenRequest, SignInStatus, SignInTarget,
  UpdateStatus,
} from '../core/api.js';
import type { ClaudeCheck } from '../core/config.js';
import { parseChangelog, whatsNewToShow } from '../core/changelog.js';
import { buildDiagnostics, type DiagnosticsAccount, type DiagnosticsInput } from '../core/diagnostics.js';
import { claudeVersion } from '../core/signIn.js';
import { diagnosticsReport, tables } from './strings.js';

export interface TauriEvent<T = unknown> {
  payload: T;
}

export interface TauriGlobal {
  core: {
    invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
  };
  event: {
    listen<T = unknown>(event: string, handler: (event: TauriEvent<T>) => void): Promise<() => void>;
  };
}

export interface ChangelogContext {
  text: string;
  version: string;
  lastSeenVersion: string | null;
  updated: boolean;
  simulated: boolean;
}

export interface DiagnosticsAccountContext {
  label: string | null;
  state: DiagnosticsAccount['state'];
  running: boolean;
}

export interface DiagnosticsContext {
  launcherVersion: string;
  foundClaudeExe: string | null;
  windowsVersion: string;
  accounts: DiagnosticsAccountContext[];
  paths: DiagnosticsInput['paths'];
  log: string;
  env: DiagnosticsInput['env'];
  personal: string[];
  claudeCheck: ClaudeCheck | null;
  detectionUnsure: boolean;
  simulated: boolean;
}

declare global {
  interface Window {
    __TAURI__?: TauriGlobal;
    launcher: LauncherApi;
  }
}

interface GuardEvent {
  preventDefault(): void;
  key?: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
}

/**
 * Disables browser-only UI in the Tauri webview: context menu, F5/F3, Ctrl+R, Ctrl+P, Ctrl+F and Ctrl+wheel zoom.
 * Standard text editing keys (Ctrl+C, Ctrl+V, Ctrl+X, Ctrl+Z, Ctrl+Y, Ctrl+A) are never intercepted.
 * Paired with `browserAcceleratorKeys: false` and `zoomHotkeysEnabled: false` in tauri.conf.json.
 */
export function installBrowserGuards(target: {
  addEventListener(type: string, listener: (event: GuardEvent) => void, options?: { passive?: boolean }): void;
}): void {
  target.addEventListener('contextmenu', (e) => e.preventDefault());
  target.addEventListener('keydown', (e) => {
    const key = e.key ?? '';
    const lower = key.toLowerCase();
    const mod = e.ctrlKey === true || e.metaKey === true;
    const isReload = key === 'F5' || (mod && !e.altKey && lower === 'r');
    const isFindOrPrint = key === 'F3' || (mod && !e.altKey && (lower === 'p' || lower === 'f'));
    if (isReload || isFindOrPrint) e.preventDefault();
  });
  target.addEventListener('wheel', (e) => {
    if (e.ctrlKey === true) e.preventDefault();
  }, { passive: false });
}

export function createTauriBridge(tauri: TauriGlobal, now: () => Date = () => new Date()): LauncherApi {
  const readyListeners: Promise<unknown>[] = [];
  const cardsChangedListeners: (() => void)[] = [];
  let stateQueriesInFlight = 0;
  let deferredCardsChanged = false;

  function flushDeferredCardsChanged(): void {
    if (stateQueriesInFlight > 0 || !deferredCardsChanged) return;
    deferredCardsChanged = false;
    // Defer past the caller's await microtasks so app.ts updates `running` before onCardsChanged reads it.
    setTimeout(() => {
      if (stateQueriesInFlight > 0) {
        deferredCardsChanged = true;
        return;
      }
      for (const cb of cardsChangedListeners) cb();
    }, 0);
  }

  function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    return args === undefined ? tauri.core.invoke<T>(cmd) : tauri.core.invoke<T>(cmd, args);
  }

  function trackStateQuery<T>(run: () => Promise<T>): Promise<T> {
    stateQueriesInFlight += 1;
    return run().finally(() => {
      stateQueriesInFlight -= 1;
      flushDeferredCardsChanged();
    });
  }

  function listen<T>(event: string, handler: (payload: T) => void): void {
    readyListeners.push(tauri.event.listen<T>(event, (e) => handler(e.payload)));
  }

  return {
    getState: () => trackStateQuery(() => invoke<LauncherState>('get_state')),
    setGreetingName: (name: string | null) => invoke<LauncherState>('set_greeting_name', { name }),
    renameAccount: (id: string, label: string) => invoke<LauncherState>('rename_account', { id, label }),
    setDetails: (id: string, email: string, realName: string) =>
      invoke<LauncherState>('set_details', { id, email, realName }),
    setPhoto: (id: string, dataUrl: string | null) => invoke<LauncherState>('set_photo', { id, dataUrl }),
    shortcuts: {
      takeRequest: () => invoke<OpenRequest | null>('take_open_request'),
      onRequest: async (listener) => {
        await tauri.event.listen<unknown>('launcher:open-request', () => listener());
      },
      create: (accountId) => invoke<void>('create_shortcut', { id: accountId }),
    },
    cards: {
      setColor: (id, color) => invoke<LauncherState>('set_card_color', { id, color }),
      move: (id, to) => invoke<LauncherState>('move_card', { id, to }),
      hidden: () => invoke<string[]>('hidden_accounts'),
    },
    antigravity: {
      add: (label, email, realName) => invoke<{ state: LauncherState; id: string }>('add_antigravity_account', { label, email, realName }),
    },
    openAccount: (id: string, at?: OpenAt) => invoke<ActionResult>('open_account', { id, at: at ?? null }),
    closeAccount: (id: string) => trackStateQuery(() => invoke<ActionResult>('close_account', { id })),
    startSignIn: (target: SignInTarget) => invoke<ActionResult>('start_sign_in', { target }),
    confirmSignIn: () => invoke<void>('confirm_sign_in'),
    cancelSignIn: () => invoke<void>('cancel_sign_in'),
    finishSignIn: () => invoke<void>('finish_sign_in'),
    waitLongerSignIn: () => invoke<void>('wait_longer_sign_in'),
    onSignIn: (listener: (status: SignInStatus) => void) => {
      listen<SignInStatus>('launcher:sign-in', listener);
    },
    onCardsChanged: (listener: () => void) => {
      cardsChangedListeners.push(listener);
      listen<unknown>('launcher:cards-changed', () => {
        if (stateQueriesInFlight > 0) {
          deferredCardsChanged = true;
          return;
        }
        listener();
      });
    },
    removeAccount: (id: string, closeFirst?: boolean) =>
      trackStateQuery(() => invoke<ActionResult>('remove_account', { id, closeFirst: closeFirst === true })),
    runningAccounts: () => trackStateQuery(() => invoke<string[]>('running_accounts')),
    memories: {
      begin: (sourceId: string, targetId: string) =>
        invoke<ActionError | null>('memories_begin', { sourceId, targetId }),
      proceed: () => invoke<void>('memories_proceed'),
      openClaude: () => invoke<ActionError | null>('memories_open_claude'),
      exported: () => invoke<ArrayBuffer>('memories_exported'),
      useParts: (parts: string[]) => invoke<void>('memories_use_parts', { parts }),
      replaceParts: (parts: string[]) => invoke<void>('memories_replace_parts', { parts }),
      copyPart: (index: number) => invoke<void>('memories_copy_part', { index }),
      finish: () => invoke<void>('memories_finish'),
      cancel: () => invoke<void>('memories_cancel'),
    },
    settings: {
      set: (change) => invoke<LauncherState>('set_settings', { change }),
      titleBar: (colours) => invoke<void>('set_title_bar', { colours }),
      atLogin: () => invoke<boolean>('get_at_login'),
      setAtLogin: (on) => invoke<void>('set_at_login', { on }),
      copyEmail: (id) => invoke<boolean>('copy_email', { id }),
      openLogFolder: () => invoke<void>('open_log_folder'),
      openBugForm: () => invoke<void>('open_bug_form'),
      exportCards: () => invoke<string>('export_cards'),
      importCards: (text) => invoke<{ state: LauncherState; added: number } | null>('import_cards', { text }),
    },
    async cardsShown(): Promise<void> {
      // Tauri's listen() is async; wait for every registered listener so early Rust events are never missed.
      await Promise.allSettled([...readyListeners]);
      await invoke<void>('cards_shown');
    },
    openVersionNotes: () => invoke<void>('open_version_notes'),
    async history(): Promise<ChangelogEntry[]> {
      const ctx = await invoke<ChangelogContext>('get_changelog_context');
      return parseChangelog(ctx.text, ctx.version);
    },
    async whatsNew(): Promise<ChangelogEntry[]> {
      const ctx = await invoke<ChangelogContext>('get_changelog_context');
      if (ctx.simulated) return [];
      return whatsNewToShow(ctx.lastSeenVersion, ctx.version, ctx.updated, parseChangelog(ctx.text, ctx.version));
    },
    whatsNewSeen: () => invoke<void>('whats_new_seen'),
    openRepo: () => invoke<void>('open_repo'),
    async copyDiagnostics(): Promise<boolean> {
      try {
        const ctx = await invoke<DiagnosticsContext>('get_diagnostics_context');
        const report = buildDiagnostics({
          createdAt: now(),
          launcherVersion: ctx.launcherVersion,
          claudeVersion: ctx.foundClaudeExe ? claudeVersion(ctx.foundClaudeExe) : null,
          windowsVersion: ctx.windowsVersion,
          accounts: ctx.accounts.map((a) => ({
            label: a.label ?? tables.english.mainAccount,
            state: a.state,
            running: a.running,
          })),
          paths: ctx.paths,
          log: ctx.log,
          env: ctx.env,
          personal: ctx.personal,
          claudeCheck: ctx.claudeCheck,
          detectionUnsure: ctx.detectionUnsure,
          simulated: ctx.simulated,
        }, diagnosticsReport);
        return await invoke<boolean>('write_diagnostics_clipboard', { text: report });
      } catch {
        return false;
      }
    },
    updates: {
      onStatus: (listener: (status: UpdateStatus) => void) => {
        listen<UpdateStatus>('launcher:update', listener);
      },
      later: () => invoke<void>('update_later'),
      show: () => invoke<ActionError | null>('update_show'),
      install: () => invoke<ActionError | null>('update_install'),
      openNotes: () => invoke<void>('update_open_notes'),
      openReleases: () => invoke<void>('update_open_releases'),
    },
  };
}

if (typeof window !== 'undefined' && window.__TAURI__ && !window.launcher) {
  installBrowserGuards(document);
  window.launcher = createTauriBridge(window.__TAURI__);
}
