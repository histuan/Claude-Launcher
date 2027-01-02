// Settings page (1.2.0): a second view over the same window. Every change applies and is saved at once.
import type { LauncherApi, LauncherState } from '../core/api.js';
import { DEFAULT_SETTINGS, shownTheme, THEMES, type Provider, type Settings } from '../core/settings.js';
import { h } from './dom.js';
import { language, strings } from './strings.js';

const text = strings.settings;
const systemLight = window.matchMedia('(prefers-color-scheme: light)');

/** Paints the window with the chosen palette; the title bar is drawn by Windows, so the shell gets its colours. */
export async function applyTheme(api: LauncherApi, settings: Settings): Promise<void> {
  const shown = shownTheme(settings, systemLight.matches);
  document.documentElement.dataset.theme = shown;
  // The palette itself, not what is painted: those colours may still be changing.
  const palette = getComputedStyle(document.documentElement);
  const [background, foreground] = ['--bg', '--text'].map((name) => palette.getPropertyValue(name).trim()) as [string, string];
  await api.settings?.titleBar({ dark: shown !== 'light', background, foreground });
}

/** A photo is at most 2 MB, and nearly all are far smaller. */
const MAX_IMPORT_BYTES = 30 * 1024 * 1024;

interface Row { label: string; hint?: string; control: HTMLElement }

function row({ label, hint, control }: Row, id: string): HTMLElement {
  control.id = id;
  if (hint) control.setAttribute('aria-describedby', `${id}-hint`);
  // A button keeps the words on it as its name; a label would replace them for a screen reader.
  const title = control.tagName === 'BUTTON' ? h('span', {}, label) : h('label', { for: id }, label);
  return h('div', { class: 'setting' },
    h('div', {}, title, ...(hint ? [h('p', { id: `${id}-hint` }, hint)] : [])),
    control);
}

export class SettingsPage {
  private readonly page = h('div', { class: 'settings', role: 'main', 'aria-labelledby': 'settings-title' });
  private readonly error = h('p', { class: 'error', role: 'alert' });
  /** Also set from outside: the switch between the apps is on the main screen. */
  private settings: Settings;
  private atLogin = false;
  private spoken: 'en' | 'pt' = language;
  /** Clicks on "Open when Windows starts" not saved yet. */
  private atLoginClicks = 0;
  private last: Promise<unknown> = Promise.resolve();
  private waiting = 0;
  private failed = false;
  /** Set while the page waits to close. */
  private leaving: Promise<void> | null = null;

  constructor(
    private readonly api: LauncherApi,
    initial: Settings,
    /** The saved state after a change: the cards and the greeting are drawn again. */
    private readonly changed: (state: LauncherState) => void,
    private readonly closed: () => void,
    private readonly confirmReset: () => Promise<boolean>,
    private readonly tour: () => void,
    private readonly say: (text: string) => void,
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
    this.error.textContent = '';
    this.draw();
    this.page.hidden = false;
    this.page.scrollTop = 0;
    this.page.querySelector<HTMLElement>('.back')?.focus();
    // Read each time: Task Manager changes it too.
    void this.queue(async () => {
      const on = await this.api.settings!.atLogin().catch(() => this.atLogin);
      this.atLogin = on;
      const input = this.page.querySelector<HTMLInputElement>('#setting-at-login');
      if (input && this.atLoginClicks === 0) input.checked = on; // a newer click is already waiting to be saved
    });
  }

  /** Once everything is saved: the main screen can close the launcher, and another language draws the page again. */
  async close(): Promise<void> {
    if (!this.isOpen) return;
    await (this.leaving ??= this.leave());
  }

  private async leave(): Promise<void> {
    await Promise.resolve(); // `leaving` is set first
    while (this.waiting > 0) await this.last;
    this.leaving = null;
    this.page.hidden = true;
    this.closed();
  }

