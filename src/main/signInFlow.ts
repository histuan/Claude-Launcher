// Sign-in by snapshot (WINDOWS.md §4). The only code that writes to the default Claude profile.
// Rules: marker before the stash; the stash is only ever renamed back, never deleted; a live default
// Claude aborts; a failed restore keeps the marker and reports the exact stash path.
import { cp, lstat, mkdir, open, readdir, readFile, rename, rm, stat } from 'node:fs/promises';
import path from 'node:path';
import type { SignInStatus, StartStep } from '../core/api.js';
import { isLauncherProfileDir } from '../core/config.js';
import {
  accountKeyNames, containsSessionKey, defaultSlot, MARKER_VERSION, newAccountKey, parseMarker, STASH_SUFFIX, stashIn, type Marker, type MarkerAccount,
} from '../core/signIn.js';

export type StartError = 'pending' | 'defaultRunning' | 'reopened' | 'profileInUse' | 'disk' | 'folder' | 'launchFailed';

type CloseResult = 'not running' | 'graceful' | 'forced' | 'reopened' | false;

export interface SignInDeps {
  userProfile: string;
  /** %LOCALAPPDATA%\ClaudeLauncher\login-pending.json */
  markerFile: string;
  /** Main processes of the default Claude instance (no --user-data-dir). */
  listDefaultPids(): Promise<number[]>;
  /**
   * Same list, plus whether one of them has a visible window. Used once, at the start: the main Claude is reopened at
   * the end only if it had a visible window (Claude runs hidden after its window is closed, with no tray icon on
   * a real PC: reopening it would pop up a window the person had closed). Without it: every running one counts.
   */
  listDefaultWindows?(): Promise<{ pids: number[]; visible: boolean }>;
  /** Asks the processes to close (taskkill /T without /F). */
  closeGracefully(pids: number[]): Promise<void>;
  /** Force-ends the processes and their children (taskkill /T /F). */
  kill(pids: number[]): Promise<void>;
  /** Cheap exit check for one process (no PowerShell), polled every ~250 ms while Claude closes. */
  isAlive(pid: number): boolean;
  /** Any process whose exe lives inside `dir` (e.g. the Claude Code CLI under <profile>\claude-code). */
  listPidsInside(dir: string): Promise<number[]>;
  /** Opens Claude without flag (default profile). */
  launchDefault(): Promise<void>;
  /**
   * Best effort, not awaited: brings the sign-in window to the front once it shows (gives up after ~8 s). Never fails
   * the sign-in. When it settles, the account keys present at that moment become the baseline. Claude may start
   * without a window: `openAgain` opens it once more, and does nothing once the sign-in is closing.
   */
  focusDefault?(openAgain: () => Promise<void>): Promise<void>;
  /** Whether a folder can go from one to the other with a rename (default: the same drive). */
  sameDrive?(a: string, b: string): Promise<boolean>;
  freeBytes(dir: string): Promise<number>;
  onStatus(status: SignInStatus): void;
  /** Step timings for sign-in-timings.log: paths and durations only, never cookies, tokens or config values. */
  log?(line: string): void;
  minFreeBytes?: number;
  sleep?: (ms: number) => Promise<void>;
  /**
   * Start and cancel: how long a close request gets before the force-end (~1 s). Claude only closes its window on a
   * close request (0.4.3 test), so this is kept short.
   */
  gracefulMs?: number;
  /** Process exit poll interval during the graceful close (~250 ms). */
  exitPollMs?: number;
  /**
   * Finishing: after a new account key, wait for Chromium's cookie database write (Network\Cookies or its -journal /
   * -wal gets a newer mtime or another size; stat only), polled every cookiePollMs (~500 ms), at most cookieWaitMs
   * (~45 s) per wait; then cookieSettleMs (~1 s) before the force-end. Chromium commits cookies about every 30 s and
   * the sign-in needs that write (0.4.4 tests: a force-end before it opened the account signed out).
   */
  cookieWaitMs?: number;
  cookiePollMs?: number;
  cookieSettleMs?: number;
  /** "I've signed in": how long to keep checking for a saved session before saying none was found. */
  checkMs?: number;
  now?: () => number;
  /** Closing in all (close request + force-end): give up after ~10 s. */
  closeTimeoutMs?: number;
  pollMs?: number;
}

