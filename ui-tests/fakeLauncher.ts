// Typed fake window.launcher implementing LauncherApi for Edge/Playwright UI tests.
// Checked by `npm run typecheck` (`tsc -p ui-tests`) so missing or mismatched methods fail at compile time.
import type {
  ActionError, ActionResult, ChangelogEntry, LauncherApi, LauncherState, OpenAt, OpenRequest, SignInStatus, SignInTarget, TitleBarColours,
  UpdateStatus,
} from '../src/core/api.js';
import type { Settings } from '../src/core/settings.js';

export type NextErrorKey =
  | 'openAccount'
  | 'closeAccount'
  | 'removeAccount'
  | 'show'
  | 'install'
  | 'memoriesBegin'
  | 'memoriesOpenClaude'
  | 'settings'
  | 'shortcut'
  | 'addGoogle';

export interface FakeLauncherConfig {
  state: LauncherState;
  running: string[];
  /** Of those running, the ones without a window. */
  hidden?: string[];
  history: ChangelogEntry[];
  whatsNew: ChangelogEntry[];
  holdWhatsNew?: boolean;
  randomValue?: number;
  /** Waiting since before the page opened. */
  openRequest?: OpenRequest;
}

export interface FakeLauncherCallLog {
  whatsNewSeen: number;
  cardsShown: number;
  openVersionNotes: number;
  openRepo: number;
  memoriesOpenClaude: number;
  memoriesUseParts: string[][];
  memoriesReplaceParts: string[][];
  memoriesCopyPart: number[];
  memoriesFinish: number;
  memoriesCancel: number;
  updateLater: number;
  updateOpenNotes: number;
  updateOpenReleases: number;
  settings: Partial<Settings>[];
  titleBar: TitleBarColours[];
  atLogin: boolean[];
  copyEmail: string[];
  openLogFolder: number;
  openBugForm: number;
  openAccount: [id: string, at?: OpenAt][];
  move: [id: string, to: number][];
  shortcuts: string[];
  addGoogle: string[][];
}

export interface FakeLauncherMock {
  signIn(status: SignInStatus): void;
  update(status: UpdateStatus): void;
  setState(patch: Partial<LauncherState>): void;
  setRunning(ids: string[]): void;
  openRequest(request: OpenRequest): void;
  nextError(key: NextErrorKey, error: ActionError | null): void;
  nextCopyDiagnostics(ok: boolean): void;
  resolveStart(error?: ActionError | null): void;
  setHoldMemoriesOpenClaude(hold: boolean): void;
  resolveMemoriesOpenClaude(error?: ActionError | null): void;
  setHistory(entries: ChangelogEntry[]): void;
  resolveWhatsNew(entries: ChangelogEntry[]): void;
  getCalls(): FakeLauncherCallLog;
}

declare global {
  interface Window {
    launcher: LauncherApi;
    __mock?: FakeLauncherMock;
  }
}

/**
 * Self-contained browser init script injected before app.js runs.
 * Must not reference outer runtime helpers because Playwright serializes this function with toString().
 */
