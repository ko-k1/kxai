# Workers spawn bounded sub-agents (Roadmap 4.1, AO4b)

Status: complete — 2026-10-29 (R1 and R2 built)

## Goal

Open Phase 4 with Roadmap 4.1 inside ADR-0013's authority protocol: an
implementer the system granted `spawn:implementer` can hand part of its own
write scope to a sub-agent, wait for it, and use its outcome. The system, not
the agent, decides who may spawn, and the runtime bounds the depth. The
session graph already draws parent chains, so no client change.

## Today (checked in code on master fc61f14)

- `Authority::compile` (`crates/core/src/authority.rs`) gives
  `spawn:implementer` only to a manager (a coordinator running a plan of
  several steps); an implementer never spawns.
- A directory target (`src/`) compiles to `write:src/*`: a scope the system
  cannot split into files itself, so it runs as one step on one worker.
- `RuntimeHandle::submit_child_task` (`crates/core/src/runtime/submit.rs`)
  admits a child only inside its parent's authority (`admits_child`), yields
  the parent's slot, links `parent` and session, and cascades cancellation.
  There is no depth bound; `Task.parent` gives the chain.
- The coordinator awaits children through `ChildTaskRuntime`
  (`crates/agents/src/coordinator`); a worker's tools come from
  `AgentFactory::worker_tools`, its file access from the `CapabilityEnforcer`
  that `repository_scope.rs` builds from its authority.

## Scope

- In: who gets a spawn grant, the runtime depth bound, a worker
  `spawn_subtask` tool, the handoff of spawned paths, tests, docs.
- Out (R2): a `[orchestration]` config section (`max_depth`,
  `max_children_per_task`), per-child budget carving beyond what AO3b's
  token split already does. Also out: `spawn:` roles other than implementer,
  A2A messages between parent and child.

## Changes (R1, one PR)

| File | Change and why |
|---|---|
| `crates/core/src/authority.rs` | `compile` adds `spawn:implementer` to an implementer whose step writes a directory or pattern target; `admits_child` unchanged (the child's writes must sit inside the parent's) |
| `crates/core/src/runtime/{mod,submit}.rs` | refuse a child whose parent chain is already `MAX_DEPTH` (3) deep: `AuthorityError::TooDeep`, counted from the delegating chat task |
| `crates/agents/src/worker/` (new `spawn.rs`) | `spawn_subtask { description, targets }` tool: builds a child task with the parent's tool permissions and the given file targets, submits it through `ChildTaskRuntime`, waits, returns the child's state, changed files, and checks |
| `crates/application/src/agent/{factory,repository_scope}.rs` | offer `spawn_subtask` only when the worker's authority holds the spawn grant; the enforcer gains a handed-off set, so after a spawn the parent can read but not write those paths, and a path the parent already wrote cannot be spawned |
| docs | agent model, adaptive orchestration (AO4), security model, roadmap 4.1, gaps, changelog |

## Behavior and compatibility

Additive. A file-targeted task behaves as today (no spawn grant). A
directory-targeted implementer gets one more tool. New refusals: too deep,
a target outside the parent's write grant, a path already written or
handed off. No wire field (depth is derived), no persisted schema, no
config, no migration guide.

## Tests

- Authority: an implementer of a directory step holds `spawn:implementer`;
  one of file steps does not.
- Runtime: a child at depth 3 is refused with `TooDeep`; one at depth 2 is
  admitted; cancelling the parent cancels the grandchild.
- Worker tool: a spawn inside `src/` runs and returns the child's outcome;
  a target outside it, one the parent wrote, and a second spawn of the same
  path are refused with the reason; after a spawn the parent's write to the
  path is refused; a worker without the grant is not offered the tool.
- Benchmark: one scenario where a directory task spawns a child.

## Verification

Focused `cargo test -p koteli-core -p koteli-agents -p koteli-application`,
the full gate, strict Clippy on latest stable, and live-check-delegation on
a directory target with a stub model whose worker calls `spawn_subtask`:
`ask` reports both tasks, `agent inspect` shows the child's parent, and the
graph shows three levels; with one runtime slot, to rule out deadlock.

## Risks and rollback

- Runaway fan-out: bounded by depth and by the child's writes sitting inside
  a shrinking parent scope; per-task child counts wait for R2.
