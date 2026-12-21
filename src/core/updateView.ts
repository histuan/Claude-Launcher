// Pure view mapping for the self-update dialog (Phase 8A, #32): no Node or DOM.
import type { UpdateStatus } from './api.js';

export type UpdateTitleKey = 'available' | 'updating' | 'failed';
export type UpdateBodyKey = 'available' | 'downloading' | 'installing' | 'failed';
export type UpdatePrimaryKey = 'install' | 'tryAgain';
export type UpdateDismissKey = 'later' | 'close';

export interface UpdateDialogView {
  version: string;
  running: boolean;
  title: UpdateTitleKey;
  body: UpdateBodyKey;
  /** Download percentage (0–100) while downloading, 100 while installing, null when hidden. */
  progress: number | null;
  showReleases: boolean;
  showNotes: boolean;
  primary: UpdatePrimaryKey | null;
  dismiss: UpdateDismissKey | null;
}

export function updateView(status: UpdateStatus): UpdateDialogView | null {
  switch (status.phase) {
    case 'none':
      return null;
    case 'available':
      return {
        version: status.version,
        running: false,
        title: 'available',
        body: 'available',
        progress: null,
        showReleases: false,
        showNotes: true,
        primary: 'install',
        dismiss: 'later',
      };
    case 'downloading':
      return {
        version: status.version,
        running: true,
        title: 'updating',
        body: 'downloading',
        progress: status.percent,
        showReleases: false,
        showNotes: false,
        primary: null,
        dismiss: null,
      };
    case 'installing':
      return {
        version: status.version,
        running: true,
        title: 'updating',
        body: 'installing',
        progress: 100,
        showReleases: false,
        showNotes: false,
        primary: null,
        dismiss: null,
      };
    case 'failed':
      return {
        version: status.version,
        running: false,
        title: 'failed',
        body: 'failed',
        progress: null,
        showReleases: true,
        showNotes: false,
        primary: 'tryAgain',
        dismiss: 'close',
      };
  }
}
