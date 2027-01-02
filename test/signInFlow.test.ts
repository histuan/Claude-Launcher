// Sign-in flow on real temporary folders (runs on Linux and in the windows-latest job). Processes are faked.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readdirSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, rename, rm, symlink, unlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
import type { SignInStatus } from '../src/core/api.js';
import { STASH_SUFFIX, type MarkerAccount } from '../src/core/signIn.js';
import { SignInFlow, type SignInDeps } from '../src/main/signInFlow.js';

interface World {
  slot: string;
  stash: string;
  markerFile: string;
  target: string;
  account: MarkerAccount;
  pids: number[];
  /** Processes running from inside the default profile folder (e.g. Claude Code CLI). */
  insidePids: number[];
  launches: number;
  statuses: SignInStatus[];
  /** Calls in order: 'graceful:11', 'kill:22', … */
  calls: string[];
  /** Processes of other accounts (own --user-data-dir): alive, never listed as default ones. */
  otherPids: number[];
  logs: string[];
  deps: SignInDeps;
}

async function world(t: { after: (fn: () => Promise<void>) => void }, opts: { killWorks?: boolean; mainRunning?: boolean;
  noDefaultProfile?: boolean; isNew?: boolean; minFreeBytes?: number; gracefulWorks?: boolean } = {}): Promise<World> {
  const root = await mkdtemp(path.join(tmpdir(), 'launcher-signin-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const userProfile = path.join(root, 'User');
  // Real layout on Claude 3.6556.2.0: %LOCALAPPDATA%\Claude-Data\claude_<id>, cookie in Network\Cookies.
  const slot = path.join(root, 'Local', 'Claude-Data', 'claude_x');
  if (!opts.noDefaultProfile) {
    await mkdir(path.join(slot, 'Network'), { recursive: true });
    await writeFile(path.join(slot, 'main.txt'), 'MAIN');
    await writeFile(path.join(slot, 'Network', 'Cookies'), 'main sessionKey');
  } else {
    await mkdir(path.dirname(slot), { recursive: true });
  }
  const target = path.join(userProfile, 'ClaudeProfiles', 'work');
  const w: World = {
    slot,
    stash: path.join(root, 'Local', 'ClaudeLauncher', 'main-profile', 'claude_x'),
    markerFile: path.join(root, 'Local', 'ClaudeLauncher', 'login-pending.json'),
    target,
    account: { id: 'work', label: 'Work', profileDir: target, isNew: opts.isNew ?? true },
    pids: opts.mainRunning === false ? [] : [11],
    insidePids: [],
    launches: 0,
    statuses: [],
    calls: [],
    otherPids: [44],
    logs: [],
    deps: undefined as unknown as SignInDeps,
  };
  w.deps = {
    userProfile,
    markerFile: w.markerFile,
    listDefaultPids: async () => [...w.pids],
    // By default Claude only closes its window on a close request (what it does when its window is closed).
    closeGracefully: async (pids) => {
      w.calls.push(`graceful:${pids.join(',')}`);
      if (opts.gracefulWorks) w.pids = [];
    },
    kill: async (pids) => {
      w.calls.push(`kill:${pids.join(',')}`);
      if (opts.killWorks !== false) w.pids = [];
    },
    isAlive: (pid) => w.pids.includes(pid) || w.otherPids.includes(pid),
    listPidsInside: async (dir) => { assert.equal(dir, w.slot); return [...w.insidePids]; },
    launchDefault: async () => { w.launches++; w.pids = [22]; },
    freeBytes: async () => 10 ** 12,
    minFreeBytes: opts.minFreeBytes ?? 0,
    sleep: async () => undefined,
    checkMs: 0,
    onStatus: (s) => w.statuses.push(s),
    log: (line) => w.logs.push(line),
  };
  return w;
}

const last = (w: World) => w.statuses.at(-1);
const read = (file: string) => readFile(file, 'utf8');

const cookieFile = (w: World) => path.join(w.slot, 'Network', 'Cookies');
const writeKeys = (w: World) =>
  writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en', 'oauth:tokenCacheV2': 'encrypted' }));

/** What the fresh Claude does while the person signs in; the next detection tick sees the oauth keys. */
async function signInInClaude(w: World, flow: SignInFlow, withCookie = true): Promise<void> {
  await mkdir(path.join(w.slot, 'Network'), { recursive: true });
  await writeFile(cookieFile(w), 'startup');
  await writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en' }));
  await flow.poll(); // blank profile: no oauth keys yet, nothing happens
  assert.equal(last(w)?.phase, 'waiting');
  if (withCookie) await writeFile(cookieFile(w), 'startup claude.ai sessionKey new');
  await writeKeys(w);
  await flow.poll(); // keys → settle → force-end the sign-in Claude → move
}

test('(0.5.0) main Claude running hidden (window closed, no tray icon): not reopened after the sign-in', async (t) => {
  const w = await world(t);
  w.deps.listDefaultWindows = async () => ({ pids: [...w.pids], visible: false });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  assert.equal(w.pids.includes(11), false, 'still closed for the sign-in');
  await signInInClaude(w, flow);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.equal(w.launches, 1, 'only the sign-in Claude was opened');
  assert.ok(w.logs.some((l) => l.includes('start: main Claude: running hidden')));
});

test('(0.5.0) main Claude with a visible window: reopened after the sign-in and after a cancel', async (t) => {
  for (const cancel of [false, true]) {
    const w = await world(t);
    w.deps.listDefaultWindows = async () => ({ pids: [...w.pids], visible: true });
    const flow = new SignInFlow(w.deps);
    assert.equal(await flow.start(w.slot, w.account), null);
    if (cancel) await flow.cancel();
    else await signInInClaude(w, flow);
    assert.equal(w.launches, 2, cancel ? 'reopened after Cancel' : 'reopened after the sign-in');
  }
});

test('success: session moved to the account folder, main profile restored, main Claude reopened', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  assert.equal(w.pids.includes(11), false, 'the default Claude was closed');
  assert.equal(existsSync(w.markerFile), true);
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.slot), false, 'stashed by rename');
  assert.equal(w.launches, 1, 'fresh default Claude opened');

  await signInInClaude(w, flow);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey new/);
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(path.join(w.slot, 'config.json')), false);
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
  assert.equal(w.launches, 2, 'main Claude reopened because it was running before');
  assert.equal(flow.active, false);
});

