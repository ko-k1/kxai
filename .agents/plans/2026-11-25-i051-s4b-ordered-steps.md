# I-051 S4b — build ordered plan steps (plan)

Status: complete — agreed by the user 2026-11-25 (store `after` in the record; defer a waited-on step's hard checks) and built (T-236). Found while building: the gateway's synthetic edges have no direction, so plans order only by analysis edges; the runtime refused any child dependency, now siblings only; a waiting step's validation needs its scope widened to the staged files.

Builds the accepted [design](../../docs/core/adaptive-orchestration.md#ordered-plan-steps-design).

## Behavior

1. **Layers** (`koteli-core`, pure): `task_policy::target_groups` keeps its groups; a new `ordered_steps(group, edges)` splits each group into layers by `callee -> caller` (Kahn's order), keeping each cycle as one step. `ExecutionPlan` steps gain `after: Vec<usize>` (indices of the steps they wait for). A plan with no ordering is unchanged.
2. **Waiting** (`koteli-agents` coordinator): each step's child task gets `dependencies` = the task ids of the steps in `after`; the scheduler already holds it until those merge and cancels it when one fails. A re-plan that joins steps drops the ordering among the joined ones.
3. **Building on staged work** (the hard part; only under `kotelid`, where steps stage): `StagingRegistry::peek` reads a step's staged change without taking it. A dependent step's
   - worker reads through a layer that serves its dependencies' staged files over the project (`StagedBase`, in `koteli-core::repository`), so it sees the definitions it uses;
   - workflow checks its reads, validates, and stages its change against that same layer, so its stale-read check and compile run on project + earlier steps' changes.
   Outside `kotelid` (no staging) a step commits on its own, so a dependent step simply reads the project after its dependency committed.
4. **Plan visible**: `TaskPlan` and the task record's `StoredPlan` gain `after` per step (optional, written only when a step waits); `task status` prints `step 2 (after 1): src/parser.rs`.

5. **Deferred checks** (decided by the user 2026-11-25): a step that later steps wait on cannot pass a compile check alone when it changes an existing signature (its callers update later). The coordinator registers such a step as deferred (`StagingRegistry::defer`); the workflow runs its hard checks as information (failures recorded, not blocking), its brief says later steps update the files that use it, and the coordinator's combined change gets the full validation before its one commit, as today.

## Wire and persisted changes (ask first)

- `TaskPlan.after: Vec<Vec<usize>>` (wire, optional; older clients ignore it) — accepted in the design.
- `StoredPlan.after` in the task record (persisted, optional): `StoredPlan` refuses unknown fields, so a daemon older than this refuses a record whose plan has a waiting step (logged and left in place), as with `plan` and `committed` before. Ask: accept, or keep `after` out of the record (then a restored task's plan shows no order).

## Files

`crates/core/src/{task_policy,execution_plan,staging,repository}.rs`, `crates/core/src/execution/task_record.rs`; `crates/agents/src/coordinator.rs`; `crates/application/src/agent/{factory,repository_scope,plan_log}.rs`; `crates/infrastructure/src/workflow.rs`; `crates/protocol/src/task.rs`; `apps/cli/src/commands/task/query.rs`; docs (adaptive orchestration, execution runtime S6 row, task system); `CHANGELOG.md`.

## Tests (each seen failing first)

- Layers: a chain `a <- b <- c`, a diamond, a cycle kept whole, uncoupled targets unchanged.
- Coordinator: dependent children carry `dependencies`; a failed first layer cancels the rest.
- `StagedBase`: reads a staged file over the project, falls through otherwise; the workflow's read check and validation on the layer.
- Plan record and `TaskPlan` round trips with and without `after`.
- **Live** (stub model): a two-file chain (`src/defs.rs` defines, `src/user.rs` uses): `task status` shows `step 2 (after 1)`, the daemon log shows step 2 dispatched only after step 1 staged, the stub log shows step 2's worker reading step 1's change, and the split task merges in one commit.

## Size

The largest slice so far (about ten files across five crates). Built in this order, each with its tests: layers → coordinator dependencies → `peek` + `StagedBase` → workflow on the layer → plan field → live check.
