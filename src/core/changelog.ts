// Changelog parser and "What's new" show-once decision (1.0.3). Pure functions, plain text output only.
import { isNewerVersion } from './version.js';

export interface ChangelogGroup {
  heading: string;
  items: string[];
}

export interface ChangelogEntry {
  version: string;
  date: string;
  beta: boolean;
  current: boolean;
  highlights: string[];
  details: ChangelogGroup[];
}

const normalizeVersion = (version: string): string => version.trim().replace(/^v/i, '');

const isBeta = (version: string): boolean => /^0\./.test(version) || version.includes('-');

/** Plain text only: strips backticks, **bold** and Markdown link URLs; HTML stays literal text. */
function stripInline(raw: string): string {
  return raw.replace(/`([^`]+)`|([^`]+)/g, (_m, code: string | undefined, text: string | undefined) => {
    if (code !== undefined) return code;
    return (text ?? '')
      .replace(/!?\[([^\]]*)\]\((?:[^()]*|\([^()]*\))*\)/g, '$1')
      .replace(/\*\*(.+?)\*\*/g, '$1');
  });
}

/**
 * Parses Keep a Changelog Markdown into plain-text entries (newest first as in the file).
 * Skips [Unreleased], stops at footer link references, and falls back to the first 3 items when Highlights is absent.
 */
export function parseChangelog(text: string, currentVersion: string): ChangelogEntry[] {
  const normCurrent = normalizeVersion(currentVersion);
  const entries: ChangelogEntry[] = [];
  let draft: { version: string; date: string; highlights: string[]; details: ChangelogGroup[] } | null = null;
  let skipping = false;
  let groupItems: string[] | null = null;
  let hasNested = false;

  const flush = (): void => {
    if (!draft) return;
    const details = draft.details.filter((g) => g.items.length > 0);
    const highlights = draft.highlights.length > 0
      ? draft.highlights
      : details.flatMap((g) => g.items).slice(0, 3);
    entries.push({
      version: draft.version,
      date: draft.date,
      beta: isBeta(draft.version),
      current: draft.version === normCurrent,
      highlights,
      details,
    });
    draft = null;
  };

  for (const line of text.split(/\r?\n/)) {
    if (/^\[[^\]]+\]:\s+\S/.test(line)) break;

    const versionMatch = /^## \[([^\]]+)\](?:\s*-\s*(.*))?$/.exec(line);
    if (versionMatch) {
      flush();
      const version = normalizeVersion(versionMatch[1]!);
      if (version.toLowerCase() === 'unreleased') {
        skipping = true;
        groupItems = null;
        hasNested = false;
        continue;
      }
      skipping = false;
      groupItems = null;
      hasNested = false;
      draft = { version, date: (versionMatch[2] ?? '').trim(), highlights: [], details: [] };
      continue;
    }

    if (skipping || !draft) continue;

    const groupMatch = /^###\s+(.+)$/.exec(line);
    if (groupMatch) {
      const heading = stripInline(groupMatch[1]!.trim());
      if (heading.toLowerCase() === 'highlights') {
        groupItems = draft.highlights;
      } else {
        const group: ChangelogGroup = { heading, items: [] };
        draft.details.push(group);
        groupItems = group.items;
      }
      hasNested = false;
      continue;
    }

    if (!groupItems || !line.trim()) continue;

    const topBullet = /^[-*]\s+(.*)$/.exec(line);
    if (topBullet) {
      const item = stripInline(topBullet[1]!.trim());
      if (item) {
        groupItems.push(item);
        hasNested = false;
      }
      continue;
    }

    const nestedBullet = /^\s+[-*]\s+(.*)$/.exec(line);
    if (nestedBullet) {
      const sub = stripInline(nestedBullet[1]!.trim());
      if (!sub) continue;
      if (groupItems.length === 0) {
        groupItems.push(sub);
        hasNested = false;
      } else {
        const idx = groupItems.length - 1;
        const prev = groupItems[idx]!;
        const sep = !hasNested && prev.endsWith(':') ? ' ' : '; ';
        groupItems[idx] = `${prev}${sep}${sub}`;
        hasNested = true;
      }
      continue;
    }

    const continuation = /^\s+(\S.*)$/.exec(line);
    if (continuation && groupItems.length > 0) {
      const cont = stripInline(continuation[1]!.trim());
      const idx = groupItems.length - 1;
      groupItems[idx] = `${groupItems[idx]!} ${cont}`;
    }
  }

  flush();
  return entries;
}

/**
 * Decides which changelog versions to show in the automatic "What's new" dialog (newest first).
 * Returns versions between lastSeen (exclusive) and current (inclusive), or [] when nothing should open.
 */
export function whatsNewToShow(
  lastSeen: string | null,
  current: string,
  updated: boolean,
  entries: readonly ChangelogEntry[],
): ChangelogEntry[] {
  const normCurrent = normalizeVersion(current);
  const currentIdx = entries.findIndex((e) => e.version === normCurrent);
  if (currentIdx === -1) return [];

  if (lastSeen === null) return updated ? [entries[currentIdx]!] : [];

  const normLastSeen = normalizeVersion(lastSeen);
  if (normLastSeen === normCurrent) return [];

  const lastSeenIdx = entries.findIndex((e) => e.version === normLastSeen);
  if (lastSeenIdx !== -1) return lastSeenIdx <= currentIdx ? [] : entries.slice(currentIdx, lastSeenIdx);

  if (!isNewerVersion(normCurrent, normLastSeen)) return [];
  return entries.slice(currentIdx).filter((e) => isNewerVersion(e.version, normLastSeen));
}

/** Lazily reads and parses the changelog once on demand. A missing or unreadable file gives [] with no error. */
export function createChangelogReader(
  readText: () => Promise<string>,
  currentVersion: string,
  onError?: (err: unknown) => void,
): () => Promise<ChangelogEntry[]> {
  let cached: Promise<ChangelogEntry[]> | null = null;
  return () => {
    if (!cached) {
      cached = readText()
        .then((text) => parseChangelog(text, currentVersion))
        .catch((err: unknown) => {
          onError?.(err);
          return [];
        });
    }
    return cached;
  };
}