test('success on an existing card replaces its never-signed-in folder; main not reopened if it was closed', async (t) => {
  const w = await world(t, { isNew: false, mainRunning: false });
  await mkdir(w.target, { recursive: true });
  await writeFile(path.join(w.target, 'old.txt'), 'welcome screen');
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await signInInClaude(w, flow);
  assert.equal(last(w)?.phase, 'done');
  assert.equal(existsSync(path.join(w.target, 'old.txt')), false);
  assert.equal(existsSync(path.join(w.target, 'config.json')), true);
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(w.launches, 1);
});

test('no default profile before: nothing to stash, nothing left in its place', async (t) => {
  const w = await world(t, { noDefaultProfile: true });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await signInInClaude(w, flow);
  assert.equal(last(w)?.phase, 'done');
  assert.equal(existsSync(w.slot), false);
  assert.equal(existsSync(path.join(w.target, 'config.json')), true);
});

test('cancel: fresh profile deleted, stash renamed back, no new folder', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await mkdir(w.slot, { recursive: true });
  await writeFile(path.join(w.slot, 'fresh.txt'), 'x');
  await flow.cancel();
  assert.deepEqual(last(w), { phase: 'cancelled' });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(path.join(w.slot, 'fresh.txt')), false);
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
  assert.equal(existsSync(w.target), false);
  assert.equal(w.launches, 2);
});

/**
 * Fake clock for the "I've signed in" countdown. Call the returned function after start() (which also waits): it
 * resets the clock to 0 and from then on `onTick` runs on every pause (e.g. the person signs in meanwhile).
 */
function clockFor(w: World, onTick: (t: number) => Promise<void> | void = () => undefined): () => void {
  let t = 0;
  let armed = false;
  w.deps.now = () => t;
  w.deps.sleep = async (ms) => { t += ms; if (armed) await onTick(t); };
  w.deps.checkMs = 15_000;
  return () => { t = 0; armed = true; };
}

/** What the blank sign-in Claude creates when it starts. */
const blankClaude = (w: World) => mkdir(path.join(w.slot, 'Network'), { recursive: true });

const checking = (w: World) => w.statuses.flatMap((s) => (s.phase === 'checking' ? [s.secondsLeft] : []));

test('"I\'ve signed in" with the session already saved: continues at once, no countdown', async (t) => {
  const w = await world(t);
  clockFor(w);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  await writeFile(cookieFile(w), 'claude.ai sessionKey'); // the detection tick has not run yet
  await flow.confirm();
  assert.deepEqual(checking(w), []);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey/);
});

test('"I\'ve signed in" without a sign-in: countdown, then notFound; read-only, nothing moved', async (t) => {
  const w = await world(t);
  clockFor(w);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  await writeFile(path.join(w.slot, 'fresh.txt'), 'blank Claude');
  await flow.confirm();
  assert.deepEqual(checking(w), [15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1]);
  assert.deepEqual(last(w), { phase: 'notFound' });
  assert.equal(flow.active, true, 'the sign-in stays open');
  assert.equal(await read(path.join(w.slot, 'fresh.txt')), 'blank Claude', 'the sign-in Claude profile is untouched');
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN', 'the main profile is still set aside');
  assert.equal(existsSync(w.markerFile), true);
  assert.equal(existsSync(w.target), false);
  assert.deepEqual(w.pids, [22], 'the sign-in Claude was not closed');
  assert.equal(w.launches, 1);

  // Pressing it again after signing in works.
  await writeFile(path.join(w.slot, 'Network', 'Cookies'), 'claude.ai sessionKey');
  await flow.confirm();
  assert.equal(last(w)?.phase, 'done');
});

test('"I\'ve signed in": the session saved during the countdown finishes the sign-in', async (t) => {
  const w = await world(t);
  const startClock = clockFor(w, async (now) => {
    if (now === 4000) await writeFile(path.join(w.slot, 'Network', 'Cookies'), 'claude.ai sessionKey');
  });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  startClock();
  await blankClaude(w);
  await flow.confirm();
  assert.deepEqual(checking(w), [15, 14, 13, 12]);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
});

test('"I\'ve signed in": Cancel during the countdown cancels; no notFound afterwards', async (t) => {
  const w = await world(t);
  const startClock = clockFor(w, (now) => { if (now === 2000) cancelling = flow.cancel(); });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  startClock();
  await blankClaude(w);
  let cancelling: Promise<void> | null = null;
  await flow.confirm();
  await cancelling;
  assert.deepEqual(last(w), { phase: 'cancelled' });
  assert.equal(w.statuses.some((s) => s.phase === 'notFound'), false);
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.markerFile), false);
});

test('Cancel while the sign-in is finishing is ignored: the main profile is never moved to the account', async (t) => {
  const w = await world(t);
  // Real (short) waits, as on a slow disk; Claude commits its cookie database on the 3rd poll after the keys.
  let polls = -1;
  w.deps.sleep = async (ms) => {
    if (ms === 500 && polls >= 0 && ++polls === 3) await writeFile(cookieFile(w), 'claude.ai sessionKey committed');
    await new Promise((r) => setTimeout(r, 2));
  };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  // The finish pauses in its force-end of the sign-in Claude.
  let release: (() => void) | null = null;
  w.deps.kill = () => new Promise<void>((r) => { release = () => { w.pids = []; r(); }; });
  await blankClaude(w);
  await writeKeys(w);
  polls = 0;
  const finishing = flow.poll();
  // Wait until the finish really is in its force-end (after the quiet wait), not just showing "saving".
  for (let i = 0; i < 2000 && !release; i++) await new Promise((r) => setTimeout(r, 5));
  assert.ok(release, 'the finish reached the force-end');
  assert.equal(last(w)?.phase, 'saving');
  await flow.cancel(); // e.g. a stale "checking" status re-enabled the Cancel button
  (release as () => void)();
  await finishing;
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN', 'the main profile is back in place');
  assert.equal(existsSync(path.join(w.target, 'main.txt')), false, 'the main profile was not moved to the account');
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.equal(w.statuses.some((s) => s.phase === 'cancelled'), false);
});

