import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { UpdateStatus } from '../src/core/api.js';
import { updateView } from '../src/core/updateView.js';

test('none returns null (dialog stays closed)', () => {
  assert.equal(updateView({ phase: 'none' }), null);
});

test('available shows the install question, body, notes, Later and Install', () => {
  const status: UpdateStatus = { phase: 'available', version: '1.1.0' };
  assert.deepEqual(updateView(status), {
    version: '1.1.0',
    running: false,
    title: 'available',
    body: 'available',
    progress: null,
    showReleases: false,
    showNotes: true,
    primary: 'install',
    dismiss: 'later',
  });
});

test('downloading shows the Updating title, progress percentage and no buttons', () => {
  const status: UpdateStatus = { phase: 'downloading', version: '1.1.0', percent: 42 };
  assert.deepEqual(updateView(status), {
    version: '1.1.0',
    running: true,
    title: 'updating',
    body: 'downloading',
    progress: 42,
    showReleases: false,
    showNotes: false,
    primary: null,
    dismiss: null,
  });
});

test('installing shows the Updating title, full progress bar and no buttons', () => {
  const status: UpdateStatus = { phase: 'installing', version: '1.1.0' };
  assert.deepEqual(updateView(status), {
    version: '1.1.0',
    running: true,
    title: 'updating',
    body: 'installing',
    progress: 100,
    showReleases: false,
    showNotes: false,
    primary: null,
    dismiss: null,
  });
});

test('failed shows the failed title and body, Releases link, Close and Try again', () => {
  const status: UpdateStatus = { phase: 'failed', version: '1.1.0' };
  assert.deepEqual(updateView(status), {
    version: '1.1.0',
    running: false,
    title: 'failed',
    body: 'failed',
    progress: null,
    showReleases: true,
    showNotes: false,
    primary: 'tryAgain',
    dismiss: 'close',
  });
});
