import {
  START_STEPS, type ActionResult, type LauncherApi, type LauncherState, type OpenRequest, type SignInStatus, type SignInTarget, type StartStep,
  type UpdateStatus, type ChangelogEntry, type OpenAt,
} from '../core/api.js';
import { ago, CARD_COLORS, cardBadge, cardStatus, type CardColor } from '../core/card.js';
import type { Account } from '../core/config.js';
import { checkDetails, type Details } from '../core/details.js';
import {
  checkedByDefault, checkMemoryText, joinMemoryFiles, MAX_MEMORY_CHARS, MAX_MEMORY_PARTS, memoryFolders, memorySection,
  filesFromPart, memorySources, splitMemoryParts, splitMemorySmaller, type MemoryFile,
} from '../core/memories.js';
import { MAX_ZIP_FILE_BYTES, readMemoryZip } from '../core/memoryZip.js';
import { PHOTO_SIZE, squareCrop } from '../core/photo.js';
import { greetingLines, pickGreeting, slotFor, splitGreeting } from '../core/greeting.js';
import { updateView } from '../core/updateView.js';
import type { Provider } from '../core/settings.js';
import { AppSwitch } from './appSwitch.js';
import { h } from './dom.js';
import { applyTheme, SettingsPage } from './settings.js';
import { LOCALE, strings } from './strings.js';
import { Tour, type TourStep } from './tour.js';
import { releaseList } from './whatsNew.js';

declare global {
  interface Window { launcher: LauncherApi }
}

const api = window.launcher;
let state: LauncherState;
let running = new Set<string>();
/** Running without a window for a few seconds already: a Claude that is still starting has none either. */
let hidden = new Set<string>();

function byId<T extends HTMLElement = HTMLElement>(id: string): T {
  const el = document.getElementById(id);
  if (!el) throw new Error(`Missing element #${id}`);
  return el as T;
}

const PENCIL_SVG = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" '
  + 'stroke-linejoin="round" aria-hidden="true"><path d="M4 20h4L19 9l-4-4L4 16v4z"/><path d="M13.5 6.5l4 4"/></svg>';

/** Antigravity's side of the switch (2.0.0). */
let appSwitch: AppSwitch | null = null;
/** Set at the start, in a shell that has settings. */
let settingsView: SettingsPage | null = null;
const inAntigravity = (): boolean => appSwitch?.side === 'antigravity' && state.antigravity !== undefined;
const shownAccounts = (): Account[] => (inAntigravity() ? state.antigravity! : state.accounts);
/** The same message about the app whose cards are on screen. */
const aboutApp = (text: string, antigravity = inAntigravity()): string => (antigravity ? text.replaceAll(strings.apps.claude, strings.apps.antigravity) : text);

const ofAntigravity = (id: string): boolean => state.antigravity?.some((a) => a.id === id) ?? false;

const cardName = (a: Account): string => a.label ?? strings.mainAccount;
const isMain = (a: Account): boolean => a.profileDir === null;
const isSignedOut = (a: Account): boolean => state.signedOut.includes(a.id);
const signInOff = (): boolean => !state.signInAvailable || state.simulated;
/** Why sign-in is off (tooltip and note). */
const signInOffText = (): string => (state.simulated ? strings.simulatedOff : strings.signInOff);
/** --simulate-claude-change: a greyed item that says why. */
const simulatedItem = (text: string, extra: Record<string, string> = {}): HTMLButtonElement =>
  menuItem(text, null, { ...extra, title: strings.simulatedOff });
const initial = (name: string): string => (Array.from(name.trim())[0] ?? '?').toLocaleUpperCase();

// ---------- Greeting (SCOPE §2.1, Phase 8A) ----------

const LAST_GREETING_KEY = 'launcher:lastGreeting';
/** Day and slot of the greeting on screen: the PC can sleep and wake up in the same slot of another day. */
let greetingMoment = '';
let greetingTemplate: string | null = null;

function readLastGreeting(): string | null {
  try {
    return window.localStorage.getItem(LAST_GREETING_KEY);
  } catch {
    return null;
  }
}

function saveLastGreeting(template: string): void {
  try {
    window.localStorage.setItem(LAST_GREETING_KEY, template);
  } catch {
    // localStorage may be unavailable; in-session state still avoids repeats across slot changes.
  }
}

/** The name in the greeting. A language without a word for "no name" leaves it out, with the comma before it. */
const greetedName = (): string => (state.settings?.privacy ? '' : state.greetingName ?? state.defaultName) || strings.greetingNoName;

function renderGreetingText(): void {
  if (!greetingTemplate) return;
  const { prefix, suffix } = splitGreeting(greetingTemplate);
  byId('greeting-text').textContent = greetedName() ? prefix : prefix.replace(/[,:]? $/, '');
  byId('greeting-suffix').textContent = suffix;
}

/** Picks once at start and re-picks only when the time-of-day slot changes. */
function updateGreetingForTime(now: Date = new Date()): void {
  const moment = `${now.toDateString()} ${slotFor(now)}`;
  if (moment === greetingMoment && greetingTemplate !== null) return;
  const last = greetingTemplate ?? readLastGreeting();
  greetingMoment = moment;
  greetingTemplate = pickGreeting(greetingLines(strings, now), strings.rareGreetings, {
    last, varied: state.settings?.greeting !== 'classic',
  });
  saveLastGreeting(greetingTemplate);
  renderGreetingText();
}

/** Only the settings page changes the settings: an answer asked for before a change would bring the old ones back. */
function useState(next: LauncherState): void {
  state = { ...next, settings: state.settings };
  if (!appSwitch || state.antigravity) return;
  // The last card of an app that is not installed was removed: there is no other side anymore.
  appSwitch.element.remove();
  appSwitch = null;
  settingsView?.setProvider('claude');
  renderSignInAvailability();
}

function renderName(): void {
  renderGreetingText();
  const name = greetedName();
  if (state.settings?.privacy) { // not editable: the field would show the name
    byId('name-wrap').replaceChildren(h('span', { class: 'name clip private' }, name));
    return;
  }
  const label = h('span', {
    class: 'name clip', role: 'button', tabindex: '0', title: strings.editName, 'data-default-title': strings.editName,
  }, name);
  const pencil = h('button', { class: 'pencil', type: 'button', title: strings.editName, 'aria-label': strings.editName });
  pencil.innerHTML = PENCIL_SVG;
  label.addEventListener('click', editName);
  label.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); editName(); } });
  pencil.addEventListener('click', editName);
  byId('name-wrap').replaceChildren(...(name ? [label] : []), pencil);
}

/** Enter or leaving the field saves, Esc cancels, an empty field restores the Windows name. */
function editName(): void {
  const input = h('input', {
    class: 'name-input', type: 'text', maxlength: '40', spellcheck: 'false', 'aria-label': strings.yourName,
  });
  input.value = state.greetingName ?? state.defaultName;
  let done = false;
  const finish = async (save: boolean): Promise<void> => {
    if (done) return;
    done = true;
    if (save) useState(await api.setGreetingName(input.value));
    renderName();
    byId('name-wrap').querySelector<HTMLElement>('.name, .pencil')?.focus();
  };
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') void finish(true);
    if (e.key === 'Escape') void finish(false);
  });
  input.addEventListener('blur', () => void finish(true));
  byId('name-wrap').replaceChildren(input);
  input.focus();
  input.select();
}

// ---------- Cards (SCOPE §2.2) ----------

function renderCards(): void {
  if (dragged) return; // drawn when it is dropped
  const hide = state.settings?.privacy === true;
  byId('cards').classList.toggle('private', hide);
  const cards = shownAccounts().map((account, i) => {
    const name = cardName(account);
    const open = h('button', { class: 'card-open', type: 'button', 'aria-label': strings.openAccount(name), 'data-focus-key': `open:${account.id}` },
      avatar(account, name),
      h('span', { class: 'label clip' }, name),
      h('span', { class: 'email clip' }, hide ? '' : account.email ?? ''),
      h('span', { class: 'real-name clip' }, hide ? '' : account.realName ?? ''),
    );
    if (state.settings && i < 9) {
      open.title = strings.openKey(i + 1);
      open.setAttribute('aria-keyshortcuts', String(i + 1));
    }
    const movable = api.cards !== undefined && !isMain(account);
    if (movable) open.title = [open.title, strings.moveCard].filter(Boolean).join('\n');
    // 1.0.1: a click always opens the account (a signed-out one shows Claude's own sign-in); Sign in again is in ⋯.
    open.addEventListener('click', () => void openAccount(account, open));
    const shown = cardStatus(running.has(account.id), isSignedOut(account), state.checking.includes(account.id), hidden.has(account.id));
    const kinds = { checking: ' checking', signedOut: ' signed-out', hidden: ' no-window', running: '', runningSignedOut: '' };
    const status = h('span', { class: `running${shown ? kinds[shown] : ''}` }, shown ? strings.status[shown] : '');
    if (shown === 'hidden') open.title = [aboutApp(strings.showHidden), open.title].filter(Boolean).join('\n');
    const opened = shown === null ? account.lastOpened : undefined;
    if (opened !== undefined) {
      status.classList.add('opened');
      status.dataset.at = String(opened);
      status.textContent = strings.openedAgo(ago(opened, Date.now()));
      open.title = [open.title, strings.lastOpened(new Date(opened))].filter(Boolean).join('\n');
    }
    status.hidden = shown === null && opened === undefined;
    const badge = cardBadge(account);
    const extra = badge ? [h('span', { class: 'badge' }, strings.badges[badge])] : [];
    const more = h('button', {
      class: 'card-menu', type: 'button', 'aria-haspopup': 'menu', 'aria-expanded': 'false',
      'aria-label': strings.accountOptions(name), title: strings.accountOptions(name), 'data-focus-key': `menu:${account.id}`,
    }, '⋯');
    more.addEventListener('click', () => openMenu(account, more));
    const card = h('div', { class: 'card', 'data-id': account.id }, open, status, ...extra, more);
    if (account.color) card.dataset.color = account.color;
    card.draggable = movable;
    return card;
  });
  byId('cards').replaceChildren(...cards);
}

