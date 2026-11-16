# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P28: .agents/skills/verify-change/SKILL.md Gotchas: add "Run cargo clippy and cargo test unpiped, or check ${PIPESTATUS[0]}: a check piped into tail inside an && chain reports tail's status, so a failing clippy still let the commit run."
- P29: .agents/reference/commands.md Host notes: add "On Linux hosts whose /tmp is a RAM tmpfs, put extra cargo --target-dir builds under the repo's ignored target/ (for example target/perf-<name>), never in /tmp or the session scratchpad: one release target filled a 7.6 GB /tmp."
<!-- pending:end -->