// The cookie database files whose write the finish waits for (stat only: never opened while Claude runs).
const COOKIE_DB = ['Cookies', 'Cookies-journal', 'Cookies-wal'].map((f) => path.join('Network', f));
// The login cookie lives in <profile>\Network\Cookies; plain <profile>\Cookies only in old layouts.
// Partitions\*\Network\Cookies (launch previews) are not looked at.
const COOKIE_FILES = ['Cookies', 'Cookies-journal', 'Cookies-wal'].flatMap((f) => [path.join('Network', f), f]);
const notFound = (err: unknown): boolean => ['ENOENT', 'ENOTDIR'].includes((err as NodeJS.ErrnoException).code ?? '');
/**
 * Whether something is at `p`, a broken link included. A main profile that could not be checked must not count as
 * missing, and "not found" is also the answer behind a link to a disconnected drive: false only when the closest thing
 * above it can be reached, else an error.
 */
async function exists(p: string): Promise<boolean> {
  for (let at = p; ; at = path.dirname(at)) {
    try {
      await lstat(at);
    } catch (err) {
      if (notFound(err) && path.dirname(at) !== at) continue;
      throw err;
    }
    if (at === p) return true;
    await stat(at);
    return false;
  }
}
const sameDrive = async (a: string, b: string): Promise<boolean> => (await stat(a)).dev === (await stat(b)).dev;
/** Sign in again (1.0.1): the card's previous folder waits here until its new session is in place. */
const OLD_SUFFIX = '.launcher-old';

export class SignInFlow {
  private marker: Marker | null = null;
  private busy = false;
  private checking = false;
  /** After a cap without a cookie write: waiting for the person (Wait longer / Cancel); detection paused. */
  private notSaved = false;
  /** Cookie database stats when the keys appeared (kept across "Wait longer"). */
  private cookieBase: string | null = null;
  /** Cookie database stats when the sign-in window opened: the baseline of a finish by hand. */
  private windowCookies: string | null = null;
  /**
   * Account-related config.json key names when the sign-in window opened: only a key that is not in this set is a
   * sign-in. Empty after a restart ("continue sign-in"): the profile is a blank one, and the person may have
   * signed in before the restart.
   */
  private baseline: string[] = [];
  /** false from the launch until the baseline is taken: detection waits, "I've signed in" awaits it. */
  private baselineSet = true;
  private baselineReady: Promise<void> = Promise.resolve();
  /** The start() in flight (never rejects), or null. */
  private starting: Promise<unknown> | null = null;
  /** The second launch of a sign-in Claude without a window: nothing is closed or moved while it runs. */
  private openingAgain: Promise<void> = Promise.resolve();
  /** Counts the window waits: only the latest one may open Claude again. */
  private windowWait = 0;
  /** %LOCALAPPDATA%\ClaudeLauncher\main-profile: outside Claude-Data, where Claude looks for a renamed folder (#91). */
  private readonly stashDir: string;
  private readonly sleep: (ms: number) => Promise<void>;
  private readonly pollMs: number;

  constructor(private readonly deps: SignInDeps) {
    this.sleep = deps.sleep ?? ((ms) => new Promise((r) => setTimeout(r, ms)));
    this.pollMs = deps.pollMs ?? 500;
    this.stashDir = path.join(path.dirname(deps.markerFile), 'main-profile');
  }

  /** Also true while start() runs: the window close and a second start wait from the first step on. */
  get active(): boolean {
    return this.marker !== null || this.starting !== null;
  }

  // ---------- Start (steps 1–4) ----------

