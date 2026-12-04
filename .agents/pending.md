# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P54: .agents/README.md: revise the Merging line: the union driver keeps both journal lines only in a local merge; GitHub ignores it, so once one open branch that appended a journal line merges, every other one shows a conflict: merge origin/dev into it locally, where union resolves it, and push. Reason: the line says such lines never conflict, and an open PR turned conflicting on GitHub the moment another merged, though a local merge was clean.
<!-- pending:end -->