test('"I\'ve signed in" never shows the countdown again once the sign-in is finishing', async (t) => {
  const w = await world(t);
  clockFor(w);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  // The automatic detection fires while "I've signed in" is reading: a large cookie file (no sessionKey) keeps that
  // read slow, while the detection tick only reads the small config.json.
  await writeFile(cookieFile(w), Buffer.alloc(32 * 1024 ** 2, 'x'));
  const confirming = flow.confirm();
  await writeKeys(w);
  const polling = flow.poll(); // runs while confirm awaits its reads
  await Promise.all([confirming, polling]);
  const saving = w.statuses.findIndex((s) => s.phase === 'saving');
  assert.notEqual(saving, -1);
  assert.equal(w.statuses.slice(saving).some((s) => s.phase === 'checking'), false, 'no countdown after saving');
});

test('abort: a default Claude that does not close → nothing is touched', async (t) => {
  const w = await world(t, { killWorks: false });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), 'defaultRunning');
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
  assert.equal(w.launches, 0);
});

test('abort: a program running from inside the profile folder (Claude Code CLI) → nothing moved', async (t) => {
  const w = await world(t);
  w.insidePids = [33];
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'profileInUse');
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
  assert.equal(w.launches, 1, 'the main Claude it closed is opened again');
});

test('abort: not enough disk space → main Claude is not even closed', async (t) => {
  const w = await world(t, { minFreeBytes: 10 ** 15 });
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'disk');
  assert.deepEqual(w.pids, [11]);
  assert.equal(existsSync(w.markerFile), false);
});

test('abort: a slot that is not a Claude profile folder is refused before anything happens', async (t) => {
  const w = await world(t);
  const odd = path.join(path.dirname(path.dirname(w.slot)), 'Other');
  await assert.rejects(new SignInFlow(w.deps).start(odd, w.account), /not a Claude profile folder/);
  assert.deepEqual(w.calls, []);
  assert.deepEqual(w.pids, [11], 'main Claude not closed');
});

test('abort: the marker cannot be written → nothing stashed, the main Claude is opened again', async (t) => {
  const w = await world(t);
  await mkdir(path.dirname(path.dirname(w.markerFile)), { recursive: true });
  await writeFile(path.dirname(w.markerFile), 'a file where the ClaudeLauncher folder should be');
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'folder');
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.stash), false);
  assert.equal(w.launches, 1, 'the main Claude that was closed is opened again');
});

test('abort: an existing stash is never overwritten', async (t) => {
  for (const place of ['here', 'another main profile', '1.0.5']) {
    const w = await world(t);
    const stash = place === 'here' ? w.stash : place === '1.0.5' ? w.slot + STASH_SUFFIX : path.join(path.dirname(w.stash), 'Claude');
    await mkdir(stash, { recursive: true });
    await writeFile(path.join(stash, 'older-main.txt'), 'OLD');
    assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'pending', place);
    assert.equal(await read(path.join(stash, 'older-main.txt')), 'OLD');
    assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
    assert.deepEqual(w.pids, [11]);
  }
});

test('crash while signing in: marker found on startup → restore puts the main profile back', async (t) => {
  const w = await world(t);
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  await mkdir(w.slot, { recursive: true });
  await writeFile(path.join(w.slot, 'fresh.txt'), 'x');
  // The launcher "crashed": a new instance starts and finds the marker before anything else.
  const flow = new SignInFlow(w.deps);
  const marker = await flow.pending();
  assert.equal(marker?.state, 'signing-in');
  assert.equal(marker?.account.id, 'work');
  await flow.recover(marker!, 'restore');
  assert.deepEqual(last(w), { phase: 'cancelled' });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(path.join(w.slot, 'fresh.txt')), false);
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
  assert.equal(await flow.pending(), null);
});

test('crash while signing in: "continue sign-in" resumes detection and finishes', async (t) => {
  const w = await world(t);
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  w.pids = []; // the fresh Claude died with the launcher
  const flow = new SignInFlow(w.deps);
  await flow.recover((await flow.pending())!, 'continue');
  assert.equal(w.launches, 2, 'fresh Claude opened again');
  assert.equal(last(w)?.phase, 'waiting');
  await signInInClaude(w, flow);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
});

test('crash after the session moved: startup finishes the restore and reports the account', async (t) => {
  const w = await world(t);
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  await mkdir(path.join(w.slot, 'Network'), { recursive: true });
  await writeFile(path.join(w.slot, 'Network', 'Cookies'), 'sessionKey');
  await mkdir(path.dirname(w.target), { recursive: true });
  await rename(w.slot, w.target);
  const m = JSON.parse(await read(w.markerFile));
  await writeFile(w.markerFile, JSON.stringify({ ...m, state: 'adopted' }));

  const flow = new SignInFlow(w.deps);
  await flow.recover((await flow.pending())!, 'restore');
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(path.join(w.target, 'Network', 'Cookies')), true);
  assert.equal(existsSync(w.markerFile), false);
});

