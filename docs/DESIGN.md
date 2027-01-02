---
name: Multi-Account Launcher for AI
description: A small dark Windows window that opens Claude in one profile per account.
colors:
  ink-bg: "#262624"
  surface: "#30302e"
  surface-hover: "#383835"
  border: "#3d3d3a"
  clay: "#d97757"
  clay-hover: "#e08a6d"
  clay-active: "#c4674a"
  clay-text: "#e08a6d"
  paper-text: "#f5f4ee"
  muted-text: "#b7b5ad"
  faint-text: "#a3a19a"
  danger: "#e5675c"
  danger-text: "#ef8379"
  running: "#7fb77e"
  button: "#3d3d3a"
  button-hover: "#4a4a46"
  button-active: "#353532"
typography:
  greeting:
    fontFamily: "Source Serif 4 Variable, Georgia, serif"
    fontSize: "34px"
    fontWeight: 400
    letterSpacing: "-0.01em"
  dialog-title:
    fontFamily: "Source Serif 4 Variable, Georgia, serif"
    fontSize: "20px"
    fontWeight: 500
  card-label:
    fontFamily: "Source Serif 4 Variable, Georgia, serif"
    fontSize: "19px"
  release-title:
    fontFamily: "Source Serif 4 Variable, Georgia, serif"
    fontSize: "17px"
    fontWeight: 500
  avatar-initial:
    fontFamily: "Source Serif 4 Variable, Georgia, serif"
    fontSize: "28px"
    fontWeight: 500
  body:
    fontFamily: "Inter Variable, Segoe UI, sans-serif"
    fontSize: "14px"
  list:
    fontFamily: "Inter Variable, Segoe UI, sans-serif"
    fontSize: "13px"
  small:
    fontFamily: "Inter Variable, Segoe UI, sans-serif"
    fontSize: "12px"
  corner:
    fontFamily: "Inter Variable, Segoe UI, sans-serif"
    fontSize: "11px"
  pill:
    fontFamily: "Inter Variable, Segoe UI, sans-serif"
    fontSize: "10px"
    letterSpacing: "0.02em"
rounded:
  small: "6px"
  control: "8px"
  menu: "10px"
  dialog: "14px"
  card: "16px"
  pill: "999px"
spacing:
  xs: "4px"
  sm: "8px"
  md: "12px"
  lg: "20px"
  xl: "36px"
components:
  button-primary:
    backgroundColor: "{colors.clay}"
    textColor: "{colors.ink-bg}"
    rounded: "{rounded.control}"
    padding: "8px 16px"
  button-primary-hover:
    backgroundColor: "{colors.clay-hover}"
  button-secondary:
    backgroundColor: "{colors.button}"
    textColor: "{colors.paper-text}"
    rounded: "{rounded.control}"
    padding: "8px 16px"
  button-secondary-hover:
    backgroundColor: "{colors.button-hover}"
  card:
    backgroundColor: "{colors.surface}"
    rounded: "{rounded.card}"
    width: "160px"
    height: "216px"
  dialog:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.paper-text}"
    rounded: "{rounded.dialog}"
    padding: "20px"
    width: "340px"
---

# Design System: Multi-Account Launcher for AI

The source of truth is `src/renderer/styles.css`: every colour, font and size lives in the `:root` variables at its
top. This file explains how to use them. When the two disagree, the CSS wins and this file gets fixed.

## Overview

**Creative North Star: "A quiet front door"**

The launcher is a small utility the user opens many times a day to pick an account. It should feel calm, warm and
finished, close to the Claude desktop app's dark look but with its own original icon and a free serif. One screen:
a serif greeting, a row of account cards, one primary button, and a discreet corner. Everything else is a modal
dialog over that screen.

**Key Characteristics:**
- Dark warm greys by default, one clay accent, no gradients. Light and Graphite are the same roles in other values.
- Serif for names and titles, sans for everything you read or click.
- Flat surfaces with 1px borders; the only shadow is the floating card menu.
- Short plain English; every text lives in `src/renderer/strings.ts`, and in Portuguese in `src/renderer/strings.pt.ts`.

