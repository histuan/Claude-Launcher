// Tests for scripts/build-web.ts: strict HTML transforms and minimal core bundle for Tauri.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

function runBuildWeb(srcDir: string, outDir: string): string {
  return execFileSync(
    process.execPath,
    ['scripts/build-web.ts', '--src', srcDir, '--out', outDir],
    { encoding: 'utf8', stdio: 'pipe' },
  );
}

test('build-web assembles out/web with minimal core modules, bridge before app.js, no CSP, tauri.css and hidden titlebar', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'build-web-ok-'));
  try {
    const outWeb = path.join(dir, 'web');
    runBuildWeb('out/src', outWeb);

    const html = readFileSync(path.join(outWeb, 'renderer', 'index.html'), 'utf8');
    assert.doesNotMatch(html, /http-equiv="Content-Security-Policy"/i, 'meta CSP must be removed');
    assert.match(html, /<link rel="stylesheet" href="styles\.css">\s*<link rel="stylesheet" href="tauri\.css">/);
    assert.match(html, /<script type="module" src="tauriBridge\.js"><\/script>\s*<script type="module" src="app\.js"><\/script>/);
    assert.match(html, /<header class="titlebar" hidden><span id="app-name"><\/span><\/header>/);

    assert.ok(existsSync(path.join(outWeb, 'renderer', 'tauri.css')), 'tauri.css copied to web output');
    assert.ok(existsSync(path.join(outWeb, 'renderer', 'tauriBridge.js')), 'tauriBridge.js copied to web output');
    assert.ok(existsSync(path.join(outWeb, 'renderer', 'fonts', 'inter', 'wght.css')), 'bundled fonts copied');

    const coreFiles = readdirSync(path.join(outWeb, 'core')).sort();
    assert.ok(coreFiles.includes('changelog.js'), 'changelog.js reachable from tauriBridge.js');
    assert.ok(coreFiles.includes('diagnostics.js'), 'diagnostics.js reachable from tauriBridge.js');
    assert.ok(coreFiles.includes('signIn.js'), 'signIn.js reachable from tauriBridge.js');
    assert.ok(coreFiles.includes('version.js'), 'version.js reachable from changelog.js');
    assert.ok(coreFiles.includes('memories.js'), 'memories.js reachable from app.js');
    assert.ok(!coreFiles.includes('config.js'), 'Node-only core/config.js must not be copied to web output');
    assert.ok(!coreFiles.includes('processes.js'), 'unused core/processes.js must not be copied to web output');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('build-web fails loudly if any expected marker in index.html is missing', () => {
  const markers: Array<[string, RegExp]> = [
    ['CSP meta tag', /<meta http-equiv="Content-Security-Policy"[^>]*>/],
    ['styles.css link', /<link rel="stylesheet" href="styles\.css">/],
    ['app.js script tag', /<script type="module" src="app\.js"><\/script>/],
    ['titlebar header', /<header class="titlebar">/],
  ];

  for (const [label, pattern] of markers) {
    const dir = mkdtempSync(path.join(tmpdir(), 'build-web-missing-'));
    try {
      const fakeSrc = path.join(dir, 'src');
      const outWeb = path.join(dir, 'web');
      cpSync('out/src', fakeSrc, { recursive: true });
      const htmlPath = path.join(fakeSrc, 'renderer', 'index.html');
      const original = readFileSync(htmlPath, 'utf8');
      const broken = original.replace(pattern, '');
      assert.notEqual(broken, original, `test setup failed to remove ${label}`);
      writeFileSync(htmlPath, broken);

      assert.throws(
        () => runBuildWeb(fakeSrc, outWeb),
        (err: unknown) => err instanceof Error && 'status' in err && (err as { status: number }).status !== 0,
        `build-web must fail when ${label} is missing`,
      );
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
});

test('copy-assets keeps tauri.css out of out/src/renderer (Electron installer unchanged)', () => {
  assert.equal(existsSync('out/src/renderer/tauri.css'), false, 'tauri.css must not be copied to out/src/renderer');
});
