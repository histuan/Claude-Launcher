// What a card shows besides its name. Pure and DOM-free (the renderer and the tests both load it).
import type { Account } from './config.js';

/** Keys of strings.badges. */
export type CardBadge = 'main';

/** Main keeps its badge even after a rename: the badge follows the profile (no --user-data-dir), not the name. */
export function cardBadge(account: Account): CardBadge | null {
  return account.profileDir === null ? 'main' : null;
}

/** Keys of strings.status. */
export type CardStatus = 'running' | 'runningSignedOut' | 'hidden' | 'checking' | 'signedOut';

/**
 * The status line of a card. Running: from the last known state (a running account is never read: its cookie
 * database is locked). Closed: "Checking…" while its cookie database is read again, else "Not signed in" if so
 * (0.5.0: here, not in the e-mail line, which now always shows the typed e-mail).
 */
export function cardStatus(running: boolean, signedOut: boolean, checking = false, hidden = false): CardStatus | null {
  if (running) return signedOut ? 'runningSignedOut' : hidden ? 'hidden' : 'running';
  if (checking) return 'checking';
  return signedOut ? 'signedOut' : null;
}

const AGO = [['minute', 60_000], ['hour', 3_600_000], ['day', 86_400_000], ['week', 604_800_000], ['month', 2_629_800_000], ['year', 31_557_600_000]] as const;
export type AgoUnit = typeof AGO[number][0];

/** How long ago, in the largest unit that fits: [2, 'hour']. Null = less than a minute, or a clock that went back. */
export function ago(then: number, now: number): [number, AgoUnit] | null {
  const past = now - then;
  const fit = AGO.findLast(([, ms]) => past >= ms);
  return fit ? [Math.floor(past / fit[1]), fit[0]] : null;
}

/** What a person can pick for a card (1.4.0), besides the launcher's own color. */
export const CARD_COLORS = ['blue', 'green', 'yellow', 'purple', 'teal'] as const;
export type CardColor = typeof CARD_COLORS[number];
