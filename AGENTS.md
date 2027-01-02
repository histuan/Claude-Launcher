# Multi-Account Launcher for AI - rules for every agent

Applies to Claude, Gemini Neon (Antigravity) and any other agent, mostly in T3 Code. Read it whole at the start of every
session. Lines that apply only to Claude are in `CLAUDE.md`. When I ask directly for something a rule here restricts, say
which rule it is and do it. "Environment and safety" and "Rules that must never be broken" are the exception: ask first.

Windows launcher (Electron, porting to Tauri 2 for 1.1.0) that opens the Claude desktop app in isolated profiles
(`--user-data-dir`), one account per profile, with no signing out and back in.

- Docs: `docs/SCOPE.md`, `docs/WINDOWS.md`, `docs/PHASES.md`, `docs/STATUS.md`, `CHANGELOG.md`, `docs/IDEAS.md`.
- Repository: `histuan/Claude-Launcher` at root. Do not read `node_modules/`, `out/`, `dist/` or `src-tauri/target/`.

## Who does what

- **Orchestrator**: the main conversation in T3 Code. Usually Claude; Neon when I start with it or Claude's quota is
  over. Talks to me, decides with me, writes task files, delegates, reviews, opens the PR and keeps docs and issues.
- **Gemini Neon**: most of the implementation, investigations and audits. Effort `high`; `xhigh` for the sign-in core,
  hard diagnosis and reviews. Never `medium` or `low`.
- **Claude**: high-risk core, small fixes, and visual work (new screens, dialogs, layout, motion; `impeccable` skill).
- I decide, test on my PC and publish.
- Task header `ROUTE · model`: 1 = Neon, 2 = Claude, 3 = delegated in T3 Code (`delegate_task`). It follows the day's quota:
  any agent continues another one's task from its folder.
- Order of truth: code and git > task `estado.md` and INDICE > `docs/` > handoffs > any app's memory.

## Two modes

- **Direct** (the default when in doubt): I started the task with you, Claude or Neon. Do all of it: task file,
  implementation, review, `tools/check.ps1`, PR, docs. Neon does not wait for Claude.
- **Delegated**: another agent sent you the task. Do only what the task file says, do not commit, push or delegate, and
  hand it back through `estado.md` and `relatorio.md`.
- To run several tasks with helpers, use the `orquestrador` skill in `.agents/skills/` (private notes, not in git).
- In direct mode, stop and ask only before: changing how sign-in, stored accounts or the config format work beyond the
  request; changing a screen or text I did not mention; the updater or installer; a version bump or release; anything
  under "Environment and safety". Decide the rest and tell me in the report.

| Change | Before the PR is ready |
|---|---|
| Any code | `tools/check.ps1` PASSED and one hostile review by a different agent |
| High-risk area, or the review found something critical or high | another review after the fix, until nothing critical or high is left |
| Text or docs only | no reviewer |
| Small fix by Claude outside high-risk areas | rereads the whole diff, no reviewer |

## Reading my requests

- "Write a task about this", "note this" and "for later" mean only the task file and its INDICE line. Implement when I ask
  to fix, change or build, or when I point at a problem without mentioning a task.
- In the answer, keep "done" (merged), "in a PR" and "only a task file" apart.
- Leave alone what I did not mention, above all screens I already like. Compare before and after there too.
- A bug I showed: reproduce the same symptom, fix it, show it is gone. A green test alone does not close it.
- Something visible changed: put the before and after image in the answer without being asked.

## Tasks: issue + task folder

- Public what/why lives in GitHub Issues. Private work notes live in `.agents/tarefas/<issue>-<subject>/` (excluded via
  `.git/info/exclude`), in Brazilian Portuguese; everything committed is English.
  - `ficha.md` (planner): goal, may touch, must NOT touch, files to read, checks, acceptance criteria, route/model.
  - `estado.md` (executor): done, left, files touched, decisions, next step, how to check. Update after each step,
    before long commands and before stopping.
  - `relatorio.md` (end, ~30-40 lines): PASSED/FAILED, short real output, what did not run, risks.
- `.agents/tarefas/INDICE.md`: one line per open task (done tasks move to `INDICE_feitas.md`). Re-read right before
  writing and edit only your own line.
- Session start: `git status -sb` (unexplained change = stop and ask), read INDICE, find the subject by the words I used
  and follow its folder. I never give ids or paste context. Project-wide state and decisions:
  `.agents/referencia/estado-atual.md`.
