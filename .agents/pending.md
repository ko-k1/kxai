# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P19: AGENTS.md Commands: beside check_markdown_links.py, list python scripts/check_docs.py as needed for a Markdown-only change, and say it takes --write-index to regenerate docs/INDEX.md. Reason: a docs-only change can now fail the gate on a Status label, the generated index, or a dev/gaps.md row, and the always-loaded command list still names only the link check.
<!-- pending:end -->
