// First-run tour (1.5.0): the window dims, one part of it stays lit and a card beside it says what it does. It is a
// modal dialog, so nothing under it can be clicked or reached with the keyboard: the tour only shows, it never acts.
import { around, placeCard } from '../core/tour.js';
import { strings } from './strings.js';

export interface TourStep {
  title: string;
  text: string;
  /** What to light, together. A step with nothing on screen is skipped. */
  parts(): (Element | null)[];
  /** Before it is shown, and again when the window or the cards change under it. */
  enter?(): void;
}

const text = strings.tour;
const part = (name: string): HTMLElement => document.getElementById(`tour-${name}`)!;

export class Tour {
  private readonly lit = part('lit');
  private readonly card = part('card');
  private readonly title = part('title');
  private readonly body = part('text');
  private readonly count = part('count');
  private readonly skip = part('skip');
  private readonly back = part('back');
  private readonly next = part('next');
  private steps: TourStep[] = [];
  private at = 0;

  constructor(private readonly dialog: HTMLDialogElement, private readonly leave: () => void, ended: (finished: boolean) => void) {
    this.skip.textContent = text.skip;
    this.back.textContent = text.back;
    this.skip.addEventListener('click', () => dialog.close());
    this.back.addEventListener('click', () => this.go(this.at - 1));
    this.next.addEventListener('click', () => (this.onLast ? dialog.close('done') : this.go(this.at + 1)));
    dialog.addEventListener('keydown', (e) => {
      if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (e.key === 'ArrowRight' && !this.onLast) this.go(this.at + 1);
      if (e.key === 'ArrowLeft') this.go(this.at - 1);
    });
    dialog.addEventListener('close', () => {
      this.leave();
      ended(dialog.returnValue === 'done');
    });
  }

  start(steps: TourStep[], open: (dialog: HTMLDialogElement) => void): void {
    this.steps = steps.filter((step) => step.parts().some((part) => part && part.getClientRects().length > 0));
    if (this.steps.length === 0) return;
    this.dialog.returnValue = '';
    this.write(0); // first: a screen reader reads the dialog as it opens
    open(this.dialog);
    this.place();
    this.next.focus();
  }

  private get onLast(): boolean {
    return this.at === this.steps.length - 1;
  }

  private go(to: number): void {
    if (to < 0) return;
    this.write(to);
    this.leave();
    this.place();
  }

  private write(to: number): void {
    this.at = to;
    const step = this.steps[to]!;
    this.title.textContent = step.title;
    this.body.textContent = step.text;
    this.count.textContent = text.count(to + 1, this.steps.length);
    this.next.textContent = this.onLast ? text.done : text.next;
    // The focus must not stay on a button that goes away.
    if ((to === 0 && document.activeElement === this.back) || (this.onLast && document.activeElement === this.skip)) this.next.focus();
    this.back.hidden = to === 0;
    this.skip.hidden = this.onLast;
  }

  /** Something else asks for the window. */
  stop(): void {
    this.dialog.close();
  }

  /** The window changed size, or the cards were drawn again. */
  refresh(): void {
    if (this.dialog.open) this.place();
  }

  private place(): void {
    const step = this.steps[this.at]!;
    step.enter?.();
    const size = { width: window.innerWidth, height: window.innerHeight };
    const box = around(step.parts().flatMap((part) => (part ? [part.getBoundingClientRect()] : [])), size);
    this.lit.hidden = box === null;
    const lit = box ?? { left: size.width / 2, top: size.height / 2, width: 0, height: 0 };
    const card = placeCard(lit, { width: this.card.offsetWidth, height: this.card.offsetHeight }, size);
    for (const [el, place] of [[this.lit, lit], [this.card, card]] as const) {
      for (const [side, value] of Object.entries(place)) el.style.setProperty(side, `${value}px`);
    }
  }
}
