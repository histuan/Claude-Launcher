// The two files that tell an installed launcher about a new version, both pointing at the same installer:
// - latest.json, read by the Tauri launcher (1.1.0 on);
// - latest.yml, read by the updater of 1.0.x.
// Usage: node scripts/update-feeds.ts <folder with the built installer and its .sig> <output folder> <version> <download URL>
import { createHash } from 'node:crypto';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const [from, to, version, url] = process.argv.slice(2);
if (!from || !to || !version || !url) throw new Error('Usage: update-feeds.ts <built folder> <output folder> <version> <download URL>');
if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error(`Not a version: ${version}`);

const built = readdirSync(from).filter((f) => f.endsWith('.exe') && f.includes(`_${version}_`));
if (built.length !== 1) throw new Error(`Expected one installer of ${version} in ${from}, found ${built.length}`);
const installer = readFileSync(path.join(from, built[0]!));
const signature = readFileSync(path.join(from, `${built[0]}.sig`), 'utf8').trim();

// 1.0.x and the README button know the installer by this name.
const name = `Claude-Launcher-Setup-${version}.exe`;
const sha512 = createHash('sha512').update(installer).digest('base64');
const date = new Date().toISOString();

mkdirSync(to, { recursive: true });
writeFileSync(path.join(to, name), installer);
writeFileSync(path.join(to, 'latest.json'), `${JSON.stringify({
  version,
  pub_date: date,
  platforms: { 'windows-x86_64': { signature, url: `${url.replace(/\/$/, '')}/${name}` } },
}, null, 2)}\n`);
writeFileSync(path.join(to, 'latest.yml'), `version: ${version}
files:
  - url: ${name}
    sha512: ${sha512}
    size: ${installer.length}
path: ${name}
sha512: ${sha512}
releaseDate: '${date}'
`);
console.log(`${name}: ${(installer.length / 1_000_000).toFixed(1)} MB`);
