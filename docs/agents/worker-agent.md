---
title: Worker Agent
tags: [agent, worker, coordinator, code-task, tool-loop]
related: [agent-model.md, ../adr/0008-graph-projected-worker-context.md, ../core/workflow.md, ../core/security-model.md, ../migrations/phase-12-compatibility-release.md]
priority: required
reading_order: 5
last_updated: 2026-09-29
---

# Worker Agent

Status: **Current — file-scoped worker/coordinator behavior** as of 2026-11-14.

## Current Implementation

`CodeWorkerAgent` is the concrete file-scoped model/tool behavior. It accepts
only an immutable `WorkerContext` built by the agent-owned
`CodeBehaviorFactory`. The worker snapshots its scope, runs the shared tool
loop, records repository writes, emits observation events, and returns
`AgentOutput`. Writes stay in a private `WorkspaceRepository` until the
workflow validates and commits the resulting `FileChange` values.

`koteli-application::ApplicationBehaviorFactory` does not construct provider or
repository adapters inside the agent crate. It resolves the profile/backend,
creates a capability-scoped workspace and explicit tool catalog, selects the
prompt/context window, and passes a complete `CodeWorkerInput` to
`CodeBehaviorFactory`.

When the daemon's task repository is on disk, the factory also adds a code
map of the task's Rust targets: each definition's callers and callees from the
syntactic code graph, with how each call was matched and the headers of
definitions in other files. The worker receives it as untrusted text after its
files. See [ADR-0008](../adr/0008-graph-projected-worker-context.md).

## Architecture

Common loop/runtime contracts live in `koteli-core`; application composition and
concrete adapters stay outside `koteli-agents`.

| Module | Responsibility |
|--------|----------------|
| `koteli-core::tool_loop` | Generic model/tool turn loop over `ChatBackend`, `Tool`, `ToolDef`, `ToolCall`, and `ToolResult` |
| `koteli-core::chat` | Interactive conversation state, destructive-tool confirmation, and chat UI event mapping |
| `koteli-agents::repository_tools` | Repository-backed `read_file`, `write_file`, `edit_file`, `search_files`, `grep_code`, and `data_analyze` tools |
| `koteli-agents::worker::context` | Task-shape/path/resource validation and immutable context assembly |
| `koteli-agents::worker::factory` | Agent-owned `CodeBehaviorFactory` and injected monotonic clock |
| `koteli-agents::worker` | `CodeWorkerAgent` execution, backend adapter, event observer, deterministic change extraction, steering, and the `spawn_subtask` and `dispute_review` tools |
| `koteli-agents::check_change` | The `check_change` tool: a worker builds its own edits before it finishes |
| `koteli-agents::coordinator` | One child per step of the task's plan, with runtime-snapshot outcome reconciliation |
| `koteli-application::agent` | Profile resolution, backend cache/health, repository scope, and `ApplicationBehaviorFactory` routing |

## Boundaries

- `koteli-agents` depends only on `koteli-core` and `koteli-shared`. It has no
  provider environment/API-key lookup, filesystem adapter, or daemon client.
- Empty descriptions, zero token budgets, missing/non-file scope, invalid
  and repository paths fail before execution with `CodeWorkerBuildError`.
  A worker accepts any number of writable targets; whether several run on
  one worker or a coordinator is the routing policy's choice.
- Worker tools keep the existing names and core argument schemas:
  `read_file`, `write_file`, `edit_file`, `search_files`, `grep_code`, and
  `data_analyze` (CSV/JSON summary, read-gated like the other read tools). A
  worker granted `read` in a daemon whose task repository is on disk also
  gets `find_symbol`, `find_references`, `call_graph`, and `module_graph`,
  which answer over its
  private overlay and so see its own unmerged edits.
