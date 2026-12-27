# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P111: stop-cli-chat-turn: in step 5, replace 'shows `This turn is dropped from the conversation` and the next request does not carry it' with 'shows `Stopped before a step was finished; say "go on" to continue.` and the next request carries it, followed by the note that it was stopped' (T-494 changed both)
<!-- pending:end -->
