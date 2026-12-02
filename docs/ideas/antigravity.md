# Antigravity tab (second provider) - idea, later (#61)

Verdict (2026-12-01, revised the same night): test first, on the PC, with shortcuts and no launcher code (see
"Step 0"). If two Google accounts can run side by side and survive a restart and an update, the tab is worth
building; if not, drop the multi-account part. Building it in the launcher waits for the Tauri go/no-go decision.
The cheap part that helps now is designing the Claude Desktop adapter (R1 in the F14 plan) so a second provider fits.

## Goal
Two separate parts:

**Part A (the feature).** A row of provider toggles at the top of the launcher (Claude, Antigravity). Each toggle
shows that provider's cards. Switching the toggle also switches the look: background, colours and fonts follow the
provider's own apps (Antigravity: darker tones, a Google-like typeface). Inside the Antigravity tab the launcher does
the same job it does for Claude: one card per Google account, several Antigravity windows open at once, each signed
in to its own account.

**Part B (a bonus, optional).** Choose which Google account the Antigravity CLI (`agy`) uses, for example before
Claude Code hands a task to `agy`. Part A ships without it.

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

### Several windows: yes. Several accounts: not by default
- `--user-data-dir` works: each folder gets its own window, settings and history, the same as with Claude.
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

## Step 0: test on the PC (no launcher code)
1. Install Antigravity 2.x. Sign in with account A the normal way. `cmdkey /list` (target names only): note
   whether `gemini:antigravity` appears.
2. Copy the shortcut, add `--user-data-dir="%APPDATA%\Antigravity-B"`, open it. Expected: a second window already
   signed in as A (confirms the shared login on this PC).
3. A `.cmd` file that sets the file-storage variable for profile B (try `SSH_CONNECTION` first, then
   `WSL_INTEROP=1` with `HOME`/`USERPROFILE` set to a profile folder) and starts `Antigravity.exe` with the B folder.
   Sign in as B.
4. Pass criteria, all needed: A and B open at the same time with different accounts; both still right after closing
   and reopening; after a reboot; after the next Antigravity update; the default window (A) never changes account;
   git and ssh still work inside B's agent.
5. Family quota: use account A for a while, then read B's quota in B's window.
6. Part B check: in a terminal with B's variables, does `agy` start as B while a plain terminal stays A?

Write the results into this file. If step 4 fails, the multi-account part is dropped; the provider look and the
"one active account" version below can still be considered.

## If Step 0 fails: one active account, the others kept signed in
Most of the time one account at a time is enough, so this version still covers the main use: one person with several
accounts, or several people sharing one PC, each with their own card.
- Only one Antigravity account runs at a time. Switching closes the app, `language_server.exe` and `agy.exe` first,
  then makes the chosen card's sign-in the active one. App and CLI switch together, since they share it.
- Keeping the other accounts signed in means putting each card's saved sign-in back into the shared
  `gemini:antigravity` entry on every switch. The copy is an opaque blob moved with the Windows credential API
  (CredRead/CredWrite), stored as a separate Credential Manager entry per card, never decoded or logged. The Claude
  sign-in flow already stashes and restores profile folders without reading them; this is the same idea.
- Test it as Step 0b with a spare Google account, not the paid one: switch A to B to A twenty times, reopen, reboot,
  update; each switch must open without a sign-in prompt and Antigravity must show the card's account.
- Risk: this is the closest thing to what the account managers do (they also add automatic rotation and proxies,
  which we never do), and the forum answer of 2026-10-19 asks for switching through the official sign-in. If the
  spare account is flagged, drop the swap.
- Without the swap: "Use this account" runs the official sign-out and sign-in with a banner "Choose <e-mail> in the
  browser".
- Family members sharing one Windows user can open each other's cards and see each other's project files. A Windows
  user per person isolates more; the README should say so. Google requires family members to be 18+ for these AI
  features (forum thread 115617).

## Part B: the CLI account
- If Step 0 item 6 passes: the launcher writes one small script per card (for example `agy-work.cmd`) that sets that
  card's variables and runs `agy`. Choosing the account for the CLI means running that card's script; no shared
  entry is rewritten, and a plain `agy` keeps the default account. Same idea as #40 (Claude Code profiles with
  `CLAUDE_CONFIG_DIR`).
- If it fails: the only way is the official sign-out and sign-in, which changes the app's account too.
- Delegating from Claude Code to `agy` stays unsettled (see "Terms of service"); ask for an official answer that
  names the exact flow, or use a Gemini API key for delegated work.

## Rules for this tab
- Never decode, log or send a sign-in anywhere: not the Credential Manager entry, not `state.vscdb`, not the token
  files inside profiles. Logs and diagnostics hold names, sizes and types only, as on the Claude side. The one copy
  allowed is the Step 0b swap above.
- Environment variables are allowed only to tell the official app or `agy` where to keep its own sign-in.
- Never switch accounts by itself (on low quota, on a schedule, on error). Every switch is a click.
- No local API proxy, no MCP bridge to Antigravity models, no quota pooling.
- No Google logo as the launcher's icon; the README keeps the "Unofficial" line and names Antigravity as a trademark
  of Google.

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
| The name "Multi-Account Launcher for Claude" no longer fits | Product scope | Decide the name and repo before the tab ships |

## When to do what
| When | What | Cost |
|---|---|---|
| Now | Step 0 on the PC | One evening |
| R1 (Claude Desktop adapter, after 1.0.2) | Design the adapter interface so a second provider fits: launch, close, sign-in flow, version detection, profile location. No Antigravity code. | Part of R1 |
| Phase 9 (1.2.0) | Theme presets become the base of the provider look | Part of Phase 9 |
| Tauri step 0 (spike) | Go/no-go for Rust | Already planned |
| After go/no-go, if Step 0 passed | Part A: an early 2.x feature in Rust, or a 1.x phase after Phase 15. Part B after it. | One phase |

Why not before the Rust decision: the tab is new main-process code (process control, sign-in flow, versions), the part
F13 says would be rewritten in Rust; building it in Electron first and porting it later pays for it twice.
Why not wait for the migration itself: the migration may not happen, and Antigravity changes every few weeks.