test('crash right after writing the marker, before the stash: the main profile is left alone', async (t) => {
  const w = await world(t);
  await mkdir(path.dirname(w.markerFile), { recursive: true });
  await writeFile(w.markerFile, JSON.stringify({
    version: 1, state: 'signing-in', slot: w.slot, stash: w.stash, stashed: true, mainWasRunning: false,
    account: w.account, startedAt: 1,
  }));
  const flow = new SignInFlow(w.deps);
  await flow.recover((await flow.pending())!, 'restore');
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN', 'never deleted: it is the original');
  assert.equal(existsSync(w.markerFile), false);
});

test('target outside ClaudeProfiles is refused before anything happens', async (t) => {
  const w = await world(t);
  const bad = { ...w.account, profileDir: path.join(path.dirname(w.deps.userProfile), 'Documents') };
  await assert.rejects(new SignInFlow(w.deps).start(w.slot, bad));
  assert.deepEqual(w.pids, [11]);
  assert.equal(existsSync(w.markerFile), false);
});

test('process query fails while cancelling: marker and stash are kept, the exact stash path is reported', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  w.deps.listDefaultPids = async () => { throw new Error('powershell timeout'); };
  await flow.cancel();
  assert.deepEqual(last(w), { phase: 'failed', stashPath: w.stash });
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.markerFile), true, 'the next start offers the restore');
  assert.equal(flow.active, false);
});

// ---------- 1.0.2: nothing moves unless the slot holds the throwaway profile ----------

/** The launcher quit right after the marker write, before the stash: the slot still holds the main profile. */
async function markerWithoutStash(w: World): Promise<void> {
  await mkdir(path.dirname(w.markerFile), { recursive: true });
  await writeFile(w.markerFile, JSON.stringify({
    version: 1, state: 'signing-in', slot: w.slot, stash: w.stash, stashed: true, mainWasRunning: false,
    account: w.account, startedAt: 1,
  }));
}

const mainProfileUntouched = async (w: World): Promise<void> => {
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN', 'the main profile is still in its place');
  assert.equal(existsSync(w.target), false, 'nothing went into the account folder');
};

test('(1.0.2) Continue after an interrupted start (marker, no stash) only restores: the main profile never moves', async (t) => {
  const w = await world(t, { mainRunning: false });
  await markerWithoutStash(w);
  const flow = new SignInFlow(w.deps);
  await flow.recover((await flow.pending())!, 'continue');
  await writeKeys(w); // the main profile's own account keys
  await flow.poll();
  await mainProfileUntouched(w);
  assert.equal(w.launches, 0, 'Claude is not opened on the main profile as if it were a sign-in');
  assert.deepEqual(last(w), { phase: 'cancelled' });
  assert.equal(flow.active, false);
  assert.equal(existsSync(w.markerFile), false);
});

test('(1.0.2) the main profile is back in the slot during a sign-in (no stash): the finish moves nothing', async (t) => {
  const w = await world(t, { mainRunning: false });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await rename(w.stash, w.slot); // something else put it back
  await writeKeys(w);
  await flow.poll();
  await mainProfileUntouched(w);
  assert.deepEqual(w.calls, [], 'the Claude running on the main profile is not ended');
  assert.deepEqual(last(w), { phase: 'failed', stashPath: null });
  assert.equal(flow.active, false);
  assert.equal(existsSync(w.markerFile), false);
});

test('(1.0.2) process query fails during the startup recovery: flow not active, marker kept, no later tick moves a folder', async (t) => {
  for (const choice of ['restore', 'continue'] as const) {
    const w = await world(t);
    await markerWithoutStash(w);
    const flow = new SignInFlow(w.deps);
    const marker = (await flow.pending())!;
    w.deps.listDefaultPids = async () => { throw new Error('powershell timeout'); };
    await flow.recover(marker, choice);
    assert.equal(flow.active, false, choice);
    assert.deepEqual(last(w), { phase: 'failed', stashPath: w.stash });
    w.deps.listDefaultPids = async () => [...w.pids]; // the query works again
    await writeKeys(w);
    await flow.poll();
    await mainProfileUntouched(w);
    assert.equal(existsSync(w.markerFile), true, 'the next start offers the restore');
  }
});

test('(1.0.2) Cancel (the window closing) during the start waits for it, then puts the main profile back', async (t) => {
  const w = await world(t);
  let release!: () => void;
  const gate = new Promise<void>((r) => { release = r; });
  w.deps.listPidsInside = async () => { await gate; return []; };
  const flow = new SignInFlow(w.deps);
  const started = flow.start(w.slot, w.account);
  assert.equal(flow.active, true, 'active from the first step, so the window close is held');
  let cancelled = false;
  const cancel = flow.cancel().then(() => { cancelled = true; });
  await new Promise((r) => setImmediate(r));
  assert.equal(cancelled, false, 'not while the start is between the marker and the stash');
  release();
  assert.equal(await started, null);
  await cancel;
  assert.deepEqual(last(w), { phase: 'cancelled' });
  await mainProfileUntouched(w);
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
});

// ---------- 0.4.3 (a): live steps and the graceful close of the main Claude ----------

const phases = (w: World) => w.statuses.map((s) => (s.phase === 'starting' ? `starting:${s.step}` : s.phase));

test('start: steps in order (closing → preparing → opening), then waiting', async (t) => {
  const w = await world(t);
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  assert.deepEqual(phases(w), ['starting:closing', 'starting:preparing', 'starting:opening', 'waiting']);
});

test('start: a main Claude that exits on the close request is never force-ended', async (t) => {
  const w = await world(t, { gracefulWorks: true });
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  assert.deepEqual(w.calls, ['graceful:11']);
});

test('start: still running ~1 s after the close request → force-ends only the default-profile processes', async (t) => {
  const w = await world(t);
  const sleeps: number[] = [];
  w.deps.sleep = async (ms) => { sleeps.push(ms); };
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  assert.deepEqual(w.calls, ['graceful:11', 'kill:11'], 'the extra account (pid 44) is never touched');
  assert.equal(sleeps.filter((ms) => ms === 250).length, 4, 'exit polled every 250 ms for 1 s');
  assert.equal(w.otherPids.includes(44), true);
});

