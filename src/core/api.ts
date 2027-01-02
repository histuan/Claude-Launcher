// Shape of the API the preload exposes as window.launcher (types, plus the list of start steps).
import type { ChangelogEntry, ChangelogGroup } from './changelog.js';
import type { CardColor } from './card.js';
import type { Account } from './config.js';
import type { Settings } from './settings.js';
import type { MarkerAccount } from './signIn.js';

export type { ChangelogEntry, ChangelogGroup };

/** Steps of Add account / Sign in before the sign-in window is up, in order. */
export const START_STEPS = ['closing', 'preparing', 'opening'] as const;
export type StartStep = typeof START_STEPS[number];

/** Progress of the sign-in flow, sent from the main process to the window. */
export type SignInStatus =
  /** Before the sign-in window opens (shown at once, so the click never feels frozen). */
  | { phase: 'starting'; step: StartStep }
  | { phase: 'waiting' | 'saving' }
  /** "I've signed in" is checking for a saved session (countdown), then found none (the sign-in stays open). */
  | { phase: 'checking'; secondsLeft: number }
  | { phase: 'notFound' }
  | { phase: 'done'; account: MarkerAccount }
  /** No cookie database write within ~45 s: nothing moved yet; the person picks Wait longer or Cancel. */
  | { phase: 'notSaved' }
  | { phase: 'cancelled' }
  /** stashPath: where the main profile is kept when it could not be put back (null = it is back in place). */
  | { phase: 'failed'; stashPath: string | null };

/** Self-update (Phase 5.2), sent from the main process to the window. */
export type UpdateStatus =
  /** A newer release: "Version X is available. Install now?" (What's new / Later / Install). */
  | { phase: 'available'; version: string; /** Later was chosen before the page was drawn again. */ deferred?: boolean }
  | { phase: 'downloading'; version: string; percent: number }
  /** Downloaded: the launcher closes, installs silently and opens again. */
  | { phase: 'installing'; version: string }
  /** The download or the install failed: a short message with a link to the Releases page. */
  | { phase: 'failed'; version: string }
  /** 0.6.2: the remembered version shown at once is not newer any more (the check cleared it). */
  | { phase: 'none' };

export interface LauncherState {
  /** Greeting name from Windows (already cleaned). */
  defaultName: string;
  /** Name typed by the person; null = use defaultName. */
  greetingName: string | null;
  accounts: Account[];
  /** 2.0.0: Google Antigravity accounts. Absent when it is not installed and has no cards: no switch is shown. */
  antigravity?: Account[];
  /** Card photos as data URLs, by account id (accounts without a photo show their initial). */
  photos: Record<string, string>;
  /** Ids of the extra accounts whose profile is not signed in yet (they get a "Sign in" action). */
  signedOut: string[];
  /** Closed extra accounts whose cookie database is still locked and being read again ("Checking…", up to ~10 s). */
  checking: string[];
  /** false when the default Claude profile could not be found with confidence: Add account / Sign in are off. */
  signInAvailable: boolean;
  /** Started with --simulate-claude-change: Add account, Sign in again, Remove and photo changes are off. */
  simulated: boolean;
  /** Diagnostics file listing the folders checked (paths only). */
  signInLog: string;
  /** sign-in-timings.log (step names, paths and durations only), shown as the version label's tooltip. */
  timingsLog: string;
  /** Sign-in in progress (e.g. resumed on startup), or null. */
  signIn: SignInStatus | null;
  /** The launcher's own version (app.getVersion()), shown in the bottom-right corner. */
  version: string;
  /** 1.2.0. Absent in a shell without settings: the gear button is not shown. */
  settings?: Settings;
  /** 1.8.0: what the "system" language comes to. Absent in a shell with English only. */
  language?: 'en' | 'pt';
}

/** Add account (new card, created when the sign-in succeeds) or Sign in on an existing card. */
export type SignInTarget = { label: string; email: string; realName: string } | { accountId: string };

