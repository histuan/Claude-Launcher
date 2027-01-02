// The person's settings (1.2.0). Pure: the window draws them, the shell saves them.
export const THEMES = ['system', 'light', 'warm', 'graphite'] as const;
export type Theme = typeof THEMES[number];

/** Portuguese is the one of Brazil. */
export type Language = 'system' | 'en' | 'pt';

/** Whose accounts are on screen. */
export const PROVIDERS = ['claude', 'antigravity'] as const;
export type Provider = typeof PROVIDERS[number];

export interface Settings {
  theme: Theme;
  /** 1.8.0. */
  language: Language;
  /** Hides e-mails and real names on the cards. */
  privacy: boolean;
  greeting: 'varied' | 'classic';
  afterOpen: 'close' | 'stay';
  /** Signing in from a card puts its e-mail on the clipboard. */
  copyEmail: boolean;
  /** 2.0.0: the side of the switch. It always says claude while there is nothing of Antigravity to show. */
  provider: Provider;
  /** 1.5.0: the first-run tour was taken or refused, so it is not offered again. */
  tourOffered: boolean;
}

/** What the launcher did before there were settings, plus the copied e-mail. */
export const DEFAULT_SETTINGS: Settings = {
  theme: 'warm', language: 'system', privacy: false, greeting: 'varied', afterOpen: 'close', copyEmail: true, provider: 'claude',
  tourOffered: false,
};

/** The palette on screen: "system" follows Windows (light, or the warm dark one). Antigravity has its own. */
export function shownTheme({ theme, provider }: Pick<Settings, 'theme' | 'provider'>, systemIsLight: boolean): Exclude<Theme, 'system'> | 'google' {
  if (provider === 'antigravity') return 'google';
  if (theme !== 'system') return theme;
  return systemIsLight ? 'light' : 'warm';
}
