# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P2: .agents/skills/verify-change/scripts/gate.py: add a step that runs cargo check -p koteli --features phase0-bench --benches, because the gate never builds that feature and the benchmark library stayed broken on master until a perf task needed it
- L2: Test TUI terminal-output changes by replaying frame diffs against a non-blank previous frame on both per-cluster and per-code-point terminal models (runtime/terminal_model.rs); a diff from a blank screen hides trailing-cell bugs.
- L3: Make multi-line source edits with an exact-match edit tool, not perl -0pi: with | as the delimiter an escaped \| becomes regex alternation and rewrites matches across the whole file.
- L4: Replay TUI test frames from the buffer Terminal::draw returns, not TestBackend::buffer(): the backend keeps stale symbols under wide glyphs that a real diff would resend.
<!-- pending:end -->
