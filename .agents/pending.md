# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P26: .agents/rules/git.md: add "When asked to commit a file you did not change, first look in the main checkout for an uncommitted edit of it by the user: a worktree session sees only its own tree. Reason: otherwise the edit the user meant stays uncommitted and unpushed."
- P27: rules/clients.md: TUI: divide screen regions (split panes, terminal pane, sidebar) with one-cell line separators, not Borders::ALL frames. Reason: the user rejected full frames because they cost every region two columns and two rows of content.
<!-- pending:end -->
