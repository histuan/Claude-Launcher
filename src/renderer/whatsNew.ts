// "What's new" dialog content (1.0.3): one block per version from the bundled CHANGELOG.md, newest first.
// Every text comes from the changelog as plain text and goes in as a text node.
import type { ChangelogEntry } from '../core/api.js';
import { h } from './dom.js';
import { strings } from './strings.js';

function release(entry: ChangelogEntry): HTMLElement {
  const heading = h('h3', {}, entry.version);
  if (entry.current) heading.append(h('span', { class: 'tag current' }, strings.whatsNew.current));
  if (entry.beta) heading.append(h('span', { class: 'tag' }, strings.whatsNew.beta));
  if (entry.date) heading.append(h('span', { class: 'date' }, entry.date));

  const block = h('section', { class: entry.current ? 'release current' : 'release' }, heading);
  if (entry.highlights.length > 0) block.append(h('ul', {}, ...entry.highlights.map((line) => h('li', {}, line))));
  if (entry.details.length > 0) {
    const summary = h('summary', {}, strings.whatsNew.showDetails);
    const details = h('details', {}, summary, ...entry.details.flatMap((group) => [
      h('h4', {}, group.heading),
      h('ul', {}, ...group.items.map((line) => h('li', {}, line))),
    ]));
    details.addEventListener('toggle', () => {
      summary.textContent = details.open ? strings.whatsNew.hideDetails : strings.whatsNew.showDetails;
    });
    block.append(details);
  }
  return block;
}

/** The versions as DOM nodes, or one line of text when there is nothing to show (file missing). */
export function releaseList(entries: ChangelogEntry[]): HTMLElement[] {
  return entries.length > 0 ? entries.map(release) : [h('p', { class: 'empty' }, strings.whatsNew.empty)];
}
