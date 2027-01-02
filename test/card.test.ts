// 0.4.3 (c) Main badge and (d) version label.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ago, cardBadge, cardStatus } from '../src/core/card.js';
import type { Account } from '../src/core/config.js';
import { strings } from '../src/renderer/strings.js';

const account = (over: Partial<Account>): Account =>
  ({ id: 'x', label: null, email: null, realName: null, photo: null, profileDir: null, signedIn: null, ...over });

test('Main badge: on Main, also after a rename; never on other accounts', () => {
  assert.equal(cardBadge(account({ id: 'main' })), 'main');
  assert.equal(cardBadge(account({ id: 'main', label: 'Personal' })), 'main');
  assert.equal(cardBadge(account({ id: 'work', label: 'Main', profileDir: 'C:\\U\\ClaudeProfiles\\main-2' })), null);
  assert.equal(strings.badges.main, 'Main');
});

test('version label: "v" + the app version', () => {
  assert.equal(strings.version('0.4.3'), 'v0.4.3');
});

test('card status: Running, Running · Not signed in (last known), Checking… when closed, or nothing', () => {
  assert.equal(cardStatus(false, false), null);
  assert.equal(cardStatus(false, true), 'signedOut', 'closed and signed out (0.5.0: in the status line)');
  assert.equal(cardStatus(true, false), 'running');
  assert.equal(cardStatus(true, true), 'runningSignedOut');
  assert.equal(cardStatus(false, true, true), 'checking', 'cookie database still locked after a close');
  assert.equal(cardStatus(true, false, true), 'running', 'running wins: a running account is not read');
  assert.equal(cardStatus(true, false, false, true), 'hidden');
  assert.equal(cardStatus(true, true, false, true), 'runningSignedOut', 'what the person must do comes first');
  assert.equal(cardStatus(false, false, false, true), null);
  assert.equal(strings.status.checking, 'Checking…');
  assert.equal(strings.status.running, 'Running');
  assert.equal(strings.status.runningSignedOut, 'Running · Not signed in');
  assert.equal(strings.status.signedOut, 'Not signed in');
});

test('how long ago: the largest unit that fits, and nothing for less than a minute or a clock that went back', () => {
  const now = Date.UTC(2027, 0, 2, 12);
  const minute = 60_000, hour = 60 * minute, day = 24 * hour;
  assert.equal(ago(now - 59_000, now), null);
  assert.equal(ago(now + day, now), null);
  assert.deepEqual(ago(now - minute, now), [1, 'minute']);
  assert.deepEqual(ago(now - 119 * minute, now), [1, 'hour']);
  assert.deepEqual(ago(now - 47 * hour, now), [1, 'day']);
  assert.deepEqual(ago(now - 20 * day, now), [2, 'week']);
  assert.deepEqual(ago(now - 800 * day, now), [2, 'year']);
});