test('start: Claude opened again while closing → stops at once with reopened; nothing stashed, the new one kept', async (t) => {
  const w = await world(t);
  const sleeps: number[] = [];
  w.deps.sleep = async (ms) => { sleeps.push(ms); };
  // The force-end works, but the person reopens Claude right away: a new default-profile process (99).
  w.deps.kill = async (pids) => { w.calls.push(`kill:${pids.join(',')}`); w.pids = [99]; };
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'reopened');
  assert.deepEqual(w.calls, ['graceful:11', 'kill:11'], 'the reopened Claude (99) is never ended');
  assert.deepEqual(w.pids, [99]);
  assert.equal(sleeps.filter((ms) => ms === 500).length, 0, 'no waiting once it is seen');
  assert.deepEqual(phases(w), ['starting:closing']);
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.markerFile), false);
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(w.launches, 0);
});

test('start: Claude opened again during the close request → reopened, nothing force-ended', async (t) => {
  const w = await world(t);
  w.deps.closeGracefully = async (pids) => { w.calls.push(`graceful:${pids.join(',')}`); w.pids = [99]; };
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'reopened');
  assert.deepEqual(w.calls, ['graceful:11']);
  assert.equal(existsSync(w.stash), false);
});

test('start: failed close → stops within ~10 s, no steps after "closing", nothing moved', async (t) => {
  const w = await world(t, { killWorks: false });
  let waited = 0;
  w.deps.sleep = async (ms) => { waited += ms; };
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'defaultRunning');
  assert.ok(waited <= 10_000, `waited ${waited} ms`);
  assert.deepEqual(phases(w), ['starting:closing']);
  assert.equal(existsSync(w.stash), false);
});

test('timings are logged per step, without config values', async (t) => {
  const w = await world(t, { gracefulWorks: true });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await signInInClaude(w, flow);
  for (const step of ['start: close main Claude: graceful', 'start: prepare a clean profile', 'start: open the sign-in window',
    'start: total', 'finish: close the sign-in Claude: forced', 'finish: total']) {
    assert.ok(w.logs.some((l) => l.startsWith(step)), `missing "${step}"`);
  }
  assert.equal(w.logs.some((l) => /encrypted|sessionKey new/.test(l)), false);
});

// ---------- 0.4.3 (b): oauth keys in config.json as the fast signal ----------

// ---------- 0.4.4: wait for Chromium's cookie database write before the force-end ----------

/**
 * After the keys: Claude commits its cookie database (Network\\<file>) on the `commitAt`-th poll of 500 ms
 * (Infinity = never). Returns the world, the flow and the sleeps made after the keys.
 */
async function finishWithCommit(t: Parameters<typeof world>[0], commitAt: number, file = 'Cookies') {
  const w = await world(t);
  let sleeps: number[] = [];
  let polls = -1;
  w.deps.sleep = async (ms) => {
    sleeps.push(ms);
    if (ms === 500 && polls >= 0 && ++polls === commitAt) {
      await writeFile(path.join(w.slot, 'Network', file), 'claude.ai sessionKey committed');
    }
  };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  w.calls = [];
  await blankClaude(w);
  await writeFile(cookieFile(w), 'startup'); // the blank profile's database, no session yet
  await writeKeys(w);
  sleeps = [];
  polls = 0;
  await flow.poll();
  return { w, flow, sleeps: () => sleeps, polls: () => sleeps.filter((ms) => ms === 500).length };
}

test('finish: waits for the Network\\Cookies write after the keys, then ~1 s, then force-ends', async (t) => {
  const { w, sleeps, polls } = await finishWithCommit(t, 3);
  assert.equal(polls(), 3);
  assert.equal(sleeps()[3], 1000, '~1 s after the write');
  assert.deepEqual(w.calls, ['kill:22'], 'force-end only after the write, no close request');
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey committed/);
  assert.ok(w.logs.some((l) => /^finish: wait for the cookie write: written: \d+ ms$/.test(l)), w.logs.join('\n'));
  assert.equal(w.logs.some((l) => /committed|encrypted/.test(l)), false, 'never file contents');
});

test('finish: a -journal or -wal write counts as the cookie write', async (t) => {
  for (const file of ['Cookies-journal', 'Cookies-wal']) {
    const { w, polls } = await finishWithCommit(t, 2, file);
    assert.equal(polls(), 2, file);
    assert.deepEqual(last(w), { phase: 'done', account: w.account }, file);
  }
});

test('finish: the sessionKey already on disk ("I\'ve signed in" after the commit) → no wait', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await signInInClaude(w, flow); // cookie with sessionKey written before the keys
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
});

test('finish: no cookie write within ~45 s → "not saved yet": nothing moved, Claude left running', async (t) => {
  const { w, flow, polls } = await finishWithCommit(t, Infinity);
  assert.equal(polls(), 90, 'capped at 45 s');
  assert.deepEqual(last(w), { phase: 'notSaved' });
  assert.deepEqual(w.calls, [], 'not force-ended');
  assert.equal(flow.active, true);
  assert.equal(existsSync(w.target), false, 'nothing moved');
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN', 'main profile still stashed');
  assert.ok(w.logs.some((l) => /^finish: wait for the cookie write: cap: \d+ ms$/.test(l)));
  await flow.poll(); // the detection tick keeps running: it must not start another wait on its own
  await flow.confirm();
  assert.deepEqual(last(w), { phase: 'notSaved' });
});

test('"not saved yet" → Wait longer: another ~45 s wait; the write then finishes the sign-in', async (t) => {
  const { w, flow, polls } = await finishWithCommit(t, 120); // the write comes 30 polls into the second wait
  assert.deepEqual(last(w), { phase: 'notSaved' });
  await flow.waitLonger();
  assert.equal(polls(), 120);
  assert.deepEqual(w.calls, ['kill:22']);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
});