export function installFakeLauncher(config: FakeLauncherConfig): void {
  const fixedRandom = config.randomValue ?? 0.1;
  Math.random = () => fixedRandom;
  try {
    window.localStorage.removeItem('launcher:lastGreeting');
  } catch {
    // ignore storage errors
  }

  let state: LauncherState = structuredClone(config.state);
  let running: string[] = [...config.running];
  const hidden: string[] = config.hidden ?? [];
  let history: ChangelogEntry[] = structuredClone(config.history);
  const initialWhatsNew: ChangelogEntry[] = structuredClone(config.whatsNew);
  const holdWhatsNew = config.holdWhatsNew === true;

  let signInListener: (status: SignInStatus) => void = () => {};
  let updateListener: (status: UpdateStatus) => void = () => {};
  let cardsListener: () => void = () => {};

  let pendingStart: ((result: ActionResult) => void) | null = null;
  let pendingWhatsNew: ((entries: ChangelogEntry[]) => void) | null = null;
  let queuedWhatsNew: ChangelogEntry[] | null = null;
  let holdMemoriesOpenClaude = false;
  let pendingMemoriesOpenClaude: ((error: ActionError | null) => void) | null = null;

  const nextErrors: Partial<Record<NextErrorKey, ActionError | null>> = {};
  let nextDiagnosticsResult: boolean | undefined;
  const openRequests = config.openRequest ? [config.openRequest] : [];
  let openRequestListener: (() => void) | undefined;

  const calls: FakeLauncherCallLog = {
    whatsNewSeen: 0,
    cardsShown: 0,
    openVersionNotes: 0,
    openRepo: 0,
    memoriesOpenClaude: 0,
    memoriesUseParts: [],
    memoriesReplaceParts: [],
    memoriesCopyPart: [],
    memoriesFinish: 0,
    memoriesCancel: 0,
    updateLater: 0,
    updateOpenNotes: 0,
    updateOpenReleases: 0,
    settings: [],
    titleBar: [],
    atLogin: [],
    copyEmail: [],
    openLogFolder: 0,
    openBugForm: 0,
    openAccount: [],
    move: [],
    shortcuts: [],
    addGoogle: [],
  };

  const takeError = (key: NextErrorKey): ActionError | null => {
    const value = key in nextErrors ? (nextErrors[key] ?? null) : null;
    delete nextErrors[key];
    return value;
  };

  const snapshot = (): LauncherState => structuredClone(state);
  const resultWith = (key: NextErrorKey): Promise<ActionResult> =>
    Promise.resolve({ state: snapshot(), error: takeError(key) });

  const launcher: LauncherApi = {
    getState: () => Promise.resolve(snapshot()),
    setGreetingName: (name: string | null) => {
      const cleaned = name?.trim() ?? '';
      state = { ...state, greetingName: cleaned ? cleaned : null };
      return Promise.resolve(snapshot());
    },
    renameAccount: (id: string, label: string) => {
      const cleaned = label.trim();
      state = {
        ...state,
        accounts: state.accounts.map((a) => (a.id === id ? { ...a, label: cleaned || a.label } : a)),
      };
      return Promise.resolve(snapshot());
    },
    setDetails: (id: string, email: string, realName: string) => {
      state = {
        ...state,
        accounts: state.accounts.map((a) => (
          a.id === id ? { ...a, email: email.trim() || null, realName: realName.trim() || null } : a
        )),
      };
      return Promise.resolve(snapshot());
    },
    setPhoto: (id: string, dataUrl: string | null) => {
      const photos = { ...state.photos };
      if (dataUrl === null) delete photos[id];
      else photos[id] = dataUrl;
      state = { ...state, photos };
      return Promise.resolve(snapshot());
    },
    openAccount: (id: string, at?: OpenAt) => {
      calls.openAccount.push(at ? [id, at] : [id]);
      return resultWith('openAccount');
    },
    closeAccount: (_id: string) => resultWith('closeAccount'),
    startSignIn: (_target: SignInTarget) => new Promise<ActionResult>((resolve) => {
      pendingStart = resolve;
    }),
    confirmSignIn: () => Promise.resolve(),
    cancelSignIn: () => Promise.resolve(),
    finishSignIn: () => Promise.resolve(),
    waitLongerSignIn: () => Promise.resolve(),
    onSignIn: (listener: (status: SignInStatus) => void) => {
      signInListener = listener;
    },
    onCardsChanged: (listener: () => void) => {
      cardsListener = listener;
    },
    removeAccount: (_id: string, _closeFirst?: boolean) => resultWith('removeAccount'),
    runningAccounts: () => Promise.resolve([...running]),
    memories: {
      begin: (_sourceId: string, _targetId: string) => Promise.resolve(takeError('memoriesBegin')),
      proceed: () => Promise.resolve(),
      openClaude: () => {
        calls.memoriesOpenClaude += 1;
        if (holdMemoriesOpenClaude) {
          return new Promise<ActionError | null>((resolve) => {
            pendingMemoriesOpenClaude = resolve;
          });
        }
        return Promise.resolve(takeError('memoriesOpenClaude'));
      },
      useParts: (parts: string[]) => {
        calls.memoriesUseParts.push([...parts]);
        return Promise.resolve();
      },
      replaceParts: (parts: string[]) => {
        calls.memoriesReplaceParts.push([...parts]);
        return Promise.resolve();
      },
      copyPart: (index: number) => {
        calls.memoriesCopyPart.push(index);
        return Promise.resolve();
      },
      finish: () => {
        calls.memoriesFinish += 1;
        return Promise.resolve();
      },
      cancel: () => {
        calls.memoriesCancel += 1;
        return Promise.resolve();
      },
    },
    settings: {
      set: (change) => {
        if (takeError('settings')) return Promise.reject(new Error('disk full'));
        calls.settings.push(change);
        if (state.settings) state = { ...state, settings: { ...state.settings, ...change } };
        if (change.language) state.language = change.language === 'pt' ? 'pt' : 'en';
        return Promise.resolve(snapshot());
      },
      titleBar: (colours) => {
        calls.titleBar.push(colours);
        return Promise.resolve();
      },
      atLogin: () => Promise.resolve(calls.atLogin.at(-1) ?? false),
      setAtLogin: (on) => {
        if (takeError('settings')) return Promise.reject(new Error('registry'));
        calls.atLogin.push(on);
        return Promise.resolve();
      },
      copyEmail: (id) => {
        calls.copyEmail.push(id);
        return Promise.resolve(true);
      },
      exportCards: () => Promise.resolve('launcher-accounts-2027-01-02.json'),
      importCards: (text) => {
        if (!text.includes('launcherBackup')) return Promise.resolve(null);
        const account = { ...state.accounts.at(-1)!, id: 'imported', label: 'Imported', photo: null, signedIn: false };
        state = { ...state, accounts: [...state.accounts, account], signedOut: [...state.signedOut, 'imported'] };
        if (state.settings) state.settings = { ...state.settings, theme: 'light' };
        return Promise.resolve({ state: snapshot(), added: 1 });
      },
      openBugForm: () => {
        calls.openBugForm += 1;
        return Promise.resolve();
      },
      openLogFolder: () => {
        calls.openLogFolder += 1;
        return Promise.resolve();
      },
    },
    shortcuts: {
      takeRequest: () => {
        const request = openRequests.shift() ?? null;
        return Promise.resolve(request);
      },
      onRequest: (listener) => {
        openRequestListener = listener;
        return Promise.resolve();
      },
      create: (id) => {
        calls.shortcuts.push(id);
        return takeError('shortcut') ? Promise.reject(new Error('refused')) : Promise.resolve();
      },
    },
    cards: {
      setColor: (id, color) => {
        state = { ...state, accounts: state.accounts.map((a) => (a.id === id ? { ...a, color: color ?? undefined } : a)) };
        return Promise.resolve(snapshot());
      },
      hidden: () => Promise.resolve(hidden.filter((id) => running.includes(id))),
      move: (id, to) => {
        calls.move.push([id, to]);
        const list = state.antigravity?.some((a) => a.id === id) ? 'antigravity' : 'accounts';
        const accounts = state[list]!.filter((a) => a.id !== id);
        accounts.splice(to, 0, state[list]!.find((a) => a.id === id)!);
        state = { ...state, [list]: accounts };
        return Promise.resolve(snapshot());
      },
    },
    antigravity: {
      add: (label, email, realName) => {
        if (takeError('addGoogle')) return Promise.reject(new Error('disk full'));
        calls.addGoogle.push([label, email, realName]);
        const account = { id: 'new-google', label, email, realName: realName || null, photo: null, profileDir: 'g9', signedIn: null };
        state = { ...state, antigravity: [...state.antigravity!, account] };
        return Promise.resolve({ state: snapshot(), id: account.id });
      },
    },
    cardsShown: () => {
      calls.cardsShown += 1;
      return Promise.resolve();
    },
    openVersionNotes: () => {
      calls.openVersionNotes += 1;
      return Promise.resolve();
    },
    history: () => Promise.resolve(structuredClone(history)),
    whatsNew: () => {
      if (!holdWhatsNew) return Promise.resolve(structuredClone(initialWhatsNew));
      if (queuedWhatsNew !== null) {
        const list = queuedWhatsNew;
        queuedWhatsNew = null;
        return Promise.resolve(structuredClone(list));
      }
      return new Promise<ChangelogEntry[]>((resolve) => {
        pendingWhatsNew = resolve;
      });
    },
    whatsNewSeen: () => {
      calls.whatsNewSeen += 1;
      return Promise.resolve();
    },
    openRepo: () => {
      calls.openRepo += 1;
      return Promise.resolve();
    },
    copyDiagnostics: () => {
      const value = nextDiagnosticsResult ?? true;
      nextDiagnosticsResult = undefined;
      return Promise.resolve(value);
    },
    updates: {
      onStatus: (listener: (status: UpdateStatus) => void) => {
        updateListener = listener;
      },
      later: () => {
        calls.updateLater += 1;
        return Promise.resolve();
      },
      show: () => Promise.resolve(takeError('show')),
      install: () => Promise.resolve(takeError('install')),
      openNotes: () => {
        calls.updateOpenNotes += 1;
        return Promise.resolve();
      },
      openReleases: () => {
        calls.updateOpenReleases += 1;
        return Promise.resolve();
      },
    },
  };

  const mock: FakeLauncherMock = {
    signIn: (status) => {
      signInListener(status);
    },
    update: (status) => {
      updateListener(status);
    },
    setState: (patch) => {
      state = { ...state, ...patch };
      cardsListener();
    },
    setRunning: (ids) => {
      running = [...ids];
    },
    openRequest: (request) => {
      openRequests.push(request);
      openRequestListener?.();
    },
    nextError: (key, error) => {
      nextErrors[key] = error;
    },
    nextCopyDiagnostics: (ok) => {
      nextDiagnosticsResult = ok;
    },
    resolveStart: (error) => {
      const resolver = pendingStart;
      pendingStart = null;
      resolver?.({ state: snapshot(), error: error ?? null });
    },
    setHoldMemoriesOpenClaude: (hold) => {
      holdMemoriesOpenClaude = hold;
    },
    resolveMemoriesOpenClaude: (error) => {
      const resolver = pendingMemoriesOpenClaude;
      pendingMemoriesOpenClaude = null;
      resolver?.(error ?? null);
    },
    setHistory: (entries) => {
      history = structuredClone(entries);
    },
    resolveWhatsNew: (entries) => {
      if (pendingWhatsNew) {
        const resolver = pendingWhatsNew;
        pendingWhatsNew = null;
        resolver(structuredClone(entries));
      } else {
        queuedWhatsNew = structuredClone(entries);
      }
    },
    getCalls: () => structuredClone(calls),
  };

  if (!state.settings) { // like the Electron shell
    delete launcher.settings;
    delete launcher.cards;
    delete launcher.shortcuts;
    delete launcher.antigravity;
  }
  window.launcher = launcher;
  window.__mock = mock;
}