- One agent writing at a time, always in the real folder: a worktree does not get `.agents/`. Update `estado.md` before
  handing off.
- A decision that stays only in the conversation is lost: write it to `estado.md`, the issue or `docs/` right away.

## Environment and safety

- Windows 11, Node 24, `gh` CLI. Repo: `C:\codiguinhos\Github\Claude-Launcher`. Installers are built only by GitHub
  Actions (`windows-latest`), never in a session.
- **Never** start Claude Desktop, run sign-in (Add account, Sign in again), "Close this account", Remove or Receive
  memories against real data, or touch `%LOCALAPPDATA%\Claude-Data`, `%USERPROFILE%\ClaudeProfiles`,
  `%APPDATA%\claude-launcher` or `%LOCALAPPDATA%\ClaudeLauncher`. `npm start` only with my OK. Tests use mocks.
- **Never** read, open, unpack or decompile Claude Desktop (`WindowsApps`, `app.asar`) or Google apps' program files.
  Learn app behaviour only from what it writes in its profile (names, sizes, types, lengths, never values).
- Interface checks run in Edge via `ui-tests/` (`tools/check.ps1 -Shots`, typed fake `window.launcher`, isolated
  profile); never use the real Edge profile. Real-machine checks stay on my PC.
- Neon: Edge, WebView2 and `tools/check.ps1 -Shots`/`-App` do not run inside the Antigravity sandbox; ask to run them
  outside it. Never use `--dangerously-skip-permissions` or `agy -p`. Check Actions with `gh run list` / `gh run view`.
- One heavy run at a time on my PC (`check.ps1 -Shots`/`-App`, cargo builds). `-App` uses the clipboard; its
  windows open on a hidden desktop (`tools/hidden-desktop.ps1`; `SHOW_WINDOWS=1` shows them). Run anything else that
  opens windows through that script too.

## High-risk areas

The sign-in flow (`src/main/signInFlow.ts`, `src-tauri/src/sign_in/` and callers), moving/deleting profile folders, writing launcher config
(`configStore`), and the update/installer path. Before touching them, read `C:\codiguinhos\fable-reports\F15.md`
(private notes on my PC). Changes here require a fresh-session review by a different agent (Neon and Claude review each
other) following `revisao-cruzada`: findings with `file:line` and class (important, nit, pre-existing), author
verifies claims before acting, max 3 rounds (5 for security/data loss), and the PR states reviewer, rounds and verdict.

## Pitfalls

Mistakes that already happened here. Propose new lines in the report; I approve before they land here.

- Single-instance lock must be taken before the update check and before reading the sign-in marker (two instances used
  to overwrite `config.json`).
- Keep global `[hidden] { display: none !important; }` (a CSS `display` rule beats `[hidden]`); verify hidden elements.
- Destructive dialogs (Remove, Close and remove) open with focus on **Cancel**, never on the red button.
- Keep `--test-timeout=30000` in `npm test` so a hanging test does not stall CI.
- Minimum window size is 720 x 480 (`minWidth`/`minHeight` in `src/main/main.ts`): verify UI changes at that size too.
- In `#[tauri::command]`, parameter names map `snake_case` to JS `camelCase` keys; never prefix unused stub parameters
  with `_` (use `let _ = param;` inside the body).
- In Playwright CDP app tests with a temp `USERPROFILE`, `AppData\Local` must exist inside that `USERPROFILE`
  (Edge/WebView2 136+ requires it for `--remote-debugging-port`); in elevated processes such as `windows-latest`,
  WebView2 150+ ignores `WEBVIEW2_*` env vars and requires scoped HKLM policies.
- Never click or assert the Main account state in local PC app tests (an open real Claude Desktop counts as Main
  running); every app test points `claudeApp` to the fake Claude binary and Main scenarios run only when `CI=true`.
- Tests must never terminate processes by a saved PID alone or with `taskkill /T` (Windows reuses PIDs and `/T` follows
  parent PIDs); use `killFakeProcesses`, which checks that each process executable lives inside the test folder.
- In Tauri 2, returning `Err` from `.setup()` exits silently in release builds; handle user-visible startup failures
  inside `setup()` with `cleanup_before_exit()`, a Windows error dialog and `std::process::exit(1)`.

## GitHub process

- Every change (including docs-only changes, decided 16/12) works on a branch and ends with a **Pull Request to `main`**.
  Group small things in one PR.
- Commits: *Conventional Commits* with `launcher` scope (`feat(launcher): ...`, `fix(launcher): ...`,
  `docs(launcher): ...`, `ci(launcher): ...`), English, no AI trailers.
