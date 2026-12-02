# Antigravity tab (second provider) - idea, later (#61)

Verdict (2026-12-01): worth researching now and building later. Build it only after the Tauri go/no-go decision and
after one of the blockers in "Blockers" is gone. The cheap part that helps now is designing the Claude Desktop
adapter (R1 in the F14 plan) so a second provider fits it.

## Goal
A row of provider toggles at the top of the launcher (Claude, Antigravity). Each toggle shows that provider's cards.
Switching the toggle also switches the look: background, colours and fonts follow the provider's own apps
(Antigravity: darker tones, a Google-like typeface). Inside the Antigravity tab the launcher does the same job it does
for Claude: one card per Google account, and a click opens the Antigravity app already signed in to that account.

Second part: a button that changes which Google account the Antigravity CLI (`agy`) uses on this PC, for example
before Claude Code hands a task to `agy`.

## Facts found (2026-12-01)

### Products
- Antigravity 2.0 (May 2026) is a desktop app, a CLI (`agy`), an SDK and an API; the older Antigravity IDE (a VS Code
  fork) still exists as a separate app. Source: [Google Cloud blog, "Choosing your surface"](https://cloud.google.com/blog/topics/developers-practitioners/choosing-your-surface-antigravity-20-antigravity-cli-antigravity-ide-or-antigravity-sdk).
- Gemini CLI stopped serving personal Google accounts (AI Pro and Ultra included) on 2026-06-18; `agy` replaces it.
  Source: [jwatte.com](https://jwatte.com/blog/gemini-cli-to-antigravity-cli/), quoting Google's transition post.
  So "the CLI" in this idea means `agy`.
- On Windows the 2.x app is a per-user NSIS install at `%LOCALAPPDATA%\Programs\antigravity\Antigravity.exe`, with
  `resources\bin\language_server.exe` beside it. Source: [favo-cli PR #32](https://github.com/irwinarruda/favo-cli/pull/32)
  (tested with app 2.29.0, 2026-11-05).

### Where the login lives (the core problem)
- `agy` keeps the Google sign-in in one OS keyring entry: Windows Credential Manager `gemini:antigravity`. There is
  no `--profile`, no config-dir variable like `CLAUDE_CONFIG_DIR`, and the entry ignores `HOME`/`USERPROFILE`.
  Requests for it are open upstream: antigravity-cli #155, #381, #1610. Sources:
  [AgentsRoom](https://agentsroom.dev/blog/multiple-accounts-antigravity-cli) (a vendor selling another approach),
  [t3code PR #39485](https://github.com/pingdotgg/t3code/pull/39485).
- The 2.x app's `language_server` reads the same entry, so the app and the CLI share one login on a PC.
  `--user-data-dir` separates window state, settings and history, and every instance still signs in as the same
  Google account. Sources: favo-cli PR #32, [multigravityide-pro v2.6.0 notes](https://github.com/saur8bh/multigravityide-pro/releases/tag/v2.6.0).
- Consequence for this idea: with the official app as it is today, the Claude model (one profile folder per account)
  does not carry over. Two Antigravity cards would be the same account.

### How existing tools get around it
| Tool | How | Problem for us |
|---|---|---|
| ParaGravity, MultiGravity, antigravity-multi-launcher | `--user-data-dir` + fake `HOME`/`USERPROFILE` + env vars (`SSH_CONNECTION`, `WSL_INTEROP`) that make `agy` fall back to a token file per profile | Undocumented `agy` internals; one `agy` update can undo it. A fake `HOME` changes where agents read and write (`.ssh`, `.gitconfig`, `Documents` need links). Tokens sit in plain files. |
| Antigravity Manager (Draculabo, lbjlaq), agm (PyPI) | Read and rewrite tokens (`state.vscdb`, keyring), auto-switch on low quota, local API proxy | Token extraction and automatic rotation. Users report bans after using these (forum thread 130181). |
| Separate Windows user per account | Credential Manager is per Windows user | Heavy; needs "Run as different user"; files live in another user folder. |
| Official way | `/logout` in `agy` (or sign out in the app), then sign in with the other account | Manual, one account at a time, browser step every switch. |

### Terms of service
- Antigravity Additional Terms: using third-party software, tools or services to access the Service is a breach and
  can suspend the Antigravity and Gemini CLI accounts. Source: [antigravity.google/terms](https://antigravity.google/terms).
- Forum answers (user Ambati_Rajendra, no staff badge shown) say: two separately paid accounts switched by hand
  through the official sign-in are fine; automated rotation scripts and third-party tools are not
  ([thread 190436](https://discuss.ai.google.dev/t/google-antigravity-using-two-separate-paid-google-ai-pro-accounts/190436));
  switching only to get past quota "can trigger abuse flags" ([thread 183946](https://discuss.ai.google.dev/t/is-it-permissible-to-manually-switch-between-two-official-google-student-accounts-belonging-to-partners-or-a-work-team-on-the-same-device-using-antigravity-cli/183946)).
- Calling `agy -p` from Claude Code: the same forum user answered "not permitted" for an MCP wrapper on 2026-09-25
  ([thread 184829](https://discuss.ai.google.dev/t/is-using-the-official-agy-cli-through-a-local-mcp-server-with-third-party-ai-agents-permitted/184829))
  and "permitted" for a local script that runs the unmodified `agy` on 2026-09-28
  ([thread 185494](https://discuss.ai.google.dev/t/headless-agy-runs-launched-by-a-script-from-another-ai-coding-tool-within-the-additional-terms/185494)).
  No official written answer found. Treat "Claude delegates to `agy`" as unsettled.
- Appeals: several suspended users report no reply for days. A ban here costs the user's Antigravity access on that
  Google account, which is worse than a broken launcher.

### Google family plans
- Early answers (March 2026) said each family member gets separate Antigravity limits
  ([thread 130034](https://discuss.ai.google.dev/t/is-it-allowed-for-ai-pro-subscription-user-to-family-share-antigravity-and-switch-between-family-account/130034)).
- Since about April 2026 many users measure one shared quota pool for the whole family group, AI Pro and Ultra
  alike ([178592](https://discuss.ai.google.dev/t/quota-shared-exhausted-across-two-separate-google-accounts-pro-plan-when-switching-accounts-in-antigravity/178592),
  [180361](https://discuss.ai.google.dev/t/entitlement-desync-antigravity-ide-and-vs-code-extension-stuck-on-wrong-quotas-across-multiple-accounts/180361),
  [169488](https://discuss.ai.google.dev/t/google-ai-ultra-20x-family-members-appear-to-share-antigravity-quotas-is-this-intended/169488)).
- A reply of 2026-10-30 says family-shared, trial and promo memberships get 0% weekly baseline for the top models
  (Gemini 4 Argon, Claude 5.5) ([thread 196609](https://discuss.ai.google.dev/t/bug-gemini-4-argon-shows-0-weekly-quota-on-a-separate-paid-google-ai-pro-account-with-virtually-no-antigravity-usage/196609)).
- None of this is in Google's docs. Measure it on real accounts before designing around family seats.

## Blockers (any one gone makes the idea buildable)
1. Google ships a per-profile storage option for `agy` and the app (issues #155, #381, #1610). Then each card is a
   folder plus a flag, the same model as Claude.
2. Google adds an account switcher inside Antigravity (feature requests 127162, 173874). Then the tab only opens the
   app and shows which account is active.
3. A documented, stable way to start the app with a per-profile token file. The env-var tricks above are not that.

Until then the only safe version is "one active Antigravity account at a time": the tab lists the accounts and helps
the user sign out and sign in by hand (see "Safe first version").

## Safe first version (if built before a blocker goes)
- Cards are labels: name, e-mail typed by the user, photo. One card is marked active.
- "Use this account" runs the official flow: closes Antigravity (app, `language_server.exe`, `agy.exe`), opens `agy`
  in a terminal for `/logout` and sign-in, with a banner "Choose <e-mail> in the browser". No keyring writes.
- After sign-in the user confirms "I'm signed in as <e-mail>" (the same pattern as Claude's sign-in flow).
- The same button covers the CLI request: switching the account for `agy` is switching it for the app too, because
  they share the login. The UI must say that.

## Never do (hard rules for this tab)
- Never read, copy, decode or write tokens: not the keyring entry, not `state.vscdb`, not `.gemini/*oauth-token`.
  The Claude side already follows "names, sizes and types only"; the same rule applies here.
- Never switch accounts automatically (on low quota, on a schedule, on error). Every switch is a click by the user.
- No local API proxy, no MCP bridge to Antigravity models, no quota pooling.
- No fake `HOME`, `SSH_CONNECTION` or `WSL_INTEROP` to force file storage.
- No Google logo as the launcher's icon; the README keeps the "Unofficial" line and names Antigravity as a trademark of
  Google.

## Problems to expect, and what prevents each
| Problem | Seen where | Prevention |
|---|---|---|
| Browser picks the default Google account and the wrong account signs in | Forum thread 197602; Claude side #59 (Google sign-in lands in the default instance) | Show the expected e-mail before the browser opens; suggest a private window or a browser profile; ask the user to confirm the account after sign-in |
| Card says one account while Antigravity uses another (the shared keyring flips, or someone ran `/logout` in a terminal) | #59 on the Claude side; thread 197602 (account switching by itself) | Mark only one card "active", and only after the user confirms; show "unknown" instead of guessing when Antigravity was used outside the launcher |
| Leftover processes keep files locked or keep the old account alive | Profile locks on the Claude side; multigravityide-pro notes (`agy.exe`, `language_server.exe`, `msedgewebview2.exe`) | "Close" ends the whole process tree; switching waits until all three are gone, with a timeout and a clear message |
| An Antigravity or `agy` update changes paths or behaviour (agy 1.4.12 to 1.5.1 changed storage) | favo-cli PR #32; t3code PR #39485 | Detect the installed versions; the Compatibility notice from #55 for Antigravity too; nothing depends on internals |
| Shared files between accounts: `~/.gemini/GEMINI.md`, MCP config, conversation folders | gemini-cli #16058 | Say on the card what is shared; never move or rewrite those files |
| User expects family seats to multiply quota and gets the shared pool or 0% on top models | Threads above | One-line note in the tab with a link to Google's quota page; no quota numbers invented by the launcher |
| Account suspension the user blames on the launcher | Ban threads | A first-run notice in the tab: what the launcher does (opens official apps, never touches sign-ins) and what it never does |
| Two providers make the code harder for an agent to read (app.ts is 1080 lines today, F16) | F16 report | R1 adapter first; provider code in its own folder; tests per adapter |
| Theme per provider breaks contrast | Phase 9 contrast tests | Provider look = a theme preset from Phase 9; the same contrast test runs on it |
| Google Sans licence | Not checked | Check the licence before shipping; use an open typeface if it is not free to bundle |
| The name "Multi-Account Launcher for Claude" no longer fits | Product scope | Decide the name and repo before the tab ships; the SignPath request and README use the current name |

## Claude delegating work to `agy`
- Technically: Claude Code can run `agy -p "<task>"` in a shell. The account used is whatever `agy` is signed in to,
  so the launcher button decides it.
- Policy: unsettled (two opposite forum answers three days apart). Before relying on it, ask on the forum for an
  official answer that names this exact flow, or use a Gemini API key from Google AI Studio for delegated work, which
  the same answers say is allowed with pay-as-you-go billing.

## When to do what
| When | What | Cost |
|---|---|---|
| Now | This doc and the issue. Use Antigravity with one account for a few weeks. | None |
| Now, on the PC | Read-only probe like `snap-expired.ps1`: folder names and sizes under `%APPDATA%\Antigravity`, `%LOCALAPPDATA%\Programs\antigravity`, `~\.gemini`; `cmdkey /list` target names only (no secrets are shown). Confirms the facts above on this PC. | One short session |
| Now, on the PC | Measure family quota: two family accounts, use one, read the other's quota in the app. | 10 minutes |
| R1 (Claude Desktop adapter, after 1.0.2) | Design the adapter interface so a second provider fits: launch, close, sign-in flow, version detection, profile location. Ask "would Antigravity fit this?" during the R1 review. No Antigravity code. | Part of R1 |
| Phase 9 (1.2.0) | Theme presets become the base of the provider look. | Part of Phase 9 |
| Tauri step 0 (spike) | Go/no-go for Rust. | Already planned |
| After go/no-go | If go: build the tab as an early 2.x feature in Rust. If no-go: a 1.x phase after Phase 15. Either way only when a blocker is gone, or as the safe first version above. | One phase |

Why not before the Rust decision: the tab is new main-process code (process control, sign-in flow, versions), the part
F13 says would be rewritten in Rust. Building it in Electron first and porting it later pays for it twice.
Why not wait for the migration itself: the migration may not happen, and Antigravity changes every few weeks, so a
plan made too early goes stale.
