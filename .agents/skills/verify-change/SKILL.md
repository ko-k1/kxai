---
name: verify-change
description: Verifies a koteli change before it is called done — evidence for each behavior change where it happens, focused checks, the full gate via scripts/gate.py, and the Definition of Done. Use after implementing any code or docs change, and before committing, opening a pull request, or reporting completion.
---

# Verify a change

Every step below runs, or is reported as NOT RUN with its reason. "Small change", "docs only", and "passed earlier" are not reasons to skip a step silently.

1. Name the evidence each behavior change needs: its observable outcome (output, exit status, a written file, a wire message, the screen) on success and on failure, and the cheapest check that runs its whole mechanism — the [testing strategy](../../../docs/quality/testing-strategy.md#what-a-passing-check-proves) says what each kind of check can show. A plan's Tests table already holds this.
2. Focused checks for what you touched (package names: [workspace](../../reference/workspace.md)):
   ```powershell
   cargo check -p <package> --all-targets
   cargo test -p <package>
   cargo clippy -p <package> --all-targets -- -D warnings
   ```
3. Full gate, once the focused checks pass:
   ```powershell
   python .agents/skills/verify-change/scripts/gate.py          # three lanes at once, each up to its first failing step
   python .agents/skills/verify-change/scripts/gate.py --list   # prints the steps without running them
   ```
   For a Markdown-only change, the checks marked for it in the [AGENTS.md commands](../../../AGENTS.md#commands) are the whole gate. Steps and flags: [commands](../../reference/commands.md).
4. When a behavior's check needs the real binaries, run them: [run-terminal-acceptance](../run-terminal-acceptance/SKILL.md) for terminal handling or daemon wiring, [live-check-delegation](../live-check-delegation/SKILL.md) for routing, workers, the coordinator, or `run_coding_task`, otherwise drive them yourself, after reading the [runtime traps](../../reference/runtime.md#traps). A behavior you could not exercise where it happens is UNVERIFIED.
5. Any failure blocks the change: fix it with [debug-issue](../debug-issue/SKILL.md), then rerun the whole gate, not just the failed step or one package. A lane that failed ran none of its later steps.
6. Walk the Definition of Done and report each item with its evidence.

## Gotchas

- Windows locks a running binary: stop `kotelid` and `koteli` before the gate, or its build steps fail ([runtime traps](../../reference/runtime.md#traps)).
- `--exclude-gui` exists only to reproduce Linux CI; the local gate includes the GUI.
- A `cargo` that fails before it compiles anything may be the host, not the change: [host notes](../../reference/commands.md#host-notes).
- Run `cargo clippy` and `cargo test` unpiped, or check `${PIPESTATUS[0]}`: a check piped into `tail` inside an `&&` chain reports `tail`'s status, so a failing Clippy still let the commit run.

## Definition of Done

- [ ] Focused `check` + `test -p <package>` green for what you touched.
- [ ] Each behavior change is shown where it happens by direct success and failure checks ([tests](../../rules/rust.md#tests)), or reported UNVERIFIED with what is missing and why — an open gap for the user to accept, not a pass.
- [ ] `cargo fmt` and strict Clippy clean — fix the lint, no new `#[allow]`.
- [ ] Full gate green on the host you work on, GUI included; any step not run is reported as NOT RUN with its reason.
- [ ] Behavior change has its `CHANGELOG.md` entry ([git rules](../../rules/git.md)).
- [ ] Reviewed `git diff`/`git status` against the [hard rules](../../../AGENTS.md#hard-rules), the rules for the touched paths, the [security model](../../../docs/core/security-model.md), the [coding-restriction policy](../../../docs/quality/coding-restriction.md), and the [document manifest](../../../docs/document-manifest.md). Reason: diff review is the only cheap catch for boundary drift CI misses.
- [ ] The task is journaled with [improve-agents](../improve-agents/SKILL.md); if one of its triggers applied, the whole skill ran and your final message lists each proposal by ID.
