// Settings page (1.2.0): a second view over the same window. Every change applies and is saved at once.
import type { LauncherApi, LauncherState } from '../core/api.js';
import { rgbToHex, shownTheme, THEMES, type Settings } from '../core/settings.js';
import { h } from './dom.js';
import { strings } from './strings.js';

const text = strings.settings;
const systemLight = window.matchMedia('(prefers-color-scheme: light)');

/** Paints the window with the chosen palette; the title bar is drawn by Windows, so the shell gets its colours. */
export async function applyTheme(api: LauncherApi, settings: Settings): Promise<void> {
  const shown = shownTheme(settings.theme, systemLight.matches);
  document.documentElement.dataset.theme = shown;
  const style = getComputedStyle(document.body);
  const background = rgbToHex(style.backgroundColor);
  const foreground = rgbToHex(style.color);
  if (background && foreground) await api.settings?.titleBar({ dark: shown !== 'light', background, foreground });
}

interface Row { label: string; hint?: string; control: HTMLElement }

function row({ label, hint, control }: Row, id: string): HTMLElement {
  control.id = id;
  if (hint) control.setAttribute('aria-describedby', `${id}-hint`);
  return h('div', { class: 'setting' },
    h('div', {}, h('label', { for: id }, label), ...(hint ? [h('p', { id: `${id}-hint` }, hint)] : [])),
    control);
}

export class SettingsPage {
  private readonly page = h('div', { class: 'settings', role: 'main', 'aria-labelledby': 'settings-title' });
  private readonly error = h('p', { class: 'error', role: 'alert' });
  private settings: Settings;

  constructor(
    private readonly api: LauncherApi,
    initial: Settings,
    /** The saved state after a change: the cards and the greeting are drawn again. */
    private readonly changed: (state: LauncherState) => void,
    private readonly closed: () => void,
  ) {
    this.settings = initial;
    this.page.hidden = true;
    document.body.append(this.page);
    systemLight.addEventListener('change', () => void applyTheme(api, this.settings).catch(() => undefined));
  }

  get isOpen(): boolean {
    return !this.page.hidden;
  }

  open(): void {
    this.draw();
    this.page.hidden = false;
    this.page.scrollTop = 0;
    this.page.querySelector<HTMLElement>('.back')?.focus();
  }

  close(): void {
    this.page.hidden = true;
    this.closed();
  }

  private async set(change: Partial<Settings>): Promise<void> {
    const before = this.settings;
    this.settings = { ...before, ...change };
    this.error.textContent = '';
    void applyTheme(this.api, this.settings).catch(() => undefined);
    try {
      const state = await this.api.settings!.set(change);
      if (state.settings) this.settings = state.settings;
      this.changed(state);
    } catch {
      this.settings = before;
      void applyTheme(this.api, before).catch(() => undefined);
      this.draw();
      this.error.textContent = text.notSaved;
    }
  }

  private draw(): void {
    const s = this.settings;
    const back = h('button', { class: 'back', type: 'button', 'aria-label': text.back, title: text.back });
    back.innerHTML = '<svg viewBox="0 0 18 18" aria-hidden="true"><path d="M11 4 5 9l6 5M5 9h9"/></svg>';
    back.addEventListener('click', () => this.close());

    const themes = h('div', { class: 'themes', role: 'radiogroup', 'aria-label': text.theme });
    for (const theme of THEMES) {
      const input = h('input', { type: 'radio', name: 'theme', value: theme });
      input.checked = theme === s.theme;
      input.addEventListener('change', () => void this.set({ theme }));
      const pictures = (theme === 'system' ? ['light', 'warm'] : [theme]).map((t) => (
        h('span', { class: 'picture', 'data-theme': t }, h('i'), h('i'), h('i'))));
      themes.append(h('label', { class: 'theme' }, input, h('span', { class: 'pictures', 'aria-hidden': 'true' }, ...pictures),
        h('span', {}, text.themes[theme])));
    }

    this.page.replaceChildren(h('div', { class: 'column' },
      h('div', { class: 'heading' }, back, h('h1', { id: 'settings-title' }, text.title)),
      this.error,
      h('h2', {}, text.appearance),
      themes,
      row({ label: text.privacy, hint: text.privacyHint, control: this.toggle(s.privacy, (privacy) => this.set({ privacy })) }, 'setting-privacy'),
      row({ label: text.greeting, control: this.choice(s.greeting, text.greetings, (greeting) => this.set({ greeting })) }, 'setting-greeting'),
      h('h2', {}, text.opening),
      row({ label: text.afterOpen, control: this.choice(s.afterOpen, text.afterOpens, (afterOpen) => this.set({ afterOpen })) }, 'setting-after-open'),
    ));
  }

  private toggle(on: boolean, set: (on: boolean) => Promise<void>): HTMLElement {
    const input = h('input', { type: 'checkbox', role: 'switch', class: 'switch' });
    input.checked = on;
    input.addEventListener('change', () => void set(input.checked));
    return input;
  }

  private choice<K extends string>(value: K, options: Readonly<Record<K, string>>, set: (value: K) => Promise<void>): HTMLElement {
    const select = h('select', {}, ...(Object.keys(options) as K[]).map((key) => h('option', { value: key }, options[key])));
    select.value = value;
    select.addEventListener('change', () => void set(select.value as K));
    return select;
  }
}
