# Security Policy

## Supported versions

Security fixes apply to the latest version published on the [Releases page](https://github.com/histuan/Claude-Launcher/releases). Older versions do not receive backports.

## Reporting a vulnerability

Report security vulnerabilities privately through [GitHub Private Vulnerability Reporting](https://github.com/histuan/Claude-Launcher/security/advisories/new) (open the **Security** tab, choose **Advisories**, then **Report a vulnerability**). Do not open a public issue for a vulnerability.

Include what helps reproduce the problem:

- launcher version (shown in the bottom-right corner of the app);
- Windows version (for example, Windows 11 24H2);
- steps to reproduce and the affected file or code path, if known;
- a proof of concept that does not expose real accounts, tokens, or personal data.

The maintainer will review the report and reply in the private advisory.

## Scope

In scope:

- profile isolation, folder moves, stash and restore, and profile deletion (`src/main/signInFlow.ts`, `src/main/system/claudeProfile.ts`);
- process spawning, PowerShell calls, and `Claude.exe` path resolution (`src/main/system/`);
- Electron window hardening (`contextIsolation`, `sandbox`, preload, IPC input validation, CSP, and navigation blocks);
- automatic updates, release publishing, and CI workflows (`.github/workflows/`);
- local file handling (configuration, card photos, memory exports) and diagnostics redaction.

Out of scope:

- vulnerabilities in Anthropic's official Claude desktop app or on `claude.ai` (report those to Anthropic);
- attacks that require existing administrator privileges on Windows;
- browser or Windows SmartScreen warnings caused by the installer not being code-signed yet (documented in [`README.md`](./README.md#first-install) and [`README.md`](./README.md#code-signing-policy)).

## What the launcher never collects or reads

- The launcher collects no telemetry and sends no personal data. Its only network requests go to GitHub to check for a newer release and, if you choose **Install**, to download it.
- It never reads, decrypts, logs, or uploads cookie values, session tokens, or chat contents. When checking whether a profile is signed in, it inspects only cookie metadata (name, host, expiry, and value length) on a temporary copy that is deleted right after.
- **Copy diagnostics** writes a redacted report to your clipboard only. It strips user folder paths, e-mails, names, and long values, and sends nothing over the network.