- Deadlock when every slot waits: `submit_child_task` yields the slot; the
  live check uses one slot.
- Revert the branch.

## Decisions needed

1. Who gets `spawn:implementer`: implementers of a directory/pattern step
   (draft), or every writing implementer.
2. Handoff (spawned paths leave the parent's writable set) vs. the parent
   editing them after the child commits (needs an overlay rebase, not
   implemented). Draft: handoff.
3. Depth bound: 3 as a constant now, configurable in R2 (draft), or 5.

## Approvals needed

None for R1: no dependency, schema, config, or file deletion.

## Progress log

- 2026-10-28 — drafted after the agent-inspect PR.
- 2026-10-28 — on hold: ADR-0013 adopted; R1 as drafted (every writing
  worker spawns) withdrawn until AO4.
- 2026-10-28 — redrafted after AO4a–AO7c on master: spawning is a
  `spawn:implementer` grant the system compiles for directory steps, and the
  runtime bounds depth. Next: agreement on the three decisions.
- 2026-10-29 — agreed: directory steps only, handoff, depth 3 as a
  constant. R1 built on `worktree-recursive-spawning`. The handed-off set
  lives in `koteli_core::handoff` (a `HandoffLedger` and a `HandoffRepository`
  decorator over the capability enforcer) instead of the enforcer itself, so
  infrastructure is unchanged; the depth bound is `AuthorityError::TooDeep`
  under `ChildOutsideAuthority`. Children take half the parent's tokens; the
  plan's benchmark scenario became a factory end-to-end test on one runtime
  slot (the benchmark's scripted worker rewrites shown files only).
  Verified: authority 9, runtime 23, handoff 2, spawn tool 4, factory and
  repository-scope end-to-end tests; `koteli-core` 125, `koteli-agents` 86,
  `koteli-application` 244 passed; full gate (10 steps) and strict Clippy on
  Rust 1.99.1. Live, with live-check-delegation and a stub variant whose
  directory worker calls `spawn_subtask` on `TARGETS: src/`: the parent
  logged `grants=read:** write:src/* network spawn:implementer`, the child
  `write:src/parser.rs` only; the parent's write to `src/parser.rs` was
  refused (`write to a handed-off file refused`), the child appended to it,
  the parent wrote `src/lib.rs`, and both tasks merged. Next: R2 (config
  for depth and child count, budget carved from what the parent has left).
- 2026-10-29 — R2 drafted and agreed ("go ahead") with four decisions:
  `max_depth` 2..=5 (2 still runs a coordinator's steps), the child count
  limits only an implementer's sub-agents (a coordinator's steps are its
  compiled plan), tokens are carved from what earlier children left rather
  than what the parent spent, default 4 children. Built on
  `feat/spawn-limits`: `koteli_core::authority::SpawnLimits` replaces
  `MAX_TASK_DEPTH`; `Runtime::with_spawn_limits` (callers of `new`
  unchanged); the runtime refuses `TooManyChildren` per implementer attempt
  (children owned by the parent agent) and cuts a child's deadline to the
  parent's end; `spawn_subtask` takes half of the un-carved tokens, gives
  them back on a refusal, and refuses below `STEP_TOKEN_FLOOR` (or half the
  budget); `[orchestration]` in `koteli.toml` with startup errors out of
  range. `koteli-cli config show` does not list the section, as it lists
  neither `[image]` nor `[[command_tool]]`. Verified: depth test at limits
  2 and 4, child-count test for implementer and manager, deadline test
  (both new runtime tests fail with their check removed), spawn carving
  test, config bounds test; `koteli-core` 127, `koteli-agents` 87,
  `koteli-application` 245 passed; full gate (10 steps, strict Clippy) on
  Rust 1.99.1 (latest stable). Live, with live-check-delegation, a stub
  whose directory worker calls `spawn_subtask` twice and writes
  `src/lib.rs`, and `[orchestration] max_children_per_task = 1`: the first
  child got `budget=100000`, the second `budget=50000` and was refused
  (`child task refused … already started 1 sub-agents`, wording then
  changed to name `max_children_per_task`), the parent wrote `src/lib.rs`,
  and both tasks merged. Not covered: subtracting the parent's spent tokens.
