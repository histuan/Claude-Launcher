import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  GREETING_SLOTS,
  greetingLines,
  pickGreeting,
  RARE_GREETING_CHANCE,
  slotFor,
  splitGreeting,
  type GreetingSlot,
} from '../src/core/greeting.js';
import { portuguese } from '../src/renderer/strings.pt.js';
import { strings } from '../src/renderer/strings.js';

const at = (h: number, m = 0): Date => new Date(2026, 9, 26, h, m);

const LANGUAGES = [strings, portuguese];

const seq = (...values: number[]): (() => number) => {
  let i = 0;
  return () => values[Math.min(i++, values.length - 1)]!;
};

test('every minute of the day maps to one of the 7 slots with exact boundaries', () => {
  const counts = new Map<GreetingSlot, number>();
  for (let h = 0; h < 24; h++) {
    for (let m = 0; m < 60; m++) {
      const slot = slotFor(at(h, m));
      assert.ok(GREETING_SLOTS.includes(slot), `unexpected slot ${slot} at ${h}:${m}`);
      counts.set(slot, (counts.get(slot) ?? 0) + 1);
    }
  }
  const totalMinutes = [...counts.values()].reduce((a, b) => a + b, 0);
  assert.equal(totalMinutes, 1440);
  assert.equal(counts.size, 7);

  assert.equal(slotFor(at(0, 0)), 'lateNight');
  assert.equal(slotFor(at(4, 59)), 'lateNight');
  assert.equal(slotFor(at(5, 0)), 'earlyMorning');
  assert.equal(slotFor(at(7, 59)), 'earlyMorning');
  assert.equal(slotFor(at(8, 0)), 'morning');
  assert.equal(slotFor(at(11, 59)), 'morning');
  assert.equal(slotFor(at(12, 0)), 'midday');
  assert.equal(slotFor(at(13, 59)), 'midday');
  assert.equal(slotFor(at(14, 0)), 'afternoon');
  assert.equal(slotFor(at(17, 59)), 'afternoon');
  assert.equal(slotFor(at(18, 0)), 'evening');
  assert.equal(slotFor(at(20, 59)), 'evening');
  assert.equal(slotFor(at(21, 0)), 'night');
  assert.equal(slotFor(at(23, 59)), 'night');
});

test('every greeting and rare template has {name} once and splits back to itself', () => {
  for (const texts of LANGUAGES) {
    assert.ok(texts.rareGreetings.length >= 1);
    for (const slot of GREETING_SLOTS) {
      const lines = texts.greetings[slot];
      assert.ok(lines.length >= 1, `slot ${slot} must have at least one line`);
      for (const template of lines) {
        const { prefix, suffix } = splitGreeting(template);
        assert.equal(`${prefix}{name}${suffix}`, template);
        assert.equal(prefix.includes('{name}'), false);
        assert.equal(suffix.includes('{name}'), false);
      }
    }
    for (const template of [...texts.rareGreetings, ...texts.anyTimeGreetings, ...Object.values(texts.dayGreetings).flat()]) {
      assert.ok(template);
      const { prefix, suffix } = splitGreeting(template);
      assert.equal(`${prefix}{name}${suffix}`, template);
    }
  }
  assert.deepEqual(splitGreeting('Still up, {name}?'), { prefix: 'Still up, ', suffix: '?' });
  assert.throws(() => splitGreeting('Hello without token'));
  assert.throws(() => splitGreeting('{name} and {name}'));
});

test('the lines of a moment are its slot, its day of the week and the any-time ones, classic first', () => {
  // 2026-10-26 is a Monday; 30 October a Friday; 31 October a Saturday; 1 November a Sunday.
  const day = (month: number, date: number, h: number): string[] => greetingLines(strings, new Date(2026, month, date, h));
  assert.ok(day(9, 26, 9).includes('New week, {name}'));
  assert.ok(day(9, 30, 9).includes('Happy Friday, {name}'));
  assert.ok(day(9, 31, 9).includes('Weekend mode, {name}'));
  assert.ok(day(10, 1, 9).includes('Slow Sunday, {name}?'));
  assert.deepEqual(day(9, 27, 9), [...strings.greetings.morning, ...strings.anyTimeGreetings]);
  for (const texts of LANGUAGES) {
    for (let hour = 0; hour < 7 * 24; hour++) {
      const now = new Date(2026, 9, 26, hour);
      const lines = greetingLines(texts, now);
      assert.equal(lines[0], texts.greetings[slotFor(now)][0]);
      assert.equal(new Set(lines).size, lines.length, `repeated line on ${now.toString()}`);
    }
  }
});

test('no line reads "there, there" when Windows gives no name', () => {
  const all = [...Object.values(strings.greetings).flat(), ...strings.anyTimeGreetings,
    ...Object.values(strings.dayGreetings).flatMap((lines) => lines ?? []), ...strings.rareGreetings];
  for (const line of all) {
    assert.doesNotMatch(line.replace('{name}', strings.greetingNoName), /\bthere\b.*\bthere\b/i, line);
  }
});

test('random = 0 picks the classic line (first in the slot)', () => {
  for (const slot of GREETING_SLOTS) {
    const lines = strings.greetings[slot];
    assert.equal(pickGreeting(lines, [], { random: () => 0 }), lines[0]);
    assert.equal(pickGreeting(lines, strings.rareGreetings, { random: seq(0.5, 0) }), lines[0]);
  }
});

test('with last set, the same template is never repeated when the slot has >= 2 lines', () => {
  const lines = ['Good morning, {name}', 'Morning, {name}', 'Ready when you are, {name}'];
  for (const last of lines) {
    for (const r of [0, 0.1, 0.25, 0.5, 0.75, 0.999]) {
      const picked = pickGreeting(lines, [], { random: () => r, last });
      assert.notEqual(picked, last);
      assert.ok(lines.includes(picked));
    }
  }
  // A single-line slot cannot avoid repeating and must still return its line.
  assert.equal(pickGreeting(['Only, {name}'], [], { random: () => 0.5, last: 'Only, {name}' }), 'Only, {name}');
});

test('random < 1/200 returns a rare line when varied is true, and never when varied is false', () => {
  const lines = strings.greetings.morning;
  const rare = strings.rareGreetings;
  assert.equal(RARE_GREETING_CHANCE, 1 / 200);

  const pickedRare = pickGreeting(lines, rare, { random: () => 0.001, varied: true });
  assert.ok(rare.includes(pickedRare));

  // Boundary: exactly 1/200 is not rare.
  const atBoundary = pickGreeting(lines, rare, { random: () => RARE_GREETING_CHANCE, varied: true });
  assert.ok(lines.includes(atBoundary));

  // Classic only (varied: false) always returns the classic line, never rare and never alternates.
  for (const r of [0, 0.0001, 0.5, 0.99]) {
    assert.equal(pickGreeting(lines, rare, { random: () => r, last: lines[0], varied: false }), lines[0]);
  }
});

test('injected random source makes picks deterministic', () => {
  const lines = strings.greetings.lateNight;
  const rare = strings.rareGreetings;
  const a = pickGreeting(lines, rare, { random: seq(0.4, 0.72), last: lines[0] });
  const b = pickGreeting(lines, rare, { random: seq(0.4, 0.72), last: lines[0] });
  assert.equal(a, b);
});
