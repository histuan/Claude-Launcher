// "Copy diagnostics" (0.7.0): a plain-text report for a bug report. Nothing personal: no e-mail, no account (real)
// name, no Windows or greeting name, no real user folder (written as %LOCALAPPDATA% / %APPDATA% / %USERPROFILE%), no
// token, cookie or memory text. Card labels are the only names shown. Pure: main.ts gathers the inputs.
import type { ClaudeCheck } from './config.js';

export interface DiagnosticsAccount {
  /** Card label as shown (Main's default text when it has none). */
  label: string;
  /** The card's last known state; unknown = the sign-in signals were not sure (1.0.1). */
  state: 'signedIn' | 'signedOut' | 'checking' | 'unknown';
  running: boolean;
}

export interface DiagnosticsInput {
  createdAt: Date;
  launcherVersion: string;
  /** null = Claude not found or its version unknown. */
  claudeVersion: string | null;
  windowsVersion: string;
  accounts: DiagnosticsAccount[];
  /** Cached paths (config): written with environment variables instead of the real folders. */
  paths: { claudeExe: string | null; mainProfile: string | null; extraProfiles: string; log: string };
  /** The whole sign-in-timings.log (only its last lines are used); '' when missing. */
  log: string;
  env: { LOCALAPPDATA?: string; APPDATA?: string; USERPROFILE?: string; USERNAME?: string };
  /** Every personal text known to the launcher (e-mails, real names, Windows and greeting names): removed. */
  personal: (string | null | undefined)[];
  /** The last self-check after a Claude update (null = never run). */
  claudeCheck: ClaudeCheck | null;
  /** Every signed-in card flipped at once after a Claude update. */
  detectionUnsure: boolean;
  /** Started with --simulate-claude-change. */
  simulated: boolean;
}

export interface DiagnosticsText {
  title: string;
  created: string;
  launcher: string;
  claude: string;
  unknown: string;
  windows: string;
  accounts: (count: number, signedIn: number) => string;
  states: Record<DiagnosticsAccount['state'], string>;
  running: string;
  paths: string;
  claudeExe: string;
  mainProfile: string;
  extraProfiles: string;
  logFile: string;
  notCached: string;
  logTail: (lines: number) => string;
  emptyLog: string;
  selfCheck: string;
  checkOk: (claude: string) => string;
  checkFailed: (claude: string, failed: string) => string;
  checkNotRun: string;
  unsure: string;
  simulated: string;
}

export const DIAGNOSTICS_LOG_LINES = 50;

const EMAIL = /[^\s@<>()[\]"',;:]+@[^\s@<>()[\]"',;:]+\.[^\s@<>()[\]"',;:]+/g;
/** Long opaque values (a token or a cookie value, should one ever reach a log). */
const LONG_VALUE = /[A-Za-z0-9_-]{48,}/g;

const escapeRegExp = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** A folder in either slash style, case-insensitive (Windows paths), only at a path boundary. */
function folderPattern(dir: string): RegExp {
  const trimmed = dir.replace(/[\\/]+$/, '');
  const body = trimmed.split(/[\\/]+/).map(escapeRegExp).join('[\\\\/]+');
  return new RegExp(`${body}(?![\\p{L}\\p{N}])`, 'giu');
}

const plain = (s: string): string => s.normalize('NFKD').replace(/\p{M}/gu, '');

/** Words of the report itself, never hidden alone: of a person called "Claude Doe", "Doe" and the whole name are. */
const REPORT_WORDS = /^(claude|windows|launcher|main|accounts?|profiles?|home|users?|data|program|files|log|app|open|check|card)$/i;

