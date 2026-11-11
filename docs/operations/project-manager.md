---
title: Project Manager
tags: [project-management, workflow, planning, task-organization, handoff]
related: [../core/workflow.md, ../core/task-system.md, ../core/scheduler.md, ../agents/agent-model.md, ../quality/coding-restriction.md]
glossary: [Project Manager, Task Decomposition, Dependency Planning, Workflow State, Handoff Protocol, Human Escalation, Quality Gate, Decision Record]
priority: required
reading_order: 3
---

# Project Manager

Status: **Future — human/agent workflow guidance, not a Current automated
project-manager component** as of 2026-07-26. The task kinds and protocols below are suggested
strings and future conventions, not Rust enums or enforced runtime behavior.

## Role

The project manager is the set of conventions an AI agent follows to organize,
track, and deliver work. It is the **reasoning layer** above the Runtime's
scheduler and workflow driver: it decomposes a goal into tasks, orders them,
decides what to parallelize, what to pass between tasks, when to ask a human,
and what to record.

```
Human Goal ──► Project Manager ──► Task DAG ──► Scheduler ──► Workers
                  │
                  └── Progress Tracking ──► Event Log ──► Human Dashboard
```

## Task Decomposition

Decompose a goal into discrete `Task` units following the koteli task model.

### Task Kind Selection

| Kind | When to Use | Example |
|------|-------------|---------|
| `Implement` | New feature, file, or module | "Add OAuth login endpoint" |
| `Refactor` | Restructure without changing behavior | "Extract auth middleware" |
| `Fix` | Bug fix, regression repair | "Fix null pointer in login handler" |
| `Review` | Review another agent's output | "Review the OAuth implementation" |
| `Test` | Test generation | "Add unit tests for AuthService" |
| `Benchmark` | Performance measurement | "Benchmark login endpoint latency" |
| `Plan` | Decompose a larger goal | "Plan the auth system architecture" |
| `Investigate` | Root cause analysis | "Why did the CI pipeline fail?" |
| `Optimize` | Performance optimization | "Optimize query in UserRepo" |
| `Document` | Documentation generation | "Document the auth API surface" |

### Decomposition Rules

```
1. Each task is independently testable with a single clear objective.
2. Each task modifies 10 files or fewer and gets a clear scope
   (context_refs with file paths) plus a complexity-based budget.
3. Order tasks by dependency (what must exist first); flag independent
   tasks for parallelization immediately.
IF a task would modify more than 10 files → split into sub-tasks.
IF success criteria are ambiguous → add a Plan task first.
IF a task spans multiple domains → split per domain, add coordination.
```

### Decomposition Example

```
Goal: "Add user profile feature with avatar upload"
  A: Plan profile architecture                    [depends: none]
  B: UserProfile model + migration                [depends: A]
  C: Profile CRUD API                             [depends: B]
  D: Avatar upload + storage                      [depends: B]
  E: Profile page UI + upload widget              [depends: C, D]
  F: Tests for profile API                       [depends: C]
  G: Review all profile changes                   [depends: E, F]
Parallel groups: [A] → [B] → [C, D] → [E, F] → [G]
```

## Dependency Planning

### Implicit Dependency Detection

```
IF B edits a file A is editing → B depends on A.
IF C tests a function in B's scope → C depends on B.
IF D changes a trait E implements (or vice versa) → the implementer depends on the changer.
IF F reads a schema G modifies → F depends on G.
```

### Dependency Declaration

A task's `dependencies` field holds only direct dependencies; the scheduler
resolves transitive ones.

```
Correct:   Task_D.dependencies = [Task_B]          # direct
Incorrect: Task_D.dependencies = [Task_B, Task_A]  # A is transitive via B
```

### Parallelization Strategy

Parallelize only with no file-write conflicts, no semantic-lock conflicts
(same trait, interface, schema), same topological depth, and headroom in
worker slots and token budget. Good candidates: backend + frontend on
unrelated features, implementation + test generation, independent refactors in
different modules, reviews of unrelated proposals. Never parallelize tasks on
the same trait/interface, producer/consumer pairs, or schema changes with
dependent model changes.

## Workflow State Transitions

States match `TaskState` in `crates/shared/src/task.rs`:

```
Pending        → Created, waiting for dependencies
Queued         → Ready, waiting for worker slot
Running        → Worker executing
Passed         → Validation passed, ready for merge
Failed         → Irrecoverable failure (retry exhausted)
Retry          → Failed transiently, will retry
RetryExhausted → Retries consumed, escalate to human
Suspended      → Paused (contention, review, dependency wait)
Cancelled      → Explicitly cancelled (human or cascade)
Merged         → Change committed to main branch
```

State rules: on `Running`, record start time, agent ID, and snapshot ID; on
`Passed`, record all 6 gate results and prepare for merge; on `Failed`, cancel
dependents as needed and record the reason; on `Suspended`, record the reason
and watch the suspension timeout; on `Merged`, record the commit ID and
release dependents.

## Handoff Protocol

Pass this contract when one agent's work continues in another:

