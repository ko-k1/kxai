# Workers spawn bounded sub-agents (Roadmap 4.1)

Status: on hold — 2026-10-28 (after ADR-0013 AO4; see the progress log)

## Goal

Open Phase 4 with Roadmap 4.1: a task worker can hand part of its own work to
a sub-agent, wait for it, and use its outcome, within its own capability
domain and a bounded depth. The session graph already draws parent chains,
so a deep hierarchy shows there with no client change.

## Today (checked in code)

- Only a chat turn (`run_coding_task`) and a `CoordinatorAgent` (multi-file
  split) create tasks. A worker (`CodeWorkerAgent`) has repository and
  code-graph tools only (`AgentFactory::worker_tools`,
  `crates/application/src/agent/factory.rs`).
- `RuntimeHandle::submit_child_task(parent_agent, task)`
  (`crates/core/src/runtime/mod.rs`) lets a running agent yield its
  execution slot while it waits; the runtime sets the child's `parent` and
  session (ADR-0012) and cascades cancellation to children.
- Workers write to a private overlay. A child commits to the base
  repository; the parent's later reads of files it has not written fall
  through to the base and see the child's result. A parent that wrote the
  same file would have its own commit rejected by the hash check
  (`docs/core/consistency-model.md`).
- `Task` has no depth; depth can be counted along the `parent` chain.

## Phases (one PR each)

### R1 — `spawn_subtask` for workers

- A worker granted `write` gets `spawn_subtask { description, targets,
  kind? }` (destructive, like `run_coding_task`). The child:
  - may write only `targets`, each inside the parent's writable paths and
    not yet written by the parent (else the call is refused, naming the path);
  - gets the parent's tool permissions, never more;
  - is submitted through `submit_child_task`, so the parent yields its slot;
  - is refused when the parent chain is already `max_depth` deep
    (default 3; counted from the delegating chat task).
- **Handoff**: once spawned, the child's targets leave the parent's writable
  set for the rest of the parent's run; the parent can read them, and sees
  the child's committed result.
- The tool result is the child's outcome (state, changed files, final
  output), the same as `run_coding_task` returns to a chat.
- Parent cancellation, failure, or a timeout cancels the child (already
  done by the runtime's cascade; tested here).

### R2 — Limits and visibility

- `[orchestration]` in `koteli.toml`: `max_depth` (1..=5) and
  `max_children_per_task`; unknown or out-of-range values stop the daemon
  at startup, as other sections do.
- The child's budget comes out of the parent's remaining budget (tokens and
  deadline), so a deep chain cannot outlive the turn that started it.
- Docs: agent model, workflow, roadmap 4.1, gaps; the graph already shows
  the chain (checked in the TUI and dashboard).

## Behavior and compatibility

Additive: a new worker tool and an optional config section. No wire field
(depth is derived), no persisted schema, no client change.

## Tests

- R1: a spawn inside the parent's scope runs and returns the child's outcome;
  a target outside the scope, one the parent already wrote, and a spawn at
  max depth are refused with the reason; after a spawn the parent's write to
  the handed-off path is refused; cancelling the parent cancels the child;
  a worker without `write` is not offered the tool.
- R2: config bounds and startup errors; a child's deadline never exceeds its
  parent's.

## Verification

Focused `cargo test -p koteli-core -p koteli-agents -p koteli-application`,
the full gate, and a live run: a scratch daemon on a stub model whose worker
calls `spawn_subtask`; `ask` reports both tasks, `agent inspect` shows the
child with its parent, and the graph shows three levels.

## Risks and rollback

- Runaway fan-out: bounded by depth, per-task children, and the inherited
  budget.
- Deadlock when every slot waits on a child: `submit_child_task` already
  yields the slot; the live run checks it with one worker slot.
- One PR per phase; each reverts alone.

## Decisions needed

1. Handoff (child targets leave the parent's writable set) vs. letting the
   parent edit them after the child commits (needs a rebase of its overlay,
   which `dev/gaps.md` lists as not implemented). Draft: handoff.
2. Default `max_depth`: the vision says 5; the draft says 3 to start small.
3. Tool name: `spawn_subtask` (draft) or reuse `run_coding_task` for workers.

## Approvals needed

None for R1. R2 adds a config section (compatible, optional).

## Progress log

- 2026-10-28 — drafted after the agent-inspect PR. Next: agreement on the
  three decisions.
- 2026-10-28 — on hold: the owner adopted adaptive orchestration
  ([ADR-0013](../../docs/adr/0013-adaptive-orchestration.md)). Specialists
  may spawn only with an explicit `spawn:` grant, and the system compiles the
  team, so R1 as drafted (every writing worker gets `spawn_subtask`) is
  withdrawn. It resumes after AO4 (authority protocol) as a grant inside an
  execution plan; the three decisions are asked again then.
