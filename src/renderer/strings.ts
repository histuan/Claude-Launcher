// Every user-facing text lives here, in English; strings.pt.ts has the same keys in Portuguese.
import type { ActionError, OpenAt, StartStep } from '../core/api.js';
import type { AgoUnit, CardBadge, CardColor, CardStatus } from '../core/card.js';
import type { DetailsError } from '../core/details.js';
import { MAX_MEMORY_CHARS, type MemoryTextError } from '../core/memories.js';
import type { MemoryZipError } from '../core/memoryZip.js';
import type { DiagnosticsText } from '../core/diagnostics.js';
import type { GreetingSlot } from '../core/greeting.js';
import type { Language, Settings, Theme } from '../core/settings.js';
import { portuguese } from './strings.pt.js';

const MEMORY_LIMIT = MAX_MEMORY_CHARS.toLocaleString('en');
const ago = new Intl.RelativeTimeFormat('en', { numeric: 'auto' });

const english = {
  appName: 'Multi-Account Launcher for AI',
  /** First template in each slot is the classic line (weighted higher and used when varied greetings are off). */
  greetings: {
    lateNight: [
      'Good evening, {name}',
      'Still up, {name}?',
      'Night owl mode, {name}',
      'Burning the midnight oil, {name}',
      'Quiet hours, {name}',
      "The city's asleep, {name}",
      'Past midnight, {name}',
      'Moonlight shift, {name}?',
    ],
    earlyMorning: [
      'Good morning, {name}',
      'Early start, {name}',
      'Up with the sun, {name}',
      'First light, {name}',
      'Coffee first, {name}?',
    ],
    morning: [
      'Good morning, {name}',
      'Morning, {name}',
      'Ready when you are, {name}',
      'Fresh start, {name}',
      'Where to today, {name}?',
      "What's the plan, {name}?",
    ],
    midday: [
      'Good afternoon, {name}',
      'Lunch break, {name}?',
      'Halfway through, {name}',
      'Had lunch yet, {name}?',
    ],
    afternoon: [
      'Good afternoon, {name}',
      'Afternoon, {name}',
      'Back at it, {name}',
      'Second wind, {name}?',
      "How's the day going, {name}?",
      'Coffee break, {name}?',
    ],
    evening: [
      'Good evening, {name}',
      'Evening, {name}',
      'How was your day, {name}?',
      'Home stretch, {name}',
    ],
    night: [
      'Good evening, {name}',
      'Winding down, {name}?',
      'One more thing, {name}?',
      'Last one of the day, {name}?',
      'Night shift, {name}?',
    ],
  } satisfies Record<GreetingSlot, readonly string[]>,
  /** Added to every slot. */
  anyTimeGreetings: [
    'Welcome back, {name}',
    'Which one today, {name}?',
    'Hey, {name}',
  ] as readonly string[],
  /** Added on that day of the week (0 = Sunday, as in Date.getDay). */
  dayGreetings: {
    0: ['Slow Sunday, {name}?', 'Weekend mode, {name}'],
    1: ['New week, {name}'],
    5: ['Happy Friday, {name}'],
    6: ['Weekend mode, {name}'],
  } as Readonly<Partial<Record<number, readonly string[]>>>,
  rareGreetings: [
    'Hello again, {name}',
    'Fancy seeing you here, {name}',
    "Plot twist: it's {name}",
    'The cards missed you, {name}',
  ] as readonly string[],
  /** Used only if Windows gives no name at all. */
  greetingNoName: 'there',
  editName: 'Edit name',
  yourName: 'Your name',
  accounts: 'Accounts',
  mainAccount: 'Main',
  /** Small fixed badge on a card; Main keeps it when renamed. */
  badges: {
    main: 'Main',
  } satisfies Record<CardBadge, string>,
  /** Bottom-right corner, e.g. "v0.6.2": opens its release page on GitHub. */
  version: (version: string) => `v${version}`,
  /** Tooltip of the version label. */
  logs: (file: string) => `Logs: ${file}`,
  openAccount: (name: string) => `Open ${name}`,
  /** Tooltip of the first nine cards. */
  openKey: (key: number) => `Press ${key} to open`,
  /** Tooltip of the cards that can change places. */
  moveCard: 'Drag, or Alt + arrows, to move',
  accountOptions: (name: string) => `Options for ${name}`,
  menu: {
    rename: 'Rename',
    editDetails: 'Edit details',
    changePhoto: 'Change photo',
    /** Shown only when the card has a photo. */
    removePhoto: 'Back to the initial',
    remove: 'Remove',
    /** Every extra account (1.0.1): a click on the card always opens it. */
    signIn: 'Sign in again',
    /** 1.4.0: opens the account on one of these screens of Claude. */
    openAt: 'Open at…',
    createShortcut: 'Create desktop shortcut',
    /** 1.4.0: the dots that give a card its color. */
    color: 'Card color',
    colors: { clay: 'Clay', blue: 'Blue', green: 'Green', yellow: 'Yellow', purple: 'Purple', teal: 'Teal' } satisfies Record<CardColor | 'clay', string>,
    openAtTitle: 'Open at',
    openAtPlaces: { chat: 'New chat', code: 'New Code session', cowork: 'New Cowork task', usage: 'Usage' } satisfies Record<OpenAt, string>,
    close: 'Close this account',
    /** Tooltip of the greyed "Close this account". */
    closeOff: 'This account is not running',
    receiveMemories: 'Receive memories from…',
    /** Title above the list of source accounts. */
    memoriesFrom: 'Receive memories from',
    /** Last line of that list: the same list, for the instructions. */
    instructionsInstead: 'Instructions instead…',
    instructionsFrom: 'Receive instructions from',
    /** Tooltips of the greyed "Receive memories from…". */
    memoriesSignedOut: 'Sign in to this account first',
    memoriesNoSource: 'No other signed-in account to copy from',
  },
  /** Settings page (1.2.0). */
  settings: {
    title: 'Settings',
    open: 'Settings (Ctrl+,)',
    back: 'Back (Esc)',
    notSaved: 'The setting could not be saved. Nothing was changed.',
    logsFailed: 'The folder could not be opened.',
    appearance: 'Appearance',
    theme: 'Theme',
    themes: { system: 'System', light: 'Light', warm: 'Warm dark', graphite: 'Graphite' } satisfies Record<Theme, string>,
    /** Under the themes, while the Antigravity side is on. */
    themeElsewhere: 'For the Claude side. Antigravity has a look of its own.',
    language: 'Language',
    languages: { system: 'Same as Windows', en: 'English', pt: 'Português (Brasil)' } satisfies Record<Language, string>,
    privacy: 'Privacy mode',
    privacyHint: 'Hides e-mails, photos, real names and your name in the greeting',
    greeting: 'Greeting',
    greetings: { varied: 'Changes through the day', classic: 'Always the classic one' } satisfies Record<Settings['greeting'], string>,
    opening: 'Opening an account',
    afterOpen: 'After it opens',
    afterOpens: { close: 'Close the launcher', stay: 'Keep the launcher open' } satisfies Record<Settings['afterOpen'], string>,
    copyEmail: 'Copy the e-mail when signing in',
    copyEmailHint: 'From a card, ready to paste on the sign-in screen',
    launcher: 'The launcher',
    atLogin: 'Open when Windows starts',
    logs: 'Log',
    logsHint: 'What the launcher did and how long it took',
    openLogs: 'Open folder',
    reset: 'Reset settings',
    resetHint: 'Accounts, names and photos stay as they are',
    resetButton: 'Reset…',
    resetTitle: 'Reset settings?',
    resetBody: 'Every setting goes back to how it was at first. Your accounts, names and photos stay as they are.',
    resetConfirm: 'Reset',
    otherPc: 'On another PC',
    exportCards: 'Export accounts',
    exportHint: 'Names, e-mails, photos and settings in a file. No sign-ins',
    exportButton: 'Export',
    exported: (file: string) => `In Downloads: ${file}`,
    exportFailed: 'The file could not be saved in Downloads.',
    importCards: 'Import accounts',
    importHint: 'Adds the ones missing here and uses the settings of the file',
    importButton: 'Choose file…',
    imported: (cards: number) => (cards === 0 ? 'Settings imported. Every account was already here'
      : cards === 1 ? 'Settings and 1 account imported' : `Settings and ${cards} accounts imported`),
    importFailed: 'The accounts could not be imported. Nothing was changed.',
    notExported: 'This file did not come from Export accounts.',
    help: 'Help',
    tour: 'Take the tour',
    tourHint: 'One minute, every part of the launcher',
    tourButton: 'Start',
    report: 'Report a problem',
    reportHint: 'Opens a form on GitHub and copies the diagnostics to paste in it',
    reportButton: 'Open form',
    reportFailed: 'The browser could not be opened.',
    reportNotCopied: 'The diagnostics could not be copied: do not paste in the form. Try “Copy diagnostics” on the main screen.',
  },
  /** First-run tour (1.5.0). */
  tour: {
    offerNew: 'First time here?',
    offerUpdated: 'There is a tour now.',
    offerLabel: 'Tour',
    start: 'Show me around',
    refuse: 'Not now',
    /** After Not now or Skip. */
    later: 'The tour is in Settings → Help',
    skip: 'Skip',
    back: 'Back',
    next: 'Next',
    done: 'Done',
    count: (step: number, of: number) => `${step} of ${of}`,
    steps: {
      greeting: { title: 'Your greeting', text: 'It changes through the day. Point at your name to change it.' },
      cards: {
        title: 'Your accounts',
        text: 'Click a card to open that account in its own Claude window. The keys 1 to 9 do the same. “Running” means it is already open.',
      },
      switch: {
        title: 'Claude or Antigravity',
        text: 'Each side has its own accounts. Changing sides closes nothing.',
      },
      menu: { title: 'Card menu', text: 'Name, photo, color, a desktop shortcut and everything else about that account.' },
      add: {
        title: 'Another account',
        text: 'A blank Claude window opens for you to sign in. Your main Claude closes for a moment and comes back.',
      },
      addAntigravity: { title: 'Another account', text: 'The new card opens an Antigravity window of its own, where you sign in.' },
      settings: { title: 'Settings', text: 'Themes, language, privacy mode, what happens after an account opens, and this tour again.' },
      corner: { title: 'What’s new', text: 'What changed in each version. “Copy diagnostics” gathers what a problem report needs.' },
    },
  },
  comingSoon: 'Available in a later version',
  rename: {
    title: 'Rename account',
    save: 'Save',
  },
  remove: {
    title: 'Remove account?',
    body: (name: string) => `“${name}” will be removed from the launcher and its Claude profile folder deleted.`,
    confirm: 'Remove',
    /** The account is running: closing it is part of the removal. */
    runningBody: (name: string) => `Claude is open with “${name}”. It will be closed, then the account removed from the `
      + 'launcher and its Claude profile folder deleted.',
    closeAndRemove: 'Close and remove',
  },
  add: {
    title: 'Add account',
    body: "Your main Claude closes while you sign in (it reopens afterwards if its window was open). "
      + "Don't close the launcher until it finishes.",
    confirm: 'Continue',
  },
  signIn: {
    title: (name: string) => `Sign in to “${name}”`,
    /** A click on the card of an account that is signed out (#59). */
    ended: {
      title: (name: string) => `“${name}” is signed out`,
      body: 'Claude would open on its sign-in screen, and signing in there does not work for this account.',
      open: 'Open anyway',
    },
    body: "Your main Claude closes while you sign in (it reopens afterwards if its window was open). "
      + "Don't close the launcher until it finishes.",
    start: 'Continue',
    waiting: {
      title: 'Use the new Claude window to sign in',
      body: 'A blank Claude window opened. Sign in there with the account for this card (email or Google). '
        + 'The launcher notices it by itself.',
      emailCopied: ' This account\'s e-mail is already copied: just paste it there.',
    },
    /** Shown at once after the click, until the sign-in window is up. */
    starting: {
      title: 'Getting a sign-in window ready',
      steps: {
        closing: 'Closing Claude…',
        preparing: 'Preparing a clean profile…',
        opening: 'Opening sign-in window…',
      } satisfies Record<StartStep, string>,
    },
    saving: {
      title: 'Saving the session',
      body: 'Waiting for Claude to save the sign-in (up to about 45 seconds), then putting your main Claude back.',
    },
    confirm: 'I\'ve signed in',
    checking: (seconds: number) => `Checking… (${seconds} s)`,
    notFound: 'No sign-in found yet. Sign in in the Claude window. If you are already signed in there, press '
      + 'I\'m signed in to finish anyway.',
    /** After notFound (1.0.1): finishes without the sign-in signal. */
    finishByHand: 'I\'m signed in',
    /** No cookie database write within ~45 s: nothing moved yet. */
    notSaved: {
      title: 'The sign-in was not saved yet',
      body: 'Claude has not saved the sign-in to disk yet (it does so about every 30 seconds). Wait longer, or '
        + 'cancel to put your main Claude back.',
      waitLonger: 'Wait longer',
    },
    failed: {
      title: 'Could not finish the sign-in',
      body: (stashPath: string | null) => (stashPath
        ? `Your main Claude profile is safe in:\n${stashPath}\nOpen the launcher again to restore it.`
        : 'Your main Claude profile is back in place. Try again.'),
    },
  },
  /** Startup dialog when the last sign-in was interrupted (shown by the main process). */
  recovery: {
    title: 'A sign-in was interrupted',
    body: (name: string) => `The launcher closed while signing in to “${name}”. Your main Claude profile was set aside, `
      + 'not lost. Restore it now, or continue the sign-in.',
    restore: 'Restore main profile',
    continue: 'Continue sign-in',
    noRecord: {
      title: 'Your main Claude profile was set aside',
      body: (found: { folder: string; place: string | null }[], record: string | null) => 'A sign-in did not finish, and '
        + 'the launcher has no usable record of it. Nothing was changed, and your main Claude profile is safe.\n\nTo '
        + 'restore it, close Claude first. '
        + found.map(({ folder, place }) => (place ? `Move this folder:\n${folder}\nto:\n${place}`
          : `Move this folder back to where it was:\n${folder}`)).join('\n\n')
        + '\n\nIf there is already a folder in that place, move that one somewhere else first, such as your Desktop. Do '
        + 'not delete it.'
        + (record ? `\n\nThen delete this file:\n${record}` : ''),
    },
  },
  /** Short notices at the bottom of the window. */
  shortcutCreated: (name: string) => `On your desktop: “${name}”`,
  cardMoved: (name: string, place: number, cards: number) => `${place} of ${cards}: “${name}”`,
  shortcutFailed: 'The shortcut could not be created',
  errors: {
    gone: {
      title: 'This card no longer exists',
      body: 'The shortcut points to a card that was removed. You can delete the shortcut.',
    },
    notInstalled: {
      title: 'Claude is not installed',
      body: 'Install the Claude desktop app, then try again.',
    },
    lookupFailed: {
      title: 'Couldn\'t find Claude in time',
      body: 'Try again.',
    },
    launchFailed: {
      title: 'Could not open Claude',
      body: 'Something went wrong while starting Claude. Try again.',
    },
    running: {
      title: 'Close this account first',
      body: 'Claude is open with this account. Choose “Close this account” in its ⋯ menu, then try again.',
    },
    folder: {
      title: 'Could not change the profile folder',
      body: 'Nothing was changed. Close Claude for this account and try again.',
    },
    simulated: {
      title: 'Turned off in this test mode',
      body: 'The launcher was started with --simulate-claude-change, which saves nothing. Adding, signing in, '
        + 'removing and photos are off. Start the launcher the usual way to use them.',
    },
    noProfile: {
      title: 'Sign-in is turned off',
      body: 'The launcher could not find your main Claude profile with confidence, so it will not move anything. '
        + 'Opening your accounts still works. Open Claude once, sign in, then restart the launcher. '
        + 'The folders it checked are listed in sign-in-check.log, in the launcher\'s data folder.',
    },
    profileInUse: {
      title: 'Your Claude folder is in use',
      body: 'A program started from your main Claude profile folder is still running (for example Claude Code in a '
        + 'terminal). Nothing was changed. Close it, then try again.',
    },
    pending: {
      title: 'A previous sign-in is not finished',
      body: 'Close and reopen the launcher to restore your main Claude profile first.',
    },
    defaultRunning: {
      title: 'Could not close your main Claude',
      body: 'Nothing was changed. Close Claude yourself, then try again.',
    },
    reopened: {
      title: 'Claude was opened again',
      body: 'Close it and try again.',
    },
    noWindow: {
      title: 'Claude is starting in the background',
      body: 'Claude started, but its window has not appeared yet. Wait a few seconds, then click the card again.',
    },
    closeFailed: {
      title: 'Could not close this account',
      body: 'Claude is still running with this account. Try again, or end it in Task Manager.',
    },
    disk: {
      title: 'Not enough disk space',
      body: 'Free at least 500 MB on the system drive, then try again.',
    },
    notSignedIn: {
      title: 'That account is not signed in',
      body: 'Pick another account to copy the memories from.',
    },
  } satisfies Record<ActionError, { title: string; body: string }>,
  ok: 'OK',
  cancel: 'Cancel',
  addAccount: 'Add account',
  /** The switch in the top right corner (2.0.0). */
  apps: { label: 'App', claude: 'Claude', antigravity: 'Antigravity' },
  antigravity: {
    addAccount: 'Add Google account',
    addTitle: 'Add Google account',
    addBody: 'Antigravity opens signed out, in its own window. Sign in there, and check the e-mail: the browser may '
      + 'offer another Google account first.',
    addConfirm: 'Add and open',
    addFailed: { title: 'Could not add the account', body: 'Nothing was changed. Try again.' },
    editBody: 'Type the ones of this Google account. The launcher does not read them from Antigravity.',
  },
  signInOff: 'Adding accounts is turned off: the main Claude profile was not found.',
  /** Tooltip of what --simulate-claude-change turns off (1.0.1). */
  simulatedOff: 'Turned off: the launcher was started with --simulate-claude-change (a test mode that saves nothing).',
  status: {
    running: 'Running',
    runningSignedOut: 'Running · Not signed in',
    hidden: 'Running (hidden)',
    checking: 'Checking…',
    signedOut: 'Not signed in',
  } satisfies Record<CardStatus, string>,
  /** First line of the tooltip of a card whose Claude runs without a window. */
  showHidden: 'Claude is open without a window. Click to show it.',
  /** In the place of "Running" while the account is closed. */
  openedAgo: (past: [number, AgoUnit] | null) => (past ? ago.format(-past[0], past[1]) : 'just now'),
  lastOpened: (when: Date) => `Last opened: ${when.toLocaleString('en', { dateStyle: 'medium', timeStyle: 'short' })}`,
  /** Add account and Edit details (WINDOWS.md §5: typed by the person, not read from Claude). */
  details: {
    editTitle: (name: string) => `Details of “${name}”`,
    editBody: 'Type them as they appear in Claude (Settings → Account). The launcher does not read them from Claude.',
    cardName: 'Card name',
    email: 'Email',
    realName: 'Account name (optional)',
    save: 'Save',
    nameMissing: 'Type a name for the card.',
    /** Not an error: the same account can have two cards. */
    emailUsed: (name: string) => `“${name}” already uses this email.`,
    errors: {
      emailMissing: 'Type the email of this Claude account.',
      emailInvalid: 'This does not look like an email address.',
    } satisfies Record<DetailsError, string>,
  },
  /** Receive memories from… (Phase 5.1): a guided copy and paste; the launcher never reads Claude's memories. */
  memories: {
    warning: {
      title: 'Receive memories?',
      body: (source: string, target: string) => `You will copy the memories of “${source}” and import them into `
        + `“${target}”.\n\n`
        + `• They are added to the memories “${target}” already has; nothing there is replaced.\n`
        + '• They may duplicate or contradict what it already remembers.\n'
        + '• Importing memories is experimental in Claude.\n'
        + '• For work accounts, check your organization\'s rules before moving memories between accounts.',
      proceed: 'Proceed',
    },
    openClaude: 'Open Claude',
    copy: {
      title: (source: string) => `Step 1 of 2 · Copy from “${source}”`,
      body: (source: string) => `Open “${source}” in Claude when you're ready, then:`,
      steps: [
        'Settings → Your Claude → Memory (“Open Claude” goes there)',
        'Export memory → Export, and save the .zip in Downloads',
        'It comes in here by itself: check the files to bring. Saved somewhere else? Drop the .zip below',
      ],
      opening: 'Opening Claude…',
      placeholder: 'Drop the exported .zip here, or paste the memories (a .txt or .md file works too)',
      chooseFile: 'Choose a file…',
      reading: 'Reading the .zip…',
      /** The .zip was read: its files are listed with a checkbox each; the box shows the checked ones. */
      fromZip: (files: number, hasProjects: boolean) => (hasProjects
        ? 'projects/ starts unchecked: Project memories would land in the general memory of the other account.'
        : `${files} memory ${files === 1 ? 'file' : 'files'} from the .zip; the box shows the checked ones.`),
      /** Checklist group of the files that are not in a folder. */
      topLevel: 'Top level',
      /** Running total under the checklist; parts > 1 = over the limit, imported in parts in step 2. */
      total: (checked: number, files: number, chars: string, parts: number) => `${checked} of ${files} files · `
        + `${chars} characters` + (parts > 1 ? ` · over ${MEMORY_LIMIT}: imported in ${parts} parts` : ''),
      tip: 'Tip: if Export is not there, ask Claude “Write out all my memories verbatim.” and paste the answer.',
      next: 'Next',
    },
    import: {
      title: (target: string) => `Step 2 of 2 · Import into “${target}”`,
      body: (target: string) => `The memories are on the clipboard. Open “${target}” in Claude when you're ready, then:`,
      steps: [
        'Settings → Your Claude → Memory → Import (“Open Claude” goes straight to the page)',
        'Skip the prompt for the other provider: paste the memories (Ctrl+V), then Add to memory',
        'Read the new entries there and delete the repeated ones',
      ],
      /** Over the limit: whole files in parts, one Start import each. */
      partsBody: (target: string, parts: number, limit: string) => `The memories are in ${parts} parts `
        + `(whole files, each under ${limit} characters). Open “${target}” in Claude and import them one at a time:`,
      partOnClipboard: (part: number, parts: number) => `Part ${part} of ${parts} is on the clipboard.`,
      copyAgain: 'Copy again',
      copyPart: 'Copy part',
      nextPart: 'Next part',
      copied: 'The memories are on the clipboard again.',
      partCopied: (part: number, parts: number) => `Part ${part} of ${parts} is on the clipboard again.`,
      splitSmaller: 'Claude said it\'s too long? Split into smaller parts',
      /** `skipped` = parts before the refused one, left out because they may already be imported. */
      splitUpdated: (parts: number, limit: string, skipped: number) => (skipped > 0
        ? `The rest (from the part Claude refused) is now in ${parts} smaller parts`
        : `Split into ${parts} smaller parts`) + ` (under ${limit} characters each). Part 1 is on the clipboard.`,
      tooManyParts: (max: number) => `Splitting further would need more than ${max} parts. `
        + 'Cancel and uncheck some files in step 1.',
      done: 'Done',
    },
    errors: {
      empty: 'Paste the memories first, or drop the exported .zip.',
    } satisfies Record<Exclude<MemoryTextError, 'tooLong'>, string>, // tooLong: pastedTooLong below
    moreThan: (chars: string) => `more than ${chars}`,
    /** Pasted text (or a .txt / .md file) cannot be split by file: nothing is cut. */
    pastedTooLong: (chars: string) => `This text has ${chars} characters, over the limit of ${MEMORY_LIMIT}. `
      + 'Nothing was cut: drop the exported .zip instead (it is imported in parts, by whole files), or shorten the text.',
    noneChecked: 'Check at least one file.',
    /** One file alone does not fit in a part; files are never cut. */
    fileTooLong: (path: string, chars: string, limit = MEMORY_LIMIT) => `“${path}” alone has ${chars} characters, `
      + `over the limit of ${limit}, and a file is never cut. Uncheck it, or ask Claude to shorten that memory first.`,
    /** Step 2 split-smaller hit a single file larger than the halved limit. */
    splitFileTooLong: (path: string, chars: string, limit: string) => `“${path}” alone has ${chars} characters, `
      + `over the ${limit}-character limit, and a file is never cut. Shorten that memory in Claude, or cancel and `
      + 'uncheck it in step 1.',
    zipErrors: {
      broken: 'This .zip could not be read. Export it again from Claude, or paste the memories.',
      tooBig: 'This .zip has more than 2 MB of memory text (or is over 20 MB): it does not look like a memory export.',
      tooManyEntries: 'This .zip has more than 500 files: it does not look like a memory export.',
      noMemories: 'This .zip has no .md memory files.',
      unsupported: 'This .zip uses a format the launcher cannot read (encrypted or Zip64). Paste the memories instead.',
    } satisfies Record<MemoryZipError, string>,
    fileType: 'Use the exported .zip, or a .txt or .md file.',
  },
  /** The same steps for the instructions Claude follows in every chat. Plain text: nothing to export. */
  instructions: {
    warning: {
      title: 'Receive instructions?',
      body: (source: string, target: string) => `You will copy the instructions of “${source}”, the ones Claude follows in every `
        + `chat, and paste them into “${target}”.\n\n`
        + `• Each account has one box of instructions. You choose there: after the ones “${target}” already has, or in their place.\n`
        + '• For work accounts, check your organization\'s rules before moving instructions between accounts.',
    },
    copy: {
      steps: [
        'Settings → Your Claude → Instructions (“Open Claude” goes there)',
        'Click in the box, select everything (Ctrl+A) and copy (Ctrl+C)',
        'Paste it below (Ctrl+V)',
      ],
      placeholder: 'Paste the instructions here',
    },
    import: {
      title: (target: string) => `Step 2 of 2 · Paste into “${target}”`,
      body: (target: string) => `The instructions are on the clipboard. Open “${target}” in Claude when you're ready, then:`,
      steps: [
        'Settings → Your Claude → Instructions (“Open Claude” goes there)',
        'Paste (Ctrl+V) after what is already there, or select everything first (Ctrl+A) to replace it',
        'Save, if Claude shows a button for it',
      ],
      copied: 'The instructions are on the clipboard again.',
    },
    empty: 'Paste the instructions first.',
    tooLong: (chars: string) => `This text has ${chars} characters, over the limit of ${MEMORY_LIMIT}. Nothing was cut: shorten it.`,
  },
  /** Self-update (Phase 5.2, 0.6.2): asked once per start; nothing is ever forced. */
  update: {
    title: (version: string) => `Version ${version} is available. Install now?`,
    updatingTitle: (version: string) => `Updating to ${version}`,
    body: 'The launcher closes, installs it and opens again by itself.',
    /** Opens the newer version's release page: the bundled changelog cannot know it yet (1.0.3). */
    releaseNotes: 'Release notes on GitHub',
    later: 'Later',
    install: 'Install',
    tryAgain: 'Try again',
    downloading: (percent: number) => `Downloading… ${percent}%`,
    // The install is silent (no installer window): say how long the gap is.
    installing: 'Installing… the launcher opens again in a few seconds.',
    busy: 'Finish the sign-in or the memory import first, then choose Install again.',
    failedTitle: (version: string) => `Couldn't update to version ${version}`,
    failed: 'The update could not be downloaded or installed. Nothing was changed.',
    releases: 'Download it from the Releases page',
    close: 'Close',
    /** Discreet link next to the version label after Later, while a newer version is known. */
    link: (version: string) => `Update to ${version}`,
    /** Started while the update installer still runs. */
    finishing: 'Finishing the update…',
    finishingDetail: 'The launcher opens again by itself in a few seconds.',
    ok: 'OK',
  },
  /** 1.0.3: shown once after an update; 1.0.4: also from the "What's new" corner link. Both show the whole history. */
  whatsNew: {
    link: "What's new",
    title: (version: string) => `What's new in ${version}`,
    historyTitle: 'Version history',
    current: 'Current',
    /** 1.0.4: versions that arrived with this update. */
    new: 'New',
    beta: 'Beta',
    showDetails: 'Show details',
    hideDetails: 'Hide details',
    empty: 'The version history is not available in this build.',
    releaseNotes: 'Release notes on GitHub',
    repo: 'GitHub page',
    close: 'Close',
  },
  /** 1.0.1: self-check after a Claude update; shown only for a new failure. */
  selfCheck: {
    notice: 'A Claude update changed something',
    detail: 'Opening accounts still works. Some "Not signed in" labels may not show until the launcher is updated. '
      + 'Copy diagnostics (bottom-right) has the details.',
  },
  /** 0.7.0: "Copy diagnostics" next to the version label; the report is plain text, nothing personal. */
  diagnostics: {
    link: 'Copy diagnostics',
    copied: 'Copied',
    failed: 'Could not copy',
  },
  photo: {
    failed: {
      title: 'Could not use this image',
      body: 'Pick a PNG, JPG or WebP image.',
    },
  },
} as const;

