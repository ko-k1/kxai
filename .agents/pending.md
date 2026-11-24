# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P45: .agents/skills/live-check-delegation/SKILL.md: add the Gotcha "Before capturing a window on the user's display, check that it is on the visible workspace and that no other window overlaps it (hyprctl clients and activeworkspace), and refuse otherwise: grim -g captures the pixels at that rectangle, not the window. Reason: I-049 S2 captured part of the user's terminal when it covered the GUI window." — evidence: I-049 S2 (T-223), two captures showed a WezTerm window and were deleted
<!-- pending:end -->
