# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P24: rules/rust.md: after the hermetic-tests bullet add "- Exception: a live test may call a real model or service and read a named profile from ~/.koteli only when it is #[ignore = \"<what it calls and spends>\"], runs only with --ignored, refuses at once with the reason when its profile, key, or price is missing (never a scripted fallback), caps its spend, and never prints or writes a key. Reason: real-model evaluation needs real calls, and the gate never runs ignored tests."
- P25: skills/select-work/SKILL.md Gotchas: add "- A design slice reads the rules of the paths its recommendation will touch (the routing table in AGENTS.md) before recommending: a design that breaks a rule is found only when its build slice starts."
<!-- pending:end -->