test('"not saved yet" → Cancel: the main profile is restored as today', async (t) => {
  const { w, flow } = await finishWithCommit(t, Infinity);
  await flow.cancel();
  assert.deepEqual(last(w), { phase: 'cancelled' });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.equal(existsSync(w.stash), false);
  assert.equal(existsSync(w.target), false);
  assert.equal(flow.active, false);
});

test('keys never present → the detection never closes or moves anything', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  w.calls = [];
  await blankClaude(w);
  await writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en' }));
  for (let i = 0; i < 10; i++) await flow.poll();
  assert.deepEqual(w.calls, []);
  assert.equal(last(w)?.phase, 'waiting');
  assert.equal(flow.active, true);
  assert.equal(existsSync(w.target), false);
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN');
});

// ---------- 0.4.5: version-tolerant sign-in signal (Claude 3.x and 4.x key layouts) ----------

const LAYOUTS = {
  // Claude 3.6556: the oauth token cache keys.
  '3.x': { locale: 'en', 'oauth:tokenCache': 'secret-value', 'oauth:tokenCacheV2': 'secret-value' },
  // Claude 4.4212: no oauth: key any more; lastKnownAccountUuid (and windowSizeWasSignedIn, not a signal by itself).
  '4.x': { locale: 'en', windowSizeWasSignedIn: true, lastKnownAccountUuid: 'secret-value' },
} as const;
const TRIGGER = { '3.x': 'oauth:tokenCache', '4.x': 'lastKnownAccountUuid' } as const;

/** Started sign-in whose blank Claude commits its cookie database on the first 500 ms poll after the keys. */
async function startedWithCommit(t: Parameters<typeof world>[0]) {
  const w = await world(t);
  let armed = false;
  w.deps.sleep = async (ms) => {
    if (armed && ms === 500) await writeFile(cookieFile(w), 'claude.ai sessionKey committed');
  };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  await writeFile(cookieFile(w), 'startup');
  await writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en', windowSizeWasSignedIn: false }));
  return { w, flow, arm: () => { armed = true; } };
}

test('detection: a new account key finishes the sign-in with both key layouts; the key name is logged', async (t) => {
  for (const layout of ['3.x', '4.x'] as const) {
    const { w, flow, arm } = await startedWithCommit(t);
    await flow.poll();
    assert.equal(last(w)?.phase, 'waiting', `${layout}: no account key yet`);
    arm();
    await writeFile(path.join(w.slot, 'config.json'), JSON.stringify(LAYOUTS[layout]));
    await flow.poll();
    assert.deepEqual(last(w), { phase: 'done', account: w.account }, layout);
    assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey committed/, layout);
    assert.ok(w.logs.includes(`detect: new account key: ${TRIGGER[layout]}`), `${layout}\n${w.logs.join('\n')}`);
    assert.equal(w.logs.some((l) => l.includes('secret-value')), false, `${layout}: never a value`);
  }
});

test('"I\'ve signed in": a new account key finishes it with both key layouts (no sessionKey on disk yet)', async (t) => {
  for (const layout of ['3.x', '4.x'] as const) {
    const { w, flow, arm } = await startedWithCommit(t);
    arm();
    await writeFile(path.join(w.slot, 'config.json'), JSON.stringify(LAYOUTS[layout]));
    await flow.confirm();
    assert.deepEqual(checking(w), [], `${layout}: no countdown`);
    assert.deepEqual(last(w), { phase: 'done', account: w.account }, layout);
    assert.ok(w.logs.includes(`detect: new account key: ${TRIGGER[layout]}`), layout);
  }
});

test('detection: account keys already there when the sign-in window opened are not a sign-in', async (t) => {
  const w = await world(t);
  w.deps.launchDefault = async () => {
    w.launches++;
    w.pids = [22];
    await blankClaude(w);
    await writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en', lastKnownAccountUuid: null }));
  };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  w.calls = [];
  for (let i = 0; i < 3; i++) await flow.poll();
  await flow.confirm(); // checkMs 0: one read, then notFound
  assert.deepEqual(w.calls, [], 'nothing closed');
  assert.deepEqual(last(w), { phase: 'notFound' });
  assert.equal(existsSync(w.target), false);
  // A key that was not in the starting set is the sign-in.
  await writeFile(cookieFile(w), 'claude.ai sessionKey');
  await writeFile(path.join(w.slot, 'config.json'),
    JSON.stringify({ locale: 'en', lastKnownAccountUuid: 'x', 'oauth:tokenCacheV2': 'y' }));
  await flow.poll();
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.ok(w.logs.includes('detect: new account key: oauth:tokenCacheV2'), w.logs.join('\n'));
});

test('detection: the baseline is taken when the sign-in window shows; keys written while Claude starts never count', async (t) => {
  const w = await world(t);
  let windowShown!: () => void;
  w.deps.focusDefault = () => new Promise<void>((r) => { windowShown = r; });
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  w.calls = [];
  // The blank Claude starts up and writes an account-like key before its window shows.
  await blankClaude(w);
  await writeFile(cookieFile(w), 'claude.ai sessionKey');
  await writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en', lastKnownAccountUuid: null }));
  await flow.poll();
  assert.deepEqual(w.calls, [], 'no detection before the window shows');
  windowShown();
  for (let i = 0; i < 100 && !w.logs.some((l) => l.startsWith('start: account keys')); i++) {
    await new Promise((r) => setTimeout(r, 1));
  }
  await flow.poll();
  await flow.poll();
  assert.deepEqual(w.calls, [], 'the key was already there when the window opened');
  assert.equal(last(w)?.phase, 'waiting');
  assert.ok(w.logs.includes('start: account keys when the window opened: lastKnownAccountUuid'), w.logs.join('\n'));
  await writeFile(path.join(w.slot, 'config.json'),
    JSON.stringify({ locale: 'en', lastKnownAccountUuid: 'x', selectedAccount: 'y' }));
  await flow.poll();
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.ok(w.logs.includes('detect: new account key: selectedAccount'));
});