/** In English in every language: it goes into a problem report. */
export const diagnosticsReport = {
  title: 'Multi-Account Launcher for AI — diagnostics',
  created: 'Created',
  launcher: 'Launcher',
  claude: 'Claude',
  unknown: 'not found',
  windows: 'Windows',
  accounts: (count: number, signedIn: number) => `Accounts: ${count} (${signedIn} signed in)`,
  states: { signedIn: 'signed in', signedOut: 'not signed in', checking: 'checking', unknown: 'unknown' },
  running: 'running',
  paths: 'Paths',
  claudeExe: 'Claude.exe',
  mainProfile: 'Main profile',
  extraProfiles: 'Other profiles',
  logFile: 'Log',
  notCached: 'not known yet',
  logTail: (lines: number) => `Last ${lines} lines of sign-in-timings.log`,
  emptyLog: '(empty)',
  selfCheck: 'Claude check',
  checkOk: (claude: string) => `ok (Claude ${claude})`,
  checkFailed: (claude: string, failed: string) => `failed: ${failed} (Claude ${claude})`,
  checkNotRun: 'not run yet',
  unsure: 'Sign-in detection: unsure (every signed-in card read as signed out after a Claude update)',
  simulated: 'Simulated Claude change: yes',
} satisfies DiagnosticsText;

type Text<T> = T extends string ? string
  : T extends (...args: infer A) => string ? (...args: A) => string
    : T extends readonly unknown[] ? readonly string[]
      : { readonly [K in keyof T]: Text<T[K]> };
export type Strings = Text<typeof english>;

/** The shell puts the language in the page's address (`?lang=pt`), so the first text drawn is already the right one. */
export const language: 'en' | 'pt' = new URLSearchParams(globalThis.location?.search ?? '').get('lang') === 'pt' ? 'pt' : 'en';
export const LOCALE = { en: 'en', pt: 'pt-BR' }[language];
export const strings: Strings = language === 'pt' ? portuguese : english;
/** Both, for the tests. */
export const tables = { english: english as Strings, portuguese };