// ---------- From one app to the other (2.0.0) ----------

const stillness = window.matchMedia('(prefers-reduced-motion: reduce)');

/** The new cards come in from the side of the switch they belong to. */
function slideCards(from: 1 | -1): void {
  if (stillness.matches) return;
  const cards = [...byId('cards').children];
  cards.forEach((card, i) => card.animate(
    [{ opacity: 0, transform: `translateX(${from * 28}px)` }, { opacity: 1, transform: 'none' }],
    { duration: 380, delay: 25 * Math.min(from > 0 ? i : cards.length - 1 - i, 8), easing: 'cubic-bezier(.16, 1, .3, 1)', fill: 'backwards' },
  ));
}

let fading: ReturnType<typeof setTimeout> | undefined;
/** The colors change slowly only here: a theme picked in the settings shows at once. */
function fadeLook(): void {
  document.documentElement.classList.add('fading');
  clearTimeout(fading);
  fading = setTimeout(() => document.documentElement.classList.remove('fading'), 400);
}

// ---------- Card order (1.4.0): drag, or Alt + arrows on a card. Main stays first. ----------

let dragged: HTMLElement | null = null;
let dropped = false;
let moving = false;

/** Puts a card before another one; the cards that gave way slide to their new place. */
function slideBefore(card: HTMLElement, next: Node | null): void {
  const others = [...byId('cards').children].filter((c): c is HTMLElement => c !== card && c instanceof HTMLElement);
  const before = others.map((c) => c.offsetLeft);
  byId('cards').insertBefore(card, next);
  if (stillness.matches) return;
  others.forEach((c, i) => {
    const moved = before[i]! - c.offsetLeft;
    if (moved !== 0) c.animate([{ transform: `translateX(${moved}px)` }, { transform: 'none' }], { duration: 180, easing: 'cubic-bezier(.2, 0, 0, 1)' });
  });
}

async function moveCard(id: string, to: number): Promise<void> {
  useState(await api.cards!.move(id, to));
  renderCards();
}