  start(slot: string, account: MarkerAccount): Promise<StartError | null> {
    if (this.starting) return Promise.resolve('pending');
    const run = this.begin(slot, account).finally(() => { this.starting = null; });
    this.starting = run.catch(() => undefined);
    return run;
  }

  private async begin(slot: string, account: MarkerAccount): Promise<StartError | null> {
    if (!isLauncherProfileDir(account.profileDir, this.deps.userProfile)) {
      throw new Error(`Refusing a profile folder outside ClaudeProfiles: ${account.profileDir}`);
    }
    if (defaultSlot(slot) !== slot) throw new Error(`Refusing a slot that is not a Claude profile folder: ${slot}`);
    const t0 = this.now();
    // All of this first: do not close the person's Claude for nothing.
    let stash: string;
    try {
      if (this.marker || (await exists(this.deps.markerFile)) || (await exists(slot + STASH_SUFFIX))
        || (await this.leftAside()).length > 0) return 'pending';
      if ((await this.deps.freeBytes(path.parse(slot).root)) < (this.deps.minFreeBytes ?? 500 * 1024 ** 2)) return 'disk';
      stash = await this.stashFor(slot);
      // Even a loose file, which leftAside skips: after a crash the restore would put it back over the main profile.
      if (await exists(stash)) return 'folder';
    } catch (err) {
      console.warn(`Could not check the folders of the sign-in: ${(err as Error).message}`);
      return 'folder';
    }

    this.step('closing');
    const found = this.deps.listDefaultWindows
      ? await this.deps.listDefaultWindows()
      : { pids: await this.deps.listDefaultPids(), visible: true };
    const { pids } = found;
    // "Reopen the main Claude at the end": only when it was running with a visible window.
    const mainWasRunning = pids.length > 0 && found.visible;
    this.log(`start: main Claude: ${pids.length === 0 ? 'not running' : found.visible ? 'running with a window' : 'running hidden'}`, t0);
    // A default Claude that was not there before (the person opened it again) stops the start at once.
    const closed = await this.closeDefault({ pids, stopOnNew: true });
    this.log(`start: close main Claude: ${closed || 'still running'}`, t0);
    if (closed === 'reopened') return 'reopened';
    if (!closed) return 'defaultRunning';
    // Something else still runs from the profile folder (e.g. Claude Code in a terminal): it would lock files or
    // break when its folder moves. Do not touch it; give the person their main Claude back.
    if ((await this.deps.listPidsInside(slot)).length > 0) {
      if (mainWasRunning) await this.deps.launchDefault().catch(() => undefined);
      return 'profileInUse';
    }

    this.step('preparing');
    const t1 = this.now();
    let marker: Marker;
    try {
      marker = {
        version: MARKER_VERSION, state: 'signing-in', slot, stash, stashed: await exists(slot), mainWasRunning,
        account, startedAt: Date.now(),
      };
      await this.writeMarker(marker);
    } catch (err) {
      // Nothing moved yet: give the person their main Claude back.
      console.warn(`Could not check the main profile or write the sign-in marker: ${(err as Error).message}`);
      await rm(this.deps.markerFile, { force: true }).catch(() => undefined);
      if (mainWasRunning) await this.deps.launchDefault().catch(() => undefined);
      return 'folder';
    }
    if (marker.stashed) {
      try {
        await this.move(slot, stash, false);
      } catch (err) {
        console.warn(`Could not stash the default profile: ${(err as Error).message}`);
        await rm(this.deps.markerFile, { force: true });
        if (mainWasRunning) await this.deps.launchDefault().catch(() => undefined);
        return 'folder';
      }
    }
    this.marker = marker;
    this.log(`start: prepare a clean profile (stashed: ${marker.stashed})`, t1);
    this.step('opening');
    const t2 = this.now();
    try {
      await this.deps.launchDefault();
    } catch (err) {
      console.warn(`Could not open the default Claude: ${(err as Error).message}`);
      await this.stop();
      return 'launchFailed';
    }
    this.log('start: open the sign-in window', t2);
    // Baseline once the sign-in window shows (nobody can sign in before), so keys a blank Claude writes while starting
    // up never count as a sign-in. Without a window wait: right after the launch.
    this.baselineSet = false;
    this.baselineReady = this.showSignInWindow(marker).then(async () => {
      const keys = accountKeyNames(await this.readConfig(slot)) ?? [];
      if (this.marker !== marker) return;
      this.baseline = keys;
      this.windowCookies = await cookieDbStats(slot);
      this.baselineSet = true;
      this.log(`start: account keys when the window opened: ${keys.join(', ') || 'none'}`);
    });
    if (!this.deps.focusDefault) await this.baselineReady;
    this.log('start: total', t0);
    this.deps.onStatus({ phase: 'waiting' });
    return null;
  }

