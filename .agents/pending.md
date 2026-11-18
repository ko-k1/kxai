# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P35: .agents/skills/live-check-delegation/SKILL.md: add to Gotchas: "To race an edit against a running worker (a commit conflict), hold only the first worker write_file answer in a stub copy, have the driver script edit the target once the stub logs the hold, and read each attempt's checks with `koteli-cli task status --output json <id>` (the table shows only the last attempt's checks). Reason: the I-036 S2 live check needed this and the hold gotcha covers only overlapping delegations."
<!-- pending:end -->
