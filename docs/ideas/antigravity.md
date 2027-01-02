# Google tab: Antigravity accounts and the Gemini app - idea, later (#61)

Verdict (2026-12-01, revised the same night): test first on the PC, with no launcher code (see "Step 0"). The tab is
worth building either way: several Antigravity windows at once is the ideal, one account at a time with the others
kept signed in is enough. Building it in the launcher waits for the Tauri go/no-go decision. The cheap part that
helps now is designing the Claude Desktop adapter (R1 in the F14 plan) so a second provider fits.

## Built (2027-01-02)
Path 1 of Step 0 works and is in the Tauri version: `src-tauri/src/antigravity.rs`.
- Each card has `%USERPROFILE%\AntigravityProfiles\<id>`, with `data` (`--user-data-dir`) and `home` (`HOME` and
  `USERPROFILE`). With `SSH_CONNECTION` set, the sign-in goes to a file in `home`; the launcher never reads it.
- `GIT_CONFIG_GLOBAL` points to the person's own `.gitconfig`. `.ssh` is not shared: commands that use SSH keys from
  inside an extra account need their own.
- Closing the window only hides Antigravity next to the clock, so **Close this account** ends its processes.
- Antigravity also runs its own `Antigravity.exe` to execute scripts; those do not count as the first account.
- Left out: the Gemini app and choosing the account of `agy`.

## Decisions (2026-12-01)
- Everything runs under one Windows user. Family members share that user, each with their own card and Google
  account. Separate Windows users are not an option.
- Several Antigravity windows open at once is the ideal, not a requirement. If it does not work, the tab ships with
  one active account at a time and the others kept signed in.
- The CLI (`agy`) uses one account at a time; a button picks which.
- No spare test account: the tests run on the real accounts.

## Goal

### Provider switch (top right)
A two-position switch: the Claude logo on one side, the Gemini spark on the other. The selected side is in full
colour on a lit pill; the other side is greyscale. Clicking the other side slides the pill across (about 200 ms;
no animation with reduced motion) and the whole window changes look: background, colours and typeface follow the
selected provider. Claude keeps the current warm theme; Google gets darker tones and a Google-like typeface, with
the Gemini spark in its own colours.

```
 +----------------------------------+
 | [ (C) Claude ]    * Gemini       |   Claude selected: lit pill, colour logo
 +----------------------------------+   Gemini: greyscale
 |   Claude    [ * Gemini (colour) ]|   after the click: the pill slides right,
 +----------------------------------+   the window takes the Google look
```

- Built as one radio group: arrow keys move, Enter/Space select, visible focus ring, each side labelled for
  screen readers.
- Pill moved with a CSS transform; inactive logo with `filter: grayscale(1)` and lower opacity; the window look is a
  Phase 9 theme preset per provider, so the contrast test covers it.
- Logos only identify the provider inside the switch, following each company's brand guidelines (check both before
  shipping); neither becomes the launcher's own icon.

### Google side (part A)
- **Gemini app** (the Windows chat app): a button that opens it. One card per account later, if Step 0 item 4 shows
  it keeps each sign-in in its own data folder like Claude Desktop does.
- **Antigravity**: one card per Google account. Several windows at once if Step 0 path 1 passes, one at a time
  otherwise.

### Part B (bonus)
Choose which Google account the Antigravity CLI (`agy`) uses, one account at a time, for example before Claude Code
hands a task to `agy`. Part A ships without it.

### Later, low priority
A third provider (ChatGPT / Codex desktop) for other people. antigravity-multi-launcher already handles Codex Desktop
and is worth reading then.

### Family accounts and quota
Working assumption since 2026-12-02: all accounts in one Google family group share one Antigravity quota (forum
reports below), while Gemini app chat limits are per account. Several Antigravity accounts still help when they come
from different subscriptions outside the family group.

## Method: observe, do not decompile
The same method used for Claude Desktop: run the official app and watch what it does (folders and files it creates,
names and sizes only; flags in `--help`; process command lines; its own logs; Credential Manager target names with
`cmdkey /list`, which shows no secrets). Gemini or Claude can help read logs and suggest experiments.
Not part of the method: decompiling `Antigravity.exe`, `language_server.exe` or `agy.exe`. Google's Terms of Service
forbid reverse engineering "our services or underlying technology ... to extract trade secrets or other proprietary
information, except as allowed by applicable law" ([policies.google.com/terms](https://policies.google.com/terms)),
and the Claude side already keeps the same rule for `app.asar`.

## Facts found (2026-12-01)

