# Status

**Current state:** **v1.0.6 in review** (#91; 1.0.5 is released and Electron remains the only shipped app). The Tauri 2 migration for **1.1.0**
(#83, 10 steps) is in progress: Step 1 added the `src-tauri/` scaffold with placeholder sample data only, the typed
`window.launcher` bridge (`src/renderer/tauriBridge.ts`), `npm run build:web`, a separate CI workflow
(`.github/workflows/tauri.yml`), and the `== rust` step in `tools/check.ps1`. Step 2 replaced the Electron screenshot
harness with automated Playwright + `axe-core` UI tests in installed Microsoft Edge (`ui-tests/`, reference PNGs in
`ui-tests/snapshots/`), wired into `tools/check.ps1 -Shots` (and `axe-core` into `tauri.yml`). Step 3a replaced the
sample data with real config and photo storage in Rust (`src-tauri/src/store.rs`, `accounts.rs`, `updates.rs`,
`window.rs`), shared config parity fixtures (`test/fixtures/config/`), Windows display name lookup via `NetUserGetInfo`
(level 2), and real-app Playwright CDP tests (`app-tests/`, wired into `tools/check.ps1 -App` and `tauri.yml`). Step 3b
added lone UTF-16 surrogate recovery in `store.rs`, the `src-tauri/src/claude/` module (cached MSIX lookup via
`%SystemRoot%` PowerShell, Windows API process and window detection, detached launch with 3 s relaunch and 8 s window
wait, foreground focus), real `running_accounts` and `open_account` commands in `accounts.rs`, and the test-only stand-in
`tools/fake-claude/` crate with end-to-end tests in `app-tests/claude.spec.ts`. Step 4 added window hardening (5 s
fallback visibility if JS fails, single-instance restore from minimized or hidden, navigation/popup denial, WebView2
accelerator/zoom settings plus bridge guards for context menu, reload/print/find hotkeys and Ctrl+wheel while keeping
text editing and `.zip` drop), native Windows `MessageBoxW` notices (`text.rs`, non-blocking corrupt-config warning and
exit-code-1 startup error dialog without overwriting locked config), ordered 64 KB `sign-in-timings.log` (`log.rs`),
Win32 clipboard (`clipboard.rs`), and **Copy diagnostics** (`diagnostics.rs` + `buildDiagnostics` in `tauriBridge.ts`),
verified in `app-tests/window.spec.ts` and a 20-run release startup measurement (`docs/perf/2026-12-22-tauri-startup.csv`).
Step 5a moved `close_account` and `remove_account` out of `stubs.rs` into `accounts.rs` (`async` via `spawn_blocking`,
sharing the action lock with `open_account` and logging id, outcome and duration), replaced `taskkill /T /F` with
Windows API process-tree closing in `claude/processes.rs` (session filtering via `NtQuerySystemInformation`, strict
errors on unreadable same-session `claude.exe`, pure target selection protecting the launcher, its ancestors and other
profiles, handle-open verification and handle waits up to 10 s; programs with their own window that were opened from
Claude, like the browser, stay open), added junction-safe, read-only and long-path folder
deletion in `claude/mod.rs` plus `remove_account` in `store.rs`, added the `fake-mcp-server` grandchild binary in
`tools/fake-claude/`, and verified everything in `app-tests/close-remove.spec.ts`. Step 5b added embedded SQLite
(`rusqlite` `bundled`) cookie checks on always-deleted temporary copies without selecting values (`claude/cookies.rs`),
default Main profile lookup strictly guarded inside `%LOCALAPPDATA%` before any read or listing (`claude/profile.rs`),
background `SignedInTracker` with retry and removal cancellation (`signed_in.rs`), background `self_check.rs` with
non-blocking Windows notices (`text.rs`, `window.rs`), live `sign_in_available` and `detection_unsure` in
`accounts.rs`/`diagnostics.rs`, synthetic SQLite cookie seeding in `tools/fake-claude/`, and end-to-end tests in
`app-tests/signed-in.spec.ts`. Step 6 added the folder work of a sign-in and the recovery of an interrupted one
(`src-tauri/src/sign_in/`): marker version 2, the Main profile set aside outside `Claude-Data` (#91), the new session
moved to its card (also to another drive), and recovery before the window opens. Step 7 ported
the sign-in itself (`sign_in/flow.rs`): closing the main Claude, detecting the new account, finishing, cancelling and
continuing after a restart. Closing the launcher in the middle waits until the main profile is back
(`settle_before_leaving`). Step 8 ported **Receive memories from…** (`memories.rs`): the text
stays in memory, and leaves the clipboard on Done, on Cancel and when the launcher closes. Step 9 ported the self-update
(`self_update.rs`, `updates.rs`) with signed releases, and made the installer remove 1.0.x and open the new version
(`installer-hooks.nsh`); `.github/workflows/installer.yml` installs 1.0.5 and lets it update itself. No release key exists
yet, so the Tauri build does not look for updates ([`DEVELOPMENT.md`](./DEVELOPMENT.md) → "Update files and the release key"). Step 10 made the Tauri build use the
same folders as 1.0.x (`%APPDATA%\claude-launcher`, `%LOCALAPPDATA%\ClaudeLauncher`) under the new name, and the release
workflow publish it. The first-run tour (`src/renderer/tour.ts`, `src/core/tour.ts`) is the first feature on top of it: to
test it, open the launcher with a new config, or Settings → Help → Take the tour. The cards also say
how long ago each account was opened and when its Claude runs without a window: close a Claude window to the tray and wait
about ten seconds. Settings → Language changes the whole interface to Portuguese (Brazil) at once: the page is loaded again
with `?lang=pt`, which picks `strings.pt.ts`. "Same as Windows" is the default, except in debug builds, which start in
English so that the compiled-app tests read the same words on every PC. The version history and the diagnostics stay in
English. Debug builds keep `claude-launcher-tauri-dev` in both places. Works on Windows 10 and 11 (Windows 10
confirmed by users); e-mail and Google sign-in both tested. Roadmap and release order:
[`PHASES.md`](./PHASES.md) → "After v1.0". Ideas, verdicts and what was decided against:
[`IDEAS.md`](./IDEAS.md).

What each version changed: [`CHANGELOG.md`](../CHANGELOG.md). How the work is done and reviewed:
[`DEVELOPMENT.md`](./DEVELOPMENT.md).

## Missing

- Post-v1 work: Phases 8–15 (issues #32–#38 and #56, milestone "Multi-Account Launcher v1.x").
- Phase 7 leftovers (need eyes on Claude's own window or real accounts, `docs/perf/README.md` → "Not measured"):
  whether `claude://claude.ai/new` shows a new chat (it reaches the right account); the memory menu labels in English
  and Portuguese (screenshot, again after 2026-11-10); the memory assistant walk up to (not including) Confirm;
  Claude's update with extra accounts open (at the next Claude update).

## Notes for the next phases

- Self-update: a failed check is never shown, only logged (`update: check failed`).
- `scripts/install-latest.ps1` is the tester script (README → "For testers").
- Unsigned `.exe`: electron-updater verifies the signature only when `publisherName` is set (it is not), so unsigned
  updates install. If the installer is ever signed, set `win.publisherName` at the same time.

- E-mail and real name are typed by the person (`docs/WINDOWS.md` §5). Reading them via the `sessionKey` cookie was
  decided against on 2026-11-08 (`docs/IDEAS.md` → "Decided against"): the launcher never reads session values.
- Startup (0.5.1): only the very first start (no cache yet) waits for the Windows name and main-profile lookups.
- Memories: the menu paths are a translation of the Portuguese UI (Configurações → Memória → Exportar /
  Iniciar importação). If the English UI words them differently, only `strings.memories` changes. Export layout
  (PC test): `claude-memory-<date>/<memory path>.md`, 41 files and 131,248 characters on a real account.
- Not verified: whether Claude's Start import accepts a second import right after the first (the parts flow assumes
  it does), and Claude's exact import size limit (72,711 characters in one part was refused; default is now an
  estimated 40,000 with a step-2 re-split button).
- Not verified on the PC yet: the window query (`Get-Process` `MainWindowHandle` joined to `Win32_Process` by id),
  now also used to decide whether the main Claude is reopened after a sign-in.
- `launchClaude` uses `windowsHide: true` (CLAUDE.md rule 7). libuv also applies it to GUI windows (`SW_HIDE` in
  `STARTUPINFO`); if Claude's window does not appear when opened from the launcher, this is the first suspect.
- Old (non-MSIX) install: it opens, but the "Running" indicator and sign-in only support the MSIX package.

## Decisions

- Electron + TypeScript; `.exe` only through GitHub Actions; one PR per phase, release on merge.
- Own repository (`histuan/Claude-Launcher`), project at the root. The PR template is `.github/pull_request_template.md`.
- Extra accounts sign in by snapshot of the default profile, with stash and restore.
- E-mail and name typed by the person; photo chosen by the person, initial by default.
- Original icon and free serif font (no logo and no official Claude font).
- Dark theme only in v1; the launcher closes by itself after opening an account.
- TypeScript with plain `tsc` (no bundler); a small `scripts/copy-assets.ts` copies the renderer's HTML/CSS into `out/`.
- `src/core` returns language-neutral keys (e.g. `slotFor()` → `'morning'`); texts come from `strings.ts`.
- Config: Main is the account with `profileDir: null`, always first, never removed; its `label` is `null` until renamed
  (shows `strings.mainAccount`). Other accounts: `profileDir` = `%USERPROFILE%\ClaudeProfiles\<id>` (from the env var).
  Names are trimmed and capped at 40 characters. An unreadable config is renamed to `config.json.corrupt-<time>`.
- Greeting name: Enter **or leaving the field** saves, Esc cancels, empty restores the Windows name.
- Fonts: `@fontsource-variable/source-serif-4` and `@fontsource-variable/inter` (variable weight), copied with their
  OFL licenses into `out/` by `scripts/copy-assets.ts`.
- Icon: `npm run icon` renders `build/icon.svg` with Playwright (not a project dependency) into `build/icon.ico`.
- Profile ids come from the card name (ASCII slug, e.g. "Trabalho Ágil" → `trabalho-agil`), unique, never a Windows
  device name nor a folder that already exists; the folder name is the id. The launcher only creates or deletes folders
  directly inside `%USERPROFILE%\ClaudeProfiles` (`isLauncherProfileDir`).
- Process filtering by exe path is done in `src/core/processes.ts` (tested); PowerShell only lists `claude.exe`.
- Card size: CSS px already follow Windows scaling, so sizes are set for 100 % (160 × 200 shows as 240 × 300 at 150 %). 0.5.0: 160 × 216, for e-mail + name above the Main badge.
- Releases: regular and marked as latest since 0.3.0.
- Sign-in (0.4.4): the default Claude is asked to close (`taskkill /PID <pid> /T`, no `/F`), its exit is checked every
  ~250 ms (`process.kill(pid, 0)`), and after ~1 s what is left of the default profile is force-ended
  (`taskkill /T /F`, as ai-multi-instance does); a default-profile pid that was not there at the start = "reopened",
  stop at once and never end it. Finishing: after the keys appear, the launcher waits for the `Network\Cookies`
  write (stat only, max ~45 s, then Wait longer / Cancel), ~1 s more, then force-ends the sign-in Claude (the close
  request never works). A failed
  process query counts as "still running" (abort), never as "closed". The main Claude is reopened at the end only if it
  had a visible window before (0.5.0; running hidden or not running = left closed; cancel and success alike); after a success the new account opens too.
  "Session saved" (inside the sign-in, blank profile) = the text `sessionKey` in the cookie database files.
- "Signed in" for a card (0.4.5) = a claude.ai `sessionKey` row in `<profile>\Network\Cookies`, not expired and not
  empty (queried with the built-in `node:sqlite` on a temporary copy with its `-journal` / `-wal`; names, hosts,
  expiry and value lengths only, never values; copy deleted). The `oauth:tokenCache*` keys never decide (they stay
  after a sign-out). A running account keeps its last known state: a sign-out inside Claude is only seen after the
  account is closed (`docs/WINDOWS.md` §1, §4). A plain cookie text search is not enough: SQLite keeps a deleted
  row's text in free pages after a sign-out.
- Opening an account waits up to ~8 s for that profile's visible window (spawns once more after ~3 s); the launcher
  closes only then. "Close this account" / "Close and remove" end only that profile's main processes
  (`taskkill /T /F`): Main = no `--user-data-dir`, extra = its own `--user-data-dir`.
  Minimum free space 500 MB on the drive of the default profile. The Add card is created only when the sign-in succeeds.

## How to test

### 1.0.6 (release)

Before the merge, do not install the PR build or run `npm start` on a PC in daily use: both save `lastSeenVersion = 1.0.6`.

After the merge, with 1.0.5 installed: update from the launcher. It opens again with **What's new in 1.0.6**, once, and
the accounts are still signed in. Then follow the steps below.

### 1.0.6: sign-in without Claude's folder message (#91)

1. Back up `%LOCALAPPDATA%\Claude-Data\claude_<id>`. Open the launcher and choose **Add account**.
2. The Claude window to sign in opens by itself, and **Claude's data folder was renamed or moved** does not appear. While
   it is open, the main profile is in `%LOCALAPPDATA%\ClaudeLauncher\main-profile`.
3. Sign in. The new card opens signed in, and the Main card still has its account.
4. Start again and press **Cancel**: the Main card still has its account, and `main-profile` is empty.

### Tauri: Receive memories (step 8 of #83)

1. `npm run test:app -- memories` uses the real clipboard and gives back the text that was on it.
2. By hand: **Receive memories from…** on a signed-in card, pick another one, **Proceed**, paste any text, **Next**. Press
   Win+V: the text is not in the list. Ctrl+V in Notepad still pastes it.
3. Press **Done**, **Cancel** or close the launcher: Ctrl+V pastes nothing. Something copied in between is kept.

### Tauri sign-in folders and recovery (step 6 of #83)

1. `cargo test --manifest-path src-tauri/Cargo.toml sign_in`: on temporary folders, the tests stop the launcher after
   every change to the disk, and again after every change of the recovery that follows, for a new account, Sign in again,
   no Main profile, a 1.0.x marker and `ClaudeProfiles` on another drive. After each stop, the Main profile exists exactly
   once, and the card's previous session exists until the new one is in place.
2. `app-tests/sign-in-recovery.spec.ts` starts the real app with each kind of marker. It runs only in CI: recovery closes
   the Claude that uses the Main profile, which on a personal PC is the real one.

### Tauri sign-in (step 7 of #83)

1. `app-tests/sign-in.spec.ts` runs whole sign-ins in the real app with a stand-in Claude: a new account, **Sign in
   again**, **Cancel**, closing the launcher while it waits and while it saves, a Claude that only shows its window the
   second time, and **Continue sign-in** after a crash. Only in CI: each one closes the main Claude.
2. By hand, with a copy of `%LOCALAPPDATA%\Claude-Data\claude_<id>` first: **Add account**. Claude's folder message does not
   appear and the window to sign in opens by itself. Close the launcher: it stays until the main profile is back, then
   quits, and the Main card still has its account.

### Tauri signed-in state, Main profile lookup and self-check (step 5b of #83)

All real-app tests run on isolated temporary folders with the stand-in `Claude.exe` binary seeding synthetic SQLite
cookie databases (`signed_in`, `signed_out`, `expired`, `locked`) and never read real Claude profiles (any Main profile
candidate outside the launcher's `%LOCALAPPDATA%`, including junctions/symlinks or stale saved `defaultProfile`, is
refused before any read or listing).

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots -App` and confirm `== typecheck`, `== test`,
   `== rust`, `== shots` and `== app` all finish with `PASSED` and zero leftover `Claude.exe` or `fake-mcp-server.exe`
   processes. The app windows open on a hidden desktop; set `SHOW_WINDOWS=1` to see them.
2. Confirm `ui-tests/snapshots/` stays unchanged, real `claude.exe` PIDs/start times stay unchanged, and
   `%APPDATA%\claude-launcher\config.json` keeps its original modification timestamp.

### Tauri close and remove accounts (step 5a of #83)

All real-app tests run on isolated temporary folders with the stand-in `Claude.exe` and `fake-mcp-server.exe` binaries
(never touching real profiles or real Claude Desktop; Main close runs only when `CI=true`).

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots -App` and confirm `== typecheck`, `== test`,
   `== rust`, `== shots` and `== app` all finish with `PASSED` and zero leftover `Claude.exe` or `fake-mcp-server.exe`
   processes.
2. Confirm `ui-tests/snapshots/` stays unchanged and `%APPDATA%\claude-launcher\config.json` keeps its original
   modification timestamp.

### Tauri window, native notices, timings log and Copy diagnostics (step 4 of #83)

All real-app tests run on isolated temporary folders with the stand-in Claude binary and back up and restore plain-text
clipboard contents (skipping the clipboard check locally if the clipboard holds non-text data).

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots -App` and confirm `== typecheck`, `== test`,
   `== rust`, `== shots` and `== app` all finish with `PASSED` and no leftover processes.
2. Confirm `ui-tests/snapshots/` stays unchanged and `%APPDATA%\claude-launcher\config.json` keeps its original
   modification timestamp.
3. Optional startup measurement on a release binary (without installing any setup):
   `cargo build --release --manifest-path src-tauri/Cargo.toml`, then
   `powershell -ExecutionPolicy Bypass -File docs/perf/scripts/tauri-startup.ps1 -Runs 20 -Out docs/perf/2026-12-22-tauri-startup.csv`.

### Tauri Claude lookup, running accounts, launch and fake Claude (step 3b of #83)

All automated app tests point `claudeApp` to a stand-in `Claude.exe` built from `tools/fake-claude/` (outside
`src-tauri/` and never bundled in release installers), copied into a fresh temporary `WindowsApps` folder per test.
Before and after each test, the harness checks that real Claude Desktop PIDs and real launcher folders did not change.
Main account scenarios run only when `CI=true`.

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots -App` and confirm `== typecheck`, `== test`,
   `== rust`, `== shots` and `== app` all finish with `PASSED` and no leftover fake Claude processes.
2. Confirm `ui-tests/snapshots/` stays unchanged and `%APPDATA%\claude-launcher\config.json` keeps its original
   modification timestamp.

### Tauri config, photos and real-app tests (step 3a of #83)

A debug build stores its config and photos in `%APPDATA%\claude-launcher-tauri-dev` and never
touches `%APPDATA%\claude-launcher`, `%LOCALAPPDATA%\Claude-Data`, `%LOCALAPPDATA%\ClaudeLauncher` or
`%USERPROFILE%\ClaudeProfiles`. The automated app tests isolate `APPDATA`, `LOCALAPPDATA`, `USERPROFILE` and
`WEBVIEW2_USER_DATA_FOLDER` inside fresh temporary folders for every case.

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots -App` and confirm `== typecheck`, `== test`,
   `== rust`, `== shots` and `== app` all finish with `PASSED`.
2. Confirm `ui-tests/snapshots/` stays unchanged and `%APPDATA%\claude-launcher\config.json` keeps its original
   modification timestamp.
3. Optional manual check with the compiled Tauri binary (`src-tauri\target\debug\multi-account-launcher.exe`, without
   installing any setup): rename Main, edit details, pick a square photo, close and reopen to verify persistence in
   `%APPDATA%\claude-launcher-tauri-dev`.

### Settings, themes and privacy mode (#33, Tauri version only)

Run `src-tauri\target\debug\multi-account-launcher.exe` (it uses `%APPDATA%\claude-launcher-tauri-dev`).

1. Click the gear or press Ctrl+,. Pick each theme: the page and the title bar change together.
2. Pick **System** and switch Windows between light and dark with the launcher open: it follows.
3. Turn on **Privacy mode** and go back: no e-mail or real name on the cards, in their tooltips or in the menus.
   The photos become initials and the greeting loses the name too.
4. Choose **Keep the launcher open** and open two accounts, one after the other: both open and the launcher stays. Close it
   and open it again: every choice is still there.
5. Turn on **Open when Windows starts**: the launcher appears in Settings > Apps > Startup. Turn it off and it is gone.
   Turned off there, the switch here shows off.
6. **Open log folder** opens the folder in Explorer. **Reset settings** asks first, with the focus on **Cancel**; accounts
   and photos stay.
7. With **Copy the e-mail when signing in** on, **Sign in again** on an account with an e-mail puts it on the clipboard.

### Antigravity accounts (#61, Tauri version only)

Needs Google Antigravity installed; without it the switch does not show.

1. Click the switch in the top right corner, drag it, or focus it and press ← or →: the cards, the colors and the button
   change. Close the launcher and open it again: it opens on the same side.
2. Folders that already exist in `%USERPROFILE%\AntigravityProfiles` with `data` and `home` inside show up as cards.
3. Open two of them: two windows, each with its own Google account. **Running** shows on both.
4. **+ Add Google account** makes the card and opens Antigravity, which asks for the sign-in. Close it, open the card
   again: it is still signed in.
5. **Close this account** ends that Antigravity only (closing its window leaves it next to the clock). **Remove** deletes
   its folder after asking.

### Quick actions and number keys (#37, Tauri version only)

1. Card menu > **Open at…** > **New chat**, **New Code session**, **New Cowork task** and **Usage**, once with the account
   closed and once with it already open: that account's Claude comes up on the chosen screen, and no other account moves.
2. Press **2** on the main screen: the second account opens. Nothing opens while typing a name, in a menu, in a dialog or
   in Settings.

### Shortcuts (#37, Tauri version only)

1. Card menu > **Create desktop shortcut** on an account with a photo and on one without: the icon is the photo, or the
   launcher's. Doing it again adds "(2)" instead of replacing the file.
2. Close the launcher and open the shortcut: only Claude appears. Open it again with the launcher open: it opens there.
3. Remove the card and open its shortcut: the launcher says the card no longer exists.
4. In an installed version (not a debug build), right-click the launcher in the taskbar: the accounts are listed, with
   the current names and order.

### Card color and order (#37, Tauri version only)

1. Card menu > pick a dot: the initial takes that color; a card with a photo gets a ring. The first dot goes back.
2. Drag a card between two others: they slide out of the way. Drop it outside the cards, or press Esc: it goes back.
3. With the focus on a card, press Alt + ← or →. **Main** always stays first.
4. Close the launcher and open it again: color and order are the same.

### Automated UI screens and accessibility (step 2 of #83)

These tests open `out/web/` in headless Microsoft Edge with a typed fake `window.launcher`, fixed clock, fixed greeting
seed, and synthetic `John Doe` fixtures. They never open Claude Desktop, touch real launcher folders, or use the real
Edge profile.

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots` and confirm `== typecheck`, `== test`,
   `== rust`, and `== shots` all finish with `PASSED`.
2. Confirm `ui-tests/snapshots/` stays unchanged after the run (`git status -sb` shows no modified PNGs).
3. When an intentional visual change updates a screen, regenerate reference PNGs with `npm run test:ui:update`, inspect
   the git diff of the changed PNGs, and document the reason in the task report.

### Tauri scaffold (step 1 of #83)

This build uses sample accounts only (`John Doe`, `johndoe@email.com`) and does not read or write
`%APPDATA%\claude-launcher`, `%LOCALAPPDATA%\Claude-Data`, `%LOCALAPPDATA%\ClaudeLauncher` or
`%USERPROFILE%\ClaudeProfiles`. Do not install the generated NSIS setup over 1.0.5.

1. Run `powershell -ExecutionPolicy Bypass -File tools/check.ps1 -Shots` and confirm `== typecheck`, `== test`,
   `== rust` and `== shots` all finish with `PASSED`.
2. Build and run the compiled binary directly (`npx tauri build`, then launch
   `src-tauri\target\release\multi-account-launcher.exe`):
   - The window opens with the dark native title bar (`#262624`), greeting, 2 sample cards (`Main` and `Work`),
     `+ Add account`, and the footer with `v1.0.5`.
   - Click **What's new**: the Version history dialog lists the entries from `CHANGELOG.md` with `1.0.5` tagged
     **Current**.
   - Resize down to 720 x 480: the layout fits without overlapping footer controls.

### 1.0.5 (release)

Before the merge, check only the harness screenshots (`tools/check.ps1 -Shots`). Do not install the PR build or run
`npm start` on the real PC: both save `lastSeenVersion = 1.0.5` in the real config, and step 1 below would then show
nothing.

After the merge, with 1.0.4 installed:

1. Update from the launcher: it opens again with **What's new in 1.0.5**, once. 1.0.5 shows **Current** and **New**.
2. The release page starts with the download link and the installer's SHA-256. `Get-FileHash` of the downloaded
   installer gives the same value.
3. The Phase 8A and Receive memories steps below apply to this version.

### Phase 8A (varied greetings, update dialog and card badge)

1. **Greetings.** Close and reopen the launcher a few times: the greeting varies within the current time-of-day slot
   and does not repeat the previous line immediately. Leave the window open for a minute: the line stays steady until
   a time-slot boundary passes.
2. **Edit name.** Hover the greeting name (not the prefix or any trailing `?`): the pencil appears on the name only.
   Click the name: the text field matches the name width instead of jumping sideways. Try a 40-character name at
   720 x 480: it truncates with an ellipsis and keeps any trailing `?` on the same line.
3. **Update dialog.** Verified in the harness (`22-update-available`, `23-update-downloading`, `23-update-installing`,
   `24-update-failed`): downloading and installing show **Updating to X**, and a failed update shows the message in
   body colour with the Releases link, **Close** and **Try again**.
4. **Card badge.** With a signed-out extra account running (`27-statuses`, `28-min-window`), **Running · Not signed
   in** wraps before the `⋯` button without overlapping it.

### Unreleased (Receive memories #60, #64)

1. Open **Receive memories from…** on a signed-in account, pick another signed-in account, and click **Proceed** on the
   warning dialog.
2. Confirm Step 1 (*Copy*) stays visible and Claude does **not** open yet. Click **Open Claude** to open the source
   account when ready.
3. Drop an exported memory `.zip` larger than 40,000 characters (for example ~72,000 characters). Confirm the total
   shows multiple parts under 40,000 characters each and click **Next**.
4. Confirm Step 2 (*Import*) stays visible, Part 1 is on the clipboard, and the target Claude does **not** open until
   you click **Open Claude**.
5. Click **Claude said it's too long? Split into smaller parts** in Step 2. Confirm the part count increases, the
   per-part limit halves, and the new Part 1 goes on the clipboard (clicking again halves further, or shows the
   `fileTooLong` error without cutting a file when a single file exceeds the halved limit).
6. Repeat with pasted plain text in Step 1 (no `.zip`): confirm the split-smaller link does not appear in Step 2.
7. Click **Cancel** or **Done** and confirm the clipboard is cleared if it still holds a memory part.

### 1.0.4 (What's new link)

Before the merge, check only the harness screenshots (`tools/check.ps1 -Shots`, files `25-*`, `28-*`, `29-*`,
`30-*`, `31-*` in `out/shots/`). Do not install the PR build or run `npm start` on the real PC: both save
`lastSeenVersion = 1.0.4` in the real config, and step 1 below would then show nothing.

After the merge, with 1.0.3 installed:

1. Update from the launcher: it opens again with **What's new in 1.0.4**, once, scrolled to the top. 1.0.4 shows
   **Current** and **New**; scroll down to 0.1.0.
2. Click **What's new** in the bottom-right corner: **Version history** opens, no **New** tags.
3. Click the version number: the 1.0.4 release page opens in the browser.
4. At 720 x 480, with an **Update to X** link showing, the corner fits on one line.

### 1.0.3 (What's new)

Before the merge, check only the harness screenshots (`tools/check.ps1 -Shots`, files `29-*`, `30-*`, `31-*` in
`out/shots/`). Do not install the PR build or run `npm start` on the real PC: both save `lastSeenVersion = 1.0.3` in
the real config, and step 1 below would then show nothing.

After the merge, with 1.0.2 installed:

1. Update from the launcher: it opens again with **What's new in 1.0.3**, once. Close it and open the launcher again:
   it does not come back.
2. Open the launcher while the installer is still running: after the update the launcher opens.
3. Click the version number (bottom-right): **Version history** lists every version. **Release notes on GitHub** and
   **GitHub page** open the browser.
4. Shrink the window to 720 x 480: the list scrolls and the buttons stay visible.
5. The Start menu entry, the pinned taskbar icon and the install folder are unchanged.

### 1.0.2 (patch)

Install the PR artifact (or 1.0.2 from the Releases page) over 1.0.1. Accounts, names and photos stay.

1. **One launcher.** Open the launcher twice from the desktop shortcut: only one window appears. Minimise it and
   use the shortcut again: the same window comes back to the front.
2. **Remove.** On an extra account, ⋯ → **Remove**: the focus ring is on **Cancel**. Press Enter: the dialog closes
   and the account is still there. Rename still opens with the name selected.
3. **Receive memories.** ⋯ → **Receive memories from…** → pick an account → **Proceed** → paste any text → **Next**:
   step 2 shows no **Choose a file…** link. **Cancel** to leave.
4. **Add account, then close the window at once** (title-bar X while the dialog still says "Closing Claude…" or
   "Preparing…"). Known issue in 1.0.2: the window stays until the start ends, then the launcher quits and the
   sign-in window stays open; the next start shows the recovery dialog, and **Restore main profile** puts Main back.
   Fix planned for 1.0.4.
5. A normal **Add account** → sign in → the new card opens signed in, and Main is unchanged.

Not covered by a PC step (tests with fakes only): the recovery after a launcher killed between the marker write and
the stash, and a failed process query during the startup recovery.

### 1.0.1

1.0.1 (resilience, Phase 7.5). Install 1.0.1 from the Releases page over 1.0.0 (or let the self-update do it).
Accounts, names and photos stay. Close the launcher between steps.

1. **Normal start.** Every card opens with one click, also one that shows **Not signed in** (Claude shows its own
   sign-in there). The ⋯ menu of every extra account has **Sign in again**; Main has none. The log
   (`%APPDATA%\claude-launcher\sign-in-timings.log`) has `self-check after Claude 5.1231.0.0: ok: … ms` on the first
   start (it runs once), and not on the next start. No notice appears.
2. **Copy diagnostics** → paste: a `Claude check: ok (Claude …)` line; card states as before.
3. **Forced failure** (nothing is saved to the config in this mode). In PowerShell:
   `& "$env:LOCALAPPDATA\Programs\Multi-Account Launcher for Claude\Multi-Account Launcher for Claude.exe" --simulate-claude-change`
   - No card shows **Not signed in**; every card still opens (try each one, closing Claude in between if you like).
   - **Add account**, **Sign in again**, **Remove** and **Change photo** are greyed; hovering says why (test mode).
   - A calm notice: "A Claude update changed something" / "Opening accounts still works…". OK closes it.
   - **Copy diagnostics**: `Claude check: failed: accountKeys (Claude …)`, `Simulated Claude change: yes`, extra
     accounts `unknown` (or `checking` if one was just closed). The log: `startup: --simulate-claude-change …`,
     `card check …: … -> unknown …`, `self-check … (simulated change): failed: accountKeys`.
4. **Back to normal:** start the launcher the usual way: no notice, cards as in step 1, and Copy diagnostics shows
   `Claude check: ok` again (the simulation saved nothing).
5. Optional, **sign-in by hand**: Add account, sign in in the Claude window, press **I've signed in** before the
   automatic step; if it says "No sign-in found yet", the button turns into **I'm signed in** and finishes it.
6. Optional, **Sign in again keeps a working account**: on a signed-in extra card, ⋯ → **Sign in again**, do NOT sign
   in, press **I've signed in**, then **I'm signed in**: "The sign-in was not saved yet" and the Claude window opens
   again. **Cancel**: the card still opens signed in.
