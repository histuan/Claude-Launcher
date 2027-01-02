// "What's new" dialog content (1.0.3): one block per version from the bundled CHANGELOG.md, newest first.
// Every text comes from the changelog as plain text and goes in as a text node.
import type { ChangelogEntry } from '../core/api.js';
import { h } from './dom.js';
import { strings } from './strings.js';

function release(entry: ChangelogEntry, isNew: boolean): HTMLElement {
  const heading = h('h3', {}, entry.version);
  if (entry.current) heading.append(h('span', { class: 'tag current' }, strings.whatsNew.current));
  if (isNew) heading.append(h('span', { class: 'tag current' }, strings.whatsNew.new));
  if (entry.beta) heading.append(h('span', { class: 'tag' }, strings.whatsNew.beta));
  if (entry.date) heading.append(h('span', { class: 'date' }, entry.date));

  const block = h('section', { class: entry.current ? 'release current' : 'release' }, heading);
  if (entry.highlights.length > 0) block.append(h('ul', { lang: 'en' }, ...entry.highlights.map((line) => h('li', {}, line))));
  if (entry.details.length > 0) {
    const summary = h('summary', {}, strings.whatsNew.showDetails);
    const details = h('details', {}, summary, ...entry.details.flatMap((group) => [
      h('h4', { lang: 'en' }, group.heading),
      h('ul', { lang: 'en' }, ...group.items.map((line) => h('li', {}, line))),
    ]));
    details.addEventListener('toggle', () => {
      summary.textContent = details.open ? strings.whatsNew.hideDetails : strings.whatsNew.showDetails;
    });
    block.append(details);
  }
  return block;
}

/** The versions as DOM nodes (those in newVersions tagged "New"), or one line of text when there is nothing to show. */
export function releaseList(entries: ChangelogEntry[], newVersions: string[] = []): HTMLElement[] {
  return entries.length > 0
    ? entries.map((entry) => release(entry, newVersions.includes(entry.version)))
    : [h('p', { class: 'empty' }, strings.whatsNew.empty)];
}
