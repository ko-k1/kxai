# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P52: .agents/rules/clients.md: add: TUI: mark a chosen row with a soft tint of its panel (at most 1.5:1 contrast against it) and text that stays at least 3:1 on the tint, never a solid accent fill or reverse video. Reason: the user found the accent-filled slash highlight glaring, and an accent name on a tint fell under 3:1 in solarized-dark.
- P53: .agents/rules/clients.md: add, in place of P52: TUI: mark a chosen row with a soft tint of its panel (at most 1.5:1 contrast against it), never a solid accent fill or reverse video. Reason: the user found the accent-filled slash highlight glaring, and wants the chosen slash command in the accent even where that reads under 3:1 on the tint.
<!-- pending:end -->
