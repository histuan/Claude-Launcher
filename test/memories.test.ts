// Phase 5.1: who can be the source, and which pasted texts are accepted.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Account } from '../src/core/config.js';
import {
  checkedByDefault, checkMemoryText, joinMemoryFiles, MAX_MEMORY_CHARS, memoryFolders, memorySection, memorySources,
  filesFromPart, splitMemoryParts, splitMemorySmaller, type MemoryFile,
} from '../src/core/memories.js';

const acc = (id: string, profileDir: string | null): Account =>
  ({ id, label: id, email: null, realName: null, photo: null, profileDir, signedIn: null });
const accounts = [acc('main', null), acc('work', 'C:\\p\\work'), acc('home', 'C:\\p\\home'), acc('old', 'C:\\p\\old')];

test('sources are the other signed-in accounts (Main counts as signed in)', () => {
  assert.deepEqual(memorySources(accounts, 'work', { signedOut: ['old'], checking: [] }).map((a) => a.id), ['main', 'home']);
  assert.deepEqual(memorySources(accounts, 'main', { signedOut: [], checking: [] }).map((a) => a.id), ['work', 'home', 'old']);
});

test('an account whose state is still being checked is not offered', () => {
  assert.deepEqual(memorySources(accounts, 'main', { signedOut: ['old'], checking: ['home'] }).map((a) => a.id), ['work']);
});

test('a signed-out target gets no sources (it cannot import)', () => {
  assert.deepEqual(memorySources(accounts, 'old', { signedOut: ['old'], checking: [] }), []);
});

test('pasted text: trimmed, empty refused, too long refused', () => {
  assert.deepEqual(checkMemoryText('  my memory \r\n'), { text: 'my memory' });
  assert.deepEqual(checkMemoryText(' \n\t'), { error: 'empty' });
  assert.deepEqual(checkMemoryText('x'.repeat(MAX_MEMORY_CHARS + 1)), { error: 'tooLong' });
  assert.deepEqual(checkMemoryText('x'.repeat(MAX_MEMORY_CHARS)), { text: 'x'.repeat(MAX_MEMORY_CHARS) });
});

const file = (path: string, size: number): MemoryFile => ({ path, text: 'x'.repeat(size) });

test('Project memories (projects/) start unchecked, everything else checked', () => {
  assert.equal(checkedByDefault('projects/launcher.md'), false);
  assert.equal(checkedByDefault('projects/a/b.md'), false);
  assert.equal(checkedByDefault('areas/claude-launcher.md'), true);
  assert.equal(checkedByDefault('about.md'), true);
  assert.equal(checkedByDefault('notes/projects.md'), true);
});

test('files grouped by folder (top level first), in path order', () => {
  const files = [file('projects/b.md', 1), file('about.md', 1), file('areas/x.md', 1), file('areas/a.md', 1)];
  assert.deepEqual(memoryFolders(files).map((g) => [g.folder, g.files.map((f) => f.path)]), [
    ['', ['about.md']],
    ['areas', ['areas/a.md', 'areas/x.md']],
    ['projects', ['projects/b.md']],
  ]);
});

test('joined text: one heading per file, a blank line between files', () => {
  const files = [{ path: 'a.md', text: 'one' }, { path: 'areas/b.md', text: 'two' }];
  assert.equal(memorySection(files[0]!), '# a.md\n\none');
  assert.equal(joinMemoryFiles(files), '# a.md\n\none\n\n# areas/b.md\n\ntwo');
});

test('under the limit: one part, the same text as the box', () => {
  const files = [file('a.md', 10), file('b.md', 20)];
  assert.deepEqual(splitMemoryParts(files), { parts: [joinMemoryFiles(files)] });
});

test('default limit is around 40,000 characters and splits a ~72,711-char export into multiple parts (#60)', () => {
  assert.equal(MAX_MEMORY_CHARS, 40_000);
  // Real export size reported in #60 (72,711 characters across multiple files).
  const files = Array.from({ length: 30 }, (_, i) => file(`areas/m${String(i).padStart(2, '0')}.md`, 2407));
  const joined = joinMemoryFiles(files);
  assert.ok(joined.length >= 72_000 && joined.length <= 73_500, String(joined.length));
  const result = splitMemoryParts(files);
  assert.ok('parts' in result);
  assert.ok(result.parts.length >= 2, String(result.parts.length));
  for (const part of result.parts) assert.ok(part.length <= MAX_MEMORY_CHARS, String(part.length));
  assert.equal(result.parts.join('\n\n'), joined);
});

test('over the limit: parts of whole files, each under the limit, nothing lost', () => {
  // About the size of the PC test (131,248 characters in 41 files).
  const files = Array.from({ length: 41 }, (_, i) => file(`areas/f${String(i).padStart(2, '0')}.md`, 3190));
  const result = splitMemoryParts(files);
  assert.ok('parts' in result);
  assert.equal(result.parts.length, 4);
  for (const part of result.parts) assert.ok(part.length <= MAX_MEMORY_CHARS, String(part.length));
  // Every file whole, in order, in exactly one part.
  assert.equal(result.parts.join('\n\n'), joinMemoryFiles(files));
  for (const part of result.parts) assert.ok(part.startsWith('# areas/f'));
});

