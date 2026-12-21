// Typed window.launcher bridge for Tauri 2 (matches LauncherApi in src/core/api.ts).
// Loaded before app.js in the Tauri web bundle; uses no Node.js built-ins.
import type {
  ActionError, ActionResult, ChangelogEntry, LauncherApi, LauncherState, SignInStatus, SignInTarget, UpdateStatus,
} from '../core/api.js';
import { parseChangelog, whatsNewToShow } from '../core/changelog.js';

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

declare global {
  interface Window {
    __TAURI__?: TauriGlobal;
    launcher: LauncherApi;
  }
}

export function createTauriBridge(tauri: TauriGlobal): LauncherApi {
  const readyListeners: Promise<unknown>[] = [];

  function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
    return args === undefined ? tauri.core.invoke<T>(cmd) : tauri.core.invoke<T>(cmd, args);
  }

  function listen<T>(event: string, handler: (payload: T) => void): void {
    readyListeners.push(tauri.event.listen<T>(event, (e) => handler(e.payload)));
  }

  return {
    getState: () => invoke<LauncherState>('get_state'),
    setGreetingName: (name: string | null) => invoke<LauncherState>('set_greeting_name', { name }),
    renameAccount: (id: string, label: string) => invoke<LauncherState>('rename_account', { id, label }),
    setDetails: (id: string, email: string, realName: string) =>
      invoke<LauncherState>('set_details', { id, email, realName }),
    setPhoto: (id: string, dataUrl: string | null) => invoke<LauncherState>('set_photo', { id, dataUrl }),
    openAccount: (id: string) => invoke<ActionResult>('open_account', { id }),
    closeAccount: (id: string) => invoke<ActionResult>('close_account', { id }),
    startSignIn: (target: SignInTarget) => invoke<ActionResult>('start_sign_in', { target }),
    confirmSignIn: () => invoke<void>('confirm_sign_in'),
    cancelSignIn: () => invoke<void>('cancel_sign_in'),
    finishSignIn: () => invoke<void>('finish_sign_in'),
    waitLongerSignIn: () => invoke<void>('wait_longer_sign_in'),
    onSignIn: (listener: (status: SignInStatus) => void) => {
      listen<SignInStatus>('launcher:sign-in', listener);
    },
    onCardsChanged: (listener: () => void) => {
      listen<unknown>('launcher:cards-changed', () => listener());
    },
    removeAccount: (id: string, closeFirst?: boolean) =>
      invoke<ActionResult>('remove_account', { id, closeFirst: closeFirst === true }),
    runningAccounts: () => invoke<string[]>('running_accounts'),
    memories: {
      begin: (sourceId: string, targetId: string) =>
        invoke<ActionError | null>('memories_begin', { sourceId, targetId }),
      proceed: () => invoke<void>('memories_proceed'),
      openClaude: () => invoke<ActionError | null>('memories_open_claude'),
      useParts: (parts: string[]) => invoke<void>('memories_use_parts', { parts }),
      replaceParts: (parts: string[]) => invoke<void>('memories_replace_parts', { parts }),
      copyPart: (index: number) => invoke<void>('memories_copy_part', { index }),
      finish: () => invoke<void>('memories_finish'),
      cancel: () => invoke<void>('memories_cancel'),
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
    copyDiagnostics: () => invoke<boolean>('copy_diagnostics'),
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
  window.launcher = createTauriBridge(window.__TAURI__);
}