- Three more tools depend on the task: a writing worker under `kotelid` gets
  `check_change` ([workflow](../core/workflow.md#worker-change-check)); the
  implementer of a directory step gets `spawn_subtask`, which hands files to
  a sub-agent ([authority](../core/adaptive-orchestration.md#what-exists-today));
  and an implementer whose last attempt a review sent back gets
  `dispute_review`. Workers have no shell.
- A worker whose model answers with no file written is told once per
  attempt that its result is the change written to its targets, and runs
  on; if it still writes nothing, the workflow refuses the empty change
  ([workflow](../core/workflow.md#an-attempt-that-wrote-no-file-design)). A
  coordinator's output is marked `coordinated`, so its own empty change,
  when its children committed theirs, is not refused.
- Write enforcement stays layered: task writable paths are checked by the
  worker tool and repository capabilities are still enforced by
  `CapabilityEnforcer`.
- Read permission controls both eager repository context and the read/search
  tool catalog. Snapshot hashes remain available for optimistic write
  conflict checks without exposing file content to a write-only worker.
- Eager context is bounded to 1 MiB per repository file and 4 MiB in total.
  The code map is at most 16 KiB, counts toward the total, and is replaced by
  a note rather than failing the task when the files already fill it.
  Repository tool reads/writes are limited to 1 MiB, search output to 200
  paths, and grep output to 50 bounded lines from at most 100 files.
- Under `kotelid` with an on-disk task repository, every code worker (a
  single worker, a small multi-agent step, a coordinator's child) receives
  that directory's `AGENTS.md` as the
  [chat turn's project instructions](conversational-agent.md#project-instructions)
  are read: one loader, at most 32 KiB, no links, labelled untrusted data
  with the source `project_instructions:AGENTS.md`. It follows the task
  instruction on every model call but is not part of the worker's
  conversation, so a checkpoint never saves it and a resumed or retried
  attempt gets the file as it is when that attempt is built. On a fresh
  attempt it counts toward the 4 MiB total after the files and before the
  code map, and is replaced by a note when the files already fill it. It
  grants nothing: the task's capabilities stay as they were. The independent
  reviewer receives the same file after the change it reviews
  ([AO7a](../core/adaptive-orchestration.md#what-exists-today), I-018 S2).
- Worker write isolation is real, but stable snapshot reads are still partial:
  reads not already in the overlay fall through to the live base repository.
  Original content hashes prevent a later commit from silently overwriting a
  concurrently modified target, and the files a worker read and left
  unchanged must still hold what it read when its change commits; otherwise
  the attempt fails a retryable `reads_unchanged` check
  ([consistency model](../core/consistency-model.md#current-behavior)), and
  the retry continues the worker's conversation and edits, told to read the
  changed files again.

## Coordinator behavior

`ApplicationBehaviorFactory` routes a task by its execution plan
(`koteli_core::execution_plan`, [adaptive orchestration](../core/adaptive-orchestration.md#what-exists-today)):
a plan of several steps goes to a `CoordinatorAgent`, which submits one child
per step. A step is a group of targets the code graph shows calling one
another, so a child may write several targets; a target with no call to or
from the others is a step of its own. Shared read-only contexts and execution
settings are copied to each child, except the token budget: the steps share
it by their target counts (`execution_plan::split_tokens`, at least 16 000
each), so a split task spends what it was granted, not a multiple of it.

The coordinator queries reliable runtime snapshots every 50 ms. Observation
event delivery is not part of its correctness path. It fails on an incomplete
snapshot, cancels submitted work after submission/query errors or parent
shutdown, and cancels unfinished siblings as soon as one child reaches a
non-merged terminal state — except once per coordinator, when the failed
child's recorded failed checks name another step's target
(`koteli_core::re_evaluation`): it then cancels only the named unfinished
siblings, submits one child for the failed and named steps' targets joined,
and keeps waiting for it and the other steps; a second failure fails it. A
cancelled child, a refused completion gate, or a failure naming no sibling
fails it as before. A waiting coordinator yields scheduler capacity so
children can progress even when runtime concurrency is one.

## Verified Behavior

Tests cover plain responses, tool turns, cancellation, unknown tools,
permission-specific catalogs/context, provider failures, context/path/turn
limits, deterministic clock telemetry, output changes, and overlay isolation.
Coordinator tests cover decomposition, capability/profile/budget propagation,
completion without events, failure/cancellation cleanup, incomplete queries,
and one-worker runtime progress.

See the [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md) for
the breaking Rust API mapping.

## Related documents

- [Agent Model](agent-model.md)
- [ADR-0008: Graph-Projected Context for Task Workers](../adr/0008-graph-projected-worker-context.md)
- [Workflow](../core/workflow.md)
- [Security Model](../core/security-model.md)
- [Phase 12 compatibility release migration](../migrations/phase-12-compatibility-release.md)
