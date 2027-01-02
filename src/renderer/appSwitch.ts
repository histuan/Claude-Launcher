// The switch in the top right corner (2.0.0): whose accounts are on screen. Two halves of one pill; the lit one is a
// second copy of the whole pill, in full color, seen through a clip that slides from one side to the other.
import { PROVIDERS, type Provider } from '../core/settings.js';
import { h } from './dom.js';
import { strings } from './strings.js';

/** Drawn for this switch. Each copy needs its own gradient id. */
const MARKS: Record<Provider, (copy: string) => string> = {
  claude: () => '<svg viewBox="0 0 16 16" aria-hidden="true"><path fill="#d97757" stroke="#d97757" stroke-width=".5" stroke-linejoin="round" '
    + 'd="M7.41 7.53 7.42 1.22 8.58 1.22 8.59 7.53ZM7.74 7.3 10.64 2.61 11.52 3.14 8.74 7.9ZM8.08 7.25 13.52 3.86 14.14 4.85 8.71 8.25ZM8.45 7.4 '
    + '14.16 7.26 14.19 8.31 8.49 8.57ZM8.69 7.71 14.21 10.78 13.65 11.79 8.12 8.74ZM8.74 8.1 11.46 12.78 10.6 13.3 7.74 8.7ZM8.59 8.47 8.58 '
    + '14.78 7.42 14.78 7.41 8.47ZM8.25 8.71 5.22 13.43 4.34 12.88 7.25 8.08ZM7.88 8.74 2.27 11.85 1.7 10.82 7.31 7.71ZM7.53 8.59 2.02 8.51 '
    + '2.02 7.49 7.53 7.41ZM7.3 8.28 1.84 5.11 2.42 4.11 7.89 7.26ZM7.26 7.89 4.51 3 5.41 2.48 8.28 7.3Z"/></svg>',
  antigravity: (copy) => `<svg viewBox="0 0 16 16" aria-hidden="true"><defs><linearGradient id="mark-${copy}" x1="0" x2="1" y1=".9" y2=".3">`
    + '<stop offset="0" stop-color="#4b8bf5"/><stop offset=".4" stop-color="#46b27b"/><stop offset=".62" stop-color="#f2bd3c"/>'
    + '<stop offset="1" stop-color="#ea5b47"/></linearGradient></defs>'
    + `<path fill="url(#mark-${copy})" d="M1.5 13.6C3.8 12.4 4.6 2.4 8 2.4s4.2 10 6.5 11.2c-2.6.7-3.9-3.7-6.5-3.7s-3.9 4.4-6.5 3.7Z"/></svg>`,
};

function half(el: HTMLElement, provider: Provider, copy: string): HTMLElement {
  el.innerHTML = MARKS[provider](copy);
  el.append(strings.apps[provider]);
  return el;
}

export class AppSwitch {
  private readonly buttons = PROVIDERS.map((p) => half(h('button', { type: 'button', role: 'radio' }), p, 'grey') as HTMLButtonElement);
  private readonly lit = h('div', { class: 'lit', 'aria-hidden': 'true' }, h('i'), ...PROVIDERS.map((p) => half(h('span'), p, 'lit')));
  readonly element = h('div', { class: 'app-switch', 'data-tour': 'switch', role: 'radiogroup', 'aria-label': strings.apps.label }, ...this.buttons, this.lit);
  /** From 0 (the first side is lit) to 1, while the pointer drags it. */
  private drag: { x: number; at: number | null } | null = null;

  constructor(private on: Provider, private readonly changed: (to: Provider) => void) {
    const pill = this.element;
    pill.addEventListener('keydown', (e) => {
      const step = ['ArrowRight', 'ArrowDown'].includes(e.key) ? 1 : ['ArrowLeft', 'ArrowUp'].includes(e.key) ? -1 : 0;
      if (step === 0) return;
      e.preventDefault();
      this.set(PROVIDERS[(PROVIDERS.indexOf(this.on) + step + PROVIDERS.length) % PROVIDERS.length]!);
      this.buttons[PROVIDERS.indexOf(this.on)]!.focus();
    });
    // Enter, Space and screen readers click a side; the pointer is followed below (a drag ends in a click too).
    this.buttons.forEach((b, i) => b.addEventListener('click', (e) => { if (e.detail === 0) this.set(PROVIDERS[i]!); }));
    pill.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      this.drag = { x: e.clientX, at: null };
      pill.setPointerCapture(e.pointerId);
    });
    pill.addEventListener('pointermove', (e) => {
      if (!this.drag) return;
      const moved = e.clientX - this.drag.x;
      if (this.drag.at === null && Math.abs(moved) < 4) return;
      pill.classList.add('dragging');
      this.drag.at = Math.max(0, Math.min(1, PROVIDERS.indexOf(this.on) + moved / (pill.clientWidth / 2)));
      this.clip(this.drag.at);
    });
    pill.addEventListener('pointerup', (e) => {
      if (!this.drag) return;
      const side = this.drag.at ?? (e.clientX < this.buttons[1]!.getBoundingClientRect().left ? 0 : 1);
      this.stopDrag();
      this.set(PROVIDERS[Math.round(side)]!);
    });
    pill.addEventListener('pointercancel', () => { this.stopDrag(); this.show(); });
    this.show();
    // It may change sides while the settings cover it, when it has no size to measure.
    new ResizeObserver(() => { if (!this.drag) this.clip(PROVIDERS.indexOf(this.on)); }).observe(pill);
  }

  /** The side on screen: the saved state may still be on its way. */
  get side(): Provider {
    return this.on;
  }

  /** Measured: only when it is on the page. The first placement does not slide. */
  ready(): void {
    this.show();
    setTimeout(() => this.element.classList.add('ready'), 0);
  }

  set(to: Provider): void {
    const different = to !== this.on;
    this.on = to;
    this.show();
    if (different) this.changed(to);
  }

  private stopDrag(): void {
    this.drag = null;
    this.element.classList.remove('dragging');
  }

  private show(): void {
    const at = PROVIDERS.indexOf(this.on);
    this.buttons.forEach((b, i) => {
      b.setAttribute('aria-checked', String(i === at));
      b.tabIndex = i === at ? 0 : -1;
    });
    this.clip(at);
  }

  private clip(at: number): void {
    if (this.element.clientWidth === 0) return;
    const first = this.buttons[0]!.offsetWidth;
    const second = this.element.clientWidth - first;
    this.lit.style.clipPath = `inset(0 ${second * (1 - at)}px 0 ${first * at}px round 999px)`;
  }
}