- PRs follow `.github/pull_request_template.md` and include `Closes #<issue>` (or `Part of #<issue>` for multi-PR work).
- The orchestrator, or the agent working in direct mode, may commit, push the branch and open the PR.
- Only the orchestrator merges, without asking, when the task is finished and it is confident in the result: CI green, the
  checks and reviews from "Two modes" done, nothing critical or high left and no decision of mine pending. In doubt, ask.
  Any other agent (helper, reviewer, direct mode) never merges: it leaves the PR ready and says so.
- Merge with `gh pr merge <n> --merge --match-head-commit <sha>`. Never force-push or push directly to `main`.
- Merging a version bump publishes a release: that PR always needs my OK.
- Versions after 1.0: fixes bump PATCH, features/phases bump MINOR (`docs/PHASES.md`). `CHANGELOG.md` uses *Keep a
  Changelog* with plain-language Highlights; release notes come from `## [version]`.
- Merging to `main` tags `v<version>` and publishes the GitHub Release; PR builds upload the installer artifact
  (`scripts\install-latest.ps1 -Pr <n>`). The next phase starts only after the merge.

## Stack, commands and architecture

- **Stack:** Electron + TypeScript (`strict`, `tsc`, no framework), `node:test`, `electron-builder` (NSIS), bundled OFL
  fonts (`@fontsource`, no CDN). Tauri 2 + Rust (`src-tauri/`, in progress for 1.1.0 alongside Electron;
  `@tauri-apps/cli` devDependency). UI/a11y tests: `@playwright/test` (installed Edge) + `@axe-core/playwright`.
  Justify any new dependency in one line in the report.
- **Commands:** `npm ci`; `npm run build` (`src/` + `test/` into `out/`); `npm run build:web` (assemble `out/web/` for
  Tauri: renderer, reachable `core/` modules, fonts, `tauri.css`, bridge); `npm run typecheck`; `npm test`;
  `npm run test:ui` (rebuilds `out/web/` + Edge screenshots + axe-core); `npm run test:ui:update` (rebuilds `out/web/` +
  updates reference PNGs intentionally); `npm run test:app` (Playwright CDP tests against the compiled Tauri app);
  `npm start` (only with my OK).
- **Architecture:** `src/core/` (pure logic); `src/main/` (Electron main + `preload.cts` CJS); `src/main/system/` (only
  place touching Windows, injectable for mocks); `src/renderer/` (`contextIsolation`, `tauriBridge.ts` typed
  `window.launcher` loaded before `app.js` in `out/web/`; **all user-facing texts** in `src/renderer/strings.ts`,
  English, and `strings.pt.ts`, Portuguese: a new text goes in both); `src-tauri/` (Tauri 2 Rust shell, `store.rs` config/photos, per-feature command
  modules). Config JSON in `%APPDATA%\claude-launcher`, shared with 1.0.x; debug builds use
  `%APPDATA%\claude-launcher-tauri-dev`.

## Where things live

