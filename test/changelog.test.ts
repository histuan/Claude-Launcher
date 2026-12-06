import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { createChangelogReader, parseChangelog, whatsNewToShow } from '../src/core/changelog.js';

const realChangelog = readFileSync('CHANGELOG.md', 'utf8');

test('parseChangelog parses every version in the real CHANGELOG.md, in order, none empty', () => {
  const expectedVersions = [...realChangelog.matchAll(/^## \[([^\]]+)\]/gm)]
    .map((m) => m[1]!)
    .filter((v) => v.toLowerCase() !== 'unreleased');
  assert.ok(expectedVersions.length >= 18, `expected at least 18 versions, got ${expectedVersions.length}`);

  const entries = parseChangelog(realChangelog, '1.0.2');
  assert.deepEqual(entries.map((e) => e.version), expectedVersions);

  for (const entry of entries) {
    assert.match(entry.date, /^\d{4}-\d{2}-\d{2}$/, `${entry.version} date`);
    assert.equal(entry.current, entry.version === '1.0.2', `${entry.version} current`);
    assert.equal(entry.beta, entry.version.startsWith('0.'), `${entry.version} beta`);
    assert.ok(entry.highlights.length > 0, `${entry.version} highlights non-empty`);
    assert.ok(entry.details.length > 0, `${entry.version} details non-empty`);
    for (const group of entry.details) {
      assert.notEqual(group.heading.toLowerCase(), 'highlights', `${entry.version} details exclude Highlights`);
      assert.ok(group.items.length > 0, `${entry.version} ${group.heading} non-empty`);
      for (const item of group.items) {
        assert.ok(item.trim().length > 0, `${entry.version} item non-empty`);
        assert.doesNotMatch(item, /https:\/\/github\.com\/histuan\/Claude-Launcher\/compare\//, 'link refs stopped');
      }
    }
  }

  // Spot-check a 0.4.x section with long wrapped bullets.
  const v044 = entries.find((e) => e.version === '0.4.4');
  assert.ok(v044);
  assert.equal(v044.beta, true);
  assert.ok(v044.details.some((g) => g.heading === 'Changed' && g.items.some((i) => i.includes('Wait longer'))));
});

test('parseChangelog marks nothing current when currentVersion is not in the file (dev build)', () => {
  const entries = parseChangelog(realChangelog, '1.0.99-dev');
  assert.ok(entries.length > 0);
  assert.equal(entries.some((e) => e.current), false);
});

test('parseChangelog returns plain text: HTML stays literal, links drop URLs, bold and code markers stripped', () => {
  const fixture = [
    '# Changelog',
    '',
    '## [Unreleased]',
    '',
    '### Added',
    '',
    '- Should be skipped.',
    '',
    '## [1.0.3] - 2026-12-06',
    '',
    '### Highlights',
    '',
    '- Safe <img onerror=alert(1)> and [x](javascript:alert(1)) plus [docs](https://example.com/a).',
    '- **Bold label** with `config.json` and **[nested link](https://evil.test)**.',
    '',
    '### Fixed',
    '',
    '- Keep `[hidden]` inside code and `<script>x</script>` as text.',
    '',
    '[Unreleased]: https://github.com/example/repo/compare/v1.0.3...HEAD',
    '[1.0.3]: https://github.com/example/repo/releases/tag/v1.0.3',
  ].join('\n');

  const entries = parseChangelog(fixture, 'v1.0.3');
  assert.equal(entries.length, 1);
  const [entry] = entries;
  assert.ok(entry);
  assert.equal(entry.version, '1.0.3');
  assert.equal(entry.current, true);
  assert.equal(entry.beta, false);
  assert.deepEqual(entry.highlights, [
    'Safe <img onerror=alert(1)> and x plus docs.',
    'Bold label with config.json and nested link.',
  ]);
  for (const text of [...entry.highlights, ...entry.details.flatMap((g) => g.items)]) {
    assert.doesNotMatch(text, /javascript:/i);
    assert.doesNotMatch(text, /https?:\/\//i);
  }
  assert.deepEqual(entry.details, [
    { heading: 'Fixed', items: ['Keep [hidden] inside code and <script>x</script> as text.'] },
  ]);
});

test('parseChangelog joins wrapped continuation lines (including lines starting with bold) and nested bullets', () => {
  const fixture = [
    '## [1.0.2] - 2026-12-05',
    '',
    '### Highlights',
    '',
    '- First line of a wrapped highlight',
    '  **Bold continuation** on the second line.',
    '',
    '### Changed',
    '',
    '- Parent with colon:',
    '  - sub item one',
    '    continued here',
    '  - sub item two',
    '- Parent without colon',
    '  - nested detail',
  ].join('\n');

  const [entry] = parseChangelog(fixture, '1.0.2');
  assert.ok(entry);
  assert.deepEqual(entry.highlights, ['First line of a wrapped highlight Bold continuation on the second line.']);
  assert.deepEqual(entry.details, [
    {
      heading: 'Changed',
      items: [
        'Parent with colon: sub item one continued here; sub item two',
        'Parent without colon; nested detail',
      ],
    },
  ]);
});

test('parseChangelog falls back to the first 3 detail items when a version has no Highlights', () => {
  const fixture = [
    '## [0.9.0] - 2026-11-01',
    '',
    '### Added',
    '',
    '- One',
    '- Two',
    '',
    '### Fixed',
    '',
    '- Three',
    '- Four',
  ].join('\n');

  const [entry] = parseChangelog(fixture, '1.0.0');
  assert.ok(entry);
  assert.equal(entry.beta, true);
  assert.deepEqual(entry.highlights, ['One', 'Two', 'Three']);
  assert.deepEqual(entry.details, [
    { heading: 'Added', items: ['One', 'Two'] },
    { heading: 'Fixed', items: ['Three', 'Four'] },
  ]);
});

test('createChangelogReader reads once on demand and returns [] on a missing file without throwing', async () => {
  let calls = 0;
  const reader = createChangelogReader(async () => {
    calls += 1;
    return realChangelog;
  }, '1.0.2');
  assert.equal(calls, 0, 'not read until requested');
  const [first, second] = await Promise.all([reader(), reader()]);
  assert.equal(calls, 1, 'read only once');
  assert.equal(first.length, second.length);
  assert.ok(first.length >= 18);

  const missing = createChangelogReader(async () => {
    const err = new Error('ENOENT') as NodeJS.ErrnoException;
    err.code = 'ENOENT';
    throw err;
  }, '1.0.2');
  assert.deepEqual(await missing(), []);
});

test('packaged CHANGELOG.md is copied to out/src/CHANGELOG.md by the build', () => {
  assert.equal(existsSync('out/src/CHANGELOG.md'), true);
});

const sampleEntries = parseChangelog([
  '## [1.0.3] - 2026-12-06',
  '### Highlights',
  '- H3',
  '## [1.0.2] - 2026-12-05',
  '### Highlights',
  '- H2',
  '## [1.0.1] - 2026-11-10',
  '### Highlights',
  '- H1',
  '## [1.0.0] - 2026-11-07',
  '### Highlights',
  '- H0',
].join('\n'), '1.0.3');

test('whatsNewToShow: fresh install (lastSeen null, no --updated) shows nothing', () => {
  assert.deepEqual(whatsNewToShow(null, '1.0.3', false, sampleEntries), []);
});

test('whatsNewToShow: normal update returns versions between lastSeen (exclusive) and current (inclusive), newest first', () => {
  const shown = whatsNewToShow('1.0.0', '1.0.3', false, sampleEntries);
  assert.deepEqual(shown.map((e) => e.version), ['1.0.3', '1.0.2', '1.0.1']);
  const single = whatsNewToShow('1.0.2', '1.0.3', true, sampleEntries);
  assert.deepEqual(single.map((e) => e.version), ['1.0.3']);
});

test('whatsNewToShow: lastSeen === current shows nothing', () => {
  assert.deepEqual(whatsNewToShow('1.0.3', '1.0.3', false, sampleEntries), []);
  assert.deepEqual(whatsNewToShow('1.0.3', '1.0.3', true, sampleEntries), []);
});

test('whatsNewToShow: lastSeen null with --updated (from older version without field) shows only current', () => {
  const shown = whatsNewToShow(null, '1.0.3', true, sampleEntries);
  assert.deepEqual(shown.map((e) => e.version), ['1.0.3']);
});

test('whatsNewToShow: current missing from changelog (dev build) or empty list shows nothing', () => {
  assert.deepEqual(whatsNewToShow('1.0.2', '1.0.99-dev', true, sampleEntries), []);
  assert.deepEqual(whatsNewToShow(null, '1.0.99-dev', true, sampleEntries), []);
  assert.deepEqual(whatsNewToShow('1.0.2', '1.0.3', true, []), []);
});

test('whatsNewToShow: downgrade shows nothing; unknown older lastSeen shows newer versions up to current', () => {
  assert.deepEqual(whatsNewToShow('1.0.3', '1.0.2', false, sampleEntries), []);
  assert.deepEqual(whatsNewToShow('1.0.3', '1.0.2', true, sampleEntries), []);
  const fromOlder = whatsNewToShow('0.9.9', '1.0.2', false, sampleEntries);
  assert.deepEqual(fromOlder.map((e) => e.version), ['1.0.2', '1.0.1', '1.0.0']);
});
