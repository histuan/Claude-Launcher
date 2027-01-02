# First-run tour — planned 1.5.0 (Phase 12)

## Goal
The first time someone opens the launcher, offer a short guided tour that shows every part of the app in place, so
nobody has to read the README to find the card menu, the memory assistant or the settings. It comes after every
feature exists (so it shows the final app) and before the performance round and the presentation (so the videos can
show it, and the Português phase translates it too).

## When it appears
- **Once, to everyone:** new installs ("First time here?") and people who update ("New: a one-minute tour of everything"),
  who never saw the parts added since 1.0.
- A line in the bottom left corner, never a dialog: the launcher is opened to get to an account, and the offer must not
  be in the way of that. After an update it waits until the list of changes is closed.
- **Not now** → "The tour is in Settings → Help". The offer never comes back by itself. **Show me around** → the tour starts.
  Ignored, it is there again on the next start.
- **Settings → Help → Take the tour** starts it again at any time.

## How the tour looks (spotlight + coach mark)
```
┌──────────────────────────────────────────────────────┐
│░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░│  the rest of the window dims
│░░░░░░░░░┌──────────┐░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░│
│░░░░░░░░░│  ( T )   │░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░│  the target stays bright, with a soft
│░░░░░░░░░│  Main    │░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░│  accent ring (spotlight cut-out)
│░░░░░░░░░└──────────┘░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░│
│░░░░░░░░░░░░░▲░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░│  arrow from the card to the target
│░░░░░░░░┌─────────────────────────────────┐░░░░░░░░░│
│░░░░░░░░│ Your accounts                2/8 │░░░░░░░░░│  step counter
│░░░░░░░░│ Click a card to open that       │░░░░░░░░░│
│░░░░░░░░│ account in its own Claude.      │░░░░░░░░░│
│░░░░░░░░│ [Skip tour]       [Back] [Next] │░░░░░░░░░│
│░░░░░░░░└─────────────────────────────────┘░░░░░░░░░│
└──────────────────────────────────────────────────────┘
```

- The highlight moves smoothly from one target to the next (a short slide of the cut-out and the card), so the tour
  feels like one continuous movement, not a slideshow. With reduced motion: no slide, an instant switch.
- The card sits beside the target, never covering it, and flips side when there is no room; it follows window
  resizes.
- **It only shows:** it is a modal dialog, so nothing behind it can be clicked. On the "Card menu" step the tour opens the
  real menu by itself and closes it again.
- **Explained, never run:** Add account (the sign-in closes the main Claude) is shown and described, not started.
- Esc or **Skip tour** ends it at once; keyboard only works (Tab, Enter, ←/→); every step is announced to screen
  readers; the dimmed area does not trap clicks outside the target except to keep focus inside the tour.

## Steps (texts in `strings.ts` → `tour`)
Greeting, accounts, Claude or Antigravity, card menu, Add account, Settings, What's new.

Steps adapt to what exists: a step whose target is missing (for example no extra account yet) changes its text or is
skipped, never points at nothing.

## Implementation notes
- No library: one small overlay component in the renderer (spotlight via a full-window element with a cut-out,
  positioned from the target's bounding box), reusing the theme variables so it fits every preset.
- Targets are found by a stable `data-tour="…"` attribute, not by CSS classes, so restyling never breaks the tour.
- Config: `settings.tourOffered`, saved with the other settings. A reset of the settings keeps it.
- Tests: the fresh-install rule (offered only when no config existed), skip/complete states saved, every step's target
  attribute exists in the DOM, steps with a missing target are skipped.

## Done when
A fresh install offers the tour once, Not now explains where to find it, the tour runs end to end with mouse and with
keyboard only, nothing account-changing runs during it, and it starts again from Settings → Help.
