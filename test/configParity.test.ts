// Parity tests between TypeScript parseConfig and the shared fixtures also read by Rust tests (src-tauri/src/store.rs).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { parseConfig, type LauncherConfig } from '../src/core/config.js';

interface ConfigFixture {
  name: string;
  input: unknown;
  expected?: LauncherConfig;
  expectError?: boolean;
}

const FIXTURES_DIR = path.resolve('test/fixtures/config');

test('TypeScript parseConfig matches every shared config fixture in test/fixtures/config/', () => {
  const files = readdirSync(FIXTURES_DIR).filter((f) => f.endsWith('.json')).sort();
  assert.ok(files.length > 0, 'expected shared fixtures in test/fixtures/config/');

  for (const file of files) {
    const fixture = JSON.parse(readFileSync(path.join(FIXTURES_DIR, file), 'utf8')) as ConfigFixture;
    if (fixture.expectError) {
      assert.throws(() => parseConfig(fixture.input), `${file} (${fixture.name}) should throw`);
      continue;
    }
    const parsed = parseConfig(fixture.input);
    assert.deepEqual(parsed, fixture.expected, `${file} (${fixture.name}) mismatch`);
    // Round-trip: serializing and re-parsing produces the exact same config.
    const serialized = `${JSON.stringify(parsed, null, 2)}\n`;
    assert.deepEqual(parseConfig(JSON.parse(serialized)), fixture.expected, `${file} round-trip mismatch`);
  }
});
