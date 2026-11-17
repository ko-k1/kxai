# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P33: .agents/reference/commands.md: move L3 (multi-line edits with an exact-match edit tool, never perl -0pi with | delimiter) into the host/tool notes with its Reason, and remove it from AGENTS.md Learned — helped 11x, misled 0, names one tool
- P34: .agents/skills/live-check-delegation/SKILL.md: add a Gotcha — to see a TUI screen live on Linux without tmux, drive the real koteli in a Python pty (TIOCSWINSZ, answer ESC[6n) and render it with pyte from a throwaway venv; and run HOME=<scratch> commands from a script file, since a worktree-isolated session refuses inline HOME= commands — T-148 needed both
<!-- pending:end -->
