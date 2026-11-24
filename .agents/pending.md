# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P44: .agents/skills/live-check-delegation/SKILL.md: replace the Gotcha that starts "The TUI sends every key to an open confirmation, so it cannot quit while one shows" with "An open TUI prompt takes every key but Ctrl+Q, which quits and leaves the prompt waiting in the daemon; type /exit only while no prompt shows, since a typed Enter answers one (a tool prompt allows once). Reason: a run lost an attempt when /exit plus Enter allowed a pending delegation." — evidence: I-046 S3 added Ctrl+Q (seen live: the TUI exited with the question open and the conversation stayed awaiting ask_human)
<!-- pending:end -->
