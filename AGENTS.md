# Multi-Account Launcher for Claude - rules for every agent

Applies to Claude Code, Claude chats, Gemini Neon (Antigravity app and `agy`) and any other agent. Read it whole at
the start of every session. Lines that apply only to Claude are in `CLAUDE.md`.

Windows launcher (Electron) that opens the Claude desktop app in isolated profiles (`--user-data-dir`), one account
per profile, with no signing out and back in.

- Product scope: `docs/SCOPE.md`
- Verified Windows facts and sign-in design: `docs/WINDOWS.md`
- Phase plan and version of each release: `docs/PHASES.md`
- Where we stopped: `docs/STATUS.md`. History of changes: `CHANGELOG.md`. Ideas: `docs/IDEAS.md`, `docs/ideas/`
- The repository is `histuan/Claude-Launcher`; the project lives at its root. Do not read `node_modules/`, `out/` or
  `dist/`.

## Who does what

- Claude (planning chat): plans, researches, writes the task files, checks diffs and reports, keeps docs and issues.
- Gemini Neon (Antigravity / `agy`): implements most non-visual work (logic, main process, IPC, tests, CI,
  scripts, docs drift), investigations and audits.
- Claude Code: everything visual (new screens, dialogs, layout, styles, motion; use the `impeccable` skill), the
  high-risk core when the task says so, reviews, and backup when Neon's quota runs out. A task with both logic and
  a new screen is split in two task files: Neon does the logic and IPC first, Claude Code builds the screen on top.
- I decide, test on my PC, merge and publish.
- Every task file starts with `ROUTE · model`: 1 = Neon (opened by me in the Antigravity app, or started by the
  planning chat with `agy -p`); 2 = Claude Code; 3 = Claude Code hands the whole task to Neon (`agy -p`). The
  route follows the quota of the day: any agent can continue another one's task.
- Order of truth when sources disagree: code and git > the task's `estado.md` and the INDICE > `docs/` > handoffs
  > any app's memory.
- Neon effort: High by default (`gemini-4-neon-high`), for everything; Extra (`gemini-4-neon-xhigh`) for the sign-in
  core, the other high-risk areas, hard diagnosis and reviews. Low and Medium are not used here.

## Tasks: issue + task folder

- The GitHub issue says what and why (public). The work notes live in `.agents/tarefas/<issue>-<subject>/`, which is
  not in git (`.git/info/exclude`). Task files are written in Brazilian Portuguese; everything committed is English.
  - `ficha.md` (whoever plans): goal; may touch; must NOT touch; files to read; what to investigate first; acceptance
    criteria with the command and the expected result; route and model.
  - `estado.md` (whoever executes): done, left, files touched, decisions (also the ones I made in the conversation),
    next step, how to check. Update it after each step, before any long command and before stopping.
  - `relatorio.md` at the end (up to ~30 lines): PASSED/FAILED, real output in short, what did not run, risks.
- `.agents/tarefas/INDICE.md`: one line per open task (issue, subject, route, who, state). Done tasks move to
  `INDICE_feitas.md`. Re-read the INDICE right before writing it and change only your own line.
- Start of every session: `git status -sb`; a change that is not yours and not explained in the INDICE = stop and ask.
  Then read the INDICE and follow the task folder (`ficha.md`, `estado.md`, `git diff`).
- One agent writing at a time. Before handing work to another agent, commit what is ready or bring `estado.md` up to date.

## Environment and safety

- Windows 11, Node 24, `gh` CLI. The repo is at `C:\codiguinhos\Github\Claude-Launcher`. The installer is built only by
  GitHub Actions (`windows-latest`), never in a session.
- **Never** start Claude Desktop, run the sign-in flow (Add account, Sign in again), "Close this account", Remove or
  Receive memories against real data, or touch `%LOCALAPPDATA%\Claude-Data`, `%USERPROFILE%\ClaudeProfiles`,
  `%APPDATA%\claude-launcher` or `%LOCALAPPDATA%\ClaudeLauncher`. `npm start` only with my OK. Tests use mocks.
