# Model tiers S1: each delegated task gets a complexity score

Status: complete — 2026-11-10

Initiative I-002 Slice S1 ([now](../../dev/now.md)), task T-081. Design:
[model router](../../docs/operations/model-router.md#complexity-scoring).

## Goal

Every attempt's compiled plan carries a deterministic complexity score
(0.00–1.00), the tier the design's thresholds give it (<0.30 fast, <0.60
balanced, else powerful), and the factors that raised it. `koteli-cli task
status` shows it as a `Complexity` row. No routing changes (that is S2).

## Scope

- In: a pure scoring function in `koteli_core`; the factory computes it
  beside the execution plan from what is known before the change exists;
  the in-memory plan log, the `task.get`/`task.list` wire, and the CLI row.
- Out: routing by tier (S2); the design's factors that need the finished
  change or judgment (lines changed, public-API break, architecture
  decision, test coverage gap); TUI and GUI rows; escalation.

## Score

Each factor is normalized to 0..1 and weighted; the score is their weighted
sum, kept as integer thousandths so equal inputs always give equal output.

| Factor | Weight | Value |
|---|---|---|
| files | 0.25 | writable targets ÷ 8, capped at 1; any directory target or `.` counts 1 |
| dependents | 0.20 | files outside the targets that depend on a target (code graph, one hop) ÷ 10, capped |
| coupling | 0.15 | edges between targets (code graph and references) ÷ 5, capped |
| security | 0.15 | 1 when the risk has a security-sensitive factor |
| persisted or build | 0.10 | 1 when the risk has a persisted-format or build/release factor |
| cross-area | 0.10 | (distinct areas − 1) ÷ 3, capped; an area is `crates/<x>` or `apps/<x>`, else the first path component |
| new work | 0.05 | 1 unless the kind is `fix`, `test`, `docs`, or `review` |

Examples: one file, kind `implement`, no dependents → 0.08 fast. Four
coupled files in two crates with five dependents → about 0.40 balanced. A
security-sensitive directory target with dependents → powerful.

The weights are this slice's choice. The design names the factors but no
weights. The feedback checkpoint is where the user judges them.

## Changes

| File | Change and why |
|---|---|
| `crates/core/src/task_complexity.rs` (new), `crates/core/src/lib.rs` | `ComplexityInputs`, `Complexity { thousandths, tier, factors }`, `ModelTier { Fast, Balanced, Powerful }`, `score(&Task, &ComplexityInputs)`. |
| `crates/application/src/agent/factory.rs` | After `execution_plan`, count dependents through the code graph (`file_dependents`, no refresh wait) and coupling edges, score, log, record. |
| `crates/application/src/agent/plan_log.rs` | `PlanRecord.complexity: Option<Complexity>`. |
| `crates/application/src/daemon/tasks.rs` | `task_plan` maps it to the wire; fixture. |
| `crates/application/src/daemon/chat/coding_task.rs` | Fixture field only, if it builds a `PlanRecord`. |
| `crates/protocol/src/task.rs` | `TaskPlan.complexity: Option<TaskComplexity { score, tier, factors }>`, optional; `TaskComplexity::line()`. |
| `apps/cli/src/commands/task/query.rs` | `Complexity` row: `0.40 balanced: files 4 (0.13), dependents 5 (0.10), …`. |
| `apps/tui/src/view/tasks/detail.rs` | Fixture field only. |
| `docs/operations/model-router.md`, `CHANGELOG.md` | Status and a Current section for the score. |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | Slice, task, and gap state. |

## Behavior and compatibility

- Wire: optional `plan.complexity` on task summaries, absent when there is
  no plan. Additive, so old clients ignore it.
- Persisted: none. The plan log is in memory, so the score is gone after a
  restart, like the plan. The persisted-field approval is not used.
- Public API: new `koteli_core::task_complexity` module.
- Routing, budgets, and prompts are unchanged.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| One-file fix scores fast; a coupled multi-crate task scores balanced; a security directory task with dependents scores powerful; each factor and cap moves the score as tabled | unit (`task_complexity`) | thresholds at 0.299/0.300 and 0.599/0.600 |
| A task's summary carries the plan's complexity; none without a plan | unit (`daemon/tasks.rs`) | field present / absent |
| Wire shape optional; line wording | protocol unit | absent when `None`, round-trips |
| `task status` shows the `Complexity` row, `-` without one | CLI unit | row text |

## Verification

Focused `cargo test` for core, protocol, application, cli. Hand mutants:
drop a factor, flip a threshold. Full gate. Live: a scratch daemon with the
mock provider, two delegations (one file, several coupled targets), and
`task status` for each ([live-check-delegation](../skills/live-check-delegation/SKILL.md)).

## Risks and rollback

The dependents lookup reads the index without waiting for a refresh, so an
unbuilt index gives 0 dependents, which lowers the score but never blocks.
Revert the commit to back out. The field is optional.

## Approvals needed

None beyond I-002's approval: no persisted change, no new dependency.

## Progress log

- 2026-11-10 — drafted under I-002's approval.
- 2026-11-10 — implemented. `execution_plan_and_coupling` also returns the
  coupled target pairs; `execution_plan` stays as a test helper. Focused
  tests green (core 237, application 334, protocol, cli, tui detail). Hand
  mutants killed: threshold 300 → 301 (thresholds unit test), dependents
  forced to 0 in the factory (factory test). Live, stub model, scratch
  daemon: `TARGETS: src/w.rs` → `Complexity | 0.08 fast: files 1 (+0.03),
  new work 1 (+0.05)`; `TARGETS: src/x.rs src/y.rs` (y uses x, z uses x) →
  `0.16 fast: files 2 (+0.06), dependents 1 (+0.02), coupling 1 (+0.03), new
  work 1 (+0.05)`; daemon log `execution plan compiled … complexity=0.16
  tier="fast"`; JSON `plan.complexity` carries score, tier, factors. Not
  observed live: a balanced or powerful task (unit-tested only).