/** Names as whole words (letters and digits around them do not count), in any case, with or without the accents. */
function hideNames(text: string, names: string[]): string {
  // "John Doe" can show up as "John" alone. Two letters is too short for a part: "de", "da".
  const whole = names.map(plain).filter((n) => n.length >= 2);
  const parts = whole.flatMap((n) => n.split(/[^\p{L}\p{N}]+/u)).filter((p) => p.length >= 3);
  const words = [...new Set([...whole, ...parts])]
    .filter((w) => !REPORT_WORDS.test(w))
    .sort((a, b) => b.length - a.length)
    .map((w) => [...w].map((c) => `${escapeRegExp(c)}\\p{M}*`).join(''));
  if (words.length === 0) return text;
  // What is already a placeholder is matched first and stays: a person can be called "Name".
  const pattern = new RegExp(`(<e-mail>|%(?:LOCALAPPDATA|APPDATA|USERPROFILE)%)|(?<![\\p{L}\\p{M}\\p{N}])(?:${words.join('|')})(?![\\p{L}\\p{M}\\p{N}])`, 'giu');
  return text.normalize('NFD').replace(pattern, (_, placeholder?: string) => placeholder ?? '<name>').normalize('NFC');
}

/**
 * Removes everything personal from a text: user folders become environment variables (the deepest first, so
 * %LOCALAPPDATA% wins over %USERPROFILE%), e-mails, known names and the Windows user name become placeholders.
 */
export function redact(text: string, env: DiagnosticsInput['env'], personal: DiagnosticsInput['personal']): string {
  let out = text.normalize('NFC');
  const folders = (['LOCALAPPDATA', 'APPDATA', 'USERPROFILE'] as const)
    .map((name) => ({ name, dir: env[name]?.trim().normalize('NFC') ?? '' }))
    .filter((f) => f.dir.length > 3) // never a bare drive such as "C:\"
    .sort((a, b) => b.dir.length - a.dir.length);
  for (const { name, dir } of folders) out = out.replace(folderPattern(dir), `%${name}%`);
  out = out.replace(EMAIL, '<e-mail>');
  const names = [...personal, env.USERNAME].map((p) => (p ?? '').replace(EMAIL, ' ').trim());
  return hideNames(out, names).replace(LONG_VALUE, '<value>');
}

/** The report. Account labels are kept (only e-mails are removed from them); every other line is redacted. */
export function buildDiagnostics(input: DiagnosticsInput, text: DiagnosticsText): string {
  const clean = (s: string): string => redact(s, input.env, input.personal);
  const signedIn = input.accounts.filter((a) => a.state === 'signedIn').length;
  const tail = input.log.split(/\r?\n/).filter((l) => l.trim() !== '').slice(-DIAGNOSTICS_LOG_LINES);
  const path = (p: string | null): string => (p ? clean(p) : text.notCached);
  const check = input.claudeCheck;
  const lines = [
    text.title,
    `${text.created}: ${input.createdAt.toISOString()}`,
    `${text.launcher}: ${clean(input.launcherVersion)}`,
    `${text.claude}: ${input.claudeVersion ? clean(input.claudeVersion) : text.unknown}`,
    `${text.windows}: ${clean(input.windowsVersion)}`,
    `${text.selfCheck}: ${check ? (check.failed.length ? text.checkFailed(check.version ?? text.unknown, check.failed.join(', '))
      : text.checkOk(check.version ?? text.unknown)) : text.checkNotRun}`,
    ...(input.detectionUnsure ? [text.unsure] : []),
    ...(input.simulated ? [text.simulated] : []),
    '',
    text.accounts(input.accounts.length, signedIn),
    ...input.accounts.map((a) => `- ${a.label.replace(EMAIL, '<e-mail>')}: ${text.states[a.state]}${a.running ? `, ${text.running}` : ''}`),
    '',
    `${text.paths}:`,
    `- ${text.claudeExe}: ${path(input.paths.claudeExe)}`,
    `- ${text.mainProfile}: ${path(input.paths.mainProfile)}`,
    `- ${text.extraProfiles}: ${path(input.paths.extraProfiles)}`,
    `- ${text.logFile}: ${path(input.paths.log)}`,
    '',
    `${text.logTail(tail.length)}:`,
    ...(tail.length ? tail.map(clean) : [text.emptyLog]),
  ];
  return `${lines.join('\n')}\n`;
}