### Products
- Antigravity 2.0 (May 2026) is a desktop app, a CLI (`agy`), an SDK and an API; the older Antigravity IDE (a VS Code
  fork) still exists as a separate app. Source: [Google Cloud blog, "Choosing your surface"](https://cloud.google.com/blog/topics/developers-practitioners/choosing-your-surface-antigravity-20-antigravity-cli-antigravity-ide-or-antigravity-sdk).
- Gemini CLI stopped serving personal Google accounts (AI Pro and Ultra included) on 2026-06-18; `agy` replaces it.
  Source: [jwatte.com](https://jwatte.com/blog/gemini-cli-to-antigravity-cli/), quoting Google's transition post.
- On Windows the 2.x app is a per-user NSIS install at `%LOCALAPPDATA%\Programs\antigravity\Antigravity.exe`, with
  `resources\bin\language_server.exe` beside it. Source: [favo-cli PR #32](https://github.com/irwinarruda/favo-cli/pull/32)
  (tested with app 2.29.0, 2026-11-05).

- Gemini app for Windows (2026-12-02 on the PC): Electron, per-user install at `%LOCALAPPDATA%\Google\Gemini`
  (`Gemini.exe` stub plus versioned `app-1.21.1`, `app-1.24.1` folders), data in `%APPDATA%\gemini`. Whether it
  keeps the Google sign-in inside that data folder, like Claude Desktop, is not known yet (Step 0, item 4).

### Several windows: yes. Several accounts: not by default- `--user-data-dir` works: each folder gets its own window, settings and history, the same as with Claude.
- The Google sign-in does not follow that folder. `agy` keeps it in one Windows Credential Manager entry,
  `gemini:antigravity`, which ignores `--user-data-dir`, `HOME` and `USERPROFILE`, and the 2.x app's
  `language_server` reads the same entry. So every window signs in as the same account, and the app and the CLI share
  the login. Sources: favo-cli PR #32, [multigravityide-pro v2.6.0 notes](https://github.com/saur8bh/multigravityide-pro/releases/tag/v2.6.0),
  [AgentsRoom](https://agentsroom.dev/blog/multiple-accounts-antigravity-cli) (a vendor selling another approach).
- Upstream requests for a per-profile storage option are open: antigravity-cli #155, #381, #1610
  ([t3code PR #39485](https://github.com/pingdotgg/t3code/pull/39485) links #1610).

### How existing tools get separate accounts
| Tool | How | What to watch |
|---|---|---|
| ParaGravity, MultiGravity, antigravity-multi-launcher, t3code | `--user-data-dir` plus environment variables that make `agy` keep the sign-in in a file inside the profile instead of the shared entry: `SSH_CONNECTION` (t3code), `WSL_INTEROP=1` with `HOME`/`USERPROFILE` (multigravityide-pro) | Not documented by Google, so an update can change it (`agy` 1.4.12 to 1.5.x changed storage). A different `HOME` moves where agents read and write (`.ssh`, `.gitconfig`, `Documents` need links). `SSH_CONNECTION` is inherited by the agent's own commands. The sign-in sits in a plain file in the profile. |
| Antigravity Manager (Draculabo, lbjlaq), agm (PyPI) | Read and rewrite tokens (`state.vscdb`, keyring), switch accounts by themselves on low quota, local API proxy | Users report suspensions after using these (forum thread 130181). Not our model. |
| Separate Windows user per account | Credential Manager is per Windows user | Heavy; files live in another user's folder. |
| Official way | Sign out (or `/logout` in `agy`), sign in with the other account | One account at a time. |

The first row is the same kind of thing the Claude launcher does: it starts the official app with settings that tell
it where to keep its own data, and the app signs in and talks to Google by itself. Step 0 decides whether it works.

### Terms of service and bans
- Antigravity Additional Terms, section 6: using third-party software, tools or services to access the Service is a
  breach and can suspend the Antigravity and Gemini CLI accounts. Source: [antigravity.google/terms](https://antigravity.google/terms).
  A launcher that starts the official app does not access the Service itself; tools that take the tokens into their
  own client or proxy do.
- What gets attention is the usage pattern. Forum answers (user Ambati_Rajendra, no staff badge shown) say two
  separately paid accounts switched by hand are fine, and switching only to get past quota "can trigger abuse flags"
  ([190436](https://discuss.ai.google.dev/t/google-antigravity-using-two-separate-paid-google-ai-pro-accounts/190436),
  [183946](https://discuss.ai.google.dev/t/is-it-permissible-to-manually-switch-between-two-official-google-student-accounts-belonging-to-partners-or-a-work-team-on-the-same-device-using-antigravity-cli/183946)).
- Several users report suspensions while using only the official app, with slow appeals (thread 200934). The README
  should say what the launcher does and does not do, as it does for Claude.
- Claude Code calling `agy -p`: the same forum user answered "not permitted" for an MCP wrapper on 2026-09-25
  ([184829](https://discuss.ai.google.dev/t/is-using-the-official-agy-cli-through-a-local-mcp-server-with-third-party-ai-agents-permitted/184829))
  and "permitted" for a local script running the unmodified `agy` on 2026-09-28
  ([185494](https://discuss.ai.google.dev/t/headless-agy-runs-launched-by-a-script-from-another-ai-coding-tool-within-the-additional-terms/185494)).
  No official written answer found.

### Google family plans
- Early answers (March 2026) said each family member gets separate Antigravity limits
  ([130034](https://discuss.ai.google.dev/t/is-it-allowed-for-ai-pro-subscription-user-to-family-share-antigravity-and-switch-between-family-account/130034)).
- Since about April 2026 many users measure one shared quota pool for the whole family group
  ([178592](https://discuss.ai.google.dev/t/quota-shared-exhausted-across-two-separate-google-accounts-pro-plan-when-switching-accounts-in-antigravity/178592),
  [180361](https://discuss.ai.google.dev/t/entitlement-desync-antigravity-ide-and-vs-code-extension-stuck-on-wrong-quotas-across-multiple-accounts/180361),
  [169488](https://discuss.ai.google.dev/t/google-ai-ultra-20x-family-members-appear-to-share-antigravity-quotas-is-this-intended/169488)).
- A reply of 2026-10-30 says family-shared, trial and promo memberships get 0% weekly baseline for the top models
  ([196609](https://discuss.ai.google.dev/t/bug-gemini-4-argon-shows-0-weekly-quota-on-a-separate-paid-google-ai-pro-account-with-virtually-no-antigravity-usage/196609)).
- None of this is in Google's docs; Step 0 measures it.

## Facts on the PC (2026-12-01, read-only probe: names, versions, sizes)
- App 2.37.0 at `%LOCALAPPDATA%\Programs\antigravity\Antigravity.exe`, `resources\bin\language_server.exe` beside it.
- `agy.exe` at `%LOCALAPPDATA%\agy\bin\`.
- Data: `%APPDATA%\Antigravity` (Electron profile, plus a `credential-user-scope` file) and `~\.gemini`
  (`antigravity`, `antigravity-cli`, `config`, `sandbox`).
- One Credential Manager entry `LegacyGeneric:target=gemini:antigravity`, user `antigravity`: the single slot.

## Step 0: tests on the PC (no launcher code), in this order
1. Quota. Sign in with the official sign-out/sign-in: use account A until its quota drops, then sign in as B (same
   family group) and read B's quota. Result decides whether family accounts give separate quota or one shared pool.
2. Several windows (path 1). A second shortcut with `--user-data-dir="%APPDATA%\Antigravity-B"` (expected: opens
   already as A, confirming the single slot), then a `.cmd` that also sets the file-storage variable (try
   `SSH_CONNECTION` first, then `WSL_INTEROP=1` with `HOME`/`USERPROFILE` set to a profile folder) and sign in as B.
   Pass: A and B open at the same time with different accounts, still right after reopening, a reboot and the next
   Antigravity update; window A never changes account; git and ssh work inside B's agent.
3. One at a time, others kept (path 2), only if step 2 fails. With Antigravity and `agy` fully closed, copy the
   `gemini:antigravity` entry to a per-card entry, sign in as B, then put A's copy back. Pass: A opens without a
   sign-in prompt and shows A; repeat A to B to A several times, then after a reboot and an update.
4. Gemini app. A shortcut to `Gemini.exe` with `--user-data-dir="%APPDATA%\gemini-B"`: does it open signed out, accept
   account B, and keep A in the normal window? If the stub drops the flag, try `app-<version>\Gemini.exe` directly.

Write the results into this file. If both paths fail, the tab still ships with the official sign-out and sign-in.

## Step 0 results (2026-12-05, app 2.37.0, Windows 11)
**Path 1 works.** Two Google accounts with separate subscriptions, two Antigravity windows open at the same time.

Setup used (one `.cmd` per extra account; the default account keeps its normal shortcut):
```
set "P=%USERPROFILE%\AntigravityProfiles\conta-2"
set "HOME=%P%\home"
set "USERPROFILE=%P%\home"
set "SSH_CONNECTION=127.0.0.1 0 127.0.0.1 0"
start "" "%LOCALAPPDATA%\Programs\antigravity\Antigravity.exe" --user-data-dir="%P%\data"
```
`home\.gitconfig` is a hard link to the real one, so git works inside that account's agent.

What was seen:
- Sign-in in the second window: the normal sign-in screen, then the browser's Google account chooser; picking the
  second account worked. No code to paste.
- The second account's sign-in landed in a file inside its profile, `home\.gemini\jetski-standalone-oauth-token`
  (643 B; name and size only). The shared `gemini:antigravity` Credential Manager entry stayed with the default
  account, and the real `~\.gemini` has no token file.
- The second profile got its own `.gemini\antigravity` data (conversations, state) and `config`.
- Both windows closed, then reopened in the other order (second account first): each opened on its own account.
- `WSL_INTEROP` was not needed; `SSH_CONNECTION` alone switched `agy` to file storage.
- Plugin sign-ins (MCP OAuth, such as Notion) live in separate Credential Manager entries named
  `antigravity.plugins:<user id>/...`, one set per user id.

Agents in both windows run at the same time (2026-12-06: two tasks in parallel, one per account). Still to check: `agy` in a terminal with the second account's variables
(Part B); behaviour after the next Antigravity update; Gemini app with `--user-data-dir` (item 4).

Rules this adds for the launcher: the profile folder holds a plain sign-in file, so it must stay out of OneDrive and
other synced folders, out of exports and out of "Copy diagnostics"; the launcher lists names only.
## Path 2: one active account, the others kept signed in
Plan B only. If path 1 passes Step 0, only path 1 is built. Path 2 is built if path 1 fails on this PC, or later if
an Antigravity update breaks path 1, so the tab keeps working.
- Only one Antigravity account runs at a time. Switching closes the app, `language_server.exe` and `agy.exe` first,
  then puts the chosen card's saved sign-in into the shared `gemini:antigravity` entry. App and CLI switch together,
  since they share it.
- The saved copy is an opaque blob moved with the Windows credential API (CredRead/CredWrite) and stored as a
  separate Credential Manager entry per card, never decoded or logged. The Claude sign-in flow already stashes and
  restores profile folders without reading them; this is the same idea.
- Before each switch, save the active entry back to its card, so a sign-in Google refreshed while the app ran is
  not lost.
- Risk accepted: this is the closest thing to what the account managers do. They also add automatic rotation and
  proxies, which the launcher never does. Switching only happens on a click.
- Family members on one Windows user can open each other's cards and see each other's project files; the tab says so
  once. Google requires family members to be 18+ for these AI features (forum thread 115617).

## Part B: the CLI account
- One account at a time. A button (or a card menu item) picks which account `agy` uses.
- With path 2 this is the same switch as the app. With path 1, the launcher writes one small script per card (for
  example `agy-work.cmd`) that sets that card's variables and runs `agy`; same idea as #40 (Claude Code profiles with
  `CLAUDE_CONFIG_DIR`).
- Delegating from Claude Code to `agy` stays unsettled (see "Terms of service"); ask for an official answer that
  names the exact flow, or use a Gemini API key for delegated work.
## Rules for this tab
- Never decode, log or send a sign-in anywhere: not the Credential Manager entry, not `state.vscdb`, not the token
  files inside profiles. Logs and diagnostics hold names, sizes and types only, as on the Claude side. The one copy
  allowed is the path 2 swap above.
- Environment variables are allowed only to tell the official app or `agy` where to keep its own sign-in.
- Never switch accounts by itself (on low quota, on a schedule, on error). Every switch is a click.
- No local API proxy, no MCP bridge to Antigravity models, no quota pooling.
- No Google logo as the launcher's icon; the README keeps the "Unofficial" line and names Antigravity as a trademark
  of Google.

## Name
With a Google side the launcher is no longer Claude-only, and "for Claude" stops describing it. A new name must not
contain either company's mark.

**Chosen (2026-12-05): Multi-Account Launcher for AI Apps.** "Multi-Account Launcher" stays, so current users see
almost the same name; "for AI Apps" replaces "for Claude". The repository description names the apps ("for Claude,
Gemini and Antigravity") so searches still find it. Rename before the LinkedIn post and the SignPath application.
Names with "Multi-<app>" or "Switcher" were left out: many tools already use them (see "Similar tools").

### Similar tools (2026-12-05)
| Tool | Apps | Platform | Form |
|---|---|---|---|
| Multi Instance for Claude Desktop | Claude | Windows (Microsoft Store, free) | GUI |
| Claude Accounts (v0.1.0, 2026-11-09) | Claude | Windows 11 | GUI, open source |
| Zoltak-Dev/ai-multi-instance | Claude, Codex | Windows | Terminal menu, Python; snapshot sign-in |
| vodongha/claude-desktop-clone | Claude | Windows | PowerShell + VBScript shortcuts |
| Claude Sessions Pro | Claude | macOS, Windows | GUI, paid |
| Multi-Claude, Claude Accounts (Mac), claude-fix, claude-multiprofile, Duplex | Claude (Duplex: any Electron app) | macOS | GUI or scripts |
| JamesAlaHZS/antigravity-multi-launcher | Antigravity 2.0 and IDE, Codex / ChatGPT | Windows, macOS | GUI, Electron |
| Antigravity Manager (Draculabo, lbjlaq) | Antigravity, Claude via proxy | Windows, macOS, Linux | GUI; token rotation and proxy |
| aisw, AI Account Switcher, cc-switch | Claude Code, Codex, Gemini CLI | various | CLI tools |

All Claude ones use the same mechanism (`--user-data-dir`). No tool found that puts Claude Desktop, the Gemini app
and Antigravity accounts in one Windows GUI.

What a rename touches:
| What | Today | Risk | Rule |
|---|---|---|---|
| `build.appId` | `com.histuan.claude-launcher` | A new appId is a different app for Windows: second install side by side, the old one never updates | Never change it |
| package `name` | `claude-launcher` | `app.getPath('userData')` follows it: `config.json`, photos and logs live in `%APPDATA%\claude-launcher`; a new name looks like every card was lost | Keep it, or migrate the folder once, with a test |
| `build.productName` | Multi-Account Launcher for Claude | Shown name, shortcuts, uninstall entry | Safe to change; check shortcuts after an update |
| `publish.repo` | `histuan/Claude-Launcher` | Installed versions keep asking this repo for updates | GitHub redirects renamed repos; confirm the updater follows the redirect before renaming, and never create a new repo with the old name |
| `artifactName`, README, badges, docs | Claude-Launcher | Text only | Change with the rest |
| SignPath application (not sent), LinkedIn post (after 1.0.3) | Old name | Hard to change once out | Decide the name before either goes out |


## Problems to expect, and what prevents each
| Problem | Seen where | Prevention |
|---|---|---|
| Browser picks the default Google account and the wrong account signs in | Forum thread 197602; Claude side #59 (Google sign-in lands in the default instance) | Show the expected e-mail before the browser opens; suggest a private window or a browser profile; ask the user to confirm the account after sign-in |
| Card says one account while Antigravity uses another | #59 on the Claude side; thread 197602 (account switching by itself) | Card state comes from what the user confirmed; show "unknown" instead of guessing when something changed outside the launcher |
| Leftover processes keep files locked or keep the old account alive | Profile locks on the Claude side; multigravityide-pro notes (`agy.exe`, `language_server.exe`, `msedgewebview2.exe`) | "Close" ends that profile's whole process tree; wait for it with a timeout and a clear message |
| An Antigravity or `agy` update changes paths or the storage behaviour | favo-cli PR #32 (`agy` 1.4.12 to 1.5.1); t3code PR #39485 | Detect installed versions; self-check after an update (does each card still open as its own account?); Compatibility notice from #55 |
| A different `HOME` breaks git, ssh or where files are saved | multigravityide-pro, ParaGravity (links `.ssh`, `.gitconfig`) | Prefer the variable that does not change `HOME`; test git and ssh in Step 0 |
| Shared files between accounts: `~/.gemini/GEMINI.md`, MCP config | gemini-cli #16058 | Say on the card what is shared; never move or rewrite those files |
| User expects family seats to multiply quota | Threads above | One-line note in the tab with a link to Google's quota page |
| Two providers make the code harder for an agent to read (app.ts is 1080 lines, F16) | F16 report | R1 adapter first; provider code in its own folder; tests per adapter |
| Theme per provider breaks contrast | Phase 9 contrast tests | Provider look = a theme preset from Phase 9; the same contrast test runs on it |
| Google Sans licence | Not checked | Check before shipping; use an open typeface if it cannot be bundled |

## When to do what
See `docs/PHASES.md`, "Before Phase 8" (2026-12-05):

| When | What |
|---|---|
| Now | Step 0 on the PC; working shortcuts become the personal setup until the tab ships |
| After 1.0.2 to 1.0.5 | R1 provider adapter, designed so this tab plugs in; Tauri spike (go or no-go) |
| Tauri go | 2.0.0 migration, then this tab as 2.1.0 |
| Tauri no-go | This tab as 1.1.0 in Electron, before Phase 8 |
| Phase 9 | Theme presets; until then the Google look is one fixed theme |
