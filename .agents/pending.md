# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P20: AGENTS.md: in the first paragraph replace "Project state lives in `.koteli/`." with "State lives in the project `.koteli/` and in `~/.koteli/` (the daemon configuration and what it keeps per project between runs)." Reason: the daemon reads its configuration from `~/.koteli` only and keeps events, task records, and checkpoints under `~/.koteli/runtime/`, so the present sentence sends a reader to the wrong directory.
<!-- pending:end -->