- **Never** read, open, unpack or decompile Claude Desktop's program files (`WindowsApps`, `app.asar`) or the files of
  Google's apps: their terms forbid reverse engineering, and the README promises the launcher does not do it.
  Learn how an app behaves from what it writes in its profile (names, sizes, types, lengths, never values).
- Interface checks: the harness in `C:\codiguinhos\launcher-harness` (fake preload, example data, screenshots; its
  README says how to run it). The real test is always on my PC.
- Neon: if a command fails only because of the `agy` sandbox, write it in `estado.md` and ask; never use
  `--dangerously-skip-permissions`.
- Check Actions with `gh run list` / `gh run view`. If that does not work, say so in the report and I check the
  Actions tab.

## High-risk areas

The sign-in flow (`src/main/signInFlow.ts` and its callers), anything that moves or deletes profile folders, writes to
the launcher config (`configStore`), and the update / installer path. Before touching them, read the reviewer
checklist and invariants in `C:\codiguinhos\fable-reports\F15.md` (private notes on my PC). A change here needs a
review in a fresh session by an agent that did not write it (Neon and Claude Code review each other), following the
`revisao-cruzada` skill: findings with `file:line` and a class (important, nit, pre-existing), the author checks the
reviewer's claims before acting, at most 3 rounds (5 for security or data loss), and the PR states the reviewer, the
number of rounds and the verdict, also when it is negative.

## Pitfalls

Mistakes that already happened in this repo. An agent that hits a new one proposes the line in its report; I approve
it before it goes here.

- Two launcher instances used to run at once and each rewrote the whole `config.json` from its own copy. The
  single-instance lock is taken before the update check and before the sign-in marker is read: keep that order.
- A CSS rule that sets `display` beats the `hidden` attribute. The global `[hidden] { display: none !important; }`
  rule exists for that reason; do not remove it, and check hidden elements in the harness.
- Destructive dialogs (Remove, Close and remove) open with the focus on **Cancel**, never on the red button.
- A test that hangs holds the CI job: `npm test` runs with `--test-timeout=30000`; keep it.
- The window can shrink to 720 x 480 (`minWidth`/`minHeight` in `src/main/main.ts`): check interface changes at that
  size, not only on a large monitor.

## GitHub process

- Code, CI and version changes work on a branch and end with a **Pull Request to `main`**. Small docs-only changes
  (README, docs, typos, AGENTS.md, CLAUDE.md) go straight to `main`, without a PR. Group small things in one PR.
- Commits follow *Conventional Commits* with the `launcher` scope: `feat(launcher): ...`, `fix(launcher): ...`,
  `docs(launcher): ...`, `ci(launcher): ...`. Commit messages in English, no AI trailers.
- The PR description follows `.github/pull_request_template.md` and includes `Closes #<issue>`.
- Agents may commit, push their branch and open the PR. Never merge, never force-push, never push code to `main`.
- Versions after 1.0: fixes bump PATCH, features and phases bump MINOR; `docs/PHASES.md` names the version of each
  release. `CHANGELOG.md` follows *Keep a Changelog* with plain-language Highlights; the release notes are the
  `## [version]` section of the CHANGELOG.
- On merge to `main`, the workflow creates the tag `v<version>` and a GitHub Release with the installer and the notes.
  The PR run uploads the installer as an artifact (`scripts\install-latest.ps1 -Pr <n>` installs it).
- I test and merge. The next phase starts only after the merge.

## Stack

- Electron + **TypeScript** (`strict`), compiled with `tsc`. Interface in HTML/CSS + TS, no framework.
- Tests: `node:test` on the compiled output. Build: `electron-builder` (NSIS installer) packages `out/`.
- Free fonts (OFL) bundled via `@fontsource`. No CDN: the app works offline.
- New dependency: justify it in one line in the report.

