# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P48: .agents/reference/runtime.md: add an LM Studio note: "An LM Studio model loaded at its default context (262k) can abort; load it explicitly with POST <server>/api/v1/models/load {\"model\": <id>, \"context_length\": 65536} (32768 for a ~20B model), unload with /api/v1/models/unload {\"instance_id\": <id>}, and read the state at /api/v0/models before a run." — evidence: I-083 runs aborted with SIGABRT until the context was set; the procedure was re-found by hand
<!-- pending:end -->
