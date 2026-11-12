# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P20: AGENTS.md: in the first paragraph replace "Project state lives in `.koteli/`." with "State lives in the project `.koteli/` and in `~/.koteli/` (the daemon configuration and what it keeps per project between runs)." Reason: the daemon reads its configuration from `~/.koteli` only and keeps events, task records, and checkpoints under `~/.koteli/runtime/`, so the present sentence sends a reader to the wrong directory.
- P21: AGENTS.md: in the first paragraph replace "Project state lives in `.koteli/`." with "Configuration loads from `~/.koteli/`; a repository has `.koteli/` configuration of its own only after the TUI `/init` command, and a chat turn keeps its store in `.koteli/store/`." Reason: `~/.koteli` is always loaded and a project gets configuration only from `/init`, as in other agent harnesses; the present sentence names neither level. Replaces P20, whose wording led with the project directory.
- P22: AGENTS.md: in the first paragraph replace "Project state lives in `.koteli/`." with "Configuration loads from `~/.koteli/`; a repository has `.koteli/` configuration of its own only after the TUI `/init` command, and state lives under `~/.koteli/runtime/`." Reason: the store and web cache no longer sit in the project, so the present sentence and the wording of P20 and P21 are both wrong. Replaces P20 and P21.
<!-- pending:end -->