  /** The launcher's folder, or the 1.0.5 place when that is on another drive: the main profile is never copied. */
  private async stashFor(slot: string): Promise<string> {
    try {
      await mkdir(this.stashDir, { recursive: true });
      if (await (this.deps.sameDrive ?? sameDrive)(path.dirname(slot), this.stashDir)) return stashIn(this.stashDir, slot);
      this.log('start: the launcher\'s folder is on another drive: the main profile waits next to its own place');
    } catch (err) {
      console.warn(`Could not use ${this.stashDir}: ${(err as Error).message}`);
    }
    return slot + STASH_SUFFIX;
  }

  private async showSignInWindow(marker: Marker): Promise<void> {
    const wait = ++this.windowWait;
    await this.deps.focusDefault?.(async () => {
      if (this.marker !== marker || this.busy || this.windowWait !== wait) return;
      this.log('no sign-in window yet: Claude opened again');
      this.openingAgain = this.deps.launchDefault().catch(() => undefined);
      await this.openingAgain;
    }).catch(() => undefined);
  }

  // ---------- Detection (step 5) ----------

  /**
   * One detection tick (every ~1 s from the main process while the dialog is open). The fast signal is a new
   * account-related key NAME in config.json (a plain file, readable while Claude runs; see newAccountKey: works with
   * the 3.x oauth:tokenCache and the 4.x lastKnownAccountUuid layouts); the finish then waits for the cookie
   * database write, which the sign-in needs.
   */
  async poll(): Promise<void> {
    const marker = this.marker;
    if (!marker || this.busy || this.notSaved || !this.baselineSet) return;
    if (await this.accountKey(marker.slot)) await this.finish();
  }

  /**
   * "I've signed in" button. Read-only check: finishes at once on the same signal as the detection (a new account
   * key) or if the session cookie is on disk; otherwise
   * keeps checking for ~15 s ("checking" with a countdown, Cancel stays available) and then reports "notFound".
   * A negative result never stashes, moves or restores anything: the sign-in simply stays open.
   */
  async confirm(): Promise<void> {
    const marker = this.marker;
    if (!marker || this.busy || this.checking || this.notSaved) return;
    this.checking = true;
    const now = this.deps.now ?? Date.now;
    let shown = -1;
    try {
      await this.baselineReady; // at most the ~8 s window wait, only right after the start
      const deadline = now() + (this.deps.checkMs ?? 15_000);
      for (;;) {
        if (this.marker !== marker || this.busy) return; // cancelled, or the automatic detection is finishing
        if ((await this.accountKey(marker.slot)) || (await this.sessionSaved(marker.slot))) return await this.finish();
        if (this.marker !== marker || this.busy) return; // the same, after the read: never re-enable Cancel then
        const left = Math.ceil((deadline - now()) / 1000);
        if (left <= 0) break;
        if (left !== shown) this.deps.onStatus({ phase: 'checking', secondsLeft: left });
        shown = left;
        await this.sleep(this.pollMs);
      }
      if (this.marker === marker && !this.busy) this.deps.onStatus({ phase: 'notFound' });
    } finally {
      this.checking = false;
    }
  }