test('a part fills up to exactly the limit, one character more starts a new part', () => {
  const half = MAX_MEMORY_CHARS / 2;
  const head = memorySection(file('a.md', 0)).length; // "# a.md\n\n"
  const exact = [file('a.md', half - head), file('b.md', half - head - 2)];
  assert.equal(joinMemoryFiles(exact).length, MAX_MEMORY_CHARS);
  assert.equal((splitMemoryParts(exact) as { parts: string[] }).parts.length, 1);
  const over = [file('a.md', half - head), file('b.md', half - head - 1)];
  assert.equal((splitMemoryParts(over) as { parts: string[] }).parts.length, 2);
});

test('splitMemorySmaller halves the limit repeatedly (40k -> 20k -> 10k) without cutting files (#60)', () => {
  const files = Array.from({ length: 30 }, (_, i) => file(`areas/m${String(i).padStart(2, '0')}.md`, 2400));
  const initial = splitMemoryParts(files, 40_000);
  assert.ok('parts' in initial);
  const half = splitMemorySmaller(files, 40_000);
  assert.ok('parts' in half);
  assert.equal(half.max, 20_000);
  assert.ok(half.parts.length > initial.parts.length);
  for (const part of half.parts) assert.ok(part.length <= 20_000, String(part.length));
  assert.equal(half.parts.join('\n\n'), joinMemoryFiles(files));

  const quarter = splitMemorySmaller(files, half.max);
  assert.ok('parts' in quarter);
  assert.equal(quarter.max, 10_000);
  assert.ok(quarter.parts.length > half.parts.length);
  for (const part of quarter.parts) assert.ok(part.length <= 10_000, String(part.length));
  assert.equal(quarter.parts.join('\n\n'), joinMemoryFiles(files));
});

test('splitMemorySmaller keeps halving until part count actually grows, avoiding a dead click', () => {
  const files = Array.from({ length: 10 }, (_, i) => file(`areas/s${i}.md`, 1800));
  // Fits in 1 part at 40k and still 1 part at 20k; halving skips straight to 10k where it splits into 2+ parts.
  const smaller = splitMemorySmaller(files, 40_000);
  assert.ok('parts' in smaller);
  assert.equal(smaller.max, 10_000);
  assert.ok(smaller.parts.length > 1);
  for (const part of smaller.parts) assert.ok(part.length <= smaller.max, String(part.length));
  assert.equal(smaller.parts.join('\n\n'), joinMemoryFiles(files));
});

test('splitMemorySmaller reports fileTooLong instead of cutting a single file', () => {
  const files = [file('a.md', 15_000), file('b.md', 15_000)];
  const first = splitMemorySmaller(files, 40_000);
  assert.ok('parts' in first);
  assert.equal(first.max, 20_000);
  assert.equal(first.parts.length, 2);

  const second = splitMemorySmaller(files, first.max);
  assert.deepEqual(second, { max: 10_000, error: 'fileTooLong', path: 'a.md' });
});

test('splitMemorySmaller with no files returns empty', () => {
  assert.deepEqual(splitMemorySmaller([], 40_000), { max: 20_000, error: 'empty' });
});

test('a single file over the limit is reported, never cut', () => {
  const result = splitMemoryParts([file('a.md', 10), file('areas/huge.md', MAX_MEMORY_CHARS)]);
  assert.deepEqual(result, { error: 'fileTooLong', path: 'areas/huge.md' });
});

test('no file checked = nothing to import', () => {
  assert.deepEqual(splitMemoryParts([]), { error: 'empty' });
});

test('filesFromPart starts at the first file of a part, grouped like splitMemoryParts (#60)', () => {
  const files = Array.from({ length: 6 }, (_, i) => file(`f${i}.md`, 12_000));
  const split = splitMemoryParts(files, 40_000);
  assert.ok('parts' in split);
  assert.equal(split.parts.length, 2);
  assert.deepEqual(filesFromPart(files, 40_000, 0).map((f) => f.path), files.map((f) => f.path));
  assert.deepEqual(filesFromPart(files, 40_000, 1).map((f) => f.path), ['f3.md', 'f4.md', 'f5.md']);
  assert.deepEqual(filesFromPart(files, 40_000, 2), []);
  assert.equal(joinMemoryFiles(filesFromPart(files, 40_000, 1)), split.parts[1]);
});

test('splitting smaller after part 1 was imported does not offer part 1 again (#60)', () => {
  const files = Array.from({ length: 6 }, (_, i) => file(`f${i}.md`, 12_000));
  // Part 1 (f0-f2) was imported; Claude refused part 2, so only f3-f5 are split again.
  const smaller = splitMemorySmaller(filesFromPart(files, 40_000, 1), 40_000);
  assert.ok('parts' in smaller);
  assert.equal(smaller.max, 20_000);
  assert.equal(smaller.parts.length, 3);
  assert.ok(smaller.parts.every((part) => !/f[0-2]\.md/.test(part)));
  assert.ok(smaller.parts[0]!.includes('f3.md'));
});
