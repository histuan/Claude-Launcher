// "Receive memories from…" (Phase 5.1): a guided copy and paste, not a transfer. Memories live on Anthropic's
// servers and there is no official API, so the person copies them in one account and imports them in another.
import type { Account } from './config.js';

/**
 * Estimate of what Claude's memory import accepts in one paste (~40,000 characters). Claude does not document its
 * real limit (and may count tokens rather than characters), so step 2 lets the person split smaller if refused.
 */
export const MAX_MEMORY_CHARS = 40_000;

/** A 2 MB export split at 40,000 characters needs ~52 parts, and smaller re-splits can multiply that; capped at 200. */
export const MAX_MEMORY_PARTS = 200;

export type MemoryTextError = 'empty' | 'tooLong';

/**
 * Accounts offered as the source: every other signed-in account (Main counts as signed in; an account still being
 * checked does not). A signed-out target gets none: it could not import.
 */
export function memorySources(
  accounts: Account[], targetId: string, cards: { signedOut: string[]; checking: string[] },
): Account[] {
  // Main = profileDir null (config.ts isMain is not imported: config.ts needs node:path, the window cannot load it).
  const signedIn = (a: Account): boolean => a.profileDir === null || (!cards.signedOut.includes(a.id) && !cards.checking.includes(a.id));
  const target = accounts.find((a) => a.id === targetId);
  if (!target || !signedIn(target)) return [];
  return accounts.filter((a) => a !== target && signedIn(a));
}

/** One Markdown file of Claude's memory export, its path without the claude-memory-<date>/ folder. */
export interface MemoryFile {
  path: string;
  text: string;
}

/**
 * Project memories (projects/…) start unchecked: imported, they would land in the other account's general memory.
 * Everything else starts checked.
 */
export function checkedByDefault(path: string): boolean {
  return !path.startsWith('projects/');
}

/** Files grouped by folder ('' = top level, first), folders and files in path order. */
export function memoryFolders(files: MemoryFile[]): { folder: string; files: MemoryFile[] }[] {
  const folderOf = (f: MemoryFile): string => (f.path.includes('/') ? f.path.slice(0, f.path.lastIndexOf('/')) : '');
  const byPath = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);
  const groups = new Map<string, MemoryFile[]>();
  for (const f of [...files].sort((a, b) => byPath(a.path, b.path))) {
    const folder = folderOf(f);
    groups.set(folder, [...(groups.get(folder) ?? []), f]);
  }
  return [...groups.entries()].sort(([a], [b]) => byPath(a, b)).map(([folder, list]) => ({ folder, files: list }));
}

/** A file as it appears in the text: a heading with its path, then its content. */
export const memorySection = (file: MemoryFile): string => `# ${file.path}\n\n${file.text}`;

const SEPARATOR = '\n\n';

export const joinMemoryFiles = (files: MemoryFile[]): string => files.map(memorySection).join(SEPARATOR);

export type MemorySplit = { parts: string[] } | { error: 'empty' } | { error: 'fileTooLong'; path: string };

export type MemorySmallerSplit =
  | { max: number; parts: string[] }
  | { max: number; error: 'empty' }
  | { max: number; error: 'fileTooLong'; path: string };

/**
 * Parts of whole files (in the given order), each at most `max` characters, for one Start import each. A file is
 * never cut: one that alone is over the limit is reported instead.
 */
export function splitMemoryParts(files: MemoryFile[], max = MAX_MEMORY_CHARS): MemorySplit {
  if (files.length === 0) return { error: 'empty' };
  const parts: string[] = [];
  let current = '';
  for (const file of files) {
    const section = memorySection(file);
    if (section.length > max) return { error: 'fileTooLong', path: file.path };
    if (current && current.length + SEPARATOR.length + section.length > max) {
      parts.push(current);
      current = section;
    } else {
      current = current ? current + SEPARATOR + section : section;
    }
  }
  parts.push(current);
  return { parts };
}

/**
 * The files from part `part` (0-based) onward, grouped exactly as splitMemoryParts groups them at `max`. Step 2 uses it
 * to split only what is left, so parts already imported are not offered again (#60).
 */
export function filesFromPart(files: MemoryFile[], max: number, part: number): MemoryFile[] {
  let index = 0;
  let length = 0;
  for (let i = 0; i < files.length; i++) {
    const size = memorySection(files[i]!).length;
    if (length && length + SEPARATOR.length + size > max) {
      index++;
      length = size;
    } else {
      length = length ? length + SEPARATOR.length + size : size;
    }
    if (index === part) return files.slice(i);
  }
  return [];
}

/**
 * Re-splits whole files at half the current limit (repeating if a single halving would still produce the same part
 * count), never cutting a file. A single file over the new limit is reported as `fileTooLong`.
 */
export function splitMemorySmaller(files: MemoryFile[], currentMax: number): MemorySmallerSplit {
  if (files.length === 0) return { max: Math.max(1, Math.floor(currentMax / 2)), error: 'empty' };
  const current = splitMemoryParts(files, currentMax);
  const minParts = 'parts' in current ? current.parts.length : 0;
  let max = currentMax;
  while (max > 1) {
    max = Math.max(1, Math.floor(max / 2));
    const next = splitMemoryParts(files, max);
    if ('error' in next) return { max, ...next };
    if (next.parts.length > minParts) return { max, parts: next.parts };
  }
  const last = splitMemoryParts(files, 1);
  return 'error' in last ? { max: 1, ...last } : { max: 1, parts: last.parts };
}

export function checkMemoryText(text: string): { text: string } | { error: MemoryTextError } {
  const trimmed = text.trim();
  if (!trimmed) return { error: 'empty' };
  if (trimmed.length > MAX_MEMORY_CHARS) return { error: 'tooLong' };
  return { text: trimmed };
}