/** Keys of strings.errors. */
export type ActionError =
  | 'notInstalled' | 'lookupFailed' | 'launchFailed' | 'running' | 'folder'
  // Phase 4.1: Claude started without a window; an account that would not close
  | 'noWindow' | 'closeFailed'
  // sign-in
  | 'noProfile' | 'pending' | 'defaultRunning' | 'reopened' | 'profileInUse' | 'disk'
  // Receive memories from… (Phase 5.1): the source is no longer signed in
  | 'notSignedIn'
  // 1.4.0: a shortcut to a card that was removed
  | 'gone'
  // 1.0.1: --simulate-claude-change keeps the config read-only, so nothing that changes folders or photos runs
  | 'simulated';

/** Where in Claude an account opens. */
export type OpenAt = 'chat' | 'code' | 'cowork' | 'usage';

export interface OpenRequest { id: string; error: ActionError | null }

export interface ActionResult {
  state: LauncherState;
  error: ActionError | null;
}

/** Colours of the page ("#rrggbb") for the title bar that Windows draws. */
export interface TitleBarColours { dark: boolean; background: string; foreground: string }

export interface LauncherApi {
  getState(): Promise<LauncherState>;
  setGreetingName(name: string | null): Promise<LauncherState>;
  renameAccount(id: string, label: string): Promise<LauncherState>;
  /** "Edit details": typed e-mail (required) and real name (optional); an invalid e-mail changes nothing. */
  setDetails(id: string, email: string, realName: string): Promise<LauncherState>;
  /** "Change photo": a square PNG data URL (cropped by the window); null = back to the initial. */
  setPhoto(id: string, dataUrl: string | null): Promise<LauncherState>;
  /**
   * Closes the launcher once the account's Claude window is visible; error noWindow keeps it open.
   * `at` (1.4.0) works only in a shell with settings.
   */
  openAccount(id: string, at?: OpenAt): Promise<ActionResult>;
  /** Ends only this account's Claude processes ("Close this account"). */
  closeAccount(id: string): Promise<ActionResult>;
  /** Closes the main Claude, stashes its profile and opens a blank Claude to sign in (WINDOWS.md §4). */
  startSignIn(target: SignInTarget): Promise<ActionResult>;
  /** "I've signed in": read-only check, then finishes or reports notFound (fallback for the automatic detection). */
  confirmSignIn(): Promise<void>;
  cancelSignIn(): Promise<void>;
  /** "I'm signed in" after notFound: finishes without the sign-in signal (same cookie-write wait). */
  finishSignIn(): Promise<void>;
  /** "Wait longer" after notSaved: another ~45 s wait for the cookie write. */
  waitLongerSignIn(): Promise<void>;
  onSignIn(listener: (status: SignInStatus) => void): void;
  /** A background card check changed something ("Checking…", "Not signed in"): get the state again and redraw. */
  onCardsChanged(listener: () => void): void;
  /** closeFirst: "Close and remove" on a running account; without it a running account gives error running. */
  removeAccount(id: string, closeFirst?: boolean): Promise<ActionResult>;
  /** Ids of the accounts whose Claude is running. */
  runningAccounts(): Promise<string[]>;
  /** Receive memories from… (Phase 5.1). The text stays only in the main process's memory until Done / Cancel. */
  memories: {
    /** The warning is shown: nothing opens yet. Error notSignedIn if the source is not offered any more. */
    begin(sourceId: string, targetId: string): Promise<ActionError | null>;
    /** Proceed: accepts the warning and moves to step 1 (nothing opens until openClaude). */
    proceed(): Promise<void>;
    /** Opens the Claude account for the current step (source in step 1, target in step 2). */
    openClaude(): Promise<ActionError | null>;
    /** Step 1: the .zip exported since the last call, from Downloads. Empty = not there yet. */
    exported?(): Promise<ArrayBuffer>;
    /** The text in parts of whole files, each under the limit: part 1 goes on the clipboard, enters step 2. */
    useParts(parts: string[]): Promise<void>;
    /** Replaces the parts during step 2 (e.g. split smaller) and puts the new part 1 on the clipboard. */
    replaceParts(parts: string[]): Promise<void>;
    /** Copy part / Next part (0-based). */
    copyPart(index: number): Promise<void>;
    /** Done or Cancel: the text is forgotten (and taken off the clipboard if it is still there). */
    finish(): Promise<void>;
    cancel(): Promise<void>;
  };
  /** 1.2.0: the settings page. Absent in a shell without settings. */
  settings?: {
    /** Saves the given settings and keeps the others. */
    set(change: Partial<Settings>): Promise<LauncherState>;
    titleBar(colours: TitleBarColours): Promise<void>;
    /** "Open when Windows starts": kept by Windows, not in the launcher config. */
    atLogin(): Promise<boolean>;
    setAtLogin(on: boolean): Promise<void>;
    /** Puts the account's e-mail on the clipboard. false = no e-mail, or the clipboard is busy. */
    copyEmail(accountId: string): Promise<boolean>;
    /** Opens the folder with the launcher's log file. */
    openLogFolder(): Promise<void>;
    /** The bug form on GitHub, in the browser, with the version filled in. Nothing else goes with it. */
    openBugForm(): Promise<void>;
    /** Saves the cards and the settings in Downloads and shows the file there. Its name. */
    exportCards(): Promise<string>;
    /** The text of that file. `added`: how many cards came in. null = it is another kind of file. */
    importCards(text: string): Promise<{ state: LauncherState; added: number } | null>;
  };
  /** 1.4.0. Absent in a shell without settings. */
  shortcuts?: {
    /** An account that a shortcut asked for: to open here, or that did not open (`error`). null = none. */
    takeRequest(): Promise<OpenRequest | null>;
    /** Ready when the promise is: a request from before it has to be taken by hand. */
    onRequest(listener: () => void): Promise<void>;
    /** Puts a shortcut to this account on the desktop. Rejects when Windows refuses it. */
    create(accountId: string): Promise<void>;
  };
  /** 1.4.0. Absent in a shell without settings. */
  cards?: {
    /** null = back to the launcher's own color. */
    setColor(id: string, color: CardColor | null): Promise<LauncherState>;
    /** Puts an extra account at this place in the list. Main is always the first one (0). */
    move(id: string, to: number): Promise<LauncherState>;
    /** Running accounts with no window on the screen. */
    hidden(): Promise<string[]>;
  };
  /** 2.0.0. Absent in a shell without Antigravity. */
  antigravity?: {
    /** A card for another Google account. Opening it for the first time shows Antigravity's own sign-in. */
    add(label: string, email: string, realName: string): Promise<{ state: LauncherState; id: string }>;
  };
  /** The first cards are on screen: logs the startup time and starts the cookie checks (background). */
  cardsShown(): Promise<void>;
  /** 0.6.2: the version label opens the installed version's release page (URL built in the main process). */
  openVersionNotes(): Promise<void>;
  /** 1.0.3: full parsed CHANGELOG.md, newest first (for the version label). */
  history(): Promise<ChangelogEntry[]>;
  /** 1.0.3: versions to show once after an update (newest first), or [] when nothing should open. */
  whatsNew(): Promise<ChangelogEntry[]>;
  /** 1.0.3: records the current version as seen (called by the renderer once the What's new dialog opens). */
  whatsNewSeen(): Promise<void>;
  /** 1.0.3: opens the repository's GitHub page in the browser (fixed URL built in the main process). */
  openRepo(): Promise<void>;
  /** 0.7.0: "Copy diagnostics": a plain-text report on the clipboard, nothing personal. false = could not copy. */
  copyDiagnostics(): Promise<boolean>;
  /** Self-update (Phase 5.2, 0.6.2): checked once per start, never blocking the cards; nothing is ever forced. */
  updates: {
    onStatus(listener: (status: UpdateStatus) => void): void;
    /** Later: the corner link keeps the offer; asked again on the next start. */
    later(): Promise<void>;
    /** The corner link "Update to X": error pending while a sign-in or the memory assistant is in progress. */
    show(): Promise<ActionError | null>;
    /** Error pending while a sign-in or the memory assistant is in progress (nothing downloads). */
    install(): Promise<ActionError | null>;
    /** "What's new": the offered version's release page, in the browser. */
    openNotes(): Promise<void>;
    /** The Releases page, in the browser (from the error message). */
    openReleases(): Promise<void>;
  };
}