test('(1.0.1) "I\'m signed in" after notFound: finishes without the signal when Claude renamed both', async (t) => {
  const w = await world(t);
  clockFor(w);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  // A future Claude: new key names and a renamed cookie, so neither signal is ever seen.
  await writeFile(path.join(w.slot, 'config.json'), JSON.stringify({ locale: 'en', 'auth:v3': 'x' }));
  await writeFile(cookieFile(w), 'claude.ai renamedSession');
  await flow.confirm();
  assert.deepEqual(last(w), { phase: 'notFound' });
  await flow.finishByHand();
  assert.deepEqual(last(w), { phase: 'done', account: w.account }, 'the cookie database changed since the window opened');
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /renamedSession/);
  assert.ok(w.logs.includes('finish: by hand (I\'m signed in)'));
});

test('(1.0.1) "I\'m signed in" with nothing written since the window opened: notSaved, nothing moved', async (t) => {
  const w = await world(t);
  w.deps.cookieWaitMs = 1000;
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await flow.finishByHand();
  assert.deepEqual(last(w), { phase: 'notSaved' });
  assert.equal(existsSync(w.target), false);
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN', 'the main profile is still set aside');
});

// ---------- 1.0.1 review: Sign in again never loses the card's working session ----------

const OLD = '.launcher-old';
async function existingCard(t: Parameters<typeof world>[0]): Promise<World> {
  const w = await world(t, { isNew: false });
  await mkdir(path.join(w.target, 'Network'), { recursive: true });
  await writeFile(path.join(w.target, 'Network', 'Cookies'), 'claude.ai sessionKey old');
  return w;
}

test('(1.0.1) Sign in again + "I\'m signed in" without a session: the card\'s folder is kept, Claude opens again', async (t) => {
  const w = await existingCard(t);
  clockFor(w);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  await writeFile(cookieFile(w), 'claude.ai otherCookie'); // a cookie write, but no session
  await flow.confirm();
  assert.deepEqual(last(w), { phase: 'notFound' });
  await flow.finishByHand();
  assert.deepEqual(last(w), { phase: 'notSaved' });
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey old/, 'the old session is untouched');
  assert.equal(existsSync(w.target + OLD), false);
  assert.equal(w.launches, 2, 'the sign-in Claude is opened again (Wait longer can work)');
  assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN', 'the main profile is still set aside');
  await flow.cancel();
  assert.equal(last(w)?.phase, 'cancelled');
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey old/);
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
});

test('(1.0.1) Sign in again, signed in: the old folder is replaced and nothing is left aside', async (t) => {
  const w = await existingCard(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await signInInClaude(w, flow);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey new/);
  assert.equal(existsSync(w.target + OLD), false);
});

test('(1.0.1) the card\'s folder set aside when the finish stopped is put back by the restore', async (t) => {
  const w = await existingCard(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await rename(w.target, w.target + OLD); // as if the finish stopped right after setting it aside
  await flow.cancel();
  assert.match(await read(path.join(w.target, 'Network', 'Cookies')), /sessionKey old/);
  assert.equal(existsSync(w.target + OLD), false);
});

// ---------- 1.0.6: the main profile waits where Claude does not look (#91) ----------

test('(1.0.6) while the sign-in is open, no renamed folder is left next to the main profile\'s place', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  assert.deepEqual(readdirSync(path.dirname(w.slot)), [], 'Claude-Data holds nothing for Claude to find');
  assert.equal(JSON.parse(await read(w.markerFile)).stash, w.stash);
  await signInInClaude(w, flow);
  assert.deepEqual(last(w), { phase: 'done', account: w.account });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  assert.deepEqual(readdirSync(path.dirname(w.stash)), []);
});

test('(1.0.6) a sign-in that 1.0.5 left open is restored, continued or finished from the old place', async (t) => {
  for (const how of ['restore', 'continue', 'adopted'] as const) {
    const w = await world(t, { mainRunning: false });
    const old = w.slot + STASH_SUFFIX;
    await rename(w.slot, old);
    await mkdir(path.dirname(w.markerFile), { recursive: true });
    await writeFile(w.markerFile, JSON.stringify({
      version: 1, state: how === 'adopted' ? 'adopted' : 'signing-in', slot: w.slot, stash: old, stashed: true,
      mainWasRunning: false, account: w.account, startedAt: 1,
    }));
    const flow = new SignInFlow(w.deps);
    await flow.recover((await flow.pending())!, how === 'continue' ? 'continue' : 'restore');
    if (how === 'continue') await signInInClaude(w, flow);
    assert.equal(last(w)?.phase, how === 'restore' ? 'cancelled' : 'done', how);
    assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN', how);
    assert.equal(existsSync(old), false, how);
    assert.equal(existsSync(w.markerFile), false, how);
  }
});

test('(1.0.6) the launcher\'s folder on another drive: the main profile waits in the 1.0.5 place, never copied', async (t) => {
  for (const cancel of [true, false]) {
    const w = await world(t);
    w.deps.sameDrive = async () => false;
    const flow = new SignInFlow(w.deps);
    assert.equal(await flow.start(w.slot, w.account), null);
    assert.equal(await read(path.join(w.slot + STASH_SUFFIX, 'main.txt')), 'MAIN');
    assert.equal(existsSync(w.stash), false);
    if (cancel) await flow.cancel();
    else await signInInClaude(w, flow);
    assert.equal(last(w)?.phase, cancel ? 'cancelled' : 'done');
    assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
  }
});

