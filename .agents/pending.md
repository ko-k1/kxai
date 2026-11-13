# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P23: .agents/skills/select-work/SKILL.md: add to Gotchas "Run git fetch and read dev/now.md as origin/master has it before step 2: a local master behind origin shows an Initiative as closed or None while a newer one is proposed or approved, and ranking from it duplicates work. Reason: a session nearly re-ranked gaps from a stale master while I-018 was already proposed."
<!-- pending:end -->
