# AO1: task descriptor, risk model, and acceptance criteria

Status: complete — 2026-10-28

## Goal

Every delegated task carries what it must achieve (acceptance criteria,
constraints) and a deterministic risk assessment, so AO2's policy engine has
structured input instead of the file-count rule. Workers see the criteria;
the chat model sees the risk in the delegation report.

## Scope

- In: domain types, a rule-based assessor, two optional `run_coding_task`
  arguments, the worker prompt, inheritance by coordinator children and
  retries, the delegation report, docs.
- Out: AO2 routing/policy (the file-count rule stays), the LLM gateway,
  protocol or `TaskSummary` changes, CLI/TUI/GUI display of risk.

## Changes

| File | Change and why |
|---|---|
| `crates/shared/src/task.rs` | `TaskBrief { acceptance_criteria, constraints, risk }`, `RiskAssessment`, `RiskLevel { Low, Elevated, High }`, `RiskFactor` (`SecuritySensitive`, `BuildOrRelease`, `PersistedFormat`, `BroadScope`, each with its path); `Task.brief` with `#[serde(default)]` |
| `crates/core/src/task_risk.rs` (new), `lib.rs` | `assess(&Task) -> RiskAssessment`, pure, over writable targets. Security/persisted-format → High; build/release or broad scope → Elevated; else Low |
| `crates/application/src/chat_tools/coding_task.rs` | optional `acceptance_criteria` and `constraints`: ≤ 8 strings of ≤ 512 bytes each |
| `crates/application/src/daemon/tasks.rs` | `TaskRequest` carries them; `build_task` fills `brief` and assesses; retries keep the brief |
| `crates/application/src/daemon/chat/coding_task.rs` | a High-risk delegation without acceptance criteria is refused before submission, telling the model to add them; the report gains a `risk:` line |
| `crates/agents/src/worker/context.rs` | the prompt lists acceptance criteria and constraints after the description |
| `crates/agents/src/coordinator.rs` | children inherit the parent's brief |
| test and bench `Task` literals | `brief: TaskBrief::default()` |
| docs | adaptive orchestration page, chat tool contracts, gaps, roadmap, changelog |

## Behavior and compatibility

Tool schema gains optional fields; old calls work. Behavior change: a
High-risk target without criteria is refused (agreed). `Task` is in-memory
only, and stays deserializable through `serde(default)`. No wire, persisted,
or config change.

## Tests

- Success: assessor table per factor; criteria parse; criteria reach the
  worker prompt; a High-risk delegation with criteria is submitted with its
  brief; children and retries keep the brief.
- Failure: too many, too long, or non-string criteria refused; a High-risk
  delegation without criteria refused before submission; the prompt is
  unchanged without criteria.

## Verification

Focused tests per crate, the full gate, strict Clippy on latest stable, a
live scratch daemon on a stub model.

## Risks and rollback

Path heuristics misjudge in either direction; they only label and gate
criteria until AO2. Revert the branch.

## Approvals needed

None beyond the refusal rule, agreed.

## Progress log

- 2026-10-28 — drafted after #70; agreed ("go ahead", refusal kept). Built
  on `feat/task-descriptor`.
- 2026-10-28 — built as planned. Changes from the draft: the worker
  instruction text moved into a pure `task_instruction` in
  `worker/context.rs` so it is unit-tested; risk factors serialize as
  `{ factor, target }`. The coordinator inheritance test was shown to fail
  with `brief: Default::default()` in the child. Verified: 3 assessor, 2
  serde, 2 prompt, 4 argument/build, 3 delegation tests plus the extended
  coordinator and retry tests; full gate (10 steps); strict Clippy on Rust
  1.99.1. Live, scratch HOME daemon on a stub OpenAI-compatible model:
  `ask --yes` targeting `src/auth/session.txt` without criteria was
  refused naming the factor and no task started; with criteria the task
  merged, the report read `Risk: high (security-sensitive:
  src/auth/session.txt)`, and the worker's instruction listed the criterion
  and constraint. Not covered: reversibility, external effects, and
  ambiguous descriptions (left for AO2's LLM gateway). The plan is
  complete; next is AO2.
