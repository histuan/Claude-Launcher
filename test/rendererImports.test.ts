// Guard R2a: every module reachable from the compiled renderer entry point (out/src/renderer/app.js)
// must be browser-safe with zero Node.js built-in imports (applies to Electron sandbox and WebView2 / Tauri).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { isBuiltin } from 'node:module';
import { tmpdir } from 'node:os';
import path from 'node:path';

interface BuiltinImport {
  file: string;
  specifier: string;
}

/** Strips JS comments (while keeping string literals intact) so commented-out imports are ignored. */
function stripComments(source: string): string {
  let out = '';
  let i = 0;
  while (i < source.length) {
    const ch = source[i]!;
    const next = source[i + 1];
    if (ch === '\'' || ch === '"' || ch === '`') {
      const quote = ch;
      out += ch;
      i++;
      while (i < source.length) {
        const c = source[i]!;
        out += c;
        i++;
        if (c === '\\' && i < source.length) {
          out += source[i]!;
          i++;
        } else if (c === quote) {
          break;
        }
      }
    } else if (ch === '/' && next === '/') {
      i += 2;
      while (i < source.length && source[i] !== '\n') i++;
    } else if (ch === '/' && next === '*') {
      i += 2;
      while (i < source.length && !(source[i] === '*' && source[i + 1] === '/')) i++;
      i += 2;
    } else {
      out += ch;
      i++;
    }
  }
  return out;
}

/** Extracts static ES module import/export specifiers and dynamic import() string literals. */
function extractSpecifiers(source: string): string[] {
  const clean = stripComments(source);
  const specifiers: string[] = [];
  const patterns = [
    /(?:^|[;\n])\s*import\s+(?:[\s\S]*?\s+from\s+)?['"]([^'"]+)['"]/g,
    /(?:^|[;\n])\s*export\s+(?:\*|\{[\s\S]*?\})\s+from\s+['"]([^'"]+)['"]/g,
    /\bimport\s*\(\s*['"]([^'"]+)['"]\s*\)/g,
  ];
  for (const re of patterns) {
    for (const match of clean.matchAll(re)) specifiers.push(match[1]!);
  }
  return specifiers;
}

/** Walks every relative import reachable from `entryFile` and reports any Node built-in import. */
function findNodeBuiltins(entryFile: string): { visited: string[]; violations: BuiltinImport[] } {
  const start = path.resolve(entryFile);
  const queue = [start];
  const visited = new Set<string>();
  const violations: BuiltinImport[] = [];

  while (queue.length > 0) {
    const file = queue.shift()!;
    if (visited.has(file)) continue;
    visited.add(file);
    const source = readFileSync(file, 'utf8');
    for (const specifier of extractSpecifiers(source)) {
      if (specifier.startsWith('node:') || isBuiltin(specifier)) {
        violations.push({ file, specifier });
      } else if (specifier.startsWith('./') || specifier.startsWith('../')) {
        queue.push(path.resolve(path.dirname(file), specifier));
      }
    }
  }
  return { visited: [...visited], violations };
}

test('renderer module graph (out/src/renderer/app.js) has zero Node built-in imports', () => {
  const entry = path.resolve('out/src/renderer/app.js');
  const { visited, violations } = findNodeBuiltins(entry);
  assert.ok(visited.length > 5, `expected to walk the renderer graph, only visited ${visited.length} files`);
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'memories.js'))), 'expected core/memories.js in graph');
  assert.ok(visited.some((f) => f.endsWith(path.join('renderer', 'strings.js'))), 'expected renderer/strings.js in graph');
  assert.deepEqual(violations, []);
});

test('Tauri bridge module graph (out/src/renderer/tauriBridge.js) has zero Node built-in imports', () => {
  const entry = path.resolve('out/src/renderer/tauriBridge.js');
  const { visited, violations } = findNodeBuiltins(entry);
  assert.ok(visited.length >= 3, `expected to walk the Tauri bridge graph, only visited ${visited.length} files`);
  assert.ok(visited.some((f) => f.endsWith(path.join('core', 'changelog.js'))), 'expected core/changelog.js in graph');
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

    const { visited, violations } = findNodeBuiltins(entry);
    assert.equal(visited.length, 3);
    assert.deepEqual(
      violations.map((v) => [path.basename(v.file), v.specifier]),
      [['helper.js', 'node:path'], ['nested.js', 'fs']],
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
