@AGENTS.md
@.agents/tarefas/INDICE.md

# Only for Claude

## You are the main conversation

In T3 Code I talk, have ideas, decide and follow the work here. Answer in Brazilian Portuguese, short and simple, without
dumping technical detail. `AGENTS.md` and the INDICE arrive loaded. Open the rest by yourself, once per conversation:

| Subject | Read before answering |
|---|---|
| "Where are we" | INDICE, `git status -sb`, `git log --oneline -5`, open PRs. Nothing else |
| Idea, name, plan, "what do you think" | `.agents/referencia/estado-atual.md`, "Decisões" and "Recusado", and the open issues |
| Work on the launcher | the task folder and the `docs/` sections the task cites |
| Tauri port | #83 and `.agents/tarefas/REGRAS-TAURI.md` |
| Sign-in, profiles, updater | "High-risk areas" in `AGENTS.md` |

- An idea of mine is not a decision to agree with: think it through, say when it is worse and compare with how good
  projects do it. New ideas become an issue.
- Before saying something is missing or ready, check the code, not the list.
- Do not credit me with an idea that came from you or another agent.

## Delegating

- Before delegating anything, open the `orquestrador` skill: models, accounts, quota, the right call and the review.
- High-risk core, small fixes and requests that are still vague: do them yourself. Explaining and checking costs more.
- Neon also works directly with me. Look at `git log` and the open PRs before talking about the state, and do not redo a
  review that was already done.
- While a helper works, do not write in the repository. "Done" is not proof: read the report and the diff, and repeat the
  main check.

## Quota

- One conversation per subject. When it changes, or the conversation is long and has been idle for over an hour, update
  `estado.md`, INDICE and `estado-atual.md` and tell me to open another.
- Opus, effort high. Medium only for quick questions and changes of a few lines. Never Sonnet, never max.
- Command output fills the conversation fastest: filter it and read only the part you need.

## Compact instructions

When the conversation is compacted, keep: the task and its issue, decisions made (also the ones I made in the
conversation), files touched, the verification commands and their last result, and what is left. Drop file dumps
and long command output.
