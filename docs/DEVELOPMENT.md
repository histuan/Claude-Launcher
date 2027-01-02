# How the launcher is developed

The code is written with AI agents, coordinated from one main conversation in
[T3 Code](https://github.com/pingdotgg/t3code).
This page describes how a task goes from an idea to a merged Pull Request. The rules the agents follow are in
[`AGENTS.md`](../AGENTS.md).

## Who does what

| Role | Who |
|---|---|
| Planning, task files, checking diffs and reports | Claude, in the main conversation |
| Logic, main process, tests, CI and scripts | Gemini Neon, in Antigravity |
| Visual work, high-risk core and backup | Claude Code |
| Decisions, tests on a real PC, merge and release | The maintainer |

Any agent can continue a task that another one started. Only one agent writes at a time.

## From task to Pull Request

Work is planned in phases ([`PHASES.md`](./PHASES.md), with Phases 0-6 in [`phases-v1.md`](./phases-v1.md)). What changes
and why is public, in GitHub Issues. Each task also has a private folder with three files:

- `ficha.md`, written before the code: the goal, what may and must not be touched, and the checks that prove it is done.
- `estado.md`, updated during the work: what is done, what is left and the next step. Another agent reads it to continue.
- `relatorio.md`, written at the end: the result of the checks, what did not run and the risks.

Every change, documentation included, runs on its own branch and ends in a Pull Request to `main`. Agents can push the
branch and open the PR. They never merge, force-push or push to `main`.

When a mistake happens, it is added to the pitfalls list in `AGENTS.md`. Every new test must fail without its fix.

## CI

[`.github/workflows/claude-launcher.yml`](../.github/workflows/claude-launcher.yml) runs on every PR and every push
to `main`:

- `npm run typecheck` and `npm test` (`node:test`, with mocks of everything that touches Windows) on Ubuntu and on
  Windows;
- on Windows, the NSIS installer is built; a PR run uploads it as an artifact;
- on a push to `main`, it creates the tag `v<version>` and a GitHub Release with the installer and the notes from
  `CHANGELOG.md`.

[`.github/workflows/tauri.yml`](../.github/workflows/tauri.yml) covers the port to Tauri 2 (planned for 1.1.0). It runs on
Windows when the files it depends on change.

The tests also run the launcher's parsers against stored files from each Claude Desktop version it was tested with
(`test/fixtures/claude-<version>/`), so a change in what Claude writes shows up as a failing test.

### Update files and the release key (Tauri, from 1.1.0)

`scripts/update-feeds.ts` takes the built installer and writes two files for the release: `latest.json`, read by the Tauri
launcher, and `latest.yml`, read by 1.0.x, which then downloads the same installer and updates to it. 1.0.x only reads the
newest release, so **every** later release needs both files.

The Tauri launcher installs only what was signed with the release key, and only the version the signature names. The key
is made once:

1. In the repository folder: `npx tauri signer generate -w "<a folder outside the repository>\launcher.key"`. It asks for
   a password. Type it there, not on the command line, which PowerShell keeps in its history.
2. The text inside `launcher.key.pub` goes to `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`, in one line, with no
   space or line break at the end (one is enough for every update to be refused). It is public.
3. On GitHub, Settings → Secrets and variables → Actions gets two secrets: `TAURI_SIGNING_PRIVATE_KEY`, with the text
   inside `launcher.key` (not its path), and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
4. The file and the password also go to a password manager.

Losing the key means that installed launchers refuse every later version, and each person has to install by hand. With no
public key in the build, the launcher does not look for updates.

`installer.yml` proves all of this on a clean Windows with a throwaway key: a new install, the published 1.0.5 updating
itself, a forged installer being refused, the next update, the uninstall, and going back to 1.0.5.

### Installing a PR build (for testers)

[![CI](https://github.com/histuan/Claude-Launcher/actions/workflows/claude-launcher.yml/badge.svg)](https://github.com/histuan/Claude-Launcher/actions/workflows/claude-launcher.yml)

Pull Request builds are not on the Releases page; each PR's Actions run has the installer as the artifact
**launcher-installer**. [`scripts/install-latest.ps1`](../scripts/install-latest.ps1) installs it in one step. Save it
(for example in `%USERPROFILE%\Claude-Launcher-tools\`) and run it in PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -File "$env:USERPROFILE\Claude-Launcher-tools\install-latest.ps1"
```

It takes the newest open PR (or `-Pr <number>`), checks that its CI run passed, downloads the installer through
[nightly.link](https://nightly.link) (a third-party service, so no GitHub login is needed), closes the launcher,
installs silently and opens it again. With no open PR it installs the latest release. `-DownloadOnly` only saves
the installer to `%USERPROFILE%\Downloads`.

## One command to check everything

Run [`tools/check.ps1`](../tools/check.ps1) from the repository root:

```powershell
powershell -ExecutionPolicy Bypass -File tools/check.ps1
```

It checks types, runs the Node tests and, for the Rust code, runs `cargo fmt`, `clippy` and `cargo test`. The last line is
`PASSED` or `FAILED: <reasons>` (exit code 0 or 1), and a task is done only when it says `PASSED`.

- `-Shots` runs the interface tests in Edge with Playwright: screenshot comparison and accessibility checks with axe-core.
- `-App` builds the Tauri app and tests the real binary on temporary folders.

None of them opens Claude Desktop or touches real profiles.

## Tested on a real PC before the merge

Mocks cannot sign in to Claude, so every PR ends with a "How to test" list in [`STATUS.md`](./STATUS.md). The PR's
installer is installed on a Windows PC with real Claude accounts and the list is checked by hand. The PR is merged
only after that, and the next phase starts only after the merge.

## Cross-model review

Changes in the high-risk areas are reviewed in a new session by a different agent from the one that wrote them: Neon and
Claude Code review each other. These areas are the sign-in flow, moving or deleting profile folders, writing the
launcher's config, and the update and installer path.

Each finding needs the file and line, and a class: important, nit or pre-existing. The author checks a finding before
acting on it. A review has at most 3 rounds, or 5 when it involves security or data loss, and the PR states the reviewer,
the rounds and the verdict.

## Security audit

Fable audited `main` (at `87c5030`) on 2026-11-10: the IPC surface and preload, window hardening, PowerShell and WMI
calls, paths built from config values, the self-update, config and logs, and the CI workflow. The findings are in
[this comment on issue #34](https://github.com/histuan/Claude-Launcher/issues/34#issuecomment-6784426251). The issue
stays open because the fixes are planned for 1.3.0 (Phase 10).
