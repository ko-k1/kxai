# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P37: live-check-delegation: add a Gotcha: to answer a prompt with typed text (ask_agent), drive the scratch daemon over TCP from a script (4-byte LE length + JSON frames): authenticate on every connection with home/.koteli/auth/<port>.token, then chat_agent.start with profile "build", chat_session.attach, and chat_agent.confirm; koteli-cli ask --yes only ever allows. Reason: the ask_human live check lost two runs to an unauthenticated connection and the default profile, which is not offered delegation.
<!-- pending:end -->