  // ---------- Finish (steps 6–7) ----------

  private async finish(): Promise<void> {
    const marker = this.marker;
    if (!marker || this.busy) return;
    this.busy = true;
    try {
      await this.openingAgain;
      // Before Claude is ended or anything moves: without its stash, the folder in the slot is the main profile.
      if (!(await this.slotIsThrowaway(marker))) {
        this.log('finish: the slot holds the main profile (no stash); nothing is moved');
        return await this.restore(marker, { phase: 'failed', stashPath: null });
      }
      this.deps.onStatus({ phase: 'saving' });
      const t0 = this.now();
      // A close request never works (Claude only closes its window and keeps running), so Claude is force-ended, but only after its cookie
      // database write: a forced end loses what is not committed yet. No write within the cap: nothing moves.
      const written = await this.waitForCookieWrite(marker.slot);
      this.log(`finish: wait for the cookie write: ${written ? 'written' : 'cap'}`, t0);
      if (!written) {
        this.notSaved = true;
        this.deps.onStatus({ phase: 'notSaved' });
        return;
      }
      await this.sleep(this.deps.cookieSettleMs ?? 1000);
      const closed = await this.closeDefault({ gracefulMs: 0 });
      this.log(`finish: close the sign-in Claude: ${closed || 'still running'}`, t0);
      if (!closed) return this.failed(marker);
      const { profileDir, isNew } = marker.account;
      // An existing card's folder may hold a working session: only a profile that reads as signed in replaces it
      // (the sign-in profile started blank, so the sessionKey text in its cookie files is a sound signal).
      if (!isNew && !(await this.sessionSaved(marker.slot))) {
        this.log('finish: the new profile is not signed in; the card\'s folder is kept', t0);
        await this.deps.launchDefault().catch(() => undefined); // the sign-in Claude again, so Wait longer can work
        void this.showSignInWindow(marker);
        this.notSaved = true;
        this.deps.onStatus({ phase: 'notSaved' });
        return;
      }
      try {
        await rm(profileDir + OLD_SUFFIX, { recursive: true, force: true, maxRetries: 3 }); // left by a crash
        if (isNew) await rm(profileDir, { recursive: true, force: true, maxRetries: 3 }); // a leftover folder
        else if (await exists(profileDir)) await this.move(profileDir, profileDir + OLD_SUFFIX);
        await mkdir(path.dirname(profileDir), { recursive: true });
        await this.move(marker.slot, profileDir);
      } catch (err) {
        console.warn(`Could not move the new session: ${(err as Error).message}`);
        return await this.restore(marker, { phase: 'failed', stashPath: null });
      }
      const adopted: Marker = { ...marker, state: 'adopted' };
      await this.writeMarker(adopted);
      this.log('finish: move the session to the account folder', t0);
      await this.restore(adopted, { phase: 'done', account: marker.account });
      this.log('finish: total (main profile restored)', t0);
    } catch (err) {
      // E.g. the process query failed: keep the marker, the next start offers the restore.
      console.warn(`Sign-in could not finish: ${(err as Error).message}`);
      this.failed(marker);
    } finally {
      this.busy = false;
    }
  }

  /**
   * "I'm signed in" after notFound (1.0.1, guard 4): finishes without the sign-in signal, for a Claude whose key names
   * and cookie name both changed. Same cookie-write wait as the automatic finish; no write = notSaved, nothing moves.
   */
  async finishByHand(): Promise<void> {
    if (!this.marker || this.busy || this.checking || this.notSaved) return;
    this.log('finish: by hand (I\'m signed in)');
    // shortcut: the person clicks only after the ~15 s check, usually after Chromium's cookie commit, so any write
    // since the sign-in window opened counts (a write the session missed opens the account signed out: Sign in again).
    this.cookieBase ??= this.windowCookies;
    await this.finish();
  }

