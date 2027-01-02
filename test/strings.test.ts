import assert from 'node:assert/strict';
import { test } from 'node:test';
import { tables } from '../src/renderer/strings.js';

type Node = string | ((...args: never[]) => string) | readonly Node[] | { readonly [key: string]: Node };
/** The same in both languages on purpose: names and words Portuguese borrows. */
const SAME = new Set(['appName', 'settings.languages.en', 'settings.languages.pt', 'version', 'menu.openAtPlaces', 'ok', 'update.ok',
  'apps.claude', 'apps.antigravity', 'tour.offerLabel', 'whatsNew.beta']);

function walk(english: Node, portuguese: Node, at: string, visit: (en: Node, pt: Node, at: string) => void): void {
  assert.equal(typeof portuguese, typeof english, at);
  assert.equal(Array.isArray(portuguese), Array.isArray(english), at);
  if (typeof english === 'object' && !Array.isArray(english)) {
    assert.deepEqual(Object.keys(portuguese), Object.keys(english), at || 'the sections');
    for (const key of Object.keys(english)) {
      walk((english as Record<string, Node>)[key]!, (portuguese as Record<string, Node>)[key]!, at ? `${at}.${key}` : key, visit);
    }
  } else visit(english, portuguese, at);
}

test('the Portuguese texts have the same keys, in the same order, and none was left in English', () => {
  walk(tables.english as unknown as Node, tables.portuguese as unknown as Node, '', (en, pt, at) => {
    if (typeof en === 'string' && !SAME.has(at)) assert.notEqual(pt, en, at);
  });
});

test('every greeting keeps the place of the name', () => {
  const { greetings, rareGreetings } = tables.portuguese;
  for (const line of [...Object.values(greetings).flat(), ...rareGreetings]) {
    assert.equal(line.split('{name}').length, 2, line);
  }
});

test('the texts with values in them say every value', () => {
  walk(tables.english as unknown as Node, tables.portuguese as unknown as Node, '', (en, pt, at) => {
    if (typeof en !== 'function' || at === 'lastOpened' || at === 'openedAgo' || at === 'recovery.noRecord.body') return;
    const args = ['71', '72', '73', '74'].slice(0, (en as { length: number }).length) as never[];
    const said = (text: string): string[] => args.filter((arg) => text.includes(arg));
    assert.deepEqual(said((pt as (...a: never[]) => string)(...args)), said(en(...args)), at);
  });
});

test('the times of the cards are in Portuguese', () => {
  assert.equal(tables.portuguese.openedAgo([1, 'day']), 'ontem');
  assert.equal(tables.portuguese.openedAgo(null), 'agora mesmo');
  assert.match(tables.portuguese.recovery.noRecord.body([{ folder: 'C:\\a', place: 'C:\\b' }], 'C:\\r'), /C:\\a\npara:\nC:\\b[\s\S]*C:\\r$/);
});
