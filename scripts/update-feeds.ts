// The two files that tell an installed launcher about a new version, both pointing at the same installer:
// - latest.json, read by the Tauri launcher (1.1.0 on);
// - latest.yml, read by the updater of 1.0.x.
// Usage: node scripts/update-feeds.ts <folder with the built installer and its .sig> <output folder> <version> <download URL> <public key>
// The key is the `pubkey` the app was built with. A release signed with another one would be refused by every launcher
// installed from it on, so the signature is checked here first, the same way they do.
import { createHash, createPublicKey, verify } from 'node:crypto';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

const [from, to, version, url, publicKey] = process.argv.slice(2);
if (!from || !to || !version || !url || !publicKey) {
  throw new Error('Usage: update-feeds.ts <built folder> <output folder> <version> <download URL> <public key>');
}
if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error(`Not a version: ${version}`);

const built = readdirSync(from).filter((f) => f.endsWith('.exe') && f.includes(`_${version}_`));
if (built.length !== 1) throw new Error(`Expected one installer of ${version} in ${from}, found ${built.length}`);
const installer = readFileSync(path.join(from, built[0]!));
const signature = readFileSync(path.join(from, `${built[0]}.sig`), 'utf8').trim();

/** Line 2 of a minisign file: 2 bytes of algorithm, 8 of key id, then the key or the signature. */
const payload = (base64: string): Buffer => Buffer.from(Buffer.from(base64, 'base64').toString('utf8').split('\n')[1] ?? '', 'base64');
const key = payload(publicKey);
const signed = payload(signature);
const ed25519 = Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), key.subarray(10)]);
if (
  signed.subarray(0, 2).toString() !== 'ED' || !signed.subarray(2, 10).equals(key.subarray(2, 10))
  || !verify(null, createHash('blake2b512').update(installer).digest(), createPublicKey({ key: ed25519, format: 'der', type: 'spki' }), signed.subarray(10))
) throw new Error('The installer is not signed with the key the app trusts');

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
