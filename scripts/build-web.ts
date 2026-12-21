// Assembles out/web/ for Tauri: renderer assets, bundled fonts, only the core/ modules reachable from app.js
// and tauriBridge.js, tauri.css, and a transformed index.html (strict replacements: never fails silently).
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { isBuiltin } from 'node:module';
import path from 'node:path';

function parseArgs(argv: string[]): { srcDir: string; outDir: string; tauriCss: string } {
  let srcDir = 'out/src';
  let outDir = 'out/web';
  let tauriCss = 'src/renderer/tauri.css';
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--src' && argv[i + 1]) srcDir = argv[++i]!;
    else if (arg === '--out' && argv[i + 1]) outDir = argv[++i]!;
    else if (arg === '--tauri-css' && argv[i + 1]) tauriCss = argv[++i]!;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  return { srcDir: path.resolve(srcDir), outDir: path.resolve(outDir), tauriCss: path.resolve(tauriCss) };
}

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

function collectReachableModules(entries: string[]): Set<string> {
  const queue = entries.map((e) => path.resolve(e));
  const visited = new Set<string>();
  while (queue.length > 0) {
    const file = queue.shift()!;
    if (visited.has(file)) continue;
    if (!existsSync(file)) throw new Error(`Missing compiled module: ${file} (run npm run build first)`);
    visited.add(file);
    const source = readFileSync(file, 'utf8');
    for (const specifier of extractSpecifiers(source)) {
      if (specifier.startsWith('node:') || isBuiltin(specifier)) {
        throw new Error(`Node built-in import "${specifier}" is not allowed in web bundle (${file})`);
      }
      if (specifier.startsWith('./') || specifier.startsWith('../')) {
        queue.push(path.resolve(path.dirname(file), specifier));
      }
    }
  }
  return visited;
}

function replaceOnce(html: string, pattern: RegExp, replacement: string, label: string): string {
  const matches = [...html.matchAll(pattern)];
  if (matches.length !== 1) {
    throw new Error(`Expected 1 match for ${label} in index.html, found ${matches.length}`);
  }
  return html.replace(pattern, replacement);
}

function transformIndexHtml(html: string): string {
  const eol = html.includes('\r\n') ? '\r\n' : '\n';
  let out = html;
  out = replaceOnce(
    out,
    /^[ \t]*<meta http-equiv="Content-Security-Policy"[^>]*>\r?\n/gm,
    '',
    'CSP meta tag',
  );
  out = replaceOnce(
    out,
    /^([ \t]*)<link rel="stylesheet" href="styles\.css">/gm,
    `$1<link rel="stylesheet" href="styles.css">${eol}$1<link rel="stylesheet" href="tauri.css">`,
    'styles.css link',
  );
  out = replaceOnce(
    out,
    /^([ \t]*)<script type="module" src="app\.js"><\/script>/gm,
    `$1<script type="module" src="tauriBridge.js"></script>${eol}$1<script type="module" src="app.js"></script>`,
    'app.js script tag',
  );
  out = replaceOnce(
    out,
    /<header class="titlebar">/g,
    '<header class="titlebar" hidden>',
    'titlebar header',
  );
  return out;
}

const { srcDir, outDir, tauriCss } = parseArgs(process.argv.slice(2));
const rendererSrc = path.join(srcDir, 'renderer');
const coreSrc = path.join(srcDir, 'core');

for (const required of [
  path.join(rendererSrc, 'index.html'),
  path.join(rendererSrc, 'app.js'),
  path.join(rendererSrc, 'tauriBridge.js'),
  tauriCss,
]) {
  if (!existsSync(required)) throw new Error(`Missing required file: ${required}`);
}

const reachable = collectReachableModules([
  path.join(rendererSrc, 'app.js'),
  path.join(rendererSrc, 'tauriBridge.js'),
]);

const corePrefix = `${coreSrc}${path.sep}`;
const coreModules = [...reachable].filter((file) => file.startsWith(corePrefix));
if (coreModules.length === 0) {
  throw new Error('No core/ modules found in renderer module graph');
}

rmSync(outDir, { recursive: true, force: true });
mkdirSync(path.join(outDir, 'core'), { recursive: true });
cpSync(rendererSrc, path.join(outDir, 'renderer'), { recursive: true });
cpSync(tauriCss, path.join(outDir, 'renderer', 'tauri.css'));

for (const file of coreModules) {
  const rel = path.relative(coreSrc, file);
  const dest = path.join(outDir, 'core', rel);
  mkdirSync(path.dirname(dest), { recursive: true });
  cpSync(file, dest);
}

const htmlPath = path.join(outDir, 'renderer', 'index.html');
writeFileSync(htmlPath, transformIndexHtml(readFileSync(htmlPath, 'utf8')));
