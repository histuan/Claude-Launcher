import assert from 'node:assert/strict';
import { test } from 'node:test';
import { around, placeCard, type Box } from '../src/core/tour.js';

const window = { width: 720, height: 480 };
const card = { width: 320, height: 150 };
const box = (left: number, top: number, width: number, height: number): Box => ({ left, top, width, height });

test('the lit box holds every part, skips the missing ones and stays inside the window', () => {
  assert.deepEqual(around([box(100, 100, 50, 50), box(200, 120, 40, 90), box(0, 0, 0, 0)], window), box(92, 92, 156, 126));
  assert.deepEqual(around([box(-40, 200, 900, 100)], window), box(2, 192, 716, 116));
  assert.equal(around([], window), null);
  assert.equal(around([box(0, 0, 0, 0)], window), null);
  assert.equal(around([box(900, 10, 50, 50)], window), null);
});

test('the card goes below, above, right, then left of what is lit', () => {
  assert.deepEqual(placeCard(box(200, 60, 320, 60), card, window), { left: 200, top: 134 });
  assert.deepEqual(placeCard(box(300, 420, 120, 50), card, window), { left: 200, top: 256 });
  assert.deepEqual(placeCard(box(100, 20, 200, 440), card, window), { left: 314, top: 165 });
  assert.deepEqual(placeCard(box(420, 20, 200, 440), card, window), { left: 86, top: 165 });
});

test('the card never leaves the window', () => {
  assert.deepEqual(placeCard(box(680, 40, 30, 30), card, window), { left: 388, top: 84 });
  assert.deepEqual(placeCard(box(4, 400, 30, 70), card, window), { left: 12, top: 236 });
});