```yaml
handoff:
  from_agent_id: <AgentId>
  to_agent_id: <AgentId>
  task_id: <TaskId>
  context:
    completed_work: <what was done and why>
    pending_decisions: <open questions>
    relevant_files: <paths touched>
    test_results: <pass/fail summary>
    warnings: <concerns; include error + attempts if the previous task failed>
  artifacts:
    - path: src/auth/service.rs
      change_type: Modify
```

Handoff rules: include reasoning, send asynchronously without waiting, route
through the event bus (no direct coupling), and log every handoff as an
`EventRecord` with a parent ID for tracing.

## Progress Tracking

Record per step (maps to the 6 validation gates in
[Coding Restrictions](../quality/coding-restriction.md)):

```
Task Created     → ID, Kind, Priority, Dependencies, Scope
Task Started     → Agent ID, Snapshot ID, Start Time
AI Inference     → Model, Tokens, Duration, Prompt Size
Change Produced  → Files, Lines Changed, Change Types
Gates 1–6        → Pass/Fail + errors, warnings, violations, results
Commit Proposed  → Proposal ID, Snapshot IDs, Reasoning
Commit Accepted/Rejected → Commit ID or Rejection Reason
Task Complete    → Total Duration, Total Tokens, Final State
```

Report to humans as a compact tree: `[Project: name]` with per-phase
`[x/y tasks complete]` lines, ✅/⏳ markers, and running/queued annotations.

## Quality Gates

All six must pass before a task is marked complete: AST valid, type checks,
lint clean, secure, tests pass, semantics ok. Additionally: no regressions,
docs updated with public API changes, tests added with new functionality,
CHANGELOG entry for user-visible changes, migration file with schema changes.

```
ALL gates pass → Passed → ready for merge.
ANY gate fails → Failed → Retry if budget remains (escalate model tier
  or adjust context and re-execute), else RetryExhausted → escalate to
  human and cancel dependents.
Gates pass but quality rules unmet → soft failure: flag for review,
  merge only with coordinator approval.
```

## Human Escalation Criteria

| # | Condition | Severity |
|---|-----------|----------|
| 1 | **Public API breaking change** (signature, removed type, trait change) | Critical |
| 2 | **Security-sensitive modification** (auth, crypto, permissions, secrets) | Critical |
| 3 | **Architecture decision** (module structure, dependency, pattern) | High |
| 4 | **Dependency change** (add/remove/upgrade crate, package, library) | High |
| 5 | **Impact exceeds threshold** (10+ files, 3+ modules, 2+ domains) | High |
| 6 | **Budget escalation needed** (more tokens/time/retries than default) | Medium |
| 7 | **Cross-domain change** (domain the agent does not own) | High |
| 8 | **Unrecoverable task failure** (retries exhausted, dependents blocked) | Critical |
| 9 | **Deletion of code** (file deletion or removed public symbol) | High |
| 10 | **Configuration change** (config files, CI, deployment settings) | High |
| 11 | **Unsafe code** (any `unsafe` block or equivalent) | High |
| 12 | **Semantic conflict detected** (coordinator found meaning-level conflict) | Critical |

### Escalation Protocol

1. Stop the current operation and package context: what was being done,
   what triggered escalation, what was attempted, and 2–3 options with
   tradeoffs (e.g. breaking change vs deprecated shim vs skip).
2. Publish an `EscalationRequest` event and transition to `Suspended`.
3. Human responds: Approve → Resume; Reject with guidance → Modify + retry;
   Reject outright → Cancel. Max suspension applies (default: 5 minutes).

## Decision Records (ADR)

Record an ADR for significant architectural choices, rejected alternatives,
new conventions, dependency changes, and tradeoff decisions affecting future
work. Skip ADRs for routine implementation, bug-fix approaches (unless
architecturally revealing), and test-strategy tweaks. Follow the
`docs/adr/` pattern: frontmatter (`title`, `tags`, `related`, `status` as
Proposed | Accepted (Phase N) | Deprecated | Superseded, `date`), then
`Context`, `Decision`, `Rationale`, `Consequences`, and `Implementation`
sections.

---

## Stub: Project-Specific Config

> **TODO: Fill per project.**
>
> ```
> Project-specific task patterns:
>   - Common decomposition templates: _______
>   - Preferred task sizes: _______
>   - Custom quality gates: _______
>
> Custom escalation contacts:
>   - Backend architecture: _______
>   - Frontend architecture: _______
>   - Infrastructure/DevOps: _______
>   - Security review: _______
>
> Project-specific quality rules:
>   - _______
>
> Standard labels/tags for tasks:
>   - _______
> ```

---

## Related documents

| Document | Relationship |
|----------|-------------|
| [Workflow](../core/workflow.md) | End-to-end execution flow that PM conventions build on |
| [Task System](../core/task-system.md) | Task model and state machine used by project manager |
| [Scheduler](../core/scheduler.md) | How tasks are ordered and dispatched |
| [Agent Model](../agents/agent-model.md) | Agent roles and lifecycle that PM coordinates |
| [Coding Restrictions](../quality/coding-restriction.md) | Constraints that shape what tasks can do |
| [Error Handling](../quality/error-handling.md) | Error recovery strategies referenced in escalation |
| [Glossary](../glossary.md) | Terminology used in this document |
