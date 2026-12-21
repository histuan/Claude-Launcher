// Phase 5.1: the warning comes first, the text never reaches a log, Done and Cancel clear it.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { MAX_MEMORY_CHARS } from '../src/core/memories.js';
import { MAX_MEMORY_PARTS, MemoryTransfer } from '../src/main/memoryTransfer.js';

const SECRET = 'I like tea. My cat is called Pixel.';

function setup(openError: 'launchFailed' | null = null) {
  const s = { opened: [] as string[], clipboard: 'before', logs: [] as string[] };
  const transfer = new MemoryTransfer({
    open: async (id) => { s.opened.push(id); return openError; },
    writeClipboard: async (text) => { s.clipboard = text; },
    readClipboard: async () => s.clipboard,
    log: (line) => s.logs.push(line),
  });
  return { s, transfer };
}

test('the warning comes first: nothing opens and no text is taken before Proceed (#64)', async () => {
  const { s, transfer } = setup();
  assert.equal(transfer.step, null);
  await assert.rejects(transfer.proceed());
  await assert.rejects(transfer.openClaude());
  await transfer.begin('work', 'main');
  assert.equal(transfer.step, 'warning');
  assert.deepEqual(s.opened, []);
  await assert.rejects(transfer.openClaude());
  await assert.rejects(transfer.useParts([SECRET]));
  assert.equal(s.clipboard, 'before');
  // Proceed moves to step 1 (copy) without pulling Claude in front of the instructions.
  await transfer.proceed();
  assert.equal(transfer.step, 'copy');
  assert.deepEqual(s.opened, []);
  // Opening Claude on step 1 opens the source account on demand.
  assert.equal(await transfer.openClaude(), null);
  assert.deepEqual(s.opened, ['work']);
});

test('the text goes to the clipboard without stealing focus; Open Claude opens the target; Copy part puts it back (#64)', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await transfer.useParts([`  ${SECRET}\n`]);
  assert.equal(transfer.step, 'import');
  assert.equal(s.clipboard, SECRET);
  assert.deepEqual(s.opened, []);
  assert.equal(await transfer.openClaude(), null);
  assert.deepEqual(s.opened, ['main']);
  s.clipboard = 'something else';
  await transfer.copyPart(0);
  assert.equal(s.clipboard, SECRET);
});

test('an empty text is refused and step stays at copy', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await assert.rejects(transfer.useParts(['   ']));
  assert.equal(transfer.step, 'copy');
  assert.deepEqual(s.opened, []);
});

test('Done clears the text and the clipboard (only while it still holds the text)', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await transfer.useParts([SECRET]);
  await transfer.finish();
  assert.equal(transfer.step, null);
  assert.equal(s.clipboard, '');
  await assert.rejects(transfer.copyPart(0));

  const other = setup();
  await other.transfer.begin('work', 'main');
  await other.transfer.proceed();
  await other.transfer.useParts([SECRET]);
  other.s.clipboard = 'copied by the person later';
  await other.transfer.finish();
  assert.equal(other.s.clipboard, 'copied by the person later');
});

test('Cancel at any step clears everything', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await transfer.useParts([SECRET]);
  await transfer.cancel();
  assert.equal(transfer.step, null);
  assert.equal(s.clipboard, '');
  await transfer.cancel(); // twice is harmless
});

test('a failed open is reported and the step does not move on', async () => {
  const { transfer } = setup('launchFailed');
  await transfer.begin('work', 'main');
  await transfer.proceed();
  assert.equal(await transfer.openClaude(), 'launchFailed');
  assert.equal(transfer.step, 'copy');
  await transfer.useParts([SECRET]);
  assert.equal(await transfer.openClaude(), 'launchFailed');
  assert.equal(transfer.step, 'import');
});

test('the text never reaches the log', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await transfer.useParts([SECRET]);
  await transfer.copyPart(0);
  await transfer.finish();
  assert.ok(s.logs.length > 0);
  for (const line of s.logs) {
    assert.ok(!line.includes('tea') && !line.includes('Pixel'), line);
  }
});

test('the same account cannot be source and target', async () => {
  const { transfer } = setup();
  await assert.rejects(transfer.begin('main', 'main'));
});

test('parts: the first is on the clipboard, Copy part switches, Done clears whichever is there', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await transfer.useParts(['part one', 'part two']);
  assert.equal(s.clipboard, 'part one');
  await transfer.copyPart(1);
  assert.equal(s.clipboard, 'part two');
  await assert.rejects(transfer.copyPart(2));
  await assert.rejects(transfer.copyPart(-1));
  await transfer.finish();
  assert.equal(s.clipboard, '');
});

test('no part, an empty part or a part over the limit is refused', async () => {
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  await assert.rejects(transfer.useParts([]));
  await assert.rejects(transfer.useParts(['ok', ' ']));
  await assert.rejects(transfer.useParts(['ok', 'x'.repeat(MAX_MEMORY_CHARS + 1)]));
  assert.equal(s.clipboard, 'before');
  assert.equal(transfer.step, 'copy');
});

test('MAX_MEMORY_PARTS allows smaller re-splits and still rejects excessive part counts (#60)', async () => {
  assert.ok(MAX_MEMORY_PARTS >= 100, String(MAX_MEMORY_PARTS));
  const { s, transfer } = setup();
  await transfer.begin('work', 'main');
  await transfer.proceed();
  const many = Array.from({ length: 60 }, (_, i) => `part ${i + 1}`);
  await transfer.useParts(many);
  assert.equal(s.clipboard, 'part 1');
  await transfer.copyPart(59);
  assert.equal(s.clipboard, 'part 60');
  await transfer.cancel();

  await transfer.begin('work', 'main');
  await transfer.proceed();
  const tooMany = Array.from({ length: MAX_MEMORY_PARTS + 1 }, (_, i) => `part ${i + 1}`);
  await assert.rejects(transfer.useParts(tooMany));
});

test('replaceParts swaps the parts during import, puts part 1 on the clipboard, never logs text and clears on Done/Cancel (#60)', async () => {
  const { s, transfer } = setup();
  await assert.rejects(transfer.replaceParts(['a']));
  await transfer.begin('work', 'main');
  await assert.rejects(transfer.replaceParts(['a']));
  await transfer.proceed();
  await assert.rejects(transfer.replaceParts(['a']));

  await transfer.useParts(['initial part']);
  assert.equal(s.clipboard, 'initial part');

  await transfer.replaceParts([` ${SECRET} part A `, `${SECRET} part B`]);
  assert.equal(transfer.step, 'import');
  assert.equal(s.clipboard, `${SECRET} part A`);
  assert.deepEqual(s.opened, []);

  // Invalid replaceParts keeps the previous parts and clipboard intact.
  await assert.rejects(transfer.replaceParts([]));
  await assert.rejects(transfer.replaceParts(['ok', '   ']));
  await assert.rejects(transfer.replaceParts(['x'.repeat(MAX_MEMORY_CHARS + 1)]));
  assert.equal(s.clipboard, `${SECRET} part A`);

  await transfer.copyPart(1);
  assert.equal(s.clipboard, `${SECRET} part B`);

  for (const line of s.logs) {
    assert.ok(!line.includes('tea') && !line.includes('Pixel'), line);
  }

  await transfer.finish();
  assert.equal(s.clipboard, '');
  assert.equal(transfer.step, null);
});
