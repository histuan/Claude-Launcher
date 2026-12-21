// Fixed sample data for UI tests (John Doe only, fixed version, fixed changelog, synthetic memory zips).
import { deflateRawSync } from 'node:zlib';
import type { ChangelogEntry, LauncherState } from '../src/core/api.js';
import type { Account } from '../src/core/config.js';
import { parseChangelog } from '../src/core/changelog.js';

export const FIXED_VERSION = '1.0.5';
export const FIXED_TIME = new Date('2026-11-11T14:00:00Z');
export const FIXED_RANDOM = 0.1;

const SAMPLE_PHOTO = 'data:image/svg+xml,' + encodeURIComponent(
  '<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">'
  + '<stop offset="0" stop-color="#5b8def"/><stop offset="1" stop-color="#9b5bef"/></linearGradient></defs>'
  + '<rect width="64" height="64" fill="url(#g)"/><circle cx="32" cy="26" r="11" fill="#fff"/><rect x="12" y="42" width="40" height="30" rx="15" fill="#fff"/></svg>',
);

function account(
  id: string,
  label: string | null,
  email: string | null,
  realName: string | null,
  profileDir: string | null,
  signedIn: boolean | null,
): Account {
  return { id, label, email, realName, photo: null, profileDir, signedIn };
}

export function createSampleState(overrides: Partial<LauncherState> = {}): LauncherState {
  return {
    defaultName: 'John',
    greetingName: null,
    accounts: [
      account('main', null, 'john.doe@email.com', 'John Doe', null, true),
      account('work', 'Work', 'john@company.example', 'John Doe', 'p1', true),
      account('personal', 'Personal', 'johnny.doe.the.second@longmail.example', null, 'p2', false),
      account('client', 'Client', 'jd@client.example', 'J. Doe', 'p3', null),
      account('studio', 'Studio projects 2026', null, null, 'p4', true),
    ],
    photos: { client: SAMPLE_PHOTO },
    signedOut: ['personal'],
    checking: [],
    signInAvailable: true,
    simulated: false,
    signInLog: 'C:\\Users\\JohnDoe\\AppData\\Roaming\\claude-launcher\\sign-in-check.log',
    timingsLog: 'C:\\Users\\JohnDoe\\AppData\\Roaming\\claude-launcher\\sign-in-timings.log',
    signIn: null,
    version: FIXED_VERSION,
    ...overrides,
  };
}

// Fixed sample changelog so future releases to the real CHANGELOG.md never break reference screenshots.
const SAMPLE_CHANGELOG_MD = `# Changelog

## [1.0.5] - 2026-12-21

### Highlights
- Receive memories now lets you open Claude when you are ready and split large imports into smaller parts.
- Greetings vary by time of day without repeating back to back.
- The update dialog uses calmer titles while downloading or after a failure.

### Changed
- Receive memories uses a 40,000-character default limit per part and offers a step-2 re-split link.
- Running signed-out cards wrap their status pill cleanly before the menu button.

## [1.0.4] - 2026-12-06

### Highlights
- Added a "What's new" link in the bottom-right corner to review the full version history anytime.
- The post-update dialog highlights every version added since the last release you saw.

### Added
- Corner link next to Copy diagnostics and the version number.

## [1.0.3] - 2026-12-02

### Highlights
- Shows what changed once after an update, with links to GitHub release notes.
- Compact dialogs scroll internally at 720 x 480 while keeping action buttons visible.

### Fixed
- Avoided opening the What's new dialog on top of an active confirmation modal.

## [1.0.0] - 2026-11-20

### Highlights
- First stable release for Windows 10 and Windows 11.
- Separate profiles per account, custom photos, memory copy assistant and self-update.

### Added
- Signed-in detection across extra accounts without reading session cookies.

## [0.5.0] - 2026-11-05

### Highlights
- Account cards show email and account name above the Main badge.
- Added the guided Receive memories assistant.

### Changed
- Card height increased to 216 px for email and account name lines.

## [0.1.0] - 2026-10-26

### Highlights
- Initial beta build with the greeting, account cards and isolated Claude launch.

### Added
- Basic profile management for Main and extra accounts.
`;

export const SAMPLE_CHANGELOG: ChangelogEntry[] = parseChangelog(SAMPLE_CHANGELOG_MD, FIXED_VERSION);

interface ZipEntry {
  name: string;
  data: string;
}

/** Minimal deterministic zip builder for memory import tests (same format read by core/memoryZip.ts). */
function buildZipBase64(entries: readonly ZipEntry[]): string {
  const locals: Buffer[] = [];
  const centrals: Buffer[] = [];
  let offset = 0;
  for (const e of entries) {
    const raw = Buffer.from(e.data, 'utf8');
    const body = deflateRawSync(raw);
    const name = Buffer.from(e.name, 'utf8');
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt16LE(8, 8);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(name.length, 26);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(8, 10);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(raw.length, 24);
    central.writeUInt16LE(name.length, 28);
    central.writeUInt32LE(offset, 42);

    locals.push(local, name, body);
    centrals.push(central, name);
    offset += 30 + name.length + body.length;
  }
  const cd = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(cd.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, cd, end]).toString('base64');
}

export const SAMPLE_MEMORY_ZIP_BASE64 = buildZipBase64([
  { name: 'claude-memory-2026-11-11/preferences.md', data: 'Prefers concise answers and plain English examples.' },
  { name: 'claude-memory-2026-11-11/user.md', data: 'John Doe works on desktop software tools for Windows teams.' },
  { name: 'claude-memory-2026-11-11/topics/cooking.md', data: 'Enjoys sourdough bread and roasting coffee.' },
  { name: 'claude-memory-2026-11-11/topics/travel.md', data: 'Travels light with one backpack.' },
  { name: 'claude-memory-2026-11-11/projects/website/notes.md', data: 'Static site layout notes for Q4.' },
]);

function repeatLine(prefix: string, chars: number): string {
  const line = `${prefix}: sample memory notes for John Doe.\n`;
  return line.repeat(Math.ceil(chars / line.length)).slice(0, chars);
}

// 4 checked files (~13,500 chars each = ~54,000 total):
// - at 40,000 limit: 2 parts (2 files + 2 files)
// - after "Split into smaller parts" (20,000 limit): 4 parts (1 file each)
// - clicking split again (10,000 limit): triggers splitFileTooLong without cutting a file
export const LARGE_MEMORY_ZIP_BASE64 = buildZipBase64([
  { name: 'claude-memory-2026-11-11/about.md', data: repeatLine('About', 13_500) },
  { name: 'claude-memory-2026-11-11/topics/architecture.md', data: repeatLine('Architecture', 13_500) },
  { name: 'claude-memory-2026-11-11/topics/testing.md', data: repeatLine('Testing', 13_500) },
  { name: 'claude-memory-2026-11-11/topics/workflow.md', data: repeatLine('Workflow', 13_500) },
  { name: 'claude-memory-2026-11-11/projects/launch/notes.md', data: 'Project-only checklist.' },
]);
