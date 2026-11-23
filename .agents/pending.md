# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P39: .agents/skills/debug-issue/SKILL.md: add to Gotchas "A test that fails only in the gate: loop the binary `cargo test --workspace --all-targets` built (path on its `Running` line), not `cargo test -p`. Reason: workspace feature unification builds a different test binary, and a race may show only there." — evidence: T-192 never failed in 340 runs under -p, then failed 2 of 10 on the workspace binary
- P40: .agents/rules/rust.md: under Tests add "A test that counts log events with a thread-local subscriber (`tracing::subscriber::set_default`) keeps a second `Dispatch` registered while it counts. Reason: while only one dispatcher is registered, tracing-core caches a callsite interest from whichever thread reaches it first, so another test thread with no subscriber makes it never." — evidence: T-192, the orchestration_benchmark flake (#376)
- P43: .agents/skills/live-check-delegation/SKILL.md: add to Gotchas "Started with `setsid <cmd> &`, a helper (a proxy, a stub) runs under a forked PID, so `$!` names the wrong process and `pgrep -f <pattern>` in the same command line matches the invoking shell; start it from a script whose last line is `exec <cmd>`, then take its PID from `ss -ltnp` by its port. Reason: the I-046 S2 check stopped its own shell and skipped the endpoint restore that followed."
<!-- pending:end -->