  /**
   * One at a time and in order: a slow answer must not undo a newer change. False when it failed. The page shows what
   * is really saved, and the message, only after the last one: a change still waiting would look undone.
   */
  private queue(task: () => Promise<void>): Promise<boolean> {
    this.error.textContent = '';
    this.waiting += 1;
    const done = this.last.then(async () => {
      const saved = await task().then(() => true, () => false);
      if (!saved) this.failed = true;
      this.waiting -= 1;
      void this.speak();
      if (this.waiting === 0 && this.failed) {
        this.failed = false;
        const focused = document.activeElement?.id;
        this.draw();
        // The controls are new ones: the keyboard stays where it was.
        this.page.querySelector<HTMLElement>(focused ? `#${focused}` : '[name=theme]:checked')?.focus();
        this.fail(text.notSaved);
      }
      return saved;
    });
    this.last = done;
    return done;
  }

  /**
   * The texts are read once, so another language is a new page, once nothing is being saved or asked. It takes the place
   * of this one: the mouse's Back button must not bring the old language back.
   */
  private async speak(): Promise<void> {
    if (this.spoken === language) return;
    while (document.querySelector('dialog[open]')) await new Promise((r) => setTimeout(r, 500));
    if (this.waiting === 0 && this.spoken !== language) location.replace(`?lang=${this.spoken}${this.isOpen && !this.leaving ? '&settings' : ''}`);
  }

  private set(change: Partial<Settings>): Promise<boolean> {
    return this.queue(async () => {
      const before = this.settings;
      this.settings = { ...before, ...change };
      void applyTheme(this.api, this.settings).catch(() => undefined);
      try {
        const state = await this.api.settings!.set(change);
        this.spoken = state.language ?? language;
        // The switch may have changed sides meanwhile: that is saved next.
        if (state.settings) this.settings = { ...state.settings, provider: this.settings.provider };
        this.changed({ ...state, settings: this.settings });
      } catch (error) {
        this.settings = { ...before, provider: this.settings.provider };
        void applyTheme(this.api, this.settings).catch(() => undefined);
        throw error;
      }
    });
  }

  /** The switch on the main screen. Nothing to say when it is not saved: the next start opens on the other side. */
  setProvider(provider: Provider): void {
    this.settings = { ...this.settings, provider };
    void applyTheme(this.api, this.settings).catch(() => undefined);
    void this.queue(() => this.api.settings!.set({ provider }).then(() => undefined, () => undefined));
  }

  private setAtLogin(on: boolean): Promise<boolean> {
    this.atLoginClicks += 1;
    return this.queue(async () => {
      this.atLoginClicks -= 1;
      await this.api.settings!.setAtLogin(on);
      this.atLogin = on;
    });
  }

  private async reset(): Promise<void> {
    if (!await this.confirmReset()) return;
    // The side on screen stays, and the tour is not offered again.
    const { provider: _side, tourOffered: _tour, ...defaults } = DEFAULT_SETTINGS;
    // The settings last: another language draws the page again.
    if ((this.atLogin && !await this.setAtLogin(false)) || !await this.set(defaults)) return;
    this.draw();
    this.page.querySelector<HTMLElement>('#setting-reset')?.focus();
  }

  /** The message is at the top, so the page goes up to it. A file can be picked after a shortcut closed the page. */
  private fail(message: string): void {
    if (!this.isOpen || this.leaving) return this.say(message);
    this.error.textContent = message;
    this.page.scrollTop = 0;
  }

  /** The form opens with or without the diagnostics: there is a link for them on the main screen too. */
  private async reportProblem(): Promise<void> {
    this.error.textContent = '';
    const copied = await this.api.copyDiagnostics().catch(() => false);
    try {
      await this.api.settings!.openBugForm();
      // Said because what is on the clipboard now is something else, and the form is public.
      if (!copied) this.fail(text.reportNotCopied);
    } catch {
      this.fail(text.reportFailed);
    }
  }

  private async exportCards(): Promise<void> {
    this.error.textContent = '';
    await this.api.settings!.exportCards().then((file) => this.say(text.exported(file)), () => this.fail(text.exportFailed));
  }

  private async importCards(): Promise<void> {
    this.error.textContent = '';
    const input = h('input', { type: 'file', accept: '.json' });
    input.addEventListener('change', () => {
      if (input.files?.[0]) void this.importFile(input.files[0]);
    });
    input.click();
  }