## Colors

Warm charcoal neutrals with a single clay accent.

### Primary
- **Clay** (`--accent`): primary buttons, the avatar initial circle, focus rings, card hover border, text links
  on the page background. Hover is one step lighter (`--accent-hover`), pressed one step darker (`--accent-active`).
- **Clay text** (`--accent-text`): links and accent text inside dialogs and on cards. Plain clay is under 4.5:1 on
  `--surface`.

### Neutral
- **Ink background** (`--bg`): the window, input fields, inset lists inside dialogs.
- **Surface** (`--surface`, hover `--surface-hover`): cards, dialogs, the card menu.
- **Border** (`--border`): every 1px line, pills, the menu's hover background.
- **Paper text** (`--text`): main text and titles.
- **Muted text** (`--text-email`): e-mail on cards, dialog body text.
- **Faint text** (`--text-real-name`): real name, the version label, hints. Still AA on all three backgrounds.

### Status
- **Danger** (`--danger` fill, `--danger-text` text): Remove and other destructive actions, error lines.
- **Running green** (`--running`): the 7px "Running" dot and the ✓ of finished steps. Never a fill.

**The One Accent Rule.** Clay is the only saturated colour on screen besides the running dot and danger red. A new
element gets a neutral first; clay only if it is the main action or a link.

### Palettes (1.2.0)
`[data-theme]` on `<html>` picks Warm dark (the default), Graphite or Light. A palette only gives other values to the
variables above, so never write a colour in a component. Text on a clay or red fill uses `--on-accent` / `--on-danger`,
not `--bg`. `test/themes.test.ts` checks the contrast of every pair; add new pairs there.

## Typography

**Display font:** Source Serif 4 Variable (fallback Georgia). **Body font:** Inter Variable (fallback Segoe UI). Both
are OFL and bundled with `@fontsource`; no CDN.

### Hierarchy
- **Greeting** (serif 400, 34px): the main screen's one heading.
- **Dialog title** (serif 500, 20px): every dialog `h2`.
- **Card label** (serif, 19px): the account name.
- **Release title** (serif 500, 17px): a version number in What's new.
- **Body** (sans, 14px): dialog text, menu items, buttons.
- **Small** (sans, 12-13px): e-mail, hints, lists inside dialogs.
- **Corner** (sans, 11px): Update to X, What's new, Copy diagnostics, version label (in that order).

**The Serif Is For Names Rule.** Serif only for the greeting, dialog titles, account names and avatar initials.
Never for buttons, lists or body text.

## Layout

One centred column (greeting, cards, Add account) with 36px between blocks, under a 36px draggable title strip.
Cards sit in one row and scroll sideways when they do not fit. The corner links are fixed bottom-right. The window
can shrink to **720 x 480**: every screen and dialog must work there, not only on a large monitor.

