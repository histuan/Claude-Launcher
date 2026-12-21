# Contributing

Thank you for helping improve Multi-Account Launcher for Claude. For architecture notes, testing conventions, and release workflow details, also read [`docs/DEVELOPMENT.md`](./docs/DEVELOPMENT.md), [`docs/SCOPE.md`](./docs/SCOPE.md), and [`docs/WINDOWS.md`](./docs/WINDOWS.md).

All contributors follow the [Code of Conduct](./CODE_OF_CONDUCT.md).

## Requirements

- Windows 10 or 11 (logic tests also run on Linux and macOS);
- Node.js 24 or newer (`node -v`);
- npm and Git.

## Local setup and checks

Clone the repository, install dependencies, and run the verification script:

```powershell
git clone https://github.com/histuan/Claude-Launcher.git
cd Claude-Launcher
npm ci
powershell -ExecutionPolicy Bypass -File tools/check.ps1
```

`tools/check.ps1` runs `npm run typecheck` and `npm test` (`node:test` on the compiled `out/` output) and prints `PASSED` or `FAILED: <reason>`.

Other scripts in `package.json`:

- `npm run build`: compiles `src/` and `test/` into `out/` and copies renderer HTML/CSS assets;
- `npm run typecheck`: runs TypeScript checks on app code and scripts;
- `npm test`: builds and runs the unit test suite (with a 30-second timeout per test);
- `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots`: also runs the optional UI harness with a fake preload when `LAUNCHER_HARNESS` is available.

Installers are built only by GitHub Actions on `windows-latest`. Do not attach locally built installers to issues or pull requests.

## Safety rules

These rules protect user profiles and keep the project independent of Anthropic:

1. **Never test against real user data.** Automated tests must mock `src/main/system/`. Do not run sign-in, profile removal, or memory transfer flows against real folders (`%LOCALAPPDATA%\Claude-Data`, `%USERPROFILE%\ClaudeProfiles`, `%APPDATA%\claude-launcher`, `%LOCALAPPDATA%\ClaudeLauncher`).
2. **Never inspect or modify Claude Desktop's program files.** Do not read, unpack, copy, patch, or decompile `WindowsApps` or `app.asar`. Observe only what Claude writes inside profile folders (file names, key names, types, sizes, and lengths, never values).
3. **Never handle or commit secrets or real user data.** Never log, store in plain text, or transmit session cookies, tokens, or personal paths. Use generic names and addresses in tests, screenshots, and docs (for example, `John Doe` and `johndoe@email.com`).
4. **Keep user-facing text in one place.** Put all interface strings in `src/renderer/strings.ts` (English).

## Pull request workflow

1. Search open issues and pull requests first to avoid duplicates. For new features, check [`docs/IDEAS.md`](./docs/IDEAS.md) (especially the project principles) and open an issue before writing code.
2. Create a branch from `main`. Do not commit directly to `main`.
3. Add or update unit tests for logic changes. For bugs, write a test that fails before the fix and passes after it.
4. Use [Conventional Commits](https://www.conventionalcommits.org/) with the `launcher` scope in English:
   - `feat(launcher): ...`
   - `fix(launcher): ...`
   - `docs(launcher): ...`
   - `ci(launcher): ...`
   - `chore(launcher): ...`
5. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1` and confirm it ends with `PASSED`.
6. Open a Pull Request to `main`, fill out the PR template (including risk, how it was tested, and how to revert), and reference the related issue (`Closes #<number>` or `Part of #<number>`).
7. Leave version bumps in `package.json` and release entries in `CHANGELOG.md` to release PRs unless the issue asks for one.

## Security issues

Do not open a public issue or pull request for security vulnerabilities. Follow [`SECURITY.md`](./SECURITY.md) instead.