test('(1.0.6) a main profile set aside without a readable marker is reported with its place, and nothing moves', async (t) => {
  for (const marker of [null, '', '{"version":1}']) {
    const w = await world(t);
    await mkdir(path.dirname(w.stash), { recursive: true });
    await writeFile(path.join(path.dirname(w.stash), 'desktop.ini'), '');
    const flow = new SignInFlow(w.deps);
    assert.deepEqual(await flow.leftAside(), [], 'a loose file is not a profile');
    await rename(w.slot, w.stash);
    await mkdir(path.join(path.dirname(w.stash), 'Claude'));
    if (marker !== null) await writeFile(w.markerFile, marker);
    assert.equal(await flow.pending(), null);
    assert.deepEqual((await flow.leftAside()).sort((a, b) => (a.folder < b.folder ? -1 : 1)), [
      { folder: path.join(path.dirname(w.stash), 'Claude'), place: null },
      { folder: w.stash, place: w.slot },
    ]);
    assert.equal(await flow.start(w.slot, w.account), 'pending');
    assert.equal(await read(path.join(w.stash, 'main.txt')), 'MAIN');
  }
  assert.deepEqual(await new SignInFlow((await world(t)).deps).leftAside(), [], 'the folder does not exist yet');
});

/** As on a disconnected drive: a link whose target is gone, so Windows says "not found" for everything behind it. */
async function disconnect(dir: string): Promise<() => Promise<void>> {
  await rename(dir, `${dir}-away`);
  await symlink(`${dir}-gone`, dir, 'junction');
  return async () => {
    await unlink(dir);
    await rename(`${dir}-away`, dir);
  };
}

test('(1.0.6) a set-aside main profile that cannot be checked is not taken for missing: the marker stays', async (t) => {
  const w = await world(t);
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  const back = await disconnect(path.dirname(w.stash));
  await flow.cancel();
  assert.deepEqual(last(w), { phase: 'failed', stashPath: w.stash });
  assert.equal(existsSync(w.markerFile), true);
  await assert.rejects(flow.leftAside(), 'nor for "nothing set aside"');
  await back();
  await flow.recover((await flow.pending())!, 'restore');
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
});

test('(1.0.6) the drive of the main profile goes away while Claude closes: nothing starts, Claude is opened again', async (t) => {
  const w = await world(t);
  let back!: () => Promise<void>;
  w.deps.kill = async () => { w.pids = []; back = await disconnect(path.dirname(w.slot)); };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), 'folder');
  assert.equal(existsSync(w.markerFile), false, 'no marker says that there was no main profile');
  assert.equal(w.launches, 1);
  await back();
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
});

test('(1.0.6) a loose file with the main profile\'s name, or a place that cannot be checked: Claude is not even closed', async (t) => {
  for (const problem of ['file', 'unreachable']) {
    const w = await world(t);
    await mkdir(path.dirname(w.stash), { recursive: true });
    if (problem === 'file') await writeFile(w.stash, 'a file');
    else await disconnect(path.dirname(w.stash));
    assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), 'folder', problem);
    assert.equal(existsSync(w.markerFile), false, problem);
    assert.deepEqual(w.pids, [11], problem);
    assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN', problem);
  }
});

test('(1.0.6) a file where the main profile would wait: the 1.0.5 place is used', async (t) => {
  const w = await world(t);
  await mkdir(path.dirname(w.markerFile), { recursive: true });
  await writeFile(path.dirname(w.stash), 'a file');
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  assert.equal(await read(path.join(w.slot + STASH_SUFFIX, 'main.txt')), 'MAIN');
  await flow.cancel();
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');
});

test('(1.0.6) no sign-in window: Claude is opened again, but never once the sign-in is closing', async (t) => {
  const w = await world(t, { mainRunning: false });
  let openAgain!: () => Promise<void>;
  w.deps.focusDefault = (again) => { openAgain = again; return new Promise(() => undefined); };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await openAgain();
  assert.equal(w.launches, 2);

  // Cancel while the second launch is still running: nothing closes or moves before it is over.
  let launched!: () => void;
  w.deps.launchDefault = () => new Promise<void>((r) => { launched = () => { w.launches++; w.pids = [33]; r(); }; });
  const again = openAgain();
  const cancelled = flow.cancel();
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(existsSync(w.stash), true, 'the main profile is not back yet');
  launched();
  await Promise.all([again, cancelled]);
  assert.ok(w.calls.includes('kill:33'), 'the Claude opened again is closed too');
  assert.deepEqual(last(w), { phase: 'cancelled' });
  assert.equal(await read(path.join(w.slot, 'main.txt')), 'MAIN');

  w.deps.launchDefault = async () => { w.launches++; };
  await openAgain();
  assert.equal(w.launches, 3, 'the main Claude is not opened by a late second launch');
});

test('(1.0.6) after "not saved yet" opens Claude again, the earlier window wait opens nothing more', async (t) => {
  const w = await existingCard(t);
  const waits: (() => Promise<void>)[] = [];
  w.deps.focusDefault = async (again) => { waits.push(again); };
  const flow = new SignInFlow(w.deps);
  assert.equal(await flow.start(w.slot, w.account), null);
  await blankClaude(w);
  await writeFile(cookieFile(w), 'claude.ai otherCookie');
  await flow.finishByHand();
  assert.deepEqual(last(w), { phase: 'notSaved' });
  assert.equal(waits.length, 2);
  const { launches } = w;
  await waits[0]!();
  assert.equal(w.launches, launches);
  await waits[1]!();
  assert.equal(w.launches, launches + 1);
});

test('(1.0.6) Continue after a restart also opens Claude again when no window shows', async (t) => {
  const w = await world(t, { mainRunning: false });
  assert.equal(await new SignInFlow(w.deps).start(w.slot, w.account), null);
  w.pids = [];
  let openAgain: (() => Promise<void>) | null = null;
  w.deps.focusDefault = async (again) => { openAgain = again; };
  const flow = new SignInFlow(w.deps);
  await flow.recover((await flow.pending())!, 'continue');
  assert.equal(w.launches, 2);
  await openAgain!();
  assert.equal(w.launches, 3);
});