  /** "Wait longer" after notSaved: another ~45 s wait for the cookie write (same starting point). */
  async waitLonger(): Promise<void> {
    if (!this.marker || this.busy || !this.notSaved) return;
    this.notSaved = false;
    await this.finish();
  }

  // ---------- Cancel ----------

  async cancel(): Promise<void> {
    // A start in flight settles first: the launcher never quits between the marker write and the stash.
    await this.starting;
    await this.stop();
  }

  private async stop(): Promise<void> {
    const marker = this.marker;
    // While finishing (or already cancelling) Cancel is ignored: a restore running alongside the finish would put the
    // main profile back into the slot, and the finish would then move it into the account folder.
    if (!marker || this.busy) return;
    this.busy = true;
    try {
      await this.openingAgain;
      if (!(await this.closeDefault())) return this.failed(marker);
      await this.restore(marker, { phase: 'cancelled' });
    } catch (err) {
      console.warn(`Sign-in could not be cancelled: ${(err as Error).message}`);
      this.failed(marker);
    } finally {
      this.busy = false;
    }
  }

  // ---------- Recovery on startup ----------

  /** The marker of an interrupted sign-in, or null. Read before anything else on startup. */
  async pending(): Promise<Marker | null> {
    try {
      return parseMarker(JSON.parse(await readFile(this.deps.markerFile, 'utf8')), this.stashDir);
    } catch {
      return null;
    }
  }

  /**
   * Main profiles in the launcher's folder, with the place each came from (null when its name does not tell). Without a
   * marker nobody else would mention them: Claude does not look there.
   */
  async leftAside(): Promise<{ folder: string; place: string | null }[]> {
    const found = await readdir(this.stashDir, { withFileTypes: true }).catch(async (err: NodeJS.ErrnoException) => {
      if (err.code === 'ENOTDIR' || (err.code === 'ENOENT' && !(await exists(this.stashDir)))) return [];
      throw err;
    });
    const claudeData = path.join(path.dirname(path.dirname(this.deps.markerFile)), 'Claude-Data');
    return found.filter((entry) => !entry.isFile()).map(({ name }) => ({
      folder: path.join(this.stashDir, name),
      place: /^claude_/i.test(name) ? path.join(claudeData, name) : null,
    }));
  }

  /**
   * The flow becomes active only for a Continue whose slot holds the throwaway profile. A restore runs with the flow
   * inactive, and any error ends inactive with the marker kept, so no detection tick can finish alongside or after it.
   */
  async recover(marker: Marker, choice: 'restore' | 'continue'): Promise<void> {
    try {
      // A marker without its stash (the start was interrupted): the slot holds the main profile, so only restore.
      if (choice === 'continue' && marker.state === 'signing-in' && (await this.slotIsThrowaway(marker))) {
        const running = (await this.deps.listDefaultPids()).length > 0;
        this.marker = marker;
        this.baseline = [];
        this.baselineSet = true;
        if (!running) {
          try {
            await this.deps.launchDefault();
          } catch {
            return await this.cancel();
          }
        }
        void this.showSignInWindow(marker);
        this.deps.onStatus({ phase: 'waiting' });
        return;
      }
      if (!(await this.closeDefault())) return this.failed(marker);
      const done: SignInStatus = marker.state === 'adopted'
        ? { phase: 'done', account: marker.account }
        : { phase: 'cancelled' };
      await this.restore(marker, done);
    } catch (err) {
      // E.g. the process query failed: keep the marker, the next start offers the restore.
      console.warn(`Sign-in recovery failed: ${(err as Error).message}`);
      this.failed(marker);
    }
  }

  // ---------- Helpers ----------

  /** With a stashed main profile, the folder in the slot is the throwaway one only while the stash exists. */
  private async slotIsThrowaway(marker: Marker): Promise<boolean> {
    return !marker.stashed || (await exists(marker.stash));
  }