- Accounts & config: `src/core/config.ts`, `src/main/configStore.ts`, `src/main/accountActions.ts`
- Greeting, card badges & details: `src/core/greeting.ts`, `src/core/card.ts`, `src/core/details.ts`, `src/core/name.ts`
- Card photos: `src/core/photo.ts`, `src/main/photos.ts`
- Claude lookup & processes: `src/core/claudeApp.ts`, `src/core/processes.ts`, `src/core/launch.ts`, `src/main/system/claudeApp.ts`
- Signed-in & self-check: `src/main/signedIn.ts`, `src/main/system/cookies.ts`, `src/core/selfCheck.ts`
- Sign-in flow (high-risk): `src/core/signIn.ts`, `src/main/signInFlow.ts`, `src/main/system/claudeProfile.ts`, `src/main/system/profileFolders.ts`
- Receive memories: `src/core/memories.ts`, `src/core/memoryZip.ts`, `src/main/memoryTransfer.ts`, `src-tauri/src/memories.rs`
- Settings & themes: `src/core/settings.ts`, `src/renderer/settings.ts`, `src-tauri/src/settings.rs`, `src-tauri/src/at_login.rs`, `src-tauri/src/backup.rs` (export / import), palettes in `src/renderer/styles.css`
- Antigravity accounts & the switch: `src-tauri/src/antigravity.rs`, `src/renderer/appSwitch.ts`, `docs/ideas/antigravity.md`
- Shortcuts, taskbar list & `--open <card id>`: `src-tauri/src/shortcuts.rs`, `src-tauri/src/open_request.rs`
- Self-update & What's new: `src/main/selfUpdate.ts`, `src/core/updateView.ts`, `src/core/changelog.ts`, `src/renderer/whatsNew.ts`
- Diagnostics & renderer UI: `src/core/diagnostics.ts`, `src/renderer/app.ts`, `src/renderer/styles.css`, `src/renderer/strings.ts`
- Electron shell: `src/main/main.ts`, `src/main/preload.cts`
- Tauri 2 shell: `src-tauri/src/main.rs`, `store.rs`, `claude/` (`lookup.rs`, `processes.rs`, `cookies.rs`, `profile.rs`), `signed_in.rs`, `self_check.rs`, `sign_in/` (high-risk: `marker.rs`, `disk.rs`, folder moves and recovery), `accounts.rs`, `updates.rs`, `window.rs`, `diagnostics.rs`, `self_update.rs`, `installer-hooks.nsh`, `clipboard.rs`, `log.rs`, `text.rs`, `api.rs`, `dwm.rs`, `src/renderer/tauriBridge.ts`
- Releases: `scripts/update-feeds.ts`, `app-tests/install.ts` (CI only), `.github/workflows/installer.yml`
- Build & verification: `scripts/build-web.ts`, `scripts/moduleGraph.ts`, `test/fixtures/`, `ui-tests/*.spec.ts`, `app-tests/*.spec.ts`, `tools/fake-claude/`, `tools/check.ps1`, `tools/hidden-desktop.ps1`

## Rules that must never be broken

1. Never copy, modify or move the Claude app (`WindowsApps`). Cache the resolved `Claude.exe` path while the file
   exists; otherwise resolve again via `Get-AppxPackage`.
2. Only the sign-in flow (`docs/WINDOWS.md` §4) touches the default Claude profile, with stash, marker and restore.
3. Session cookies and tokens: never log them, never store them in plain text, never send them anywhere except `claude.ai`.
4. Detect Claude processes by exe **path** (`\WindowsApps\Claude_*\app\Claude.exe`), never by name alone (Claude Code
   CLI is also `claude.exe`). Ignore `--type=` Chromium children.
5. Build paths from environment variables (`USERPROFILE`, `LOCALAPPDATA`), never a real user folder.
6. The launcher's own icon is original and its serif font is free: never Claude's or Google's. Inside the app, a mark of
   Claude or Antigravity only says whose accounts are on screen (the switch), never whose app this is.
7. Open Claude with `spawn` detached, `stdio: 'ignore'`, `windowsHide: true`, and `unref()`.

## Verification

- End every task with `powershell -ExecutionPolicy Bypass -File tools/check.ps1` (add `-Shots` when the interface
  changes, `-App` when Rust or the Tauri bridge changes). It runs `== typecheck`, `== test`, `== rust` (fmt, clippy,
  cargo test), optional `== shots` (Edge UI screenshot comparison + axe-core on `out/web/`), and optional `== app`
  (Playwright CDP tests against the compiled Tauri binary on temporary folders). Done only when the last line is
  `PASSED`; quote it in the report.
- Logic: `node:test` with mocks of `src/main/system/` and Rust unit/parity tests on `test/fixtures/config/`. Every new
  test must fail without its fix (bugs get a failing test first).
- Interface: before visual work, read `docs/DESIGN.md` (create via `impeccable` if absent). Verify at 720 x 480 and
  large sizes via `tools/check.ps1 -Shots`. Reference PNGs live in `ui-tests/snapshots/` and never update automatically;
  run `npm run test:ui:update` only for intentional visual changes and explain why in the report. If a Microsoft Edge
  update changes multiple screens without any code change, verify the drift on a clean `main` first and update the
  reference PNGs in a dedicated PR stating the Edge version.
- Performance: reproduce and measure before changing; include before/after numbers (earlier runs in `docs/perf/`).
- Write a short "How to test" in `docs/STATUS.md` and in the PR, plus risk and how to revert.

## Public texts and agent skills

- PRs, commits, issues, release notes, CHANGELOG, README and docs use direct voice (change, reason, result), never
  narrating who asked, decided or tested something. Plain role facts (maintainer, `histuan`) are fine. Apply the
  `no-ai-slop` skill and use generic examples (`John Doe`, `johndoe@email.com`).
- Issue tracker: `docs/agents/issue-tracker.md`. Triage labels: `docs/agents/triage-labels.md`. Domain docs:
  `docs/agents/domain.md`.