byId('cards').addEventListener('dragstart', (e) => {
  const card = (e.target as HTMLElement).closest<HTMLElement>('.card[draggable="true"]');
  if (!card || !e.dataTransfer) return e.preventDefault();
  closeMenu();
  e.dataTransfer.effectAllowed = 'move';
  dragged = card;
  dropped = false;
  setTimeout(() => card.classList.add('dragged'), 0); // after Windows took the picture that follows the mouse
});
byId('cards').addEventListener('dragover', (e) => {
  if (!dragged) return;
  e.preventDefault();
  const over = (e.target as HTMLElement).closest<HTMLElement>('.card[draggable="true"]');
  if (!over || over === dragged) return;
  const box = over.getBoundingClientRect();
  const next = e.clientX > box.left + box.width / 2 ? over.nextSibling : over;
  if (next !== dragged && next !== dragged.nextSibling) slideBefore(dragged, next);
});
byId('cards').addEventListener('drop', (e) => {
  if (!dragged) return;
  e.preventDefault();
  dropped = true;
});
byId('cards').addEventListener('dragend', () => {
  if (!dragged) return;
  const id = dragged.dataset.id!;
  const to = [...byId('cards').children].indexOf(dragged);
  dragged = null;
  // Esc, or dropped outside the cards: they go back to where they were.
  if (!dropped || shownAccounts()[to]?.id === id) return renderCards();
  void moveCard(id, to).catch(renderCards);
});
byId('cards').addEventListener('keydown', (e) => {
  const open = (e.target as HTMLElement).closest<HTMLElement>('.card[draggable="true"] .card-open');
  if (!open || !e.altKey || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight')) return;
  e.preventDefault();
  if (moving || e.repeat) return;
  const id = open.parentElement!.dataset.id!;
  const to = shownAccounts().findIndex((a) => a.id === id) + (e.key === 'ArrowLeft' ? -1 : 1);
  if (to < 1 || to >= shownAccounts().length) return;
  moving = true;
  void moveCard(id, to).then(() => {
    focusCard(id, '.card-open');
    const place = shownAccounts().findIndex((a) => a.id === id);
    if (place >= 0) toast(strings.cardMoved(cardName(shownAccounts()[place]!), place + 1, shownAccounts().length));
  }, () => undefined).finally(() => { moving = false; });
});

/** The cards are drawn again after a change: the keyboard stays on the same one. */
function focusCard(id: string, part: string): void {
  byId('cards').querySelector<HTMLElement>(`.card[data-id="${CSS.escape(id)}"] ${part}`)?.focus();
}

/** The chosen photo (shown as a circle) or the card name's initial. */
function avatar(account: Account, name: string): HTMLElement {
  const photo = state.settings?.privacy ? undefined : state.photos[account.id];
  return photo
    ? h('img', { class: 'avatar', src: photo, alt: '', 'aria-hidden': 'true' })
    : h('span', { class: 'avatar', 'aria-hidden': 'true' }, initial(name));
}

/** The account being opened now, if any: one from a shortcut waits for it. */
let opening: Promise<ActionResult> | null = null;

async function openAccount(account: Account, button: HTMLButtonElement, at?: OpenAt): Promise<void> {
  if (button.disabled) return;
  // Claude would open on a sign-in screen that never finishes on an extra account (docs/WINDOWS.md §4).
  if (isSignedOut(account) && !running.has(account.id) && !signInOff()) {
    // Another account is opening, or this was clicked twice: no question on top of that.
    if (opening || document.querySelector('dialog[open]:not(#tour)') || !await signIn(account, true)) return;
  }
  button.disabled = true; // no double launch while Claude starts
  await openNow(account.id, at).finally(() => { button.disabled = false; });
}

async function openNow(id: string, at?: OpenAt): Promise<void> {
  const antigravity = ofAntigravity(id); // the switch can change sides while this waits
  const mine = api.openAccount(id, at);
  opening ??= mine; // the shell refuses a second one right away: the first is still the one to wait for
  try {
    const result = await mine;
    // Its window is back: no need to wait for the next look. A second click is ignored, so it brings nothing back.
    if (!result.error && opening === mine) {
      hidden.delete(id);
      windowless.delete(id);
    }
    await showResult(result, antigravity); // on success the launcher closes by itself
  } finally {
    if (opening === mine) opening = null;
  }
}

/** Keys 1 to 9 open the first nine cards (1.4.0), only on the main screen and never while typing. */
document.addEventListener('keydown', (e) => {
  if (!state?.settings || dragged || !/^[1-9]$/.test(e.key) || e.ctrlKey || e.altKey || e.metaKey || e.repeat) return;
  if (menuOwner || !byId('cards').offsetParent || document.querySelector('dialog[open]') || e.target instanceof HTMLInputElement) return;
  byId('cards').querySelectorAll<HTMLButtonElement>('.card-open')[Number(e.key) - 1]?.click();
});

// ---------- "Running" indicator: every ~3 s while the window is visible ----------
// When an account starts or stops running, the cards are drawn again with a fresh "Not signed in" check. A running
// account is never read (Claude locks its cookie database), so a sign-out inside Claude shows only after it is
// closed; while the file is still locked right after a close, the card says "Checking…" (main retries for ~10 s and
// sends cardsChanged when done).

const sameIds = (a: Iterable<string>, b: Iterable<string>): boolean => {
  const x = [...a].sort();
  const y = [...b].sort();
  return x.length === y.length && x.every((v, i) => v === y[i]);
};

/**
 * Draws the cards again with a fresh state when the running set or the signed-out set changed. Also follows a new
 * Windows name or sign-in availability (0.5.1: the cached values are looked up again after the cards are shown).
 */
async function refreshCards(nextRunning: Set<string>): Promise<void> {
  const fresh = await api.getState();
  const cardsSame = sameIds(nextRunning, running) && sameIds(fresh.signedOut, state.signedOut)
    && sameIds(fresh.checking, state.checking);
  const nameChanged = fresh.defaultName !== state.defaultName;
  const availabilityChanged = fresh.signInAvailable !== state.signInAvailable;
  if (cardsSame && !nameChanged && !availabilityChanged) return;
  running = nextRunning;
  useState(fresh);
  if (!cardsSame) {
    closeMenu(); // its card is about to be replaced
    renderCards();
    tour.refresh();
  }
  // Not while the person is typing a name (the field would vanish).
  if (nameChanged && !byId('name-wrap').querySelector('input')) renderName();
  if (availabilityChanged) renderSignInAvailability();
}

/** How many looks in a row found each account without a window. */
let windowless = new Map<string, number>();
async function lookForHidden(): Promise<void> {
  const ids = running.size > 0 ? await api.cards?.hidden() ?? [] : [];
  windowless = new Map(ids.map((id) => [id, (windowless.get(id) ?? 0) + 1]));
  const next = new Set(ids.filter((id) => windowless.get(id)! >= 3));
  if (sameIds(next, hidden) || menuOwner) return; // an open menu stays: its card is replaced at a later look
  hidden = next;
  const focused = document.activeElement?.closest<HTMLElement>('#cards button');
  const id = focused?.closest<HTMLElement>('.card')?.dataset.id;
  renderCards();
  if (id) focusCard(id, focused!.classList.contains('card-menu') ? '.card-menu' : '.card-open');
  tour.refresh();
}

async function refreshRunning(): Promise<void> {
  try {
    const next = new Set(await api.runningAccounts());
    if (!sameIds(next, running)) await refreshCards(next);
    await lookForHidden();
  } catch {
    // keep the last known state; the next poll tries again
  }
}

async function pollRunning(): Promise<void> {
  if (!document.hidden) await refreshRunning();
  setTimeout(() => void pollRunning(), 3000);
}

/** A background card check changed something (last known state corrected, "Checking…" on or off). */
api.onCardsChanged(() => void refreshCards(running).catch(() => undefined));

// Full text in a tooltip only when it is cut with an ellipsis.
document.addEventListener('mouseover', (e) => {
  const el = (e.target as HTMLElement).closest<HTMLElement>('.clip');
  if (el) el.title = el.scrollWidth > el.clientWidth ? (el.textContent ?? '') : (el.dataset.defaultTitle ?? '');
});

// ---------- Card ⋯ menu (SCOPE §2.3) ----------

const menu = byId('menu');
let menuOwner: HTMLElement | null = null;

function menuItem(text: string | (Node | string)[], action: (() => void) | null, extra: Record<string, string> = {}): HTMLButtonElement {
  const button = h('button', { type: 'button', role: 'menuitem', ...extra }, ...(typeof text === 'string' ? [text] : text));
  if (action) {
    // Focus goes back to the card's ⋯ button first: a dialog opened by the action returns there when it closes.
    button.addEventListener('click', () => { closeMenu(true); action(); });
  } else {
    button.setAttribute('aria-disabled', 'true');
    button.title = extra.title ?? strings.comingSoon;
  }
  return button;
}

function openMenu(account: Account, owner: HTMLElement): void {
  if (menuOwner === owner) return closeMenu();
  closeMenu();
  const item = menuItem;
  const google = inAntigravity();
  const items: HTMLElement[] = isMain(account) ? [] : google ? []
    : [signInOff() ? item(strings.menu.signIn, null, { title: signInOffText() }) : item(strings.menu.signIn, () => void signIn(account))];
  if (state.settings && !google && !isSignedOut(account)) items.unshift(openAtItem(account, owner));
  items.push(
    item(strings.menu.rename, () => void rename(account)),
    item(strings.menu.editDetails, () => void editDetails(account)),
    state.simulated ? simulatedItem(strings.menu.changePhoto) : item(strings.menu.changePhoto, () => pickPhoto(account)),
    ...(!state.photos[account.id] ? [] : state.simulated ? [simulatedItem(strings.menu.removePhoto)]
      : [item(strings.menu.removePhoto, () => void setPhoto(account, null))]),
    ...(google ? [] : [memoriesItem(account, owner)]),
    running.has(account.id)
      ? item(strings.menu.close, () => void closeAccount(account))
      : item(strings.menu.close, null, { title: strings.menu.closeOff }),
  );
  // Before "Close this account", which goes with Remove.
  if (api.shortcuts) items.splice(items.length - 1, 0, item(strings.menu.createShortcut, () => void createShortcut(account)));
  if (api.cards) items.splice(items.length - 1, 0, colorRow(account));
  if (!isMain(account)) {
    items.push(state.simulated ? simulatedItem(strings.menu.remove, { class: 'danger' })
      : item(strings.menu.remove, () => void remove(account), { class: 'danger' }));
  }
  showMenu(owner, items);
}

/** The colors of a card, in one line. The first one is the launcher's own. */
function colorRow(account: Account): HTMLElement {
  const choices: (CardColor | null)[] = [null, ...CARD_COLORS];
  return h('div', { class: 'colors', role: 'group', 'aria-label': strings.menu.color }, ...choices.map((color) => {
    const name = strings.menu.colors[color ?? 'clay'];
    const dot = h('button', {
      type: 'button', role: 'menuitemradio', 'aria-checked': String((account.color ?? null) === color), 'aria-label': name, title: name,
    });
    if (color) dot.dataset.color = color;
    dot.addEventListener('click', () => {
      closeMenu(true);
      void api.cards!.setColor(account.id, color).then((next) => {
        useState(next);
        renderCards();
        focusCard(account.id, '.card-menu');
      }).catch(() => undefined);
    });
    return dot;
  }));
}

/** Puts the items in the menu under the card's ⋯ button. */
function showMenu(owner: HTMLElement, items: HTMLElement[], title?: string): void {
  menu.replaceChildren(...(title ? [h('p', { class: 'menu-title' }, title)] : []), ...items);
  menu.hidden = false;

  const box = owner.getBoundingClientRect();
  const left = Math.min(box.left, window.innerWidth - menu.offsetWidth - 8);
  menu.style.left = `${Math.max(8, left)}px`;
  // A long menu goes up, over its button, instead of off the smallest window.
  menu.style.top = `${Math.max(8, Math.min(box.bottom + 4, window.innerHeight - menu.offsetHeight - 8))}px`;
  menuOwner = owner;
  owner.setAttribute('aria-expanded', 'true');
  items[0]?.focus();
}

async function createShortcut(account: Account): Promise<void> {
  const created = await api.shortcuts!.create(account.id).then(() => true, () => false);
  toast(created ? strings.shortcutCreated(cardName(account)) : strings.shortcutFailed);
}

let toastTimer: ReturnType<typeof setTimeout> | undefined;
function toast(text: string): void {
  clearTimeout(toastTimer);
  // Empty for a moment: a screen reader does not speak the same words twice in a row.
  byId('toast').textContent = '';
  toastTimer = setTimeout(() => {
    byId('toast').textContent = text;
    toastTimer = setTimeout(() => { byId('toast').textContent = ''; }, 3_000);
  }, 50);
}

/** "Open at…": the menu turns into the screens of Claude that have a link (1.4.0). */
function openAtItem(account: Account, owner: HTMLElement): HTMLButtonElement {
  return menuItem(strings.menu.openAt, () => {
    const card = owner.parentElement?.querySelector<HTMLButtonElement>('.card-open');
    const places = Object.entries(strings.menu.openAtPlaces) as [OpenAt, string][];
    showMenu(owner, places.map(([at, text]) => menuItem(text, () => { if (card) void openAccount(account, card, at); })),
      strings.menu.openAtTitle);
  });
}

/** "Receive memories from…": the menu turns into the list of the other signed-in accounts (Phase 5.1). */
function memoriesItem(target: Account, owner: HTMLElement): HTMLButtonElement {
  const sources = memorySources(state.accounts, target.id, state);
  if (sources.length === 0) {
    const why = isSignedOut(target) ? strings.menu.memoriesSignedOut : strings.menu.memoriesNoSource;
    return menuItem(strings.menu.receiveMemories, null, { title: why });
  }
  const pick = (of: 'memories' | 'instructions'): HTMLButtonElement[] => sources.map((source) => menuItem(
    source.email && !state.settings?.privacy ? [cardName(source), h('span', { class: 'menu-email' }, source.email)] : cardName(source),
    () => void receiveMemories(source, target, of),
  ));
  return menuItem(strings.menu.receiveMemories, () => {
    // Only the Tauri version opens Claude on the page that has the instructions.
    const more = api.memories.exported ? [menuItem(strings.menu.instructionsInstead,
      () => showMenu(owner, pick('instructions'), strings.menu.instructionsFrom), { class: 'menu-last' })] : [];
    showMenu(owner, [...pick('memories'), ...more], strings.menu.memoriesFrom);
  });
}

function closeMenu(focusOwner = false): void {
  if (!menuOwner) return;
  menu.hidden = true;
  menuOwner.setAttribute('aria-expanded', 'false');
  if (focusOwner) menuOwner.focus();
  menuOwner = null;
}

menu.addEventListener('keydown', (e) => {
  const items = Array.from(menu.querySelectorAll<HTMLElement>('[role^="menuitem"]'));
  const index = items.indexOf(document.activeElement as HTMLElement);
  if (e.key === 'Escape') closeMenu(true);
  const sideways = document.activeElement?.closest('.colors') != null;
  if (e.key === 'ArrowDown' || (sideways && e.key === 'ArrowRight')) items[(index + 1) % items.length]?.focus();
  if (e.key === 'ArrowUp' || (sideways && e.key === 'ArrowLeft')) items[(index - 1 + items.length) % items.length]?.focus();
  if (e.key === 'Home') items[0]?.focus();
  if (e.key === 'End') items.at(-1)?.focus();
  if (e.key === 'Tab') closeMenu();
});
document.addEventListener('mousedown', (e) => {
  const target = e.target as Element;
  // The tour shows the menu and closes it by itself.
  if (menuOwner && !menu.contains(target) && !menuOwner.contains(target) && !target.closest('#tour')) closeMenu();
});
window.addEventListener('resize', () => { closeMenu(); tour.refresh(); });
byId('cards').addEventListener('scroll', () => { closeMenu(); tour.refresh(); });

// ---------- Focus back to what opened a dialog (0.7.0) ----------
// Cards are drawn again after most actions, so the opener is also found again by its data-focus-key (the card's ⋯
// button). A chain of dialogs (details → sign-in → result) returns to the first opener.

let focusBack: { el: Element | null; key: string | null } | null = null;

function openModal(d: HTMLDialogElement): void {
  if (!focusBack) {
    const el = document.activeElement;
    focusBack = { el, key: el instanceof HTMLElement ? el.dataset.focusKey ?? null : null };
  }
  d.showModal();
}

function restoreFocus(): void {
  if (!focusBack || document.querySelector('dialog[open]')) return;
  const { el, key } = focusBack;
  focusBack = null;
  const target = el instanceof HTMLElement && el.isConnected && el !== document.body ? el
    : key ? document.querySelector<HTMLElement>(`[data-focus-key="${CSS.escape(key)}"]`) ?? byId('add-account') : null;
  target?.focus();
}

for (const d of document.querySelectorAll('dialog')) d.addEventListener('close', () => setTimeout(restoreFocus, 0));

// ---------- Rename / remove dialog ----------

const dialog = byId<HTMLDialogElement>('dialog');
const dialogInput = byId<HTMLInputElement>('dialog-input');
const dialogConfirm = byId<HTMLButtonElement>('dialog-confirm');
byId('dialog-cancel').textContent = strings.cancel;
byId('dialog-cancel').addEventListener('click', () => dialog.close());
byId('dialog-other').addEventListener('click', () => dialog.close('other'));

/** The question on screen and the ones waiting for it, if any. */
let asked: Promise<void> | null = null;

/**
 * One question at a time. An error can arrive while Remove still asks: drawn over it, its OK would also confirm the
 * removal. Resolves with the typed text (or '' without a field) on confirm, null on cancel.
 */
function ask(opts: Parameters<typeof askNow>[0]): Promise<string | null> {
  const answer = asked ? asked.then(() => askNow(opts)) : askNow(opts);
  // A turn after the answer: who asked still reads `dialog.returnValue` before the next question clears it.
  const over = (): void => { if (asked === mine) asked = null; };
  const mine: Promise<void> = answer.then(over, over);
  asked = mine;
  return answer;
}

function askNow(opts: {
  title: string; body?: string; value?: string; confirm: string; danger?: boolean; cancel?: boolean;
  /** Cancel in red (Receive memories warning). */
  cancelDanger?: boolean;
  /** A third button. It closes the dialog like Cancel, with `dialog.returnValue` "other". */
  other?: string;
}): Promise<string | null> {
  byId('dialog-title').textContent = opts.title;
  byId('dialog-body').textContent = opts.body ?? '';
  dialogInput.hidden = opts.value === undefined;
  dialogInput.value = opts.value ?? '';
  dialogConfirm.textContent = opts.confirm;
  dialogConfirm.classList.toggle('danger', opts.danger === true);
  byId('dialog-other').textContent = opts.other ?? '';
  byId('dialog-other').hidden = !opts.other;
  byId('dialog-cancel').hidden = opts.cancel === false;
  byId('dialog-cancel').classList.toggle('danger', opts.cancelDanger === true);
  dialog.returnValue = '';
  openModal(dialog);
  if (opts.value !== undefined) dialogInput.select();
  // A destructive confirmation (Remove) opens on Cancel: Enter must not delete an account.
  else (opts.danger ? byId('dialog-cancel') : dialogConfirm).focus();
  return new Promise((resolve) => {
    dialog.addEventListener('close', () => resolve(dialog.returnValue === 'confirm' ? dialogInput.value : null), { once: true });
  });
}

async function rename(account: Account): Promise<void> {
  const label = await ask({ title: strings.rename.title, value: cardName(account), confirm: strings.rename.save });
  if (label === null) return;
  useState(await api.renameAccount(account.id, label));
  renderCards();
}

// ---------- Add account / Edit details: typed by the person (WINDOWS.md §5) ----------

const detailsDialog = byId<HTMLDialogElement>('details');
const detailsName = byId<HTMLInputElement>('details-name');
const detailsEmail = byId<HTMLInputElement>('details-email');
const detailsRealName = byId<HTMLInputElement>('details-real-name');
const detailsError = byId('details-error');
byId('details-name-label').textContent = strings.details.cardName;
byId('details-email-label').textContent = strings.details.email;
byId('details-real-name-label').textContent = strings.details.realName;
byId('details-cancel').textContent = strings.cancel;
byId('details-cancel').addEventListener('click', () => detailsDialog.close());

/** Another card with the same e-mail is fine, but usually a mistake. */
function warnSameEmail(self?: string): void {
  const email = detailsEmail.value.trim().toLowerCase();
  const other = email ? shownAccounts().find((a) => a.id !== self && a.email?.toLowerCase() === email) : undefined;
  byId('details-note').textContent = other ? strings.details.emailUsed(cardName(other)) : '';
}

/**
 * Card name (only when adding), e-mail (required) and real name (optional). Enter or the button checks the fields:
 * a missing or invalid one keeps the dialog open with a message. Resolves null on Cancel / Esc.
 */
function askDetails(opts: {
  title: string; body: string; confirm: string; name?: string; email: string; realName: string;
  /** The account whose details these are. */
  id?: string;
}): Promise<{ name: string } & Details | null> {
  byId('details-title').textContent = opts.title;
  byId('details-body').textContent = opts.body;
  byId('details-name-row').hidden = opts.name === undefined;
  detailsName.value = opts.name ?? '';
  detailsEmail.value = opts.email;
  detailsRealName.value = opts.realName;
  detailsError.textContent = '';
  warnSameEmail(opts.id);
  detailsEmail.oninput = () => warnSameEmail(opts.id);
  byId('details-confirm').textContent = opts.confirm;
  detailsDialog.returnValue = '';
  openModal(detailsDialog);
  (opts.name !== undefined ? detailsName : detailsEmail).focus();
  return new Promise((resolve) => {
    let value: ({ name: string } & Details) | null = null;
    const form = detailsDialog.querySelector('form')!;
    const onSubmit = (e: SubmitEvent): void => {
      const name = detailsName.value.trim();
      const checked = checkDetails(detailsEmail.value, detailsRealName.value);
      const error = opts.name !== undefined && !name ? strings.details.nameMissing
        : 'error' in checked ? aboutApp(strings.details.errors[checked.error]) : null;
      if (error) {
        e.preventDefault();
        detailsError.textContent = error;
        (opts.name !== undefined && !name ? detailsName : detailsEmail).focus();
        return;
      }
      if (!('error' in checked)) value = { name, ...checked };
    };
    form.addEventListener('submit', onSubmit);
    detailsDialog.addEventListener('close', () => {
      form.removeEventListener('submit', onSubmit);
      resolve(detailsDialog.returnValue === 'confirm' ? value : null);
    }, { once: true });
  });
}

async function editDetails(account: Account): Promise<void> {
  const details = await askDetails({
    title: strings.details.editTitle(cardName(account)),
    body: inAntigravity() ? strings.antigravity.editBody : strings.details.editBody, confirm: strings.details.save,
    email: account.email ?? '', realName: account.realName ?? '', id: account.id,
  });
  if (!details) return;
  useState(await api.setDetails(account.id, details.email, details.realName ?? ''));
  renderCards();
}

// ---------- Change photo (SCOPE §2.3): cropped to a centred square here, saved by the main process ----------

const photoInput = byId<HTMLInputElement>('photo-input');
let photoFor: Account | null = null;
photoInput.addEventListener('change', () => {
  const file = photoInput.files?.[0];
  const account = photoFor;
  photoInput.value = ''; // picking the same file again fires change again
  if (file && account) void usePhoto(account, file);
});

function pickPhoto(account: Account): void {
  photoFor = account;
  photoInput.click();
}

/** Square PNG (PHOTO_SIZE) from the centre of the image. Throws if the file is not an image the browser decodes. */
async function squarePng(file: Blob): Promise<string> {
  const image = await createImageBitmap(file);
  try {
    const crop = squareCrop(image.width, image.height);
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = PHOTO_SIZE;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('No canvas');
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(image, crop.x, crop.y, crop.size, crop.size, 0, 0, PHOTO_SIZE, PHOTO_SIZE);
    return canvas.toDataURL('image/png');
  } finally {
    image.close();
  }
}

async function usePhoto(account: Account, file: File): Promise<void> {
  try {
    await setPhoto(account, await squarePng(file));
  } catch {
    await ask({ title: strings.photo.failed.title, body: strings.photo.failed.body, confirm: strings.ok, cancel: false });
  }
}

async function setPhoto(account: Account, dataUrl: string | null): Promise<void> {
  useState(await api.setPhoto(account.id, dataUrl));
  renderCards();
}

async function remove(account: Account): Promise<void> {
  const name = cardName(account);
  const antigravity = ofAntigravity(account.id);
  /** A running account gets "Cancel" / "Close and remove" (its folder is locked while Claude runs). */
  const askRunning = (): Promise<string | null> => ask({
    title: strings.remove.title, body: aboutApp(strings.remove.runningBody(name), antigravity), confirm: strings.remove.closeAndRemove, danger: true,
  });
  const isRunning = running.has(account.id);
  const ok = isRunning
    ? await askRunning()
    : await ask({ title: strings.remove.title, body: aboutApp(strings.remove.body(name), antigravity), confirm: strings.remove.confirm, danger: true });
  if (ok === null) return;
  let result = await api.removeAccount(account.id, isRunning);
  // The "Running" indicator is refreshed every ~3 s: the account may have started in between.
  if (result.error === 'running') {
    if ((await askRunning()) === null) return;
    result = await api.removeAccount(account.id, true);
  }
  await showResult(result, antigravity);
  await refreshRunning();
}

async function closeAccount(account: Account): Promise<void> {
  const antigravity = ofAntigravity(account.id);
  await showResult(await api.closeAccount(account.id), antigravity);
  await refreshRunning();
}

// ---------- Receive memories from… (Phase 5.1): a guided copy and paste ----------
// The text is sent to the main process, which keeps it only in memory; Done / Cancel / Esc clear it there and here.
// From Claude's exported .zip the person checks which files to bring; over the limit, the text goes in parts of
// whole files, imported one Start import at a time.

const memoriesDialog = byId<HTMLDialogElement>('memories');
const memoriesText = byId<HTMLTextAreaElement>('memories-text');
const memoriesError = byId('memories-error');
const memoriesNext = byId<HTMLButtonElement>('memories-next');
const memoriesOpen = byId<HTMLButtonElement>('memories-open');
const memoriesCopy = byId<HTMLButtonElement>('memories-copy');
const memoriesSplit = byId<HTMLButtonElement>('memories-split');
const memoriesFiles = byId('memories-files');
const memoriesTotal = byId('memories-total');
const memoriesPart = byId('memories-part');
const memoriesTip = byId('memories-tip');
byId('memories-cancel').textContent = strings.cancel;
memoriesOpen.textContent = strings.memories.openClaude;
memoriesSplit.textContent = strings.memories.import.splitSmaller;
const memoriesFile = byId<HTMLButtonElement>('memories-file');
const memoriesFileInput = byId<HTMLInputElement>('memories-file-input');
memoriesFile.textContent = strings.memories.copy.chooseFile;
/** Set while a transfer runs: what Next / Done / Cancel do. */
let memoriesStep: 'copy' | 'import' | null = null;
/** What goes from one account to the other. Instructions are pasted text: no .zip, no list of files. */
let receiving: 'memories' | 'instructions' = 'memories';
/** Grows with each step 1 and when it ends: what was still being read for an earlier one is dropped. */
let copyRun = 0;
/** The files of the exported .zip while step 1 shows their checklist (null = pasted text or a .txt / .md file). */
let zipFiles: MemoryFile[] | null = null;
const checkedPaths = new Set<string>();
/** Step 2: how many parts the main process holds, which one is on the clipboard (0-based), and files for re-splitting. */
let partCount = 0;
let partIndex = 0;
let importFiles: MemoryFile[] | null = null;
let importLimit = MAX_MEMORY_CHARS;
let importTarget: Account | null = null;

const characters = (n: number): string => n.toLocaleString(LOCALE);

function copyTip(): string {
  if (receiving === 'instructions') return '';
  return zipFiles
    ? strings.memories.copy.fromZip(zipFiles.length, zipFiles.some((f) => !checkedByDefault(f.path)))
    : strings.memories.copy.tip;
}

async function receiveMemories(source: Account, target: Account, of: typeof receiving): Promise<void> {
  const refused = await api.memories.begin(source.id, target.id);
  if (refused) return showResult({ state, error: refused });
  const ok = await ask({
    title: strings[of].warning.title,
    body: strings[of].warning.body(cardName(source), cardName(target)),
    confirm: strings.memories.warning.proceed,
    cancelDanger: true,
  });
  if (ok === null) return api.memories.cancel();
  await api.memories.proceed();
  receiving = of;
  showCopyStep(source, target);
}

function showSteps(title: string, body: string, steps: readonly string[]): void {
  byId('memories-title').textContent = title;
  byId('memories-body').textContent = body;
  byId('memories-steps').replaceChildren(...steps.map((line) => h('li', {}, line)));
  memoriesError.textContent = '';
}

function showCopyStep(source: Account, target: Account): void {
  memoriesStep = 'copy';
  const text = strings.memories.copy;
  showSteps(text.title(cardName(source)), text.body(cardName(source)), strings[receiving].copy.steps);
  memoriesText.hidden = false;
  memoriesText.placeholder = strings[receiving].copy.placeholder;
  memoriesFile.hidden = receiving === 'instructions';
  memoriesOpen.hidden = false;
  memoriesCopy.hidden = true;
  memoriesSplit.hidden = true;
  memoriesPart.textContent = '';
  memoriesTip.textContent = copyTip();
  memoriesNext.textContent = text.next;
  memoriesNext.onclick = () => void useMemories(target);
  if (!memoriesDialog.open) openModal(memoriesDialog);
  memoriesOpen.focus();
  copyRun += 1;
  if (api.memories.exported && receiving === 'memories') void takeExport(copyRun);
}

/** The export that reaches Downloads comes in by itself, unless there is already something in the box. */
async function takeExport(run: number): Promise<void> {
  const free = (): boolean => run === copyRun && !zipFiles && memoriesText.value === '';
  if (free()) {
    const bytes = await api.memories.exported!().catch(() => null); // Downloads can be on a drive that is off
    const result = bytes?.byteLength ? await readMemoryZip(new Uint8Array(bytes)) : null;
    if (result && 'files' in result && free()) useZip(result.files);
  }
  if (run === copyRun) setTimeout(() => void takeExport(run), 1500);
}

function showImportStep(target: Account): void {
  memoriesStep = 'import';
  copyRun += 1;
  const text = strings.memories.import;
  const name = cardName(target);
  const many = partCount > 1;
  const own = strings[receiving].import;
  showSteps(own.title(name), many ? text.partsBody(name, partCount, characters(importLimit)) : own.body(name), own.steps);
  memoriesText.hidden = true;
  memoriesFile.hidden = true;
  memoriesFiles.hidden = true;
  memoriesTotal.textContent = '';
  memoriesOpen.hidden = false;
  memoriesCopy.hidden = false;
  memoriesCopy.textContent = many ? text.copyPart : text.copyAgain;
  memoriesSplit.hidden = !importFiles || importFiles.length === 0;
  memoriesTip.textContent = '';
  renderPart();
  memoriesNext.onclick = () => void nextPart();
  memoriesOpen.focus();
}

async function openMemoriesClaude(): Promise<void> {
  const step = memoriesStep;
  if (step === null) return;
  memoriesOpen.disabled = true;
  memoriesError.textContent = '';
  memoriesTip.textContent = strings.memories.copy.opening;
  try {
    const error = await api.memories.openClaude().catch(() => 'launchFailed' as const);
    if (memoriesStep !== step) return;
    memoriesTip.textContent = step === 'copy' ? copyTip() : '';
    if (error) memoriesError.textContent = strings.errors[error].title;
  } finally {
    memoriesOpen.disabled = false;
  }
}

async function splitMemoriesSmaller(): Promise<void> {
  if (memoriesStep !== 'import' || !importFiles || !importTarget) return;
  // Only the part on the clipboard and the ones after it: earlier parts may already be imported.
  const skipped = partIndex;
  const remaining = filesFromPart(importFiles, importLimit, skipped);
  const split = splitMemorySmaller(remaining, importLimit);
  if ('error' in split) {
    if (split.error === 'fileTooLong') {
      const file = remaining.find((f) => f.path === split.path);
      memoriesError.textContent = strings.memories.splitFileTooLong(
        split.path, characters(file ? memorySection(file).length : 0), characters(split.max),
      );
    }
    return;
  }
  if (split.parts.length > MAX_MEMORY_PARTS) {
    memoriesError.textContent = strings.memories.import.tooManyParts(MAX_MEMORY_PARTS);
    return;
  }
  memoriesSplit.disabled = true;
  memoriesNext.disabled = true;
  memoriesError.textContent = '';
  try {
    await api.memories.replaceParts(split.parts);
    if (memoriesStep !== 'import' || !importTarget) return;
    importFiles = remaining;
    importLimit = split.max;
    partCount = split.parts.length;
    partIndex = 0;
    const text = strings.memories.import;
    byId('memories-body').textContent = text.partsBody(cardName(importTarget), partCount, characters(importLimit));
    memoriesCopy.textContent = text.copyPart;
    memoriesTip.textContent = text.splitUpdated(partCount, characters(importLimit), skipped);
    renderPart();
  } finally {
    memoriesSplit.disabled = false;
    memoriesNext.disabled = false;
  }
}

memoriesOpen.addEventListener('click', () => void openMemoriesClaude());
memoriesSplit.addEventListener('click', () => void splitMemoriesSmaller());

/** "Part 2 of 3 is on the clipboard"; the last part (or the only one) gets Done. */
function renderPart(): void {
  const last = partIndex >= partCount - 1;
  memoriesPart.textContent = partCount > 1 ? strings.memories.import.partOnClipboard(partIndex + 1, partCount) : '';
  memoriesNext.textContent = last ? strings.memories.import.done : strings.memories.import.nextPart;
}

async function nextPart(): Promise<void> {
  if (partIndex >= partCount - 1) return closeMemories(true);
  memoriesNext.disabled = true;
  try {
    await api.memories.copyPart(partIndex + 1);
    partIndex++;
    memoriesTip.textContent = '';
    renderPart();
  } finally {
    memoriesNext.disabled = false;
  }
}

memoriesCopy.addEventListener('click', () => {
  void api.memories.copyPart(partIndex).then(() => {
    memoriesTip.textContent = partCount > 1
      ? strings.memories.import.partCopied(partIndex + 1, partCount)
      : strings[receiving].import.copied;
  });
});

// --- Step 1: the .zip checklist ---

/** The checked files, in the order of the list (top level first, then folders in path order). */
function checkedFiles(): MemoryFile[] {
  return zipFiles ? memoryFolders(zipFiles).flatMap((g) => g.files).filter((f) => checkedPaths.has(f.path)) : [];
}

function useZip(files: MemoryFile[]): void {
  zipFiles = files;
  checkedPaths.clear();
  for (const f of files) if (checkedByDefault(f.path)) checkedPaths.add(f.path);
  memoriesText.readOnly = true; // the box shows the checked files; the checklist decides what goes
  memoriesText.rows = 3; // a preview: the list needs the room
  memoriesFiles.hidden = false;
  memoriesTip.textContent = strings.memories.copy.fromZip(files.length, files.some((f) => !checkedByDefault(f.path)));
  renderChecklist();
}

function leaveZip(): void {
  zipFiles = null;
  checkedPaths.clear();
  memoriesText.readOnly = false;
  memoriesText.rows = 7;
  memoriesFiles.hidden = true;
  memoriesFiles.replaceChildren();
  memoriesTotal.textContent = '';
}

function renderChecklist(): void {
  if (!zipFiles) return;
  const scroll = memoriesFiles.scrollTop;
  const checkbox = (checked: boolean, onChange: (on: boolean) => void): HTMLInputElement => {
    const box = h('input', { type: 'checkbox' });
    box.checked = checked;
    box.addEventListener('change', () => { onChange(box.checked); renderChecklist(); });
    return box;
  };
  memoriesFiles.replaceChildren(...memoryFolders(zipFiles).map(({ folder, files }) => {
    const on = files.filter((f) => checkedPaths.has(f.path)).length;
    const all = checkbox(on === files.length, (value) => {
      for (const f of files) value ? checkedPaths.add(f.path) : checkedPaths.delete(f.path);
    });
    all.indeterminate = on > 0 && on < files.length;
    const rows = files.map((f) => h('label', { class: 'file' },
      checkbox(checkedPaths.has(f.path), (value) => { value ? checkedPaths.add(f.path) : checkedPaths.delete(f.path); }),
      h('span', { class: 'clip' }, f.path.slice(folder ? folder.length + 1 : 0)),
      h('span', { class: 'size' }, characters(memorySection(f).length)),
    ));
    return h('div', { class: 'group' },
      h('label', { class: 'folder' }, all, folder ? `${folder}/` : strings.memories.copy.topLevel), ...rows);
  }));
  memoriesFiles.scrollTop = scroll;

  const chosen = checkedFiles();
  const text = joinMemoryFiles(chosen);
  memoriesText.value = text;
  const split = splitMemoryParts(chosen);
  memoriesTotal.textContent = strings.memories.copy.total(
    chosen.length, zipFiles.length, characters(text.length), 'parts' in split ? split.parts.length : 0,
  );
  memoriesError.textContent = 'error' in split && split.error === 'fileTooLong' ? tooLongFile(split.path) : '';
}

function tooLongText(text: string): string {
  const chars = characters(text.trim().length);
  return receiving === 'instructions' ? strings.instructions.tooLong(chars) : strings.memories.pastedTooLong(chars);
}

function tooLongFile(path: string): string {
  const file = zipFiles?.find((f) => f.path === path);
  return strings.memories.fileTooLong(path, characters(file ? memorySection(file).length : 0));
}

/** Next: the checked files in parts (or the pasted text as one part) go to the main process. */
async function useMemories(target: Account): Promise<void> {
  let parts: string[];
  let chosen: MemoryFile[] | null = null;
  if (zipFiles) {
    chosen = checkedFiles();
    const split = splitMemoryParts(chosen);
    if ('error' in split) {
      memoriesError.textContent = split.error === 'empty' ? strings.memories.noneChecked : tooLongFile(split.path);
      return;
    }
    if (split.parts.length > MAX_MEMORY_PARTS) {
      memoriesError.textContent = strings.memories.import.tooManyParts(MAX_MEMORY_PARTS);
      return;
    }
    parts = split.parts;
  } else {
    const checked = checkMemoryText(memoriesText.value);
    if ('error' in checked) {
      memoriesError.textContent = checked.error === 'tooLong'
        ? tooLongText(memoriesText.value)
        : receiving === 'instructions' ? strings.instructions.empty : strings.memories.errors.empty;
      memoriesText.focus();
      return;
    }
    parts = [checked.text];
  }
  memoriesNext.disabled = true;
  try {
    await api.memories.useParts(parts);
    // Keep only the selected files in memory when coming from a .zip so step 2 can split smaller if Claude refuses.
    memoriesText.value = '';
    leaveZip();
    importFiles = chosen;
    importLimit = MAX_MEMORY_CHARS;
    importTarget = target;
    partCount = parts.length;
    partIndex = 0;
    showImportStep(target);
  } finally {
    memoriesNext.disabled = false;
  }
}

/** Done or Cancel (Esc too): the text is forgotten here and in the main process. */
async function closeMemories(done = false): Promise<void> {
  if (memoriesStep === null) return;
  memoriesStep = null;
  copyRun += 1;
  memoriesText.value = '';
  leaveZip();
  importFiles = null;
  importLimit = MAX_MEMORY_CHARS;
  importTarget = null;
  partCount = 0;
  partIndex = 0;
  memoriesSplit.hidden = true;
  if (memoriesDialog.open) memoriesDialog.close();
  await (done ? api.memories.finish() : api.memories.cancel());
}

byId('memories-cancel').addEventListener('click', () => void closeMemories());
memoriesDialog.addEventListener('close', () => void closeMemories()); // Esc

// The exported .zip (or a .txt / .md file), dropped or chosen. It is read here, in memory only: nothing is
// extracted to disk and nothing is logged. A drop anywhere else does nothing (Electron would otherwise open the
// file in the window).
async function loadMemoryFile(file: File): Promise<void> {
  const run = copyRun;
  memoriesError.textContent = '';
  if (/\.zip$/i.test(file.name)) {
    if (file.size > MAX_ZIP_FILE_BYTES) {
      memoriesError.textContent = strings.memories.zipErrors.tooBig;
      return;
    }
    memoriesTip.textContent = strings.memories.copy.reading;
    const result = await readMemoryZip(new Uint8Array(await file.arrayBuffer()));
    if (run !== copyRun) return; // cancelled meanwhile, maybe already receiving from another account
    if ('error' in result) {
      memoriesTip.textContent = zipFiles ? memoriesTip.textContent : strings.memories.copy.tip;
      memoriesError.textContent = strings.memories.zipErrors[result.error];
      return;
    }
    useZip(result.files);
  } else if (/\.(txt|md)$/i.test(file.name)) {
    // A UTF-8 character is at most 4 bytes: a bigger file cannot fit the limit.
    if (file.size > MAX_MEMORY_CHARS * 4) {
      memoriesError.textContent = strings.memories.pastedTooLong(strings.memories.moreThan(characters(MAX_MEMORY_CHARS)));
      return;
    }
    const text = await file.text();
    if (run !== copyRun) return;
    leaveZip();
    memoriesText.value = text;
    memoriesTip.textContent = strings.memories.copy.tip;
    const length = memoriesText.value.trim().length;
    if (length > MAX_MEMORY_CHARS) memoriesError.textContent = strings.memories.pastedTooLong(characters(length));
  } else {
    memoriesError.textContent = strings.memories.fileType;
  }
}

memoriesFile.addEventListener('click', () => memoriesFileInput.click());
memoriesFileInput.addEventListener('change', () => {
  const file = memoriesFileInput.files?.[0];
  memoriesFileInput.value = ''; // the same file can be chosen again
  if (file) void loadMemoryFile(file);
});
document.addEventListener('dragover', (e) => {
  e.preventDefault();
  if (dragged && e.dataTransfer && !byId('cards').contains(e.target as Node)) e.dataTransfer.dropEffect = 'none';
});
document.addEventListener('drop', (e) => e.preventDefault());
memoriesText.addEventListener('dragenter', () => { if (receiving === 'memories') memoriesText.classList.add('drop'); });
memoriesText.addEventListener('dragleave', () => memoriesText.classList.remove('drop'));
memoriesText.addEventListener('drop', (e) => {
  e.preventDefault();
  memoriesText.classList.remove('drop');
  const file = e.dataTransfer?.files[0];
  if (file && receiving === 'memories') void loadMemoryFile(file);
});

// ---------- Sign-in (WINDOWS.md §4): the main process runs the flow, the window shows its progress ----------

/** Sign-in is off when the main Claude profile was not found with confidence: explain instead of starting. */
async function explainSignInOff(): Promise<boolean> {
  if (!signInOff()) return false;
  await showResult({ state, error: state.simulated ? 'simulated' : 'noProfile' });
  return true;
}

function renderSignInAvailability(): void {
  add.textContent = `+ ${inAntigravity() ? strings.antigravity.addAccount : strings.addAccount}`;
  const off = !inAntigravity() && signInOff();
  add.setAttribute('aria-disabled', String(off));
  add.title = off ? signInOffText() : '';
  const note = byId('signin-note');
  note.textContent = off ? signInOffText() : '';
  note.hidden = !off;
}

/** The card is there first; opening it shows Antigravity's own sign-in. */
async function addGoogle(): Promise<void> {
  const text = strings.antigravity;
  const details = await askDetails({
    title: text.addTitle, body: text.addBody, confirm: text.addConfirm, name: '', email: '', realName: '',
  });
  if (!details) return;
  let id: string;
  try {
    const added = await api.antigravity!.add(details.name, details.email, details.realName ?? '');
    useState(added.state);
    id = added.id;
  } catch {
    await ask({ ...text.addFailed, confirm: strings.ok, cancel: false });
    return;
  }
  renderCards();
  if (state.settings?.copyEmail) await api.settings?.copyEmail(id).catch(() => false);
  const card = byId('cards').querySelector<HTMLButtonElement>(`.card[data-id="${CSS.escape(id)}"] .card-open`);
  const account = shownAccounts().find((a) => a.id === id);
  if (card && account) await openAccount(account, card);
}

async function addNew(): Promise<void> {
  if (inAntigravity()) return addGoogle();
  if (await explainSignInOff()) return;
  const details = await askDetails({
    title: strings.add.title, body: strings.add.body, confirm: strings.add.confirm, name: '', email: '', realName: '',
  });
  if (!details) return;
  await startSignIn({ label: details.name, email: details.email, realName: details.realName ?? '' });
}

/** `opening`: the card of a signed-out account was clicked. True when it must open anyway. */
async function signIn(account: Account, opening = false): Promise<boolean> {
  // Not awaited when it is on: the question must be on screen before the next click counts.
  if (signInOff()) { await explainSignInOff(); return false; }
  const text = strings.signIn;
  const ok = await ask(opening
    ? { title: text.ended.title(cardName(account)), body: `${text.ended.body}\n\n${text.body}`, confirm: strings.menu.signIn, other: text.ended.open }
    : { title: text.title(cardName(account)), body: text.body, confirm: text.start });
  if (ok === null) return dialog.returnValue === 'other';
  const copied = account.email && state.settings?.copyEmail
    ? await api.settings?.copyEmail(account.id).catch(() => false) : false;
  await startSignIn({ accountId: account.id }, copied);
  return false;
}

/** True between the click and the reply: "starting" steps are shown only then (never a stale one later). */
let starting = false;
/** The e-mail of the account that is signing in is on the clipboard. */
let emailCopied = false;

/** The dialog shows at once with its steps; the main process moves them on while it works. */
async function startSignIn(target: SignInTarget, copied = false): Promise<void> {
  starting = true;
  emailCopied = copied;
  showSignIn({ phase: 'starting', step: 'closing' });
  let result: ActionResult;
  try {
    result = await api.startSignIn(target);
  } finally {
    starting = false;
  }
  if (result.error && signInDialog.open) {
    signInDialog.close();
    shownPhase = null;
  }
  // The "waiting" status normally arrived already; this only covers a missed one.
  if (!result.error && shownPhase === 'starting') showSignIn({ phase: 'waiting' });
  await showResult(result);
}

const signInDialog = byId<HTMLDialogElement>('signin');
const signInConfirm = byId<HTMLButtonElement>('signin-confirm');
const signInCancel = byId<HTMLButtonElement>('signin-cancel');
signInConfirm.textContent = strings.signIn.confirm;
signInCancel.textContent = strings.cancel;
signInDialog.addEventListener('cancel', (e) => e.preventDefault()); // Esc does nothing: the buttons decide
const lockSignIn = (): void => { signInConfirm.disabled = true; signInCancel.disabled = true; };
signInConfirm.addEventListener('click', () => {
  lockSignIn();
  void (shownPhase === 'notSaved' ? api.waitLongerSignIn() : shownPhase === 'notFound' ? api.finishSignIn() : api.confirmSignIn());
});
signInCancel.addEventListener('click', () => { lockSignIn(); void api.cancelSignIn(); });
const signInSteps = byId<HTMLOListElement>('signin-steps');
let shownPhase: SignInStatus['phase'] | null = null;

/** The start steps: done ✓, the current one, the next ones dimmed. */
function renderSteps(current: StartStep): void {
  const at = START_STEPS.indexOf(current);
  signInSteps.replaceChildren(...START_STEPS.map((step, i) =>
    h('li', { class: i < at ? 'done' : i === at ? 'current' : 'next' }, strings.signIn.starting.steps[step])));
}

function showSignIn(status: SignInStatus): void {
  if (status.phase === 'starting' && !starting) return; // a step that arrived after the reply
  shownPhase = status.phase;
  signInConfirm.textContent = status.phase === 'notSaved' ? strings.signIn.notSaved.waitLonger
    : status.phase === 'notFound' ? strings.signIn.finishByHand : strings.signIn.confirm;
  signInSteps.hidden = status.phase !== 'starting';
  signInConfirm.hidden = status.phase === 'starting'; // nothing to confirm before the sign-in window is up
  if (status.phase === 'starting') {
    byId('signin-title').textContent = strings.signIn.starting.title;
    byId('signin-body').textContent = '';
    renderSteps(status.step);
    lockSignIn(); // nothing to confirm or cancel until the sign-in window is up
    if (!signInDialog.open) openModal(signInDialog);
    return;
  }
  if (status.phase === 'checking' || status.phase === 'notFound') {
    // "I've signed in": countdown, then the hint. Cancel stays available; nothing was moved.
    byId('signin-title').textContent = strings.signIn.waiting.title;
    byId('signin-body').textContent = status.phase === 'checking'
      ? strings.signIn.checking(status.secondsLeft) : strings.signIn.notFound;
    signInConfirm.disabled = status.phase === 'checking';
    signInCancel.disabled = false;
    if (!signInDialog.open) openModal(signInDialog);
    return;
  }
  if (status.phase === 'notSaved') {
    // Nothing moved yet: Wait longer (another ~45 s) or Cancel (puts the main profile back).
    byId('signin-title').textContent = strings.signIn.notSaved.title;
    byId('signin-body').textContent = strings.signIn.notSaved.body;
    signInConfirm.disabled = false;
    signInCancel.disabled = false;
    if (!signInDialog.open) openModal(signInDialog);
    return;
  }
  if (status.phase === 'waiting' || status.phase === 'saving') {
    const text = strings.signIn[status.phase];
    byId('signin-title').textContent = text.title;
    byId('signin-body').textContent = text.body
      + (status.phase === 'waiting' && emailCopied ? strings.signIn.waiting.emailCopied : '');
    const saving = status.phase === 'saving';
    signInConfirm.disabled = saving;
    signInCancel.disabled = saving;
    if (!signInDialog.open) openModal(signInDialog);
    return;
  }
  if (signInDialog.open) signInDialog.close();
  shownPhase = null;
  void signInFinished(status);
}

async function signInFinished(status: SignInStatus): Promise<void> {
  useState(await api.getState());
  renderCards();
  renderSignInAvailability();
  if (status.phase === 'done') {
    // The main Claude was already put back (and reopened if it was open); now open the new account so the person
    // lands in it. The launcher closes once its window is visible.
    await openNow(status.account.id);
  } else if (status.phase === 'failed') {
    await ask({
      title: strings.signIn.failed.title, body: strings.signIn.failed.body(status.stashPath), confirm: strings.ok, cancel: false,
    });
  }
}

api.onSignIn(showSignIn);

/** Shows the new cards, or the error message in the dialog. */
async function showResult(result: ActionResult, antigravity = inAntigravity()): Promise<void> {
  useState(result.state);
  renderCards();
  renderSignInAvailability();
  if (result.error) {
    const text = strings.errors[result.error];
    // The path has the Windows user name in it.
    const body = result.error === 'noProfile' && !state.settings?.privacy ? `${text.body}\n\n${state.signInLog}` : text.body;
    await ask({
      title: aboutApp(text.title, antigravity), body: aboutApp(body, antigravity), confirm: strings.ok, cancel: false,
    });
  }
}

/** An account a shortcut asked for while the launcher is open, or that did not open without its window (1.4.0). */
async function openRequest(request: OpenRequest): Promise<void> {
  const side: Provider = ofAntigravity(request.id) ? 'antigravity' : 'claude';
  appSwitch?.set(side);
  const account = shownAccounts().find((a) => a.id === request.id);
  const button = byId('cards').querySelector<HTMLButtonElement>(`.card[data-id="${CSS.escape(request.id)}"] .card-open`);
  const error = request.error ?? (account && button ? null : 'gone');
  // Its first card is gone from the page when the app itself was uninstalled.
  if (error) return showResult({ state, error }, side === 'antigravity' || request.id === 'antigravity-main');
  await openAccount(account!, button!);
}

let serving = false;
let askedAgain = false;
/** One at a time. The launcher does not close while there is another one to take. */
async function openRequested(): Promise<void> {
  askedAgain = true;
  if (serving || !api.shortcuts) return;
  serving = true;
  try {
    while (askedAgain) {
      askedAgain = false;
      await opening?.catch(() => undefined);
      const request = await api.shortcuts.takeRequest();
      if (!request) continue;
      askedAgain = true;
      // Something is being asked or done here: the launcher came to the front and that goes first.
      if (document.querySelector('dialog[open]:not(#tour)')) continue;
      tour.stop(); // it only shows
      await settingsView?.close();
      await openRequest(request);
    }
  } finally {
    serving = false;
  }
}

// ---------- Self-update (Phase 5.2, 0.6.2): What's new / Later / Install; nothing is ever forced ----------

const updateDialog = byId<HTMLDialogElement>('update');
const updateProgress = byId<HTMLProgressElement>('update-progress');
const updateError = byId('update-error');
const updateReleases = byId<HTMLButtonElement>('update-releases');
const updateNotes = byId<HTMLButtonElement>('update-notes');
const updateLater = byId<HTMLButtonElement>('update-later');
const updateInstall = byId<HTMLButtonElement>('update-install');
const updateLink = byId<HTMLButtonElement>('update-link');
updateNotes.textContent = strings.update.releaseNotes;
updateInstall.textContent = strings.update.install;
updateReleases.textContent = strings.update.releases;

let updateRunning = false;
/** The newer version on offer (dialog and corner link), or null. */
let updateOffer: string | null = null;
/** Later was chosen: a re-sent notice only updates the corner link, it does not open the dialog again. */
let updateDeferred = false;
/** The notice waiting for another dialog to close. */
let updateRetry: ReturnType<typeof setTimeout> | undefined;

updateNotes.addEventListener('click', () => void api.updates.openNotes());
updateReleases.addEventListener('click', () => void api.updates.openReleases());
updateLater.addEventListener('click', () => closeUpdate());
updateInstall.addEventListener('click', () => void installUpdate());
updateLink.addEventListener('click', () => void reopenUpdate());
updateDialog.addEventListener('cancel', (e) => {
  e.preventDefault(); // Esc = Later, never while downloading or installing
  if (!updateRunning) closeUpdate();
});
updateDialog.addEventListener('close', renderUpdateLink);

/** "Update to X" next to the version label: only while a newer version is known and its dialog is closed. */
function renderUpdateLink(): void {
  updateLink.hidden = !updateOffer || updateRunning || updateDialog.open;
  if (updateOffer) updateLink.textContent = strings.update.link(updateOffer);
}

function closeUpdate(): void {
  updateDeferred = true;
  updateDialog.close();
  void api.updates.later();
}

async function installUpdate(): Promise<void> {
  updateError.textContent = '';
  updateInstall.disabled = true;
  const error = await api.updates.install().catch(() => null);
  updateInstall.disabled = false;
  if (error) updateError.textContent = strings.update.busy;
}

/** The corner link: the same dialog again; during a sign-in or the memory assistant, the busy message. */
async function reopenUpdate(): Promise<void> {
  if (!updateOffer) return;
  clearTimeout(updateRetry);
  const error = await api.updates.show().catch(() => null);
  renderUpdate({ phase: 'available', version: updateOffer });
  if (error) updateError.textContent = strings.update.busy;
}

function showUpdate(status: UpdateStatus): void {
  clearTimeout(updateRetry); // newer news take its place
  if (status.phase === 'none') {
    updateOffer = null;
    if (updateDialog.open && !updateRunning) updateDialog.close();
    renderUpdateLink();
    return;
  }
  if (status.phase === 'available') {
    updateOffer = status.version;
    updateDeferred ||= status.deferred === true;
    // After Later the corner link is enough. Never on top of another dialog: it waits until that one is closed.
    if (updateDeferred && !updateDialog.open) return renderUpdateLink();
    if (!updateDialog.open && document.querySelector('dialog[open]')) {
      renderUpdateLink();
      updateRetry = setTimeout(() => showUpdate(status), 1_000);
      return;
    }
  }
  renderUpdate(status);
}

function renderUpdate(status: Exclude<UpdateStatus, { phase: 'none' }>): void {
  const view = updateView(status);
  if (!view) return;
  const wasRunning = updateRunning;
  updateRunning = view.running;
  byId('update-title').textContent = view.title === 'available' ? strings.update.title(view.version)
    : view.title === 'updating' ? strings.update.updatingTitle(view.version)
      : strings.update.failedTitle(view.version);
  byId('update-body').textContent = view.body === 'available' ? strings.update.body
    : view.body === 'downloading' && status.phase === 'downloading' ? strings.update.downloading(status.percent)
      : view.body === 'installing' ? strings.update.installing
        : strings.update.failed;
  updateProgress.hidden = view.progress === null;
  updateProgress.value = view.progress ?? 0;
  updateError.textContent = '';
  updateReleases.hidden = !view.showReleases;
  updateNotes.hidden = !view.showNotes;
  updateInstall.hidden = view.primary === null;
  if (view.primary) {
    updateInstall.textContent = view.primary === 'tryAgain' ? strings.update.tryAgain : strings.update.install;
  }
  updateLater.hidden = view.dismiss === null;
  if (view.dismiss) {
    updateLater.textContent = view.dismiss === 'close' ? strings.update.close : strings.update.later;
  }
  if (!updateDialog.open) {
    openModal(updateDialog);
    if (view.primary) updateInstall.focus();
  } else if (wasRunning && view.primary) {
    updateInstall.focus();
  }
  renderUpdateLink();
}

api.updates.onStatus(showUpdate);

// ---------- What's new (1.0.3) ----------

const whatsNewDialog = byId<HTMLDialogElement>('whatsnew');
const whatsNewList = byId('whatsnew-list');
const whatsNewClose = byId('whatsnew-close');
byId('whatsnew-notes').textContent = strings.whatsNew.releaseNotes;
byId('whatsnew-repo').textContent = strings.whatsNew.repo;
whatsNewClose.textContent = strings.whatsNew.close;
byId('whatsnew-notes').addEventListener('click', () => void api.openVersionNotes());
byId('whatsnew-repo').addEventListener('click', () => void api.openRepo());
whatsNewClose.addEventListener('click', () => whatsNewDialog.close());

function openWhatsNew(title: string, entries: ChangelogEntry[], newVersions: string[] = []): void {
  byId('whatsnew-title').textContent = title;
  whatsNewList.replaceChildren(...releaseList(entries, newVersions));
  openModal(whatsNewDialog);
  whatsNewList.scrollTop = 0;
  whatsNewClose.focus();
}

/** True when it opened. Once after an update: the whole history, the versions new since the last one seen tagged "New" (1.0.4).
 *  Never on top of another dialog; the version counts as seen only when the dialog opens. */
async function showWhatsNew(): Promise<boolean> {
  const fresh = await api.whatsNew().catch(() => []);
  if (fresh.length === 0) return false;
  const history = await api.history().catch(() => []);
  while (document.querySelector('dialog[open]')) await new Promise((r) => setTimeout(r, 1_000));
  openWhatsNew(strings.whatsNew.title(state.version), history.length > 0 ? history : fresh, fresh.map((e) => e.version));
  void api.whatsNewSeen();
  return true;
}

/** The "What's new" corner link (1.0.4): the whole history (an empty list shows one line and the two links). */
async function showHistory(): Promise<void> {
  openWhatsNew(strings.whatsNew.historyTitle, await api.history().catch(() => []));
}

// ---------- First-run tour (1.5.0) ----------

const tourOffer = byId('tour-offer');
tourOffer.setAttribute('aria-label', strings.tour.offerLabel);
byId('tour-start').textContent = strings.tour.start;
byId('tour-refuse').textContent = strings.tour.refuse;
byId('tour-start').addEventListener('click', () => startTour());
byId('tour-refuse').addEventListener('click', () => {
  gear.focus();
  tourAnswered();
  toast(strings.tour.later);
});
const tour = new Tour(byId<HTMLDialogElement>('tour'), () => closeMenu(), (finished) => { if (!finished) toast(strings.tour.later); });
const aroundTour = new ResizeObserver(() => tour.refresh()); // the name or the update link may come late
for (const part of document.querySelectorAll('.greeting, .corner')) aroundTour.observe(part);

/** Offered until it is taken or refused, then never again. Not when it cannot be saved either: only until it closes. */
function tourAnswered(): void {
  tourOffer.hidden = true;
  if (!state.settings || state.settings.tourOffered) return;
  state.settings.tourOffered = true;
  void api.settings?.set({ tourOffered: true }).catch(() => undefined);
}

function startTour(): void {
  gear.focus(); // where the focus goes back to, and where the tour is found again
  tourAnswered();
  const named = (name: string) => () => [document.querySelector(`[data-tour="${name}"]`)];
  const text = strings.tour.steps;
  const step = ({ title, text: body }: { title: string; text: string }, parts: TourStep['parts'], enter?: () => void): TourStep => (
    { title, text: aboutApp(body), parts, enter });
  // An added account shows more in its menu than Main.
  const owner = (): HTMLElement | null => {
    const all = byId('cards').querySelectorAll<HTMLElement>('.card-menu');
    return all[1] ?? all[0] ?? null;
  };
  tour.start([
    step(text.greeting, () => [...document.querySelectorAll('[data-tour="greeting"] > *')]),
    // One card: a whole row leaves no room beside it in a small window.
    step(text.cards, () => [document.querySelector('[data-tour="cards"] .card')], () => byId('cards').scrollTo({ left: 0 })),
    { ...text.switch, parts: named('switch') },
    step(text.menu, () => [owner(), menu], () => {
      const button = owner();
      const account = shownAccounts().find((a) => a.id === button?.parentElement?.dataset.id);
      if (!button || !account || menuOwner) return;
      button.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      openMenu(account, button);
    }),
    step(inAntigravity() ? text.addAntigravity : text.add, named('add')),
    step(text.settings, named('settings')),
    step(text.corner, named('corner')),
  ], openModal);
}

/** A line in the corner, so it is never in the way of opening an account. */
async function offerTour(updated: boolean): Promise<void> {
  if (!state.settings || state.settings.tourOffered) return;
  while (document.querySelector('dialog[open]')) await new Promise((r) => setTimeout(r, 500));
  if (state.settings.tourOffered) return;
  byId('tour-offer-text').textContent = updated ? strings.tour.offerUpdated : strings.tour.offerNew;
  tourOffer.hidden = false;
}

// ---------- Start ----------

document.documentElement.lang = LOCALE;
document.title = strings.appName;
byId('app-name').textContent = strings.appName;
byId('cards').setAttribute('aria-label', strings.accounts);
const add = byId('add-account');
add.addEventListener('click', () => void addNew());

state = await api.getState();
const version = byId('version');
/** The path has the Windows user name in it. */
const renderVersionTip = (): void => { version.title = state.settings?.privacy ? '' : strings.logs(state.timingsLog); };
renderVersionTip();
version.textContent = strings.version(state.version);
version.addEventListener('click', () => void api.openVersionNotes());
const whatsNewLink = byId('whatsnew-link');
whatsNewLink.textContent = strings.whatsNew.link;
whatsNewLink.addEventListener('click', () => void showHistory());
// "Copy diagnostics" (0.7.0): the main process builds the report; the link says "Copied" for ~1 s.
const diagnostics = byId<HTMLButtonElement>('diagnostics');
diagnostics.textContent = strings.diagnostics.link;
let diagnosticsTimer: ReturnType<typeof setTimeout> | undefined;
diagnostics.addEventListener('click', async () => {
  const copied = await api.copyDiagnostics().catch(() => false);
  diagnostics.textContent = copied ? strings.diagnostics.copied : strings.diagnostics.failed;
  clearTimeout(diagnosticsTimer);
  diagnosticsTimer = setTimeout(() => { diagnostics.textContent = strings.diagnostics.link; }, 1_000);
});
// Settings (1.2.0): only in a shell that has them.
const gear = byId<HTMLButtonElement>('settings-open');
if (state.settings && api.settings) {
  const mainView = [document.querySelector<HTMLElement>('main')!, document.querySelector<HTMLElement>('.corner')!, gear.parentElement!];
  const settingsPage = new SettingsPage(api, state.settings, (next) => {
    const greetingChanged = next.settings?.greeting !== state.settings?.greeting;
    state = next;
    addSwitch(); // imported Antigravity accounts can be the first ones here
    renderCards();
    renderName();
    renderVersionTip();
    if (greetingChanged) {
      greetingTemplate = null;
      updateGreetingForTime();
    }
  }, () => {
    for (const el of mainView) el.hidden = false;
    (openedFrom?.isConnected ? openedFrom : gear).focus();
  }, async () => await ask({
    title: strings.settings.resetTitle, body: strings.settings.resetBody, confirm: strings.settings.resetConfirm, danger: true,
  }) !== null, startTour, toast);
  settingsView = settingsPage;
  const addSwitch = (): void => {
    if (!state.antigravity || appSwitch) return;
    appSwitch = new AppSwitch(state.settings!.provider, (provider) => {
      closeMenu();
      fadeLook();
      settingsPage.setProvider(provider);
      renderCards();
      renderSignInAvailability();
      slideCards(provider === 'antigravity' ? 1 : -1);
    });
    byId('top').prepend(appSwitch.element);
    appSwitch.ready();
  };
  addSwitch();
  let openedFrom: HTMLElement | null = null;
  const openSettings = (): void => {
    closeMenu();
    openedFrom = document.activeElement === document.body ? null : document.activeElement as HTMLElement | null;
    for (const el of mainView) el.hidden = true;
    settingsPage.open();
  };
  gear.parentElement!.hidden = false; // an empty landmark is not announced
  gear.title = strings.settings.open;
  gear.setAttribute('aria-label', strings.settings.title);
  gear.addEventListener('click', openSettings);
  document.addEventListener('keydown', (e) => {
    if (document.querySelector('dialog[open]')) return;
    if (e.key === ',' && e.ctrlKey && !e.altKey && !settingsPage.isOpen) {
      e.preventDefault();
      openSettings();
    } else if (e.key === 'Escape') void settingsPage.close();
  });
  // Before the cards are shown: the window is still hidden, so the first thing on screen has the right colours.
  await applyTheme(api, state.settings).catch(() => undefined);
  if (new URLSearchParams(location.search).has('settings')) { // drawn again in another language, from the settings
    openSettings();
    byId('setting-language').focus();
  }
}
updateGreetingForTime();
renderName();
renderCards();
renderSignInAvailability();
// Right after the cards are in the page: the startup time is logged and the cookie checks start (background).
// Not requestAnimationFrame: the window is still hidden until ready-to-show, where frames may not run.
setTimeout(() => void api.cardsShown(), 0);
setInterval(() => {
  updateGreetingForTime(); // follows time-of-day slot boundaries
  for (const el of byId('cards').querySelectorAll<HTMLElement>('.opened')) el.textContent = strings.openedAgo(ago(Number(el.dataset.at), Date.now()));
}, 30_000);
void pollRunning();
if (state.signIn) showSignIn(state.signIn); // a sign-in resumed on startup
void Promise.resolve(api.shortcuts?.onRequest(() => void openRequested().catch(() => undefined))).catch(() => undefined)
  .then(openRequested).catch(() => undefined).then(showWhatsNew).then(offerTour).catch(() => undefined);
