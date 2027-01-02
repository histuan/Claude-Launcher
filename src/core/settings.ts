// The person's settings (1.2.0). Pure: the window draws them, the shell saves them.
export const THEMES = ['system', 'light', 'warm', 'graphite'] as const;
export type Theme = typeof THEMES[number];

export interface Settings {
  theme: Theme;
  /** Hides e-mails and real names on the cards. */
  privacy: boolean;
  greeting: 'varied' | 'classic';
  afterOpen: 'close' | 'stay';
}

/** What the launcher did before there were settings: nothing changes until the person picks something. */
export const DEFAULT_SETTINGS: Settings = { theme: 'warm', privacy: false, greeting: 'varied', afterOpen: 'close' };

/** The palette on screen: "system" follows Windows (light, or the warm dark one). */
export function shownTheme(theme: Theme, systemIsLight: boolean): Exclude<Theme, 'system'> {
  if (theme !== 'system') return theme;
  return systemIsLight ? 'light' : 'warm';
}

/** "rgb(38, 38, 36)" (what the browser computes for a colour) → "#262624"; null for anything else. */
export function rgbToHex(rgb: string): string | null {
  const m = /^rgb\((\d{1,3}), (\d{1,3}), (\d{1,3})\)$/.exec(rgb);
  if (!m) return null;
  const parts = m.slice(1).map(Number);
  return parts.every((n) => n <= 255) ? `#${parts.map((n) => n.toString(16).padStart(2, '0')).join('')}` : null;
}
