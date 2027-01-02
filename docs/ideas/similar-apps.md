# Similar apps: what they do, and what fits here (#81)

Checked in January 2027, from their repositories and public documentation. Nothing was installed.

## The apps

| App | What it is for | How it changes accounts | Where quota comes from | License | Windows installer |
|---|---|---|---|---|---|
| [Cockpit Tools](https://github.com/jlcodes99/cockpit-tools) | Accounts for Codex, Antigravity, Cursor, Copilot and others | Changes the signed-in account of the app; some apps also run as separate instances | Each service, with the account's own credentials | CC BY-NC-SA 4.0 | 47 MB (1.7.2) |
| [Antigravity Tools](https://github.com/lbjlaq/Antigravity-Manager) | Antigravity accounts and a local gateway for other clients | Changes the active account | Google, with a stored OAuth token. Its README says the tokens are kept unencrypted | CC BY-NC-SA 4.0 | 29 MB (5.0.8) |
| [Antigravity Manager](https://github.com/Draculabo/AntigravityManager) | Google accounts used by Antigravity | Changes the active account | Google, with the account's credentials | CC BY-NC-SA 4.0 | 183 MB (0.39.1) |
| [CC Switch](https://github.com/farion1231/cc-switch) | Providers and settings for Claude Code, Codex and others | Changes configuration files | Not checked | MIT | Not checked |
| [CCS](https://github.com/kaitranntt/ccs) | Claude Code profiles in the terminal, and other providers through a proxy | One profile per command | Not checked | MIT | None (npm) |
| [CodexBar](https://github.com/steipete/CodexBar) | Shows usage of Codex, Claude and others (macOS) | Does not | Claude: OAuth token, browser cookies or the Claude Code terminal | MIT | None |

The names "SwitchAI", "Multi-Claude" and "AI Switcher" from the issue gave no repository to check.

## What is different here

Most of them keep **one** window and change who is signed in. This launcher opens the **official Claude app several times
at once**, one profile each, and never touches a credential. None of the apps above was found doing that for Claude Desktop.

What they have and the launcher does not: quota numbers, automatic change of account when a limit is reached, and a
local gateway that serves one account's plan to other programs. The last two go against principle 3.

## Where usage numbers can come from

| Source | Used by | Fits here? |
|---|---|---|
| The usage address behind the OAuth sign-in | CodexBar and others | **No.** It needs the session token (principle 1). [Anthropic's rules](https://code.claude.com/docs/en/legal-and-compliance) also say other products may not collect, store or pass on Claude.ai credentials or session tokens |
| Browser or app cookies | CodexBar | **No**, for the same reasons |
| The Admin API | CodexBar | No. It is for organizations on the API, not for Pro or Max plans |
| The [status line](https://code.claude.com/docs/en/statusline) of Claude Code: `rate_limits.five_hour` and `rate_limits.seven_day`, each with the percentage used and the reset time | Any status line script | **The only one that fits.** Claude Code itself hands the numbers over, with no token. Only for Pro, Max and Ultra, only after the first answer of a session, and only in Claude Code, not in the desktop app |
| The account's own usage page, opened inside its Claude | The launcher: card menu → Open at… → Usage | **Yes**, and it is done in #102 |

## Verdicts

- **Usage panel (#82): not with the sources available today.** The numbers for the desktop app need a token. A panel can come
  after Claude Code profiles (#40), for the accounts that use Claude Code, through the status line.
- **Quota alerts, automatic change of account, account pools, a local gateway:** no (principle 3).
- **Find the window of an instance that is running:** already here. Clicking a running card brings its window back.
- **One working folder per account:** only makes sense for Claude Code. Noted for #40.
- **Import and export of accounts:** the others move tokens between PCs. Here a session never leaves its profile (principle 1),
  so only names, colors and settings could move, which is the sync folder idea (#42).