  private async importFile(file: File): Promise<void> {
    let message = text.importFailed;
    const imported = await this.queue(async () => {
      const result = file.size > MAX_IMPORT_BYTES ? null : await this.api.settings!.importCards(await file.text());
      if (!result) {
        message = text.notExported;
        throw new Error(message);
      }
      message = text.imported(result.added);
      this.spoken = result.state.language ?? language;
      // The side on screen stays, whatever the file says.
      this.settings = { ...this.settings, ...result.state.settings, provider: this.settings.provider };
      void applyTheme(this.api, this.settings).catch(() => undefined);
      this.changed({ ...result.state, settings: this.settings });
    });
    this.draw();
    this.page.querySelector<HTMLElement>('#setting-import')?.focus();
    if (imported) this.say(message);
    else this.fail(message);
  }

  private async openLogs(): Promise<void> {
    this.error.textContent = '';
    await this.api.settings!.openLogFolder().catch(() => this.fail(text.logsFailed));
  }

  private draw(): void {
    const s = this.settings;
    const back = h('button', { class: 'back', type: 'button', 'aria-label': text.back, title: text.back });
    back.innerHTML = '<svg viewBox="0 0 18 18" aria-hidden="true"><path d="M11 4 5 9l6 5M5 9h9"/></svg>';
    back.addEventListener('click', () => void this.close());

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
      ...(s.provider === 'antigravity' ? [h('p', { class: 'hint' }, text.themeElsewhere)] : []),
      row({ label: text.language, control: this.choice(s.language, text.languages, (language) => this.set({ language })) }, 'setting-language'),
      row({ label: text.privacy, hint: text.privacyHint, control: this.toggle(s.privacy, (privacy) => this.set({ privacy })) }, 'setting-privacy'),
      row({ label: text.greeting, control: this.choice(s.greeting, text.greetings, (greeting) => this.set({ greeting })) }, 'setting-greeting'),
      h('h2', {}, text.opening),
      row({ label: text.afterOpen, control: this.choice(s.afterOpen, text.afterOpens, (afterOpen) => this.set({ afterOpen })) }, 'setting-after-open'),
      row({ label: text.copyEmail, hint: text.copyEmailHint, control: this.toggle(s.copyEmail, (copyEmail) => this.set({ copyEmail })) }, 'setting-copy-email'),
      h('h2', {}, text.launcher),
      row({ label: text.atLogin, control: this.toggle(this.atLogin, (on) => this.setAtLogin(on)) }, 'setting-at-login'),
      row({ label: text.logs, hint: text.logsHint, control: this.button(text.openLogs, () => this.openLogs()) }, 'setting-logs'),
      row({ label: text.reset, hint: text.resetHint, control: this.button(text.resetButton, () => this.reset()) }, 'setting-reset'),
      h('h2', {}, text.otherPc),
      row({ label: text.exportCards, hint: text.exportHint, control: this.button(text.exportButton, () => this.exportCards()) }, 'setting-export'),
      row({ label: text.importCards, hint: text.importHint, control: this.button(text.importButton, () => this.importCards()) }, 'setting-import'),
      h('h2', {}, text.help),
      row({ label: text.tour, hint: text.tourHint, control: this.button(text.tourButton, async () => { await this.close(); this.tour(); }) }, 'setting-tour'),
      row({ label: text.report, hint: text.reportHint, control: this.button(text.reportButton, () => this.reportProblem()) }, 'setting-report'),
    ));
  }

  private button(label: string, run: () => Promise<void>): HTMLElement {
    const button = h('button', { type: 'button' }, label);
    button.addEventListener('click', () => void run());
    return button;
  }

  private toggle(on: boolean, set: (on: boolean) => Promise<unknown>): HTMLElement {
    const input = h('input', { type: 'checkbox', role: 'switch', class: 'switch' });
    input.checked = on;
    input.addEventListener('change', () => void set(input.checked));
    return input;
  }

  private choice<K extends string>(value: K, options: Readonly<Record<K, string>>, set: (value: K) => Promise<unknown>): HTMLElement {
    const select = h('select', {}, ...(Object.keys(options) as K[]).map((key) => h('option', { value: key }, options[key])));
    select.value = value;
    select.addEventListener('change', () => void set(select.value as K));
    return select;
  }
}
