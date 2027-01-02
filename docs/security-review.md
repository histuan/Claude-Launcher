# Security review (Tauri version)

The checklist of [`ideas/security-review.md`](./ideas/security-review.md), applied to the Tauri code of 1.1.0. "Test" names
what fails if the protection is removed.

## Window and page

| Item | State | Where |
|---|---|---|
| Content-Security-Policy | Only the bundled page: no remote script, style, font or connection | `tauri.conf.json` → `security.csp` |
| Navigation and new windows | Only `/renderer/index.html` of the app; every new window is refused | `window.rs` `is_allowed_navigation`, test `allowed_navigation_permits_only_the_bundled_index_page` |
| What the page may call | Events, plus the launcher's own commands. No file, shell or network plugin is open to the page | `capabilities/` |
| Text from the person in the page | Written as text, never as HTML. The three `innerHTML` uses are fixed icons | `app.ts`, `appSwitch.ts`, `settings.ts` |
| Addresses opened in the browser | Fixed: the repository, a release page whose version was checked, and the bug form with the launcher's version | `window.rs`, `updates.rs` |

## Files and processes

| Item | State | Where |
|---|---|---|
| Deleting a profile | Only a folder right inside the profiles folder, never through a junction, and never the main account | `claude/mod.rs` `delete_profile_dir` and its tests |
| PowerShell | Full path under `%SystemRoot%`, fixed scripts, no text from the person | `claude/lookup.rs` |
| Ending a process | Path, start time, parent and profile are checked again on the open handle | `claude/processes.rs` `matches_verified_target` |
| Photos | PNG only, at most 2 MB and 1024 px, checked before it is written; the file name comes from a checked id | `store.rs`, test `photos_validate_decode_save_read_and_delete` |
| Memory `.zip` | At most 20 MB, 500 entries and 2 MB of text, measured while it inflates; nothing is written to disk | `memoryZip.ts`, `test/memoryZip.test.ts` |
| Config | Written to a side file and renamed; a file that cannot be read is never overwritten | `store.rs` `write_bytes_atomic` |

## Secrets and privacy

- Cookie values are never selected from the database, only name, host, expiry and length. The temporary copy is deleted even
  after a failure.
- From Claude's `config.json` the launcher uses key names and one true/false value (`windowSizeWasSignedIn`).
- Logs carry card ids, steps and times. The diagnostics report drops folders, e-mails and names
  (`test/diagnostics.test.ts`).
- "Report a problem" puts only the launcher's version in the address. The diagnostics go to the clipboard.

## Updates

- HTTPS only, and only when the build carries the public key. The signature covers the file and its version, so an old
  installer cannot be offered as a new one (`requireSignedVersion`).
- No update starts during a sign-in, while a folder is being moved or deleted, or while the main profile is set aside.

## Repository

- CodeQL, Dependabot, and read-only tokens by default in every workflow.

## Findings

| Finding | Severity | What was done |
|---|---|---|
| Dependabot did not follow the Rust dependencies, which are the ones that ship | Medium | Added `cargo` to `dependabot.yml` |
| `npm audit`: known problems in `cross-spawn`, `js-yaml` and `tar`, used by the build tools only | Low, not in the installed app | Updated in `package-lock.json` |
| `npm audit`: `semver` and `minimatch`, through `electron-builder` and `electron-updater` | Low | They leave with the Electron code |
| The release signing key does not exist yet | Blocks self-update in the Tauri version | Steps in [`DEVELOPMENT.md`](./DEVELOPMENT.md) → "Update files and the release key" |
| The installer has no code signature, so Windows warns about it | Known | `README.md` → "Code signing policy" |

Not covered: a known-vulnerability check of the Rust dependencies (`cargo audit` is not installed here; Dependabot alerts do
it on GitHub), and Claude Desktop itself.