Dialogs are 340px wide by default (440px for longer ones, always `min(..., 100vw - 32px)`). A dialog whose content
can grow (memories list, What's new) scrolls inside a bounded area while the title and the button row stay visible.

## Elevation & Depth

Flat by default: depth comes from tonal steps (`--bg` → `--surface` → `--surface-hover`) and 1px borders. The
dialog backdrop is black at 50%. The only shadow is the card menu (`0 8px 24px rgb(0 0 0 / .35)`), because it floats
over cards of the same colour.

## Shapes

Soft rounded rectangles: 6px for small hit areas (pencil), 8px for buttons, inputs and inset lists, 10px for the
menu and Add account, 14px for dialogs, 16px for cards, full pills for badges and tags.

## Components

Reuse these before writing new CSS.

### Buttons (`.dialog-buttons button`, `.add`)
- **Secondary** is the default in a dialog's button row: `--button`, hover one step lighter, pressed darker.
- **Primary** (`.primary`): clay fill, ink text, weight 600. One per dialog.
- **Danger** (`.danger`): red fill for the destructive confirm.
- Button rows are right-aligned with 8px gaps; the primary is last (rightmost).
- **Text link** (`.text-link`): no background, clay text, underline on hover.

### The switch between apps (`.app-switch`, 2.0.0)
One dark pill (`--pill`) in the top right corner, beside the gear, with no border and no gap: the lit half (`--pill-lit`)
fills its whole side. The lit half is a second copy of the pill in full color, seen through a clip that slides, so name
and mark change from grey to color exactly where the light passes. It can be clicked, dragged or moved with the arrows.
Antigravity has one look (`google`: blue-black greys, one pale blue accent, the sans font in headings) whatever the theme
is. The colors fade only on this change.

### Settings page (`.settings`)
A second view in the same window, not a dialog: one centred column of 600px with section titles, and rows (`.setting`)
with the name on the left and one control on the right. A change applies and is saved at once. Controls: `.switch`
(a checkbox), a plain `select`, a secondary button for actions, and `.theme` pictures (radio buttons). Resetting asks
first in a danger dialog.

### Cards (`.card`)
160 x 216, surface with border, clay border on hover. "Running" top-left, ⋯ menu top-right, Main badge at the
bottom. The content starts 40px from the top, so the pictures of a row line up whatever each card has under the name.

A card can have one of six colors (`[data-color]`, the same in every palette, dark text on top): it fills the initial,
or rings the photo. The color never carries a meaning of its own.

### Pills (`.badge`, `.tag`)
1px `--border` outline, 999px radius, 10-11px text in muted grey. A pill that marks the current item uses
clay text and a clay outline instead of a fill.

### Inputs
`--bg` fill, 1px `--field-border`, 8px radius, clay border on focus (no outline). `--field-border` is 3:1 on `--bg` and
`--surface` in every palette (`test/themes.test.ts`); `--border` is only for edges that are decoration.

### Dialogs (`<dialog>`)
Native modal dialog, opened with `openModal()` in `app.ts` so the focus goes back to the opener on close. Esc
closes (or means Cancel / Later). On open, the focus goes to the main action; for destructive dialogs, to Cancel.
A dialog never opens on top of another one: it waits until `dialog[open]` is gone.

### Inset list (`#memories .files`, `#whatsnew .releases`)
`--bg` fill, 1px border, 8px radius, scrolls inside the dialog.

## Do's and Don'ts

### Do:
- **Do** take every colour and size from the `:root` variables; add a variable before adding a new value.
- **Do** build DOM with `h()` and text nodes. Never `innerHTML` with app or file data.
- **Do** put every user-facing text in `strings.ts`.
- **Do** check new screens in the harness at 720 x 480 and at a large size.
- **Do** keep `[hidden] { display: none !important; }`; check hidden elements in the harness.

### Don't:
- **Don't** use Claude's official logo or font.
- **Don't** add a second accent colour, gradients, glass or glow effects.
- **Don't** put the focus on a red button when a destructive dialog opens.
- **Don't** open a dialog over another dialog.
- **Don't** add shadows to cards or dialogs; depth is tonal.
- **Don't** use emoji or Unicode symbols as icons beyond the existing ⋯ and ✓.

## Polish checklist

Before calling a visual change done:
1. Harness screenshots of every touched screen at 720 x 480 and large; nothing cut off, buttons reachable.
2. Keyboard: Tab order makes sense, the focus ring shows, Esc closes, the focus returns to the opener.
3. Hover, pressed, disabled and empty states look right.
4. Text contrast: body text at least 4.5:1 (use `--accent-text` / `--danger-text` for text on `--surface`).
5. Long texts (names, e-mails, changelog lines) wrap or clip without breaking the layout.
6. `prefers-reduced-motion`: any new transition or animation is turned off there.
7. No hard-coded text outside `strings.ts`; no new colour outside `:root`.