  /** The sessionKey cookie is on disk. The slot is a blank profile here, so a plain text search is enough. */
  private async sessionSaved(slot: string): Promise<boolean> {
    const cookies = await Promise.all(COOKIE_FILES.map((f) =>
      readFile(path.join(slot, f)).catch(() => Buffer.alloc(0))));
    return containsSessionKey(cookies);
  }

  private readConfig(slot: string): Promise<string> {
    return readFile(path.join(slot, 'config.json'), 'utf8').catch(() => '');
  }

  /** A new account key name in config.json (values never read); logs which key it was. */
  private async accountKey(slot: string): Promise<boolean> {
    const key = newAccountKey(this.baseline, await this.readConfig(slot));
    if (key) this.log(`detect: new account key: ${key}`);
    return key !== null;
  }

  /**
   * Waits for the cookie database write: true once Network\Cookies (or its -journal / -wal) has another mtime or size
   * than when the key appeared, or at once when the sessionKey is already on disk (the commit happened before, e.g.
   * "I've signed in" pressed late). false after ~45 s without a write. Stat only while Claude runs.
   */
  private async waitForCookieWrite(slot: string): Promise<boolean> {
    if (await this.sessionSaved(slot)) return true;
    this.cookieBase ??= await cookieDbStats(slot);
    const poll = this.deps.cookiePollMs ?? 500;
    const tries = Math.ceil((this.deps.cookieWaitMs ?? 45_000) / poll);
    for (let i = 0; i < tries; i++) {
      await this.sleep(poll);
      if ((await cookieDbStats(slot)) !== this.cookieBase) return true;
    }
    return false;
  }

  /**
   * Closes the default Claude instance: a close request for ~1 s (gracefulMs; 0 = none), then a force-end of the
   * default-profile processes only, ~10 s in all (closeTimeoutMs). stopOnNew: a default-profile process that was not
   * in `pids` (the person opened Claude again) stops it at once with 'reopened', and is never ended.
   * Returns how it closed, or false if it is still running.
   */
  private async closeDefault(opts: { pids?: number[]; gracefulMs?: number; stopOnNew?: boolean } = {}): Promise<CloseResult> {
    const pids = opts.pids ?? (await this.deps.listDefaultPids());
    if (pids.length === 0) return 'not running';
    const reopened = (now: number[]): boolean => opts.stopOnNew === true && now.some((pid) => !pids.includes(pid));
    const gracefulMs = opts.gracefulMs ?? this.deps.gracefulMs ?? 1000;
    if (gracefulMs > 0) {
      await this.deps.closeGracefully(pids);
      const exitPoll = this.deps.exitPollMs ?? 250;
      const tries = Math.ceil(gracefulMs / exitPoll);
      for (let i = 0; i < tries && pids.some((pid) => this.deps.isAlive(pid)); i++) await this.sleep(exitPoll);
    }
    // The process list is the authority (e.g. a new instance started meanwhile).
    const forceTries = Math.ceil(Math.max(0, (this.deps.closeTimeoutMs ?? 10_000) - gracefulMs) / this.pollMs);
    let killed = false;
    for (let i = 0; i <= forceTries; i++) {
      const left = await this.deps.listDefaultPids();
      if (reopened(left)) return 'reopened';
      if (left.length === 0) return killed ? 'forced' : 'graceful';
      if (killed) {
        await this.sleep(this.pollMs);
      } else {
        await this.deps.kill(left);
        killed = true;
      }
    }
    return false;
  }

