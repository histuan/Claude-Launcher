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
- The planning chat checks the diff and the report before I merge, and keeps `docs/`, the issues and the Project
  handoff up to date.
