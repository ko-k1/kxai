# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P36: select-work: add to Gotchas: before an Initiative names the user-facing path its fix serves, find that call's production callers in the current code (excluding delegating wrappers and tests). Reason: a design's Evidence describes the code before its build slices and later Initiatives, so a path it cites may have moved, and the Initiative then guards code nothing calls.
<!-- pending:end -->
