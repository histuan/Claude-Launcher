// Shared ES module import-graph walker used by scripts/build-web.ts and test/rendererImports.test.ts.
// Runs directly under Node 24 type stripping (erasable syntax only) and compiles cleanly via tsc.
import { existsSync, readFileSync } from 'node:fs';
import { isBuiltin } from 'node:module';
import path from 'node:path';

export interface BuiltinImport {
  file: string;
  specifier: string;
}

export interface ModuleGraphResult {
  visited: string[];
  violations: BuiltinImport[];
}

/** Strips JS comments (while keeping string literals intact) so commented-out imports are ignored. */
export function stripComments(source: string): string {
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
export function extractSpecifiers(source: string): string[] {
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

/** Walks every relative import reachable from `entries` and reports visited files and Node built-in imports. */
export function walkModuleGraph(entries: string | readonly string[]): ModuleGraphResult {
  const list = typeof entries === 'string' ? [entries] : entries;
  const queue = list.map((entry) => path.resolve(entry));
  const visited = new Set<string>();
  const violations: BuiltinImport[] = [];

  while (queue.length > 0) {
    const file = queue.shift()!;
    if (visited.has(file)) continue;
    if (!existsSync(file)) throw new Error(`Missing compiled module: ${file} (run npm run build first)`);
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