  /**
   * Step 7: puts the main profile back. The stash is only renamed, never deleted. What sits in the default
   * location is the throwaway fresh profile only when a stash exists, or when there was no main profile at all.
   */
  private async restore(marker: Marker, outcome: SignInStatus): Promise<void> {
    try {
      await this.settleOldFolder(marker);
      if (await exists(marker.stash)) {
        await rm(marker.slot, { recursive: true, force: true, maxRetries: 5 });
        await this.move(marker.stash, marker.slot, false);
      } else if (!marker.stashed) {
        await rm(marker.slot, { recursive: true, force: true, maxRetries: 5 });
      }
      // else: the stash never happened (crash right after the marker): the folder there is the original.
    } catch (err) {
      console.warn(`Could not restore the main profile: ${(err as Error).message}`);
      return this.failed(marker);
    }
    await rm(this.deps.markerFile, { force: true });
    this.marker = null;
    this.notSaved = false;
    this.cookieBase = null;
    this.windowCookies = null;
    this.baseline = [];
    if (marker.mainWasRunning) await this.deps.launchDefault().catch(() => undefined);
    this.deps.onStatus(outcome);
  }

  /**
   * The card's folder set aside by the finish: deleted once its new session is in place (adopted), else put back
   * (a failed or stopped finish). An error here only warns: the folder stays aside, never deleted.
   */
  private async settleOldFolder(marker: Marker): Promise<void> {
    const dir = marker.account.profileDir;
    const old = dir + OLD_SUFFIX;
    try {
      if (!(await exists(old))) return;
      if (marker.state === 'adopted' && (await exists(dir))) await rm(old, { recursive: true, force: true, maxRetries: 5 });
      else if (!(await exists(dir))) await this.move(old, dir);
    } catch (err) {
      console.warn(`Could not settle the card's previous folder: ${(err as Error).message}`);
    }
  }

  /** The marker stays, so the next start offers the restore again. */
  private failed(marker: Marker): void {
    this.marker = null;
    this.notSaved = false;
    this.cookieBase = null;
    this.windowCookies = null;
    this.baseline = [];
    this.deps.onStatus({ phase: 'failed', stashPath: marker.stashed ? marker.stash : null });
  }

  private now(): number {
    return (this.deps.now ?? Date.now)();
  }

  private step(step: StartStep): void {
    this.deps.onStatus({ phase: 'starting', step });
  }

  /** One timing line: what happened and how long since `since`. */
  private log(what: string, since?: number): void {
    this.deps.log?.(since === undefined ? what : `${what}: ${this.now() - since} ms`);
  }

  private async writeMarker(marker: Marker): Promise<void> {
    await mkdir(path.dirname(this.deps.markerFile), { recursive: true });
    const tmp = `${this.deps.markerFile}.tmp`;
    const file = await open(tmp, 'w');
    try {
      await file.writeFile(`${JSON.stringify(marker, null, 2)}\n`, 'utf8');
      await file.sync(); // on the disk before the main profile moves: after a power cut it is the only record
    } finally {
      await file.close();
    }
    await rename(tmp, this.deps.markerFile);
  }

  /**
   * Rename with retries (file locks linger a few seconds after a kill); copy + delete across volumes, except for the
   * main profile (`copy` false), which is never copied.
   */
  private async move(from: string, to: string, copy = true): Promise<void> {
    if (await exists(to)) throw new Error(`Destination already exists: ${to}`);
    const tries = Math.ceil(15_000 / this.pollMs);
    for (let i = 0; ; i++) {
      try {
        await rename(from, to);
        return;
      } catch (err) {
        const code = (err as NodeJS.ErrnoException).code;
        if (code === 'EXDEV' && copy) {
          await cp(from, to, { recursive: true, errorOnExist: true, force: false });
          await rm(from, { recursive: true, force: true, maxRetries: 5 });
          return;
        }
        if (!['EPERM', 'EBUSY', 'EACCES'].includes(code ?? '') || i >= tries) throw err;
        await this.sleep(this.pollMs);
      }
    }
  }
}

/** mtime and size of each cookie database file ("-" when missing), as one comparable string. */
async function cookieDbStats(slot: string): Promise<string> {
  const stats = await Promise.all(COOKIE_DB.map((f) => stat(path.join(slot, f)).then((s) => `${s.mtimeMs}:${s.size}`, () => '-')));
  return stats.join('|');
}
