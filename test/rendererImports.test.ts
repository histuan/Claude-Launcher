// Guard R2a: every module reachable from the compiled renderer entry point (out/src/renderer/app.js)
// must be browser-safe with zero Node.js built-in imports (applies to Electron sandbox and WebView2 / Tauri).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { walkModuleGraph } from '../scripts/moduleGraph.js';

test('renderer module graph (out/src/renderer/app.js) has zero Node built-in imports', () => {
  const entry = path.resolve('out/src/renderer/app.js');
  const { visited, violations } = walkModuleGraph(entry);
  assert.ok(visited.length > 5, `expected to walk the renderer graph, only visited ${visited.length} files`);
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'memories.js'))), 'expected core/memories.js in graph');
  assert.ok(visited.some((f) => f.endsWith(path.join('renderer', 'strings.js'))), 'expected renderer/strings.js in graph');
  assert.deepEqual(violations, []);
});

test('Tauri bridge module graph (out/src/renderer/tauriBridge.js) has zero Node built-in imports', () => {
  const entry = path.resolve('out/src/renderer/tauriBridge.js');
  const { visited, violations } = walkModuleGraph(entry);
  assert.ok(visited.length >= 3, `expected to walk the Tauri bridge graph, only visited ${visited.length} files`);
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'changelog.js'))), 'expected core/changelog.js in graph');
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'diagnostics.js'))), 'expected core/diagnostics.js in graph');
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'signIn.js'))), 'expected core/signIn.js in graph');
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'version.js'))), 'expected core/version.js in graph');
  assert.deepEqual(violations, []);
});

test('guard detects a transitive node:path or bare fs import in a fixture graph', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'renderer-guard-'));
  try {
    const entry = path.join(dir, 'entry.js');
    const helper = path.join(dir, 'helper.js');
    const nested = path.join(dir, 'nested.js');
    writeFileSync(entry, "import { x } from './helper.js';\nconsole.log(x);\n");
    writeFileSync(helper, "export { y as x } from './nested.js';\nimport path from 'node:path';\nexport const p = path.sep;\n");
    writeFileSync(nested, "import fs from 'fs';\nexport const y = fs;\n");

    const { visited, violations } = walkModuleGraph(entry);
    assert.equal(visited.length, 3);
    assert.deepEqual(
      violations.map((v) => [path.basename(v.file), v.specifier]),
      [['helper.js', 'node:path'], ['nested.js', 'fs']],
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
