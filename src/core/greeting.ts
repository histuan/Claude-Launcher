// Varied greetings by local time (Phase 8A, #32). Pure logic; the templates live in src/renderer/strings.ts.
export const GREETING_SLOTS = [
  'lateNight',
  'earlyMorning',
  'morning',
  'midday',
  'afternoon',
  'evening',
  'night',
] as const;

export type GreetingSlot = typeof GREETING_SLOTS[number];

export const NAME_TOKEN = '{name}';
export const RARE_GREETING_CHANCE = 1 / 200;
const CLASSIC_WEIGHT = 3;

export interface PickGreetingOptions {
  random?: () => number;
  last?: string | null;
  varied?: boolean;
}

/** Maps a local timestamp to one of the 7 time-of-day greeting slots. */
export function slotFor(date: Date = new Date()): GreetingSlot {
  const h = date.getHours();
  if (h < 5) return 'lateNight';
  if (h < 8) return 'earlyMorning';
  if (h < 12) return 'morning';
  if (h < 14) return 'midday';
  if (h < 18) return 'afternoon';
  if (h < 21) return 'evening';
  return 'night';
}

export interface GreetingLines {
  greetings: Readonly<Record<GreetingSlot, readonly string[]>>;
  anyTimeGreetings: readonly string[];
  dayGreetings: Readonly<Partial<Record<number, readonly string[]>>>;
}

/** Every line that fits a local time: its slot (classic first), then the day of the week, then the any-time ones. */
export function greetingLines(all: GreetingLines, date: Date = new Date()): string[] {
  return [...all.greetings[slotFor(date)], ...(all.dayGreetings[date.getDay()] ?? []), ...all.anyTimeGreetings];
}

const unit = (r: number): number => (Number.isFinite(r) ? Math.min(Math.max(r, 0), 1) : 0);

/**
 * Picks a greeting template from `lines` (index 0 = classic, weighted higher) or occasionally from `rare` (~1 in 200)
 * when `varied` is true. Avoids repeating `last` whenever the active pool has at least 2 options.
 */
export function pickGreeting(
  lines: readonly string[],
  rare: readonly string[] = [],
  opts: PickGreetingOptions = {},
): string {
  if (lines.length === 0) throw new Error('Greeting slot must have at least one template');
  const varied = opts.varied ?? true;
  if (!varied) return lines[0]!;

  const random = opts.random ?? Math.random;
  const last = opts.last ?? null;

  if (rare.length > 0 && unit(random()) < RARE_GREETING_CHANCE) {
    const filtered = rare.length >= 2 && last ? rare.filter((line) => line !== last) : rare;
    const pool = filtered.length > 0 ? filtered : rare;
    const idx = Math.min(Math.floor(unit(random()) * pool.length), pool.length - 1);
    return pool[idx]!;
  }

  const weighted = lines.map((line, i) => ({ line, weight: i === 0 ? CLASSIC_WEIGHT : 1 }));
  const filtered = lines.length >= 2 && last ? weighted.filter((item) => item.line !== last) : weighted;
  const pool = filtered.length > 0 ? filtered : weighted;
  const total = pool.reduce((sum, item) => sum + item.weight, 0);
  let target = unit(random()) * total;
  for (const item of pool) {
    target -= item.weight;
    if (target < 0) return item.line;
  }
  return pool[pool.length - 1]!.line;
}

/** Splits a greeting template around `{name}` so the renderer can keep edit controls on the name only. */
export function splitGreeting(template: string): { prefix: string; suffix: string } {
  const i = template.indexOf(NAME_TOKEN);
  if (i === -1 || template.indexOf(NAME_TOKEN, i + NAME_TOKEN.length) !== -1) {
    throw new Error(`Greeting template must contain ${NAME_TOKEN} once`);
  }
  return {
    prefix: template.slice(0, i),
    suffix: template.slice(i + NAME_TOKEN.length),
  };
}
