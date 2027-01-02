// Every palette keeps readable text: WCAG AA on each text/background pair the screens use.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { CARD_COLORS } from '../src/core/card.js';
import { DEFAULT_SETTINGS, shownTheme, THEMES, type Theme } from '../src/core/settings.js';

const css = readFileSync('src/renderer/styles.css', 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

function palette(theme: string): Map<string, string> {
  const block = new RegExp(`\\[data-theme="${theme}"\\] \\{([^}]*)\\}`).exec(css)?.[1];
  assert.ok(block, `no palette for ${theme}`);
  return new Map([...block.matchAll(/(--[\w-]+):\s*(#[0-9a-f]{6})\s*;/g)].map((m) => [m[1]!, m[2]!]));
}

function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => {
    const c = Number.parseInt(hex.slice(i, i + 2), 16) / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}

const SURFACES = ['--bg', '--surface', '--surface-hover'];
const PAIRS: [text: string, backgrounds: string[], least: number][] = [
  ['--text', [...SURFACES, '--button', '--button-hover', '--button-active', '--menu-active'], 4.5],
  ['--text-email', SURFACES, 4.5],
  ['--text-real-name', SURFACES, 4.5],
  ['--accent', ['--bg'], 4.5],
  ['--accent-text', ['--bg', '--surface'], 4.5],
  ['--danger-text', SURFACES, 4.5],
  ['--on-accent', ['--accent', '--accent-hover'], 4.5],
  ['--on-danger', ['--danger', '--danger-hover'], 4.5],
  // Shapes, not text: the focus ring, the running dot, the edge of a switch.
  ['--accent', SURFACES, 3],
  ['--running', SURFACES, 3],
  ['--text-real-name', SURFACES, 3],
  ['--field-border', ['--bg', '--surface'], 3],
  // The two sides of the switch: on and off.
  ['--text', ['--pill-lit'], 4.5],
  ['--text-real-name', ['--pill'], 4.5],
];

test('every palette has readable text on every background it is used on', () => {
  const base = palette('warm');
  for (const theme of [...THEMES.filter((t) => t !== 'system'), 'google']) {
    const colours = new Map([...base, ...palette(theme)]);
    for (const [text, backgrounds, least] of PAIRS) {
      for (const background of backgrounds) {
        const ratio = contrast(colours.get(text)!, colours.get(background)!);
        assert.ok(ratio >= least, `${theme}: ${text} on ${background} is ${ratio.toFixed(2)}, needs ${least}`);
      }
    }
  }
});

test('the initial of a card is readable on every card color', () => {
  const ink = /\.card\[data-color\] \.avatar \{[^}]*color: (#[0-9a-f]{6})/.exec(css)?.[1];
  assert.ok(ink);
  for (const name of CARD_COLORS) {
    const color = new RegExp(`\\[data-color="${name}"\\] \\{ --card-color: (#[0-9a-f]{6});`).exec(css)?.[1];
    assert.ok(color, `no color for ${name}`);
    assert.ok(contrast(ink, color) >= 4.5, name);
  }
});

test('a palette only renames colours that the first one has', () => {
  const base = palette('warm');
  for (const theme of ['graphite', 'light', 'google']) {
    for (const name of palette(theme).keys()) assert.ok(base.has(name), `${theme} has an unknown ${name}`);
  }
});

test('the default looks as it did before the settings, and System follows Windows', () => {
  const claude = (theme: Theme, light: boolean) => shownTheme({ theme, provider: 'claude' }, light);
  assert.equal(shownTheme(DEFAULT_SETTINGS, true), 'warm');
  assert.equal(claude('system', true), 'light');
  assert.equal(claude('system', false), 'warm');
  assert.equal(claude('graphite', true), 'graphite');
  assert.equal(shownTheme({ theme: 'light', provider: 'antigravity' }, true), 'google');
});
