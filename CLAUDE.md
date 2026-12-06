@AGENTS.md

# Only for Claude (Claude Code and Claude chats)

The rules for every agent are in `AGENTS.md` (imported above). These lines apply only to Claude.

## Claude Code

1. Use the **dev-economico** skill. If it is not available in this session, say so at the start of the report and
   work economically: read only what is needed, closed scope, test before calling it done.
2. Read `docs/STATUS.md` and only the current phase's section in `docs/PHASES.md`. Read `SCOPE.md` and `WINDOWS.md`
   only in the sections the task cites.
3. You run as local Claude Code on my PC. The GitHub MCP tools also work for Actions and PRs.
4. Route 3 (hand a task to Neon): only a whole task with a ready `ficha.md`, one call at a time, never in a loop:
   `$env:Path += ";$env:LOCALAPPDATA\agy\bin"; $null | agy -p "Follow the task in .agents/tarefas/<task>/ (AGENTS.md)" --model gemini-4-neon-high --print-timeout 30m`
   The `$null |` keeps it from hanging. The answer that counts is the task's `relatorio.md` (terminal output is not
   guaranteed). In `-p` mode anything that needs approval is denied without warning (exit 0): check `estado.md`.
   Never `--dangerously-skip-permissions`. Afterwards: read the report, run the acceptance command and check
   `git diff --stat`.
5. Never use effort max.

## Claude chats

- Writing a task: `ficha.md` with `ROUTE · model` at the top, in the task folder on my PC (through the PC bridge).
- By default I start Neon myself in the Antigravity app (I watch it and approve), then tell the chat it is done.
  The chat is never notified when a run ends; it reads `estado.md` and `relatorio.md` when I say so.- Starting Neon yourself (route 1 from the chat): only after I say yes, only a whole task with a complete ficha,
  one run at a time. Start it in the background on my PC through Desktop Commander:
  `cd C:\codiguinhos\Github\Claude-Launcher; $env:Path += ";$env:LOCALAPPDATA\agy\bin"; $null | agy -p "Follow the task in .agents/tarefas/<task>/ (AGENTS.md)" --model gemini-4-neon-high --print-timeout 30m`
  then end the turn; read `relatorio.md`, `estado.md`, `git diff --stat` and CI when I say it is done. In `-p` mode
  anything that needs approval is denied silently: a task that writes `.github`, AGENTS.md or CLAUDE.md, or runs
  `npm ci`, goes through the app instead. Prefer a short, fresh chat for dispatching (each check costs one turn).
  In `-p` only these run: read-only git, `npm test`, `npm run typecheck|build`,
  `powershell -ExecutionPolicy Bypass -File tools/check.ps1 [-Shots]` and
  `powershell -ExecutionPolicy Bypass -File .agents/bin/launcher-publish.ps1 ...` (a local tool on my PC, not in git:
  branch from main, commit of the listed files, push, PR; this repo only, never merges). A ficha for `-p` says this in
  a "Modo agy -p" section, with the commit message and PR body as files in the task folder.
- Broad research that does not need web judgment: hand it to Neon (`agy -p` writing
  `_rascunhos/pesquisa_<topic>.md`, not in git). Broad web research: write a briefing I paste into Gemini Deep
  Research, ending with "Resumo para o Claude" (up to ~40 lines, with links); read only that summary when enough.
- The planning chat checks the diff and the report before I merge, and keeps `docs/`, the issues and the Project
  handoff up to date.

## Compact instructions

When the conversation is compacted, keep: the task and its issue, decisions made (also the ones I made in the
conversation), files touched, the verification commands and their last result, and what is left. Drop file dumps
and long command output.
