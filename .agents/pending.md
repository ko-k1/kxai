# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P38: .agents/reference/commands.md: under Host notes add "Any host: check free space (`df -h .`) before the full gate; under about 20 GB, run it as `CARGO_INCREMENTAL=0 python .agents/skills/verify-change/scripts/gate.py` and remove `target/debug/incremental` first. Reason: the workspace debug target is about 20 GB and a full disk fails the build midway, which reads as a compile error." — evidence: the gate stopped on a full disk in 5 journaled tasks (2026-10-29, 11-04, 11-19 twice, 11-20)
- P39: .agents/skills/debug-issue/SKILL.md: add to Gotchas "A test that fails only in the gate: loop the binary `cargo test --workspace --all-targets` built (path on its `Running` line), not `cargo test -p`. Reason: workspace feature unification builds a different test binary, and a race may show only there." — evidence: T-192 never failed in 340 runs under -p, then failed 2 of 10 on the workspace binary
- P40: .agents/rules/rust.md: under Tests add "A test that counts log events with a thread-local subscriber (`tracing::subscriber::set_default`) keeps a second `Dispatch` registered while it counts. Reason: while only one dispatcher is registered, tracing-core caches a callsite interest from whichever thread reaches it first, so another test thread with no subscriber makes it never." — evidence: T-192, the orchestration_benchmark flake (#376)
- P41: .agents/skills/live-check-delegation/SKILL.md: replace the `ask_agent` gotcha with "To answer a worker question in text, copy the stub so a worker whose tools include `ask_human` first calls it with `{"question": "..."}` and writes only after its result, then answer from `koteli-cli chat --resume <id>` or `koteli-cli ask --interactive` (an empty line declines); raw TCP is no longer needed. Reason: the stub never asks, and both clients now answer typed prompts in text."
- P42: .agents/skills/live-check-delegation/SKILL.md: add to Gotchas "The TUI sends every key to an open confirmation, so it cannot quit while one shows and a typed Enter answers it: answer the Build agent's own `run_coding_task` prompt first (Enter allows once), hold the worker's first model call in the stub copy, and `/exit` before the next prompt arrives. Reason: a run lost an attempt when `/exit` plus Enter allowed a pending delegation."
<!-- pending:end -->