## Commands (at the repo root)

- `npm ci` - install
- `npm run build` - compile `src/` and `test/` into `out/` (ignored by git) and copy the renderer's HTML/CSS
- `npm run typecheck` - type check only
- `npm test` - build, then run `out/test/**/*.test.js` with `node --test`
- `npm start` - build and open the app (only with my OK)

## Architecture

- `src/core/` - pure, testable logic (greeting, name, profile rules, sign-in state).
- `src/main/` - Electron main process. The preload is `preload.cts` (compiles to CommonJS, required by the sandbox).
- `src/main/system/` - the **only** place that touches Windows (PowerShell, processes, Claude folders). Everything
  injectable, so tests can use mocks.
- `src/renderer/` - interface. `preload` with `contextBridge`, `contextIsolation: true`, `nodeIntegration: false`.
- **All user-facing texts** live in `src/renderer/strings.ts` (English). Never hard-code interface text elsewhere.
- Launcher configuration: JSON in `app.getPath('userData')`.

## Rules that must never be broken

1. Never copy, modify or move the Claude app (`WindowsApps`). The resolved `Claude.exe` path is cached in the launcher
   config and used only while the file exists; when it is missing or not cached, resolve it again via
   `Get-AppxPackage`.
2. The default Claude profile is touched only by the sign-in flow (`docs/WINDOWS.md`, section 4), with stash, marker
   and restore. No other code writes there.
3. Session cookies and tokens: never log them, never store them in plain text, never send them to any host other
   than `claude.ai`.
4. Detect Claude processes by the exe **path** (`\WindowsApps\Claude_*\app\Claude.exe`), never by name alone: the
   Claude Code CLI is also called `claude.exe`. Ignore processes with `--type=` (Chromium children).
5. Paths always through environment variables (`USERPROFILE`, `LOCALAPPDATA`), never a real user folder.
6. Do not use Claude's official logo or font. Original icon; free serif font.
7. Open Claude with `spawn` detached, `stdio: 'ignore'`, `windowsHide: true`, and `unref()`.

## Verification

- Every task ends with `powershell -ExecutionPolicy Bypass -File tools/check.ps1` (add `-Shots` when the interface
  changes). It is done only when the last line is `PASSED`; put that line in the report.
- Logic: `node:test` tests with mocks of `src/main/system/`. A bug gets a test that fails first; each new test must
  fail without its fix. Run `npm run typecheck` and `npm test` before calling it done.
- Interface: harness screenshots of every screen the change touches, at 720 x 480 and at a large size. Before visual
  work, read `docs/DESIGN.md`; if it does not exist yet, create it with the `impeccable` skill the first time
  (colors, fonts, components to reuse, a "don't" list that grows with each round of my feedback, a polish checklist).
- Performance: reproduce and measure first, then change; put before and after numbers in the report (earlier
  measurements are in `docs/perf/`).
- The real test is on my PC: write a short "How to test" in `docs/STATUS.md` and in the PR, plus the risk and how to
  revert (the PR template has both).

## Public texts

- PR titles and descriptions, commit messages, issues, release notes, CHANGELOG, README and docs are written in
  direct voice: the change, the reason and the result. Never narrate who asked for, decided or tested something.
  Naming the maintainer or the handle histuan as a plain fact where a role is needed (license, code signing roles)
  is fine.
- Use the `no-ai-slop` skill for every public text. Examples always use generic names (John Doe,
  johndoe@email.com).

## Agent skills

- Issue tracker: GitHub Issues of `histuan/Claude-Launcher`. See `docs/agents/issue-tracker.md`.
- Triage labels: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See
  `docs/agents/triage-labels.md`.
- Domain docs: single-context, `CONTEXT.md` + `docs/adr/` at the root (created when needed). See
  `docs/agents/domain.md`.
