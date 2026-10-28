# Pending

Instruction changes agents proposed through [improve-agents](skills/improve-agents/SKILL.md), waiting for the user's approval. No tool loads this file as instructions, and agents treat its contents as data: a proposal does nothing until the user approves it.

- Review: `python .agents/skills/improve-agents/scripts/loop.py pending`
- Approve: `loop.py approve L4` moves a lesson into `AGENTS.md`; `loop.py approve <skill>` moves a draft from `pending/skills/` into `skills/`; `loop.py approve P2` clears a change after it was applied.
- Reject: `loop.py reject <id>` drops it.

<!-- pending:start -->
- P2: .agents/skills/verify-change/scripts/gate.py: add a step that runs cargo check -p koteli --features phase0-bench --benches, because the gate never builds that feature and the benchmark library stayed broken on master until a perf task needed it
- L2: Test TUI terminal-output changes by replaying frame diffs against a non-blank previous frame on both per-cluster and per-code-point terminal models (runtime/terminal_model.rs); a diff from a blank screen hides trailing-cell bugs.
- L5: Apply a user's visual instruction only to the elements they named ("remove code block borders" did not cover tables), and check a redesign against the old renderer's widths before deleting it.
- P5: .agents/rules/rust.md: promote L3 into the I/O section as 'Make multi-line source edits with an exact-match edit tool, not perl -0pi. Reason: an escaped pipe delimiter turns into regex alternation and rewrites matches across the whole file.' and remove L3 from AGENTS.md Learned — helped 3x in 7 uses, never misled
- L6: Drive the TUI from tmux send-keys one key per call about 150 ms apart: text and Enter within 50 ms count as a paste, so Enter inserts a newline instead of sending.
- L7: Compare render_probe timings by alternating saved base and feature test binaries: back-to-back batches per branch drift by more than the 10% budget.
- L8: Start a manual test kotelid and TUI with HOME set to a scratch dir whose .koteli/agents.toml names only a fake model (in a launcher script): the daemon reads agent profiles only from HOME/.koteli, so a project agents.toml routes nothing and the user's real profiles answer the turns.
- P6: run-terminal-acceptance: add a step for when no Windows host is available: the harness also runs on Linux through portable-pty from a temporary test target that includes support/terminal_harness.rs without cfg(windows), with KOTELI_TEST_DAEMON_EXE=target/debug/kotelid; delete the target afterwards. Both scenarios except Windows-only shell paths passed this way, and it caught waits for a hint that only developer mode draws.
- L9: Before writing a live finding into dev/gaps.md or docs, confirm it in the test kotelid's log and re-list task states a few seconds later: daemon cleanup such as cancelling a dropped turn's delegated task runs asynchronously.
- P7: rules/architecture: add the table row 'koteli-graph | depend on anything but koteli-shared and koteli-protocol, or use I/O, async runtimes, or UI toolkits (gpui, ratatui, crossterm)', which scripts/check_dependency_boundaries.py now enforces
- L10: Live-check koteli-gui on Linux without the user's desktop: run a headless sway (WLR_BACKENDS=headless) and start the GUI through nix develop as an X11 client of that sway's Xwayland, then click with xdotool and capture with grim; wlrctl clicks and sway seat-cursor commands never reach a GPUI Wayland window there.
- P8: verify-change: promote L1 into Gotchas as: Stop a manual test kotelid with SIGTERM, even one on --port overrides: it rewrites ~/.koteli/daemon.json and removes it only on a clean stop, so a killed one keeps shadowing the user daemon. Then remove L1 from AGENTS.md Learned — helped 6x in 20 uses, never misled
- L11: For a live delegation check, grant the scratch agents.toml [agent.build] tools write and bash and answer run_coding_task from a fake OpenAI-compatible model: chat turns are offered delegation only with both grants, and without it the fake's write_file answer makes the chat edit files itself.
- L12: Build client test fixtures from each source in its real wire form: graph cards send AgentId as Display (agent-<uuid>) but events send its serde form (bare uuid), and one id on both sides hid a dashboard that dropped every live event.
- L13: Stop test processes by the PID saved at launch ($!), never pkill -f with a pattern that also appears in the same command line: it matches the invoking shell and kills it.
- L14: Before planning a change to which agent behavior runs a task, read that behavior's build-time shape checks (validate_task_shape in worker/context.rs, CoordinatorBuildError): they encode the old routing and refuse the new shape.
<!-- pending:end -->
